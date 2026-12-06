//! Interpreter fallback (feature `interp`; spike, see deusex-web plans/interpreter-fallback.md).
//!
//! Code that the translation doesn't cover (an indirect target tc never discovered, a callback
//! reached only through a pointer in data) runs here instead of panicking in dispatch.
//!
//! `run` has a translated function's contract (`FuncFn`): it runs the guest from `pc` until a
//! `ret` and returns the address that `ret` popped. All of its state is in `ctx` (registers,
//! flags) and guest memory (the stack), none in host locals, so it can stop at any instruction
//! and be resumed by dispatching that address again; that is what makes the boundary simple:
//! - a `call` pushes the return address and dispatches the target (translated, builtin, or
//!   interpreted again); a result other than the pushed address (an unwind, a call refused at
//!   the depth bound) is handed upward unchanged, as translated code does;
//! - a jump or fall-through onto a block the translation knows is a tail call: `dispatch`
//!   enters the translated function containing that block, mid-function if need be (every
//!   block is in `Context::funcs`), and its eventual `ret` is ours;
//! - the depth bound and interrupt requests are honoured like a translated function's.
//!
//! The spike handles the integer core only (mov, lea, add/sub/and/or/xor/cmp/test, inc/dec/neg,
//! push/pop, jmp/jcc/call/ret, leave); anything else panics naming the instruction. The
//! arithmetic is the runtime's own ops, so results and flags match translated code exactly.

use std::cell::RefCell;
use std::sync::OnceLock;

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use crate::ops::{
    add, addc, and, dec, imul2_32, inc, neg, or, rol, ror, sar, sbb, shl, shr, sub, xor,
};
use crate::{Context, Flags};

/// THESEUS_INTERP=0 turns the fallback off (dispatch panics on unknown code as before).
pub fn interp_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("THESEUS_INTERP").map_or(true, |v| v != "0"))
}

/// THESEUS_INTERP_LOG=1: print each entry into and exit from the interpreter.
fn log_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("THESEUS_INTERP_LOG").is_some())
}

/// THESEUS_INTERP_STATS=1 (native): every 5 s of the thread's CPU time, how much the interpreter
/// ran in it (instructions, entries, CPU time in outermost interpreted calls, which includes
/// translated code they call; the share is of the thread's CPU time, so it doesn't depend on
/// the machine's load) and the distinct entry addresses so far, on stderr.
#[cfg(not(target_arch = "wasm32"))]
mod stats {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::time::Duration;

    /// This thread's CPU time (Linux CLOCK_THREAD_CPUTIME_ID): shares that don't depend on how
    /// loaded the machine is. Elsewhere, wall time.
    #[derive(Clone, Copy)]
    pub struct Instant(Duration);
    impl Instant {
        #[cfg(target_os = "linux")]
        pub fn now() -> Self {
            #[repr(C)]
            struct Timespec {
                sec: i64,
                nsec: i64,
            }
            unsafe extern "C" {
                fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
            }
            let mut ts = Timespec { sec: 0, nsec: 0 };
            unsafe { clock_gettime(3, &mut ts) }; // CLOCK_THREAD_CPUTIME_ID
            Instant(Duration::new(ts.sec as u64, ts.nsec as u32))
        }
        #[cfg(not(target_os = "linux"))]
        pub fn now() -> Self {
            static T0: OnceLock<std::time::Instant> = OnceLock::new();
            Instant(T0.get_or_init(std::time::Instant::now).elapsed())
        }
    }
    impl std::ops::Sub for Instant {
        type Output = Duration;
        fn sub(self, o: Self) -> Duration {
            self.0.saturating_sub(o.0)
        }
    }

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("THESEUS_INTERP_STATS").is_some())
    }

    thread_local! {
        static INSTRS: Cell<u64> = const { Cell::new(0) };
        static CALLS: Cell<u64> = const { Cell::new(0) };
        static BUSY: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static OUTER: Cell<Option<Instant>> = const { Cell::new(None) };
        static WINDOW: Cell<Option<Instant>> = const { Cell::new(None) };
        /// Per outermost entry address: calls, instructions, time (this window).
        static BY_ENTRY: std::cell::RefCell<std::collections::HashMap<(u32, u32, u32), (u64, u64, Duration)>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
        static ENTRY: Cell<((u32, u32, u32), u64)> = const { Cell::new(((0, 0, 0), 0)) };
    }

    pub fn instr() {
        INSTRS.set(INSTRS.get() + 1);
    }

    /// Entering the interpreter: the start of an outermost call, if it is one.
    /// `at`: the entry, [esp] (a call's return address) and [ebp+4] (the frame's caller's).
    pub fn enter(at: (u32, u32, u32)) -> bool {
        if OUTER.get().is_some() {
            return false;
        }
        ENTRY.set((at, INSTRS.get()));
        CALLS.set(CALLS.get() + 1);
        OUTER.set(Some(Instant::now()));
        true
    }

    pub fn leave(outer: bool, entries: usize) {
        if !outer {
            return;
        }
        let now = Instant::now();
        let took = now - OUTER.take().unwrap();
        BUSY.set(BUSY.get() + took);
        let (pc, before) = ENTRY.get();
        BY_ENTRY.with(|m| {
            let e = m.borrow_mut().entry(pc).or_default().clone();
            m.borrow_mut()
                .insert(pc, (e.0 + 1, e.1 + INSTRS.get() - before, e.2 + took));
        });
        let start = *WINDOW.get().get_or_insert(now);
        WINDOW.set(Some(start));
        let window = now - start;
        if window >= Duration::from_secs(5) {
            eprintln!(
                "interp stats: {:.1} s CPU: {} calls, {} instructions, {:.1} ms busy ({:.2}%), {} distinct entries",
                window.as_secs_f64(),
                CALLS.get(),
                INSTRS.get(),
                BUSY.get().as_secs_f64() * 1e3,
                BUSY.get().as_secs_f64() * 100.0 / window.as_secs_f64(),
                entries
            );
            BY_ENTRY.with(|m| {
                let mut v: Vec<_> = m.borrow_mut().drain().collect();
                v.sort_by(|a, b| b.1.2.cmp(&a.1.2));
                let top: Vec<String> = v
                    .iter()
                    .take(8)
                    .map(|((pc, ret, up), (c, i, t))| {
                        format!(
                            "{pc:#x} [esp] {ret:#x} [ebp+4] {up:#x}: {c} calls {i} instrs {:.1} ms",
                            t.as_secs_f64() * 1e3
                        )
                    })
                    .collect();
                eprintln!("interp stats: top entries: {}", top.join(", "));
            });
            INSTRS.set(0);
            CALLS.set(0);
            BUSY.set(Duration::ZERO);
            WINDOW.set(Some(now));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod stats {
    pub fn on() -> bool {
        false
    }
    pub fn instr() {}
    pub fn enter(_at: (u32, u32, u32)) -> bool {
        false
    }
    pub fn leave(_outer: bool, _entries: usize) {}
}

/// A decoded instruction, its bytes (to revalidate the entry: nothing tells us when guest code
/// is overwritten), and whether a translated block starts at its address.
#[derive(Clone, Copy)]
struct Decoded {
    pc: u32,
    instr: Instruction,
    bytes: [u8; 15],
    known: bool,
}

/// Entries in the direct-mapped decode cache (per thread).
const CACHE_SIZE: usize = 4096;

fn slot(pc: u32) -> usize {
    (pc.wrapping_mul(0x9E37_79B1) >> (32 - CACHE_SIZE.trailing_zeros())) as usize
}

thread_local! {
    static CACHE: RefCell<Vec<Option<Decoded>>> = RefCell::new(vec![None; CACHE_SIZE]);
    /// Distinct addresses interpreted (telemetry for feeding tc: THESEUS_MISSING_ADDRS).
    static ENTRIES: RefCell<std::collections::BTreeSet<u32>> = const { RefCell::new(std::collections::BTreeSet::new()) };
}

static HEAP_CODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Let the interpreter run code anywhere in the guest, not only next to translated code: for
/// programs that generate code at run time into ordinary heap memory (StarCraft's storm.dll
/// compiles its blitters, SCode). winapi sets it from THESEUS_INTERP_HEAP=1.
pub fn set_heap_code(on: bool) {
    HEAP_CODE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Only addresses near translated code are interpreted (pages with translated code, or next
/// to one): a garbage pointer still fails cleanly instead of executing junk. The real design
/// uses the modules' executable sections and executable allocations. With `set_heap_code`,
/// any address in the guest memory.
fn plausible(ctx: &Context, pc: u32) -> bool {
    if HEAP_CODE.load(std::sync::atomic::Ordering::Relaxed) {
        return (pc as usize) + 15 <= ctx.memory.bytes.len();
    }
    let page = pc >> 12;
    [page.wrapping_sub(1), page, page.wrapping_add(1)]
        .iter()
        .any(|&p| crate::code_copy::page_has_code(ctx, p << 12))
}

fn decode(ctx: &mut Context, pc: u32) -> (Instruction, bool) {
    let hit = CACHE.with(|c| {
        let c = c.borrow();
        let d = c[slot(pc)].as_ref().filter(|d| d.pc == pc)?;
        let len = d.instr.len();
        (ctx.memory.bytes[pc as usize..pc as usize + len] == d.bytes[..len])
            .then_some((d.instr, d.known))
    });
    if let Some(h) = hit {
        return h;
    }
    let mut bytes = [0u8; 15];
    bytes.copy_from_slice(&ctx.memory.bytes[pc as usize..pc as usize + 15]);
    let mut d = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE);
    let instr = d.decode();
    if instr.is_invalid() {
        ctx.dump();
        crate::note_failure("interp-invalid", pc);
        panic!("interp: invalid instruction at {pc:#x}");
    }
    let known = ctx.lookup_func(pc).is_some() || ctx.find_block(pc).is_some();
    CACHE.with(|c| {
        c.borrow_mut()[slot(pc)] = Some(Decoded {
            pc,
            instr,
            bytes,
            known,
        });
    });
    (instr, known)
}

/// Whether the interpreter takes `pc` (on, and plausibly code).
pub fn accepts(ctx: &Context, pc: u32) -> bool {
    interp_enabled() && plausible(ctx, pc)
}

/// The interpreter as a dispatch target: `None` if it won't take `pc`.
pub fn try_run(ctx: &mut Context, pc: u32) -> Option<u32> {
    if !accepts(ctx, pc) {
        return None;
    }
    Some(run(ctx, pc))
}

/// Run the guest from `pc` (see the module comment). Checked against the depth bound like a
/// translated function (tc's gen_wrapper): refused, it returns `pc` to the trampoline.
pub fn run(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= crate::interrupt::max_depth() {
        return pc;
    }
    if ENTRIES.with(|e| e.borrow_mut().insert(pc)) {
        crate::log_missing_addr(pc);
    }
    if log_on() {
        eprintln!("interp: enter {pc:#x} depth {}", ctx.depth);
    }
    let outer = stats::on() && {
        let regs = &ctx.cpu.regs;
        let read = |a: u32| {
            if (a as usize) + 4 <= ctx.memory.bytes.len() {
                ctx.memory.read::<u32>(a)
            } else {
                0
            }
        };
        stats::enter((pc, read(regs.esp), read(regs.ebp.wrapping_add(4))))
    };
    ctx.depth += 1;
    let r = body(ctx, pc);
    ctx.depth -= 1;
    if outer {
        stats::leave(true, ENTRIES.with(|e| e.borrow().len()));
    }
    if log_on() {
        eprintln!("interp: leave to {r:#x}");
    }
    r
}

fn body(ctx: &mut Context, mut pc: u32) -> u32 {
    let mut first = true;
    loop {
        let (instr, known) = decode(ctx, pc);
        if known && !first {
            // Back on translated code: a tail call into it.
            if log_on() {
                eprintln!("interp: exit to translated {pc:#x}");
            }
            return ctx.dispatch(pc);
        }
        first = false;
        if stats::on() {
            stats::instr();
        }
        let next = instr.next_ip32();
        match step(ctx, &instr) {
            Flow::Next => pc = next,
            Flow::Jump(t) => {
                // A backward jump is a loop: let a pending interrupt in (the trampoline serves
                // it and dispatches `t` again).
                if t <= pc && crate::interrupt::max_depth() == 0 {
                    return t;
                }
                pc = t;
            }
            Flow::Call(t) => {
                ctx.push32(next);
                let r = ctx.dispatch(t);
                if r != next {
                    return r;
                }
                pc = next;
            }
            Flow::Ret(t) => return t,
        }
    }
}

enum Flow {
    Next,
    Jump(u32),
    Call(u32),
    Ret(u32),
}

fn reg_get(ctx: &Context, r: Register) -> u32 {
    use Register::*;
    let g = &ctx.cpu.regs;
    match r {
        EAX => g.eax,
        ECX => g.ecx,
        EDX => g.edx,
        EBX => g.ebx,
        ESP => g.esp,
        EBP => g.ebp,
        ESI => g.esi,
        EDI => g.edi,
        AX | CX | DX | BX | SP | BP | SI | DI => reg_get(ctx, r.full_register32()) & 0xffff,
        AL | CL | DL | BL => reg_get(ctx, r.full_register32()) & 0xff,
        AH | CH | DH | BH => (reg_get(ctx, r.full_register32()) >> 8) & 0xff,
        _ => unsupported_reg(r),
    }
}

fn reg_set(ctx: &mut Context, r: Register, v: u32) {
    use Register::*;
    let full = r.full_register32();
    let old = reg_get(ctx, full);
    let v = match r {
        EAX | ECX | EDX | EBX | ESP | EBP | ESI | EDI => v,
        AX | CX | DX | BX | SP | BP | SI | DI => old & !0xffff | v & 0xffff,
        AL | CL | DL | BL => old & !0xff | v & 0xff,
        AH | CH | DH | BH => old & !0xff00 | (v & 0xff) << 8,
        _ => unsupported_reg(r),
    };
    let g = &mut ctx.cpu.regs;
    match full {
        EAX => g.eax = v,
        ECX => g.ecx = v,
        EDX => g.edx = v,
        EBX => g.ebx = v,
        ESP => g.esp = v,
        EBP => g.ebp = v,
        ESI => g.esi = v,
        EDI => g.edi = v,
        _ => unsupported_reg(r),
    }
}

#[cold]
fn unsupported_reg(r: Register) -> ! {
    panic!("interp: register {r:?} not supported");
}

/// The linear address of a memory operand (flat 32-bit code: only fs has a base).
fn ea(ctx: &Context, i: &Instruction) -> u32 {
    let mut a = i.memory_displacement32();
    if i.memory_base() != Register::None {
        a = a.wrapping_add(reg_get(ctx, i.memory_base()));
    }
    if i.memory_index() != Register::None {
        a = a.wrapping_add(reg_get(ctx, i.memory_index()).wrapping_mul(i.memory_index_scale()));
    }
    if i.memory_segment() == Register::FS {
        a = a.wrapping_add(ctx.cpu.regs.fs_base);
    }
    a
}

/// Operand size in bytes of operand `n`.
fn size_of(i: &Instruction, n: u32) -> u32 {
    match i.op_kind(n) {
        OpKind::Register => i.op_register(n).size() as u32,
        OpKind::Memory => i.memory_size().size() as u32,
        _ => size_of(i, 0),
    }
}

fn get(ctx: &Context, i: &Instruction, n: u32) -> u32 {
    match i.op_kind(n) {
        OpKind::Register => reg_get(ctx, i.op_register(n)),
        OpKind::Memory => {
            let a = ea(ctx, i);
            match size_of(i, n) {
                1 => ctx.memory.read::<u8>(a) as u32,
                2 => ctx.memory.read::<u16>(a) as u32,
                4 => ctx.memory.read::<u32>(a),
                s => panic!("interp: {s}-byte operand at {:#x}", i.ip32()),
            }
        }
        OpKind::Immediate8 => i.immediate8() as u32,
        OpKind::Immediate16 => i.immediate16() as u32,
        OpKind::Immediate32 => i.immediate32(),
        OpKind::Immediate8to16 => i.immediate8to16() as u16 as u32,
        OpKind::Immediate8to32 => i.immediate8to32() as u32,
        k => panic!("interp: operand {k:?} at {:#x}", i.ip32()),
    }
}

fn set(ctx: &mut Context, i: &Instruction, n: u32, v: u32) {
    match i.op_kind(n) {
        OpKind::Register => reg_set(ctx, i.op_register(n), v),
        OpKind::Memory => {
            let a = ea(ctx, i);
            match size_of(i, n) {
                1 => ctx.memory.write::<u8>(a, v as u8),
                2 => ctx.memory.write::<u16>(a, v as u16),
                4 => ctx.memory.write::<u32>(a, v),
                s => panic!("interp: {s}-byte operand at {:#x}", i.ip32()),
            }
        }
        k => panic!("interp: write to {k:?} at {:#x}", i.ip32()),
    }
}

/// A two-operand ALU op at the operation's width, through the runtime's ops (as translated code).
fn alu(
    ctx: &mut Context,
    i: &Instruction,
    f8: fn(u8, u8, &mut Flags) -> u8,
    f16: fn(u16, u16, &mut Flags) -> u16,
    f32: fn(u32, u32, &mut Flags) -> u32,
) -> u32 {
    let (x, y) = (get(ctx, i, 0), get(ctx, i, 1));
    let flags = &mut ctx.cpu.flags;
    match size_of(i, 0) {
        1 => f8(x as u8, y as u8, flags) as u32,
        2 => f16(x as u16, y as u16, flags) as u32,
        _ => f32(x, y, flags),
    }
}

fn unary(
    ctx: &mut Context,
    i: &Instruction,
    f8: fn(u8, &mut Flags) -> u8,
    f16: fn(u16, &mut Flags) -> u16,
    f32: fn(u32, &mut Flags) -> u32,
) -> u32 {
    let x = get(ctx, i, 0);
    let flags = &mut ctx.cpu.flags;
    match size_of(i, 0) {
        1 => f8(x as u8, flags) as u32,
        2 => f16(x as u16, flags) as u32,
        _ => f32(x, flags),
    }
}

fn cond(ctx: &Context, m: Mnemonic) -> bool {
    let f = &ctx.cpu.flags;
    let (cf, zf, sf, of, pf) = (
        f.contains(Flags::CF),
        f.contains(Flags::ZF),
        f.contains(Flags::SF),
        f.contains(Flags::OF),
        f.contains(Flags::PF),
    );
    use Mnemonic::*;
    match m {
        Jo => of,
        Jno => !of,
        Jb => cf,
        Jae => !cf,
        Je => zf,
        Jne => !zf,
        Jbe => cf || zf,
        Ja => !cf && !zf,
        Js => sf,
        Jns => !sf,
        Jp => pf,
        Jnp => !pf,
        Jl => sf != of,
        Jge => sf == of,
        Jle => zf || sf != of,
        Jg => !zf && sf == of,
        _ => unreachable!(),
    }
}

fn step(ctx: &mut Context, i: &Instruction) -> Flow {
    use Mnemonic::*;
    match i.mnemonic() {
        Mov => {
            let v = get(ctx, i, 1);
            set(ctx, i, 0, v);
        }
        Lea => {
            let a = ea(ctx, i);
            set(ctx, i, 0, a);
        }
        Add => {
            let v = alu(ctx, i, add, add, add);
            set(ctx, i, 0, v);
        }
        Sub => {
            let v = alu(ctx, i, sub, sub, sub);
            set(ctx, i, 0, v);
        }
        And => {
            let v = alu(ctx, i, and, and, and);
            set(ctx, i, 0, v);
        }
        Or => {
            let v = alu(ctx, i, or, or, or);
            set(ctx, i, 0, v);
        }
        Xor => {
            let v = alu(ctx, i, xor, xor, xor);
            set(ctx, i, 0, v);
        }
        Cmp => {
            alu(ctx, i, sub, sub, sub);
        }
        Test => {
            alu(ctx, i, and, and, and);
        }
        Inc => {
            let v = unary(ctx, i, inc, inc, inc);
            set(ctx, i, 0, v);
        }
        Dec => {
            let v = unary(ctx, i, dec, dec, dec);
            set(ctx, i, 0, v);
        }
        Neg => {
            let v = unary(ctx, i, neg, neg, neg);
            set(ctx, i, 0, v);
        }
        Push => {
            let v = get(ctx, i, 0);
            ctx.push32(v);
        }
        Pop => {
            let v = ctx.pop32();
            set(ctx, i, 0, v);
        }
        Leave => {
            ctx.cpu.regs.esp = ctx.cpu.regs.ebp;
            ctx.cpu.regs.ebp = ctx.pop32();
        }
        Nop => {}
        Movzx => {
            let v = get(ctx, i, 1);
            set(ctx, i, 0, v);
        }
        Movsx => {
            let v = match size_of(i, 1) {
                1 => get(ctx, i, 1) as u8 as i8 as i32 as u32,
                _ => get(ctx, i, 1) as u16 as i16 as i32 as u32,
            };
            set(ctx, i, 0, v);
        }
        Not => {
            let v = !get(ctx, i, 0);
            set(ctx, i, 0, v);
        }
        Adc => {
            let c = ctx.cpu.flags.contains(Flags::CF) as u32;
            let (x, y) = (get(ctx, i, 0), get(ctx, i, 1));
            let flags = &mut ctx.cpu.flags;
            let v = match size_of(i, 0) {
                1 => addc(x as u8, y as u8, c as u8, flags) as u32,
                2 => addc(x as u16, y as u16, c as u16, flags) as u32,
                _ => addc(x, y, c, flags),
            };
            set(ctx, i, 0, v);
        }
        Sbb => {
            let v = alu(ctx, i, sbb, sbb, sbb);
            set(ctx, i, 0, v);
        }
        Shl | Shr | Sar | Rol | Ror => {
            let x = get(ctx, i, 0);
            let n = if i.op_count() < 2 {
                1
            } else {
                get(ctx, i, 1) as u8
            };
            let flags = &mut ctx.cpu.flags;
            macro_rules! sh {
                ($f:ident) => {
                    match size_of(i, 0) {
                        1 => $f(x as u8, n, flags) as u32,
                        2 => $f(x as u16, n, flags) as u32,
                        _ => $f(x, n, flags),
                    }
                };
            }
            let v = match i.mnemonic() {
                Shl => sh!(shl),
                Shr => sh!(shr),
                Sar => sh!(sar),
                Rol => sh!(rol),
                _ => sh!(ror),
            };
            set(ctx, i, 0, v);
        }
        Xchg => {
            let (a, b) = (get(ctx, i, 0), get(ctx, i, 1));
            set(ctx, i, 0, b);
            set(ctx, i, 1, a);
        }
        Cdq => {
            ctx.cpu.regs.edx = ((ctx.cpu.regs.eax as i32) >> 31) as u32;
        }
        Imul if i.op_count() >= 2 => {
            let (x, y) = if i.op_count() == 3 {
                (get(ctx, i, 1), get(ctx, i, 2))
            } else {
                (get(ctx, i, 0), get(ctx, i, 1))
            };
            assert_eq!(size_of(i, 0), 4, "interp: 16-bit imul at {:#x}", i.ip32());
            let v = imul2_32(x, y, &mut ctx.cpu.flags);
            set(ctx, i, 0, v);
        }
        Movsb | Movsw | Movsd | Stosb | Stosw | Stosd => string_op(ctx, i),
        Jmp => return Flow::Jump(target(ctx, i)),
        Call => return Flow::Call(target(ctx, i)),
        Ret => {
            let t = ctx.pop32();
            if i.op_count() == 1 {
                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(i.immediate16() as u32);
            }
            return Flow::Ret(t);
        }
        m @ (Jo | Jno | Jb | Jae | Je | Jne | Jbe | Ja | Js | Jns | Jp | Jnp | Jl | Jge | Jle
        | Jg) => {
            if cond(ctx, m) {
                return Flow::Jump(i.near_branch32());
            }
        }
        m => {
            ctx.dump();
            crate::note_failure("interp-unimplemented", i.ip32());
            panic!("interp: {m:?} at {:#x} not implemented", i.ip32());
        }
    }
    Flow::Next
}

/// movs/stos (byte, word, dword), with or without rep; the direction flag is honoured.
fn string_op(ctx: &mut Context, i: &Instruction) {
    use Mnemonic::*;
    let size: u32 = match i.mnemonic() {
        Movsb | Stosb => 1,
        Movsw | Stosw => 2,
        _ => 4,
    };
    let step = if ctx.cpu.flags.contains(Flags::DF) {
        size.wrapping_neg()
    } else {
        size
    };
    let movs = matches!(i.mnemonic(), Movsb | Movsw | Movsd);
    let rep = i.has_rep_prefix() || i.has_repe_prefix() || i.has_repne_prefix();
    let mut count = if rep { ctx.cpu.regs.ecx } else { 1 };
    let r = &mut ctx.cpu.regs;
    let (mut si, mut di, eax) = (r.esi, r.edi, r.eax);
    while count != 0 {
        let v = if movs {
            match size {
                1 => ctx.memory.read::<u8>(si) as u32,
                2 => ctx.memory.read::<u16>(si) as u32,
                _ => ctx.memory.read::<u32>(si),
            }
        } else {
            eax
        };
        match size {
            1 => ctx.memory.write::<u8>(di, v as u8),
            2 => ctx.memory.write::<u16>(di, v as u16),
            _ => ctx.memory.write::<u32>(di, v),
        }
        if movs {
            si = si.wrapping_add(step);
        }
        di = di.wrapping_add(step);
        count -= 1;
    }
    let r = &mut ctx.cpu.regs;
    if movs {
        r.esi = si;
    }
    r.edi = di;
    if rep {
        r.ecx = 0;
    }
}

/// The target of a jmp/call: direct, or through a register or memory operand.
fn target(ctx: &Context, i: &Instruction) -> u32 {
    match i.op0_kind() {
        OpKind::NearBranch32 => i.near_branch32(),
        _ => get(ctx, i, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FlagSet;

    #[test]
    fn flags_through_ops() {
        let mut f = Flags::empty();
        assert_eq!(sub(3u32, 5u32, &mut f), 3u32.wrapping_sub(5));
        assert!(f.contains(Flags::CF) && f.contains(Flags::SF) && !f.contains(Flags::ZF));
        f.set(Flags::CF, false);
        assert!(!FlagSet::contains(&f, Flags::CF));
    }
}
