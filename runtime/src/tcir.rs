//! tc IR mode's host side (deusex-web traces/jit-NOTES.md, "tc IR v1"): a translated function
//! tc lowered into the JIT's region IR and compiled by its LLVM back end is an
//! `extern "C" fn t_X(st, mem, entry) -> u64`, where `st` is the thread's `CPU` itself (the
//! GPRs, then the flags word at offset 52, as the IR's state struct lays them out) and `mem`
//! the guest memory's base. Its `FuncFn` (f_X, generated Rust) calls `enter`; calls between
//! functions go through the C entries (`shim`, `tcir_dispatch`) on the same `st`: the state is
//! never copied.

use crate::{Context, FuncFn, machine::CPU};

/// The IR's exit kinds (theseus-jit ir.rs; front.rs's EXIT_SMC is never built in tc mode).
const EXIT_NEXT: u32 = 0;
const EXIT_JUMP: u32 = 1;
const EXIT_RET: u32 = 4;
const EXIT_ENTRY: u32 = 7;
const EXIT_GAP: u32 = 8;

// The IR's state struct: eax..ebp at 0 (Regs), the flags word at 52 (ir::S_FLAGS).
const _: () = assert!(std::mem::offset_of!(CPU, regs) == 0);
const _: () = assert!(std::mem::offset_of!(CPU, flags) == 52);
// fs_base at 44 (ir::S_FS): `fs:` operands in IR-compiled code read it from the CPU.
const _: () =
    assert!(std::mem::offset_of!(CPU, regs) + std::mem::offset_of!(crate::Regs, fs_base) == 44);
const _: () = assert!(std::mem::size_of::<crate::Flags>() == 4);

// The x87 state the compiled code copies between the CPU and its own locals (theseus-jit
// llvm.rs TC_FPU_*): st[0..8] as f64 bits, st_top's low 32 bits, the condition codes and the
// control word (u16s).
// Native only (a 64-bit usize st_top); wasm32 puts control elsewhere.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use crate::fpu::FPU;
    use std::mem::offset_of;
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, st) == 56);
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, st_top) == 120);
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, cc) == 128);
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, control) == 130);
};

/// The offset of `Context::cpu64.xmm` from `Context::cpu`: the compiled code's xmm0-7, which it
/// copies into its own locals at entry and after calls and back before calls and exits
/// (theseus-jit llvm.rs). Only programs with 32-bit SSE translated (tc --sse, the x64 feature)
/// have functions that read it.
#[cfg(feature = "x64")]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_xmm_off: u64 = (std::mem::offset_of!(Context, cpu64)
    + std::mem::offset_of!(crate::machine::Cpu64, xmm)
    - std::mem::offset_of!(Context, cpu)) as u64;

/// A compiled function: (st, mem, entry) -> (exit kind << 32) | pc.
pub type TFn = unsafe extern "C" fn(*mut u8, *mut u8, u32) -> u64;

#[inline(always)]
fn cpu_ptr(ctx: &mut Context) -> *mut u8 {
    // Derived from the whole Context, so that the C entries may reach all of it back.
    unsafe { (ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) }
}

/// The Context whose `cpu` is at `st`.
///
/// # Safety
/// `st` came from `cpu_ptr`, and the Context is not otherwise in use meanwhile.
#[inline(always)]
unsafe fn ctx_of<'a>(st: *mut u8) -> &'a mut Context {
    unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) }
}

/// Run compiled function `t` (the one at `func`) from `entry`, with a translated function's
/// contract: returns the address its `ret` returned to. The flags at entry are Rust mode's:
/// none at the function's own entry (calls end flag liveness), the Context's with DF clear at
/// the others.
#[inline(always)]
pub fn enter(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    if entry == func {
        ctx.cpu.flags = crate::Flags::empty();
    } else {
        ctx.cpu.flags.remove(crate::Flags::DF);
    }
    let mem = ctx.memory.base_ptr();
    let st = cpu_ptr(ctx);
    let r = unsafe { t(st, mem, entry) };
    let (kind, pc) = ((r >> 32) as u32, r as u32);
    match kind {
        EXIT_RET => pc,
        // A jump out of the function (a tail call, an indirect jmp), or on past a call whose
        // return address is no block of it: on there, as Rust mode's `goto` does. (Calls are
        // made by the compiled code itself: never EXIT_CALL.)
        EXIT_JUMP | EXIT_NEXT => ctx.dispatch(pc),
        EXIT_ENTRY => ctx.dispatch_cold(pc),
        // A trap at the start of one of the function's blocks: the interpreter runs it (the
        // exception's delivery) and on, as Rust mode's translation gap there would.
        EXIT_GAP => gap(ctx, pc),
        _ => panic!("tcir: function {func:#x}: exit kind {kind} at {pc:#x}"),
    }
}

/// `Context::translation_gap_cont`'s interpreter run, then on to where it ended.
#[cold]
#[inline(never)]
fn gap(ctx: &mut Context, pc: u32) -> u32 {
    let depth = ctx.depth;
    ctx.depth = depth.min(crate::interrupt::max_depth().saturating_sub(1));
    let ret = crate::translation_gap(ctx, pc, "tc IR: a trap at a block's start");
    ctx.depth = depth;
    ctx.dispatch(ret)
}

/// A C entry for a translated function (`tcc_X` calls it with its f_X): what a call from
/// compiled code to it runs.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[inline(always)]
pub unsafe fn shim(st: *mut u8, entry: u32, f: FuncFn) -> u32 {
    f(unsafe { ctx_of(st) }, entry)
}

/// A spin check (jit ir::Op::Spin): `spin_wait`, as Rust mode's loop heads call it.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_spin() {
    crate::spin_wait();
}

/// A call from compiled code to an address it has no C entry for (an indirect call, a builtin,
/// cold code): `dispatch`, the return address already pushed.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcir_dispatch(st: *mut u8, target: u32) -> u32 {
    unsafe { ctx_of(st) }.dispatch(target)
}
