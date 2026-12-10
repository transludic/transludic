// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{
    Ptr,
    user32::{HINSTANCE, HWND},
};

/// IDOK: what Enter ends a dialog without a default button with.
const IDOK: u32 = 1;
/// RT_DIALOG.
const RT_DIALOG: u32 = 5;

/// What a dialog template says: its title, the texts of its controls (what the user would read,
/// as far as the template has it: a dialog procedure may set more at WM_INITDIALOG), and the id
/// of its default push button (BS_DEFPUSHBUTTON).
#[derive(Debug, Default, PartialEq)]
struct Template {
    title: String,
    texts: Vec<String>,
    default_id: Option<u32>,
    /// The default push button is WS_DISABLED (Enter then sends nothing in Windows' dialog loop).
    default_disabled: bool,
}

/// Little-endian reads over a template, None past its end.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn u16(&mut self) -> Option<u16> {
        let end = self.at.checked_add(2)?;
        let b = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
    }

    fn u32(&mut self) -> Option<u32> {
        let lo = u32::from(self.u16()?);
        let hi = u32::from(self.u16()?);
        Some(lo | hi.wrapping_shl(16))
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.at = self.at.checked_add(n)?;
        (self.at <= self.bytes.len()).then_some(())
    }

    /// DWORD alignment from the template's start (controls start on one).
    fn align4(&mut self) {
        self.at = self.at.saturating_add(3) & !3;
    }

    /// A sz_Or_Ord: empty (0), an ordinal (0xffff, then the number: "#n"), or a string.
    fn sz_or_ord(&mut self) -> Option<String> {
        let first = self.u16()?;
        match first {
            0 => Some(String::new()),
            0xffff => Some(format!("#{}", self.u16()?)),
            _ => {
                let mut units = vec![first];
                loop {
                    match self.u16()? {
                        0 => break,
                        u => units.push(u),
                    }
                }
                Some(String::from_utf16_lossy(&units))
            }
        }
    }
}

/// Parse a DLGTEMPLATE or DLGTEMPLATEEX; None for one cut short.
// Wine: dlls/user32/dialog.c DIALOG_ParseTemplate32, DIALOG_GetControl32
fn parse_template(bytes: &[u8]) -> Option<Template> {
    const DS_SETFONT: u32 = 0x40;
    const BS_TYPEMASK: u32 = 0xf;
    const BS_DEFPUSHBUTTON: u32 = 1;
    const WS_DISABLED: u32 = 0x0800_0000;
    let mut r = Reader { bytes, at: 0 };
    let ex = {
        let (version, signature) = (r.u16()?, r.u16()?);
        version == 1 && signature == 0xffff
    };
    let style;
    let items;
    if ex {
        r.skip(4)?; // helpID
        r.skip(4)?; // exStyle
        style = r.u32()?;
    } else {
        r.at = 0;
        style = r.u32()?;
        r.skip(4)?; // dwExtendedStyle
    }
    items = r.u16()?;
    r.skip(8)?; // x, y, cx, cy
    let _menu = r.sz_or_ord()?;
    let _class = r.sz_or_ord()?;
    let title = r.sz_or_ord()?;
    if style & DS_SETFONT != 0 {
        r.skip(if ex { 6 } else { 2 })?; // point size (weight, italic, charset)
        let _face = r.sz_or_ord()?;
    }
    let mut t = Template {
        title,
        ..Default::default()
    };
    for _ in 0..items {
        r.align4();
        let (style, id) = if ex {
            r.skip(8)?; // helpID, exStyle
            let style = r.u32()?;
            r.skip(8)?; // x, y, cx, cy
            (style, r.u32()?)
        } else {
            let style = r.u32()?;
            r.skip(12)?; // exStyle, x, y, cx, cy
            (style, u32::from(r.u16()?))
        };
        let class = r.sz_or_ord()?;
        let text = r.sz_or_ord()?;
        let extra = r.u16()?;
        r.skip(usize::from(extra))?;
        // #128 is BUTTON.
        if class.eq_ignore_ascii_case("#128") || class.eq_ignore_ascii_case("button") {
            // provenance: wine-informed dlls/user32/dialog.c DIALOG_CreateControls32 (LGPL-2.1-or-later)
            // Each later default push button takes over from the one before (Wine:
            // dlls/user32/dialog.c:289-297 DIALOG_CreateControls32 sets the earlier back to
            // BS_PUSHBUTTON, and idResult to the new one's id).
            if style & BS_TYPEMASK == BS_DEFPUSHBUTTON {
                t.default_id = Some(id & 0xffff);
                t.default_disabled = style & WS_DISABLED != 0;
            }
        }
        if !text.is_empty() && !text.starts_with('#') {
            t.texts.push(text);
        }
    }
    Some(t)
}

/// A modal dialog box isn't shown: dialogs here have no controls (see create_dialog), and a
/// dialog procedure that sets up its controls would fail without them (run here, Deus Ex's
/// first-run wizard, IDC_WizardDialog, exits the game: its pages are controls it looks up). It reads as answered
/// with Enter, as Windows' dialog loop takes it, without its procedure running: the default
/// push button's command (DM_GETDEFID), or IDOK when there is none. That is the id a typical
/// procedure passes to EndDialog. Unreal Engine 1 games open one at start after an unclean exit
/// ("safe mode?": its OK continues as usual); Halo warns about hardware it doesn't know, whose
/// default button is "Continue Anyway" (IDOK there would be no button: Halo exits).
/// Every dialog answered this way is logged (faked registry, telemetry `dialog|<title>`).
// Wine: dlls/user32/dialog.c IsDialogMessageW (VK_RETURN), dlls/user32/defdlg.c DM_GETDEFID
fn dialog_box(source: String, template: Option<&[u8]>) -> i32 {
    let t = template.and_then(parse_template);
    let (title, texts, answer) = match &t {
        Some(t) => (
            t.title.as_str(),
            t.texts.join(" / "),
            t.default_id.unwrap_or(IDOK),
        ),
        None => ("?", String::new(), IDOK),
    };
    crate::faked::hit_dyn("dialog", "user32", title);
    if t.as_ref().is_some_and(|t| t.default_disabled) {
        // Wine: dialog.c:1259-1263 IsDialogMessageW: Enter on a disabled default button sends
        // nothing (the dialog stays up); answered with it all the same, logged.
        crate::faked::hit_dyn(
            "differs",
            "user32",
            &format!("dialog {title}: its default button is disabled, answered with it anyway"),
        );
    }
    log_once(format!(
        "dialog|{title}: not shown ({source}); texts: {texts:?}; answered {answer:#x} \
         (the default push button, as Enter{})",
        if t.as_ref().and_then(|t| t.default_id).is_none() {
            "; none: IDOK"
        } else {
            ""
        }
    ));
    answer as i32
}

/// Log each distinct line once.
fn log_once(line: String) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
        std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen
        .get_or_insert_with(Default::default)
        .insert(line.clone())
    {
        log::warn!("{line}");
    }
}

/// The template of dialog resource `name` (a string or MAKEINTRESOURCE) in `module`.
fn resource_template(ctx: &Context, module: u32, name: &[u16], id: Option<u32>) -> Option<Vec<u8>> {
    let state = crate::kernel32::lock();
    let name = match id {
        Some(id) => exe::ResourceName::Id(id),
        None => exe::ResourceName::Name(widestring::U16Str::from_slice(name)),
    };
    state
        .find_resource_in(ctx, module, exe::ResourceName::Id(RT_DIALOG), name)
        .map(|b| b.to_vec())
}

/// A template name: a string, or a resource number (MAKEINTRESOURCE).
fn template_name(ctx: &Context, p: u32, wide: bool) -> String {
    if p < 0x1_0000 {
        format!("#{p}")
    } else if wide {
        // (Unreadable: no name, so no template is found; issue 1022.)
        super::guestmem::str_w(&ctx.memory, p).unwrap_or_default()
    } else {
        super::guestmem::str_a(&ctx.memory, p).unwrap_or_default()
    }
}

/// The template DialogBoxParam{A,W} names.
fn named_template(ctx: &Context, module: u32, p: u32, wide: bool) -> Option<Vec<u8>> {
    if p < 0x1_0000 {
        return resource_template(ctx, module, &[], Some(p));
    }
    let name: Vec<u16> = template_name(ctx, p, wide).encode_utf16().collect();
    resource_template(ctx, module, &name, None)
}

/// A template in guest memory (DialogBoxIndirect): up to 64 KiB of it, as far as memory goes.
fn memory_template(ctx: &Context, at: u32) -> Option<Vec<u8>> {
    let start = usize::try_from(at).ok()?;
    let bytes = ctx.memory.bytes.get(start..)?;
    Some(bytes.get(..0x1_0000).unwrap_or(bytes).to_vec())
}

/// Answered without being shown (see `dialog_box`).
// Wine: dlls/user32/dialog.c DialogBoxParamA
#[win32_derive::dllexport]
pub fn DialogBoxParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u8>,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> i32 {
    let template = named_template(ctx, hInstance, lpTemplateName.addr, false);
    dialog_box(
        template_name(ctx, lpTemplateName.addr, false),
        template.as_deref(),
    )
}

/// Answered without being shown (see `dialog_box`).
// Wine: dlls/user32/dialog.c DialogBoxParamW
#[win32_derive::dllexport]
pub fn DialogBoxParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u16>, /* WSTR */
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> i32 {
    let template = named_template(ctx, hInstance, lpTemplateName.addr, true);
    dialog_box(
        template_name(ctx, lpTemplateName.addr, true),
        template.as_deref(),
    )
}

/// A dialog from a template in memory (Halo's warning, error and EULA dialogs): not shown, as
/// DialogBoxParamA's.
// Wine: dlls/user32/dialog.c DialogBoxIndirectParamA
#[win32_derive::dllexport]
pub fn DialogBoxIndirectParamA(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    hDialogTemplate: u32,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    let template = memory_template(ctx, hDialogTemplate);
    dialog_box(
        format!("template at {hDialogTemplate:#x}, init param {dwInitParam:#x}"),
        template.as_deref(),
    )
}

/// A modeless dialog from a template in memory: none is created.
#[win32_derive::dllexport]
pub fn CreateDialogIndirectParamA(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    lpTemplate: u32,
    _hWndParent: HWND,
    _lpDialogFunc: Ptr<()>, /* DLGPROC */
    _dwInitParam: u32,
) -> HWND {
    log::warn!("CreateDialogIndirectParamA(template at {lpTemplate:#x}): not created");
    // (Issue 1032: logged only as a warning.)
    crate::faked::faked!(
        "user32",
        "CreateDialogIndirectParam: no dialog is created (NULL)"
    );
    HWND::null()
}

// Wine: dlls/user32/dialog.c CheckDlgButton (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn CheckDlgButton(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDButton: i32,
    _uCheck: u32, /* DLG_BUTTON_CHECK_STATE */
) -> bool {
    no_dialog_controls();
    false // no such control (see GetDlgItem)
}

/// Dialogs here have no controls (their templates' items aren't made): the item functions find
/// none, reported (issue 1032: they failed silently).
fn no_dialog_controls() {
    crate::faked::faked!(
        "user32",
        "dialog item functions: dialogs have no controls (the template's items aren't made)"
    );
}

#[win32_derive::dllexport]
pub fn EndDialog(_ctx: &mut Context, _hDlg: HWND, _nResult: i32) -> bool {
    // Modal dialogs aren't run (DialogBoxParamA), so there is no dialog loop to end.
    true
}

/// Wine: dlls/user32/dialog.c SendDlgItemMessageA: the message to GetDlgItem's control, 0 when
/// there is none, as here (no_dialog_controls). Strict import gate (StarCraft): a stub.
#[win32_derive::dllexport]
pub fn SendDlgItemMessageA(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _Msg: u32,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    no_dialog_controls();
    0
}

/// Wine: dlls/user32/dialog.c SetDlgItemTextA (SendDlgItemMessageA(WM_SETTEXT)): FALSE with no
/// such control (no_dialog_controls). Strict import gate (StarCraft): it was unimplemented.
#[win32_derive::dllexport]
pub fn SetDlgItemTextA(_ctx: &mut Context, _hDlg: HWND, _nIDDlgItem: i32, _lpString: u32) -> bool {
    no_dialog_controls();
    false
}

/// Wine: dlls/user32/dialog.c GetDlgItemTextA: the control's text (WM_GETTEXT); with no such
/// control (no_dialog_controls) 0, and the buffer an empty string. Strict import gate
/// (StarCraft): it was unimplemented.
#[win32_derive::dllexport]
pub fn GetDlgItemTextA(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpString: u32,
    cchMax: i32,
) -> u32 {
    no_dialog_controls();
    if cchMax > 0 && lpString != 0 && !crate::guest::write_user(&mut ctx.memory, lpString, &[0]) {
        crate::guest::bad_pointer("GetDlgItemTextA", lpString);
    }
    0
}

/// The guest address of the builtin DefDlgProcA, for a program that doesn't import it: the
/// "#32770" class's and create_dialog's window procedure (GetWindowLong(GWL_WNDPROC) returns it,
/// CallWindowProc and a direct call reach DefDlgProcA: program.rs registers it, call_wndproc
/// knows it). Beside kernel32's and msvcrt's reserved addresses (0xfafa_0001..=5).
pub const DEF_DLG_PROC: u32 = 0xfafa_0006;

/// Wine: dlls/user32/defdlg.c USER_DefDlgProcA: DWLP_MSGRESULT cleared, the dialog procedure
/// (DWLP_DLGPROC) called; when it returns 0, WM_CLOSE posts WM_COMMAND(IDCANCEL, BN_CLICKED)
/// and the other messages go to DefWindowProcA (WM_INITDIALOG, WM_VKEYTOITEM, WM_COMPAREITEM
/// and WM_CHARTOITEM don't); the result is the procedure's for WM_CTLCOLOR*, WM_COMPAREITEM,
/// WM_VKEYTOITEM, WM_CHARTOITEM, WM_QUERYDRAGICON and WM_INITDIALOG, else DWLP_MSGRESULT.
/// DEFDLG_Proc's DM_GETDEFID/DM_SETDEFID keep the dialog's default id (default_id); its focus
/// and background handling aren't done (dialogs have no controls here): those messages go to
/// DefWindowProcA (faked). Strict import gate (StarCraft): it was unimplemented.
#[win32_derive::dllexport]
pub fn DefDlgProcA(ctx: &mut Context, hDlg: HWND, Msg: u32, wParam: u32, lParam: u32) -> u32 {
    const DWLP_MSGRESULT: i32 = 0;
    const DWLP_DLGPROC: i32 = 4;
    const WM_CLOSE: u32 = 0x0010;
    const WM_COMMAND: u32 = 0x0111;
    const IDCANCEL: u32 = 2;
    let hwnd = hDlg.to_raw();
    super::SetWindowLongA(ctx, HWND::from_raw(hwnd), DWLP_MSGRESULT, 0);
    let proc = super::GetWindowLongA(ctx, HWND::from_raw(hwnd), DWLP_DLGPROC);
    // (DWLP_DLGPROC set to DefDlgProcA itself would call it again forever: not called, as no
    // procedure. A non-zero address that isn't code: logged, not called.)
    static IMPORTED: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let own = *IMPORTED.get_or_init(|| ctx.try_proc_addr(DefDlgProcA_stdcall));
    let result = if proc == 0 || proc == DEF_DLG_PROC || Some(proc) == own {
        0
    } else if let Some(f) = ctx.try_indirect32(proc) {
        super::message::in_window_proc(|| ctx.call_guest(f, &[hwnd, Msg, wParam, lParam]))
    } else {
        crate::guest::bad_pointer("DefDlgProcA DWLP_DLGPROC", proc);
        0
    };
    if result == 0 && super::wnd::is_window(hwnd) {
        match Msg {
            WM_CLOSE => {
                // (GetDlgItem(IDCANCEL): no controls here, NULL.)
                super::PostMessageA(ctx, HWND::from_raw(hwnd), WM_COMMAND, IDCANCEL, 0);
                return 0;
            }
            // DM_GETDEFID: MAKELONG(id, DC_HASDEFID), 0 without one.
            0x400 => return default_id(hwnd).map_or(0, |id| (id & 0xffff) | (0x534b << 16)),
            // DM_SETDEFID: TRUE.
            0x401 => {
                set_default_id(hwnd, Some(wParam & 0xffff));
                return 1;
            }
            // WM_ERASEBKGND, WM_SHOWWINDOW, WM_ACTIVATE, WM_SETFOCUS, WM_NEXTDLGCTL, WM_GETFONT,
            // WM_NCDESTROY, WM_ENTERMENULOOP, WM_LBUTTONDOWN, WM_NCLBUTTONDOWN: DEFDLG_Proc's.
            0x14 | 0x18 | 0x06 | 0x07 | 0x28 | 0x31 | 0x82 | 0x211 | 0x201 | 0xa1 => {
                crate::faked::faked!(
                    "user32",
                    "DefDlgProcA: DEFDLG_Proc's focus and background handling go to DefWindowProcA"
                );
                return def_window_proc_a(ctx, hwnd, Msg, wParam, lParam);
            }
            0x110 | 0x2e | 0x39 | 0x2f => {}
            _ => return def_window_proc_a(ctx, hwnd, Msg, wParam, lParam),
        }
    }
    if (0x132..=0x138).contains(&Msg) || matches!(Msg, 0x19 | 0x39 | 0x2e | 0x2f | 0x37 | 0x110) {
        return result;
    }
    super::GetWindowLongA(ctx, HWND::from_raw(hwnd), DWLP_MSGRESULT)
}

fn def_window_proc_a(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    let msg = <Result<super::WM, u32> as crate::FromABIParam>::from_abi(msg);
    super::DefWindowProcA(ctx, HWND::from_raw(hwnd), msg, w, l)
}

/// Wine: dlls/user32/dialog.c IsDialogMessageW: FALSE for a message not for the dialog or one
/// of its descendants; else TRUE: a navigation key the dialog's (is_dialog_key), any other
/// message translated and dispatched. (Dialogs here have no controls: focus moves and
/// mnemonics are faked.) Strict
/// import gate (StarCraft): it was unimplemented.
#[win32_derive::dllexport]
pub fn IsDialogMessageA(ctx: &mut Context, hDlg: HWND, lpMsg: Ptr<super::MSG>) -> bool {
    // (MSG: hwnd, message, wParam first; the whole 28 bytes must be readable, as DispatchMessage
    // reads them.)
    let Some([hwnd, message, wparam]) = crate::guest::user_bytes(&ctx.memory, lpMsg.addr, 28)
        .and_then(|b| b.get(..12))
        .and_then(|b| <[u8; 12]>::try_from(b).ok())
        .map(|b| {
            let w = |i: usize| {
                b.get(i..i.saturating_add(4))
                    .and_then(|x| <[u8; 4]>::try_from(x).ok())
                    .map_or(0, u32::from_le_bytes)
            };
            [w(0), w(4), w(8)]
        })
    else {
        crate::guest::bad_pointer("IsDialogMessageA", lpMsg.addr);
        return false;
    };
    let dlg = hDlg.to_raw();
    if dlg == 0 || dlg == super::DESKTOP_HWND || !super::wnd::is_window(dlg) {
        return false;
    }
    if hwnd != dlg && !super::IsChild(ctx, hDlg, HWND::from_raw(hwnd)) {
        return false;
    }
    // Wine: dialog.c IsDialogMessageW: a WM_KEYDOWN of a navigation key the window doesn't want
    // (WM_GETDLGCODE) is the dialog's, and neither translated nor dispatched.
    const WM_KEYDOWN: u32 = 0x0100;
    if message == WM_KEYDOWN {
        if let Some(handled) = is_dialog_key(ctx, dlg, hwnd, wparam, lpMsg.addr) {
            return handled;
        }
    }
    crate::faked::faked!(
        "user32",
        "IsDialogMessage: no dialog accelerators (mnemonics: no controls here); the message translated and dispatched"
    );
    // (Translated before dispatching: a caller's own TranslateMessage is skipped when this
    // returns TRUE, so WM_CHAR comes from here.)
    super::TranslateMessage(ctx, Ptr::new(lpMsg.addr));
    super::DispatchMessageA(ctx, lpMsg);
    true
}

/// IsDialogMessage's WM_KEYDOWN handling (Wine: dialog.c IsDialogMessageW): Some(TRUE) when the
/// key is the dialog's, Some(FALSE) for Tab to a window that isn't a dialog (no next tab item),
/// None when the message goes on to TranslateMessage and DispatchMessage. Tab and the arrows move the focus (WM_NEXTDLGCTL: no controls here, faked);
/// Escape and Cancel send WM_COMMAND(IDCANCEL); Enter and Execute the default button's
/// WM_COMMAND (DM_GETDEFID's, else IDOK). A window whose WM_GETDLGCODE wants the key (or every
/// message) keeps it.
fn is_dialog_key(ctx: &mut Context, dlg: u32, hwnd: u32, vk: u32, msg: u32) -> Option<bool> {
    const WM_GETDLGCODE: u32 = 0x0087;
    const WM_NEXTDLGCTL: u32 = 0x0028;
    const WM_COMMAND: u32 = 0x0111;
    const DM_GETDEFID: u32 = 0x0400;
    const DC_HASDEFID: u32 = 0x534b;
    const DLGC_WANTARROWS: u32 = 0x1;
    const DLGC_WANTTAB: u32 = 0x2;
    const DLGC_WANTMESSAGE: u32 = 0x4;
    const VK_CANCEL: u32 = 0x03;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0d;
    const VK_ESCAPE: u32 = 0x1b;
    const VK_EXECUTE: u32 = 0x2b;
    const IDOK: u32 = 1;
    const IDCANCEL: u32 = 2;
    let code = super::send_message(ctx, hwnd, WM_GETDLGCODE, vk, msg);
    if code & DLGC_WANTMESSAGE != 0 {
        return None;
    }
    match vk {
        // (Another window than a dialog: Wine's GetNextDlgTabItem path, which finds no control
        // here: FALSE, the key the caller's.)
        VK_TAB if code & DLGC_WANTTAB == 0 && !super::wnd::is_dialog(dlg) => Some(false),
        VK_TAB if code & DLGC_WANTTAB == 0 => {
            crate::faked::faked!(
                "user32",
                "IsDialogMessage: Tab sends WM_NEXTDLGCTL; there are no controls to move to"
            );
            let shift = u32::from(super::GetKeyState(ctx, 0x10) as u16) & 0x8000;
            super::send_message(ctx, dlg, WM_NEXTDLGCTL, shift, 0);
            Some(true)
        }
        0x25..=0x28 if code & DLGC_WANTARROWS == 0 => {
            crate::faked::faked!(
                "user32",
                "IsDialogMessage: an arrow sends WM_NEXTDLGCTL; there are no group items to move to"
            );
            super::send_message(ctx, dlg, WM_NEXTDLGCTL, 0, 1);
            Some(true)
        }
        VK_CANCEL | VK_ESCAPE => {
            // (GetDlgItem(IDCANCEL): no controls here, NULL.)
            super::send_message(ctx, dlg, WM_COMMAND, IDCANCEL, 0);
            Some(true)
        }
        VK_RETURN | VK_EXECUTE => {
            // (No control has the focus here: the default id, else IDOK.)
            let dw = super::send_message(ctx, dlg, DM_GETDEFID, 0, 0);
            let id = if dw >> 16 == DC_HASDEFID {
                dw & 0xffff // MAKEWPARAM(id, BN_CLICKED)
            } else {
                IDOK
            };
            super::send_message(ctx, dlg, WM_COMMAND, id, 0);
            Some(true)
        }
        _ => None,
    }
}

// Wine: dlls/user32/dialog.c IsDlgButtonChecked (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn IsDlgButtonChecked(_ctx: &mut Context, _hDlg: HWND, _nIDButton: i32) -> u32 {
    no_dialog_controls();
    0 // BST_UNCHECKED: no such control
}

// Wine: dlls/user32/dialog.c GetDlgItemInt (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn GetDlgItemInt(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpTranslated: Ptr<u32>,
    _bSigned: bool,
) -> u32 {
    // No such control: nothing translated.
    no_dialog_controls();
    if lpTranslated.addr != 0 {
        lpTranslated.write(&mut ctx.memory, 0);
    }
    0
}

// Wine: dlls/user32/dialog.c GetDlgItemTextW (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn GetDlgItemTextW(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpString: Ptr<u16>, /* WSTR */
    cchMax: i32,
) -> u32 {
    // No such control: an empty string.
    no_dialog_controls();
    if cchMax > 0 && lpString.addr != 0 {
        lpString.write(&mut ctx.memory, 0);
    }
    0
}

// Wine: dlls/user32/dialog.c SetDlgItemInt (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn SetDlgItemInt(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _uValue: u32,
    _bSigned: bool,
) -> bool {
    no_dialog_controls();
    false // no such control
}

// Wine: dlls/user32/dialog.c SetDlgItemTextW (through GetDlgItem's control: none here, no_dialog_controls)
#[win32_derive::dllexport]
pub fn SetDlgItemTextW(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _lpString: Ptr<u16>, /* WSTR */
) -> bool {
    no_dialog_controls();
    false // no such control
}

// Wine: dlls/user32/dialog.c CreateDialogParamA (DIALOG_CreateIndirect of the template)
#[win32_derive::dllexport]
pub fn CreateDialogParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    no_dialog_controls(); // (the template's controls aren't made: issue 1032)
    let hwnd = super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam);
    note_default_id(ctx, hwnd, hInstance, lpTemplateName, false);
    hwnd
}

// Wine: dlls/user32/dialog.c CreateDialogParamW (DIALOG_CreateIndirect of the template)
#[win32_derive::dllexport]
pub fn CreateDialogParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    no_dialog_controls(); // (the template's controls aren't made: issue 1032)
    let hwnd = super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam);
    note_default_id(ctx, hwnd, hInstance, lpTemplateName, true);
    hwnd
}

/// A modeless dialog's default push button id from its template (parse_template, as
/// dialog_box's), which DefDlgProcA answers DM_GETDEFID with. (Recorded after WM_INITDIALOG:
/// a procedure that asks there gets none.)
fn note_default_id(ctx: &Context, hwnd: HWND, module: HINSTANCE, name: u32, wide: bool) {
    if hwnd.is_null() {
        return;
    }
    if let Some(id) = named_template(ctx, module, name, wide)
        .as_deref()
        .and_then(parse_template)
        .and_then(|t| t.default_id)
    {
        set_default_id(hwnd.to_raw(), Some(id));
    }
}

/// Dialogs' default ids (Wine: DIALOGINFO idResult): DM_SETDEFID's or the template's.
static DEFAULT_IDS: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

fn default_id(hwnd: u32) -> Option<u32> {
    let ids = DEFAULT_IDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ids.iter().find(|(h, _)| *h == hwnd).map(|&(_, id)| id)
}

/// Set (Some) or drop (None: the dialog is destroyed) a dialog's default id.
pub(crate) fn set_default_id(hwnd: u32, id: Option<u32>) {
    let mut ids = DEFAULT_IDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ids.retain(|(h, _)| *h != hwnd);
    if let Some(id) = id {
        ids.push((hwnd, id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(|u| u.to_le_bytes())
            .collect()
    }

    fn pad4(v: &mut Vec<u8>) {
        while v.len() % 4 != 0 {
            v.push(0);
        }
    }

    /// A DLGTEMPLATEEX with DS_SETFONT and `buttons` (id, style, text), as Halo's warning.
    fn template_ex(title: &str, buttons: &[(u32, u32, &str)]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&[1, 0, 0xff, 0xff]); // dlgVer, signature
        v.extend_from_slice(&0u32.to_le_bytes()); // helpID
        v.extend_from_slice(&0u32.to_le_bytes()); // exStyle
        v.extend_from_slice(&0x80c8_00c8u32.to_le_bytes()); // style (DS_SETFONT)
        v.extend_from_slice(&(buttons.len() as u16).to_le_bytes());
        v.extend_from_slice(&[0; 8]); // x, y, cx, cy
        v.extend_from_slice(&[0, 0, 0, 0]); // menu, class
        v.extend(wide(title));
        v.extend_from_slice(&[8, 0, 0, 0, 0, 1]); // pointsize, weight, italic, charset
        v.extend(wide("MS Shell Dlg"));
        for &(id, style, text) in buttons {
            pad4(&mut v);
            v.extend_from_slice(&0u32.to_le_bytes()); // helpID
            v.extend_from_slice(&0u32.to_le_bytes()); // exStyle
            v.extend_from_slice(&style.to_le_bytes());
            v.extend_from_slice(&[0; 8]);
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&[0xff, 0xff, 0x80, 0x00]); // class #128 (BUTTON)
            v.extend(wide(text));
            v.extend_from_slice(&[0, 0]); // no creation data
        }
        v
    }

    /// A DLGTEMPLATE without a font.
    fn template_std(title: &str, buttons: &[(u16, u32, &str)]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&0x80c8_0080u32.to_le_bytes()); // style
        v.extend_from_slice(&0u32.to_le_bytes()); // exStyle
        v.extend_from_slice(&(buttons.len() as u16).to_le_bytes());
        v.extend_from_slice(&[0; 8]);
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend(wide(title));
        for &(id, style, text) in buttons {
            pad4(&mut v);
            v.extend_from_slice(&style.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&[0; 8]);
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&[0xff, 0xff, 0x80, 0x00]);
            v.extend(wide(text));
            v.extend_from_slice(&[0, 0]);
        }
        v
    }

    /// Halo's warning: the default push button is "Continue Anyway" (0x3ec), not the first.
    #[test]
    fn default_button_of_an_ex_template() {
        let t = template_ex(
            "Halo - Warning",
            &[
                (0x3, 0x5001_0000, "Continue in 'Safe Mode'"),
                (0x3ec, 0x5001_0001, "Continue Anyway"),
                (0x3ed, 0x5001_0000, "Exit"),
                (0x3e9, 0x5001_0003, "Don't show this warning again"),
            ],
        );
        let p = parse_template(&t).unwrap_or_default();
        assert_eq!(p.title, "Halo - Warning");
        assert_eq!(p.default_id, Some(0x3ec));
        assert_eq!(p.texts.len(), 4);
        assert_eq!(dialog_box("test".into(), Some(&t)), 0x3ec);
    }

    /// Two DEFPUSHBUTTONs: the last one is the default (Wine: dialog.c:289-297, each resets the
    /// one before it and takes idResult); a disabled one is noted (Enter sends nothing in Wine,
    /// dialog.c:1259-1263).
    #[test]
    fn last_default_button_wins() {
        let t = template_std(
            "Two defaults",
            &[(5, 0x5001_0001, "First"), (6, 0x5001_0001, "Second")],
        );
        assert_eq!(parse_template(&t).and_then(|p| p.default_id), Some(6));
        assert_eq!(dialog_box("test".into(), Some(&t)), 6);
        let d = template_std(
            "Disabled default",
            &[(5, 0x5001_0001, "On"), (6, 0x5801_0001, "Off")],
        );
        let p = parse_template(&d).unwrap_or_default();
        assert_eq!((p.default_id, p.default_disabled), (Some(6), true));
    }

    /// A plain DLGTEMPLATE: its DEFPUSHBUTTON; none: IDOK, as Enter in Windows' dialog loop.
    #[test]
    fn default_button_of_a_plain_template() {
        let t = template_std(
            "Safe mode?",
            &[(2, 0x5001_0000, "No"), (1, 0x5001_0001, "Yes")],
        );
        assert_eq!(parse_template(&t).and_then(|p| p.default_id), Some(1));
        let none = template_std("Plain", &[(7, 0x5001_0000, "Seven")]);
        assert_eq!(parse_template(&none).and_then(|p| p.default_id), None);
        assert_eq!(dialog_box("test".into(), Some(&none)), IDOK as i32);
    }

    /// A template cut short anywhere is None (answered IDOK), never a panic.
    #[test]
    fn truncated_templates() {
        let t = template_ex("Halo - Warning", &[(0x3ec, 0x5001_0001, "Continue Anyway")]);
        for n in 0..t.len() {
            assert_eq!(parse_template(&t[..n]), None, "{n} bytes");
        }
        assert_eq!(dialog_box("test".into(), Some(&t[..10])), IDOK as i32);
        assert_eq!(dialog_box("test".into(), None), IDOK as i32);
    }

    /// DialogBoxIndirectParamA reads the template in guest memory.
    #[test]
    fn indirect_reads_guest_memory() {
        let mut ctx = context();
        let t = template_ex("Warn", &[(0x42, 0x5001_0001, "Go")]);
        let at = 0x3000;
        for (i, b) in t.iter().enumerate() {
            ctx.memory.write::<u8>(at + i as u32, *b);
        }
        assert_eq!(
            DialogBoxIndirectParamA(&mut ctx, 0, at, HWND::null(), Ptr::new(0), 0),
            0x42
        );
    }
}
