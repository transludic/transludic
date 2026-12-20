//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

/// CDERR_STRUCTSIZE.
const CDERR_STRUCTSIZE: u32 = 1;
/// OPENFILENAME_SIZE_VERSION_400A and sizeof(OPENFILENAMEA): the sizes the dialogs take.
const OFN_SIZE_400: u32 = 76;
const OFN_SIZE: u32 = 88;

/// Each thread's CommDlgExtendedError (Wine keeps it in a TLS slot).
static EXTENDED_ERROR: std::sync::Mutex<Option<crate::fxhash::FxHashMap<u32, u32>>> =
    std::sync::Mutex::new(None);

// provenance: wine-informed dlls/comdlg32/cdlg32.c COMDLG32_SetCommDlgExtendedError
// Wine: dlls/comdlg32/cdlg32.c COMDLG32_SetCommDlgExtendedError
fn set_extended_error(ctx: &Context, err: u32) {
    let mut guard = EXTENDED_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(Default::default)
        .insert(ctx.thread_id, err);
}

/// The calling thread's last common dialog error, 0 before any.
// provenance: wine-informed dlls/comdlg32/cdlg32.c CommDlgExtendedError
// Wine: dlls/comdlg32/cdlg32.c CommDlgExtendedError
#[win32_derive::dllexport]
pub fn CommDlgExtendedError(ctx: &mut Context) -> u32 {
    let guard = EXTENDED_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .and_then(|m| m.get(&ctx.thread_id).copied())
        .unwrap_or(0)
}

/// GetOpenFileNameA/GetSaveFileNameA: an OPENFILENAME of neither size Wine takes is
/// CDERR_STRUCTSIZE (no dialog); a good one would show the dialog, which isn't done here: FALSE
/// as if cancelled (CommDlgExtendedError 0), through faked!.
// provenance: wine-informed dlls/comdlg32/filedlg.c GetOpenFileNameA, GetSaveFileNameA, valid_struct_size
// Wine: dlls/comdlg32/filedlg.c GetOpenFileNameA, GetSaveFileNameA (valid_struct_size)
fn file_dialog(ctx: &mut Context, ofn: u32, what: &str) -> bool {
    let size = if ofn == 0 {
        0
    } else {
        ctx.memory.read::<u32>(ofn)
    };
    if size != OFN_SIZE_400 && size != OFN_SIZE {
        set_extended_error(ctx, CDERR_STRUCTSIZE);
        return false;
    }
    crate::faked::hit_dyn(
        "faked",
        "comdlg32",
        &format!("{what}: no dialog is shown; FALSE as if the user cancelled"),
    );
    set_extended_error(ctx, 0);
    false
}

// provenance: wine-informed dlls/comdlg32/filedlg.c GetOpenFileNameA
// Wine: dlls/comdlg32/filedlg.c GetOpenFileNameA (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn GetOpenFileNameA(ctx: &mut Context, lpofn: u32) -> bool {
    file_dialog(ctx, lpofn, "GetOpenFileNameA")
}

// provenance: wine-informed dlls/comdlg32/filedlg.c GetSaveFileNameA
// Wine: dlls/comdlg32/filedlg.c GetSaveFileNameA (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn GetSaveFileNameA(ctx: &mut Context, lpofn: u32) -> bool {
    file_dialog(ctx, lpofn, "GetSaveFileNameA")
}

/// ChooseColorA: no dialog is shown: FALSE as if the user cancelled (CommDlgExtendedError 0),
/// registered through faked! (issue 1126: it was silent).
// provenance: wine-informed dlls/comdlg32/colordlg.c ChooseColorA
// Wine: dlls/comdlg32/colordlg.c ChooseColorA (shows the dialog; FALSE when cancelled)
#[win32_derive::dllexport]
pub fn ChooseColorA(ctx: &mut Context, _lpcc: u32) -> bool {
    crate::faked::faked!(
        "comdlg32",
        "ChooseColorA: no dialog is shown; FALSE as if the user cancelled"
    );
    set_extended_error(ctx, 0);
    false
}

// provenance-begin: wine-data/fact dlls/comdlg32/comdlg32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

// Wine: dlls/comdlg32/filedlg.c GetFileTitleA (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn GetFileTitleA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!GetFileTitleA", 0xffffffffu32, a0, a1, a2)
}

// Wine: dlls/comdlg32/printdlg.c PrintDlgA (print_dlg_a below)
#[win32_derive::dllexport]
pub fn PrintDlgA(ctx: &mut Context, lppd: u32) -> bool {
    print_dlg_a(ctx, lppd)
}
// provenance-end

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
fn print_dlg_a(ctx: &mut Context, lppd: u32) -> bool {
    const CDERR_INITIALIZATION: u32 = 0x2;
    const PDERR_RETDEFFAILURE: u32 = 0x1003;
    const PDERR_NODEFAULTPRN: u32 = 0x1008;
    const PD_RETURNDEFAULT: u32 = 0x400;
    const SIZEOF_PRINTDLGA: u32 = 66;
    if lppd == 0 {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    }
    // lStructSize, hwndOwner, hDevMode, hDevNames, hDC, Flags.
    let Some(head) = crate::guest::bytes(&ctx.memory, lppd, 24) else {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    };
    let field = |i: usize| {
        head.get(i.saturating_mul(4)..i.saturating_mul(4).saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (size, dev_mode, dev_names, flags) = (field(0), field(2), field(3), field(5));
    if size != SIZEOF_PRINTDLGA {
        set_extended_error(ctx, CDERR_STRUCTSIZE);
        return false;
    }
    if flags & PD_RETURNDEFAULT != 0 {
        set_extended_error(
            ctx,
            if dev_mode != 0 || dev_names != 0 {
                PDERR_RETDEFFAILURE
            } else {
                PDERR_NODEFAULTPRN
            },
        );
        return false;
    }
    crate::faked::faked!(
        kind: "refused",
        "comdlg32",
        "PrintDlgA: no print dialog (no printer installed): PDERR_NODEFAULTPRN"
    );
    set_extended_error(ctx, PDERR_NODEFAULTPRN);
    false
}

#[cfg(test)]
#[path = "comdlg32_print_tests.rs"]
mod print_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// tools/wineprobe/tlj_misc1.wine.txt: "CommDlgExtendedError first: 0", then sizes 0, 77
    /// and sizeof + 4 are FALSE with CDERR_STRUCTSIZE (0x1), the error kept ("again: 0x1").
    #[test]
    fn file_dialogs_struct_size() {
        let mut ctx = crate::test_util::context();
        ctx.thread_id = 0x777;
        assert_eq!(CommDlgExtendedError(&mut ctx), 0);
        let ofn = 0x2000;
        for size in [0u32, 77, OFN_SIZE + 4] {
            ctx.memory.write::<u32>(ofn, size);
            assert!(!GetOpenFileNameA(&mut ctx, ofn));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
            assert!(!GetSaveFileNameA(&mut ctx, ofn));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
        }
        assert!(!ChooseColorA(&mut ctx, 0x2100));
        assert_eq!(CommDlgExtendedError(&mut ctx), 0);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "comdlg32"
                    && what.starts_with("ChooseColorA: no dialog"))
        );
        // A good size: cancelled (faked), the error 0 as after a cancel.
        ctx.memory.write::<u32>(ofn, OFN_SIZE);
        assert!(!GetOpenFileNameA(&mut ctx, ofn));
        assert_eq!(CommDlgExtendedError(&mut ctx), 0);
    }
}
