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

#[win32_derive::dllexport]
pub fn PrintDlgA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("comdlg32!PrintDlgA", 0x0u32, a0)
}
// provenance-end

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
