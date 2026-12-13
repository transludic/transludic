//! Divide errors (#DE) raised by translated code (tc math.rs) and the interpreter: the platform
//! layer delivers them to the program (a flat DOS program's DPMI 0203h exception handler, issue
//! 1528), through a hook set at startup.
//!
//! #DE is a fault (Intel SDM vol. 3A 6.15, "Interrupt 0—Divide Error Exception (#DE)": the
//! saved CS:EIP point to the instruction that generated the exception, and no register has
//! changed). The hook gets that address, the next instruction's (so translated code can carry
//! on in place when the handler resumes there), and whether the divisor was zero (the other
//! case being a quotient too large for its register).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use crate::Context;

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
        let hook = HOOK.get().copied().unwrap_or(default_divide_error);
        hook(self, ip, next, zero)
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
