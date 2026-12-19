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

// The IR's state struct: eax..ebp at 0 (Regs), the flags word at 52 (ir::S_FLAGS).
const _: () = assert!(std::mem::offset_of!(CPU, regs) == 0);
const _: () = assert!(std::mem::offset_of!(CPU, flags) == 52);
const _: () = assert!(std::mem::size_of::<crate::Flags>() == 4);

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
        _ => panic!("tcir: function {func:#x}: exit kind {kind} at {pc:#x}"),
    }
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

/// A call from compiled code to an address it has no C entry for (an indirect call, a builtin,
/// cold code): `dispatch`, the return address already pushed.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcir_dispatch(st: *mut u8, target: u32) -> u32 {
    unsafe { ctx_of(st) }.dispatch(target)
}
