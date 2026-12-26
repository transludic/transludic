//! Chunks of a split function that enter each other by tail calls (llvm_chunk.rs), run as tc
//! builds them: a module for each chunk (`module_tc_linked`: the x86-64 text), every chunk
//! entered through tc's wrapper at the wrapper's depth, calls into the split function through
//! its C entry and the runtime's dispatch, and above it all a trampoline that does what
//! runtime Context::enter_func does. Each program also runs in the form every other target
//! gets (the address returned to the trampoline), and both against the interpreter.
//!
//! The trampoline counts its trips: a jump made as a tail call never comes back to it, so the
//! count says which form ran.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering::Relaxed};

use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic};
use runtime::{CPU, Context, FuncFn, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Loaded, Out, SPAN, STACK, assemble, b, diff, init, interp_until,
    load_modules, out, stubs,
};
use crate::{front, ir, llvm};

/// The split function of each program, and the others' places.
const F: u32 = CODE;
const G: u32 = CODE + SPAN;
const SET: u32 = CODE + 2 * SPAN;
const JUMP: u32 = CODE + 3 * SPAN;
/// A function of the runtime's (`probe`, `raise`): for the interpreter, guest code that does
/// the same.
const BUILTIN: u32 = CODE + 4 * SPAN;
/// `SET`'s record: the return address, esp, ebx.
const BUF: u32 = DATA + 0x140;

/// How llvm_chunk.rs writes a chunk jump.
const TAIL: &str = "musttail call i64 @t_";

type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;

const SLOTS: usize = 8;
/// What wrapper K enters: the whole function's entry, and its chunk's compiled function.
static SLOT: [(AtomicU32, AtomicUsize); SLOTS] =
    [const { (AtomicU32::new(0), AtomicUsize::new(0)) }; SLOTS];
/// The loaded stubs' `tcir_max_depth` and `tcir_after_return`.
static LIMIT: AtomicPtr<u32> = AtomicPtr::new(std::ptr::null_mut());
static OWED: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());
/// Wrappers entered, and wrappers a panic unwound through.
static ENTERED: AtomicU32 = AtomicU32::new(0);
static UNWOUND: AtomicU32 = AtomicU32::new(0);

/// tc's wrapper of a compiled function (tc codegen/tcir.rs gen_ir_wrapper), with the stubs'
/// depth bound for the runtime's.
fn wrapper<const K: usize>(ctx: &mut Context, entry: u32) -> u32 {
    struct Frame;
    impl Drop for Frame {
        fn drop(&mut self) {
            if std::thread::panicking() {
                UNWOUND.fetch_add(1, Relaxed);
            }
        }
    }
    // SAFETY: `build` stored the loaded stubs' bound.
    if ctx.depth >= unsafe { *LIMIT.load(Relaxed) } {
        return entry;
    }
    ENTERED.fetch_add(1, Relaxed);
    let _frame = Frame;
    ctx.depth += 1;
    // SAFETY: `build` stored this chunk's compiled function.
    let t = unsafe { std::mem::transmute::<usize, TFn>(SLOT[K].1.load(Relaxed)) };
    let r = runtime::tcir::enter(ctx, entry, SLOT[K].0.load(Relaxed), t);
    ctx.depth -= 1;
    r
}

const WRAPPERS: [FuncFn; SLOTS] = [
    wrapper::<0>,
    wrapper::<1>,
    wrapper::<2>,
    wrapper::<3>,
    wrapper::<4>,
    wrapper::<5>,
    wrapper::<6>,
    wrapper::<7>,
];

pub(crate) type Blocks = Vec<(u32, Vec<Instruction>)>;

/// The function's blocks as tc's partition gives them: one starts at the entry, at each
/// branch target inside it and after each branch, call and ret.
pub(crate) fn blocks_of(code: &[u8], at: u32) -> Blocks {
    let mut all = Vec::new();
    let mut d = Decoder::with_ip(32, code, at as u64, DecoderOptions::NONE);
    while d.can_decode() {
        let i = d.decode();
        // The padding: none of these functions has an int3.
        if i.mnemonic() == Mnemonic::Int3 {
            break;
        }
        all.push(i);
    }
    let end = all.last().map_or(at, |i| i.next_ip32());
    let mut leaders = BTreeSet::from([at]);
    for i in &all {
        if i.flow_control() != FlowControl::Next {
            leaders.insert(i.next_ip32());
            let t = i.near_branch32();
            if (at..end).contains(&t) && i.flow_control() != FlowControl::Call {
                leaders.insert(t);
            }
        }
    }
    let mut blocks: Blocks = Vec::new();
    for i in all {
        if leaders.contains(&i.ip32()) {
            blocks.push((i.ip32(), Vec::new()));
        }
        blocks.last_mut().unwrap().1.push(i);
    }
    blocks
}

/// The function at `at` lowered whole (no `cuts`), or as chunks of `cuts` blocks each and one
/// of the rest, as tc lowers a split function's (tc codegen/tcir.rs chunk_siblings): each
/// region with its blocks' addresses.
pub(crate) fn lower(at: u32, blocks: &Blocks, cuts: &[usize]) -> Vec<(ir::Region, Vec<u32>)> {
    let mut chunks = Vec::new();
    let mut rest = &blocks[..];
    for &n in cuts {
        let (c, r) = rest.split_at(n);
        chunks.push(c);
        rest = r;
    }
    chunks.push(rest);
    let owner: HashMap<u32, u32> = chunks
        .iter()
        .flat_map(|c| c.iter().map(|b| (b.0, c[0].0)))
        .collect();
    chunks
        .iter()
        .map(|c| {
            let entry = c[0].0;
            let refs: Vec<(u32, &[Instruction])> = c.iter().map(|(p, v)| (*p, &v[..])).collect();
            let formed =
                front::tcfn::form(entry, &refs).unwrap_or_else(|e| panic!("{entry:#x}: {e:?}"));
            let formed = if cuts.is_empty() {
                formed
            } else {
                let siblings = owner
                    .iter()
                    .filter(|&(_, &o)| o != entry)
                    .map(|(&b, &o)| (b, o))
                    .collect();
                formed.with_chunks(siblings, at)
            };
            let (r, st) = front::tcfn::lower(&formed);
            ir::verify(&r).unwrap();
            llvm::tc_check(&r).unwrap();
            assert_eq!(st.fallbacks, 0, "{entry:#x}");
            assert_eq!(r.split, !cuts.is_empty(), "{entry:#x}");
            (r, c.iter().map(|b| b.0).collect())
        })
        .collect()
}

/// A function of a program: where, its code, and its chunks' sizes in blocks (`lower`).
struct Def<'a> {
    at: u32,
    code: &'a Asm,
    cuts: &'a [usize],
}

/// A program, loaded.
struct Prog {
    m: Loaded,
    /// Each function's block addresses, in the order given.
    starts: Vec<Vec<u32>>,
    /// The chunk jumps in the x86-64 texts.
    jumps: usize,
    /// The module of each compiled function, as loaded.
    texts: Vec<String>,
}

/// What the trampoline saw of a run.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    /// Its dispatches.
    trips: u32,
    /// Where it served an interrupt: the address it was handed, and ecx then.
    served: Vec<(u32, u32)>,
    /// Compiled functions entered through their wrappers.
    entered: u32,
}

/// Compiles `defs` (one module for each chunk and each whole function) and installs them in
/// `ctx` as a program's functions, with `builtins`. `tail`: the x86-64 texts, where there is
/// one; else the texts for every target. None without the tools (the harness says so).
fn build(
    ctx: &mut Context,
    name: &str,
    defs: &[Def],
    builtins: &[(u32, FuncFn)],
    tail: bool,
) -> Option<Prog> {
    let mut regions = Vec::new();
    let mut starts = Vec::new();
    for d in defs {
        let code = assemble(d.code, d.at, name);
        for (o, byte) in code.iter().enumerate() {
            ctx.memory.write::<u8>(d.at + o as u32, *byte);
        }
        let blocks = blocks_of(&code, d.at);
        starts.push(blocks.iter().map(|b| b.0).collect());
        regions.extend(lower(d.at, &blocks, d.cuts).into_iter().map(|r| (d.at, r)));
    }
    assert!(regions.len() <= SLOTS);
    // tc names the functions it translated, chunks included; a builtin goes by dispatch.
    let entries: Vec<u32> = regions.iter().map(|(_, (r, _))| r.pc).collect();
    let resolve = |pc: u32| entries.contains(&pc).then(|| format!("tcc_{pc:x}"));
    let by_pc = regions.iter().map(|(_, (r, _))| (r.pc, r)).collect();
    let mut texts = Vec::new();
    let mut jumps = 0;
    for (_, (r, _)) in &regions {
        let (ll, x86_64) = llvm::module_tc_linked(r, &by_pc, &resolve, &Default::default());
        // The module for every target has neither the tail call nor its test.
        assert!(
            !ll.contains(TAIL) && !ll.contains("tcir_after_return"),
            "{name}: {ll}"
        );
        if let Some(v) = &x86_64 {
            jumps += v.matches(TAIL).count();
        }
        texts.push(if tail { x86_64.unwrap_or(ll) } else { ll });
    }
    let st = stubs(&entries.iter().copied().collect());
    let mut modules: Vec<&str> = texts.iter().map(|s| &**s).collect();
    modules.push(&st);
    let m = load_modules(&modules, name, &entries)?;
    let mut funcs = builtins.to_vec();
    for (k, (whole, (_, blocks))) in regions.iter().enumerate() {
        SLOT[k].0.store(*whole, Relaxed);
        SLOT[k].1.store(m.fns[k] as usize, Relaxed);
        funcs.extend(blocks.iter().map(|&pc| (pc, WRAPPERS[k])));
    }
    funcs.sort_by_key(|f| f.0);
    ctx.funcs = runtime::CodeMap::made(&funcs);
    LIMIT.store(m.limit, Relaxed);
    OWED.store(m.owed, Relaxed);
    Some(Prog {
        m,
        starts,
        jumps,
        texts,
    })
}

impl Prog {
    /// Runs from `at` until the return to DONE, as the trampoline does (runtime
    /// Context::enter_func): each trip serves a requested interrupt (`tcir_max_depth` is 0
    /// while one is, and back at `bound` once served), dispatches at depth 0, and turns a
    /// request deferred to the next return (`tcir_after_return`) into a request.
    fn run(&self, ctx: &mut Context, at: u32, bound: u32) -> Seen {
        let mut seen = Seen::default();
        ENTERED.store(0, Relaxed);
        ctx.depth = 0;
        // SAFETY: the loaded stubs' variables; this thread alone runs the program.
        unsafe { (*self.m.limit, *self.m.owed) = (bound, 0) };
        let mut pc = at;
        while pc != DONE {
            assert!(seen.trips < 1 << 16, "trampoline: no end ({pc:#x})");
            ctx.unwinding = false;
            unsafe {
                if *self.m.limit == 0 {
                    *self.m.limit = bound;
                    seen.served.push((pc, ctx.cpu.regs.ecx));
                }
            }
            pc = ctx.dispatch(pc);
            unsafe {
                if *self.m.owed != 0 {
                    (*self.m.owed, *self.m.limit) = (0, 0);
                }
            }
            seen.trips += 1;
        }
        assert_eq!(ctx.depth, 0, "depth after the run");
        assert!(!ctx.unwinding);
        seen.entered = ENTERED.load(Relaxed);
        seen
    }
}

fn context() -> Context {
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    )
}

/// Both forms on a host that can run the x86-64 texts, else the one for every target.
fn forms() -> &'static [bool] {
    if cfg!(target_arch = "x86_64") {
        &[false, true]
    } else {
        &[false]
    }
}

/// The interpreter's end state from `at` (to DONE), from the start `prep` leaves.
fn oracle(ctx: &mut Context, at: u32, prep: &dyn Fn(&mut Context)) -> Out {
    init(ctx, 0);
    prep(ctx);
    let pc = interp_until(ctx, at, 1_000_000, Some(DONE)).unwrap();
    assert_eq!(pc, DONE);
    out(ctx, pc)
}

/// The compiled program's run from the same start: what the trampoline saw, and that the end
/// state is the interpreter's (the flags apart: none is live at a return).
fn check(
    p: &Prog,
    ctx: &mut Context,
    at: u32,
    bound: u32,
    prep: &dyn Fn(&mut Context),
    what: &str,
) -> Seen {
    let want = oracle(ctx, at, prep);
    init(ctx, 0);
    prep(ctx);
    let seen = p.run(ctx, at, bound);
    let bad = diff(&out(ctx, DONE), &want, 0);
    assert!(bad.is_empty(), "{what}: {}", bad.join("; "));
    seen
}

// ---- A recursive function whose call returns to a sibling chunk's block.

/// f(n) = (n + 1) squared, added to eax. The recursive call is the last thing in chunk A:
/// its return address R is chunk B's entry, and with n = 0 the function jumps to R without
/// the call. So an activation that leaves for R and one that returned to R hand their caller
/// the same address.
fn recursive() -> Asm {
    b(|a| {
        let mut r = a.create_label();
        a.push(ecx)?;
        a.test(ecx, ecx)?;
        a.jz(r)?;
        a.dec(ecx)?;
        a.call(F as u64)?;
        a.set_label(&mut r)?;
        a.pop(ecx)?;
        a.lea(eax, dword_ptr(eax + ecx * 2 + 1))?;
        a.ret()
    })
}

#[test]
fn tc_chunk_recursion_returns_to_a_sibling_block() {
    let _serial = crate::tests_exec::serial();
    let code = recursive();
    for &tail in forms() {
        let mut ctx = context();
        let defs = [Def {
            at: F,
            code: &code,
            cuts: &[2],
        }];
        let name = "tc_chunk_recursion";
        let Some(p) = build(&mut ctx, name, &defs, &[], tail) else {
            return;
        };
        // Blocks: the test, the call, R. Chunk B is R alone, and R is the call's return
        // address.
        let [_, call, r] = p.starts[0][..] else {
            panic!("{:x?}", p.starts[0]);
        };
        let ret = ctx.memory.read::<[u8; 16]>(call);
        let ret = Decoder::with_ip(32, &ret, call as u64, DecoderOptions::NONE)
            .iter()
            .find(|i| i.is_call_near())
            .unwrap()
            .next_ip32();
        assert_eq!(ret, r);
        // Two jumps in chunk A (the jz, and on past the call), none in B.
        assert_eq!(p.jumps, 2);
        if tail {
            // No native lowering here: the x86-64 text is the generic one with the jumps.
            assert!(
                p.texts[0].starts_with(llvm::PLAIN_VARIANT),
                "{}",
                p.texts[0]
            );
            assert!(!p.texts[1].contains(TAIL));
        }
        for n in [0u32, 1, 2, 9, 40] {
            let prep = move |c: &mut Context| (c.cpu.regs.eax, c.cpu.regs.ecx) = (7, n);
            let what = format!("f({n}), tail calls {tail}");
            let seen = check(&p, &mut ctx, F, u32::MAX, &prep, &what);
            assert_eq!(ctx.cpu.regs.eax, 7 + (n + 1) * (n + 1), "{what}");
            let want = if tail {
                // The whole recursion under one trip: an activation for each level.
                Seen {
                    trips: 1,
                    served: vec![],
                    entered: n + 1,
                }
            } else {
                // The innermost activation's jump to R comes back to the trampoline through
                // every caller (each sees its own return address), and R then runs once for
                // each level, a trip each.
                Seen {
                    trips: n + 2,
                    served: vec![],
                    entered: 2 * (n + 1),
                }
            };
            assert_eq!(seen, want, "{what}");
            // Under a depth bound the calls refused go by the trampoline, in either form.
            check(&p, &mut ctx, F, 3, &prep, &format!("{what}, bound 3"));
            assert_eq!(ctx.cpu.regs.eax, 7 + (n + 1) * (n + 1), "{what}, bound 3");
        }
    }
}

// ---- Chunks that jump to each other in a loop.

static CALLS: AtomicU32 = AtomicU32::new(0);
/// The lowest and highest native stack address `probe` ran at.
static LOW: AtomicUsize = AtomicUsize::new(usize::MAX);
static HIGH: AtomicUsize = AtomicUsize::new(0);
/// The call at which `probe` asks for an interrupt (1) or defers one to the next return (2).
static ASK: (AtomicU32, AtomicU32) = (AtomicU32::new(0), AtomicU32::new(0));

/// A builtin the loop calls each time round (to the program: a function that returns).
fn probe(ctx: &mut Context, _entry: u32) -> u32 {
    let here = 0u8;
    let at = std::hint::black_box(&here) as *const u8 as usize;
    LOW.fetch_min(at, Relaxed);
    HIGH.fetch_max(at, Relaxed);
    if CALLS.fetch_add(1, Relaxed) + 1 == ASK.0.load(Relaxed) {
        // SAFETY: `build` stored the loaded stubs' variables.
        match ASK.1.load(Relaxed) {
            1 => unsafe { *LIMIT.load(Relaxed) = 0 },
            2 => unsafe { *OWED.load(Relaxed) = 1 },
            _ => {}
        }
    }
    ctx.pop32()
}

fn probe_reset(at: u32, what: u32) {
    CALLS.store(0, Relaxed);
    LOW.store(usize::MAX, Relaxed);
    HIGH.store(0, Relaxed);
    ASK.0.store(at, Relaxed);
    ASK.1.store(what, Relaxed);
}

/// Four blocks, a chunk each, ecx times round: on past a call into the next chunk, a jmp
/// into the third with CF and an x87 value live, a jcc back to the function's entry, and the
/// fall-through into the last.
fn looping() -> Asm {
    b(|a| {
        let mut top = a.create_label();
        let mut m = a.create_label();
        a.set_label(&mut top)?;
        a.add(eax, ecx)?;
        a.call(BUILTIN as u64)?;
        a.fild(dword_ptr(esi))?;
        a.cmp(ecx, 3)?;
        a.jmp(m)?;
        a.set_label(&mut m)?;
        a.adc(eax, 0)?;
        a.fistp(dword_ptr(edi))?;
        a.rol(eax, 1)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    })
}

/// eax after `looping` ran `n` times round from `eax`.
fn looped(mut acc: u32, n: u32) -> u32 {
    for count in (1..=n).rev() {
        acc = acc
            .wrapping_add(count)
            .wrapping_add(u32::from(count < 3))
            .rotate_left(1);
    }
    acc
}

fn build_loop(ctx: &mut Context, name: &str, tail: bool) -> Option<Prog> {
    let code = looping();
    let defs = [Def {
        at: F,
        code: &code,
        cuts: &[1, 1, 1],
    }];
    // For the interpreter the builtin is a ret.
    ctx.memory.write::<u8>(BUILTIN, 0xc3);
    let p = build(ctx, name, &defs, &[(BUILTIN, probe)], tail)?;
    assert_eq!(p.starts[0].len(), 4);
    // On past the call, the jmp, the jcc and the fall-through.
    assert_eq!(p.jumps, 4);
    Some(p)
}

/// The loop's start: eax, and `n` times round. The integer the x87 moves each time: 77.
fn loop_start(n: u32) -> impl Fn(&mut Context) {
    move |c: &mut Context| {
        (c.cpu.regs.eax, c.cpu.regs.ecx) = (0x1234_5678, n);
        c.memory.write::<u32>(DATA, 77);
    }
}

#[test]
fn tc_chunk_loop_grows_no_stack() {
    let _serial = crate::tests_exec::serial();
    for &tail in forms() {
        let mut ctx = context();
        let Some(p) = build_loop(&mut ctx, "tc_chunk_loop", tail) else {
            return;
        };
        for n in [1u32, 2, 5, 300] {
            probe_reset(0, 0);
            let what = format!("{n} times round, tail calls {tail}");
            let seen = check(&p, &mut ctx, F, u32::MAX, &loop_start(n), &what);
            assert_eq!(ctx.cpu.regs.eax, looped(0x1234_5678, n), "{what}");
            assert_eq!(CALLS.load(Relaxed), n, "{what}");
            // Three jumps each time round (the last time the fall-through for the jcc): none
            // comes back to the trampoline as a tail call, each does as a return.
            let trips = if tail { 1 } else { 3 * n + 1 };
            let want = Seen {
                trips,
                served: vec![],
                entered: trips,
            };
            assert_eq!(seen, want, "{what}");
        }
        if !tail {
            continue;
        }
        // Six million jumps under one trip, and the builtin at one native stack address
        // every time: a frame left behind by each jump would be at least 96 MB of stack.
        let n = 2_000_000;
        probe_reset(0, 0);
        init(&mut ctx, 0);
        loop_start(n)(&mut ctx);
        let seen = p.run(&mut ctx, F, u32::MAX);
        let want = Seen {
            trips: 1,
            served: vec![],
            entered: 1,
        };
        assert_eq!(seen, want);
        let r = &ctx.cpu.regs;
        assert_eq!(
            (r.eax, r.ecx, r.esp),
            (looped(0x1234_5678, n), 0, STACK + 4)
        );
        assert_eq!(ctx.memory.read::<u32>(DATA + 0x100), 77);
        assert_eq!(CALLS.load(Relaxed), n);
        assert_eq!(LOW.load(Relaxed), HIGH.load(Relaxed), "native stack moved");
    }
}

/// The same loop as wasm: llc's code for each chunk's module, with the features the generated
/// crate gives it (tc tcir_build.rs), calls no sibling chunk. A jump between chunks is a return
/// to the trampoline there, and grows no stack either.
#[test]
fn tc_chunk_loop_returns_on_wasm() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = context();
    let Some(p) = build_loop(&mut ctx, "tc_chunk_wasm", false) else {
        return;
    };
    let siblings = |ll: &str| {
        let code = crate::tests_tcgeneric::wasm_code(ll)?;
        assert!(code.iter().any(|l| l == "end_function"), "{code:?}");
        let calls = |l: &&String| l.starts_with("return_call") || l.starts_with("call t_");
        Some(code.iter().filter(calls).cloned().collect::<Vec<_>>())
    };
    // The look at the code itself: it finds a call of another chunk.
    let calls = "declare i64 @t_1010(ptr, ptr, i32)\ndefine i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %r = call i64 @t_1010(ptr %st, ptr %mem, i32 0)\n  ret i64 %r\n}\n";
    let Some(found) = siblings(calls) else {
        return;
    };
    assert!(
        matches!(found.as_slice(), [s] if s == "call t_1010" || s == "return_call t_1010"),
        "{found:?}"
    );
    for ll in &p.texts {
        assert_eq!(siblings(ll).unwrap(), [] as [String; 0]);
    }
}

/// An interrupt asked for while the chunks loop, and one deferred to the next return to the
/// trampoline (runtime interrupt::request_after_return, which DOS frame pacing calls from a
/// builtin): the next jump between chunks returns to the trampoline instead, which serves it,
/// and the loop goes on from there. Nothing else in the loop would notice a deferred one, and
/// a requested one only at the next call.
#[cfg(target_arch = "x86_64")]
#[test]
fn tc_chunk_loop_is_interrupted_at_a_jump() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = context();
    let Some(p) = build_loop(&mut ctx, "tc_chunk_interrupt", true) else {
        return;
    };
    // The block after the call: where the first jump after the builtin goes.
    let after_call = p.starts[0][1];
    let (n, at) = (1000u32, 400u32);
    for what in [1, 2] {
        probe_reset(at, what);
        let name = format!("interrupt kind {what}");
        let seen = check(&p, &mut ctx, F, 64, &loop_start(n), &name);
        assert_eq!(ctx.cpu.regs.eax, looped(0x1234_5678, n), "{name}");
        // Served once, at the jump that follows the builtin's return on its 400th call:
        // ecx is still that round's. One more trip, one more entry.
        let want = Seen {
            trips: 2,
            served: vec![(after_call, n - at + 1)],
            entered: 2,
        };
        assert_eq!(seen, want, "{name}");
        assert_eq!(CALLS.load(Relaxed), n, "{name}");
    }
}

/// A copy up by a byte within itself, so backwards: `std` is in the first chunk, `rep movsb`
/// in the second and `cld` in the third, which then makes a call: no function finds the flag
/// set. ebx times.
#[test]
fn tc_chunk_jump_keeps_the_direction_flag() {
    fn callee(ctx: &mut Context, _entry: u32) -> u32 {
        assert!(!ctx.cpu.flags.contains(runtime::Flags::DF));
        ctx.pop32()
    }
    let _serial = crate::tests_exec::serial();
    let code = b(|a| {
        let (mut top, mut copy, mut on) = (a.create_label(), a.create_label(), a.create_label());
        a.set_label(&mut top)?;
        a.lea(esi, dword_ptr(ebp + 15))?;
        a.lea(edi, dword_ptr(ebp + 16))?;
        a.mov(ecx, 16)?;
        a.std()?;
        a.jmp(copy)?;
        a.set_label(&mut copy)?;
        a.rep().movsb()?;
        a.jmp(on)?;
        a.set_label(&mut on)?;
        a.cld()?;
        a.call(BUILTIN as u64)?;
        a.lea(esi, dword_ptr(ebp + 2))?;
        a.lea(edi, dword_ptr(ebp + 40))?;
        a.movsw()?;
        a.movsb()?;
        a.dec(ebx)?;
        a.jnz(top)?;
        a.ret()
    });
    let defs = [Def {
        at: F,
        code: &code,
        cuts: &[1, 1],
    }];
    for &tail in forms() {
        let mut ctx = context();
        ctx.memory.write::<u8>(BUILTIN, 0xc3);
        let calls: [(u32, FuncFn); 1] = [(BUILTIN, callee)];
        let Some(p) = build(&mut ctx, "tc_chunk_direction", &defs, &calls, tail) else {
            return;
        };
        assert_eq!(p.jumps, 3);
        let prep = |c: &mut Context| {
            (c.cpu.regs.ebp, c.cpu.regs.ebx) = (DATA, 3);
            for k in 0..64 {
                c.memory.write::<u8>(DATA + k, k as u8 + 1);
            }
        };
        let seen = check(&p, &mut ctx, F, u32::MAX, &prep, "direction");
        assert_eq!(seen.trips, if tail { 1 } else { 9 });
        let bytes: Vec<u8> = (0..20).map(|k| ctx.memory.read(DATA + k)).collect();
        assert_eq!(bytes[..4], [1, 1, 1, 1], "{bytes:?}");
        assert_eq!(bytes[15..17], [13, 14], "{bytes:?}");
    }
}

// ---- A transfer past the split function's callers, raised in a chunk a tail call entered.

/// G: records where it is (`SET`), then calls the split function, which doesn't return: the
/// record is restored in the split function's second chunk and G goes on from `SET`'s return
/// address with eax 7, its own ebx and its frame as they were.
fn outer() -> Asm {
    b(|a| {
        let mut landed = a.create_label();
        a.push(ebx)?;
        a.mov(ebx, 0x1234u32)?;
        a.call(SET as u64)?;
        a.test(eax, eax)?;
        a.jnz(landed)?;
        a.call(F as u64)?;
        a.add(eax, 0x100)?;
        a.pop(ebx)?;
        a.ret()?;
        a.set_label(&mut landed)?;
        a.add(eax, ebx)?;
        a.add(eax, edx)?;
        a.pop(ebx)?;
        a.ret()
    })
}

/// The split function: recurses ecx deep in chunk A, then jumps to chunk B, which makes the
/// transfer (a call to `to` that doesn't come back).
fn inner(to: u32) -> Asm {
    b(move |a| {
        let mut deep = a.create_label();
        a.push(esi)?;
        a.test(ecx, ecx)?;
        a.jz(deep)?;
        a.dec(ecx)?;
        a.call(F as u64)?;
        a.pop(esi)?;
        a.ret()?;
        a.set_label(&mut deep)?;
        a.mov(ebx, 0xdead_0000u32)?;
        a.mov(edx, 0x30u32)?;
        a.call(to as u64)?;
        a.pop(esi)?;
        a.ret()
    })
}

/// setjmp, near enough: the return address, esp and ebx to BUF; eax 0.
fn set() -> Asm {
    b(|a| {
        a.mov(eax, BUF)?;
        a.mov(edx, dword_ptr(esp))?;
        a.mov(dword_ptr(eax), edx)?;
        a.mov(dword_ptr(eax + 4), esp)?;
        a.mov(dword_ptr(eax + 8), ebx)?;
        a.xor(eax, eax)?;
        a.ret()
    })
}

/// longjmp, near enough: back where `set` returned, with its esp and ebx; eax 7.
fn jump() -> Asm {
    b(|a| {
        a.mov(eax, BUF)?;
        a.mov(esp, dword_ptr(eax + 4))?;
        a.mov(ecx, dword_ptr(eax))?;
        a.mov(dword_ptr(esp), ecx)?;
        a.mov(ebx, dword_ptr(eax + 8))?;
        a.mov(eax, 7)?;
        a.ret()
    })
}

/// `jump` as a builtin makes it (an exception's unwind to its handler, or the CRT's longjmp):
/// the registers set, and the address to go on at returned in place of the return address.
fn raise(ctx: &mut Context, _entry: u32) -> u32 {
    let to = ctx.memory.read::<u32>(BUF);
    let at = ctx.memory.read::<u32>(BUF + 4);
    // `jump` stores the address where it then returns through: the same bytes, so the two
    // runs' stacks compare equal.
    ctx.memory.write::<u32>(at, to);
    let r = &mut ctx.cpu.regs;
    r.esp = at + 4;
    r.ebx = ctx.memory.read::<u32>(BUF + 8);
    (r.eax, r.ecx) = (7, to);
    to
}

#[test]
fn tc_chunk_transfer_past_the_callers() {
    let _serial = crate::tests_exec::serial();
    let (g, s, j) = (outer(), set(), jump());
    for &tail in forms() {
        // The transfer made by translated code, then by a builtin.
        for builtin in [false, true] {
            let mut ctx = context();
            let f = inner(if builtin { BUILTIN } else { JUMP });
            let mut defs = vec![
                Def {
                    at: F,
                    code: &f,
                    cuts: &[3],
                },
                Def {
                    at: G,
                    code: &g,
                    cuts: &[],
                },
                Def {
                    at: SET,
                    code: &s,
                    cuts: &[],
                },
            ];
            let builtins: &[(u32, FuncFn)] = if builtin {
                // For the interpreter the builtin is `jump`'s code.
                for (o, byte) in assemble(&j, BUILTIN, "jump").iter().enumerate() {
                    ctx.memory.write::<u8>(BUILTIN + o as u32, *byte);
                }
                &[(BUILTIN, raise)]
            } else {
                defs.push(Def {
                    at: JUMP,
                    code: &j,
                    cuts: &[],
                });
                &[]
            };
            let name = "tc_chunk_transfer";
            let Some(p) = build(&mut ctx, name, &defs, builtins, tail) else {
                return;
            };
            // Chunk B starts at the block the jz goes to (the fourth), and only the jz jumps
            // between chunks.
            assert_eq!(p.starts[0].len(), 5);
            assert_eq!(p.jumps, 1);
            for n in [0u32, 1, 6] {
                let prep = move |c: &mut Context| c.cpu.regs.ecx = n;
                let what = format!("{n} deep, tail calls {tail}, builtin {builtin}");
                let seen = check(&p, &mut ctx, G, u32::MAX, &prep, &what);
                let r = &ctx.cpu.regs;
                assert_eq!((r.eax, r.ebx), (7 + 0x1234 + 0x30, 0), "{what}");
                // One trip to the transfer, which unwinds every caller to the trampoline, and
                // one from `SET`'s return address in G to the end. Without tail calls the jump
                // into chunk B unwinds them first: a trip more.
                assert_eq!(seen.trips, if tail { 2 } else { 3 }, "{what}");
                assert_eq!(seen.served, [], "{what}");
            }
        }
    }
}

/// A trap in a chunk a tail call entered: tcir_trap's panic unwinds through the chunk's
/// native frame to the wrapper of the chunk that was entered, and reports what the
/// interpreter's step there does, in the same state.
#[test]
fn tc_chunk_trap_unwinds_through_a_tail_call() {
    let _serial = crate::tests_exec::serial();
    let code = b(|a| {
        let mut deep = a.create_label();
        a.add(eax, 3)?;
        a.test(ecx, ecx)?;
        a.jz(deep)?;
        a.ret()?;
        a.set_label(&mut deep)?;
        a.add(eax, 1)?;
        a.ud2()
    });
    let text = |p: Box<dyn std::any::Any + Send>| {
        p.downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    };
    for &tail in forms() {
        let mut ctx = context();
        let defs = [Def {
            at: F,
            code: &code,
            cuts: &[2],
        }];
        let Some(p) = build(&mut ctx, "tc_chunk_trap", &defs, &[], tail) else {
            return;
        };
        assert_eq!(p.jumps, 1);
        let prep = |c: &mut Context| (c.cpu.regs.eax, c.cpu.regs.ecx) = (10, 0);
        init(&mut ctx, 0);
        prep(&mut ctx);
        runtime::take_failure();
        let want = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            interp_until(&mut ctx, F, 1000, Some(DONE))
        }));
        let want = (
            text(want.expect_err("the interpreter stops at the ud2")),
            runtime::take_failure(),
        );
        let want_out = out(&ctx, 0);
        init(&mut ctx, 0);
        prep(&mut ctx);
        UNWOUND.store(0, Relaxed);
        // What this frame keeps across the run, in registers the chunks save and restore.
        let kept = std::hint::black_box([0x1111_2222_3333_4444u64, 0x5555_6666_7777_8888]);
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            p.run(&mut ctx, F, u32::MAX)
        }));
        let got = (
            text(got.expect_err("the compiled code stops at the ud2")),
            runtime::take_failure(),
        );
        assert_eq!(got, want, "tail calls {tail}");
        assert_eq!(ctx.cpu.regs.eax, 14);
        let bad = diff(&out(&ctx, 0), &want_out, 0);
        assert!(bad.is_empty(), "tail calls {tail}: {}", bad.join("; "));
        // With tail calls the panic leaves chunk B's frame straight into chunk A's wrapper:
        // the one wrapper entered. Without, B was entered by the trampoline's second trip.
        assert_eq!(UNWOUND.load(Relaxed), 1, "tail calls {tail}");
        assert_eq!(
            std::hint::black_box(kept),
            [0x1111_2222_3333_4444, 0x5555_6666_7777_8888]
        );
    }
}

// ---- Which chunks get the jump.

/// A jump is made only into a sibling this translation lowered and named: with the sibling
/// left out (not lowered) or unnamed (cold code goes by dispatch), the x86-64 text has no
/// jump there, and with no jump left there is no x86-64 text at all.
#[test]
fn tc_chunk_jump_needs_a_named_lowered_sibling() {
    let code = recursive();
    let bytes = assemble(&code, F, "chunk texts");
    let regions = lower(F, &blocks_of(&bytes, F), &[2]);
    let [(ra, _), (rb, blocks_b)] = &regions[..] else {
        panic!("two chunks");
    };
    let r = blocks_b[0];
    assert_eq!(ra.chunks, HashMap::from([(r, rb.pc)]));
    assert_eq!((ra.whole, rb.whole), (F, F));
    let both: HashMap<u32, &ir::Region> = [(ra.pc, ra), (rb.pc, rb)].into();
    let named = |pc: u32| Some(format!("tcc_{pc:x}"));
    let plan = Default::default();
    let (ll, x) = llvm::module_tc_linked(ra, &both, &named, &plan);
    let x = x.expect("an x86-64 text for the chunk that jumps");
    // The same module with the two jumps, each behind the test of both requests, and the
    // return of the address where one is wanted.
    assert!(x.starts_with(llvm::PLAIN_VARIANT));
    assert_eq!(x.matches(TAIL).count(), 2);
    let jump = format!(
        "musttail call i64 @t_{:x}(ptr %st, ptr %mem, i32 {r})",
        rb.pc
    );
    assert_eq!(x.matches(&jump).count(), 2, "{x}");
    assert_eq!(x.matches("ptr @tcir_max_depth monotonic").count(), 2, "{x}");
    assert_eq!(
        x.matches("ptr @tcir_after_return monotonic").count(),
        2,
        "{x}"
    );
    assert!(x.contains(&format!(
        "declare dso_local i64 @t_{:x}(ptr, ptr, i32)",
        rb.pc
    )));
    assert!(x.contains("@tcir_after_return = external hidden global i8"));
    assert!(!ll.contains(TAIL) && !ll.contains("tcir_after_return"));
    // Chunk B jumps nowhere: one text.
    assert!(llvm::module_tc_linked(rb, &both, &named, &plan).1.is_none());
    // The sibling not lowered, or not named.
    let alone: HashMap<u32, &ir::Region> = [(ra.pc, ra)].into();
    assert!(
        llvm::module_tc_linked(ra, &alone, &named, &plan)
            .1
            .is_none()
    );
    let unnamed = |pc: u32| (pc == F).then(|| format!("tcc_{pc:x}"));
    let (cold, x) = llvm::module_tc_linked(ra, &both, &unnamed, &plan);
    assert!(x.is_none());
    // And the text for every target is the same whatever the siblings are.
    assert_eq!(cold, ll);
}
