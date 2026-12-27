//! Chaining (chain.rs, issue 2598) meets the x87 modes (ir::X87Mode, issue 2620): a region a
//! chain enters by a call, a jump or a return, compiled for a control word other than the one
//! the chain brings (an fldcw in the region before), leaves at its entry (front::EXIT_MODE).
//! The host then takes over at that region's head, the chain's calls still open (their return
//! addresses pushed), the region's first instruction not run. The region that left is the one
//! dropped (Jit::cw_exit gets the chain's last region, S_CUR, which wasm.rs stores before the
//! mode check), not the chain's first; and the exit reports the instructions the regions
//! before it ran (S_COUNT from the chain), not 0.
//!
//! Each program is also run under the interpreter alone and under the JIT through the block
//! loop (tests_chain `same`). The exact checks follow from the instructions' definitions (Intel
//! SDM vol. 2: CALL pushes the next instruction's address, RET pops it, FLDCW loads the control
//! word) and the mode rule (lib.rs: a region of x87 code compiled under PC 53 bits and RC
//! nearest is entered only under such a control word; RC up is not).
//!
//! Also the state word below S_RETS (S_FCWNOTE, reserved)
//! holding a region's address: a `ret` with no call of the chain open is still the host's.

use iced_x86::code_asm::*;
use runtime::interp_api::{BlockExit, Flow, add_code_range, resume, set_block_hook, set_enabled};
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_codewrite::{ON, compile, e2e_hook, put};
use crate::tests_exec::{DATA, DONE, STACK, serial};
use crate::{CHAIN_MAX, CHAINED, Ent, JIT, Jit, flow_key, ir};

// The harness, as tests_chain's (its own copy: that module's helpers are private to it).

type AsmFn = dyn Fn(&mut CodeAssembler) -> Result<(), IcedError> + Sync;

/// Piece k's code at at(k).
const CODE: u32 = 0x2800;
const fn at(k: u32) -> u32 {
    CODE + 0x40 * k
}

struct Prog<'a> {
    code: Vec<(u32, &'a AsmFn)>,
    heads: Vec<u32>,
}

fn context(p: &Prog) -> Context {
    set_enabled(true);
    add_code_range(CODE, CODE + 0x800, true);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (k, f) in &p.code {
        put(&mut ctx, at(*k), *f);
    }
    ctx
}

/// The entry state: esp at DONE's slot, the pieces' addresses in ebx (1), ebp (0), edi (2), DATA
/// in esi.
fn enter(ctx: &mut Context, count: u32) {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.edx, r.ecx) = (0x100, 0x7, count);
    (r.ebx, r.ebp, r.edi, r.esi) = (at(1), at(0), at(2), DATA);
    r.esp = STACK;
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.memory.write::<u32>(STACK, DONE);
}

/// This thread's Jit with `p`'s heads compiled, each alone (issue 2742).
fn install(ctx: &Context, p: &Prog) {
    for &h in &p.heads {
        compile(ctx, &[h]);
    }
}

/// Every region's code checked at the current epoch, as after an entry of each from the host.
fn check_all(j: &mut Jit, ctx: &Context) {
    for i in 0..j.regions.len() {
        if j.regions[i].is_some() {
            assert!(j.entry_code_ok(ctx, i), "unwritten code refused");
        }
    }
}

fn index(j: &Jit, pc: u32) -> usize {
    match j.map.get(&pc) {
        Some(&Ent::Done(i)) => i,
        _ => panic!("{pc:#x} not compiled"),
    }
}

/// What a run left.
#[derive(PartialEq, Debug)]
struct Left {
    to: u32,
    regs: [u32; 8],
    flags: u32,
    fcw: u16,
    data: Vec<u8>,
    stack: Vec<u8>,
}

/// `p` through the block loop from at(0) until it returns out of it, under the JIT or not: what
/// it leaves, and the region entries chains made.
fn run(p: &Prog, jit: bool, init: &(dyn Fn(&mut Context) + Sync)) -> (Left, u64) {
    let mut ctx = context(p);
    let chained = CHAINED.load(std::sync::atomic::Ordering::Relaxed);
    let to = std::thread::scope(|s| {
        s.spawn(|| {
            enter(&mut ctx, 3);
            init(&mut ctx);
            if jit {
                install(&ctx, p);
                JIT.with(|j| check_all(j.borrow_mut().as_mut().unwrap(), &ctx));
                ON.with(|o| o.set(true));
            }
            let x = BlockExit {
                at: at(0),
                next: at(0),
                flow: Flow::Next,
                instrs: 0,
            };
            let to = resume(&mut ctx, x);
            ON.with(|o| o.set(false));
            JIT.with(|j| j.borrow_mut().take());
            to
        })
        .join()
        .expect("the run's thread")
    });
    let r = &ctx.cpu.regs;
    let bytes = |a: u32, n: usize| ctx.memory.bytes[a as usize..a as usize + n].to_vec();
    let left = Left {
        to,
        regs: [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        flags: ctx.cpu.flags.bits(),
        fcw: ctx.cpu.fpu.control,
        data: bytes(DATA, 0x100),
        stack: bytes(STACK - 0x100, 0x104),
    };
    (
        left,
        CHAINED.load(std::sync::atomic::Ordering::Relaxed) - chained,
    )
}

/// `p` interpreted and under the JIT leave the same, with at least one region entry made by a
/// chain. What the interpreter leaves.
fn same(name: &str, p: &Prog, init: &(dyn Fn(&mut Context) + Sync)) -> Left {
    set_block_hook(e2e_hook);
    let (want, _) = run(p, false, init);
    // Again if another test's thread moved the code epoch, which ends chains.
    for _ in 0..100 {
        let (got, n) = run(p, true, init);
        assert_eq!(got, want, "{name}: under the JIT");
        if n >= 1 {
            return want;
        }
    }
    panic!("{name}: no run had a region entry from a chain");
}

/// `call ebx` at at(0), then at(7) = its continuation (a jump there: `call ebx` is 2 bytes).
fn call_ebx(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.call(ebx)?;
    a.jmp(at(7) as u64)
}
/// The continuation's address: `call_ebx`'s jump, compiled as a region itself.
const K: u32 = CODE + 2;

/// The control word the chain's fldcw loads: PC 53 bits, RC up (Intel SDM vol. 1 8.1.5).
const UP: u16 = 0x0a7f;
/// The one compiled under: PC 53 bits, RC nearest.
const PLAIN: u16 = 0x027f;
const NEXT: u32 = 0;

/// `fldcw [esi+0x40]` (3 bytes) and then `last`.
fn up_then(
    last: fn(&mut CodeAssembler) -> Result<(), IcedError>,
) -> impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + Sync {
    move |a| {
        a.fldcw(word_ptr(esi + 0x40))?;
        last(a)
    }
}

/// x87 code: [DATA] to [DATA+4] through the stack, and the return.
fn x87(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fld(dword_ptr(esi))?;
    a.fadd(dword_ptr(esi))?;
    a.fstp(dword_ptr(esi + 4))?;
    a.ret()
}

fn init(ctx: &mut Context) {
    ctx.cpu.fpu.control = PLAIN;
    ctx.memory.write::<f32>(DATA, 1.5);
    ctx.memory.write::<f32>(DATA + 4, 0.0);
    ctx.memory.write::<u16>(DATA + 0x40, UP);
}

/// What one chain from at(0) left.
struct Exit {
    flow: (u32, u32),
    at: u32,
    instrs: u32,
    /// The region it left (the chain's index), the index `head` had, at(0)'s.
    last: usize,
    head: usize,
    first: usize,
    /// head's and at(0)'s map entries after: dropped (to count again) or still compiled.
    head_dropped: bool,
    first_kept: bool,
    open: Vec<u32>,
    esp: u32,
    fcw: u16,
    out: f32,
}

/// `p` entered at at(0) once from the host, chaining up to CHAIN_MAX times; `head` the region
/// expected to leave for its mode.
fn chain_once(p: &Prog, head: u32) -> Exit {
    // The code epoch is process-wide (as tests_chain `one`): again if another test moved it.
    for _ in 0..1000 {
        let mut ctx = context(p);
        let done = std::thread::scope(|s| {
            s.spawn(|| {
                enter(&mut ctx, 3);
                init(&mut ctx);
                install(&ctx, p);
                let r = JIT.with(|j| {
                    let mut j = j.borrow_mut();
                    let j = j.as_mut().unwrap();
                    assert!(j.chain, "chaining is off");
                    let (first, h) = (index(j, at(0)), index(j, head));
                    let checked = runtime::code_epoch::get();
                    check_all(j, &ctx);
                    let (x, last, frame) = j.exec_chain(&mut ctx, first, CHAIN_MAX);
                    if j.entered_at != checked {
                        return None;
                    }
                    assert_eq!(frame, 0, "not from an inline frame");
                    Some(Exit {
                        flow: flow_key(x.next, &x.flow),
                        at: x.at,
                        instrs: x.instrs,
                        last,
                        head: h,
                        first,
                        head_dropped: matches!(j.map.get(&head), Some(Ent::Count(0))),
                        first_kept: matches!(j.map.get(&at(0)), Some(&Ent::Done(i)) if i == first),
                        open: j.open.rets().to_vec(),
                        esp: ctx.cpu.regs.esp,
                        fcw: ctx.cpu.fpu.control,
                        out: ctx.memory.read::<f32>(DATA + 4),
                    })
                });
                JIT.with(|j| j.borrow_mut().take());
                r
            })
            .join()
            .expect("the run's thread")
        });
        if let Some(e) = done {
            return e;
        }
    }
    panic!("the code epoch never stood still");
}

/// The chain left at `head`'s entry for its mode, having run `instrs` instructions, with `open`
/// calls open and esp `esp`; the same program under the interpreter and the JIT leave the same.
fn check(name: &str, p: &Prog, head: u32, instrs: u32, open: &[u32], top: u32) {
    let e = chain_once(p, head);
    assert_eq!(
        (e.flow, e.at),
        ((NEXT, head), head),
        "{name}: left at the head, to it"
    );
    assert_eq!(
        e.last, e.head,
        "{name}: the chain's last region left (S_CUR)"
    );
    assert!(e.head_dropped, "{name}: the region that left is dropped");
    assert!(e.first_kept, "{name}: the chain's first region is not");
    assert_ne!(e.first, e.head);
    assert_eq!(
        e.instrs, instrs,
        "{name}: the instructions the chain ran before"
    );
    assert_eq!(e.open, open, "{name}: the calls left open");
    assert_eq!(e.esp, top, "{name}: the return addresses pushed");
    assert_eq!(e.fcw, UP, "{name}: the fldcw ran");
    assert_eq!(e.out, 0.0, "{name}: the region's first instruction not run");
    let left = same(name, p, &init);
    assert_eq!(left.to, DONE, "{name}: returned out");
}

/// Entered by a chained call: at(0) calls at(1), which loads the control word and calls at(2).
#[test]
fn chain_mode_exit_at_a_call() {
    let _serial = serial();
    let call_edi: &AsmFn = &up_then(|a| {
        a.call(edi)?;
        a.ret()
    });
    let p = Prog {
        code: vec![(0, &call_ebx), (1, call_edi), (2, &x87), (7, &|a| a.ret())],
        heads: vec![at(0), K, at(1), at(2)],
    };
    // call ebx; fldcw, call edi: the return addresses K and at(1) + 5.
    check("call", &p, at(2), 3, &[K, at(1) + 5], STACK - 8);
}

/// Entered by a chained jump, one call open.
#[test]
fn chain_mode_exit_at_a_jump() {
    let _serial = serial();
    let jmp_edi: &AsmFn = &up_then(|a| a.jmp(edi));
    let p = Prog {
        code: vec![(0, &call_ebx), (1, jmp_edi), (2, &x87), (7, &|a| a.ret())],
        heads: vec![at(0), K, at(1), at(2)],
    };
    check("jump", &p, at(2), 3, &[K], STACK - 4);
}

/// Entered by a chained return, one call open: at(1) calls at(2), which loads the control word
/// and returns to at(1)'s continuation, x87 code.
#[test]
fn chain_mode_exit_at_a_return() {
    let _serial = serial();
    let back = at(1) + 2;
    let call_edi: &AsmFn = &|a| {
        a.call(edi)?;
        x87(a)
    };
    let ret: &AsmFn = &up_then(|a| a.ret());
    let p = Prog {
        code: vec![(0, &call_ebx), (1, call_edi), (2, ret), (7, &|a| a.ret())],
        heads: vec![at(0), K, at(1), back, at(2)],
    };
    // call ebx; call edi; fldcw, ret (to back, popping its address).
    check("return", &p, back, 4, &[K], STACK - 4);
}

/// A `ret` with no call of the chain open, the word below S_RETS (S_FCWNOTE) holding the
/// address it returns to: the host's, not a chain's.
#[test]
fn chain_return_past_the_fcw_notice() {
    let _serial = serial();
    assert_eq!(
        ir::S_FCWNOTE + 4,
        ir::S_RETS,
        "the notice is the word below S_RETS"
    );
    let p = Prog {
        code: vec![(0, &|a| a.ret()), (2, &|a| a.ret())],
        heads: vec![at(0), at(2)],
    };
    let mut ctx = context(&p);
    enter(&mut ctx, 0);
    ctx.memory.write::<u32>(STACK, at(2));
    install(&ctx, &p);
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = j.as_mut().unwrap();
        let slot = j.store.data().slot;
        // SAFETY: a word of the state slot.
        unsafe { (slot.add(ir::S_FCWNOTE as usize) as *mut u32).write(at(2)) };
        let i = index(j, at(0));
        let (x, last, _) = j.exec_chain(&mut ctx, i, CHAIN_MAX);
        // SAFETY: as above; the next thread's slot is as a new one.
        unsafe { (slot.add(ir::S_FCWNOTE as usize) as *mut u32).write(0) };
        assert_eq!((flow_key(x.next, &x.flow), last), ((4, at(2)), i));
        assert_eq!(j.open.n, 0);
    });
    JIT.with(|j| j.borrow_mut().take());
}

/// PC 64 bits, RC nearest: of the Plain mode (no mode exit), but its notice (runtime
/// note_control bit 2) is a fldcw's exit while not given (front::EXIT_NOTE).
const PC64: u16 = 0x037f;

/// What a chain from at(0) left from an inline frame of the region at(1) (the chain's second).
struct Inline {
    frame: u32,
    last: usize,
    first: usize,
    second: usize,
    doomed: Vec<usize>,
    second_dropped: bool,
    first_kept: bool,
    flips_second: Option<u8>,
    flips_first: Option<u8>,
    open: Vec<u32>,
}

/// at(0) calls at(1) (a chained call), whose region inlines its call of at(3); at(3) loads the
/// control word at [esi+0x40] (`cw`) and runs x87 code. `cw` UP: the region leaves mid-way for
/// its mode; PC64: at the fldcw's notice. Either from the inline frame.
fn inline_prog() -> Prog<'static> {
    Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.call(at(3) as u64)?;
                a.add(eax, 1)?;
                a.ret()
            }),
            (3, &fldcw_x87),
            (7, &|a| a.ret()),
        ],
        heads: vec![at(0), K, at(1), at(1) + 5],
    }
}

/// `fldcw [esi+0x40]`, then `x87`.
fn fldcw_x87(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fldcw(word_ptr(esi + 0x40))?;
    x87(a)
}

fn inline_init(cw: u16) -> impl Fn(&mut Context) + Sync {
    move |ctx| {
        init(ctx);
        ctx.memory.write::<u16>(DATA + 0x40, cw);
    }
}

fn chain_inline(p: &Prog, cw: u16) -> Inline {
    let set = inline_init(cw);
    // Again if another test moved the code epoch, or gave the notice before the region was
    // compiled (it then has no notice exit).
    for _ in 0..50 {
        if cw == PC64 {
            runtime::x87_notice_reset();
        }
        let mut ctx = context(p);
        let done = std::thread::scope(|s| {
            s.spawn(|| {
                enter(&mut ctx, 3);
                set(&mut ctx);
                install(&ctx, p);
                let r = JIT.with(|j| {
                    let mut j = j.borrow_mut();
                    let j = j.as_mut().unwrap();
                    let (first, second) = (index(j, at(0)), index(j, at(1)));
                    assert!(j.links.is_some(), "chaining is off");
                    let checked = runtime::code_epoch::get();
                    check_all(j, &ctx);
                    let (_, last, frame) = j.exec_chain(&mut ctx, first, CHAIN_MAX);
                    if j.entered_at != checked || (frame == 0 && cw == PC64) {
                        return None;
                    }
                    Some(Inline {
                        frame,
                        last,
                        first,
                        second,
                        doomed: j.doomed.clone(),
                        second_dropped: matches!(j.map.get(&at(1)), Some(Ent::Count(0))),
                        first_kept: matches!(j.map.get(&at(0)), Some(&Ent::Done(i)) if i == first),
                        flips_second: j.flips.get(&at(1)).copied(),
                        flips_first: j.flips.get(&at(0)).copied(),
                        open: j.open.rets().to_vec(),
                    })
                });
                JIT.with(|j| j.borrow_mut().take());
                r
            })
            .join()
            .expect("the run's thread")
        });
        if let Some(e) = done {
            return e;
        }
    }
    panic!("the code epoch or the notice never stood still");
}

/// The chain's second region left from an inline frame: it is the one doomed (retired by the
/// hook once it has the frames), not the chain's first; the chain's call still open; the same
/// program under the interpreter and the JIT leave the same.
fn check_inline(name: &str, cw: u16, mode: bool) {
    let p = inline_prog();
    let e = chain_inline(&p, cw);
    assert_ne!(e.frame, 0, "{name}: from the inline frame");
    assert_eq!(
        e.last, e.second,
        "{name}: the chain's last region left (S_CUR)"
    );
    assert_ne!(e.first, e.second);
    assert_eq!(
        e.doomed,
        [e.second],
        "{name}: the region that left is doomed"
    );
    assert!(e.second_dropped, "{name}: its head counts again");
    assert!(
        e.first_kept,
        "{name}: the chain's first region is not dropped"
    );
    let flips = if mode { Some(1) } else { None };
    assert_eq!(
        e.flips_second, flips,
        "{name}: a mode exit counts for its head"
    );
    assert_eq!(
        e.flips_first, None,
        "{name}: nothing counted for the chain's first"
    );
    assert_eq!(e.open, [K], "{name}: the chain's call left open");
    if !mode {
        assert_ne!(runtime::x87_noted() & 2, 0, "{name}: the notice given");
    }
    let left = same(name, &p, &inline_init(cw));
    assert_eq!(left.to, DONE, "{name}: returned out");
}

/// A mode exit mid-region (after an inlined fldcw) from an inline frame of a chained region.
#[test]
fn chain_mode_exit_in_an_inline_frame() {
    let _serial = serial();
    check_inline("inline mode", UP, true);
}

/// A notice exit (an inlined fldcw of PC 64 bits) from an inline frame of a chained region.
#[test]
fn chain_note_exit_in_an_inline_frame() {
    let _serial = serial();
    check_inline("inline note", PC64, false);
}
