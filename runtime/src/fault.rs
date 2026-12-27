//! Divide errors (#DE) raised by translated code (tc math.rs) and the interpreter: the platform
//! layer delivers them to the program (a flat DOS program's DPMI 0203h exception handler, issue
//! 1528), through a hook set at startup. Invalid opcodes (#UD) have a hook of their own, further
//! down.
//!
//! #DE is a fault (Intel SDM vol. 3A 6.15, "Interrupt 0—Divide Error Exception (#DE)": the
//! saved CS:EIP point to the instruction that generated the exception, and no register has
//! changed). The hook gets that address, the next instruction's (so translated code can carry
//! on in place when the handler resumes there), and whether the divisor was zero (the other
//! case being a quotient too large for its register).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use crate::Context;
use crate::ops::{
    div8_truncated, div16_truncated, div32_truncated, idiv8_truncated, idiv16_truncated,
    idiv32_truncated,
};

/// `(ctx, ip, next, zero)` -> where execution resumes, with ctx's registers and flags as the
/// handler left them; None when no handler takes it, and the division completes as
/// `default_divide_error` describes.
pub type DivideErrorHook = fn(&mut Context, u32, u32, bool) -> Option<u32>;

static HOOK: OnceLock<DivideErrorHook> = OnceLock::new();

/// Install the platform's delivery (once per process; later calls are ignored).
pub fn set_divide_error_hook(hook: DivideErrorHook) {
    let _ = HOOK.set(hook);
}

/// No handler: a zero divisor panics, as the translation always did; a quotient overflow
/// completes truncated (the quotient's low bits), as the translation always computed it, and is
/// logged once per address so it never passes silently.
pub fn default_divide_error(_ctx: &mut Context, ip: u32, _next: u32, zero: bool) -> Option<u32> {
    if zero {
        crate::note_failure("divide-error", ip);
        panic!(
            "attempt to divide by zero at {ip:#x} (divide error #DE with no handler; issue 1528)"
        );
    }
    static SEEN: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
    let first = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(ip);
    if first {
        log::warn!(
            "divide error at {ip:#x}: quotient overflow with no handler; the result is truncated (issue 1528)"
        );
    }
    None
}

impl Context {
    /// A divide error at `ip` (see the module comment). Out of line: only faulting divisions
    /// get here.
    #[cold]
    #[inline(never)]
    pub fn divide_error(&mut self, ip: u32, next: u32, zero: bool) -> Option<u32> {
        self.cpu.fpu.to_plain();
        let hook = HOOK.get().copied().unwrap_or(default_divide_error);
        hook(self, ip, next, zero)
    }
}

// ---- Invalid opcodes (#UD; deusex-web issues 2821, 2958).

/// `(ctx, ip)` -> where execution resumes after an invalid opcode at `ip`: the first handler the
/// platform's delivery calls, with ctx's registers and stack as that delivery left them. None
/// when nothing delivers it: the caller then reports the instruction and stops, as before the
/// hook existed.
///
/// #UD is a fault (Intel SDM vol. 3A 6.15, "Interrupt 6—Invalid Opcode Exception (#UD)": the
/// saved CS:EIP point to the instruction that generated the exception, and the program state
/// is unchanged), so the hook gets the instruction's own address. It is raised for bytes that
/// are no instruction, for ud2, and for an SSE instruction on the processor a build without
/// XMM registers shows (cpuid reports no SSE there: ops/misc.rs `cpuid`).
pub type IllegalInstructionHook = fn(&mut Context, u32) -> Option<u32>;

static UD_HOOK: OnceLock<IllegalInstructionHook> = OnceLock::new();

/// Install the platform's delivery of invalid opcodes (once per process; later calls are
/// ignored).
pub fn set_illegal_instruction_hook(hook: IllegalInstructionHook) {
    let _ = UD_HOOK.set(hook);
}

impl Context {
    /// An invalid opcode at `ip` (see `IllegalInstructionHook`). Out of line: only faulting
    /// instructions get here.
    #[cold]
    #[inline(never)]
    pub fn illegal_instruction(&mut self, ip: u32) -> Option<u32> {
        let hook = UD_HOOK.get().copied()?;
        self.cpu.fpu.to_plain();
        hook(self, ip)
    }
}

// ---- 64-bit trap exceptions (int3, int1, ud2; deusex-web issue 3123).

/// `(ctx, code, ip)` -> where execution resumes after a 64-bit trap instruction (`int3` ->
/// `0x80000003`, `int1` -> `0x80000004`, `ud2` -> `0xc000001d`) at `ip`: the first handler the
/// platform's delivery calls, with ctx's 64-bit registers and stack as that delivery left them.
/// None when no handler takes it.
pub type Trap64Hook = fn(&mut Context, u32, u32) -> Option<u32>;

static TRAP64_HOOK: OnceLock<Trap64Hook> = OnceLock::new();

/// Install the platform's delivery of 64-bit trap exceptions (once per process; later calls
/// are ignored).
pub fn set_trap64_hook(hook: Trap64Hook) {
    let _ = TRAP64_HOOK.set(hook);
}

impl Context {
    /// A 64-bit trap exception `code` at `ip` (see `Trap64Hook`). Out of line: only reached
    /// traps get here.
    #[cold]
    #[inline(never)]
    pub fn trap64(&mut self, code: u32, ip: u32) -> Option<u32> {
        let hook = TRAP64_HOOK.get().copied()?;
        self.cpu.fpu.to_plain();
        hook(self, code, ip)
    }
}

// ---- General protection faults (#GP; unaligned 16-byte SSE/FXSAVE access, reserved MXCSR bits).

/// `(ctx, ip, code)` -> where execution resumes after a general protection fault `#GP(code)` at
/// `ip`: the first handler the platform's delivery calls, with ctx's registers and stack as
/// that delivery left them. None when nothing delivers it: the caller then reports the fault and
/// panics.
///
/// #GP is a fault (Intel SDM vol. 3A 6.15, "Interrupt 13—General Protection Exception (#GP)"):
/// saved CS:EIP points to the faulting instruction, and architectural state is unchanged.
pub type GeneralProtectionHook = fn(&mut Context, u32, u32) -> Option<u32>;

static GP_HOOK: OnceLock<GeneralProtectionHook> = OnceLock::new();

/// Install the platform's delivery of general protection faults (once per process; later calls
/// are ignored).
pub fn set_general_protection_hook(hook: GeneralProtectionHook) {
    let _ = GP_HOOK.set(hook);
}

impl Context {
    /// A general protection fault `#GP(code)` at `ip` (see `GeneralProtectionHook`). Out of
    /// line: only faulting instructions get here.
    #[cold]
    #[inline(never)]
    pub fn general_protection(&mut self, ip: u32, code: u32) -> Option<u32> {
        let hook = GP_HOOK.get().copied()?;
        self.cpu.fpu.to_plain();
        hook(self, ip, code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_without_a_handler_completes() {
        let mut ctx = crate::test_context();
        assert_eq!(default_divide_error(&mut ctx, 0x1000, 0x1002, false), None);
    }

    #[test]
    #[should_panic(expected = "attempt to divide by zero at 0x1000")]
    fn zero_without_a_handler_panics() {
        let mut ctx = crate::test_context();
        default_divide_error(&mut ctx, 0x1000, 0x1002, true);
    }
}

/// A divide error's results with no handler (Context::divide_error returned None): the
/// quotient and remainder truncated to the operand size, zero-extended, as the translation
/// computes them. `size`: the operand's bytes; the dividend registers as they were at the
/// instruction (ax, dx:ax, edx:eax); `y`: the divisor, zero-extended. The interpreter's
/// (interp_isa.rs) and the IR's (tcir.rs tcir_divide_error), with or without feature `interp`.
pub(crate) fn divide_truncated(
    size: u32,
    signed: bool,
    (ax, dx_ax, edx_eax): (u16, u32, u64),
    y: u32,
) -> (u32, u32) {
    match (size, signed) {
        (1, false) => {
            let (q, m) = div8_truncated(ax, y as u8);
            (q as u32, m as u32)
        }
        (2, false) => {
            let (q, m) = div16_truncated(dx_ax, y as u16);
            (q as u32, m as u32)
        }
        (_, false) => div32_truncated(edx_eax, y),
        (1, true) => {
            let (q, m) = idiv8_truncated(ax as i16, y as i8);
            (q as u8 as u32, m as u8 as u32)
        }
        (2, true) => {
            let (q, m) = idiv16_truncated(dx_ax as i32, y as i16);
            (q as u16 as u32, m as u16 as u32)
        }
        (_, true) => {
            let (q, m) = idiv32_truncated(edx_eax as i64, y as i32);
            (q as u32, m as u32)
        }
    }
}

/// div and idiv's quotient `q` and remainder `m` to al and ah, ax and dx, or eax and edx.
pub(crate) fn set_quotient(r: &mut crate::Regs, size: u32, q: u32, m: u32) {
    match size {
        1 => {
            r.set_al(q as u8);
            r.set_ah(m as u8);
        }
        2 => {
            r.set_ax(q as u16);
            r.set_dx(m as u16);
        }
        _ => {
            r.eax = q;
            r.edx = m;
        }
    }
}
