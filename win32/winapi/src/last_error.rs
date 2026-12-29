//! The thread's last error (GetLastError's value), below every DLL: builtins of any DLL set it
//! through set_last_error (no Context at hand), and the dllexport wrapper's end (lib.rs ucsnap)
//! copies it to the TEB's LastErrorValue (flush_last_error), as on Windows code may read and
//! write it there directly. kernel32 re-exports these at their old paths (kernel32::misc).
//! deusex-web traces/crate-split-map.md step C1.
// provenance-default: wine-informed (moved from kernel32/misc.rs; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

thread_local! {
    static LAST_ERROR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// set_last_error since the last flush_last_error.
    static LAST_ERROR_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn set_last_error(code: u32) {
    LAST_ERROR.with(|e| e.set(code));
    LAST_ERROR_DIRTY.with(|d| d.set(true));
}

/// The address of the running thread's TEB LastErrorValue, None without a TEB: offset 0x68 of
/// the TEB gs points at in 64-bit code, 0x34 of the one at fs in 32-bit code (winternl.h).
fn teb_last_error(ctx: &Context) -> Option<u32> {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let gs = ctx.cpu64.regs.gs_base as u32;
        return (gs != 0).then(|| gs.wrapping_add(0x68));
    }
    let fs = ctx.cpu.regs.fs_base;
    (fs != 0).then(|| fs.wrapping_add(0x34))
}

/// Copy an error set_last_error set to the TEB (after every builtin: lib.rs ucsnap).
#[inline(always)]
pub fn flush_last_error(ctx: &mut Context) {
    if LAST_ERROR_DIRTY.with(|d| d.replace(false)) {
        if let Some(at) = teb_last_error(ctx) {
            let v = LAST_ERROR.with(|e| e.get());
            ctx.memory.write::<u32>(at, v);
        }
    }
}

/// This thread's last error (GetLastError).
pub fn last_error() -> u32 {
    LAST_ERROR.with(|e| e.get())
}

/// Put back the last error `code` saved before a builtin that must not change it (ntdll's Nt*
/// functions, which never set it, over kernel32 calls that do): nothing reaches the TEB.
pub fn restore_last_error(code: u32) {
    LAST_ERROR.with(|e| e.set(code));
    LAST_ERROR_DIRTY.with(|d| d.set(false));
}

/// GetLastError: the TEB's LastErrorValue once a pending set_last_error is flushed (code may have
/// written the TEB itself; the slot then follows it), or the slot on a thread without a TEB.
// Wine: dlls/ntdll/error.c RtlGetLastWin32Error (NtCurrentTeb()->LastErrorValue)
pub fn read_last_error(ctx: &mut Context) -> u32 {
    flush_last_error(ctx);
    match teb_last_error(ctx) {
        Some(at) => {
            let v = ctx.memory.read::<u32>(at);
            LAST_ERROR.with(|e| e.set(v));
            v
        }
        None => LAST_ERROR.with(|e| e.get()),
    }
}

#[cfg(test)]
mod tests {
    /// kernel32's old paths name the core's slot: a code set through one reads back through the other.
    #[test]
    fn kernel32_paths_share_the_slot() {
        crate::kernel32::set_last_error(0x1234);
        assert_eq!(super::last_error(), 0x1234);
        super::restore_last_error(7);
        assert_eq!(crate::kernel32::last_error(), 7);
    }
}
