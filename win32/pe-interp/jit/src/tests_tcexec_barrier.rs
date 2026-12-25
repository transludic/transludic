//! Loop barriers in tc's IR mode (ir::Op::Barrier; deusex-web issue 2734): at the loop heads tc's
//! func::barrier_heads names, what Rust mode's `runtime::loop_barrier()` is there
//! (runtime/src/interrupt.rs): a compiler barrier every time the head block runs, then one load
//! of the suspend-request word and a cold call when it isn't 0.
//!
//! The expected values are the x86 program's own: a loop that waits on a word another thread
//! writes rereads it every time round (`cmp [m], 0` is a load each time it executes; Intel SDM
//! vol. 1, 3.4 and vol. 3, 9.2: writes to memory become visible to other processors), a store
//! instruction writes memory each time it executes, and a thread that SuspendThread stops is
//! stopped inside its loop. The executed cases compare with the interpreter, which runs the x86
//! instructions one at a time.
//!
//! Each test has its control: the same check on the same function lowered without the
//! barrier, which fails (`without` below, and `the_barrier_checks_fail_without_the_barriers`).
//! The controls of the tests with a second thread are checks of the optimised output, not
//! runs: a loop that never ends would stay in the test process.
//! (`a_wait_with_an_inlined_leaf_ends` runs its controls in children, which end themselves.)

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_ir::tool;
use crate::tests_tcexec_fns::{
    BARRIERS_DROPPED, CODE, DATA, DONE, Fun, Hooks, Loaded, POKED, SPAN, assemble, b, blocks_of,
    check_target, fun, init, load, load_modules, stubs,
};
use crate::tests_tcexec_opt::build::Config;
use crate::{front, ir, llvm};

/// The barrier's lines, in the order the head block has them.
const FENCE: &str = "  fence syncscope(\"singlethread\") seq_cst\n";
const REQUESTS: &str = " = load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4\n";
const SAFEPOINT: &str = "  call void @tcir_safepoint()\n";

/// A wait on a word only another thread writes: `mov [DATA+4], 1` (the thread is at the
/// loop), then `again: cmp [DATA], 0; je again; ret`.
fn waits() -> Asm {
    b(|a| {
        let mut again = a.create_label();
        a.mov(dword_ptr(DATA + 4), 1)?;
        a.set_label(&mut again)?;
        a.cmp(dword_ptr(DATA), 0)?;
        a.je(again)?;
        a.ret()
    })
}

/// A count another thread watches: `mov ecx, 1000`, then
/// `again: mov [DATA+8], ecx; dec ecx; jnz again; ret`.
fn publishes() -> Asm {
    b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, 1000)?;
        a.set_label(&mut again)?;
        a.mov(dword_ptr(DATA + 8), ecx)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    })
}

/// A call-free loop that counts its rounds in memory until another thread sets a word:
/// `mov [DATA+4], 1`, then `again: inc [DATA+8]; cmp [DATA], 0; je again; ret`.
fn counts() -> Asm {
    b(|a| {
        let mut again = a.create_label();
        a.mov(dword_ptr(DATA + 4), 1)?;
        a.set_label(&mut again)?;
        a.inc(dword_ptr(DATA + 8))?;
        a.cmp(dword_ptr(DATA), 0)?;
        a.je(again)?;
        a.ret()
    })
}

/// A read lock's wait for the writer to go: the lock's address is in the frame, `mov [ebp-20h],
/// DATA`; the writer has it, `mov byte [DATA+2], 1`, `mov [DATA+4], 1`; then
/// `again: mov edx,[ebp-20h]; mov dl,[edx+2]; test dl,dl; jne again; ret`.
fn locked() -> Asm {
    b(|a| {
        let mut again = a.create_label();
        a.mov(ebp, (DATA + 0x40) as i32)?;
        a.mov(dword_ptr(ebp - 0x20), DATA as i32)?;
        a.mov(byte_ptr(DATA + 2), 1)?;
        a.mov(dword_ptr(DATA + 4), 1)?;
        a.set_label(&mut again)?;
        a.mov(edx, dword_ptr(ebp - 0x20))?;
        a.mov(dl, byte_ptr(edx + 2))?;
        a.test(dl, dl)?;
        a.jne(again)?;
        a.ret()
    })
}

/// The function `body` at CODE, lowered with a barrier at each loop head (the targets of its
/// backward branches) or with none, as tc ships it: (the generic text, the x86-64 text).
fn emit(body: &Asm, name: &str, barriers: bool) -> (String, String) {
    emit_planned(body, name, barriers, &Default::default())
}

fn emit_planned(
    body: &Asm,
    name: &str,
    barriers: bool,
    plan: &llvm::Indirect<'_>,
) -> (String, String) {
    let blocks = blocks_of(&assemble(body, CODE, name), CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let mut heads = HashSet::new();
    for i in blocks.iter().flat_map(|(_, v)| v) {
        if i.op0_kind() == iced_x86::OpKind::NearBranch32 && i.near_branch32() <= i.ip32() {
            heads.insert(i.near_branch32());
        }
    }
    assert!(!heads.is_empty(), "{name}: no loop");
    let formed = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_cpuid(true)
        .with_barriers(if barriers { heads } else { HashSet::new() });
    let r = front::tcfn::lower(&formed).0;
    ir::verify(&r).unwrap_or_else(|e| panic!("{name}: {e}"));
    llvm::tc_check(&r).unwrap_or_else(|e| panic!("{name}: tc_check: {e}"));
    let by_pc = HashMap::from([(r.pc, &r)]);
    let (generic, native) = llvm::module_tc_linked(&r, &by_pc, &|_| None, plan);
    let native = native.unwrap_or_else(|| generic.clone());
    (generic, native)
}

/// The shipped tools' flags for a target (tc's tcir_build.rs): (opt's, llc's).
fn flags(target: &str, ll: &str) -> (Vec<String>, Vec<String>) {
    if target == "x86_64" {
        // The host's, as every executed test's module (tests_tcexec_opt.rs).
        let llc = crate::tests_tcexec_opt::llc_args(ll);
        let llc = llc.chain(["-filetype=obj", "-relocation-model=pic"]);
        let opt = crate::tests_tcexec_opt::opt_args(ll);
        return (
            opt.map(str::to_owned).collect(),
            llc.map(str::to_owned).collect(),
        );
    }
    let cfg = Config::for_target(target, "", String::new());
    (cfg.opt_args, cfg.llc_args)
}

/// `ll` through the target's opt (the optimised text) and llc (which must take it); None
/// without the tools.
fn optimised(ll: &str, target: &str, what: &str) -> Option<String> {
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        eprintln!("{what}: no llvm-tools in the toolchain; skipped");
        return None;
    };
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "theseus-tcexec-barrier-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, out, obj) = (dir.join("m.ll"), dir.join("o.ll"), dir.join("o.o"));
    std::fs::write(&src, ll).unwrap();
    let (opt_args, llc_args) = flags(target, ll);
    let run = |c: &mut std::process::Command, tool: &str| {
        let o = c.output().unwrap_or_else(|e| panic!("{what}: {tool}: {e}"));
        assert!(
            o.status.success(),
            "{what}: {tool} for {target}: {}\n{ll}",
            String::from_utf8_lossy(&o.stderr)
        );
    };
    run(
        std::process::Command::new(&opt)
            .args(&opt_args)
            .args(["-S", "-o"])
            .arg(&out)
            .arg(&src),
        "opt",
    );
    let has_type = llc_args.iter().any(|a| a.starts_with("-filetype="));
    run(
        std::process::Command::new(&llc)
            .args(&llc_args)
            .args((!has_type).then_some("-filetype=obj"))
            .arg("-o")
            .arg(&obj)
            .arg(&out),
        "llc",
    );
    let text = std::fs::read_to_string(&out).unwrap();
    if let Some(d) = std::env::var_os("TCX_BARRIER_DUMP") {
        let d = std::path::Path::new(&d);
        let name = what.replace([' ', ':', ','], "_");
        let _ = std::fs::write(d.join(format!("{name}-{target}.in.ll")), ll);
        let _ = std::fs::write(d.join(format!("{name}-{target}.opt.ll")), &text);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Some(text)
}

/// The instructions of optimised function `@func` that are in a loop: the lines of each of its
/// blocks from which control can come back to the block.
fn in_loops(ll: &str, func: &str) -> Vec<String> {
    let mut lines = ll
        .lines()
        .skip_while(|l| !(l.starts_with("define ") && l.contains(&format!("@{func}("))));
    assert!(lines.next().is_some(), "no @{func} in\n{ll}");
    // (label, lines, successors); the entry block has no label and no predecessor.
    let mut blocks: Vec<(String, Vec<&str>, Vec<String>)> = vec![Default::default()];
    for l in lines.take_while(|l| *l != "}") {
        if !l.starts_with(' ')
            && let Some((label, _)) = l.split_once(':')
        {
            blocks.push((label.trim_matches('"').to_owned(), Vec::new(), Vec::new()));
            continue;
        }
        let Some(block) = blocks.last_mut() else {
            unreachable!()
        };
        block.1.push(l);
        for t in l.split("label %").skip(1) {
            let end = t.find([',', ' ', ']', ')']).unwrap_or(t.len());
            block.2.push(t[..end].trim_matches('"').to_owned());
        }
    }
    let index: HashMap<&str, usize> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.0.as_str(), i))
        .collect();
    let mut found = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<usize> = block.2.iter().map(|s| index[s.as_str()]).collect();
        while let Some(j) = todo.pop() {
            if seen.insert(j) {
                todo.extend(blocks[j].2.iter().map(|s| index[s.as_str()]));
            }
        }
        if seen.contains(&i) {
            found.extend(block.1.iter().map(|l| l.trim().to_owned()));
        }
    }
    found
}

/// The guest-memory loads and stores that the optimised text of `@t_1000` has inside a loop
/// for each barrier there: every load in a loop but the request word's, and every store, over
/// the fences in a loop (LLVM may unroll: so many rounds, each with its barrier and its
/// accesses). Without a fence in a loop, the accesses in a loop themselves.
fn kept(ll: &str) -> (usize, usize) {
    let lines = in_loops(ll, &format!("t_{CODE:x}"));
    let count = |f: &dyn Fn(&str) -> bool| lines.iter().filter(|l| f(l)).count();
    let loads = count(&|l| l.contains(" = load ") && !l.contains("@tcir_safepoint_requests"));
    let stores = count(&|l| l.starts_with("store "));
    let fences = count(&|l| l.starts_with("fence syncscope(\"singlethread\") seq_cst"));
    if fences == 0 {
        return (loads, stores);
    }
    assert!(
        loads % fences == 0 && stores % fences == 0,
        "{loads} loads and {stores} stores for {fences} barriers in\n{ll}"
    );
    (loads / fences, stores / fences)
}

/// The loops' guest accesses per round, in the x86 code: (loads, stores).
fn loops() -> [(&'static str, Asm, (usize, usize)); 4] {
    [
        ("waits", waits(), (1, 0)),
        ("publishes", publishes(), (0, 1)),
        // inc [m]: a load and a store; cmp [m], 0: a load.
        ("counts", counts(), (2, 1)),
        ("locked", locked(), (2, 0)),
    ]
}

/// The targets a generated crate is built for with the tools on this host: the x86-64 text
/// with the x86-64 passes, the generic text for wasm32 (with build-wasm.sh's features) and for
/// arm64.
const TARGETS: [&str; 3] = ["x86_64", "wasm32-unknown-unknown", "aarch64-apple-darwin"];

/// `ll` through llc for wasm32, as text; None without the tools.
fn wasm_text(ll: &str, what: &str) -> Option<String> {
    let llc = tool("llc")?;
    let dir = std::env::temp_dir().join(format!("theseus-wasm-{what}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, out) = (dir.join("m.ll"), dir.join("m.s"));
    std::fs::write(&src, ll).unwrap();
    let args = flags(WASM, ll).1;
    let o = std::process::Command::new(&llc)
        .args(args.iter().filter(|a| !a.starts_with("-filetype=")))
        .arg("-filetype=asm")
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .output()
        .unwrap();
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        o.status.success(),
        "{what}: {}\n{ll}",
        String::from_utf8_lossy(&o.stderr)
    );
    Some(text)
}

const WASM: &str = "wasm32-unknown-unknown";

/// For wasm alone (tc --target wasm) the shared words are read with plain loads: an atomic load
/// is an atomic add to Safari's compiler. Each stays in the loop it is written in through opt and
/// llc, and in the barrier's loops the safepoint's call stays beside it, which is what keeps the
/// browser from moving the load out (web/wasm_requests.py checks a built module for that).
#[test]
fn wasm_reads_the_shared_words_plainly_in_the_loop() {
    // Which of a wasm text's lines are between a loop and its end.
    let looped = |text: &str| {
        let mut depth = 0;
        let mut lines = Vec::new();
        for l in text.lines().map(str::trim) {
            depth += i32::from(l.starts_with("loop"));
            if depth > 0 {
                lines.push(l.to_owned());
            }
            depth -= i32::from(l.starts_with("end_loop"));
        }
        lines
    };
    // Whether a load, by the words of its line, reads the symbol.
    let reads = |l: &str, op: &str, word: &str| {
        let mut w = l.split_ascii_whitespace();
        w.next() == Some(op) && w.next().is_some_and(|a| a.starts_with(word))
    };
    let mut plan = llvm::Indirect::default();
    plan.wasm = true;
    for (name, body, _) in loops() {
        let ll = emit_planned(&body, name, true, &plan).0;
        assert!(!ll.contains("load atomic"), "{name}: {ll}");
        let Some(opt) = optimised(&ll, WASM, name) else {
            return;
        };
        let text = wasm_text(&opt, name).unwrap();
        assert!(!text.contains("atomic.load"), "{name}: {text}");
        let lines = looped(&text);
        assert!(
            lines
                .iter()
                .any(|l| reads(l, "i32.load", "tcir_safepoint_requests"))
                && lines
                    .iter()
                    .any(|l| l.starts_with("call") && l.contains("tcir_safepoint")),
            "{name}: {text}"
        );
    }
    for (word, op, symbol) in [
        (llvm::Shared::MaxDepth, "i32.load", "tcir_max_depth"),
        (
            llvm::Shared::Requests,
            "i32.load",
            "tcir_safepoint_requests",
        ),
        (llvm::Shared::Parallel, "i32.load8_u", "tcir_parallel"),
    ] {
        let load = llvm::shared_load(word, true);
        let ty = if op == "i32.load" { "i32" } else { "i8" };
        let ll = format!(
            "@{symbol} = external global {ty}
define i32 @f(i32 %n) {{
  br label %l
l:
  %i = phi i32 [ 0, %0 ], [ %j, %l ]
  %v = {load}
  %z = icmp eq {ty} %v, 0
  %j = add i32 %i, 1
  %e = icmp ult i32 %j, %n
  %c = and i1 %e, %z
  br i1 %c, label %l, label %d
d:
  ret i32 %i
}}
"
        );
        let text = wasm_text(&optimised(&ll, WASM, symbol).unwrap(), symbol).unwrap();
        assert!(!text.contains("atomic.load"), "{text}");
        let found = looped(&text);
        assert!(found.iter().any(|l| reads(l, op, symbol)), "{text}");
    }
}

/// Static, both outputs: the head block starts with the fence, then the request word's plain
/// (relaxed) load, a branch weighted against the call, and the call in a block of its own; the
/// two symbols are declared as the runtime exports them. Without barriers none of it is there.
#[test]
fn the_barrier_text() {
    for (name, body, _) in loops() {
        let (generic, native) = emit(&body, name, true);
        for (which, ll) in [("generic", &generic), ("x86-64", &native)] {
            let f = ll
                .split("\ndefine ")
                .find(|f| f.contains(&format!("@t_{CODE:x}(")))
                .unwrap_or_else(|| panic!("{name}: no function in\n{ll}"));
            for text in [FENCE, REQUESTS, SAFEPOINT] {
                assert_eq!(
                    f.matches(text).count(),
                    1,
                    "{name}, {which}: {text:?}\n{ll}"
                );
            }
            // In the loop head's block (the second: the first ends at the loop), before any
            // access of its own, and in this order.
            let head = f
                .find("\nb1:\n")
                .unwrap_or_else(|| panic!("{name}: no b1\n{ll}"));
            let fence = f.find(FENCE).unwrap();
            let after_head = &f[head + 5..fence];
            assert!(
                !after_head.contains(" load ")
                    && !after_head.contains("store ")
                    && !after_head.contains(":\n"),
                "{name}, {which}: the fence isn't first in the head\n{ll}"
            );
            let rest = &f[fence + FENCE.len()..];
            let mut next = rest.lines();
            let load = next.next().unwrap();
            assert!(
                format!("{load}\n").ends_with(REQUESTS),
                "{name}, {which}: {load}"
            );
            let v = load.trim().split(' ').next().unwrap();
            let test = next.next().unwrap().trim();
            let Some((z, cmp)) = test.split_once(" = ") else {
                panic!("{name}, {which}: {test}")
            };
            assert_eq!(cmp, format!("icmp eq i32 {v}, 0"), "{name}, {which}");
            let br = next.next().unwrap().trim();
            let Some(targets) = br
                .strip_prefix(&format!("br i1 {z}, label %"))
                .and_then(|t| t.strip_suffix(", !prof !5"))
            else {
                panic!("{name}, {which}: {br}")
            };
            let (go, cold) = targets.split_once(", label %").unwrap();
            let want = format!("{cold}:\n{SAFEPOINT}  br label %{go}\n{go}:\n");
            let got: String = next.take(4).map(|l| format!("{l}\n")).collect();
            assert_eq!(got, want, "{name}, {which}");
            // The symbols: runtime interrupt.rs SAFEPOINT_REQUESTS and tcir.rs tcir_safepoint.
            for decl in [
                "\n@tcir_safepoint_requests = external hidden global i32\n",
                "\ndeclare void @tcir_safepoint() cold\n",
                // Unlikely by 2000 to 1.
                "\n!5 = !{!\"branch_weights\", i32 2000, i32 1}\n",
            ] {
                assert_eq!(
                    ll.matches(decl).count(),
                    1,
                    "{name}, {which}: {decl:?}\n{ll}"
                );
            }
        }
        let (generic, native) = emit(&body, name, false);
        for ll in [&generic, &native] {
            for text in ["fence", "tcir_safepoint"] {
                assert!(!ll.contains(text), "{name}: {text} without a barrier\n{ll}");
            }
        }
    }
}

/// Static, the optimised output of each target (and each target's llc takes the text): with
/// the barrier every load and store of the x86 loop is still inside the loop; the control,
/// without it, has lost them (the load read once before the loop, the stores made once after
/// it). The fence alone keeps them, whatever the safepoint call would.
#[test]
fn the_barrier_keeps_each_access_in_its_loop() {
    for (name, body, want) in loops() {
        let (with, without) = (emit(&body, name, true), emit(&body, name, false));
        for target in TARGETS {
            let pick = |m: &(String, String)| match target {
                "x86_64" => m.1.clone(),
                _ => m.0.clone(),
            };
            let what = format!("{name} with a barrier");
            let Some(text) = optimised(&pick(&with), target, &what) else {
                return;
            };
            assert_eq!(kept(&text), want, "{what}, {target}:\n{text}");
            // The fence alone: the same text less the call.
            let fenced = pick(&with).replace(SAFEPOINT, "");
            assert!(!fenced.contains("call void @tcir_safepoint"), "{fenced}");
            let what = format!("{name} with the fence alone");
            let text = optimised(&fenced, target, &what).unwrap();
            assert_eq!(kept(&text), want, "{what}, {target}:\n{text}");
            // The control: no barrier.
            let what = format!("{name} without a barrier");
            let text = optimised(&pick(&without), target, &what).unwrap();
            assert_eq!(kept(&text), (0, 0), "{what}, {target}:\n{text}");
        }
    }
}

/// The loaded x86-64 module of `body` with its barriers, and the guard of the tests that run a
/// loop only another thread ends: the optimised text still has the loop's accesses (so the
/// thread below can't spin for ever). None without the tools.
fn loaded(name: &str, body: &Asm, want: (usize, usize)) -> Option<crate::tests_tcexec_fns::Loaded> {
    let (_, native) = emit(body, name, true);
    let text = optimised(&native, "x86_64", name)?;
    assert_eq!(kept(&text), want, "{name}:\n{text}");
    load(&native, &stubs(&BTreeSet::new()), name, &[CODE])
}

/// A guest word of the running thread's memory, as another thread reads and writes it.
fn word(mem: usize, at: u32) -> &'static AtomicU32 {
    unsafe { &*((mem + at as usize) as *const AtomicU32) }
}

/// How generated Rust calls a compiled function: `runtime::tcir::enter` or `call_leaf`.
type Enter = fn(&mut Context, u32, u32, runtime::tcir::TFn) -> u32;

/// Run compiled function `t` on a thread of its own, the three words its loop uses at 0: (the
/// guest memory's base, the thread, which returns where the function returned to and the guest
/// word at DATA+8).
fn start_thread(t: runtime::tcir::TFn) -> (usize, std::thread::JoinHandle<(u32, u32)>) {
    start_thread_by(runtime::tcir::enter, t)
}

fn start_thread_by(
    enter: Enter,
    t: runtime::tcir::TFn,
) -> (usize, std::thread::JoinHandle<(u32, u32)>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        init(&mut ctx, 0);
        for at in [DATA, DATA + 4, DATA + 8] {
            ctx.memory.write::<u32>(at, 0);
        }
        tx.send(ctx.memory.base_ptr() as usize).unwrap();
        let to = enter(&mut ctx, CODE, CODE, t);
        (to, ctx.memory.read::<u32>(DATA + 8))
    });
    (rx.recv().unwrap(), thread)
}

/// Wait until the thread is at its loop (its `mov [DATA+4], 1` has run). It can't have
/// returned: nothing has written the word that ends the loop.
fn at_the_loop(mem: usize, thread: &std::thread::JoinHandle<(u32, u32)>) {
    let started = std::time::Instant::now();
    while word(mem, DATA + 4).load(Ordering::SeqCst) != 1 {
        assert!(!thread.is_finished(), "the thread ended before its loop");
        assert!(
            started.elapsed() < LIMIT,
            "the thread never got to its loop"
        );
        std::thread::yield_now();
    }
}

/// How long a thread gets to reach its loop, and the loop to see the write that ends it: only
/// one that never does takes this long, however busy the host is.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// What `thread` returned, once its loop can end.
fn returned(thread: std::thread::JoinHandle<(u32, u32)>, name: &str) -> (u32, u32) {
    let started = std::time::Instant::now();
    while !thread.is_finished() {
        assert!(started.elapsed() < LIMIT, "{name}: the loop never ended");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    thread.join().unwrap()
}

/// Executed: a loop that only another thread's write ends. The thread is in the loop (its
/// `mov [DATA+4], 1` has run) before the write, and no request is pending, so nothing but the
/// loop's own load can see the write. No step but LIMIT goes by a clock: each waits for an event
/// that has to come. Control: `the_barrier_keeps_each_access_in_its_loop`, "waits without a
/// barrier" (the load is made once, before the loop: this thread would never end).
#[test]
fn a_wait_ends_on_another_threads_write() {
    let _serial = crate::tests_exec::serial();
    // Each loop, and what the other thread writes at DATA to end it: the word set, the lock
    // let go.
    for (name, body, loads, write) in [("waits", waits(), 1, 1), ("locked", locked(), 2, 0)] {
        let Some(m) = loaded(name, &body, (loads, 0)) else {
            return;
        };
        assert_eq!(unsafe { *m.requests }, 0);
        let (mem, thread) = start_thread(m.fns[0]);
        at_the_loop(mem, &thread);
        word(mem, DATA).store(write, Ordering::SeqCst);
        assert_eq!(returned(thread, name).0, DONE, "{name}");
    }
}

/// What a loop has at its head: nothing, the turn mode's counted check (ir::Op::Spin(false)),
/// its hand-over every round (ir::Op::Spin(true), for `pause`), or the parallel mode's barrier.
#[derive(Clone, Copy, PartialEq)]
enum Head {
    Bare,
    Counted,
    Every,
    Barrier,
}

/// `body` at `pc`, lowered with `head` at each of its loop heads.
fn lowered_with(body: &Asm, pc: u32, head: Head) -> ir::Region {
    let blocks = blocks_of(&assemble(body, pc, "lowered_with"), pc, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let heads: HashSet<u32> = blocks
        .iter()
        .flat_map(|(_, v)| v)
        .filter(|i| i.op0_kind() == iced_x86::OpKind::NearBranch32 && !i.is_call_near())
        .filter(|i| i.near_branch32() <= i.ip32())
        .map(|i| i.near_branch32())
        .collect();
    let formed = front::tcfn::form(pc, &refs).unwrap();
    let formed = match head {
        Head::Bare => formed,
        Head::Barrier => formed.with_barriers(heads),
        Head::Counted => formed.with_spins(heads.into_iter().map(|h| (h, false)).collect()),
        Head::Every => formed.with_spins(heads.into_iter().map(|h| (h, true)).collect()),
    };
    front::tcfn::lower(&formed).0
}

/// The function a leaf wait's caller calls.
const LEAF: u32 = CODE + SPAN;

/// A wait for the word at DATA of which a part is in the leaf at LEAF: whether the loop that
/// waits is the caller's or the leaf's, and what tc's judges (func.rs spin_heads and
/// barrier_heads; tc's tests_spincall.rs has the same shapes) put at their loop heads.
struct LeafWait {
    what: &'static str,
    caller: Asm,
    leaf: Asm,
    callers: bool,
    heads: (Head, Head),
}

impl LeafWait {
    /// The control: the loop that waits has nothing at its head.
    fn without(&self) -> (Head, Head) {
        match self.callers {
            true => (Head::Bare, self.heads.1),
            false => (self.heads.0, Head::Bare),
        }
    }

    /// The caller's module, with the leaves tc lets it take in, and the leaf's own.
    fn modules(&self, (caller, leaf): (Head, Head), form: Form) -> Vec<String> {
        let leaf = lowered_with(&self.leaf, LEAF, leaf);
        let mut caller = lowered_with(&self.caller, CODE, caller);
        if self.heads.0 == Head::Barrier {
            // Entered in the loop, the stack could be anywhere (`polls_apart`).
            caller.entries.retain(|e| e.0 == CODE);
        }
        linked(&[&caller, &leaf], form)
    }
}

/// How a module of tc's keeps the guest's registers between functions: in the state, for a target
/// without a register form, or in host registers, as x86-64 has them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Portable,
    Registers,
}

const FORMS: [Form; 2] = [Form::Portable, Form::Registers];

impl Form {
    /// The symbol of a function's code.
    fn body(self, pc: u32) -> String {
        match self {
            Form::Portable => format!("t_{pc:x}"),
            Form::Registers => format!("tr_{pc:x}"),
        }
    }
}

/// `regions` as tc writes them: a module for each, whether another has a copy of it or not
/// (tcir.rs `modules`). A call that stays enters the callee's own module without its C entry.
fn linked(regions: &[&ir::Region], form: Form) -> Vec<String> {
    let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, *r)).collect();
    let mut plan = llvm::Indirect::default();
    if form == Form::Registers {
        plan.registers = Some(&crate::calls::X86_64);
    }
    let callee = |pc: u32| Some(format!("tcc_{pc:x}"));
    let texts = regions.iter().map(|r| {
        let (portable, native) = llvm::module_tc_linked(r, &by_pc, &callee, &plan);
        match form {
            Form::Portable => portable,
            Form::Registers => native.expect("the form is on"),
        }
    });
    texts.collect()
}

/// The modules of `linked` loaded together, with the runtime's stubs.
fn load_linked(texts: &[String], stubs: &str, name: &str) -> Option<Loaded> {
    let mut modules: Vec<&str> = texts.iter().map(String::as_str).collect();
    modules.push(stubs);
    load_modules(&modules, name, &[CODE])
}

/// The lines of `ll` that define a function of the leaf at LEAF, whatever its form's name for it.
fn leaf_copies(ll: &str) -> Vec<&str> {
    let name = format!("_{LEAF:x}(");
    let defines = |l: &&str| l.starts_with("define ") && l.contains(&name);
    ll.lines().filter(defines).collect()
}

/// The calls of the leaf at LEAF among `lines`: by its C entry, by its code or by the code of a
/// private copy. (`tm_`, where a plan of a copy's own doesn't hold, isn't one: the copy is in.)
fn leaf_calls<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let names = ["tcc", "t", "tr", "tl"].map(|n| format!("@{n}_{LEAF:x}("));
    lines
        .filter(|l| l.contains("call ") && names.iter().any(|n| l.contains(n)))
        .collect()
}

/// `waits` after six forks: more blocks than a leaf with an entry of its own may have
/// (llvm_leaf.rs GUARDED_BLOCKS), so only the rule for integer leaves takes it in.
fn waits_after_forks() -> Asm {
    b(|a| {
        for bit in 0..6 {
            let mut next = a.create_label();
            a.test(ecx, 1 << bit)?;
            a.jz(next)?;
            a.add(edx, bit + 1)?;
            a.set_label(&mut next)?;
        }
        let mut again = a.create_label();
        a.mov(dword_ptr(DATA + 4), 1)?;
        a.set_label(&mut again)?;
        a.cmp(dword_ptr(DATA), 0)?;
        a.je(again)?;
        a.ret()
    })
}

fn leaf_waits() -> Vec<LeafWait> {
    // call LEAF; ret
    let calls = || {
        b(|a| {
            a.call(LEAF as u64)?;
            a.ret()
        })
    };
    // mov [DATA+4],1; again: call LEAF; test eax,eax; je again; ret
    let polls = || {
        b(|a| {
            let mut again = a.create_label();
            a.mov(dword_ptr(DATA + 4), 1)?;
            a.set_label(&mut again)?;
            a.call(LEAF as u64)?;
            a.test(eax, eax)?;
            a.je(again)?;
            a.ret()
        })
    };
    // The same on a stack at a known place. The call stores its return address every round, and as
    // long as LLVM can't tell that place from DATA it reads the word again without a barrier too.
    let polls_apart = || {
        b(|a| {
            let mut again = a.create_label();
            a.mov(dword_ptr(DATA + 4), 1)?;
            a.mov(esi, esp)?;
            a.mov(esp, DATA + 256)?;
            a.set_label(&mut again)?;
            a.call(LEAF as u64)?;
            a.test(eax, eax)?;
            a.je(again)?;
            a.mov(esp, esi)?;
            a.ret()
        })
    };
    // mov eax,[DATA]; ret
    let asks = || {
        b(|a| {
            a.mov(eax, dword_ptr(DATA))?;
            a.ret()
        })
    };
    // Asks at most three times: its count of rounds is from 0 again at each call.
    let tries = || {
        b(|a| {
            let (mut again, mut out) = (a.create_label(), a.create_label());
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(DATA))?;
            a.test(eax, eax)?;
            a.jne(out)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.set_label(&mut out)?;
            a.ret()
        })
    };
    // The words at DATA and DATA+8 in a counted loop, which has no check and no barrier.
    let sums = || {
        b(|a| {
            let mut again = a.create_label();
            a.xor(eax, eax)?;
            a.mov(edx, DATA)?;
            a.set_label(&mut again)?;
            a.or(eax, dword_ptr(edx))?;
            a.add(edx, 8)?;
            a.cmp(edx, DATA + 16)?;
            a.jne(again)?;
            a.ret()
        })
    };
    use Head::*;
    let wait = |what, caller, leaf, callers, heads| LeafWait {
        what,
        caller,
        leaf,
        callers,
        heads,
    };
    vec![
        wait("the leaf waits", calls(), waits(), false, (Bare, Counted)),
        wait(
            "an integer leaf waits",
            calls(),
            waits_after_forks(),
            false,
            (Bare, Counted),
        ),
        wait("turns, asks once", polls(), asks(), true, (Counted, Bare)),
        wait(
            "turns, asks thrice",
            polls(),
            tries(),
            true,
            (Counted, Counted),
        ),
        wait("turns, two words", polls(), sums(), true, (Counted, Bare)),
        wait(
            "parallel, asks once",
            polls_apart(),
            asks(),
            true,
            (Barrier, Bare),
        ),
        wait(
            "parallel, two words",
            polls_apart(),
            sums(),
            true,
            (Barrier, Bare),
        ),
    ]
}

/// The thread of `m` runs to its loop; this one then writes the word that ends the loop: where
/// threads take turns (`turns`; winapi gil.rs) only once the other has handed its turn over
/// (`tcir_spin`), as nothing else lets a writer run. Whether the function has returned within
/// `limit`.
fn ends(m: &Loaded, enter: Enter, turns: bool, limit: std::time::Duration) -> bool {
    let handed = unsafe { &*(m.spins as *const AtomicU32) };
    handed.store(0, Ordering::SeqCst);
    let (mem, thread) = start_thread_by(enter, m.fns[0]);
    at_the_loop(mem, &thread);
    let started = std::time::Instant::now();
    let soon = || {
        std::thread::sleep(std::time::Duration::from_millis(1));
        started.elapsed() < limit
    };
    while turns && handed.load(Ordering::SeqCst) == 0 {
        assert!(!thread.is_finished(), "ended before its word was written");
        if !soon() {
            return false;
        }
    }
    word(mem, DATA).store(1, Ordering::SeqCst);
    while !thread.is_finished() {
        if !soon() {
            return false;
        }
    }
    assert_eq!(thread.join().unwrap().0, DONE);
    true
}

/// A wait goes on handing its turn over, and reading its word again, when the leaf it is made
/// with is copied into the caller (llvm_leaf.rs): the loop that waits is the leaf's own, or it
/// is the caller's, and then the optimised text has no call left in it but the hand-over's.
/// Each runs on a thread that another thread's write ends, the leaf that waits also by the
/// short way in (`runtime::tcir::call_leaf`).
///
/// The controls: the same without what the waiting loop has at its head. Where threads take turns
/// each is in a child of this binary that watches its thread for two seconds (they only bound how
/// long it is watched: it can't end) and exits around it. In parallel such a loop ends or not as
/// LLVM has moved its load, so there the control is of the text (`no_fence_in_loops`).
#[test]
fn a_wait_with_an_inlined_leaf_ends() {
    const CONTROL: &str = "TCX_LEAF_WAIT_CONTROL";
    let control = control_of(CONTROL);
    let name = "a_wait_with_an_inlined_leaf_ends";
    let _serial = crate::tests_exec::serial();
    let stubs = stubs(&BTreeSet::from([LEAF]));
    let turns = |w: &LeafWait| w.heads.0 != Head::Barrier;
    let all = leaf_waits();
    if let Some(n) = control {
        let w = &all[n / 2];
        let texts = w.modules(w.without(), FORMS[n % 2]);
        watched(CONTROL, &texts, &stubs);
    }
    for (w, form) in all.iter().flat_map(|w| FORMS.map(|f| (w, f))) {
        let texts = w.modules(w.heads, form);
        let what = format!("{}, {form:?}", w.what);
        let copies = leaf_copies(&texts[0]);
        if form == Form::Portable {
            // Portable mode keeps private alwaysinline copies for single-module inlining.
            assert!(!copies.is_empty(), "{what}: no copy:\n{}", texts[0]);
            for l in copies {
                assert!(l.contains("internal ") && l.contains("alwaysinline"), "{l}");
            }
            let Some(text) = optimised(&texts[0], "x86_64", name) else {
                return;
            };
            let looped = in_loops(&text, &form.body(CODE));
            let has = |s: &str| looped.iter().any(|l| l.contains(s));
            assert!(!looped.is_empty(), "{what}: no loop in the caller:\n{text}");
            let calls = leaf_calls(looped.iter().map(String::as_str));
            assert!(
                calls.is_empty(),
                "{what}: the leaf isn't in its caller: {calls:?}\n{text}"
            );
            // The barrier's own load of the request word is none of the program's.
            let reads =
                |l: &String| l.contains(" = load ") && !l.contains("@tcir_safepoint_requests");
            assert!(
                looped.iter().any(reads),
                "{what}: nothing read in the loop:\n{text}"
            );
            let head = ["call void @tcir_spin()", FENCE.trim()][!turns(w) as usize];
            assert!(has(head), "{what}: no {head} in the loop:\n{text}");
        } else {
            // Register bodies rely on ThinLTO for cross-module inlining, not @tl_ copies.
            assert!(copies.is_empty(), "{what}: unexpected copy:\n{}", texts[0]);
        }
        let Some(m) = load_linked(&texts, &stubs, name) else {
            return;
        };
        let ended = ends(&m, runtime::tcir::enter, turns(w), LIMIT);
        assert!(ended, "{what}: never ended");
        if !turns(w) && (form == Form::Portable || w.callers) {
            no_fence_in_loops(&w.modules(w.without(), form)[0], &form.body(CODE), &what);
        }
    }
    let alone = lowered_with(&waits(), CODE, Head::Counted);
    assert!(llvm::tc_return_leaf(&alone));
    let Some(m) = load(
        &llvm::module_tc(&[&alone], &|_| None),
        &stubs,
        name,
        &[CODE],
    ) else {
        return;
    };
    assert!(ends(&m, runtime::tcir::call_leaf, true, LIMIT), "call_leaf");
    for (n, w) in all.iter().enumerate().filter(|(_, w)| turns(w)) {
        for (k, form) in FORMS.iter().enumerate() {
            let what = format!("{}, {form:?}", w.what);
            goes_on(name, CONTROL, 2 * n + k, &what);
        }
    }
}

/// The control this process is a child for (`goes_on`), by env var `control`. Such a child ends
/// itself after LIMIT, whatever it is at by then, its setup included; its test's first step.
fn control_of(control: &str) -> Option<usize> {
    let n = std::env::var(control).ok()?;
    std::thread::spawn(|| {
        std::thread::sleep(LIMIT);
        eprintln!("the control's child took too long");
        std::process::exit(3);
    });
    Some(n.parse().unwrap())
}

/// The parallel mode's control: without the barrier nothing in the optimised loops of `func`
/// makes LLVM read a word again, whether it does or not.
fn no_fence_in_loops(ll: &str, func: &str, what: &str) {
    let Some(text) = optimised(ll, "x86_64", what) else {
        return;
    };
    let looped = in_loops(&text, func);
    assert!(
        !looped.is_empty(),
        "{what}: the control has no loop:\n{text}"
    );
    let fence = looped.iter().any(|l| l.contains(FENCE.trim()));
    assert!(!fence, "{what}: a fence without a barrier:\n{text}");
}

/// A control's child (`control_of`): whether the wait in `texts`, of threads that take turns, ends
/// in the two seconds it is watched for.
fn watched(control: &str, texts: &[String], stubs: &str) -> ! {
    let m = load_linked(texts, stubs, control).unwrap();
    let watched = std::time::Duration::from_secs(2);
    let ended = ends(&m, runtime::tcir::enter, true, watched);
    println!("{control} {}", if ended { "ended" } else { "waiting" });
    std::process::exit(0);
}

/// Runs control `n` of test `name` in a child (`watched`): it must not end.
fn goes_on(name: &str, control: &str, n: usize, what: &str) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--nocapture"])
        .env(control, n.to_string())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(&format!("{control} waiting")),
        "{what}: the control: {}\n{text}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A wait in the middle of a block of tc's that runs on past a call (deusex-web issue 3037; tc's
/// tests_looplist.rs hidden_loop): `mov [DATA+4],1; call LEAF; again: cmp [DATA],0; je again`,
/// then `ret`. tc has a block at `again` too, which stops before the `je`, so only the front
/// end's blocks show the loop. With what tc puts at its head (func.rs pieces) it ends on another
/// thread's write, in both modes; the controls, with nothing there, don't.
#[test]
fn a_wait_behind_a_call_in_a_block_ends() {
    const CONTROL: &str = "TCX_HIDDEN_WAIT_CONTROL";
    let control = control_of(CONTROL);
    let name = "a_wait_behind_a_call_in_a_block_ends";
    let _serial = crate::tests_exec::serial();
    let body = b(|a| {
        let mut again = a.create_label();
        a.mov(dword_ptr(DATA + 4), 1)?;
        a.call(LEAF as u64)?;
        a.set_label(&mut again)?;
        a.cmp(dword_ptr(DATA), 0)?;
        a.je(again)?;
        a.ret()
    });
    let code: Vec<iced_x86::Instruction> = blocks_of(&assemble(&body, CODE, name), CODE, &[])
        .into_iter()
        .flat_map(|(_, v)| v)
        .collect();
    let [_, call, cmp, je, ret] = code[..] else {
        panic!("{code:?}")
    };
    let again = call.next_ip32();
    assert_eq!((cmp.ip32(), je.near_branch32()), (again, again));
    let blocks = [
        (CODE, &code[..4]),
        (again, &code[2..3]),
        (ret.ip32(), &code[4..]),
    ];
    let leaf = lowered_with(&b(|a| a.ret()), LEAF, Head::Bare);
    let modules = |head: Head, form: Form| {
        let f = front::tcfn::form(CODE, &blocks).unwrap();
        let f = match head {
            Head::Bare => f,
            Head::Barrier => f.with_barriers(HashSet::from([again])),
            head => f.with_spins(HashMap::from([(again, head == Head::Every)])),
        };
        let mut r = front::tcfn::lower(&f).0;
        // Entered in the loop, the stack could be anywhere (`polls_apart`).
        r.entries.retain(|e| e.0 == CODE);
        linked(&[&r, &leaf], form)
    };
    let stubs = stubs(&BTreeSet::from([LEAF]));
    let modes = [
        ("turns", Head::Counted, true),
        ("parallel", Head::Barrier, false),
    ];
    if let Some(n) = control {
        watched(CONTROL, &modules(Head::Bare, FORMS[n]), &stubs);
    }
    for (what, head, turns) in modes {
        for (k, form) in FORMS.into_iter().enumerate() {
            let what = format!("{what}, {form:?}");
            let texts = modules(head, form);
            let Some(text) = optimised(&texts[0], "x86_64", name) else {
                return;
            };
            let sign = ["call void @tcir_spin()", FENCE.trim()][!turns as usize];
            let looped = in_loops(&text, &form.body(CODE));
            let has = looped.iter().any(|l| l.contains(sign));
            assert!(has, "{what}: no {sign} in the loop:\n{text}");
            let Some(m) = load_linked(&texts, &stubs, name) else {
                return;
            };
            let ended = ends(&m, runtime::tcir::enter, turns, LIMIT);
            assert!(ended, "{what}: never ended");
            match turns {
                true => goes_on(name, CONTROL, k, &what),
                false => no_fence_in_loops(&modules(Head::Bare, form)[0], &form.body(CODE), &what),
            }
        }
    }
}

/// A leaf whose loop hands over every round (`pause`), or has the parallel mode's barrier, stays
/// a call, a small one and one that only the rule for integer leaves would take. (A call in the
/// loop of a caller keeps nothing in registers over it.) What tells the two apart is who has the
/// leaf's code: a call to a private copy, which LLVM always takes in, is in tc's text as well.
#[test]
fn a_leaf_with_a_pause_or_a_barrier_stays_a_call() {
    let leaves: [(&'static str, fn() -> Asm); 2] =
        [("small", waits), ("larger", waits_after_forks)];
    for (what, leaf) in leaves {
        for (head, taken) in [
            (Head::Counted, true),
            (Head::Every, false),
            (Head::Barrier, false),
        ] {
            let w = LeafWait {
                what,
                caller: b(|a| {
                    a.call(LEAF as u64)?;
                    a.ret()
                }),
                leaf: leaf(),
                callers: false,
                heads: (Head::Bare, head),
            };
            for form in FORMS {
                let texts = w.modules(w.heads, form);
                let ll = &texts[0];
                let copies = leaf_copies(ll);
                let expect_copy = form == Form::Portable && taken;
                assert_eq!(!copies.is_empty(), expect_copy, "{what}, {form:?}:\n{ll}");
                let private = |l: &&str| l.contains("internal ") && l.contains("alwaysinline");
                assert!(copies.iter().all(private), "{what}, {form:?}: {copies:?}");
                // Called either way, the copy or the leaf's own module, which has it public.
                assert!(
                    !leaf_calls(ll.lines()).is_empty(),
                    "{what}, {form:?}:\n{ll}"
                );
                let own = leaf_copies(&texts[1]);
                assert!(!own.is_empty() && !own.iter().any(private), "{own:?}");
            }
        }
    }
}

/// The page side of `a_wait_ends_on_another_threads_write_in_wasm`: the module's function on a
/// worker, with shared memory; at its loop, this thread writes the word. Prints "ended" when the
/// function returns, "waiting" when it hasn't after the given time.
const WASM_THREADS: &str = r#"
const { Worker, isMainThread, workerData, parentPort } = require('worker_threads');
if (!isMainThread) {
  const { mod, memory, st, mem, pc } = workerData;
  const i = new WebAssembly.Instance(mod, { env: { memory } });
  i.exports['t_' + pc.toString(16)](st, mem, pc);
  parentPort.postMessage('ended');
} else {
  const [file, pages, st, mem, pc, data, write, wait] =
    process.argv.slice(2).map((x, n) => (n ? Number(x) : x));
  const memory = new WebAssembly.Memory({ initial: pages, maximum: pages, shared: true });
  const mod = new WebAssembly.Module(require('fs').readFileSync(file));
  const w = new Worker(__filename, { workerData: { mod, memory, st, mem, pc } });
  const words = new Int32Array(memory.buffer);
  const done = (s) => { console.log(s); process.exit(0); };
  w.on('message', done);
  w.on('error', (e) => { console.error(e); process.exit(1); });
  const poll = () => {
    if (Atomics.load(words, (mem + data + 4) >> 2) !== 1) return setTimeout(poll, 1);
    Atomics.store(words, (mem + data) >> 2, write);
    setTimeout(() => done('waiting'), wait);
  };
  poll();
}
"#;

/// The same under wasm, as a browser runs it: the function on a worker, the write from the
/// thread that started it. With the barrier it ends. The control, without: LLVM has read the
/// word before the loop, and the function never sees the write. (The time in the control only
/// bounds how long it is watched: it can't end, however long that is.)
#[test]
fn a_wait_ends_on_another_threads_write_in_wasm() {
    let name = "a_wait_ends_on_another_threads_write_in_wasm";
    let (Some(opt), Some(llc), Some(lld)) = (tool("opt"), tool("llc"), tool("rust-lld")) else {
        eprintln!("{name}: no llvm-tools in the toolchain; skipped");
        return;
    };
    let run = |c: &mut std::process::Command| {
        let o = c.output().unwrap_or_else(|e| panic!("{name}: {c:?}: {e}"));
        let text = String::from_utf8_lossy(&o.stdout).trim().to_owned();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            o.status.success(),
            "{name}: {c:?}: {}\n{text}\n{err}",
            o.status
        );
        text
    };
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("{name}: no node; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("theseus-tcexec-wait-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let js = dir.join("threads.js");
    std::fs::write(&js, WASM_THREADS).unwrap();
    let target = "wasm32-unknown-unknown";
    let object = |stem: &str, ll: &str| {
        let (src, bc, obj) = (
            dir.join(format!("{stem}.ll")),
            dir.join(format!("{stem}.bc")),
            dir.join(format!("{stem}.o")),
        );
        std::fs::write(&src, ll).unwrap();
        let (opt_args, llc_args) = flags(target, ll);
        run(std::process::Command::new(&opt)
            .args(opt_args)
            .arg("-o")
            .arg(&bc)
            .arg(&src));
        run(std::process::Command::new(&llc)
            .args(llc_args)
            .arg("-o")
            .arg(&obj)
            .arg(&bc));
        obj
    };
    let stubs = object("stubs", &stubs(&BTreeSet::new()));
    // The guest's megabyte after the module's own data and stack, then the CPU state.
    const PAGES: u32 = 64;
    let (mem, st) = (0x20_0000u32, 0x30_0000u32);
    for (body, what, write) in [(waits(), "waits", 1), (locked(), "locked", 0)] {
        for barriers in [true, false] {
            let stem = format!("{what}-{barriers}");
            let code = object(&stem, &emit(&body, what, barriers).0);
            let wasm = dir.join(format!("{stem}.wasm"));
            run(std::process::Command::new(&lld)
                .args([
                    "-flavor",
                    "wasm",
                    "--no-entry",
                    "--import-memory",
                    "--shared-memory",
                ])
                .arg(format!("--initial-memory={}", PAGES << 16))
                .arg(format!("--max-memory={}", PAGES << 16))
                .arg(format!("--export=t_{CODE:x}"))
                .arg("-o")
                .arg(&wasm)
                .args([&code, &stubs]));
            let args = [
                PAGES,
                st,
                mem,
                CODE,
                DATA,
                write,
                if barriers {
                    LIMIT.as_millis() as u32
                } else {
                    2000
                },
            ];
            let got = run(std::process::Command::new("node")
                .arg(&js)
                .arg(&wasm)
                .args(args.map(|x| x.to_string())));
            assert_eq!(got, if barriers { "ended" } else { "waiting" }, "{stem}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The suspended thread's safepoint (`parks`): how many times it was reached, and whether the
/// thread may go on.
static PARKED: (Mutex<(u32, bool)>, Condvar) = (Mutex::new((0, false)), Condvar::new());

/// What the stubs' `tcir_safepoint` calls in `a_call_free_loop_stops_for_a_suspend`: as
/// winapi's hook (gil.rs safepoint), the thread waits here until it is resumed.
extern "C" fn parks() {
    let mut state = PARKED.0.lock().unwrap_or_else(|e| e.into_inner());
    state.0 += 1;
    PARKED.1.notify_all();
    while !state.1 {
        state = PARKED.1.wait(state).unwrap_or_else(|e| e.into_inner());
    }
}

/// Executed: SuspendThread on a thread in a loop with no call (kernel32 raises the request
/// word and waits for the thread to reach a safepoint). The loop's barrier sees the word and
/// calls the safepoint, where the thread stays until it is resumed: its round count doesn't
/// move meanwhile. Then the word that ends the loop is written, the request withdrawn and the
/// thread resumed: it reaches no second safepoint and returns. Control:
/// `the_barrier_text` (no call without a barrier: the wait for the safepoint below would
/// never end) and `the_barrier_checks_fail_without_the_barriers`.
#[test]
fn a_call_free_loop_stops_for_a_suspend() {
    let _serial = crate::tests_exec::serial();
    let Some(m) = loaded("a_call_free_loop_stops_for_a_suspend", &counts(), (2, 1)) else {
        return;
    };
    *PARKED.0.lock().unwrap_or_else(|e| e.into_inner()) = (0, false);
    unsafe { *m.safepoint = parks as *const () as usize };
    let requests = unsafe { &*(m.requests as *const AtomicU32) };
    let (mem, thread) = start_thread(m.fns[0]);
    at_the_loop(mem, &thread);
    // SuspendThread.
    requests.store(1, Ordering::SeqCst);
    let asked = std::time::Instant::now();
    let mut state = PARKED.0.lock().unwrap_or_else(|e| e.into_inner());
    while state.0 == 0 {
        // The interval only bounds how late a thread that left its loop is noticed.
        assert!(!thread.is_finished(), "the thread left its loop");
        assert!(asked.elapsed() < LIMIT, "the thread never stopped");
        let wait = std::time::Duration::from_millis(50);
        state = PARKED
            .1
            .wait_timeout(state, wait)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    drop(state);
    // Stopped: between two looks, with the other threads given the processor, no round runs.
    let rounds = word(mem, DATA + 8).load(Ordering::SeqCst);
    for _ in 0..100 {
        std::thread::yield_now();
    }
    assert_eq!(word(mem, DATA + 8).load(Ordering::SeqCst), rounds);
    // The loop's end, then ResumeThread.
    word(mem, DATA).store(1, Ordering::SeqCst);
    requests.store(0, Ordering::SeqCst);
    let mut state = PARKED.0.lock().unwrap_or_else(|e| e.into_inner());
    state.1 = true;
    PARKED.1.notify_all();
    drop(state);
    let (to, counted) = returned(thread, "a_call_free_loop_stops_for_a_suspend");
    assert_eq!(to, DONE);
    // The barrier is the head's first code: the round it stopped in ran after the resume, and
    // was the last.
    assert_eq!(counted, rounds + 1);
    assert_eq!(PARKED.0.lock().unwrap_or_else(|e| e.into_inner()).0, 1);
}

/// A function with a barrier at each of its loop heads (tests_tcexec_fns.rs `Fun::barrier`).
fn barrier(name: &str, body: Asm) -> Fun {
    Fun {
        barrier: true,
        ..fun(name, body, vec![])
    }
}

/// The executed cases: loops whose every head has a barrier, with a request pending in every
/// run, so each barrier calls the safepoint (tests_tcexec_fns.rs `Watch`), which also adds 1
/// to the word at POKED, as another thread might between any two rounds.
fn cases() -> Vec<Fun> {
    vec![
        barrier("a store each round", publishes()),
        // The exit word is the count's own low bits: every run ends.
        barrier(
            "a read-modify-write each round",
            b(|a| {
                let mut again = a.create_label();
                a.set_label(&mut again)?;
                a.inc(dword_ptr(DATA + 8))?;
                a.test(dword_ptr(DATA + 8), 7)?;
                a.jne(again)?;
                a.ret()
            }),
        ),
        // A copy loop a range plan would take whole (rep-movs shaped).
        barrier(
            "a byte copy",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 24)?;
                a.set_label(&mut again)?;
                a.mov(al, byte_ptr(esi))?;
                a.mov(byte_ptr(edi), al)?;
                a.inc(esi)?;
                a.inc(edi)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
        ),
        // A sum over memory (a reduction plan's shape), stored as it goes.
        barrier(
            "a running sum",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 16)?;
                a.xor(eax, eax)?;
                a.set_label(&mut again)?;
                a.add(eax, dword_ptr(esi + ecx * 4 - 4))?;
                a.mov(dword_ptr(DATA + 0x80), eax)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
        ),
        // Two loops, one inside the other: a barrier each, the inner one's every inner round.
        barrier(
            "nested loops",
            b(|a| {
                let mut outer = a.create_label();
                let mut inner = a.create_label();
                a.mov(ebx, 3)?;
                a.set_label(&mut outer)?;
                a.mov(ecx, 5)?;
                a.set_label(&mut inner)?;
                a.add(dword_ptr(DATA + 12), ecx)?;
                a.dec(ecx)?;
                a.jnz(inner)?;
                a.mov(dword_ptr(DATA + 16), ebx)?;
                a.dec(ebx)?;
                a.jnz(outer)?;
                a.ret()
            }),
        ),
        // Two backward branches to one head: one barrier, run from either.
        barrier(
            "two back edges",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 9)?;
                a.set_label(&mut again)?;
                a.mov(dword_ptr(DATA + 20), ecx)?;
                a.dec(ecx)?;
                a.test(ecx, 1)?;
                a.jnz(again)?;
                a.add(dword_ptr(DATA + 24), 2)?;
                a.test(ecx, ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
        ),
        // The head is the function's own first block: its barrier runs at entry too.
        barrier(
            "the entry is the head",
            b(|a| {
                let mut again = a.create_label();
                a.set_label(&mut again)?;
                a.add(dword_ptr(DATA + 28), 3)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
        ),
        // The other thread's word, read every round at its fixed address: ten different values.
        barrier(
            "a word that changes each round",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 10)?;
                a.xor(eax, eax)?;
                a.set_label(&mut again)?;
                a.add(eax, dword_ptr(POKED))?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.mov(dword_ptr(DATA + 0x40), eax)?;
                a.ret()
            }),
        ),
        // The same through a pointer.
        barrier(
            "a pointed-to word that changes each round",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 10)?;
                a.xor(eax, eax)?;
                a.set_label(&mut again)?;
                a.add(eax, dword_ptr(esi + (POKED - DATA)))?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.mov(dword_ptr(DATA + 0x44), eax)?;
                a.ret()
            }),
        ),
        // A wait for the other thread's fifth write: five rounds (and at most fifty, so a
        // function that read the word once would end too, elsewhere).
        barrier(
            "a wait for the fifth write",
            b(|a| {
                let mut again = a.create_label();
                let mut out = a.create_label();
                a.mov(ebx, dword_ptr(POKED))?;
                a.add(ebx, 5)?;
                a.mov(ecx, 50)?;
                a.set_label(&mut again)?;
                a.inc(dword_ptr(DATA + 0x48))?;
                a.cmp(dword_ptr(POKED), ebx)?;
                a.je(out)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.set_label(&mut out)?;
                a.ret()
            }),
        ),
        // A loop left through a second exit in its middle.
        barrier(
            "an exit in the middle",
            b(|a| {
                let mut again = a.create_label();
                let mut out = a.create_label();
                a.mov(ecx, 12)?;
                a.set_label(&mut again)?;
                a.mov(dword_ptr(DATA + 32), ecx)?;
                a.cmp(ecx, ebx)?;
                a.je(out)?;
                a.mov(dword_ptr(DATA + 36), ecx)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.set_label(&mut out)?;
                a.ret()
            }),
        ),
    ]
}

/// Executed, both outputs, the scheduler's two modes: as many safepoints as the x86 code runs
/// loop heads, at each one the guest's memory is what the x86 code has made it by then (every
/// earlier round's stores), and the code goes on with what the safepoint wrote (every later
/// load is made).
#[test]
fn each_round_reaches_the_barrier_with_its_stores_made() {
    for native_sse in [false, true] {
        check_target(
            "each_round_reaches_the_barrier_with_its_stores_made",
            cases(),
            6,
            &Hooks {
                prep: &|k, ctx| ctx.cpu.regs.ebx = [0, 7, 3][k % 3],
                ..Hooks::none()
            },
            native_sse,
            |ll| {
                // One barrier per head.
                assert_eq!(ll.matches(FENCE).count(), 12, "{ll}");
                assert_eq!(ll.matches(SAFEPOINT).count(), 12, "{ll}");
            },
        );
    }
}

/// The control of `each_round_reaches_the_barrier_with_its_stores_made`: each of the same
/// cases, lowered without its barriers, reaches no safepoint, and the check says so.
#[test]
fn the_barrier_checks_fail_without_the_barriers() {
    if tool("opt").is_none() || tool("llc").is_none() {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    }
    for case in cases() {
        let name = case.name.clone();
        BARRIERS_DROPPED.set(true);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check_target(
                "the_barrier_checks_fail_without_the_barriers",
                [case],
                1,
                &Hooks::none(),
                false,
                |_| {},
            )
        }));
        BARRIERS_DROPPED.set(false);
        let Err(panic) = run else {
            panic!("{name}: passed without its barrier")
        };
        let text = panic
            .downcast_ref::<String>()
            .unwrap_or_else(|| panic!("{name}: another panic"));
        assert!(
            text.contains("loop barriers: 0 safepoints, the interpreter ran loop heads"),
            "{name}: {text}"
        );
    }
}

/// The loop shapes the lowering has a plan for (deusex-web issue 3022), each by its own test in
/// the corpus: the plan's name in llvm*.rs, then the tests whose cases have that shape.
const IDIOMS: &[(&str, &[&str])] = &[
    (
        "lookup_loop",
        &[
            "tc_byte_lookup_loop_entry",
            "descending_byte_lookup_bases",
            "indexed_dword_loop_entries",
            "unrolled_byte_lookup_displacements",
        ],
    ),
    ("bounded_copy", &["bounded_copy_prefix"]),
    (
        "scan",
        &[
            "zero_byte_scan",
            "zero_byte_copy",
            "word_scan_prefix",
            "paired_word_scan",
            "signed_vector_copy_prefix",
        ],
    ),
    // llvm_body.rs: the x87 stack in local doubles over the whole loop.
    (
        "the static x87 plan",
        &[
            "tc_x87_repeated_countdown",
            "a_repeated_nested_countdown",
            "spilled_matrix_rows",
            "counted_dot_remainder_dispatch",
            "tc_balanced_x87_integer_fill",
            "tc_x87_independent_sums",
        ],
    ),
];

/// The `IDIOMS` tests run in a child of this test binary as a sweep (tests_tcexec_fns.rs
/// check_target, TCX_BARRIER_SWEEP=`sweep`): every case with a barrier at each of its loop
/// heads and a request pending. Per test: its modules' loop heads, and the cases whose
/// safepoints weren't the interpreter's loop heads with the interpreter's memory at each.
fn idiom_sweep(sweep: &str, dropped: bool) -> HashMap<&'static str, (usize, Vec<String>)> {
    let names: Vec<&'static str> = IDIOMS.iter().flat_map(|(_, t)| t.iter().copied()).collect();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(&names)
        .args(["--nocapture", "--test-threads", "4"])
        .env("TCX_BARRIER_SWEEP", sweep)
        .env_remove("TCX_BARRIER_SWEEP_DROP");
    if dropped {
        child.env("TCX_BARRIER_SWEEP_DROP", "1");
    }
    let out = child.output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "sweep {sweep}, dropped {dropped}: the tests' own results:\n{text}"
    );
    let mut seen: HashMap<&'static str, (usize, Vec<String>)> = HashMap::new();
    for line in text.lines() {
        let (fail, rest) = match line.strip_prefix("BARRIER_SWEEP_FAIL ") {
            Some(rest) => (true, rest),
            None => match line.strip_prefix("BARRIER_SWEEP ") {
                Some(rest) => (false, rest),
                None => continue,
            },
        };
        let Some((name, rest)) = rest.split_once(": ") else {
            continue;
        };
        let Some(&name) = names.iter().find(|n| **n == name) else {
            continue;
        };
        let e = seen.entry(name).or_default();
        if fail {
            e.1.push(rest.to_string());
        } else {
            // "heads <n> barriers <m> forks [..] text .."
            let heads = rest
                .split_whitespace()
                .nth(1)
                .and_then(|n| n.parse::<usize>().ok());
            e.0 += heads.unwrap_or_else(|| panic!("{line}"));
        }
    }
    seen
}

/// A thread that stops at a loop head of any of the `IDIOMS` shapes has run the x86 code's
/// rounds so far and no more: every time the interpreter reaches the head the compiled code
/// reaches its safepoint, with the guest memory the interpreter has there (sweep 1), also
/// when every byte of the cases' data changes at each safepoint, as another thread's writes
/// would change it (sweep 2: a load carried over the barrier would show). The registers
/// aren't compared: they are not in the CPU struct at a loop head, in Rust mode either (tc
/// func.rs: locals, spilled around calls and exits), and nothing reads another thread's.
///
/// The control: the same sweep with the cases lowered without their barriers: every one of
/// the tests then has a case that reaches no safepoint.
#[test]
fn a_stop_at_a_loop_idioms_head_is_at_the_x86_codes_round() {
    if tool("opt").is_none() || tool("llc").is_none() {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    }
    // A sweep of the whole suite runs these tests itself.
    if std::env::var_os("TCX_BARRIER_SWEEP").is_some() {
        return;
    }
    for (sweep, dropped) in [("1", false), ("2", false), ("1", true)] {
        let seen = idiom_sweep(sweep, dropped);
        for (plan, tests) in IDIOMS {
            for test in *tests {
                let (heads, apart) = seen
                    .get(test)
                    .unwrap_or_else(|| panic!("{plan}: {test} didn't run (sweep {sweep})"));
                assert!(*heads > 0, "{plan}: {test} has no loop head");
                assert_eq!(
                    apart.is_empty(),
                    !dropped,
                    "{plan}: {test}, sweep {sweep}, barriers dropped: {dropped}: {apart:?}"
                );
            }
        }
    }
}

/// On native unchecked register rows (x86-64 and ARM64), a loop barrier (`Op::Barrier`) folds
/// into the block's single attention poll (carrying the compiler fence) instead of emitting a
/// second `@tcir_safepoint_requests` load and `@tcir_safepoint()` call per iteration. Without
/// `Op::Barrier`, no compiler fence is emitted.
#[test]
fn native_row_folds_barrier_into_single_attention_poll() {
    for (name, body, _) in loops() {
        let with = lowered_with(&body, CODE, Head::Barrier);
        let bare = lowered_with(&body, CODE, Head::Bare);
        let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
        for row in [&crate::calls::X86_64, &crate::calls::ARM64] {
            let by_pc_w = HashMap::from([(with.pc, &with)]);
            let mut plan_w = llvm::Indirect::new(std::slice::from_ref(&with), &[], |_| true);
            plan_w.registers = Some(row);
            let ll_w = llvm::module_tc_body(&with, &by_pc_w, &resolve, &plan_w, row);
            // Inspect the primary body `@tr_1000` itself (the module also defines `@tm_1000`
            // and the `@tcir_attn_slow` helper).
            let tr_start = ll_w
                .find(&format!("@tr_{:x}(", with.pc))
                .expect("primary body defined");
            let tr_end = ll_w[tr_start..].find("\n}\n").expect("primary body end");
            let tr_body = &ll_w[tr_start..tr_start + tr_end];
            assert_eq!(
                tr_body.matches(FENCE).count(),
                1,
                "{name}, {}: expected 1 fence in primary body\n{tr_body}",
                row.arch
            );
            assert_eq!(
                tr_body.matches("@tcir_attn_slow(").count(),
                1,
                "{name}, {}: expected 1 attention poll in primary body\n{tr_body}",
                row.arch
            );
            assert!(
                !ll_w.contains("tcir_safepoint"),
                "{name}, {}: native row must not emit separate tcir_safepoint\n{ll_w}",
                row.arch
            );

            let by_pc_b = HashMap::from([(bare.pc, &bare)]);
            let mut plan_b = llvm::Indirect::new(std::slice::from_ref(&bare), &[], |_| true);
            plan_b.registers = Some(row);
            let ll_b = llvm::module_tc_body(&bare, &by_pc_b, &resolve, &plan_b, row);
            assert!(
                !ll_b.contains(FENCE),
                "{name}, {}: unexpected fence without Op::Barrier\n{ll_b}",
                row.arch
            );
            assert!(
                !ll_b.contains("tcir_safepoint"),
                "{name}, {}: unexpected tcir_safepoint without Op::Barrier\n{ll_b}",
                row.arch
            );
        }
    }
}
