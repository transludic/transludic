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
//! The controls of the two tests with a second thread are checks of the optimised output, not
//! runs: a loop that never ends would stay in the test process.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_ir::tool;
use crate::tests_tcexec_fns::{
    BARRIERS_DROPPED, CODE, DATA, DONE, Fun, Hooks, POKED, assemble, b, blocks_of, check_target,
    fun, init, load, stubs,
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
    let (generic, native) =
        llvm::module_tc_linked(&r, &by_pc, &|_| None, false, &Default::default());
    let native = native.unwrap_or_else(|| generic.clone());
    (generic, native)
}

/// The shipped tools' flags for a target (tc's tcir_build.rs): (opt's, llc's).
fn flags(target: &str, ll: &str) -> (Vec<String>, Vec<String>) {
    if target == "x86_64" {
        // The host's, as every executed test's module (tests_tcexec_opt.rs).
        return crate::tests_tcexec_fma::tool_args(ll);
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

/// Run compiled function `t` on a thread of its own, the three words its loop uses at 0: (the
/// guest memory's base, the thread, which returns where the function returned to and the guest
/// word at DATA+8).
fn start_thread(t: runtime::tcir::TFn) -> (usize, std::thread::JoinHandle<(u32, u32)>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
        init(&mut ctx, 0);
        for at in [DATA, DATA + 4, DATA + 8] {
            ctx.memory.write::<u32>(at, 0);
        }
        tx.send(ctx.memory.base_ptr() as usize).unwrap();
        let to = runtime::tcir::enter(&mut ctx, CODE, CODE, t);
        (to, ctx.memory.read::<u32>(DATA + 8))
    });
    (rx.recv().unwrap(), thread)
}

/// Wait until the thread is at its loop (its `mov [DATA+4], 1` has run). It can't have
/// returned: nothing has written the word that ends the loop.
fn at_the_loop(mem: usize, thread: &std::thread::JoinHandle<(u32, u32)>) {
    while word(mem, DATA + 4).load(Ordering::SeqCst) != 1 {
        assert!(!thread.is_finished(), "the thread ended before its loop");
        std::thread::yield_now();
    }
}

/// Executed: a loop that only another thread's write ends. The thread is in the loop (its
/// `mov [DATA+4], 1` has run) before the write, and no request is pending, so nothing but the
/// loop's own load can see the write. No step waits on a clock: each waits for an event that
/// has to come. Control: `the_barrier_keeps_each_access_in_its_loop`, "waits without a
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
        let (to, _) = thread.join().unwrap();
        assert_eq!(to, DONE, "{name}");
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
    if (wait) setTimeout(() => done('waiting'), wait);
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
                if barriers { 0 } else { 2000 },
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
    let mut state = PARKED.0.lock().unwrap_or_else(|e| e.into_inner());
    while state.0 == 0 {
        // The interval only bounds how late a thread that left its loop is noticed.
        assert!(!thread.is_finished(), "the thread left its loop");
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
    let (to, counted) = thread.join().unwrap();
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
            false,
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
    (
        "repeat",
        &["tc_x87_repeated_countdown", "a_repeated_nested_countdown"],
    ),
    ("rows", &["spilled_matrix_rows"]),
    ("x87_remainder", &["counted_dot_remainder_dispatch"]),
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
    ("x87_fill", &["tc_balanced_x87_integer_fill"]),
    ("x87_sums", &["tc_x87_independent_sums"]),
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
            let heads = rest.split_whitespace().nth(1).and_then(|n| n.parse().ok());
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
/// The control: the same sweep with the cases lowered without their barriers, where the
/// plans fire: every one of the tests then has a case that reaches no safepoint.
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

/// Which mode tests of kind `kind` (tests_tcexec_parallel.rs `sites`) the module of `case`
/// has: lowered without its barriers (the plan fires, and the run then reaches no safepoint),
/// and with them.
fn plan_sites(test: &str, kind: &str, runs: usize, hooks: &Hooks, case: &dyn Fn() -> Fun) {
    use crate::tests_tcexec_parallel::sites;
    for dropped in [true, false] {
        let seen = std::cell::Cell::new(None);
        BARRIERS_DROPPED.set(dropped);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check_target(test, [case()], runs, hooks, false, false, |ll| {
                seen.set(Some(sites(ll).iter().filter(|s| s.kind == kind).count()));
            })
        }));
        BARRIERS_DROPPED.set(false);
        match run {
            Err(p) if !dropped => std::panic::resume_unwind(p),
            Ok(()) if dropped => panic!("{test}: passed without its barrier"),
            _ => {}
        }
        assert_eq!(
            seen.get(),
            Some(usize::from(dropped)),
            "{test}: \"{kind}\" mode tests, barriers dropped: {dropped}"
        );
    }
}

/// llvm_ranges.rs `loops` plans no versioned copy of a block a barrier heads: a counted loop
/// over the stack and fixed addresses (tests_tcexec_ranges.rs
/// counted_loop_stack_and_absolute's) has its "range" copy without the barrier and none
/// with it; with it every round's accesses are the x86 code's.
#[test]
fn no_range_copy_of_a_loop_with_a_barrier() {
    if tool("opt").is_none() || tool("llc").is_none() {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    }
    let offsets = [0, 16, 32, 40, 47, 48, 57, 80];
    plan_sites(
        "no_range_copy_of_a_loop_with_a_barrier",
        "range",
        2 * offsets.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.eax = DATA + offsets[k / 2];
                for i in 0..16 {
                    ctx.memory.write::<f64>(DATA + 8 * i, 0.5 + i as f64);
                }
            },
            ..Hooks::none()
        },
        &|| {
            barrier(
                "global and stack accumulators",
                b(|a| {
                    let mut again = a.create_label();
                    a.mov(ebp, esp)?;
                    a.mov(esp, eax)?;
                    a.mov(ecx, 16)?;
                    a.set_label(&mut again)?;
                    a.fld(qword_ptr(esp))?;
                    a.fadd(qword_ptr(esp))?;
                    a.fadd(qword_ptr(DATA + 32))?;
                    a.fst(qword_ptr(DATA + 40))?;
                    a.fadd(qword_ptr(esp + 8))?;
                    a.fst(qword_ptr(esp + 16))?;
                    a.fadd(qword_ptr(esp))?;
                    a.fstp(qword_ptr(esp + 8))?;
                    a.mov(edx, dword_ptr(DATA + 40))?;
                    a.mov(dword_ptr(esp + 24), edx)?;
                    a.dec(ecx)?;
                    a.jnz(again)?;
                    a.mov(esp, ebp)?;
                    a.ret()
                }),
            )
        },
    );
}

/// llvm_predicate.rs `uninterrupted` (the plans that test for other running guests once, at
/// the function's entry) is false of a function with a barrier: a chain of five x87 maximum
/// steps in a loop (tests_tcexec_x87win.rs tc_x87_window_extrema's) has its "extrema" copy
/// without the barrier and none with it.
#[test]
fn no_entry_test_for_a_loop_with_a_barrier() {
    if tool("opt").is_none() || tool("llc").is_none() {
        eprintln!("no llvm-tools in the toolchain; skipped");
        return;
    }
    let values = [
        0x7ff0_0000_0000_0123u64,
        0xfff8_1111_2222_3333,
        (-0.0f64).to_bits(),
        1,
        (-1.0f64).to_bits(),
        f64::INFINITY.to_bits(),
    ];
    plan_sites(
        "no_entry_test_for_a_loop_with_a_barrier",
        "extrema",
        2 * values.len().pow(2),
        &Hooks {
            prep: &|k, ctx| {
                let pair = k / 2;
                ctx.cpu.regs.esi = DATA.wrapping_sub(0x100000);
                ctx.cpu.regs.edi = if pair % 3 == 0 { DATA + 16 } else { DATA + 192 };
                ctx.cpu.regs.ecx = if pair % 2 == 0 { 2 } else { 1 };
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                let x = values[pair / values.len()];
                let y = values[pair % values.len()];
                let nan = values[0];
                for (i, v) in [x, nan, y, x, nan, y, nan, nan, y, x, nan]
                    .into_iter()
                    .enumerate()
                {
                    ctx.memory.write::<u64>(DATA + i as u32 * 8, v);
                }
            },
            ..Hooks::none()
        },
        &|| {
            barrier(
                "x87 maximum of five, each round",
                b(|a| {
                    let mut again = a.create_label();
                    a.fld(qword_ptr(esi + 0x100000))?;
                    a.set_label(&mut again)?;
                    for i in 1..=5 {
                        let mut skip = a.create_label();
                        let addr = esi + 0x100000 + i * 8;
                        a.fcom(qword_ptr(addr))?;
                        a.fnstsw(ax)?;
                        a.test(ah, 5)?;
                        a.jp(skip)?;
                        a.fstp(st0)?;
                        a.fld(qword_ptr(addr))?;
                        a.set_label(&mut skip)?;
                    }
                    a.add(esi, 40)?;
                    a.dec(ecx)?;
                    a.jnz(again)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                }),
            )
        },
    );
}
