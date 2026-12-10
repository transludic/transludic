//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

#[win32_derive::dllexport]
pub fn ChooseColorA(_ctx: &mut Context, _lpcc: u32) -> bool {
    false
}

// provenance-begin: wine-data/fact dlls/comdlg32/comdlg32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn GetSaveFileNameA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetSaveFileNameA", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetFileTitleA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetFileTitleA", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetOpenFileNameA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetOpenFileNameA", 0x0u32, a0)
}
// provenance-end

/// The last failing call's extended error (CommDlgExtendedError). Wine keeps it per thread
/// (a TLS slot); here it is one value for the process, which matters only if two threads
/// use the common dialogs at once.
static EXTENDED_ERROR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn set_extended_error(err: u32) {
    EXTENDED_ERROR.store(err, std::sync::atomic::Ordering::Relaxed);
}

/// CommDlgExtendedError: the last error a common dialog function set (0 if none did).
// provenance: wine-informed dlls/comdlg32/cdlg32.c CommDlgExtendedError
// Wine: dlls/comdlg32/cdlg32.c CommDlgExtendedError
#[win32_derive::dllexport]
pub fn CommDlgExtendedError(_ctx: &mut Context) -> u32 {
    EXTENDED_ERROR.load(std::sync::atomic::Ordering::Relaxed)
}

/// PrintDlgA with no printer installed:
/// - NULL: CDERR_INITIALIZATION; a size other than sizeof(PRINTDLGA) (66, packed):
///   CDERR_STRUCTSIZE.
/// - PD_RETURNDEFAULT: with hDevMode or hDevNames set, PDERR_RETDEFFAILURE; otherwise there is
///   no default printer, PDERR_NODEFAULTPRN.
/// - Otherwise the dialog, which Wine opens with an empty printer list. No dialog is shown
///   here (faked): FALSE with PDERR_NODEFAULTPRN, as PD_RETURNDEFAULT fails with no printer
///   (our choice, not an observed Windows or Wine result).
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgA
// Wine: dlls/comdlg32/printdlg.c PrintDlgA
#[win32_derive::dllexport]
pub fn PrintDlgA(ctx: &mut Context, lppd: u32) -> bool {
    const CDERR_STRUCTSIZE: u32 = 0x1;
    const CDERR_INITIALIZATION: u32 = 0x2;
    const PDERR_RETDEFFAILURE: u32 = 0x1003;
    const PDERR_NODEFAULTPRN: u32 = 0x1008;
    const PD_RETURNDEFAULT: u32 = 0x400;
    const SIZEOF_PRINTDLGA: u32 = 66;
    if lppd == 0 {
        set_extended_error(CDERR_INITIALIZATION);
        return false;
    }
    // lStructSize, hwndOwner, hDevMode, hDevNames, hDC, Flags.
    let Some(head) = crate::guest::bytes(&ctx.memory, lppd, 24) else {
        set_extended_error(CDERR_INITIALIZATION);
        return false;
    };
    let field = |i: usize| {
        head.get(i.saturating_mul(4)..i.saturating_mul(4).saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (size, dev_mode, dev_names, flags) = (field(0), field(2), field(3), field(5));
    if size != SIZEOF_PRINTDLGA {
        set_extended_error(CDERR_STRUCTSIZE);
        return false;
    }
    if flags & PD_RETURNDEFAULT != 0 {
        set_extended_error(if dev_mode != 0 || dev_names != 0 {
            PDERR_RETDEFFAILURE
        } else {
            PDERR_NODEFAULTPRN
        });
        return false;
    }
    crate::faked::faked!(
        kind: "refused",
        "comdlg32",
        "PrintDlgA: no print dialog (no printer installed): PDERR_NODEFAULTPRN"
    );
    set_extended_error(PDERR_NODEFAULTPRN);
    false
}

#[cfg(test)]
#[path = "comdlg32_print_tests.rs"]
mod print_tests;
