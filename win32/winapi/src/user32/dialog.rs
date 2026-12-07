use runtime::Context;

use crate::{
    Ptr, stub,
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
            if style & BS_TYPEMASK == BS_DEFPUSHBUTTON && t.default_id.is_none() {
                t.default_id = Some(id & 0xffff);
            }
        }
        if !text.is_empty() && !text.starts_with('#') {
            t.texts.push(text);
        }
    }
    Some(t)
}

/// Dialog handles handed to dialog procedures (no window behind them: GetDlgItem finds no
/// control), and the result EndDialog gave each.
static NEXT_DIALOG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xd1a1_0000);
static ENDED: std::sync::Mutex<Option<std::collections::HashMap<u32, i32>>> =
    std::sync::Mutex::new(None);

fn ended(hdlg: u32) -> Option<i32> {
    let mut e = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    e.get_or_insert_with(Default::default).remove(&hdlg)
}

const WM_INITDIALOG: u32 = 0x110;
const WM_COMMAND: u32 = 0x111;

/// Run the dialog procedure as Windows' dialog loop would for a player pressing Enter at once:
/// WM_INITDIALOG, then (unless it ended the dialog already) WM_COMMAND with the default button's
/// id, BN_CLICKED. The result is what the procedure passed to EndDialog; None if it never did.
// Wine: dlls/user32/dialog.c DIALOG_CreateIndirect (WM_INITDIALOG), DIALOG_DoDialogBox,
// IsDialogMessageW (VK_RETURN -> WM_COMMAND)
fn run_procedure(ctx: &mut Context, proc_: u32, init: u32, id: u32) -> Option<i32> {
    if proc_ == 0 {
        return None;
    }
    let hdlg = NEXT_DIALOG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let f = ctx.indirect32(proc_);
    ctx.call_guest(f, &[hdlg, WM_INITDIALOG, 0, init]);
    if let Some(r) = ended(hdlg) {
        return Some(r);
    }
    let f = ctx.indirect32(proc_);
    ctx.call_guest(f, &[hdlg, WM_COMMAND, id & 0xffff, 0]);
    ended(hdlg)
}

/// A modal dialog box isn't shown: dialogs here have no controls (see create_dialog). It is
/// answered as Enter answers it in Windows' dialog loop: the default push button's command
/// (DM_GETDEFID), or IDOK when there is none, sent to its procedure, which ends the dialog with
/// its own result (Halo's hardware warning: "Continue Anyway" is 0x3ec, ended with 1; IDOK there
/// is no button and Halo exits). A procedure that doesn't end it reads as ended with the button's
/// id. Unreal Engine 1 games open one at start after an unclean exit ("safe mode?": its OK
/// continues as usual). Every dialog answered this way is logged (faked registry, telemetry
/// `dialog|<title>`).
// Wine: dlls/user32/dialog.c IsDialogMessageW (VK_RETURN), dlls/user32/defdlg.c DM_GETDEFID
fn dialog_box(
    ctx: &mut Context,
    source: String,
    template: Option<&[u8]>,
    proc_: u32,
    init: u32,
) -> i32 {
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
    let result = run_procedure(ctx, proc_, init, answer);
    log_once(format!(
        "dialog|{title}: not shown ({source}); texts: {texts:?}; answered {answer:#x} \
         (the default push button, as Enter{}); {}",
        if t.as_ref().and_then(|t| t.default_id).is_none() {
            "; none: IDOK"
        } else {
            ""
        },
        match result {
            Some(r) => format!("its procedure ended it with {r:#x}"),
            None => "not ended by a procedure: the button's id".to_string(),
        }
    ));
    result.unwrap_or(answer as i32)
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
        ctx.memory.read_wstr(p).to_string_lossy()
    } else {
        ctx.memory.read_str(p)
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
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    let template = named_template(ctx, hInstance, lpTemplateName.addr, false);
    let name = template_name(ctx, lpTemplateName.addr, false);
    dialog_box(
        ctx,
        name,
        template.as_deref(),
        lpDialogFunc.addr,
        dwInitParam,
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
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    let template = named_template(ctx, hInstance, lpTemplateName.addr, true);
    let name = template_name(ctx, lpTemplateName.addr, true);
    dialog_box(
        ctx,
        name,
        template.as_deref(),
        lpDialogFunc.addr,
        dwInitParam,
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
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    let template = memory_template(ctx, hDialogTemplate);
    dialog_box(
        ctx,
        format!("template at {hDialogTemplate:#x}, init param {dwInitParam:#x}"),
        template.as_deref(),
        lpDialogFunc.addr,
        dwInitParam,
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
    HWND::null()
}

#[win32_derive::dllexport]
pub fn CheckDlgButton(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDButton: i32,
    _uCheck: u32, /* DLG_BUTTON_CHECK_STATE */
) -> bool {
    false // no such control (see GetDlgItem)
}

/// Records the result for the DialogBox running the procedure.
// Wine: dlls/user32/dialog.c EndDialog
#[win32_derive::dllexport]
pub fn EndDialog(_ctx: &mut Context, hDlg: HWND, nResult: i32) -> bool {
    // The result DialogBox returns (see run_procedure); there is no dialog loop to end.
    let mut e = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    e.get_or_insert_with(Default::default)
        .insert(hDlg.to_raw(), nResult);
    true
}

#[win32_derive::dllexport(stub)]
pub fn SendDlgItemMessageA(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _Msg: u32,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    crate::stub!(0)
}

#[win32_derive::dllexport]
pub fn IsDlgButtonChecked(_ctx: &mut Context, _hDlg: HWND, _nIDButton: i32) -> u32 {
    0 // BST_UNCHECKED: no such control
}

#[win32_derive::dllexport(stub)]
pub fn GetDlgItem(_ctx: &mut Context, _hDlg: HWND, _nIDDlgItem: i32) -> HWND {
    // Dialog boxes are stubbed out (see DialogBoxParamA), so there are no
    // controls to find.
    stub!(HWND::null())
}

#[win32_derive::dllexport]
pub fn GetDlgItemInt(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpTranslated: Ptr<u32>,
    _bSigned: bool,
) -> u32 {
    // No such control: nothing translated.
    if lpTranslated.addr != 0 {
        lpTranslated.write(&mut ctx.memory, 0);
    }
    0
}

#[win32_derive::dllexport]
pub fn GetDlgItemTextW(
    ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    lpString: Ptr<u16>, /* WSTR */
    cchMax: i32,
) -> u32 {
    // No such control: an empty string.
    if cchMax > 0 && lpString.addr != 0 {
        lpString.write(&mut ctx.memory, 0);
    }
    0
}

#[win32_derive::dllexport]
pub fn SetDlgItemInt(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _uValue: u32,
    _bSigned: bool,
) -> bool {
    false // no such control
}

#[win32_derive::dllexport]
pub fn SetDlgItemTextW(
    _ctx: &mut Context,
    _hDlg: HWND,
    _nIDDlgItem: i32,
    _lpString: Ptr<u16>, /* WSTR */
) -> bool {
    false // no such control
}

#[win32_derive::dllexport]
pub fn CreateDialogParamA(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam)
}

#[win32_derive::dllexport]
pub fn CreateDialogParamW(
    ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    super::create_dialog(ctx, hWndParent.to_raw(), lpDialogFunc, dwInitParam)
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
        assert_eq!(
            dialog_box(&mut context(), "test".into(), Some(&t), 0, 0),
            0x3ec
        );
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
        assert_eq!(
            dialog_box(&mut context(), "test".into(), Some(&none), 0, 0),
            IDOK as i32
        );
    }

    /// A template cut short anywhere is None (answered IDOK), never a panic.
    #[test]
    fn truncated_templates() {
        let t = template_ex("Halo - Warning", &[(0x3ec, 0x5001_0001, "Continue Anyway")]);
        for n in 0..t.len() {
            assert_eq!(parse_template(&t[..n]), None, "{n} bytes");
        }
        assert_eq!(
            dialog_box(&mut context(), "test".into(), Some(&t[..10]), 0, 0),
            IDOK as i32
        );
        assert_eq!(
            dialog_box(&mut context(), "test".into(), None, 0, 0),
            IDOK as i32
        );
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

#[cfg(test)]
mod end_dialog_tests {
    use super::*;

    /// EndDialog records the result for its dialog handle, once.
    #[test]
    fn end_dialog_result() {
        let mut ctx = crate::test_util::context();
        assert!(EndDialog(&mut ctx, HWND::from_raw(0xd1a1_7777), 1));
        assert_eq!(ended(0xd1a1_7777), Some(1));
        assert_eq!(ended(0xd1a1_7777), None);
    }
}
