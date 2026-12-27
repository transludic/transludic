//! Regions run: each case is assembled into a test Context's guest memory, formed, lowered,
//! compiled to wasm and run by wasmtime, then checked against the interpreter's own steps with
//! the difftest's comparison (`diff_run`: registers, flags, the exit and every byte either side
//! wrote), from many starting states. The interpreter is the oracle here, as in THESEUS_JIT=2.

use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::interp_api::{add_code_range, set_enabled};
use runtime::{CPU, Context, Flags, Memory};

use crate::{CompLog, KEEP_RETIRED, NAMES, RETIRED_RECS, dump};
use crate::{
    Ent, JIT, Jit, MAX_SLOTS, MAX_STALE, RECS, SLOT, SLOTS, Slots, diff_run, form_region, front,
    hook, install_jit, thread_gone,
};

/// Case k is assembled at CODE + k * SPAN.
pub(crate) const CODE: u32 = 0x1000;
pub(crate) const SPAN: u32 = 0x100;
pub(crate) const DATA: u32 = 0xC_0000;
pub(crate) const STACK: u32 = 0xF_0000;
/// The return address the stack holds on entry (a frame-0 `ret` leaves the region there).
pub(crate) const DONE: u32 = 0xE_E000;

pub(crate) type Asm = Box<dyn Fn(&mut CodeAssembler) -> Result<(), IcedError>>;

/// The test thread holding SERIAL (the JIT's statics: the engine's memory base, the code
/// ranges): one test at a time.
static SERIAL_HOLDER: Holder = Mutex::new(None);

/// The longest one holder may keep SERIAL while others wait: far longer than any one test
/// holds it, so it only runs out when a live holder never released it (it hangs).
const SERIAL_WAIT: std::time::Duration = std::time::Duration::from_secs(900);

/// A `lock_bounded` lock: its holder, None while free. A guard leaked instead of dropped
/// leaves its holder here.
pub(crate) type Holder = Mutex<Option<Taker>>;

/// Who took a `lock_bounded` lock (thread name and id), when, and whether that thread is
/// still running.
#[derive(Clone)]
pub(crate) struct Taker {
    who: String,
    id: std::thread::ThreadId,
    at: std::time::Instant,
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Cleared when its thread exits (thread-local destructors run after a panic too).
struct Alive(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

thread_local! {
    static ALIVE: Alive = Alive(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
}

/// One JIT test at a time (tests_ext and tests_flags too). A guard skipped instead of dropped
/// (a non-local exit past its frame: a panic unwinding through compiled code) must not fail
/// every later test: the lock is taken over once its holder's thread has exited, and the wait
/// on a live holder is bounded and names it.
/// Within a `pc_scope` (which holds SERIAL) it is that scope's, and the guard frees nothing. A
/// holder that exited in a `pc_scope` without dropping it left the x87 PC force it set: it is
/// put back first.
pub(crate) fn serial() -> Bounded<'static> {
    if PC_SERIAL.with(std::cell::Cell::get) {
        return Bounded {
            holder: &SERIAL_HOLDER,
            id: std::thread::current().id(),
            nested: true,
        };
    }
    let b = lock_bounded(&SERIAL_HOLDER, SERIAL_WAIT);
    if let Some(prev) = PC_PREV.lock().unwrap_or_else(|e| e.into_inner()).take() {
        eprintln!(
            "test lock: x87 PC force {:#x} left by a holder that exited in a pc_scope: put back \
             to {prev:#x}",
            runtime::x87_pc_force()
        );
        runtime::set_x87_pc(prev == 0);
    }
    b
}

thread_local! {
    /// Set while this thread is in a `pc_scope`: its serial() calls are nested in the scope's.
    static PC_SERIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The x87 PC force (runtime x87_pc_force) a live `pc_scope` replaced, until it drops; one left
/// here by a holder that exited without dropping it is put back by the next serial().
static PC_PREV: Mutex<Option<u16>> = Mutex::new(None);

/// The process-wide x87 PC force (runtime set_x87_pc: on, PC = 24 honoured; off, the default)
/// for a test, with SERIAL held from before the force changes until after it is put back, so no
/// other JIT test (they hold SERIAL) runs under it. Take it first: the test's own serial()
/// calls, and its helpers', are nested in it. jit tests use this, never runtime::x87_pc_scope
/// (that mutex taken before SERIAL would invert the order; tests_pc_scope.rs checks).
pub(crate) fn pc_scope(on: bool) -> PcScope {
    assert!(
        !PC_SERIAL.with(std::cell::Cell::get),
        "pc_scope taken again on this thread"
    );
    let me = std::thread::current().id();
    let mine = SERIAL_HOLDER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| t.id == me);
    let serial = (!mine).then(serial);
    let prev = runtime::x87_pc_force();
    *PC_PREV.lock().unwrap_or_else(|e| e.into_inner()) = Some(prev);
    PC_SERIAL.with(|p| p.set(true));
    runtime::set_x87_pc(on);
    PcScope { _serial: serial }
}

/// A `pc_scope`: dropping it puts the force back, then frees SERIAL (if it took it).
pub(crate) struct PcScope {
    _serial: Option<Bounded<'static>>,
}

impl Drop for PcScope {
    fn drop(&mut self) {
        if let Some(prev) = PC_PREV.lock().unwrap_or_else(|e| e.into_inner()).take() {
            runtime::set_x87_pc(prev == 0);
        }
        PC_SERIAL.with(|p| p.set(false));
    }
}

/// A `lock_bounded` lock held: dropping it frees the lock if this thread still holds it (not a
/// guard nested in a `pc_scope`'s).
pub(crate) struct Bounded<'a> {
    holder: &'a Holder,
    id: std::thread::ThreadId,
    nested: bool,
}

impl Drop for Bounded<'_> {
    fn drop(&mut self) {
        if self.nested {
            return;
        }
        let mut h = self.holder.lock().unwrap_or_else(|e| e.into_inner());
        if h.as_ref().is_some_and(|t| t.id == self.id) {
            *h = None;
        }
    }
}

/// The lock `holder` taken (poison ignored) for this thread until the guard drops; taken over
/// from a holder whose thread has exited without dropping its guard. Panics naming the holder
/// if, while this thread waits, one live holder has kept it for `limit`, and at once if this
/// thread holds it already (it would wait on itself).
pub(crate) fn lock_bounded(holder: &Holder, limit: std::time::Duration) -> Bounded<'_> {
    let me = std::thread::current();
    loop {
        let mut h = holder.lock().unwrap_or_else(|e| e.into_inner());
        let free = match &*h {
            None => true,
            Some(t) if !t.alive.load(std::sync::atomic::Ordering::SeqCst) => {
                eprintln!(
                    "test lock: {} exited holding it (its guard skipped by a non-local exit); \
                     taken over by {}",
                    t.who,
                    me.name().unwrap_or("unnamed")
                );
                true
            }
            Some(t) if t.id == std::thread::current().id() => {
                panic!(
                    "test lock taken again by {}, which holds it: it would wait on itself",
                    t.who
                )
            }
            Some(t) if t.at.elapsed() >= limit => panic!(
                "test lock held for {limit:?}, last taken by {}: it hangs (its thread is still \
                 running)",
                t.who
            ),
            Some(_) => false,
        };
        if free {
            *h = Some(Taker {
                who: me.name().unwrap_or("unnamed").to_string(),
                id: me.id(),
                at: std::time::Instant::now(),
                alive: ALIVE.with(|a| a.0.clone()),
            });
            return Bounded {
                holder,
                id: me.id(),
                nested: false,
            };
        }
        drop(h);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A guard leaked by a thread that has exited (a panic through compiled code skipping its
/// drop) is taken over by the next taker instead of failing every later test.
#[test]
fn lock_bounded_takes_over_from_a_leaker() {
    static H: Holder = Mutex::new(None);
    let limit = std::time::Duration::from_secs(600);
    std::thread::Builder::new()
        .name("leaker".into())
        .spawn(move || std::mem::forget(lock_bounded(&H, limit)))
        .unwrap()
        .join()
        .unwrap();
    let t0 = std::time::Instant::now();
    let g = lock_bounded(&H, limit);
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "waited on a dead holder"
    );
    let who = H.lock().unwrap().as_ref().map(|t| t.who.clone());
    assert_eq!(who.as_deref(), std::thread::current().name());
    drop(g);
    assert!(H.lock().unwrap().is_none(), "the guard frees the lock");
}

/// A live holder that keeps the lock past the limit fails the waiter, naming the holder,
/// instead of hanging the suite (the 8.5 h div-suite hang).
#[test]
fn lock_bounded_names_a_hanging_holder() {
    static H: Holder = Mutex::new(None);
    let limit = std::time::Duration::from_millis(300);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let t = std::thread::Builder::new()
        .name("hanger".into())
        .spawn(move || {
            let _g = lock_bounded(&H, limit);
            held_tx.send(()).unwrap();
            let _ = rx.recv();
        })
        .unwrap();
    held_rx.recv().unwrap();
    let e = std::panic::catch_unwind(|| drop(lock_bounded(&H, limit)))
        .expect_err("the held lock times out");
    tx.send(()).unwrap();
    t.join().unwrap();
    let msg = e.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("last taken by hanger"), "{msg}");
}

/// A thread that takes the lock it already holds fails at once instead of waiting on itself;
/// taking it again after dropping it is fine.
#[test]
fn lock_bounded_refuses_reentry() {
    static H: Holder = Mutex::new(None);
    let limit = std::time::Duration::from_secs(600);
    let e = std::thread::Builder::new()
        .name("reentrant".into())
        .spawn(move || {
            drop(lock_bounded(&H, limit));
            let _held = lock_bounded(&H, limit);
            drop(lock_bounded(&H, limit));
        })
        .unwrap()
        .join()
        .expect_err("the second take fails");
    let msg = e.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("taken again by reentrant"), "{msg}");
}

/// Starting values of interest for the operands.
pub(crate) const VALS: [u32; 13] = [
    0,
    1,
    0x7f,
    0x80,
    0xff,
    0x7fff,
    0x8000,
    0xffff,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x1234_5678,
    0xdead_beef,
];

/// Single-precision values of interest: signs, zeros, infinities, quiet and signalling NaNs
/// with payloads, denormals, the extremes.
const FVALS: [u32; 16] = [
    0x3f80_0000,
    0xbfc0_0000,
    0x0000_0000,
    0x8000_0000,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0xffc1_2345,
    0x7f80_0001,
    0xffa0_0003,
    0x0000_0001,
    0x807f_ffff,
    0x0080_0000,
    0x7f7f_ffff,
    0x3f00_0000,
    0x4049_0fdb,
];

/// The starting state: eax ecx edx ebx esi edi ebp, then flags.
#[derive(Clone, Copy, Debug)]
struct Init {
    regs: [u32; 7],
    flags: u32,
}

/// Every pair of VALS as (eax, ebx), the flags alternately clear and all set. esi and edi
/// point at DATA (the memory cases); ecx is a small count.
fn inits() -> Vec<Init> {
    let mut v = Vec::new();
    for (i, &a) in VALS.iter().enumerate() {
        for (j, &b) in VALS.iter().enumerate() {
            let set = (i + j) % 2 == 1;
            v.push(Init {
                regs: [
                    a,
                    (j as u32 % 5).wrapping_add(1),
                    a ^ b.rotate_left(8),
                    b,
                    DATA,
                    DATA + 0x40,
                    0x0bad_f00d ^ a,
                ],
                // CF PF AF ZF SF OF, and bit 1 (always set).
                flags: if set { 0x8d7 } else { 0x2 },
            });
        }
    }
    v
}

/// Compile every case as one module, then run each from every init through `diff_run`.
/// `lowered`: the cases must lower every instruction (no fallback), so the test covers the
/// front end rather than the interpreter's step.
pub(crate) fn check(cases: Vec<(String, Asm)>, lowered: bool) {
    let serial = serial();
    drop(check_mode(cases, lowered, true, &serial));
}

/// A test Context (1 MiB of guest memory) with the cases' code range registered.
pub(crate) fn test_ctx(n: u32) -> Context {
    set_enabled(true);
    assert!(CODE + n * SPAN <= DATA, "too many cases");
    add_code_range(CODE, CODE + n * SPAN, true);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // A TEB inside the data the runs fill (tests_dirflag's fs: cases): DATA + 0x80.
    ctx.cpu.regs.fs_base = DATA + 0x80;
    ctx
}

/// Assemble case `f` at `at` into ctx's memory.
pub(crate) fn put(ctx: &mut Context, at: u32, name: &str, f: &Asm) {
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap_or_else(|e| panic!("{name}: {e}"));
    let bytes = a
        .assemble(at as u64)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(bytes.len() < SPAN as usize, "{name}: {} bytes", bytes.len());
    for (o, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(at + o as u32, *b);
    }
}

/// `check`, compiling in place (`sync`) or through the compile queue. The caller holds the
/// SERIAL lock (`_serial`) until it has dropped the returned Jit: Jit::drop retires its regions'
/// records and frees its state slot, which other JIT tests must not see half done.
fn check_mode(
    cases: Vec<(String, Asm)>,
    lowered: bool,
    sync: bool,
    _serial: &Bounded<'static>,
) -> Jit {
    let n = cases.len() as u32;
    let mut ctx = test_ctx(n);
    let mut heads = Vec::new();
    for (k, (name, f)) in cases.iter().enumerate() {
        let at = CODE + k as u32 * SPAN;
        put(&mut ctx, at, name, f);
        if lowered {
            let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
            let plain = |a: u32| (at..at + SPAN).contains(&a);
            let f = front::form(at, &read, &plain).expect("region");
            let (_, st) = front::lower(&f);
            assert_eq!(st.fallbacks, 0, "{name}: falls back");
        }
        heads.push(at);
    }
    // Each run starts from the cases' own code (self-modifying cases change it).
    let code: Vec<u8> = (0..n * SPAN)
        .map(|o| ctx.memory.read::<u8>(CODE + o))
        .collect();
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.log_stores = true;
    j.sync = sync;
    j.pending = heads.clone();
    // BATCH heads per module.
    while !j.pending.is_empty() {
        j.compile_batch(&ctx);
        j.collect(true);
    }
    let inits = inits();
    for ((name, _), &h) in cases.iter().zip(&heads) {
        let Some(&Ent::Done(i)) = j.map.get(&h) else {
            panic!("{name}: not compiled");
        };
        for (k, init) in inits.iter().enumerate() {
            let [v0, v1, v2, v3, v4, v5, v6] = init.regs;
            let r = &mut ctx.cpu.regs;
            (r.eax, r.ecx, r.edx, r.ebx, r.esi, r.edi, r.ebp) = (v0, v1, v2, v3, v4, v5, v6);
            r.esp = STACK;
            ctx.cpu.flags = Flags::from_bits_retain(init.flags);
            // xmm0-7 lanes from FVALS, pairing each with others as k goes.
            for (r, x) in ctx.cpu64.xmm.iter_mut().take(8).enumerate() {
                let lane = |l: usize| FVALS[(k + (k / 16 + 5) * (r * 4 + l)) % 16] as u128;
                *x = lane(0) | lane(1) << 32 | lane(2) << 64 | lane(3) << 96;
            }
            // mm0-7 dwords from VALS.
            let m = &mut ctx.cpu.mmx;
            let mms = [
                &mut m.mm0, &mut m.mm1, &mut m.mm2, &mut m.mm3, &mut m.mm4, &mut m.mm5, &mut m.mm6,
                &mut m.mm7,
            ];
            for (r, x) in mms.into_iter().enumerate() {
                let lane = |l: usize| VALS[(k + 3 * (r * 2 + l) + 1) % VALS.len()] as u64;
                *x = runtime::m64(lane(0) | lane(1) << 32);
            }
            ctx.memory.write::<u32>(STACK, DONE);
            let at = h.wrapping_sub(CODE) as usize;
            for (o, b) in code.iter().enumerate().skip(at).take(SPAN as usize) {
                ctx.memory.write::<u8>(CODE + o as u32, *b);
            }
            for w in 0..0x40u32 {
                let v = VALS[(k + w as usize) % VALS.len()] ^ w.wrapping_mul(0x0101_0101);
                ctx.memory.write::<u32>(DATA + w * 4, v);
            }
            let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
            assert!(
                bad.is_empty(),
                "{name}, init {k} {init:x?}: {}",
                bad.join("; ")
            );
            assert!(x.instrs > 0, "{name}: ran nothing");
        }
    }
    j
}

pub(crate) fn case(
    name: impl Into<String>,
    f: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static,
) -> (String, Asm) {
    (name.into(), Box::new(f))
}

/// The 16 conditional jumps, by condition code (o no b ae e ne be a s ns p np l ge le g).
pub(crate) fn jcc(a: &mut CodeAssembler, cc: usize, l: CodeLabel) -> Result<(), IcedError> {
    match cc {
        0 => a.jo(l),
        1 => a.jno(l),
        2 => a.jb(l),
        3 => a.jae(l),
        4 => a.je(l),
        5 => a.jne(l),
        6 => a.jbe(l),
        7 => a.ja(l),
        8 => a.js(l),
        9 => a.jns(l),
        10 => a.jp(l),
        11 => a.jnp(l),
        12 => a.jl(l),
        13 => a.jge(l),
        14 => a.jle(l),
        _ => a.jg(l),
    }
}

/// A two-operand ALU op in each operand form (register sizes, high bytes, immediates, memory).
macro_rules! forms2 {
    ($a:ident, $op:ident, $form:expr) => {
        match $form {
            0 => $a.$op(eax, ebx),
            1 => $a.$op(ax, bx),
            2 => $a.$op(al, bl),
            3 => $a.$op(ah, bh),
            4 => $a.$op(al, bh),
            5 => $a.$op(eax, -3i32),
            6 => $a.$op(ebx, 0x7fff_ff00i32),
            7 => $a.$op(bl, 0x80i32),
            8 => $a.$op(dword_ptr(esi + 4), eax),
            9 => $a.$op(byte_ptr(edi + 3), bh),
            _ => $a.$op(word_ptr(esi + 2), 0x7f00i32),
        }
    };
}
const FORMS2: usize = 11;

/// Each ALU op, in each form, then each condition (the fused compare-and-branch paths).
fn alu_cases(op: usize) -> Vec<(String, Asm)> {
    let names = ["add", "sub", "and", "or", "xor", "cmp", "test"];
    let mut v = Vec::new();
    for form in 0..FORMS2 {
        for cc in 0..17 {
            let name = format!("{} form {form} cc {cc}", names[op]);
            v.push(case(name, move |a| {
                match op {
                    0 => forms2!(a, add, form),
                    1 => forms2!(a, sub, form),
                    2 => forms2!(a, and, form),
                    3 => forms2!(a, or, form),
                    4 => forms2!(a, xor, form),
                    5 => forms2!(a, cmp, form),
                    _ => forms2!(a, test, form),
                }?;
                // cc 16: no branch (the flags materialised at the exit).
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(edx, dword_ptr(edx + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    v
}

#[test]
fn alu_add_sub() {
    check([0, 1].into_iter().flat_map(alu_cases).collect(), true);
}

#[test]
fn alu_logic() {
    check([2, 3, 4].into_iter().flat_map(alu_cases).collect(), true);
}

#[test]
fn alu_cmp_test() {
    check([5, 6].into_iter().flat_map(alu_cases).collect(), true);
}

/// The reg, mem form (not for `test`, which has none).
#[test]
fn alu_reg_mem() {
    let mut v = Vec::new();
    for op in 0..6 {
        for cc in [2, 4, 12, 16] {
            v.push(case(format!("op {op} reg,mem cc {cc}"), move |a| {
                let m = dword_ptr(esi + 8);
                match op {
                    0 => a.add(eax, m),
                    1 => a.sub(eax, m),
                    2 => a.and(eax, m),
                    3 => a.or(eax, m),
                    4 => a.xor(eax, m),
                    _ => a.cmp(eax, m),
                }?;
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(edx, dword_ptr(edx + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    check(v, true);
}

/// inc/dec (CF kept) in each form, then each condition.
#[test]
fn inc_dec() {
    let mut v = Vec::new();
    for dec in [false, true] {
        for form in 0..6 {
            for cc in 0..17 {
                v.push(case(
                    format!("inc/dec {dec} form {form} cc {cc}"),
                    move |a| {
                        macro_rules! one {
                            ($x:expr) => {
                                if dec { a.dec($x) } else { a.inc($x) }
                            };
                        }
                        match form {
                            0 => one!(eax),
                            1 => one!(ax),
                            2 => one!(al),
                            3 => one!(ah),
                            4 => one!(dword_ptr(esi + 4)),
                            _ => one!(byte_ptr(edi + 3)),
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    },
                ));
            }
        }
    }
    check(v, true);
}

/// The flags across block edges: an op, then all 16 conditions in a chain of blocks (each
/// tests the flags word, not the fused operands; `lea` keeps the flags).
#[test]
fn flags_across_blocks() {
    let mut v = Vec::new();
    for op in 0..4 {
        v.push(case(format!("chain {op}"), move |a| {
            match op {
                0 => a.add(eax, ebx),
                1 => a.sub(al, bl),
                2 => a.dec(eax),
                _ => a.and(ax, bx),
            }?;
            for cc in 0..16 {
                let mut l = a.create_label();
                jcc(a, cc, l)?;
                a.lea(edx, dword_ptr(edx + edx + 1))?;
                a.set_label(&mut l)?;
                a.lea(edx, dword_ptr(edx + edx))?;
            }
            a.ret()
        }));
    }
    check(v, true);
}

/// mov, movzx, movsx, lea; loads, stores and forwarding of stores to later loads.
#[test]
fn moves() {
    let v = vec![
        case("mov r", |a| {
            a.mov(ecx, eax)?;
            a.mov(dx, bx)?;
            a.mov(ah, bl)?;
            a.mov(bl, ah)?;
            a.mov(ch, 0x99i32)?;
            a.mov(esi, 0x1234_5678i32)?;
            a.ret()
        }),
        case("mov m", |a| {
            a.mov(dword_ptr(edi + 4), eax)?;
            a.mov(word_ptr(edi + 9), bx)?;
            a.mov(byte_ptr(edi + 1), bh)?;
            a.mov(ecx, dword_ptr(edi + 4))?;
            a.mov(edx, dword_ptr(edi + 8))?;
            a.mov(ah, byte_ptr(edi + 5))?;
            a.mov(dword_ptr(esi), -1i32)?;
            a.mov(byte_ptr(esi + 2), 0i32)?;
            a.mov(ebx, dword_ptr(esi))?;
            a.ret()
        }),
        case("forward", |a| {
            // Overlapping stores of other sizes, and through another base register.
            a.mov(dword_ptr(esi + 8), eax)?;
            a.mov(byte_ptr(esi + 9), bl)?;
            a.mov(ecx, dword_ptr(esi + 8))?;
            a.mov(dword_ptr(edi - 0x38), ebx)?;
            a.mov(edx, dword_ptr(esi + 8))?;
            a.mov(ebp, dword_ptr(edi - 0x38))?;
            a.ret()
        }),
        case("movzx movsx", |a| {
            a.movzx(ecx, al)?;
            a.movsx(edx, bl)?;
            a.movzx(ebp, bx)?;
            a.movsx(esi, ax)?;
            a.movsx(cx, ah)?;
            a.movzx(dx, bh)?;
            a.movsx(eax, byte_ptr(edi + 1))?;
            a.movzx(ebx, word_ptr(edi + 6))?;
            a.movsx(ebx, word_ptr(edi + 7))?;
            a.ret()
        }),
        case("lea", |a| {
            a.lea(ecx, dword_ptr(eax + ebx * 4 + 0x10))?;
            a.lea(edx, dword_ptr(ebx * 8 - 1))?;
            a.lea(ebp, dword_ptr(eax + eax * 2))?;
            a.lea(esi, dword_ptr(esi + edi - 0x1234))?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// push and pop, of registers, immediates and memory; esp itself.
#[test]
fn stack() {
    let v = vec![
        case("push pop", |a| {
            a.push(eax)?;
            a.push(-2i32)?;
            a.push(dword_ptr(esi + 4))?;
            a.pop(ecx)?;
            a.pop(edx)?;
            a.pop(ebx)?;
            a.ret()
        }),
        case("esp", |a| {
            a.push(esp)?;
            a.pop(eax)?;
            a.push(esp)?;
            a.pop(esp)?;
            a.mov(dword_ptr(esp - 4), ebx)?;
            a.mov(ecx, dword_ptr(esp))?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// Calls the region runs inline: nested, `ret n`, a call in a loop, and a loop long enough to
/// poll.
#[test]
fn calls_and_loops() {
    let v = vec![
        case("inline", |a| {
            let mut f = a.create_label();
            let mut g = a.create_label();
            a.push(ebx)?;
            a.call(f)?;
            a.add(eax, 1i32)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.add(eax, dword_ptr(esp + 4))?;
            a.call(g)?;
            a.ret_1(4i32)?;
            a.set_label(&mut g)?;
            a.sub(eax, ebx)?;
            a.ret()
        }),
        case("call in loop", |a| {
            let mut f = a.create_label();
            let mut top = a.create_label();
            a.mov(ecx, 100i32)?;
            a.set_label(&mut top)?;
            a.call(f)?;
            a.dec(ecx)?;
            a.jne(top)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.add(eax, ecx)?;
            a.xor(ebx, eax)?;
            a.ret()
        }),
        case("poll", |a| {
            let mut top = a.create_label();
            a.mov(ecx, 300i32)?;
            a.set_label(&mut top)?;
            a.add(eax, ecx)?;
            a.mov(byte_ptr(esi + 1), al)?;
            a.sub(ecx, 1i32)?;
            a.jne(top)?;
            a.ret()
        }),
        case("indirect out", |a| {
            a.mov(ecx, DONE as i32)?;
            a.add(eax, ebx)?;
            a.jmp(ecx)
        }),
    ];
    check(v, true);
}

/// Instructions the front end leaves to the interpreter (fallbacks), between lowered ones: the
/// state goes through the state struct both ways.
#[test]
fn fallbacks() {
    let v = vec![
        case("shift by cl, mul", |a| {
            a.add(eax, ebx)?;
            a.shl(edx, cl)?;
            a.mul(ebx)?;
            let mut l = a.create_label();
            a.jb(l)?;
            a.inc(ebp)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        case("cmov from memory, bsf", |a| {
            a.cmp(eax, ebx)?;
            a.cmovb(edx, dword_ptr(esi + 4))?;
            a.bsf(ecx, ebx)?;
            a.ret()
        }),
    ];
    check(v, false);
}

/// Flag liveness counts only the flags an instruction surely writes as the interpreter runs
/// it: imul keeps SF ZF PF, and a shift by a count of 0 keeps them all. Each case reads, after
/// a block edge, a flag set before the edge.
#[test]
fn liveness_undefined_flags() {
    let v = vec![
        case("imul keeps zf", |a| {
            let mut b = a.create_label();
            let mut x = a.create_label();
            a.cmp(eax, ebx)?;
            a.jmp(b)?;
            a.set_label(&mut b)?;
            a.imul_2(ecx, edx)?;
            a.je(x)?;
            a.lea(edx, dword_ptr(edx + 1))?;
            a.set_label(&mut x)?;
            a.ret()
        }),
        case("shift by 0 keeps flags", |a| {
            let mut b = a.create_label();
            let mut x = a.create_label();
            a.mov(ecx, 0i32)?;
            a.cmp(eax, ebx)?;
            a.jmp(b)?;
            a.set_label(&mut b)?;
            a.shl(edx, cl)?;
            a.jl(x)?;
            a.lea(edx, dword_ptr(edx + 1))?;
            a.set_label(&mut x)?;
            a.ret()
        }),
        case("repe cmpsb with ecx 0 keeps flags", |a| {
            let mut b = a.create_label();
            let mut x = a.create_label();
            a.mov(ecx, 0i32)?;
            a.cmp(eax, ebx)?;
            a.jmp(b)?;
            a.set_label(&mut b)?;
            a.repe().cmpsb()?;
            a.jbe(x)?;
            a.lea(edx, dword_ptr(edx + 1))?;
            a.set_label(&mut x)?;
            a.ret()
        }),
        case("repne scasb with ecx 0 keeps flags", |a| {
            let mut b = a.create_label();
            let mut x = a.create_label();
            a.xor(ecx, ecx)?;
            a.test(eax, ebx)?;
            a.jmp(b)?;
            a.set_label(&mut b)?;
            a.repne().scasb()?;
            a.js(x)?;
            a.lea(edx, dword_ptr(edx + 1))?;
            a.set_label(&mut x)?;
            a.ret()
        }),
        case("repe cmpsd with ecx > 0", |a| {
            let mut b = a.create_label();
            let mut x = a.create_label();
            a.cmp(eax, ebx)?;
            a.jmp(b)?;
            a.set_label(&mut b)?;
            a.repe().cmpsd()?;
            a.jne(x)?;
            a.lea(edx, dword_ptr(edx + 1))?;
            a.set_label(&mut x)?;
            a.ret()
        }),
    ];
    check(v, false);
}

/// One-operand ops (not, neg) in each form, then each condition.
#[test]
fn not_neg() {
    let mut v = Vec::new();
    for neg in [false, true] {
        for form in 0..6 {
            for cc in 0..17 {
                v.push(case(format!("neg {neg} form {form} cc {cc}"), move |a| {
                    macro_rules! one {
                        ($x:expr) => {
                            if neg { a.neg($x) } else { a.not($x) }
                        };
                    }
                    // not leaves the flags: set them first.
                    a.cmp(ebx, ecx)?;
                    match form {
                        0 => one!(eax),
                        1 => one!(ax),
                        2 => one!(al),
                        3 => one!(ah),
                        4 => one!(dword_ptr(esi + 4)),
                        _ => one!(byte_ptr(edi + 3)),
                    }?;
                    if cc < 16 {
                        let mut l = a.create_label();
                        jcc(a, cc, l)?;
                        a.lea(edx, dword_ptr(edx + 1))?;
                        a.set_label(&mut l)?;
                    }
                    a.ret()
                }));
            }
        }
    }
    check(v, true);
}

/// adc and sbb in each form, then each condition; the carry in from the starting flags and
/// from a pending add.
#[test]
fn adc_sbb() {
    let mut v = Vec::new();
    for sbb in [false, true] {
        for pre in [false, true] {
            for form in 0..FORMS2 {
                for cc in [2, 3, 4, 5, 6, 7, 8, 10, 12, 13, 14, 15, 0, 16] {
                    let name = format!("sbb {sbb} pre {pre} form {form} cc {cc}");
                    v.push(case(name, move |a| {
                        if pre {
                            a.add(edx, ebp)?;
                        }
                        if sbb {
                            forms2!(a, sbb, form)
                        } else {
                            forms2!(a, adc, form)
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    }));
                }
            }
        }
    }
    check(v, true);
}

/// Shifts by immediate counts (0, 1, up to the width less 1), each size and memory, then a
/// condition.
#[test]
fn shifts() {
    let mut v = Vec::new();
    for op in 0..3 {
        for (form, counts) in [
            (0, &[0, 1, 2, 7, 16, 31][..]),
            (1, &[1, 3, 15][..]),
            (2, &[1, 4, 7][..]),
            (3, &[1, 7][..]),
            (4, &[1, 5, 31][..]),
            (5, &[1, 6][..]),
        ] {
            for &n in counts {
                for cc in [0, 2, 4, 8, 10, 12, 14, 16] {
                    let name = format!("shift {op} form {form} n {n} cc {cc}");
                    v.push(case(name, move |a| {
                        macro_rules! sh {
                            ($x:expr) => {
                                match op {
                                    0 => a.shl($x, n),
                                    1 => a.shr($x, n),
                                    _ => a.sar($x, n),
                                }
                            };
                        }
                        a.cmp(ebx, ecx)?;
                        match form {
                            0 => sh!(eax),
                            1 => sh!(ax),
                            2 => sh!(al),
                            3 => sh!(bh),
                            4 => sh!(dword_ptr(esi + 4)),
                            _ => sh!(byte_ptr(edi + 3)),
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    }));
                }
            }
        }
    }
    check(v, true);
}

/// 32-bit shifts by cl: counts 0 (flags and value kept), 1, 31 and the counts masked to 5 bits
/// (32, 33, 0xff), in a register and in memory, after a cmp that sets every flag; then each
/// condition the shift defines.
#[test]
fn shifts_cl() {
    let mut v = Vec::new();
    for op in 0..3 {
        for form in 0..3 {
            for n in [0u32, 1, 7, 31, 32, 33, 0xff] {
                for cc in [0, 2, 4, 8, 10, 16] {
                    let name = format!("shift cl {op} form {form} n {n} cc {cc}");
                    v.push(case(name, move |a| {
                        macro_rules! sh {
                            ($x:expr) => {
                                match op {
                                    0 => a.shl($x, cl),
                                    1 => a.shr($x, cl),
                                    _ => a.sar($x, cl),
                                }
                            };
                        }
                        a.mov(ecx, n)?;
                        a.cmp(ebx, edx)?;
                        match form {
                            0 => sh!(eax),
                            1 => sh!(edx),
                            _ => sh!(dword_ptr(esi + 4)),
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    }));
                }
            }
        }
    }
    check(v, true);
}

/// rcr by immediate counts (1 up to the width less 1), each size and memory, with CF in from
/// the starting flags, from a pending add and from a pending shift; then a condition on CF/OF
/// or on the ZF/SF it keeps.
#[test]
fn rcr() {
    let mut v = Vec::new();
    for pre in 0..3 {
        for (form, counts) in [
            (0, &[1, 2, 16, 31][..]),
            (1, &[1, 3, 15][..]),
            (2, &[1, 4, 7][..]),
            (3, &[1, 7][..]),
            (4, &[1, 5, 31][..]),
            (5, &[1, 6][..]),
        ] {
            for &n in counts {
                for cc in [0, 2, 4, 8, 16] {
                    let name = format!("rcr pre {pre} form {form} n {n} cc {cc}");
                    v.push(case(name, move |a| {
                        match pre {
                            0 => a.cmp(ebx, ecx),
                            1 => a.add(edx, ebp),
                            _ => a.shr(edx, 1),
                        }?;
                        match form {
                            0 => a.rcr(eax, n),
                            1 => a.rcr(ax, n),
                            2 => a.rcr(al, n),
                            3 => a.rcr(bh, n),
                            4 => a.rcr(dword_ptr(esi + 4), n),
                            _ => a.rcr(byte_ptr(edi + 3), n),
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    }));
                }
            }
        }
    }
    check(v, true);
}

/// imul's 2- and 3-operand forms; CF and OF from it, ZF and SF kept from the cmp before.
#[test]
fn imul() {
    let mut v = Vec::new();
    for form in 0..7 {
        for cc in [0, 1, 2, 4, 8, 10, 12, 16] {
            v.push(case(format!("imul form {form} cc {cc}"), move |a| {
                a.cmp(ebx, ecx)?;
                match form {
                    0 => a.imul_2(eax, ebx),
                    1 => a.imul_2(ax, bx),
                    2 => a.imul_3(ecx, eax, -3i32),
                    3 => a.imul_3(ecx, ebx, 0x1234_5678i32),
                    4 => a.imul_3(cx, ax, 0x7f00i32),
                    5 => a.imul_2(edx, dword_ptr(esi + 4)),
                    _ => a.imul_3(ebp, dword_ptr(edi + 2), 100i32),
                }?;
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(edx, dword_ptr(edx + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    check(v, true);
}

/// mul's one-operand forms (8, 16, 32 bits; register, high byte, memory); CF and OF from it,
/// ZF and SF kept from the cmp before; lowered (no fallback).
#[test]
fn mul() {
    let mut v = Vec::new();
    for form in 0..9 {
        for cc in [0, 2, 4, 8, 16] {
            v.push(case(format!("mul form {form} cc {cc}"), move |a| {
                a.cmp(ebx, ecx)?;
                match form {
                    0 => a.mul(ebx),
                    1 => a.mul(eax),
                    2 => a.mul(bx),
                    3 => a.mul(cl),
                    4 => a.mul(ch),
                    5 => a.mul(dword_ptr(esi + 4)),
                    6 => a.mul(word_ptr(edi + 2)),
                    7 => a.mul(byte_ptr(esi + 1)),
                    _ => a.mul(dl),
                }?;
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(ebp, dword_ptr(ebp + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    check(v, true);
}

/// setcc and cmovcc on each condition, after a compare (fused) and after an add.
#[test]
fn setcc_cmov() {
    let mut v = Vec::new();
    for add in [false, true] {
        for cc in 0..16usize {
            v.push(case(format!("setcc/cmov add {add} cc {cc}"), move |a| {
                if add {
                    a.add(eax, ebx)?;
                } else {
                    a.cmp(eax, ebx)?;
                }
                let byte_regs = [
                    cl, ch, dl, dh, cl, ch, dl, dh, cl, ch, dl, dh, cl, ch, dl, dh,
                ];
                match cc {
                    0 => a.seto(byte_regs[cc]),
                    1 => a.setno(byte_regs[cc]),
                    2 => a.setb(byte_regs[cc]),
                    3 => a.setae(byte_ptr(esi + 1)),
                    4 => a.sete(byte_regs[cc]),
                    5 => a.setne(byte_regs[cc]),
                    6 => a.setbe(byte_regs[cc]),
                    7 => a.seta(byte_ptr(edi + 7)),
                    8 => a.sets(byte_regs[cc]),
                    9 => a.setns(byte_regs[cc]),
                    10 => a.setp(byte_regs[cc]),
                    11 => a.setnp(byte_regs[cc]),
                    12 => a.setl(byte_regs[cc]),
                    13 => a.setge(byte_regs[cc]),
                    14 => a.setle(byte_regs[cc]),
                    _ => a.setg(byte_regs[cc]),
                }?;
                match cc {
                    0 => a.cmovo(ebp, ebx),
                    1 => a.cmovno(ebp, ebx),
                    2 => a.cmovb(bp, bx),
                    3 => a.cmovae(ebp, ebx),
                    4 => a.cmove(ebp, ebx),
                    5 => a.cmovne(bp, bx),
                    6 => a.cmovbe(ebp, ebx),
                    7 => a.cmova(ebp, ebx),
                    8 => a.cmovs(ebp, ebx),
                    9 => a.cmovns(ebp, ebx),
                    10 => a.cmovp(ebp, ebx),
                    11 => a.cmovnp(ebp, ebx),
                    12 => a.cmovl(ebp, ebx),
                    13 => a.cmovge(bp, bx),
                    14 => a.cmovle(ebp, ebx),
                    _ => a.cmovg(ebp, ebx),
                }?;
                a.ret()
            }));
        }
    }
    check(v, true);
}

/// xchg of registers, leave, cdq, cwde, nop.
#[test]
fn misc_ops() {
    let v = vec![
        case("xchg", |a| {
            a.xchg(eax, ebx)?;
            a.xchg(cl, ch)?;
            a.xchg(dx, bx)?;
            a.xchg(ah, al)?;
            a.ret()
        }),
        case("frame", |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.sub(esp, 8i32)?;
            a.mov(dword_ptr(ebp - 4), eax)?;
            a.mov(ecx, dword_ptr(ebp - 4))?;
            a.leave()?;
            a.ret()
        }),
        case("cdq cwde nop", |a| {
            a.cdq()?;
            a.mov(ecx, edx)?;
            a.mov(eax, ebx)?;
            a.cwde()?;
            a.nop()?;
            a.cdq()?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// leave with a 66 prefix pops bp (and esp = ebp + 2): a fallback, not the 32-bit lowering.
#[test]
fn leave_66() {
    let d = iced_x86::Decoder::new(32, &[0x66, 0xc9], 0).decode();
    assert!(!front::jit_supported(&d), "66 leave lowered");
    let v = vec![case("leave with a 66 prefix", |a| {
        a.mov(ebp, esp)?;
        a.sub(esp, 8i32)?;
        a.db(&[0x66, 0xc9])?;
        a.sub(esp, 2i32)?;
        a.ret()
    })];
    check(v, false);
}

/// Regions compiled through the compile queue run exactly as compiled in place.
#[test]
fn queue_runs() {
    let mut v = alu_cases(0);
    v.truncate(40);
    let serial = serial();
    drop(check_mode(v, true, false, &serial));
}

/// A loop: the region the queue tests compile.
fn queue_case() -> (String, Asm) {
    case("loop", |a| {
        let mut l = a.create_label();
        a.set_label(&mut l)?;
        a.add(eax, ebx)?;
        a.dec(ecx)?;
        a.jne(l)?;
        a.ret()
    })
}

/// Through the queue: a head in flight is interpreted and never asked for twice, however
/// often it is entered; once its module is back, a lookup publishes it.
#[test]
fn queue_dedupe_and_publish() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    let hot = crate::HOT.load(std::sync::atomic::Ordering::Relaxed);
    for _ in 0..hot.saturating_sub(1) {
        assert!(j.lookup(&ctx, CODE).is_none(), "compiled before HOT");
    }
    // The HOT-th entry joins a batch; HOT more flush it to the queue.
    for _ in 0..=hot {
        assert!(j.lookup(&ctx, CODE).is_none(), "the compile waited");
    }
    assert_eq!((j.next_id, j.inflight.len()), (1, 1), "one request");
    assert!(matches!(j.map.get(&CODE), Some(Ent::InFlight(_))));
    // Entries while in flight ask for nothing more (dedupe).
    let mut published = None;
    for _ in 0..10 * hot {
        if let Some(i) = j.lookup(&ctx, CODE) {
            published = Some(i);
            break;
        }
    }
    assert_eq!(j.next_id, 1, "asked twice");
    if published.is_none() {
        j.collect(true);
        published = j.lookup(&ctx, CODE);
    }
    let i = published.expect("published");
    assert!(j.inflight.is_empty());
    assert!(j.same_code(&ctx, i));
}

/// A region in flight covers the heads its blocks start at: entering one meanwhile asks for
/// nothing (no second region over the same code while the first compiles), and once the
/// module is published it counts from 0 again.
#[test]
fn queue_covered_heads_wait() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let f = case("jmp into a loop", |a| {
        let mut l = a.create_label();
        a.mov(edx, 0i32)?;
        a.jmp(l)?;
        a.set_label(&mut l)?;
        a.add(eax, ebx)?;
        a.dec(ecx)?;
        a.jne(l)?;
        a.ret()
    });
    put(&mut ctx, CODE, &f.0, &f.1);
    // The loop's head: after mov edx, 0 (5 bytes) and jmp short (2).
    let inner = CODE + 7;
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    let held = hold_back(&mut j);
    let hot = crate::HOT.load(std::sync::atomic::Ordering::Relaxed);
    for _ in 0..2 * hot {
        assert!(j.lookup(&ctx, CODE).is_none(), "the compile waited");
    }
    assert_eq!((j.next_id, j.inflight.len()), (1, 1), "one request");
    assert!(
        matches!(j.map.get(&inner), Some(Ent::Covered(0))),
        "the loop head isn't covered"
    );
    for _ in 0..4 * hot {
        let _ = j.lookup(&ctx, inner);
    }
    assert_eq!(
        j.next_id, 1,
        "the covered head asked for a region of its own"
    );
    release(&mut j, &held);
    assert!(j.inflight.is_empty());
    assert!(
        matches!(j.map.get(&inner), Some(Ent::Count(0))),
        "the loop head still covered after the publish"
    );
}

// ---- Heads a region of the batch holds (issue 2742).

/// `contained` on heads 1, 2, ... whose regions run the blocks listed.
fn contained_of(blocks: &[&[u32]]) -> Vec<bool> {
    let heads: Vec<u32> = (1..=blocks.len() as u32).collect();
    let sets: Vec<_> = blocks.iter().map(|b| b.iter().copied().collect()).collect();
    crate::contained(&heads, &sets)
}

#[test]
fn contained_heads() {
    // Siblings: 2 and 3 are blocks of 1, whichever was asked for first.
    assert_eq!(contained_of(&[&[1, 2, 3], &[2], &[3]]), [false, true, true]);
    assert_eq!(contained_of(&[&[1], &[2], &[1, 2, 3]]), [true, true, false]);
    // A loop's blocks hold each other: the first asked for stays, alone.
    assert_eq!(contained_of(&[&[1, 2], &[1, 2]]), [false, true]);
    let l: &[u32] = &[1, 2, 3];
    assert_eq!(contained_of(&[l, l, l]), [false, true, true]);
    // A chain: 1 holds 2, 2 holds 3, 1 doesn't hold 3. 3 is only dropped if 2 is kept.
    for (b, name) in [
        ([&[1, 2][..], &[2, 3], &[3]], "1 2 3"),
        ([&[1][..], &[1, 2], &[2, 3]], "3 2 1"),
        ([&[1][..], &[2, 3], &[3, 1]], "2 3 1"),
    ] {
        let out = contained_of(&b);
        for k in 0..out.len() {
            let held = b
                .iter()
                .zip(&out)
                .any(|(b, &gone)| !gone && b.contains(&(k as u32 + 1)));
            assert!(held, "chain {name}: no kept region holds {}", k + 1);
        }
        assert_eq!(out.iter().filter(|&&o| o).count(), 1, "chain {name}");
    }
    // Nothing in common: all stay.
    assert_eq!(contained_of(&[&[1], &[2]]), [false, false]);
}

/// CODE: an entry block, then a loop whose head is at the returned address.
fn put_loop(ctx: &mut Context, at: u32) -> u32 {
    let f = case("jmp into a loop", |a| {
        let mut l = a.create_label();
        a.mov(edx, 0i32)?;
        a.jmp(l)?;
        a.set_label(&mut l)?;
        a.add(eax, ebx)?;
        a.dec(ecx)?;
        a.jne(l)?;
        a.ret()
    });
    put(ctx, at, &f.0, &f.1);
    at + 7
}

/// Hold back what `j` asks the compile threads for: nothing is published before `release`,
/// however slowly the test runs.
fn hold_back(j: &mut Jit) -> std::sync::mpsc::Receiver<crate::Job> {
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    j.tx = Some(tx);
    rx
}

/// Compile and publish the one batch held back.
fn release(j: &mut Jit, held: &std::sync::mpsc::Receiver<crate::Job>) {
    j.tx = None;
    let job = held.try_recv().expect("a batch");
    crate::queue().send(job).expect("the compile threads");
    j.collect(true);
}

/// Make `heads` hot: waiting for a batch, as `lookup` leaves them.
fn wait_for_batch(j: &mut Jit, heads: &[u32]) {
    for &h in heads {
        j.map.insert(h, Ent::Pending(0));
        j.pending.push(h);
    }
}

/// Of two heads that get hot together, the one the other's region runs is not compiled: it is
/// Covered until the publish and counts from 0 then; entered HOT times more it gets a region of
/// its own.
#[test]
fn queue_drops_a_contained_sibling() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let inner = put_loop(&mut ctx, CODE);
    let hot = crate::HOT.load(Relaxed);
    for sync in [false, true] {
        let mut j = Jit::new(&ctx).expect("a state slot");
        j.sync = sync;
        let held = hold_back(&mut j);
        wait_for_batch(&mut j, &[inner, CODE]);
        j.compile_batch(&ctx);
        if !sync {
            let heads: Vec<u32> = j.inflight[&0].regions.iter().map(|r| r.pc).collect();
            assert_eq!(heads, [CODE], "the regions in the batch");
            assert!(matches!(j.map.get(&inner), Some(Ent::Covered(0))));
            for _ in 0..3 * hot {
                let _ = j.lookup(&ctx, inner);
            }
            assert_eq!((j.next_id, j.pending.len()), (1, 0), "asked for meanwhile");
            release(&mut j, &held);
        }
        assert!(matches!(j.map.get(&CODE), Some(Ent::Done(_))));
        assert!(
            matches!(j.map.get(&inner), Some(Ent::Count(0))),
            "sync {sync}: the dropped head doesn't count again"
        );
        assert_eq!(j.regions.iter().flatten().count(), 1);
        let mut n = 0;
        while !matches!(j.map.get(&inner), Some(Ent::Done(_))) {
            let _ = j.lookup(&ctx, inner);
            j.collect(true);
            n += 1;
            assert!(n <= 3 * hot, "sync {sync}: no region of its own");
        }
        assert!(n >= hot, "sync {sync}: compiled after {n} entries");
    }
}

/// A head that is only run inside an inline copy (a callee) is contained too, as `covers` has it.
#[test]
fn queue_drops_an_inlined_callee() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    // The call is 5 bytes, the ret 1: the callee at CODE + 6.
    let f = case("call a leaf", |a| {
        let mut l = a.create_label();
        a.call(l)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.add(eax, ebx)?;
        a.ret()
    });
    put(&mut ctx, CODE, &f.0, &f.1);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    wait_for_batch(&mut j, &[CODE + 6, CODE]);
    j.compile_batch(&ctx);
    let heads: Vec<u32> = j.inflight[&0].regions.iter().map(|r| r.pc).collect();
    assert_eq!(heads, [CODE]);
}

/// A head left waiting for the next batch (this one is full) that a region of this one runs is
/// dropped as well; one that no region holds keeps waiting.
#[test]
fn queue_drops_a_contained_waiting_head() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let n = crate::BATCH.load(Relaxed);
    let mut heads: Vec<u32> = (0..n).map(|k| CODE + k * SPAN).collect();
    let inner = heads.iter().map(|&h| put_loop(&mut ctx, h)).next_back();
    let other = put_loop(&mut ctx, CODE + n * SPAN);
    heads.extend([inner.expect("a head"), other]);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    wait_for_batch(&mut j, &heads);
    j.compile_batch(&ctx);
    assert_eq!(j.inflight[&0].regions.len() as u32, n);
    assert_eq!(j.pending, [other], "still waiting");
    assert!(matches!(
        j.map.get(&heads[n as usize]),
        Some(Ent::Covered(0))
    ));
    assert!(matches!(j.map.get(&other), Some(Ent::Pending(_))));
    j.collect(true);
    assert!(matches!(j.map.get(&heads[n as usize]), Some(Ent::Count(0))));
}

/// The queue refuses the batch: a head dropped while it waited for a later batch waits again,
/// with its count, and the batch's own heads count again.
#[test]
fn queue_full_waiting_head_waits_again() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let n = crate::BATCH.load(Relaxed);
    let mut heads: Vec<u32> = (0..n).map(|k| CODE + k * SPAN).collect();
    let inner = heads.iter().map(|&h| put_loop(&mut ctx, h)).next_back();
    let inner = inner.expect("a head");
    heads.push(inner);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    let (tx, _rx) = std::sync::mpsc::sync_channel(0);
    j.tx = Some(tx);
    wait_for_batch(&mut j, &heads);
    j.map.insert(inner, Ent::Pending(7));
    j.compile_batch(&ctx);
    assert!(j.inflight.is_empty(), "the request went through");
    assert_eq!(j.pending, [inner], "doesn't wait again");
    assert!(matches!(j.map.get(&inner), Some(Ent::Pending(7))));
    assert!(matches!(j.map.get(&CODE), Some(Ent::Count(0))));
}

/// The queue refuses the batch, or its module fails: the dropped head counts again, not
/// Covered for good.
#[test]
fn queue_full_or_failed_uncovers() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let inner = put_loop(&mut ctx, CODE);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    // No room and nobody receiving: try_send fails.
    let (tx, _rx) = std::sync::mpsc::sync_channel(0);
    j.tx = Some(tx);
    wait_for_batch(&mut j, &[inner, CODE]);
    j.compile_batch(&ctx);
    assert!(j.inflight.is_empty(), "the request went through");
    for h in [CODE, inner] {
        assert!(matches!(j.map.get(&h), Some(Ent::Count(0))), "{h:#x}");
    }
    wait_for_batch(&mut j, &[inner, CODE]);
    let (batch, _) = j.form_batch(&ctx).expect("formed");
    j.publish(batch, wasmtime::Module::new(crate::engine(), b"junk"));
    assert!(matches!(j.map.get(&CODE), Some(Ent::Never)));
    assert!(matches!(j.map.get(&inner), Some(Ent::Count(0))));
}

/// Code bytes are captured when the region is formed: a write after the request (before the
/// module is back) makes the published region stale, so `same_code` refuses it at entry.
#[test]
fn queue_stale_after_capture() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = false;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    assert_eq!(j.inflight.len(), 1);
    // add -> sub (opcode bit 3) while the module compiles.
    let b = ctx.memory.read::<u8>(CODE);
    ctx.memory.write::<u8>(CODE, b ^ 0x28);
    j.collect(true);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not published");
    };
    assert!(!j.same_code(&ctx, i), "stale code ran");
    ctx.memory.write::<u8>(CODE, b);
    assert!(j.same_code(&ctx, i));
}

// ---- Self-modifying code inside one region run (review round 1, blocking 1).

/// A store into code the region holds, ahead of it: the interpreter runs the new bytes
/// (the reviewer's probe; a constant address).
#[test]
fn smc_store_ahead() {
    let v = vec![case("patch ahead", |a| {
        a.mov(edx, CODE as i32)?; // BA imm32: 0..5
        a.mov(byte_ptr(edx + 10), 0x2Ai32)?; // C6 42 0A 2A: 5..9
        a.mov(eax, 1i32)?; // B8 01 00 00 00: 9..14, imm at 10
        a.ret()
    })];
    check(v, true);
}

/// A loop that patches its own immediate through a register address (not a constant).
#[test]
fn smc_self_patching_loop() {
    let v = vec![case("self-patching loop", |a| {
        let mut top = a.create_label();
        a.mov(ecx, 3i32)?; // B9 imm32: 0..5
        a.mov(edx, ebx)?; // 89 DA: 5..7
        a.and(edx, 0i32)?; // 83 E2 00: 7..10
        a.set_label(&mut top)?;
        a.mov(eax, 0i32)?; // B8 imm32: 10..15, imm at 11
        a.inc(byte_ptr(edx + (CODE + 11) as i32))?;
        a.dec(ecx)?;
        a.jne(top)?;
        a.ret()
    })];
    check(v, true);
}

/// A callee run inline writes into its caller's code ahead of the return.
#[test]
fn smc_inline_callee() {
    let v = vec![case("callee patches caller", |a| {
        let mut f = a.create_label();
        a.call(f)?; // E8 rel32: 0..5
        a.mov(eax, 1i32)?; // B8 imm32: 5..10, imm at 6
        a.ret()?;
        a.set_label(&mut f)?;
        a.mov(edx, ebx)?;
        a.and(edx, 0i32)?;
        a.mov(byte_ptr(edx + (CODE + 6) as i32), 0x2Ai32)?;
        a.ret()
    })];
    check(v, true);
}

/// A string-op fallback (movsb; the difftest can't replay rep) writes into the region's code ahead.
#[test]
fn smc_fallback_movsb() {
    let v = vec![case("movsb ahead", |a| {
        a.mov(esi, DATA as i32)?; // BE imm32: 0..5
        a.mov(edi, (CODE + 17) as i32)?; // BF imm32: 5..10
        a.mov(ecx, 1i32)?; // B9 imm32: 10..15
        a.movsb()?; // A4: 15..16
        a.mov(eax, 1i32)?; // B8 imm32: 16..21, imm at 17
        a.ret()
    })];
    check(v, false);
}

/// The instruction `bytes` starts with is one the front end leaves to the interpreter, so a test
/// of the fallback's path keeps reaching it (fistp was such a one until it was lowered).
fn assert_fallback(bytes: &[u8]) {
    let i = iced_x86::Decoder::with_ip(32, bytes, 0, iced_x86::DecoderOptions::NONE).decode();
    assert!(!front::jit_supported(&i), "{:?} is lowered", i.code());
}

/// A fallback with one memory operand (fisttp, decided from its address) writes into the
/// region's code ahead.
#[test]
fn smc_fallback_fisttp() {
    assert_fallback(&[0xDB, 0x8A, 0, 0, 0, 0]);
    let v = vec![case("fisttp ahead", |a| {
        a.mov(edx, ebx)?; // 89 DA: 0..2
        a.and(edx, 0i32)?; // 83 E2 00: 2..5
        a.fild(dword_ptr(esi))?; // DB 06: 5..7
        a.fisttp(dword_ptr(edx + (CODE + 14) as i32))?; // DB 8A disp32: 7..13
        a.mov(eax, 1i32)?; // B8 imm32: 13..18, imm at 14
        a.ret()
    })];
    check(v, false);
}

// ---- Test gaps (review round 1).

/// A callee that returns somewhere other than its call site (the ret check).
#[test]
fn ret_elsewhere() {
    let v = vec![case("ret elsewhere", |a| {
        let mut f = a.create_label();
        a.call(f)?;
        a.add(eax, 1i32)?; // 83 C0 01: skipped by the callee's return
        a.ret()?;
        a.set_label(&mut f)?;
        a.add(dword_ptr(esp), 3i32)?;
        a.add(ebx, eax)?;
        a.ret()
    })];
    check(v, true);
}

/// `same_code` checks every code range: a write into an inline callee's range, apart from the
/// head's, makes the region stale.
#[test]
fn same_code_every_range() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    put(
        &mut ctx,
        CODE,
        "two ranges",
        &(Box::new(|a: &mut CodeAssembler| {
            let mut f = a.create_label();
            a.call(f)?;
            a.ret()?;
            a.db(&[0xCC; 32])?;
            a.set_label(&mut f)?;
            a.add(eax, 1i32)?;
            a.ret()
        }) as Asm),
    );
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled");
    };
    let code = j.regions[i].as_ref().unwrap().run.code.clone();
    assert!(code.len() >= 2, "one range: {code:x?}");
    let (a, b) = (code[1].0, code[1].1[0]);
    assert!(j.same_code(&ctx, i));
    ctx.memory.write::<u8>(a, b ^ 0x28);
    assert!(
        !j.same_code(&ctx, i),
        "a write into the second range unseen"
    );
    ctx.memory.write::<u8>(a, b);
    assert!(j.same_code(&ctx, i));
}

// ---- Through `hook` (this thread's Jit).

/// Make this thread's Jit (compiling in place, flushing at `flush_at` dead instances).
fn hook_jit(ctx: &Context, flush_at: u32) {
    JIT.with(|j| {
        let mut n = Jit::new(ctx).expect("a state slot");
        n.sync = true;
        n.flush_at = flush_at;
        install_jit(&mut j.borrow_mut(), n);
    });
}

/// queue_case's loop through `hook` from a fresh state.
fn hook_run(ctx: &mut Context) -> Option<runtime::interp_api::BlockExit> {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.ecx, r.esp) = (1, 2, 3, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    hook(ctx, CODE)
}

/// Enter until the head is compiled and runs.
fn hook_until_run(ctx: &mut Context) -> bool {
    let hot = crate::HOT.load(std::sync::atomic::Ordering::Relaxed);
    (0..3 * hot + 3).any(|_| hook_run(ctx).is_some())
}

fn with_jit<R>(f: impl FnOnce(&Jit) -> R) -> R {
    JIT.with(|j| f(j.borrow().as_ref().expect("a Jit")))
}

/// Stale code through `hook`: the region is refused at entry and retired (its record and,
/// past flush_at, its instance freed); after MAX_STALE stale entries the head is interpreted
/// for good.
#[test]
fn hook_stale_retire_and_cap() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    hook_jit(&ctx, 1);
    let b = ctx.memory.read::<u8>(CODE);
    for round in 1..=MAX_STALE {
        assert!(hook_until_run(&mut ctx), "round {round}: never ran");
        with_jit(|j| assert_eq!(j.insts, 1, "round {round}: one instance"));
        // add -> sub (opcode bit 3), by host code: the code epoch moves as when the builtin
        // that wrote it returns (runtime code_epoch).
        ctx.memory.write::<u8>(CODE, b ^ 0x28);
        runtime::code_epoch::bump(runtime::code_epoch::Site::Builtin);
        assert!(
            hook_run(&mut ctx).is_none(),
            "round {round}: the stale region ran"
        );
        with_jit(|j| {
            assert_eq!(j.stale.get(&CODE), Some(&round));
            assert_eq!(
                j.regions.iter().flatten().count(),
                0,
                "a retired region kept"
            );
            assert_eq!(j.insts, 0, "its instance kept (no flush)");
        });
        let recs = RECS.lock().unwrap_or_else(|e| e.into_inner());
        assert!(recs.iter().all(|r| r.pc != CODE), "its record kept");
        drop(recs);
        ctx.memory.write::<u8>(CODE, b);
        runtime::code_epoch::bump(runtime::code_epoch::Site::Builtin);
    }
    with_jit(|j| assert!(matches!(j.map.get(&CODE), Some(Ent::Never))));
    assert!(!hook_until_run(&mut ctx), "compiled again past MAX_STALE");
    JIT.with(|j| j.borrow_mut().take());
}

/// THESEUS_JIT_COMPLOG and THESEUS_JIT_DUMP: a line per published region (its head, blocks and
/// batch), and the dump keeps a retired region, by the same id. The perf map's name is the head.
#[test]
fn complog_dump_and_names() {
    let _serial = serial();
    let path = std::env::temp_dir().join(format!("jit-complog-{}", std::process::id()));
    let log: &'static CompLog = Box::leak(Box::new(
        CompLog::create(path.as_os_str()).expect("the log"),
    ));
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    KEEP_RETIRED.store(true, Relaxed);
    NAMES.store(true, Relaxed);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.log_to = Some(log);
    j.ever_covered.insert(CODE);
    j.pending = vec![CODE];
    let (batch, bytes) = j.form_batch(&ctx).expect("formed");
    NAMES.store(false, Relaxed);
    let sym = format!("r_{CODE:x}");
    assert!(
        bytes.windows(sym.len()).any(|w| w == sym.as_bytes()),
        "no function name {sym}"
    );
    let (blocks, instrs) = (batch.regions[0].blocks, batch.regions[0].instrs.len());
    j.publish(batch, wasmtime::Module::new(crate::engine(), &bytes));
    drop(j); // its thread is gone: the region is retired
    KEEP_RETIRED.store(false, Relaxed);
    let text = std::fs::read_to_string(&path).expect("the log's text");
    let _ = std::fs::remove_file(&path);
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(lines.len(), 1, "{text}");
    let c: Vec<&str> = lines[0].split('\t').collect();
    assert_eq!(c.len(), 15, "{text}");
    assert_eq!(c[9], format!("{CODE:x}"));
    assert_eq!(c[10], "1", "was_covered");
    assert!(c[11].parse::<u32>().expect("wasm bytes") > 0);
    assert_eq!(c[12], instrs.to_string());
    let list: Vec<Vec<&str>> = c[13].split(',').map(|b| b.split(':').collect()).collect();
    assert_eq!(list.len() as u32, blocks);
    assert_eq!(list[0][0], format!("{CODE:x}"));
    let sum: usize = list.iter().map(|b| b[1].parse::<usize>().expect("n")).sum();
    assert_eq!(sum, instrs, "the blocks' instructions aren't the region's");
    let recs = std::mem::take(&mut *RETIRED_RECS.lock().unwrap_or_else(|e| e.into_inner()));
    let id = format!(" id={} retired", c[0]);
    let d = dump(&[], &recs);
    assert!(
        d.lines()
            .any(|l| l.starts_with(&format!("{CODE:#x} ")) && l.ends_with(&id)),
        "{id} not in {d}"
    );
}

/// A pending interrupt: `hook` declines, so the interpreter serves it where it would.
#[test]
fn hook_declines_while_interrupt_pending() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    hook_jit(&ctx, 64);
    assert!(hook_until_run(&mut ctx), "never ran");
    runtime::interrupt::request();
    let r = hook_run(&mut ctx);
    runtime::interrupt::set_max_depth(u32::MAX);
    assert!(r.is_none(), "a region ran with an interrupt pending");
    assert!(hook_run(&mut ctx).is_some());
    JIT.with(|j| j.borrow_mut().take());
}

// ---- State slots (review round 1, blocking 2).

#[test]
fn slots_alloc_release() {
    let mut s = Slots::new();
    let a = s.alloc(2).expect("first");
    let b = s.alloc(2).expect("second");
    assert_ne!(a, b);
    assert_eq!(s.alloc(2), None, "past max");
    s.release(a);
    assert_eq!(s.alloc(2), Some(a), "a released slot is reused");
}

/// A dropped Jit (its thread gone) gives its slot back: more Jits than slots, one at a time.
/// `thread_gone` (ExitThread: the thread never unwinds) drops this thread's.
#[test]
fn slots_come_back() {
    let _serial = serial();
    let ctx = test_ctx(1);
    for k in 0..MAX_SLOTS + 8 {
        let j = Jit::new(&ctx);
        assert!(j.is_some(), "Jit {k}: out of state slots");
    }
    hook_jit(&ctx, 64);
    thread_gone();
    assert!(
        JIT.with(|j| j.borrow().is_none()),
        "thread_gone kept the Jit"
    );
    assert_eq!(SLOT.get(), None, "thread_gone kept the slot's note");
    for k in 0..MAX_SLOTS + 8 {
        assert!(Jit::new(&ctx).is_some(), "Jit {k} after thread_gone");
    }
}

/// A thread that ends inside a region (an `ext` builtin running ExitThread: `thread_gone`
/// while the region holds the Jit's borrow) gives its slot back then, and only then: the
/// Jit's own drop later (a test thread does unwind) doesn't give it back a second time.
#[test]
fn slot_back_from_inside_a_region() {
    let _serial = serial();
    let ctx = test_ctx(1);
    hook_jit(&ctx, 64);
    let k = SLOT.get().expect("the hook Jit's slot");
    let free = |k: u32| {
        let s = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        s.free.iter().filter(|&&x| x == k).count()
    };
    assert_eq!(free(k), 0);
    JIT.with(|j| {
        let _running = j.borrow_mut();
        thread_gone();
        assert_eq!(free(k), 1, "the slot isn't back while a region runs");
    });
    JIT.with(|j| j.borrow_mut().take());
    assert_eq!(free(k), 1, "the slot came back twice");
    // A Jit made on this thread later gives its own slot back as ever.
    let n = Jit::new(&ctx).expect("a state slot");
    let m = n.slot;
    drop(n);
    assert_eq!(free(m), 1, "a later Jit's slot didn't come back");
}

// ---- Compile failures (review round 1, should fix 5).

/// A module that fails to build or to instantiate: its heads are interpreted, no panic.
#[test]
fn compile_failure_interprets() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.pending = vec![CODE];
    let (batch, _) = j.form_batch(&ctx).expect("formed");
    let bad = wasmtime::Module::new(crate::engine(), b"junk");
    assert!(bad.is_err());
    j.publish(batch, bad);
    assert!(matches!(j.map.get(&CODE), Some(Ent::Never)));
    assert!(j.lookup(&ctx, CODE).is_none());
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.store.data_mut().limits = wasmtime::StoreLimitsBuilder::new().instances(0).build();
    // wasmtime reads the limits when the limiter is set.
    j.store.limiter(|d| &mut d.limits);
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    assert!(
        matches!(j.map.get(&CODE), Some(Ent::Never)),
        "instantiation failure"
    );
}

// ---- Formation reads one snapshot (review round 1, should fix 6).

/// Another thread writes the code while the region forms: the bytes `same_code` keeps are the
/// ones decoded (each chunk fetched once), so the change is seen at entry.
#[test]
fn form_from_one_snapshot() {
    let (_, f) = queue_case();
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap();
    let old = a.assemble(CODE as u64).unwrap();
    let mut new = old.clone();
    new[0] ^= 0x28; // add -> sub
    let fetched = std::cell::RefCell::new(std::collections::HashMap::<u32, u32>::new());
    let fetch = |base: u32| {
        let mut m = fetched.borrow_mut();
        let n = m.entry(base).or_insert(0);
        let src = if *n == 0 { &old } else { &new };
        *n += 1;
        let mut c = [0xCCu8; 64];
        for (k, x) in c.iter_mut().enumerate() {
            if let Some(b) = (base + k as u32)
                .checked_sub(CODE)
                .and_then(|o| src.get(o as usize))
            {
                *x = *b;
            }
        }
        c
    };
    let plain = |a: u32| (CODE..CODE + SPAN).contains(&a);
    let (f, code) = form_region(CODE, fetch, usize::MAX, &plain).expect("region");
    assert_eq!(f.instrs[0].mnemonic(), iced_x86::Mnemonic::Add);
    assert_eq!(code[0].0, CODE);
    assert_eq!(
        code[0].1[0], old[0],
        "captured bytes aren't the decoded ones"
    );
}

// ---- Reviewer round-2 probes (scratch only).

fn le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

fn raw(name: &str, parts: Vec<Vec<u8>>) -> (String, Asm) {
    let b: Vec<u8> = parts.concat();
    case(name, move |a| a.db(&b))
}

/// A store through an address only known at run time ([esi] - [esi]) into the next
/// instruction's immediate.
#[test]
fn r2_smc_unknown_addr() {
    let v = vec![raw(
        "unknown addr",
        vec![
            vec![0x8B, 0x16, 0x2B, 0x16],
            [vec![0xC6, 0x82], le(CODE + 12).to_vec(), vec![0x2A]].concat(),
            vec![0xB8, 1, 0, 0, 0, 0xC3],
        ],
    )];
    check(v, true);
}

fn gap_to_0x20(from: usize) -> Vec<u8> {
    let rel = 0x20u32.wrapping_sub(from as u32 + 5);
    let mut v = vec![0xE9];
    v.extend_from_slice(&le(rel));
    v.resize(0x20 - from, 0xCC);
    v
}

/// A dword store that starts in a gap between two code ranges and ends in the second's
/// immediate (the range check's size adjustment), address unknown at formation.
#[test]
fn r2_smc_gap_dword_unknown() {
    let head = [
        vec![0x8B, 0x16, 0x2B, 0x16],
        [
            vec![0xC7, 0x82],
            le(CODE + 0x1E).to_vec(),
            le(0x2AB8_9090).to_vec(),
        ]
        .concat(),
    ]
    .concat();
    let n = head.len();
    let v = vec![raw(
        "gap dword unknown",
        vec![
            head,
            gap_to_0x20(n),
            vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3],
        ],
    )];
    check(v, true);
}

/// The same with a constant address.
#[test]
fn r2_smc_gap_dword_const() {
    let head = [
        vec![0xC7, 0x05],
        le(CODE + 0x1E).to_vec(),
        le(0x2AB8_9090).to_vec(),
    ]
    .concat();
    let n = head.len();
    let v = vec![raw(
        "gap dword const",
        vec![
            head,
            gap_to_0x20(n),
            vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3],
        ],
    )];
    check(v, true);
}

/// An inline call whose push writes the callee's immediate (esp constant).
#[test]
fn r2_smc_call_push_const() {
    let mut head = vec![0x89, 0xE2, 0xBC];
    head.extend_from_slice(&le(CODE + 0x25));
    head.push(0xE8);
    head.extend_from_slice(&le(0x20 - 12));
    head.extend_from_slice(&[0x89, 0xD4, 0xC3]);
    head.resize(0x20, 0xCC);
    let v = vec![raw(
        "call push const",
        vec![head, vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3]],
    )];
    check(v, true);
}

/// The same with esp unknown at formation.
#[test]
fn r2_smc_call_push_unknown() {
    let mut head = vec![0x89, 0xE2, 0x8B, 0x0E, 0x2B, 0x0E, 0x8D, 0xA1];
    head.extend_from_slice(&le(CODE + 0x25));
    head.push(0xE8);
    head.extend_from_slice(&le(0x20 - 17));
    head.extend_from_slice(&[0x89, 0xD4, 0xC3]);
    head.resize(0x20, 0xCC);
    let v = vec![raw(
        "call push unknown",
        vec![head, vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3]],
    )];
    check(v, true);
}

/// A fisttp (fallback, address fast path) from a gap into the next range's immediate.
#[test]
fn r2_smc_fisttp_gap() {
    assert_fallback(&[0xDB, 0x8A, 0, 0, 0, 0]);
    let mut head = vec![0xC7, 0x46, 0x7C];
    head.extend_from_slice(&le(0x2AB8_9090));
    head.extend_from_slice(&[0xDB, 0x46, 0x7C, 0x8B, 0x16, 0x2B, 0x16, 0xDB, 0x8A]);
    head.extend_from_slice(&le(CODE + 0x1E));
    let n = head.len();
    let v = vec![raw(
        "fisttp gap",
        vec![
            head,
            gap_to_0x20(n),
            vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3],
        ],
    )];
    check(v, false);
}

/// A stosd (fallback, string op: compared after) from a gap into the next range.
#[test]
fn r2_smc_stosd_gap() {
    let mut head = vec![0xBF];
    head.extend_from_slice(&le(CODE + 0x1E));
    head.push(0xB8);
    head.extend_from_slice(&le(0x2AB8_9090));
    head.push(0xAB);
    let n = head.len();
    let v = vec![raw(
        "stosd gap",
        vec![
            head,
            gap_to_0x20(n),
            vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3],
        ],
    )];
    check(v, false);
}

/// A flush keeps the live regions runnable: two modules, one retired (flush_at 1), the other
/// still runs on the new store.
#[test]
fn r2_flush_keeps_live() {
    let _serial = serial();
    let mut ctx = test_ctx(2);
    let (name, f) = queue_case();
    put(&mut ctx, CODE, &name, &f);
    put(&mut ctx, CODE + SPAN, &name, &f);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.flush_at = 1;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    j.pending = vec![CODE + SPAN];
    j.compile_batch(&ctx);
    assert_eq!(j.insts, 2);
    let Some(&Ent::Done(a)) = j.map.get(&CODE) else {
        panic!("a")
    };
    let Some(&Ent::Done(b)) = j.map.get(&(CODE + SPAN)) else {
        panic!("b")
    };
    j.retire(a);
    assert_eq!(j.insts, 1, "no flush");
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.ecx, r.esp) = (1, 2, 3, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    let (x, _) = j.exec(&mut ctx, b);
    assert!(x.instrs > 0);
    assert_eq!(ctx.cpu.regs.eax, 7);
}

/// bts [mem], reg (a fallback with one memory operand: the address fast path) whose bit
/// offset selects a dword in the region's code, far from the operand's base (bit-string
/// addressing, as the interpreter runs it).
#[test]
fn r2_smc_bts_bitstring() {
    let off = ((CODE as i64 + 0x24 - DATA as i64) / 4 * 32 + 1) as i32 as u32;
    let mut head = vec![0xB9];
    head.extend_from_slice(&le(off));
    head.extend_from_slice(&[0x0F, 0xAB, 0x0E]);
    let n = head.len();
    let (name, f) = raw(
        "bts bit string",
        vec![
            head,
            gap_to_0x20(n),
            vec![0xB8, 0x11, 0x11, 0x11, 0x11, 0xC3],
        ],
    );
    // Not through diff_run: its write log names iced's operand address, not the bit
    // string's dword, so the replay would run on unrestored code.
    let _serial = serial();
    let mut ctx = test_ctx(1);
    put(&mut ctx, CODE, &name, &f);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled")
    };
    let r = &mut ctx.cpu.regs;
    (r.eax, r.esi, r.esp) = (0, DATA, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    let _ = j.exec(&mut ctx, i);
    assert_eq!(
        ctx.memory.read::<u8>(CODE + 0x24),
        0x13,
        "bts didn't write the code"
    );
    assert_ne!(
        ctx.cpu.regs.eax, 0x1111_1111,
        "ran the old mov eax after bts wrote it"
    );
}

/// `install` sets the thread-exit hook (a mutant dropping it survived round 2): ExitThread's
/// `thread_exiting` then drops this thread's Jit. In a child process, as install's hooks are
/// process-wide and it runs only with THESEUS_JIT set.
#[test]
fn install_sets_exit_hook() {
    if std::env::var_os("JIT_EXIT_HOOK_CHILD").is_some() {
        let ctx = test_ctx(1);
        crate::install();
        hook_jit(&ctx, 64);
        runtime::interp_api::thread_exiting();
        assert!(
            JIT.with(|j| j.borrow().is_none()),
            "thread_exiting didn't reach the JIT"
        );
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "tests_exec::install_sets_exit_hook",
            "--test-threads=1",
        ])
        .env("JIT_EXIT_HOOK_CHILD", "1")
        .env("THESEUS_JIT", "1")
        .output()
        .expect("child test");
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && so.contains("1 passed"),
        "child: {so} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// btc [mem], reg with bit offsets inside, past and before the operand (issue 2180): the
/// difftest logs the word the offset selects, so it undoes the JIT's write; else the replayed
/// btc saw its own toggled bit and CF differed.
#[test]
fn bit_string_logged() {
    let mut v = Vec::new();
    for n in [3u32, 40, 0xffff_ffe0] {
        v.push(case(format!("btc bit {n:#x}"), move |a| {
            a.mov(ecx, n)?;
            a.btc(dword_ptr(esi + 8), ecx)?;
            a.ret()
        }));
    }
    check(v, false);
}

/// movss in its three forms, the scalar arithmetic from registers and memory, the 128-bit
/// moves, across blocks and around a fallback (divps), with GPR code mixed in.
#[test]
fn sse() {
    let v = vec![
        case("movss forms", |a| {
            a.movss(xmm0, xmm1)?;
            a.movss(xmm2, dword_ptr(esi + 8))?;
            a.movss(dword_ptr(edi + 4), xmm3)?;
            a.movss(xmm3, xmm3)?;
            a.ret()
        }),
        case("arith", |a| {
            a.addss(xmm0, xmm1)?;
            a.subss(xmm2, dword_ptr(esi + 12))?;
            a.mulss(xmm3, xmm3)?;
            a.mulss(xmm4, dword_ptr(esi))?;
            a.subss(xmm5, xmm6)?;
            a.addss(xmm7, dword_ptr(edi + 8))?;
            a.ret()
        }),
        case("chain", |a| {
            a.movss(xmm0, dword_ptr(esi))?;
            a.addss(xmm0, dword_ptr(esi + 4))?;
            a.mulss(xmm0, xmm1)?;
            a.subss(xmm1, xmm0)?;
            a.movss(dword_ptr(edi), xmm0)?;
            a.mov(eax, dword_ptr(edi))?;
            a.ret()
        }),
        case("moves 128", |a| {
            a.movaps(xmm0, xmm1)?;
            a.movups(xmm2, xmmword_ptr(esi + 4))?;
            a.movdqa(xmmword_ptr(edi + 0x10), xmm3)?;
            a.movdqu(xmm5, xmmword_ptr(esi + 0x20))?;
            a.movaps(xmm6, xmmword_ptr(esi + 0x10))?;
            a.movups(xmmword_ptr(edi + 0x21), xmm6)?;
            a.movdqa(xmm7, xmm7)?;
            a.movdqu(xmmword_ptr(esi + 0x30), xmm5)?;
            a.mov(ebx, dword_ptr(edi + 0x14))?;
            a.ret()
        }),
        case("across blocks", |a| {
            let mut l = a.create_label();
            a.movss(xmm0, dword_ptr(esi))?;
            a.cmp(eax, ebx)?;
            a.jl(l)?;
            a.addss(xmm0, xmm1)?;
            a.movaps(xmm2, xmm0)?;
            a.set_label(&mut l)?;
            a.mulss(xmm0, xmm0)?;
            a.movss(dword_ptr(edi), xmm0)?;
            a.ret()
        }),
    ];
    check(v, true);
    let v = vec![case("around a fallback", |a| {
        a.movss(xmm0, dword_ptr(esi))?;
        a.addss(xmm1, xmm0)?;
        a.divps(xmm0, xmm1)?;
        a.addss(xmm0, xmm2)?;
        a.movaps(xmm1, xmm0)?;
        a.divps(xmm2, xmm1)?;
        a.movss(dword_ptr(edi), xmm2)?;
        a.ret()
    })];
    check(v, false);
}

/// unpcklps from a register (itself too) and from memory: d0, s0, d1, s1.
#[test]
fn sse_unpcklps() {
    let v = vec![case("unpcklps", |a| {
        a.unpcklps(xmm0, xmm1)?;
        a.unpcklps(xmm2, xmmword_ptr(esi + 4))?;
        a.unpcklps(xmm3, xmm3)?;
        a.movaps(xmmword_ptr(edi), xmm0)?;
        a.unpcklps(xmm4, xmm0)?;
        a.ret()
    })];
    check(v, true);
}

/// The MMX and SSE integer forms (front.rs `vec_code`): movd and movq in every form, packssdw
/// (signed saturation), cvttps2pi and cvttss2si (x86's 0x80000000 out of range), against the
/// interpreter; mm0-7 start from VALS.
#[test]
fn vec_mmx() {
    let v = vec![
        case("movd movq mm", |a| {
            a.movd(mm0, eax)?;
            a.movd(mm1, dword_ptr(esi + 4))?;
            a.movd(ebx, mm2)?;
            a.movd(dword_ptr(edi), mm3)?;
            a.movq(mm4, mm5)?;
            a.movq(mm6, qword_ptr(esi + 8))?;
            a.movq(qword_ptr(edi + 8), mm7)?;
            a.mov(ecx, dword_ptr(edi + 12))?;
            a.ret()
        }),
        case("movd movq xmm", |a| {
            a.movd(xmm0, ecx)?;
            a.movd(xmm1, dword_ptr(esi))?;
            a.movd(edx, xmm2)?;
            a.movd(dword_ptr(edi + 4), xmm3)?;
            a.movq(xmm4, xmm5)?;
            a.movq(xmm6, qword_ptr(esi + 0x10))?;
            a.movq(qword_ptr(edi + 0x10), xmm7)?;
            a.mov(ecx, dword_ptr(edi + 0x14))?;
            a.ret()
        }),
        case("packssdw", |a| {
            a.packssdw(mm0, mm1)?;
            a.packssdw(mm2, qword_ptr(esi + 4))?;
            a.packssdw(mm3, mm3)?;
            a.movd(eax, mm0)?;
            a.ret()
        }),
        case("cvtt", |a| {
            a.cvttps2pi(mm0, xmm1)?;
            a.cvttps2pi(mm2, qword_ptr(esi))?;
            a.cvttss2si(eax, xmm2)?;
            a.cvttss2si(ebx, dword_ptr(esi + 8))?;
            a.cvttps2pi(mm5, xmm6)?;
            a.cvttss2si(ecx, xmm7)?;
            a.ret()
        }),
        // Around 2^31: in range to 0x4effffff (and -2^31 itself), indefinite from 0x4f000000.
        case("cvtt bounds", |a| {
            for (o, v) in [
                0x4f00_0000u32,
                0x4eff_ffff,
                0xcf00_0000,
                0xceff_ffff,
                0xcf00_0001,
                0xbf7f_ffff,
                0x3fff_ffff,
                0x4f80_0000,
            ]
            .iter()
            .enumerate()
            {
                a.mov(dword_ptr(edi + 4 * o as i32), *v)?;
            }
            a.cvttps2pi(mm0, qword_ptr(edi))?;
            a.cvttps2pi(mm1, qword_ptr(edi + 8))?;
            a.cvttps2pi(mm2, qword_ptr(edi + 16))?;
            a.cvttss2si(eax, dword_ptr(edi + 24))?;
            a.cvttss2si(ebx, dword_ptr(edi + 28))?;
            a.cvttss2si(ecx, dword_ptr(edi + 16))?;
            a.ret()
        }),
        case("vector across blocks", |a| {
            let mut l = a.create_label();
            a.movq(mm0, qword_ptr(esi))?;
            a.cmp(eax, ebx)?;
            a.jl(l)?;
            a.packssdw(mm0, mm1)?;
            a.set_label(&mut l)?;
            a.movd(eax, mm0)?;
            a.movq(qword_ptr(edi), mm0)?;
            a.ret()
        }),
    ];
    check(v, true);
    let v = vec![case("vector around a fallback", |a| {
        a.movd(mm0, eax)?;
        a.pmullw(mm0, mm1)?;
        a.movd(ebx, mm0)?;
        a.movq(mm2, mm0)?;
        a.pmullw(mm2, mm2)?;
        a.movq(qword_ptr(edi), mm2)?;
        a.ret()
    })];
    check(v, false);
}

/// The packed forms (front.rs `packed_code`) lowered, against the interpreter: each op in its
/// MMX and XMM forms, from a register, itself and memory (mm0-7 from VALS, xmm0-7 from FVALS,
/// memory from VALS; m128 operands aligned).
#[test]
fn packed_lowered() {
    let v = vec![
        case("logic", |a| {
            a.por(mm0, mm1)?;
            a.por(mm2, qword_ptr(esi + 4))?;
            a.por(xmm0, xmm1)?;
            a.por(xmm2, xmmword_ptr(esi + 0x10))?;
            a.pand(mm3, mm4)?;
            a.pand(mm6, qword_ptr(esi + 8))?;
            a.pand(xmm3, xmmword_ptr(esi))?;
            a.pand(xmm7, xmm7)?;
            a.pxor(mm5, mm5)?;
            a.pxor(mm7, qword_ptr(esi + 0xc))?;
            a.pxor(xmm4, xmm5)?;
            a.pxor(xmm6, xmmword_ptr(esi + 0x20))?;
            a.ret()
        }),
        case("add sub", |a| {
            a.paddd(mm0, mm1)?;
            a.paddd(mm2, qword_ptr(esi + 4))?;
            a.paddd(xmm0, xmm1)?;
            a.paddd(xmm1, xmmword_ptr(esi))?;
            a.psubd(mm3, mm3)?;
            a.psubd(mm4, mm5)?;
            a.psubd(xmm2, xmmword_ptr(esi + 0x10))?;
            a.paddw(mm5, mm6)?;
            a.paddw(mm6, qword_ptr(esi + 0xa))?;
            a.paddw(mm7, mm7)?;
            a.paddw(xmm3, xmm4)?;
            a.paddw(xmm4, xmmword_ptr(esi + 0x20))?;
            a.psubw(mm1, mm0)?;
            a.psubw(mm0, qword_ptr(esi + 0x12))?;
            a.psubw(xmm5, xmm6)?;
            a.psubw(xmm6, xmmword_ptr(esi + 0x30))?;
            a.psubd(xmm7, xmm0)?;
            a.ret()
        }),
        case("psubusw", |a| {
            a.psubusw(mm0, mm1)?;
            a.psubusw(mm2, mm2)?;
            a.psubusw(mm3, qword_ptr(esi + 6))?;
            a.psubusw(mm4, mm7)?;
            a.psubusw(mm7, mm5)?;
            a.psubusw(xmm0, xmm1)?;
            a.psubusw(xmm2, xmmword_ptr(esi + 0x10))?;
            a.psubusw(xmm3, xmm3)?;
            a.psubusw(xmm4, xmm6)?;
            a.ret()
        }),
        case("shift imm", |a| {
            a.pslld(mm0, 0)?;
            a.pslld(mm1, 1)?;
            a.pslld(mm2, 16)?;
            a.pslld(mm3, 31)?;
            a.pslld(mm4, 32)?;
            a.psrld(mm5, 5)?;
            a.psrld(mm6, 255)?;
            a.psrad(mm7, 31)?;
            a.psrad(mm0, 32)?;
            a.pslld(xmm0, 7)?;
            a.pslld(xmm1, 32)?;
            a.psrld(xmm2, 31)?;
            a.psrld(xmm3, 33)?;
            a.psrad(xmm4, 3)?;
            a.psrad(xmm5, 200)?;
            a.ret()
        }),
        case("shift count", |a| {
            // Counts from registers (VALS pairs: small, 31 < n, high dword set) and from memory.
            a.pslld(mm0, mm1)?;
            a.psrld(mm2, mm3)?;
            a.psrad(mm4, mm5)?;
            a.pslld(xmm0, xmm1)?;
            a.psrld(mm1, qword_ptr(esi))?;
            a.psrad(xmm2, xmmword_ptr(esi + 0x10))?;
            for (o, lo, hi) in [(0, 31u32, 0u32), (8, 32, 0), (0x10, 1, 1), (0x18, 4, 0)] {
                a.mov(dword_ptr(edi + o), lo)?;
                a.mov(dword_ptr(edi + o + 4), hi)?;
            }
            a.pslld(mm6, qword_ptr(edi))?;
            a.pslld(mm7, qword_ptr(edi + 8))?;
            a.psrld(mm6, qword_ptr(edi + 0x10))?;
            a.psrad(mm3, qword_ptr(edi + 0x10))?;
            a.psrad(mm7, qword_ptr(edi + 0x18))?;
            a.pslld(xmm3, xmmword_ptr(edi))?;
            a.psrld(xmm4, xmmword_ptr(edi + 0x10))?;
            a.psrad(xmm5, xmmword_ptr(edi + 0x10))?;
            a.psrld(xmm6, xmm6)?;
            a.ret()
        }),
        case("unpack", |a| {
            a.punpcklwd(mm0, mm1)?;
            a.punpcklwd(mm2, dword_ptr(esi + 4))?;
            a.punpcklwd(mm3, mm3)?;
            a.punpcklwd(xmm0, xmm1)?;
            a.punpcklwd(xmm1, xmmword_ptr(esi))?;
            a.punpckhwd(mm4, mm5)?;
            a.punpckhwd(mm5, qword_ptr(esi + 6))?;
            a.punpckhwd(xmm2, xmm3)?;
            a.punpckhwd(xmm3, xmmword_ptr(esi + 0x10))?;
            a.punpckhwd(xmm7, xmm7)?;
            a.punpckldq(mm6, mm7)?;
            a.punpckldq(mm7, dword_ptr(esi + 8))?;
            a.punpckldq(xmm4, xmm4)?;
            a.punpckldq(xmm5, xmmword_ptr(esi + 0x20))?;
            a.punpckhdq(mm1, mm2)?;
            a.punpckhdq(mm0, qword_ptr(esi + 0x18))?;
            a.punpckhdq(xmm6, xmm0)?;
            a.punpckhdq(xmm0, xmmword_ptr(esi + 0x30))?;
            a.ret()
        }),
        case("shufps", |a| {
            a.shufps(xmm0, xmm1, 0x1b)?;
            a.shufps(xmm2, xmm2, 0xe4)?;
            a.shufps(xmm3, xmmword_ptr(esi), 0x4e)?;
            a.shufps(xmm4, xmm5, 0)?;
            a.shufps(xmm6, xmm7, 0xff)?;
            a.shufps(xmm7, xmm6, 0x93)?;
            a.ret()
        }),
        case("ps arith", |a| {
            a.addps(xmm0, xmm1)?;
            a.mulps(xmm2, xmm3)?;
            a.subps(xmm4, xmmword_ptr(esi))?;
            a.mulps(xmm5, xmm5)?;
            a.addps(xmm6, xmmword_ptr(esi + 0x10))?;
            a.mulps(xmm7, xmmword_ptr(esi + 0x20))?;
            a.subps(xmm1, xmm6)?;
            a.addps(xmm3, xmm3)?;
            a.ret()
        }),
        case("packed chain", |a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.punpcklwd(mm0, mm1)?;
            a.paddw(mm0, mm2)?;
            a.psubusw(mm0, mm3)?;
            a.pslld(mm0, 2)?;
            a.por(mm0, mm4)?;
            a.movq(qword_ptr(edi), mm0)?;
            a.movd(eax, mm0)?;
            a.mulps(xmm0, xmm1)?;
            a.shufps(xmm0, xmm0, 0x93)?;
            a.addps(xmm0, xmm2)?;
            a.movaps(xmmword_ptr(edi + 0x10), xmm0)?;
            a.mov(ebx, dword_ptr(edi + 0x14))?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// The host CPU's addss/subss/mulss on a (in xmm0) and b, as bits: the oracle for the NaN and
/// denormal cases (the interpreter computes with the host's floats too, so it can't be).
#[cfg(target_arch = "x86_64")]
fn hw_ss(op: usize, a: u32, b: u32) -> u32 {
    use std::arch::x86_64::*;
    use std::hint::black_box;
    // SAFETY: SSE2 is baseline on x86_64.
    unsafe {
        let x = _mm_castsi128_ps(_mm_cvtsi32_si128(black_box(a) as i32));
        let y = _mm_castsi128_ps(_mm_cvtsi32_si128(black_box(b) as i32));
        let r = match black_box(op) {
            0 => _mm_add_ss(x, y),
            1 => _mm_sub_ss(x, y),
            _ => _mm_mul_ss(x, y),
        };
        _mm_cvtsi128_si32(_mm_castps_si128(black_box(r))) as u32
    }
}

/// An engine whose wasm NaN results are all the canonical 0x7fc00000 (as some hosts' are):
/// what Bin::FAdd's x86 NaN must win over.
pub(crate) fn canon_engine() -> &'static wasmtime::Engine {
    static E: std::sync::OnceLock<wasmtime::Engine> = std::sync::OnceLock::new();
    E.get_or_init(|| {
        let mut c = crate::config();
        c.cranelift_nan_canonicalization(true);
        wasmtime::Engine::new(&c).expect("engine")
    })
}

/// addss/subss/mulss, operand from a register and from memory, on every pair of FVALS and
/// more, against the host CPU's bits; on the plain engine and on the NaN-canonicalising one.
#[cfg(target_arch = "x86_64")]
#[test]
fn sse_hardware() {
    let _serial = serial();
    let mut vals = FVALS.to_vec();
    vals.extend([
        0x7fbf_ffff,
        0xff80_1234,
        0x7fd5_5555,
        0x807f_fff0,
        0x00ff_ffff,
        0xff7f_ffff,
    ]);
    let mut cases = Vec::new();
    for op in 0..3 {
        for mem in [false, true] {
            cases.push(case(format!("op {op} mem {mem}"), move |a| {
                a.movss(xmm0, dword_ptr(esi))?;
                if mem {
                    match op {
                        0 => a.addss(xmm0, dword_ptr(esi + 4)),
                        1 => a.subss(xmm0, dword_ptr(esi + 4)),
                        _ => a.mulss(xmm0, dword_ptr(esi + 4)),
                    }?;
                } else {
                    a.movss(xmm1, dword_ptr(esi + 4))?;
                    match op {
                        0 => a.addss(xmm0, xmm1),
                        1 => a.subss(xmm0, xmm1),
                        _ => a.mulss(xmm0, xmm1),
                    }?;
                }
                a.movss(dword_ptr(esi + 8), xmm0)?;
                a.ret()
            }));
        }
    }
    for canon in [false, true] {
        let mut ctx = test_ctx(cases.len() as u32);
        let mut heads = Vec::new();
        for (k, (name, f)) in cases.iter().enumerate() {
            let at = CODE + k as u32 * SPAN;
            put(&mut ctx, at, name, f);
            heads.push(at);
        }
        let mut j = if canon {
            Jit::new_in(&ctx, canon_engine())
        } else {
            Jit::new(&ctx)
        }
        .expect("a state slot");
        j.sync = true;
        j.pending = heads.clone();
        while !j.pending.is_empty() {
            j.compile_batch(&ctx);
            j.collect(true);
        }
        let mut bad = Vec::new();
        for (k, ((name, _), &h)) in cases.iter().zip(&heads).enumerate() {
            let Some(&Ent::Done(i)) = j.map.get(&h) else {
                panic!("{name}: not compiled");
            };
            assert_eq!(
                j.regions[i].as_ref().unwrap().xmm,
                if k % 2 == 1 { 1 } else { 3 },
                "{name}: xmm mask"
            );
            for &x in &vals {
                for &y in &vals {
                    ctx.cpu.regs.esp = STACK;
                    ctx.cpu.regs.esi = DATA;
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u32>(DATA, x);
                    ctx.memory.write::<u32>(DATA + 4, y);
                    let _ = j.exec(&mut ctx, i);
                    let (got, want) = (ctx.memory.read::<u32>(DATA + 8), hw_ss(k / 2, x, y));
                    if got != want {
                        bad.push(format!(
                            "canon {canon} {name}: {x:#x}, {y:#x} -> {got:#x}, hw {want:#x}"
                        ));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{} wrong: {}",
            bad.len(),
            bad[..bad.len().min(8)].join("; ")
        );
    }
}

/// SSE stores into the region's code ahead (`smc_exit`), each starting in bytes the region
/// doesn't hold (a gap a jmp skips) and reaching the `mov` it runs next: a movups whose last
/// lane rewrites the immediate, a movss whose last byte turns mov eax into mov ecx. Raw bytes,
/// so the offsets are exact.
#[test]
fn smc_sse_stores() {
    let c = CODE.to_le_bytes();
    let gap = [0xCCu8; 12];
    let mut up = vec![0xBA, c[0], c[1], c[2], c[3], 0xEB, 0x12];
    up.extend(gap);
    up.extend([0xB8, 1, 0, 0, 0, 0xC3]); // 19: mov eax, 1; ret
    up.extend([0x0F, 0x10, 0x4A, 35]); // 25: movups xmm1, [edx + 35]
    up.extend([0x0F, 0x11, 0x4A, 7]); // 29: movups [edx + 7], xmm1: 7..23
    up.extend([0xEB, 0xF0]); // 33: jmp 19
    up.extend(gap);
    up.extend([0xB8, 0x2A, 0, 0]); // 35: the 16 bytes
    let mut sc = vec![0xBA, c[0], c[1], c[2], c[3], 0xEB, 0x12];
    sc.extend(gap);
    sc.extend([0xB8, 1, 0, 0, 0, 0xC3]);
    sc.extend([0xF3, 0x0F, 0x10, 0x42, 37]); // 25: movss xmm0, [edx + 37]
    sc.extend([0xF3, 0x0F, 0x11, 0x42, 16]); // 30: movss [edx + 16], xmm0: 16..20
    sc.extend([0xEB, 0xEE]); // 35: jmp 19
    sc.extend([0xCC, 0xCC, 0xCC, 0xB9]); // 37
    for (name, b) in [("movups into code", up), ("movss into code", sc)] {
        check(vec![case(name, move |a| a.db(&b))], true);
    }
}

/// same_bytes (the region code check) against `==`: every length up to 100 at unaligned
/// offsets, equal and with one byte changed at each position (the SSE2 steps, the overlapping
/// tails and the short cases).
#[test]
fn same_bytes_every_length_and_position() {
    let buf: Vec<u8> = (0..200u32)
        .map(|i| (i.wrapping_mul(0x9E37_79B1) >> 24) as u8)
        .collect();
    for off in 0..3 {
        for n in 0..=100 {
            let a = &buf[off..off + n];
            let mut b = buf[off + 7..off + 7 + n].to_vec();
            assert_eq!(super::same_bytes(a, &b), a == &b[..], "n {n} off {off}");
            b.copy_from_slice(a);
            assert!(super::same_bytes(a, &b), "equal, n {n} off {off}");
            for j in 0..n {
                b[j] ^= 0x10;
                assert!(!super::same_bytes(a, &b), "n {n} off {off} changed at {j}");
                b[j] ^= 0x10;
            }
            if n > 0 {
                assert!(!super::same_bytes(a, &b[..n - 1]), "lengths differ, n {n}");
            }
        }
    }
}

// ---- Fallback predecode (Run::pre).

/// Region `i`'s fallback predecodes made so far: (instruction, handler hint).
fn predecoded(j: &Jit, i: usize) -> Vec<(iced_x86::Instruction, u8)> {
    let run = &j.regions[i].as_ref().expect("a live region").run;
    run.instrs
        .iter()
        .zip(run.pre.iter())
        .filter_map(|(ins, p)| Some((*ins, p.get()?.hint())))
        .collect()
}

/// Fallbacks step through a predecode and handler hint made at the instruction's first
/// fallback and kept with the region: the later runs (every init after the first) take the
/// hinted handler directly, and still match the interpreter's isa::step (diff_run) in each
/// handler class: divide, SSE, string, misc, x87, MMX. (Not cpuid: the difftest's
/// interpreter replay stops at it.) Each fallback learns the class of the handler that takes
/// it in step's full order (interp_isa.rs step_class), so a hint learned wrong fails here even
/// where the wrong handler would decline. movsd and cmpsd are the one place two handlers
/// share mnemonics: string() takes them whatever their operands, so the SSE2 forms (any xmm
/// operand) must stay with sse() and the string forms with string().
#[test]
fn fallback_predecode_hinted() {
    use iced_x86::Mnemonic as M;
    // isa::class (interp_isa.rs), which the runtime keeps private.
    const DIVIDE: u8 = 2;
    const SSE: u8 = 3;
    const STRING: u8 = 5;
    const MISC: u8 = 6;
    const FPU: u8 = 7;
    const MMX: u8 = 8;
    // Per case, its fallbacks in order and the class step_class takes each with.
    let want: &[&[(M, u8)]] = &[
        &[(M::Div, DIVIDE)],
        &[
            (M::Rcpps, SSE),
            (M::Sqrtps, SSE),
            // SSE2 movsd is lowered (ir::Sd lanes): no fallback, so no class to learn.
            (M::Cmpsd, SSE),
            (M::Cmpsd, SSE),
            (M::Cmpsd, SSE),
        ],
        &[(M::Bsr, MISC), (M::Bsf, MISC)],
        // The plain string forms are lowered (Fe::string_step); the JIT leaves the rep forms.
        &[(M::Cmpsd, STRING)],
        &[(M::Xadd, MISC), (M::Cmpxchg, MISC), (M::Bswap, MISC)],
        // fld1 and fsqrt are lowered (X87::Un, fldz/fld1).
        &[(M::Fprem, FPU)],
        &[(M::Pmaddwd, MMX), (M::Psadbw, MMX), (M::Emms, MMX)],
    ];
    let v = vec![
        case("divide", |a| {
            a.or(ebx, 1i32)?;
            a.xor(edx, edx)?;
            a.div(ebx)?;
            a.ret()
        }),
        case("sse", |a| {
            a.rcpps(xmm0, xmm1)?;
            a.sqrtps(xmm2, xmm3)?;
            // SSE2 movsd: load, store, and xmm to xmm.
            a.movsd_2(xmm4, qword_ptr(esi))?;
            a.movsd_2(qword_ptr(esi + 0x10), xmm5)?;
            a.movsd_2(xmm6, xmm7)?;
            // SSE2 cmpsd: lt, neq with a register, le with memory.
            a.cmpsd_3(xmm0, xmm2, 1)?;
            a.cmpsd_3(xmm1, xmm3, 4)?;
            a.cmpsd_3(xmm2, qword_ptr(esi + 0x18), 2)?;
            a.ret()
        }),
        case("bit scans", |a| {
            a.bsr(ecx, ebx)?;
            a.bsf(edx, eax)?;
            a.ret()
        }),
        case("string", |a| {
            a.movsb()?;
            a.stosb()?;
            // String movsd and cmpsd, and repe cmpsd (ecx is 1..5).
            a.movsd()?;
            a.cmpsd()?;
            a.repe().cmpsd()?;
            a.ret()
        }),
        case("exchanges", |a| {
            a.xadd(ecx, edx)?;
            a.cmpxchg(ebx, ecx)?;
            a.bswap(edx)?;
            a.ret()
        }),
        case("x87", |a| {
            a.fld(dword_ptr(esi))?;
            a.fld1()?;
            a.fprem()?;
            a.fsqrt()?;
            a.fstp(dword_ptr(esi + 8))?;
            a.fstp(st0)?;
            a.ret()
        }),
        case("mmx", |a| {
            a.pmaddwd(mm0, mm1)?;
            a.psadbw(mm2, mm3)?;
            a.emms()?;
            a.ret()
        }),
    ];
    let names: Vec<String> = v.iter().map(|(n, _)| n.clone()).collect();
    assert_eq!(names.len(), want.len());
    // j is declared after the lock, so it drops first, still serialised.
    let serial = serial();
    let j = check_mode(v, false, true, &serial);
    for (k, name) in names.iter().enumerate() {
        let Some(&Ent::Done(i)) = j.map.get(&(CODE + k as u32 * SPAN)) else {
            panic!("{name}: not compiled");
        };
        let pre = predecoded(&j, i);
        assert!(!pre.is_empty(), "{name}: no fallback predecoded");
        for (ins, _) in &pre {
            assert!(
                !front::jit_supported(ins),
                "{name}: {:?} predecoded but lowered",
                ins.code()
            );
        }
        let got: Vec<(M, u8)> = pre.iter().map(|(ins, h)| (ins.mnemonic(), *h)).collect();
        assert_eq!(got, want[k], "{name}: fallbacks and the classes learned");
    }
}

/// The predecode goes with the region: a fallback instruction patched after its predecode was
/// made (bsf -> bsr) makes the region stale, and the region compiled again steps the new
/// instruction (a predecode kept by address would run bsf again).
#[test]
fn fallback_predecode_dropped_with_code() {
    let _serial = serial();
    let mut ctx = test_ctx(1);
    put(
        &mut ctx,
        CODE,
        "bit scan",
        &(Box::new(|a: &mut CodeAssembler| {
            a.mov(ebx, 0x12i32)?; // BB imm32: 0..5
            a.bsf(ecx, ebx)?; // 0F BC CB: 5..8
            a.ret()
        }) as Asm),
    );
    assert_eq!(ctx.memory.read::<u8>(CODE + 6), 0xBC);
    hook_jit(&ctx, 1);
    let mnemonics = || {
        with_jit(|j| match j.map.get(&CODE) {
            Some(&Ent::Done(i)) => predecoded(j, i)
                .into_iter()
                .map(|(ins, h)| (ins.mnemonic(), h != 0))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
    };
    assert!(hook_until_run(&mut ctx), "never ran");
    assert_eq!(ctx.cpu.regs.ecx, 1, "bsf");
    assert_eq!(mnemonics(), [(iced_x86::Mnemonic::Bsf, true)]);
    ctx.memory.write::<u8>(CODE + 6, 0xBD);
    // As the builtin that wrote it would on its return (runtime code_epoch).
    runtime::code_epoch::bump(runtime::code_epoch::Site::Builtin);
    assert!(hook_until_run(&mut ctx), "never ran after the patch");
    assert_eq!(ctx.cpu.regs.ecx, 4, "bsr: the old predecode ran");
    assert_eq!(mnemonics(), [(iced_x86::Mnemonic::Bsr, true)]);
    thread_gone();
}

// ---- The entry code check (`flat_same`).

/// `flat_same` on `flat_code` decides as `code_same`: every range compared, a change in any
/// one (first byte, last byte, a range of one byte) seen, ranges reaching past guest memory
/// refused, and no ranges at all the same.
#[test]
fn flat_same_is_code_same() {
    use crate::{code_same, flat_code, flat_same};
    let _serial = serial();
    let mut ctx = test_ctx(1);
    for a in 0..0x200u32 {
        ctx.memory.write::<u8>(CODE + a, (a * 7 + 3) as u8);
    }
    let size = ctx.memory.bytes.len() as u32;
    let take = |ctx: &Context, a: u32, n: u32| -> (u32, Box<[u8]>) {
        (a, (0..n).map(|o| ctx.memory.read::<u8>(a + o)).collect())
    };
    let shapes: Vec<Vec<(u32, u32)>> = vec![
        vec![],
        vec![(CODE, 1)],
        vec![(CODE, 5), (CODE + 0x20, 70), (CODE + 0x100, 16)],
        vec![
            (CODE + 3, 33),
            (CODE + 0x40, 7),
            (CODE + 0x60, 1),
            (CODE + 0x80, 200),
        ],
    ];
    for ranges in &shapes {
        let code: Vec<_> = ranges.iter().map(|&(a, n)| take(&ctx, a, n)).collect();
        let flat = flat_code(&code);
        assert!(flat_same(&ctx, &flat), "{ranges:x?}: unchanged");
        for &(a, n) in ranges {
            for at in [a, a + n / 2, a + n - 1] {
                let b = ctx.memory.read::<u8>(at);
                ctx.memory.write::<u8>(at, b ^ 0x40);
                assert!(!code_same(&ctx, &code), "{ranges:x?} @{at:#x}");
                assert!(
                    !flat_same(&ctx, &flat),
                    "{ranges:x?} @{at:#x}: change unseen"
                );
                ctx.memory.write::<u8>(at, b);
                assert!(flat_same(&ctx, &flat), "{ranges:x?} @{at:#x}: restored");
            }
        }
    }
    // Past guest memory's end: refused, as code_same refuses it.
    let past: Vec<(u32, Box<[u8]>)> =
        vec![(CODE, vec![0u8; 4].into()), (size - 2, vec![0u8; 4].into())];
    assert!(!code_same(&ctx, &past));
    assert!(!flat_same(&ctx, &flat_code(&past)));
    // A truncated buffer is never "the same".
    let flat = flat_code(&[take(&ctx, CODE, 16)]);
    assert!(!flat_same(&ctx, &flat[..flat.len() - 1]));
}

// The interpreter checks the architectural result but cannot distinguish an empty
// scan from skipping the bank. Count the scans on this test's guest thread too.
thread_local! {
    static BANK_SCANS: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

pub(super) fn bank_scan(bank: usize) {
    BANK_SCANS.with(|scans| {
        let mut counts = scans.get();
        counts[bank] += 1;
        scans.set(counts);
    });
}

#[test]
fn vec_skip_unused_banks() {
    // Each region calls xmm_in and xmm_out once, plus one pair around DIV.
    let n = VALS.len() * VALS.len();
    for (program, expected) in [
        (
            case("scalar", |a| {
                a.add(eax, ebx)?;
                a.ret()
            }),
            [0; 4],
        ),
        (
            case("x87 only", |a| {
                a.fld(dword_ptr(esi))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            [0; 4],
        ),
        (
            case("xmm7", |a| {
                a.movd(eax, xmm7)?;
                a.movd(xmm7, ebx)?;
                a.ret()
            }),
            [n, 0, n, 0],
        ),
        (
            case("mm7", |a| {
                a.movd(eax, mm7)?;
                a.movd(mm7, ebx)?;
                a.ret()
            }),
            [0, n, 0, n],
        ),
        (
            case("both across a fallback", |a| {
                a.movd(xmm7, eax)?;
                a.movd(mm7, ebx)?;
                a.xor(edx, edx)?;
                a.div(ecx)?; // ecx is 1..=5 in inits()
                a.movd(ebx, xmm7)?;
                a.movd(ecx, mm7)?;
                a.ret()
            }),
            [2 * n; 4],
        ),
    ] {
        let name = program.0.clone();
        BANK_SCANS.set([0; 4]);
        check(vec![program], false);
        assert_eq!(
            BANK_SCANS.get(),
            expected,
            "{name}: XMM/MMX in, XMM/MMX out"
        );
    }
}
