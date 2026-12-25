//! Without the `interp` feature: no interpreter; dispatch panics on untranslated code. The
//! configuration functions exist and do nothing, so the platform layer needn't know.

use crate::{Context, FuncFn};

pub fn interp_enabled() -> bool {
    false
}

#[inline(always)]
pub fn accepts(_: &Context, _: u32) -> bool {
    false
}

#[inline(always)]
pub fn entry(_: &Context, _: u32) -> Option<FuncFn> {
    None
}

#[inline(always)]
pub(crate) fn force_active() -> bool {
    false
}

#[inline(always)]
pub(crate) fn forced(_: crate::CodeMap<FuncFn>, _: u32, _: crate::codemap::FuncEntry) -> bool {
    false
}

/// Code with blocks without an entry doesn't compile with such a runtime (interp.rs `dropped`).
#[inline(always)]
pub(crate) fn is_only_dropped_row(_: crate::codemap::FuncEntry) -> bool {
    false
}

/// Code with blocks without an entry doesn't compile with such a runtime (interp.rs `dropped`).
#[inline(always)]
pub(crate) fn is_dropped_row(_: crate::codemap::FuncEntry) -> bool {
    false
}

pub fn set_enabled(_: bool) {}
pub fn set_log(_: bool) {}
pub fn set_heap_code(_: bool) {}
pub fn add_code_range(_: u32, _: u32, _: bool) {}
pub fn remove_code_range(_: u32, _: u32) {}
pub fn set_force(_: Vec<u32>, _: Vec<(u32, u32)>, _: Option<(u64, u32)>) {}
pub fn set_force_suspended(_: bool) {}
pub type ReportFn = fn(u32, &'static str);
pub fn set_report(_: ReportFn) {}
pub fn keep_image(_: &crate::Memory, _: &crate::Mappings) {}
pub type EntryHookFn = fn(&mut Context, u32) -> Option<u32>;
pub fn set_entry_hook(_: EntryHookFn) {}
pub fn set_thread_exit_hook(_: fn()) {}
pub fn thread_exiting() {}

/// tc IR's trap helper (see interp.rs): without the interpreter, Rust mode's translation gap
/// at the trap, a failure naming it.
#[cfg(not(feature = "null_page_check"))]
pub(crate) fn step_at(ctx: &mut Context, pc: u32) -> crate::tcir::TrapGo {
    crate::tcir::TrapGo::Ret(translation_gap(ctx, pc, "a trap (tc IR)"))
}

/// tc's translation gap (see interp.rs): without the interpreter, a failure naming the
/// instruction tc couldn't translate.
#[cold]
#[inline(never)]
pub fn translation_gap(_: &mut Context, pc: u32, what: &'static str) -> u32 {
    crate::note_failure("translation-gap", pc);
    panic!(
        "translation gap at {pc:#x}: {what} (tc couldn't translate it; built without the \
         interpreter fallback, feature `interp`)"
    );
}

/// Entry for a function tc IR refused to lower (F1 / R4) when built without the `interp` feature:
/// panics with `translation_gap` only if reached at run time.
#[cold]
#[inline(never)]
pub fn refused(ctx: &mut Context, pc: u32) -> u32 {
    translation_gap(ctx, pc, "tc IR refused function")
}

/// Real-mode code (interp/real.rs) needs the interpreter.
pub trait RealHost {
    fn int(&mut self, ctx: &mut Context, n: u8) -> bool;
    /// interp/real.rs's RealHost::host_code, never called here.
    fn host_code(
        &mut self,
        _ctx: &mut Context,
        _cs: u16,
        _ip: u16,
    ) -> Option<Result<(u16, u16), String>> {
        None
    }
    /// interp/real.rs's RealHost::poll, never called here.
    fn poll(&mut self, _ctx: &mut Context, _ip: u16) {}
    /// interp/real.rs's RealHost::halt, never called here.
    fn halt(&mut self, _ctx: &mut Context, _ip: u16) -> bool {
        false
    }
}

pub fn run_real(
    _: &mut Context,
    cs: u16,
    ip: u16,
    _: (u16, u16),
    _: &mut dyn RealHost,
    _: u64,
) -> Result<u64, String> {
    Err(format!(
        "real-mode code at {cs:04x}:{ip:04x}: built without the interpreter (feature `interp`)"
    ))
}

pub fn run_real_miss(
    _: &mut Context,
    cs: u16,
    ip: u16,
    _: &dyn Fn(&Context, u16, u16) -> bool,
    _: &mut dyn RealHost,
    _: u64,
) -> Result<(u16, u16), String> {
    Err(format!(
        "real-mode code at {cs:04x}:{ip:04x}: built without the interpreter (feature `interp`)"
    ))
}
