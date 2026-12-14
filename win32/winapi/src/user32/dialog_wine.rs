// SPDX-License-Identifier: LGPL-2.1-or-later
//! The message box as Wine makes it, ported and kept here so it can be replaced as a unit
//! (misc.rs MessageBoxA/W call it under THE SWITCH, dialog_modal.rs): the MSGBOX template's
//! controls, MSGBOX_OnInit's choice of buttons and its layout, and MSGBOX_DlgProc. Copyright the
//! Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/user32/msgbox.c MSGBOX_OnInit, MSGBOX_DlgProc, MessageBoxIndirectW; dlls/user32/user32.rc MSGBOX (LGPL-2.1-or-later)

use runtime::Context;

use super::HWND;

/// The message box's dialog procedure: not guest code, a reserved address def_dlg_proc
/// (dialog.rs) calls msgbox_dlg_proc for.
pub(crate) const MSGBOX_DLG_PROC: u32 = 0xfafa_0008;

const IDOK: u32 = 1;
const IDCANCEL: u32 = 2;
const IDABORT: u32 = 3;
const IDRETRY: u32 = 4;
const IDIGNORE: u32 = 5;
const IDYES: u32 = 6;
const IDNO: u32 = 7;
const IDHELP: u32 = 9;
const IDTRYAGAIN: u32 = 10;
const IDCONTINUE: u32 = 11;
/// Wine: dlls/user32/resources.h MSGBOX_IDICON (stc1), MSGBOX_IDTEXT.
const MSGBOX_IDICON: u16 = 0x440;
const MSGBOX_IDTEXT: u16 = 0xffff;

const MB_TYPEMASK: u32 = 0xf;
const MB_ICONMASK: u32 = 0xf0;
const MB_DEFMASK: u32 = 0xf00;
const MB_SYSTEMMODAL: u32 = 0x1000;
const MB_TASKMODAL: u32 = 0x2000;
const MB_HELP: u32 = 0x4000;
const MB_TOPMOST: u32 = 0x4_0000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_GROUP: u32 = 0x0002_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_EX_TOPMOST: u32 = 0x8;
const DS_MODALFRAME: u32 = 0x80;
const DS_NOIDLEMSG: u32 = 0x100;
const DS_CENTER: u32 = 0x800;
const BS_DEFPUSHBUTTON: u32 = 1;
const SS_ICON: u32 = 3;
const SS_NOPREFIX: u32 = 0x80;

const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const WM_HELP: u32 = 0x0053;
const DM_SETDEFID: u32 = 0x0401;

/// Wine: MSGBOX_OnInit buttonOrder, with the MSGBOX template's texts (user32.rc).
const BUTTON_ORDER: [(u32, &str); 10] = [
    (IDYES, "&Yes"),
    (IDNO, "&No"),
    (IDOK, "OK"),
    (IDABORT, "&Abort"),
    (IDRETRY, "&Retry"),
    (IDCANCEL, "Cancel"),
    (IDIGNORE, "&Ignore"),
    (IDTRYAGAIN, "&Try Again"),
    (IDCONTINUE, "&Continue"),
    (IDHELP, "Help"),
];

/// The buttons MSGBOX_OnInit keeps for `style`'s MB_TYPEMASK type (an unknown type keeps all
/// the template's but Help, as Wine's switch destroys none), with IDHELP for MB_HELP.
fn shown_buttons(style: u32) -> Vec<u32> {
    let mut keep: Vec<u32> = match style & MB_TYPEMASK {
        0 => vec![IDOK],
        1 => vec![IDOK, IDCANCEL],
        2 => vec![IDABORT, IDRETRY, IDIGNORE],
        3 => vec![IDYES, IDNO, IDCANCEL],
        4 => vec![IDYES, IDNO],
        5 => vec![IDRETRY, IDCANCEL],
        6 => vec![IDCANCEL, IDTRYAGAIN, IDCONTINUE],
        _ => BUTTON_ORDER
            .iter()
            .map(|b| b.0)
            .filter(|&id| id != IDHELP)
            .collect(),
    };
    if style & MB_HELP != 0 {
        keep.push(IDHELP);
    }
    BUTTON_ORDER
        .iter()
        .map(|b| b.0)
        .filter(|id| keep.contains(id))
        .collect()
}

/// `text` broken into lines as DT_WORDBREAK would at `width` characters (Wine measures with
/// DrawText DT_CALCRECT in the dialog font; here each character is the average width).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let para = para.strip_suffix('\r').unwrap_or(para);
        let mut line = String::new();
        for word in para.split(' ') {
            let fits = line
                .chars()
                .count()
                .saturating_add(1)
                .saturating_add(word.chars().count())
                <= width;
            if line.is_empty() || fits {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            } else {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
            }
        }
        lines.push(line);
    }
    lines
}

/// One control of the in-memory template (DLGITEMTEMPLATE, a predefined class ordinal).
struct Item {
    style: u32,
    rect: [i32; 4],
    id: u16,
    class: u16,
    text: String,
}

fn push_wstr(b: &mut Vec<u8>, s: &str) {
    for u in s.encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    b.extend_from_slice(&[0, 0]);
}

fn push_i16(b: &mut Vec<u8>, v: i32) {
    b.extend_from_slice(&(v.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes());
}

/// The DLGTEMPLATE bytes (wide strings) for a message box: Wine's MSGBOX template with only the
/// controls MSGBOX_OnInit keeps, laid out as MSGBOX_OnInit lays them out, in dialog units (a
/// character 4 wide, 8 high), centred (DS_CENTER: Wine centres it on the work area).
fn template(caption: &str, text: &str, style: u32) -> Vec<u8> {
    // Wine: MSGBOX_OnInit "Position everything".
    let buttons = shown_buttons(style);
    let def = ((style & MB_DEFMASK) >> 8) as usize;
    // (Lengths saturate: a guest's text can be any length.)
    let measure = |s: &str| {
        i32::try_from(s.replace('&', "").chars().count())
            .unwrap_or(i32::MAX)
            .saturating_mul(4)
    };
    let (mut bw, mut bh) = (1i32, 1i32);
    for id in &buttons {
        if let Some((_, t)) = BUTTON_ORDER.iter().find(|b| b.0 == *id) {
            bw = bw.max(measure(t));
            bh = bh.max(8);
        }
    }
    bw = bw.max(bh.saturating_mul(2));
    bh = bh.saturating_mul(2);
    bw = bw.saturating_mul(2);
    let bspace = bw.checked_div(3).unwrap_or(0);
    let ileft: i32 = 8;
    let (iwidth, iheight) = if style & MB_ICONMASK != 0 {
        (16i32, 16i32)
    } else {
        (0, 0)
    };
    let lines = wrap(text, 44); // (the template's 176-unit text width)
    let text_w = lines.iter().map(|l| measure(l)).max().unwrap_or(0);
    let theight = i32::try_from(lines.len())
        .unwrap_or(i32::MAX)
        .saturating_mul(8);
    let n = i32::try_from(buttons.len()).unwrap_or(0);
    let tleft = if iwidth != 0 {
        ileft.saturating_add(ileft).saturating_add(iwidth)
    } else {
        ileft
    };
    let row = bw
        .saturating_add(bspace)
        .saturating_mul(n)
        .saturating_sub(bspace); // (the buttons and the spaces between them)
    let twidth = row
        .saturating_add(bspace)
        .saturating_add(bspace)
        .saturating_sub(tleft)
        .max(text_w);
    let tiheight = iheight.max(theight).saturating_add(16);
    let wwidth = tleft.saturating_add(twidth).saturating_add(ileft);
    let wheight = tiheight.saturating_add(bh).saturating_add(8);
    let half = |v: i32| v.checked_div(2).unwrap_or(0);

    let mut items = vec![Item {
        style: WS_CHILD | WS_VISIBLE | SS_ICON,
        rect: [
            ileft,
            half(tiheight.saturating_sub(iheight)),
            iwidth,
            iheight,
        ],
        id: MSGBOX_IDICON,
        class: 0x82,
        text: String::new(),
    }];
    let mut bpos = half(wwidth.saturating_sub(row));
    for (i, id) in buttons.iter().enumerate() {
        let t = BUTTON_ORDER.iter().find(|b| b.0 == *id).map_or("", |b| b.1);
        // (Wine: WS_GROUP on the type's first button; BS_DEFPUSHBUTTON on the default one.)
        let mut s = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
        if i == 0 {
            s |= WS_GROUP;
        }
        if i == def {
            s |= BS_DEFPUSHBUTTON;
        }
        items.push(Item {
            style: s,
            rect: [bpos, tiheight, bw, bh],
            id: *id as u16,
            class: 0x80,
            text: t.to_string(),
        });
        bpos = bpos.saturating_add(bw).saturating_add(bspace);
    }
    items.push(Item {
        style: WS_CHILD | WS_VISIBLE | WS_GROUP | SS_NOPREFIX,
        rect: [
            tleft,
            half(tiheight.saturating_sub(theight)),
            twidth,
            theight,
        ],
        id: MSGBOX_IDTEXT,
        class: 0x82,
        text: text.to_string(),
    });

    // Wine: user32.rc MSGBOX's style (its DS_SETFONT has no FONT, so none is read).
    let dlg_style =
        DS_MODALFRAME | DS_NOIDLEMSG | DS_CENTER | WS_POPUP | WS_VISIBLE | WS_CAPTION | WS_SYSMENU;
    // (MSGBOX_OnInit: HWND_TOPMOST for MB_SYSTEMMODAL, MB_TOPMOST.)
    let topmost =
        style & MB_TOPMOST != 0 || style & (MB_SYSTEMMODAL | MB_TASKMODAL) == MB_SYSTEMMODAL;
    let mut b = Vec::new();
    b.extend_from_slice(&dlg_style.to_le_bytes());
    b.extend_from_slice(&(if topmost { WS_EX_TOPMOST } else { 0 }).to_le_bytes());
    b.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for v in [0, 0, wwidth, wheight] {
        push_i16(&mut b, v);
    }
    b.extend_from_slice(&[0, 0, 0, 0]); // no menu, the dialog class
    push_wstr(&mut b, caption);
    for it in &items {
        while b.len() % 4 != 0 {
            b.push(0);
        }
        b.extend_from_slice(&it.style.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        for v in it.rect {
            push_i16(&mut b, v);
        }
        b.extend_from_slice(&it.id.to_le_bytes());
        b.extend_from_slice(&0xffffu16.to_le_bytes());
        b.extend_from_slice(&it.class.to_le_bytes());
        push_wstr(&mut b, &it.text);
        b.extend_from_slice(&0u16.to_le_bytes()); // no creation data
    }
    b
}

/// MessageBoxIndirectW under THE SWITCH: the box made from the template above and run by
/// DialogBoxIndirectParamW's loop (dialog_modal::run, named by its caption for
/// THESEUS_DIALOG_AUTO); the pressed button's id, or -1 (dialog_modal's failure).
// Wine: dlls/user32/msgbox.c MessageBoxIndirectW
pub(crate) fn message_box(
    ctx: &mut Context,
    rules: &[super::dialog_modal::Rule],
    strict: bool,
    owner: u32,
    text: &str,
    caption: Option<&str>,
    style: u32,
) -> u32 {
    // (A NULL caption: MSGBOX_OnInit's LoadString of IDS_ERROR.)
    let caption = caption.unwrap_or("Error");
    if style & MB_ICONMASK != 0 {
        crate::faked::faked!(
            "user32",
            "MessageBox: the MB_ICON* icon isn't loaded (its place is kept)"
        );
    }
    if style & MB_TASKMODAL != 0 && owner == 0 {
        crate::faked::faked!(
            "user32",
            "MessageBox(MB_TASKMODAL): the thread's other windows aren't disabled"
        );
    }
    crate::faked::faked!(
        "user32",
        "MessageBox: text measured by average character width, not DrawText in the dialog font"
    );
    let bytes = template(caption, text, style);
    let at = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, bytes.len() as u32);
    if at == 0 {
        return 0;
    }
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    let r = super::dialog_modal::run(
        ctx,
        rules,
        strict,
        caption,
        0,
        at,
        owner,
        MSGBOX_DLG_PROC,
        style,
        true,
    );
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, at);
    r as u32
}

/// Wine: dlls/user32/msgbox.c MSGBOX_DlgProc. WM_INITDIALOG (lParam: the MB_* style here, not
/// MSGBOXPARAMS) focuses the default button; a button's WM_COMMAND ends the box with its id,
/// except IDCANCEL (Esc, the close box) without a Cancel button: IDOK for a lone OK button,
/// else nothing (Windows' MessageBox; Wine ends any box with IDCANCEL). Help does nothing.
pub(crate) fn msgbox_dlg_proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    let h = HWND::from_raw(hwnd);
    match msg {
        WM_INITDIALOG => {
            let buttons = shown_buttons(l);
            let def = ((l & MB_DEFMASK) >> 8) as usize;
            if let Some(&id) = buttons.get(def) {
                // (Wine's BM_SETSTYLE(BS_DEFPUSHBUTTON) makes it the button Enter finds; the
                // button control isn't modelled, so the dialog's default id says it. Before the
                // focus: SetFocus activates the box, and a WH_CBT HCBT_ACTIVATE hook may end it
                // there, whose result DM_SETDEFID mustn't overwrite.)
                crate::faked::faked!(
                    kind: "differs",
                    "user32",
                    "MessageBox: the default button is set by DM_SETDEFID, not BM_SETSTYLE(BS_DEFPUSHBUTTON)"
                );
                super::wnd::send_message(ctx, hwnd, DM_SETDEFID, id, 0);
                let b = super::GetDlgItem(ctx, h, id as i32);
                super::SetFocus(ctx, b);
            }
        }
        WM_COMMAND => match w & 0xffff {
            IDCANCEL => {
                let has =
                    |ctx: &mut Context, id: u32| !super::GetDlgItem(ctx, h, id as i32).is_null();
                if has(ctx, IDCANCEL) {
                    super::EndDialog(ctx, h, w as i32);
                } else if has(ctx, IDOK) {
                    super::EndDialog(ctx, h, IDOK as i32);
                }
            }
            IDOK | IDABORT | IDRETRY | IDIGNORE | IDYES | IDNO | IDTRYAGAIN | IDCONTINUE => {
                super::EndDialog(ctx, h, w as i32);
            }
            IDHELP => {
                crate::faked::faked!("user32", "MessageBox: the Help button does nothing");
            }
            _ => {}
        },
        WM_HELP => {
            crate::faked::faked!(
                "user32",
                "MessageBox: WM_HELP isn't passed to MSGBOXPARAMS' callback or the owner"
            );
        }
        _ => {}
    }
    0
}
