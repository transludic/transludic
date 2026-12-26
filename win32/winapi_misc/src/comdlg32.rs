// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// GetFileTitleW follows Wine's dlls/comdlg32/filedlg.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/comdlg32/filedlg.c:
//   Copyright 1999 Francois Boisvert
//   Copyright 1999, 2000 Juergen Schmied
// Wine 12.0-rc1 dlls/comdlg32/finddlg.c:
//   Copyright 1998,1999 Bertho A. Stultiens
// Wine 12.0-rc1 dlls/comdlg32/printdlg.c:
//   Copyright 1994 Martin Ayotte
//   Copyright 1996 Albrecht Kleine
//   Copyright 1999 Klaas van Gend
//   Copyright 2000 Huw D M Davies
//   Copyright 2010 Vitaly Perov
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Common dialogs: none are shown, as if the user cancelled.

use runtime::Context;

/// CDERR_STRUCTSIZE.
const CDERR_STRUCTSIZE: u32 = 1;
/// CDERR_INITIALIZATION.
const CDERR_INITIALIZATION: u32 = 2;
/// CDERR_NOHINSTANCE.
const CDERR_NOHINSTANCE: u32 = 4;
/// CDERR_NOHOOK.
const CDERR_NOHOOK: u32 = 0x000B;
/// CDERR_DIALOGFAILURE.
const CDERR_DIALOGFAILURE: u32 = 0xFFFF;
/// FRERR_BUFFERLENGTHZERO.
const FRERR_BUFFERLENGTHZERO: u32 = 0x4001;
/// PDERR_RETDEFFAILURE / PDERR_NODEFAULTPRN.
const PDERR_RETDEFFAILURE: u32 = 0x1003;
const PDERR_NODEFAULTPRN: u32 = 0x1008;
const PD_RETURNDEFAULT: u32 = 0x400;
const PD_NOPAGENUMS: u32 = 0x8;
const FR_ENABLEHOOK: u32 = 0x0000_0100;
const FR_ENABLETEMPLATEHANDLE: u32 = 0x0000_2000;
const PSD_RETURNDEFAULT: u32 = 0x0000_0400;
const PSD_ENABLEPAGEPAINTHOOK: u32 = 0x0004_0000;
/// OPENFILENAME_SIZE_VERSION_400A/W and sizeof(OPENFILENAMEA/W): the sizes the dialogs take.
const OFN_SIZE_400: u32 = 76;
const OFN_SIZE: u32 = 88;
const SIZEOF_CHOOSECOLOR: u32 = 36;
const SIZEOF_CHOOSEFONT: u32 = 60;
const SIZEOF_FINDREPLACE: u32 = 40;
const SIZEOF_PAGESETUPDLG: u32 = 84;
const SIZEOF_PRINTDLG: u32 = 66;
const SIZEOF_PRINTDLGEX: u32 = 84;
const E_POINTER: u32 = 0x8000_4003;
const E_FAIL: u32 = 0x8000_4005;
const E_HANDLE: u32 = 0x8007_0006;
const E_INVALIDARG: u32 = 0x8007_0057;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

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

// provenance: wine-informed dlls/comdlg32/filedlg.c GetOpenFileNameW
// Wine: dlls/comdlg32/filedlg.c GetOpenFileNameW (valid_struct_size; FALSE as if cancelled)
#[win32_derive::dllexport]
pub fn GetOpenFileNameW(ctx: &mut Context, lpofn: u32) -> bool {
    file_dialog(ctx, lpofn, "GetOpenFileNameW")
}

// provenance: wine-informed dlls/comdlg32/filedlg.c GetSaveFileNameA
// Wine: dlls/comdlg32/filedlg.c GetSaveFileNameA (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn GetSaveFileNameA(ctx: &mut Context, lpofn: u32) -> bool {
    file_dialog(ctx, lpofn, "GetSaveFileNameA")
}

// provenance: wine-informed dlls/comdlg32/filedlg.c GetSaveFileNameW
// Wine: dlls/comdlg32/filedlg.c GetSaveFileNameW (valid_struct_size; FALSE as if cancelled)
#[win32_derive::dllexport]
pub fn GetSaveFileNameW(ctx: &mut Context, lpofn: u32) -> bool {
    file_dialog(ctx, lpofn, "GetSaveFileNameW")
}

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    crate::guest::user_bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn read_a_str(ctx: &Context, ptr: u32) -> Option<Vec<u8>> {
    if ptr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let b = *crate::guest::user_bytes(&ctx.memory, at, 1)?.first()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
        at = at.checked_add(1)?;
    }
}

fn read_w_str(ctx: &Context, ptr: u32) -> Option<Vec<u16>> {
    if ptr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::user_bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(out);
        }
        out.push(u);
        at = at.checked_add(2)?;
    }
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    bytes
        .get(off..off.saturating_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

fn read_u16_le(bytes: &[u8], off: usize) -> u16 {
    bytes
        .get(off..off.saturating_add(2))
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_le_bytes)
}

/// Shared struct-size validation + cancelled dialog return for modal common dialogs.
fn modal_dialog_cancel(ctx: &mut Context, ptr: u32, expected_size: u32, what: &str) -> bool {
    if ptr == 0 {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    }
    if read_u32(ctx, ptr).unwrap_or(0) != expected_size {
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

/// Shared parameter validation for `FindTextA/W` and `ReplaceTextA/W` matching Wine
/// `dlls/comdlg32/finddlg.c:302-355` (`COMDLG32_FR_CheckPartial`).
// provenance: wine-port dlls/comdlg32/finddlg.c COMDLG32_FR_CheckPartial (LGPL-2.1-or-later)
fn find_replace_dialog(ctx: &mut Context, lpfr: u32, is_replace: bool, what: &str) -> u32 {
    if lpfr == 0 {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return 0;
    }
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lpfr, SIZEOF_FINDREPLACE as usize)
    else {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return 0;
    };
    let size = read_u32_le(bytes, 0);
    let hwnd_owner = read_u32_le(bytes, 4);
    let h_instance = read_u32_le(bytes, 8);
    let flags = read_u32_le(bytes, 12);
    let find_what = read_u32_le(bytes, 16);
    let replace_with = read_u32_le(bytes, 20);
    let find_what_len = read_u16_le(bytes, 24);
    let lpfn_hook = read_u32_le(bytes, 32);

    if size != SIZEOF_FINDREPLACE {
        set_extended_error(ctx, CDERR_STRUCTSIZE);
        return 0;
    }
    if hwnd_owner == 0 || !crate::user32::IsWindow(ctx, crate::user32::HWND::from_raw(hwnd_owner)) {
        set_extended_error(ctx, CDERR_DIALOGFAILURE);
        return 0;
    }
    if find_what_len < 1 || find_what == 0 || (is_replace && replace_with == 0) {
        set_extended_error(ctx, FRERR_BUFFERLENGTHZERO);
        return 0;
    }
    if (flags & FR_ENABLEHOOK) != 0 && lpfn_hook == 0 {
        set_extended_error(ctx, CDERR_NOHOOK);
        return 0;
    }
    if (flags & FR_ENABLETEMPLATEHANDLE) != 0 && h_instance == 0 {
        set_extended_error(ctx, CDERR_NOHINSTANCE);
        return 0;
    }
    crate::faked::hit_dyn(
        "faked",
        "comdlg32",
        &format!("{what}: no modeless find/replace dialog is shown; NULL HWND returned"),
    );
    set_extended_error(ctx, 0);
    0
}

/// Shared validation for `PageSetupDlgA/W` matching Wine `dlls/comdlg32/printdlg.c:3853-3905`.
// provenance: wine-port dlls/comdlg32/printdlg.c pagesetup_common (LGPL-2.1-or-later)
fn page_setup_dlg_common(ctx: &mut Context, lppsd: u32, what: &str) -> bool {
    if lppsd == 0 {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    }
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lppsd, SIZEOF_PAGESETUPDLG as usize)
    else {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    };
    let size = read_u32_le(bytes, 0);
    let dev_mode = read_u32_le(bytes, 8);
    let dev_names = read_u32_le(bytes, 12);
    let flags = read_u32_le(bytes, 16);
    let page_paint_hook = read_u32_le(bytes, 72);

    if size != SIZEOF_PAGESETUPDLG {
        set_extended_error(ctx, CDERR_STRUCTSIZE);
        return false;
    }
    if (flags & PSD_ENABLEPAGEPAINTHOOK) != 0 && page_paint_hook == 0 {
        set_extended_error(ctx, CDERR_NOHOOK);
        return false;
    }
    if dev_mode == 0 || dev_names == 0 || (flags & PSD_RETURNDEFAULT) != 0 {
        crate::faked::hit_dyn(
            "faked",
            "comdlg32",
            &format!("{what}: no default printer installed (PDERR_NODEFAULTPRN)"),
        );
        set_extended_error(ctx, PDERR_NODEFAULTPRN);
        return false;
    }
    crate::faked::hit_dyn(
        "faked",
        "comdlg32",
        &format!("{what}: no page setup dialog is shown; FALSE as if the user cancelled"),
    );
    set_extended_error(ctx, 0);
    false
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

/// ChooseColorW: wide color picker dialog; validates struct size per Microsoft Docs
/// `CommDlgExtendedError` (`CDERR_STRUCTSIZE`/`CDERR_INITIALIZATION`), else FALSE as if cancelled.
// provenance: wine-informed dlls/comdlg32/colordlg.c ChooseColorW
// Wine: dlls/comdlg32/colordlg.c ChooseColorW (shows the dialog; FALSE when cancelled;
// lStructSize validation per Microsoft Docs CommDlgExtendedError)
#[win32_derive::dllexport]
pub fn ChooseColorW(ctx: &mut Context, lpcc: u32) -> bool {
    modal_dialog_cancel(ctx, lpcc, SIZEOF_CHOOSECOLOR, "ChooseColorW")
}

/// ChooseFontA: validates `CHOOSEFONTA.lStructSize` per Microsoft Docs `CommDlgExtendedError`,
/// else FALSE as if cancelled.
// provenance: wine-informed dlls/comdlg32/fontdlg.c ChooseFontA
// Wine: dlls/comdlg32/fontdlg.c ChooseFontA (shows the dialog; FALSE when cancelled;
// lStructSize validation per Microsoft Docs CommDlgExtendedError)
#[win32_derive::dllexport]
pub fn ChooseFontA(ctx: &mut Context, lpcf: u32) -> bool {
    modal_dialog_cancel(ctx, lpcf, SIZEOF_CHOOSEFONT, "ChooseFontA")
}

/// ChooseFontW: validates `CHOOSEFONTW.lStructSize` per Microsoft Docs `CommDlgExtendedError`,
/// else FALSE as if cancelled.
// provenance: wine-informed dlls/comdlg32/fontdlg.c ChooseFontW
// Wine: dlls/comdlg32/fontdlg.c ChooseFontW (shows the dialog; FALSE when cancelled;
// lStructSize validation per Microsoft Docs CommDlgExtendedError)
#[win32_derive::dllexport]
pub fn ChooseFontW(ctx: &mut Context, lpcf: u32) -> bool {
    modal_dialog_cancel(ctx, lpcf, SIZEOF_CHOOSEFONT, "ChooseFontW")
}

/// FindTextA: validates `FINDREPLACEA` per Wine `COMDLG32_FR_CheckPartial`, else returns NULL.
// provenance: wine-informed dlls/comdlg32/finddlg.c FindTextA
// Wine: dlls/comdlg32/finddlg.c:302-355 COMDLG32_FR_CheckPartial (NULL -> CDERR_INITIALIZATION;
// bad lStructSize -> CDERR_STRUCTSIZE; invalid hwndOwner -> CDERR_DIALOGFAILURE; empty/NULL
// find buffer -> FRERR_BUFFERLENGTHZERO; missing hook/hInstance -> CDERR_NOHOOK/CDERR_NOHINSTANCE)
#[win32_derive::dllexport]
pub fn FindTextA(ctx: &mut Context, lpfr: u32) -> u32 {
    find_replace_dialog(ctx, lpfr, false, "FindTextA")
}

/// FindTextW: validates `FINDREPLACEW` per Wine `COMDLG32_FR_CheckPartial`, else returns NULL.
// provenance: wine-informed dlls/comdlg32/finddlg.c FindTextW
// Wine: dlls/comdlg32/finddlg.c:302-355 COMDLG32_FR_CheckPartial
#[win32_derive::dllexport]
pub fn FindTextW(ctx: &mut Context, lpfr: u32) -> u32 {
    find_replace_dialog(ctx, lpfr, false, "FindTextW")
}

/// ReplaceTextA: validates `FINDREPLACEA` per Wine `COMDLG32_FR_CheckPartial`, else returns NULL.
// provenance: wine-informed dlls/comdlg32/finddlg.c ReplaceTextA
// Wine: dlls/comdlg32/finddlg.c:302-355 COMDLG32_FR_CheckPartial (also requires lpstrReplaceWith)
#[win32_derive::dllexport]
pub fn ReplaceTextA(ctx: &mut Context, lpfr: u32) -> u32 {
    find_replace_dialog(ctx, lpfr, true, "ReplaceTextA")
}

/// ReplaceTextW: validates `FINDREPLACEW` per Wine `COMDLG32_FR_CheckPartial`, else returns NULL.
// provenance: wine-informed dlls/comdlg32/finddlg.c ReplaceTextW
// Wine: dlls/comdlg32/finddlg.c:302-355 COMDLG32_FR_CheckPartial (also requires lpstrReplaceWith)
#[win32_derive::dllexport]
pub fn ReplaceTextW(ctx: &mut Context, lpfr: u32) -> u32 {
    find_replace_dialog(ctx, lpfr, true, "ReplaceTextW")
}

/// PageSetupDlgA: validates `PAGESETUPDLGA` and fails with `PDERR_NODEFAULTPRN` when no default
/// printer is configured.
// provenance: wine-informed dlls/comdlg32/printdlg.c PageSetupDlgA
// Wine: dlls/comdlg32/printdlg.c:3853-3905 pagesetup_common (NULL -> CDERR_INITIALIZATION;
// bad lStructSize -> CDERR_STRUCTSIZE; missing page paint hook -> CDERR_NOHOOK; no default
// printer -> PDERR_NODEFAULTPRN)
#[win32_derive::dllexport]
pub fn PageSetupDlgA(ctx: &mut Context, lppsd: u32) -> bool {
    page_setup_dlg_common(ctx, lppsd, "PageSetupDlgA")
}

/// PageSetupDlgW: validates `PAGESETUPDLGW` and fails with `PDERR_NODEFAULTPRN` when no default
/// printer is configured.
// provenance: wine-informed dlls/comdlg32/printdlg.c PageSetupDlgW
// Wine: dlls/comdlg32/printdlg.c:3853-3905 pagesetup_common
#[win32_derive::dllexport]
pub fn PageSetupDlgW(ctx: &mut Context, lppsd: u32) -> bool {
    page_setup_dlg_common(ctx, lppsd, "PageSetupDlgW")
}

/// Extract the file title from a UTF-16 path according to `GetFileTitleW` rules.
// provenance: wine-port dlls/comdlg32/filedlg.c GetFileTitleW (LGPL-2.1-or-later)
fn extract_file_title(units: &[u16]) -> Option<&[u16]> {
    if units.is_empty() {
        return None;
    }
    if units
        .iter()
        .any(|&c| c == b'*' as u16 || c == b'[' as u16 || c == b']' as u16)
    {
        return None;
    }
    let last = *units.last()?;
    if last == b'/' as u16 || last == b'\\' as u16 || last == b':' as u16 {
        return None;
    }
    let start = units
        .iter()
        .rposition(|&c| c == b'/' as u16 || c == b'\\' as u16 || c == b':' as u16)
        .map_or(0, |p| p.saturating_add(1));
    units.get(start..)
}

/// GetFileTitleW: extracts the display filename from `lpszFile` into `Buf`. Returns 0 on success,
/// the required buffer length in WCHARs (including NUL) if `cchSize` is too small, or -1 on error.
// provenance: wine-port dlls/comdlg32/filedlg.c GetFileTitleW (LGPL-2.1-or-later)
// Wine: dlls/comdlg32/filedlg.c GetFileTitleW
#[win32_derive::dllexport]
pub fn GetFileTitleW(ctx: &mut Context, lpszFile: u32, Buf: u32, cchSize: u32) -> i16 {
    let cap = (cchSize & 0xffff) as usize;
    if lpszFile == 0 || Buf == 0 {
        return -1;
    }
    let Some(units) = read_w_str(ctx, lpszFile) else {
        return -1;
    };
    let Some(title) = extract_file_title(&units) else {
        return -1;
    };
    let needed = title.len().saturating_add(1);
    if cap < needed {
        return i16::try_from(needed).unwrap_or(i16::MAX);
    }
    let out: Vec<u8> = title
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    if !crate::guest::write_user(&mut ctx.memory, Buf, &out) {
        return -1;
    }
    0
}

/// GetFileTitleA: ANSI counterpart of `GetFileTitleW`.
// provenance: wine-port dlls/comdlg32/filedlg.c GetFileTitleA GetFileTitleW (LGPL-2.1-or-later)
// Wine: dlls/comdlg32/filedlg.c GetFileTitleA
#[win32_derive::dllexport]
pub fn GetFileTitleA(ctx: &mut Context, lpszFile: u32, Buf: u32, cchSize: u32) -> i16 {
    let cap = (cchSize & 0xffff) as usize;
    if lpszFile == 0 || Buf == 0 {
        return -1;
    }
    let Some(bytes) = read_a_str(ctx, lpszFile) else {
        return -1;
    };
    let units: Vec<u16> = bytes
        .iter()
        .map(|&b| crate::kernel32::cp1252_to_unicode(b))
        .collect();
    let Some(title) = extract_file_title(&units) else {
        return -1;
    };
    let needed = title.len().saturating_add(1);
    if cap < needed {
        return i16::try_from(needed).unwrap_or(i16::MAX);
    }
    let mut out: Vec<u8> = title
        .iter()
        .map(|&u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, Buf, &out) {
        return -1;
    }
    0
}

/// PrintDlgA: validates `PRINTDLGA` and fails with `PDERR_NODEFAULTPRN` (no printers installed).
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgA
// Wine: dlls/comdlg32/printdlg.c PrintDlgA
#[win32_derive::dllexport]
pub fn PrintDlgA(ctx: &mut Context, lppd: u32) -> bool {
    print_dlg_common(ctx, lppd, "PrintDlgA")
}

/// PrintDlgW: wide counterpart of `PrintDlgA` (`PRINTDLGW` has the same 66-byte 32-bit layout).
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgW
// Wine: dlls/comdlg32/printdlg.c PrintDlgW
#[win32_derive::dllexport]
pub fn PrintDlgW(ctx: &mut Context, lppd: u32) -> bool {
    print_dlg_common(ctx, lppd, "PrintDlgW")
}

/// PrintDlgA/W with no printer installed:
/// - NULL: CDERR_INITIALIZATION; a size other than sizeof(PRINTDLGA/W) (66, packed):
///   CDERR_STRUCTSIZE.
/// - PD_RETURNDEFAULT: with hDevMode or hDevNames set, PDERR_RETDEFFAILURE; otherwise there is
///   no default printer, PDERR_NODEFAULTPRN.
/// - Otherwise the dialog, which Wine opens with an empty printer list. No dialog is shown
///   here (faked): FALSE with PDERR_NODEFAULTPRN.
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgA
// Wine: dlls/comdlg32/printdlg.c PrintDlgA
fn print_dlg_common(ctx: &mut Context, lppd: u32, what: &str) -> bool {
    if lppd == 0 {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    }
    // lStructSize, hwndOwner, hDevMode, hDevNames, hDC, Flags.
    let Some(head) = crate::guest::user_bytes(&ctx.memory, lppd, 24) else {
        set_extended_error(ctx, CDERR_INITIALIZATION);
        return false;
    };
    let field = |i: usize| {
        head.get(i.saturating_mul(4)..i.saturating_mul(4).saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (size, dev_mode, dev_names, flags) = (field(0), field(2), field(3), field(5));
    if size != SIZEOF_PRINTDLG {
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
    crate::faked::hit_dyn(
        "refused",
        "comdlg32",
        &format!("{what}: no print dialog (no printer installed): PDERR_NODEFAULTPRN"),
    );
    set_extended_error(ctx, PDERR_NODEFAULTPRN);
    false
}

/// PrintDlgExA/W shared validation and no-printer failure.
// provenance: wine-port dlls/comdlg32/printdlg.c PrintDlgExA (LGPL-2.1-or-later)
fn print_dlg_ex_common(ctx: &mut Context, lppd: u32, what: &str) -> u32 {
    if lppd == 0 {
        return E_INVALIDARG;
    }
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lppd, SIZEOF_PRINTDLGEX as usize)
    else {
        return E_INVALIDARG;
    };
    let field = |i: usize| {
        bytes
            .get(i.saturating_mul(4)..i.saturating_mul(4).saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let size = field(0);
    let hwnd = field(1);
    let dev_mode = field(2);
    let dev_names = field(3);
    let flags = field(5);
    let max_ranges = field(9);
    let page_ranges = field(10);
    if size != SIZEOF_PRINTDLGEX {
        return E_INVALIDARG;
    }
    if hwnd == 0 {
        return E_HANDLE;
    }
    if (flags & PD_NOPAGENUMS) == 0 && (max_ranges == 0 || page_ranges == 0) {
        return E_INVALIDARG;
    }
    if (flags & PD_RETURNDEFAULT) != 0 {
        if dev_mode != 0 || dev_names != 0 {
            set_extended_error(ctx, PDERR_RETDEFFAILURE);
            return E_INVALIDARG;
        }
        set_extended_error(ctx, PDERR_NODEFAULTPRN);
        return E_FAIL;
    }
    crate::faked::hit_dyn(
        "refused",
        "comdlg32",
        &format!("{what}: no print dialog (no printer installed): E_FAIL"),
    );
    set_extended_error(ctx, PDERR_NODEFAULTPRN);
    E_FAIL
}

/// PrintDlgExA: validates `PRINTDLGEXA`, then fails with `E_FAIL` (`PDERR_NODEFAULTPRN`).
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgExA
// Wine: dlls/comdlg32/printdlg.c PrintDlgExA
#[win32_derive::dllexport]
pub fn PrintDlgExA(ctx: &mut Context, lppd: u32) -> u32 {
    print_dlg_ex_common(ctx, lppd, "PrintDlgExA")
}

/// PrintDlgExW: validates `PRINTDLGEXW`, then fails with `E_FAIL` (`PDERR_NODEFAULTPRN`).
// provenance: wine-informed dlls/comdlg32/printdlg.c PrintDlgExW
// Wine: dlls/comdlg32/printdlg.c PrintDlgExW
#[win32_derive::dllexport]
pub fn PrintDlgExW(ctx: &mut Context, lppd: u32) -> u32 {
    print_dlg_ex_common(ctx, lppd, "PrintDlgExW")
}

/// DllGetClassObject: comdlg32 exposes no COM class factories here.
// provenance: wine-informed dlls/comdlg32/cdlg32.c DllGetClassObject
// Wine: dlls/comdlg32/cdlg32.c DllGetClassObject
#[win32_derive::dllexport]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    let _ = (rclsid, riid);
    if ppv == 0 {
        return E_POINTER;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes());
    crate::faked::faked!(
        "comdlg32",
        "DllGetClassObject: CLASS_E_CLASSNOTAVAILABLE (no common-dialog class objects)"
    );
    CLASS_E_CLASSNOTAVAILABLE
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

    #[test]
    fn wide_and_extra_common_dialogs() {
        let mut ctx = crate::test_util::context();
        ctx.thread_id = 0x778;
        let buf = 0x2000;

        // GetOpenFileNameW / GetSaveFileNameW
        ctx.memory.write::<u32>(buf, 12);
        assert!(!GetOpenFileNameW(&mut ctx, buf));
        assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
        ctx.memory.write::<u32>(buf, OFN_SIZE);
        assert!(!GetSaveFileNameW(&mut ctx, buf));
        assert_eq!(CommDlgExtendedError(&mut ctx), 0);

        // ChooseColorW, ChooseFontA/W
        let cases: [(u32, fn(&mut Context, u32) -> bool); 3] = [
            (SIZEOF_CHOOSECOLOR, ChooseColorW),
            (SIZEOF_CHOOSEFONT, ChooseFontA),
            (SIZEOF_CHOOSEFONT, ChooseFontW),
        ];
        for (size, call) in cases {
            assert!(!call(&mut ctx, 0));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_INITIALIZATION);
            ctx.memory.write::<u32>(buf, size - 4);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
            ctx.memory.write::<u32>(buf, size);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), 0);
        }

        // N19: PageSetupDlgA/W (Wine printdlg.c:3853-3905): no default printer -> PDERR_NODEFAULTPRN
        // (including PSD_RETURNDEFAULT), missing paint hook -> CDERR_NOHOOK.
        for call in [PageSetupDlgA, PageSetupDlgW] {
            assert!(!call(&mut ctx, 0));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_INITIALIZATION);
            crate::guest::write_bytes(&mut ctx.memory, buf, &[0u8; 84]);
            ctx.memory.write::<u32>(buf, SIZEOF_PAGESETUPDLG - 4);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);
            ctx.memory.write::<u32>(buf, SIZEOF_PAGESETUPDLG);
            ctx.memory.write::<u32>(buf + 16, PSD_ENABLEPAGEPAINTHOOK);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_NOHOOK);
            ctx.memory.write::<u32>(buf + 16, 0);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), PDERR_NODEFAULTPRN);
            ctx.memory.write::<u32>(buf + 16, PSD_RETURNDEFAULT);
            assert!(!call(&mut ctx, buf));
            assert_eq!(CommDlgExtendedError(&mut ctx), PDERR_NODEFAULTPRN);
        }

        // N19: FindTextA/W, ReplaceTextA/W matching Wine dlls/comdlg32/tests/finddlg.c:88-140.
        let owner = crate::user32::GetDesktopWindow(&mut ctx).to_raw();
        assert_ne!(owner, 0);
        for (idx, call) in [FindTextA, FindTextW, ReplaceTextA, ReplaceTextW]
            .into_iter()
            .enumerate()
        {
            let is_replace = idx >= 2;
            assert_eq!(call(&mut ctx, 0), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_INITIALIZATION);

            crate::guest::write_bytes(&mut ctx.memory, buf, &[0u8; 40]);
            ctx.memory.write::<u32>(buf, 16);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_STRUCTSIZE);

            // Missing owner window -> CDERR_DIALOGFAILURE (0xFFFF)
            ctx.memory.write::<u32>(buf, SIZEOF_FINDREPLACE);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_DIALOGFAILURE);

            // Valid owner, wFindWhatLen == 0 -> FRERR_BUFFERLENGTHZERO (0x4001)
            ctx.memory.write::<u32>(buf + 4, owner);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), FRERR_BUFFERLENGTHZERO);

            // wFindWhatLen > 0, lpstrFindWhat == NULL -> FRERR_BUFFERLENGTHZERO
            ctx.memory.write::<u16>(buf + 24, 32);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), FRERR_BUFFERLENGTHZERO);

            // lpstrFindWhat set, lpstrReplaceWith == NULL: fails only for ReplaceText*
            ctx.memory.write::<u32>(buf + 16, 0x2800);
            if is_replace {
                assert_eq!(call(&mut ctx, buf), 0);
                assert_eq!(CommDlgExtendedError(&mut ctx), FRERR_BUFFERLENGTHZERO);
                ctx.memory.write::<u32>(buf + 20, 0x2900);
            }

            // FR_ENABLEHOOK without lpfnHook -> CDERR_NOHOOK (0x000B)
            ctx.memory.write::<u32>(buf + 12, FR_ENABLEHOOK);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_NOHOOK);

            // FR_ENABLETEMPLATEHANDLE without hInstance -> CDERR_NOHINSTANCE (0x0004)
            ctx.memory.write::<u32>(buf + 12, FR_ENABLETEMPLATEHANDLE);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), CDERR_NOHINSTANCE);

            // Valid parameters -> no modeless dialog UI (faked, returns 0 with error 0)
            ctx.memory.write::<u32>(buf + 12, 0);
            assert_eq!(call(&mut ctx, buf), 0);
            assert_eq!(CommDlgExtendedError(&mut ctx), 0);
        }

        // PrintDlgW
        ctx.memory.write::<u32>(buf, SIZEOF_PRINTDLG);
        ctx.memory.write::<u32>(buf + 20, 0);
        assert!(!PrintDlgW(&mut ctx, buf));
        assert_eq!(CommDlgExtendedError(&mut ctx), PDERR_NODEFAULTPRN);

        // PrintDlgExA/W
        assert_eq!(PrintDlgExA(&mut ctx, 0), E_INVALIDARG);
        ctx.memory.write::<u32>(buf, SIZEOF_PRINTDLGEX);
        ctx.memory.write::<u32>(buf + 4, 0);
        assert_eq!(PrintDlgExA(&mut ctx, buf), E_HANDLE);
        ctx.memory.write::<u32>(buf + 4, 0x100);
        ctx.memory.write::<u32>(buf + 20, PD_NOPAGENUMS);
        assert_eq!(PrintDlgExA(&mut ctx, buf), E_FAIL);
        assert_eq!(PrintDlgExW(&mut ctx, buf), E_FAIL);

        // DllGetClassObject
        assert_eq!(DllGetClassObject(&mut ctx, 0x2200, 0x2300, 0), E_POINTER);
        ctx.memory.write::<u32>(0x2400, 0xdead_beef);
        assert_eq!(
            DllGetClassObject(&mut ctx, 0x2200, 0x2300, 0x2400),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert_eq!(ctx.memory.read::<u32>(0x2400), 0);
    }

    #[test]
    fn get_file_title_a_and_w() {
        let mut ctx = crate::test_util::context();
        let src = 0x3000;
        let dst = 0x3100;

        // ANSI
        assert_eq!(GetFileTitleA(&mut ctx, 0, dst, 32), -1);
        assert_eq!(GetFileTitleA(&mut ctx, src, 0, 32), -1);
        crate::guest::write_bytes(&mut ctx.memory, src, b"C:\\dir\\game.exe\0");
        assert_eq!(GetFileTitleA(&mut ctx, src, dst, 4), 9); // "game.exe\0" = 9
        assert_eq!(GetFileTitleA(&mut ctx, src, dst, 9), 0);
        assert_eq!(ctx.memory.read_str(dst), "game.exe");
        crate::guest::write_bytes(&mut ctx.memory, src, b"C:\\dir\\*.exe\0");
        assert_eq!(GetFileTitleA(&mut ctx, src, dst, 32), -1);
        crate::guest::write_bytes(&mut ctx.memory, src, b"C:\\dir\\\0");
        assert_eq!(GetFileTitleA(&mut ctx, src, dst, 32), -1);

        // Wide
        let put_w = |ctx: &mut Context, at: u32, s: &str| {
            let bytes: Vec<u8> = s
                .encode_utf16()
                .chain(std::iter::once(0u16))
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        };
        put_w(&mut ctx, src, "C:\\dir/save.dat");
        assert_eq!(GetFileTitleW(&mut ctx, src, dst, 4), 9);
        assert_eq!(GetFileTitleW(&mut ctx, src, dst, 16), 0);
        assert_eq!(ctx.memory.read_wstr(dst).to_string_lossy(), "save.dat");
    }
}
