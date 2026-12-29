// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// MapDialogRect follows Wine's dlls/user32/dialog.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/dialog.c:
//   Copyright 1993, 1994, 1996 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{
    Ptr,
    user32::{HINSTANCE, HWND},
};

/// Wine: dlls/user32/dialog.c GetDialogBaseUnits (NtUserGetDialogBaseUnits: system font's
/// 8x16 dialog base units packed as MAKELONG(cx, cy)).
#[win32_derive::dllexport]
pub fn GetDialogBaseUnits(_ctx: &mut Context) -> u32 {
    (16u32 << 16) | 8u32
}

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

/// DialogBoxParamA/W: answered without being shown (see `dialog_box`), or run modally
/// (dialog_modal's switch).
pub(crate) fn dialog_box_param(
    ctx: &mut Context,
    hinstance: u32,
    name_at: u32,
    owner: HWND,
    dlgproc: u32,
    param: u64,
    wide: bool,
) -> i64 {
    let name = template_name(ctx, name_at, wide);
    if let super::dialog_modal::Mode::Real { rules, strict } = super::dialog_modal::mode() {
        let Some(at) = named_template_at(ctx, hinstance, name_at, wide) else {
            log::warn!("DialogBoxParam: no dialog template {name}");
            return -1;
        };
        return super::dialog_modal::run_wide(
            ctx,
            &rules,
            strict,
            &name,
            hinstance,
            at,
            owner.to_raw(),
            dlgproc,
            param,
            wide,
        );
    }
    let template = named_template(ctx, hinstance, name_at, wide);
    dialog_box(name, template.as_deref()).into()
}

// Wine: dlls/user32/dialog.c DialogBoxParamA
pub fn DialogBoxParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u8>,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    dialog_box_param(
        ctx,
        hInstance,
        lpTemplateName.addr,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.into(),
        false,
    ) as i32
}

// Wine: dlls/user32/dialog.c DialogBoxParamW
pub fn DialogBoxParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: Ptr<u16>, /* WSTR */
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    dialog_box_param(
        ctx,
        hInstance,
        lpTemplateName.addr,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.into(),
        true,
    ) as i32
}

/// A dialog from a template in memory (Halo's warning, error and EULA dialogs): not shown, as
/// DialogBoxParamA's.
pub(crate) fn dialog_box_indirect_param(
    ctx: &mut Context,
    hinstance: u32,
    template_at: u32,
    owner: HWND,
    dlgproc: u32,
    param: u64,
) -> i64 {
    if let super::dialog_modal::Mode::Real { rules, strict } = super::dialog_modal::mode() {
        let name = super::dialog_create::indirect_name(&ctx.memory.bytes, template_at);
        return super::dialog_modal::run_wide(
            ctx,
            &rules,
            strict,
            &name,
            hinstance,
            template_at,
            owner.to_raw(),
            dlgproc,
            param,
            false,
        );
    }
    let template = memory_template(ctx, template_at);
    dialog_box(
        format!("template at {template_at:#x}, init param {param:#x}"),
        template.as_deref(),
    )
    .into()
}

// Wine: dlls/user32/dialog.c DialogBoxIndirectParamA
pub fn DialogBoxIndirectParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    hDialogTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> i32 {
    dialog_box_indirect_param(
        ctx,
        hInstance,
        hDialogTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.into(),
    ) as i32
}

/// CreateDialogIndirectParamA/W: a modeless dialog from a template in memory, the dialog and its
/// controls (dialog_create) under THE SWITCH (dialog_modal); without it none is created (NULL),
/// as before.
pub(crate) fn create_dialog_indirect_param(
    ctx: &mut Context,
    hinstance: u32,
    template_at: u32,
    parent: HWND,
    dlgproc: u32,
    param: u64,
    wide: bool,
) -> HWND {
    if super::dialog_modal::mode() == super::dialog_modal::Mode::Fake {
        let suffix = if wide { 'W' } else { 'A' };
        log::warn!("CreateDialogIndirectParam{suffix}(template at {template_at:#x}): not created");
        // (Issue 1032: logged only as a warning.)
        crate::faked::faked!(
            "user32",
            "CreateDialogIndirectParam: no dialog is created (NULL)"
        );
        return HWND::null();
    }
    super::dialog_create::create_indirect_wide(
        ctx,
        hinstance,
        template_at,
        parent.to_raw(),
        dlgproc,
        param,
        wide,
    )
}

// Wine: dlls/user32/dialog.c CreateDialogIndirectParamA (DIALOG_CreateIndirect)
pub fn CreateDialogIndirectParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    create_dialog_indirect_param(
        ctx,
        hInstance,
        lpTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.into(),
        false,
    )
}

/// Wine: dlls/user32/dialog.c CreateDialogIndirectParamW (DIALOG_CreateIndirect).
pub fn CreateDialogIndirectParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplate: u32,
    hWndParent: HWND,
    lpDialogFunc: Ptr<()>, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    create_dialog_indirect_param(
        ctx,
        hInstance,
        lpTemplate,
        hWndParent,
        lpDialogFunc.addr,
        dwInitParam.into(),
        true,
    )
}

/// Wine: dlls/user32/dialog.c GetNextDlgGroupItem.
#[win32_derive::dllexport]
pub fn GetNextDlgGroupItem(ctx: &mut Context, hDlg: HWND, hCtl: HWND, bPrevious: bool) -> HWND {
    const GW_HWNDNEXT: u32 = 2;
    const GW_CHILD: u32 = 5;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_DISABLED: u32 = 0x0800_0000;
    const WS_GROUP: u32 = 0x0002_0000;
    const WS_EX_CONTROLPARENT: u32 = 0x0001_0000;

    let style_of =
        |h: HWND| super::wnd::with_window(h, |w| (w.style, w.ex_style)).unwrap_or((0, 0));
    let enabled_vis = |st: u32| (st & (WS_VISIBLE | WS_DISABLED)) == WS_VISIBLE;
    let get_win = |ctx: &mut Context, h: HWND, cmd: u32| {
        HWND::from_raw(super::GetWindow(ctx, h.to_raw(), cmd))
    };

    let mut ctrl = if hDlg == hCtl { HWND::null() } else { hCtl };
    if ctrl.is_null() && bPrevious {
        return HWND::null();
    }
    if !ctrl.is_null() {
        if !super::IsChild(ctx, hDlg, ctrl) {
            return HWND::null();
        }
    } else {
        ctrl = get_win(ctx, hDlg, GW_CHILD);
        if ctrl.is_null() {
            return HWND::null();
        }
        if enabled_vis(style_of(ctrl).0) {
            return ctrl;
        }
    }

    let mut ret = ctrl;
    let mut hwnd = ctrl;
    let mut last_group = HWND::null();
    let mut looped = false;
    let mut skipping = false;

    for _ in 0..4096 {
        let mut next = get_win(ctx, hwnd, GW_HWNDNEXT);
        while next.is_null() {
            let parent = super::GetParent(ctx, hwnd);
            if parent == hDlg || parent.is_null() {
                if looped {
                    return ret;
                }
                looped = true;
                next = get_win(ctx, hDlg, GW_CHILD);
                break;
            }
            hwnd = parent;
            next = get_win(ctx, hwnd, GW_HWNDNEXT);
        }
        if next.is_null() {
            return ret;
        }
        hwnd = next;

        for _ in 0..64 {
            let (st, ex) = style_of(hwnd);
            if ex & WS_EX_CONTROLPARENT != 0 && enabled_vis(st) {
                let child = get_win(ctx, hwnd, GW_CHILD);
                if !child.is_null() {
                    hwnd = child;
                    continue;
                }
            }
            break;
        }

        let (st, _) = style_of(hwnd);
        if st & WS_GROUP != 0 {
            last_group = hwnd;
            if !skipping {
                skipping = true;
            }
        }
        if hwnd == ctrl {
            if !skipping || last_group == hwnd {
                break;
            }
            hwnd = last_group;
            skipping = false;
            looped = false;
        }
        if !skipping && enabled_vis(style_of(hwnd).0) {
            ret = hwnd;
            if !bPrevious {
                break;
            }
        }
    }
    ret
}

/// Wine: dlls/user32/dialog.c DIALOG_DlgDirListW / DIALOG_DlgDirListA.
#[allow(clippy::too_many_arguments)]
fn dlg_dir_list(
    ctx: &mut Context,
    hdlg: HWND,
    spec_ptr: u32,
    id_lbox: i32,
    id_static: i32,
    mut attrib: u32,
    wide: bool,
    combo: bool,
) -> i32 {
    const DDL_DIRECTORY: u32 = 0x0010;
    const DDL_DRIVES: u32 = 0x4000;
    const DDL_EXCLUSIVE: u32 = 0x8000;
    const DDL_POSTMSGS: u32 = 0x2000;
    const ERROR_NO_WILDCARD_CHARACTERS: u32 = 1417;
    const LB_RESETCONTENT: u32 = 0x0184;
    const LB_DIR: u32 = 0x018d;
    const CB_RESETCONTENT: u32 = 0x014b;
    const CB_DIR: u32 = 0x0145;

    let set_cwd = |ctx: &mut Context, s: &str| -> bool {
        let mut bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        bytes.extend_from_slice(&[0, 0]);
        super::controls::with_guest_bytes(ctx, &bytes, |ctx, at| {
            crate::kernel32::SetCurrentDirectoryW(ctx, Ptr::new(at))
        })
    };

    let orig = if spec_ptr == 0 {
        None
    } else {
        let s = if wide {
            super::guestmem::str_w(&ctx.memory, spec_ptr)
        } else {
            super::guestmem::str_a(&ctx.memory, spec_ptr)
        };
        let Some(s) = s else {
            crate::guest::bad_pointer("DlgDirList", spec_ptr);
            return 0;
        };
        Some(s)
    };

    let mask: String = match orig.as_deref() {
        None | Some("") => "*".to_string(),
        Some(spec) => {
            if set_cwd(ctx, spec) {
                "*".to_string()
            } else {
                if !spec.contains('*') && !spec.contains('?') {
                    crate::kernel32::set_last_error(ERROR_NO_WILDCARD_CHARACTERS);
                    return 0;
                }
                let sep_pos = spec.rfind(['\\', '/']).or_else(|| spec.find(':'));
                if let Some(pos) = sep_pos {
                    let next = pos.saturating_add(1);
                    let (dir, rest) = if spec.as_bytes().get(pos) == Some(&b':') {
                        (
                            spec.get(..next).unwrap_or(""),
                            spec.get(next..).unwrap_or(""),
                        )
                    } else if pos == 0 {
                        (spec.get(..1).unwrap_or(""), spec.get(1..).unwrap_or(""))
                    } else {
                        (
                            spec.get(..pos).unwrap_or(""),
                            spec.get(next..).unwrap_or(""),
                        )
                    };
                    if !set_cwd(ctx, dir) {
                        return 0;
                    }
                    rest.to_string()
                } else {
                    spec.to_string()
                }
            }
        }
    };

    if id_lbox != 0 {
        let lb = super::GetDlgItem(ctx, hdlg, id_lbox);
        if !lb.is_null() {
            if attrib == DDL_DRIVES {
                attrib |= DDL_EXCLUSIVE;
            }
            let reset_msg = if combo {
                CB_RESETCONTENT
            } else {
                LB_RESETCONTENT
            };
            let dir_msg = if combo { CB_DIR } else { LB_DIR };
            // Always send synchronously rather than posting with a temporary stack string
            // pointer (DDL_POSTMSGS with a guest stack scratch pointer would be use-after-return).
            let _ = DDL_POSTMSGS;
            super::SendMessageW(ctx, lb, reset_msg, 0, 0);

            let send_dir = |ctx: &mut Context, flags: u32, pat: &str| {
                let mut bytes: Vec<u8> = pat.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                bytes.extend_from_slice(&[0, 0]);
                super::controls::with_guest_bytes(ctx, &bytes, |ctx, at| {
                    super::SendMessageW(ctx, lb, dir_msg, flags, at);
                });
            };
            if attrib & DDL_DIRECTORY != 0 {
                if attrib & DDL_EXCLUSIVE == 0 {
                    send_dir(ctx, attrib & !(DDL_DIRECTORY | DDL_DRIVES), &mask);
                }
                send_dir(
                    ctx,
                    (attrib & (DDL_DIRECTORY | DDL_DRIVES)) | DDL_EXCLUSIVE,
                    "*.*",
                );
            } else {
                send_dir(ctx, attrib, &mask);
            }
        }
    }

    let upper_mask = mask.to_uppercase();
    if id_static != 0 {
        let st = super::GetDlgItem(ctx, hdlg, id_static);
        if !st.is_null() {
            let cwd = super::controls::with_guest_bytes(ctx, &[0u8; 520], |ctx, at| {
                let n = crate::kernel32::GetCurrentDirectoryW(ctx, 260, Ptr::new(at));
                if n > 0 && n < 260 {
                    super::guestmem::str_w(&ctx.memory, at)
                } else {
                    None
                }
            });
            if let Some(s) = cwd {
                let mut units: Vec<u16> = s.to_lowercase().encode_utf16().collect();
                // Cap within with_guest_bytes's 0x1000-byte limit with trailing NUL.
                units.truncate(0x7ff);
                units.push(0);
                let lower: Vec<u8> = units.into_iter().flat_map(u16::to_le_bytes).collect();
                super::controls::with_guest_bytes(ctx, &lower, |ctx, at| {
                    SetDlgItemTextW(ctx, hdlg, id_static, Ptr::new(at));
                });
            }
        }
    }

    if spec_ptr != 0
        && let Some(ref orig_s) = orig
        && !orig_s.is_empty()
    {
        if wide {
            let orig_units = orig_s.encode_utf16().count();
            let units: Vec<u16> = upper_mask.encode_utf16().collect();
            if units.len() <= orig_units {
                let out: Vec<u8> = units
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .chain([0, 0])
                    .collect();
                crate::guest::write_user(&mut ctx.memory, spec_ptr, &out);
            }
        } else {
            let orig_bytes = orig_s.encode_utf16().count();
            let mut out: Vec<u8> = upper_mask
                .encode_utf16()
                .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
                .collect();
            if out.len() <= orig_bytes {
                out.push(0);
                crate::guest::write_user(&mut ctx.memory, spec_ptr, &out);
            }
        }
    }
    1
}

/// Wine: dlls/user32/dialog.c DIALOG_DlgDirSelect.
fn dlg_dir_select(
    ctx: &mut Context,
    hdlg: HWND,
    out_ptr: u32,
    len: i32,
    id: i32,
    wide: bool,
    combo: bool,
) -> bool {
    const LB_GETCURSEL: u32 = 0x0188;
    const LB_GETTEXT: u32 = 0x0189;
    const LB_GETTEXTLEN: u32 = 0x018a;
    const CB_GETCURSEL: u32 = 0x0147;
    const CB_GETLBTEXT: u32 = 0x0148;
    const CB_GETLBTEXTLEN: u32 = 0x0149;

    let lb = super::GetDlgItem(ctx, hdlg, id);
    if lb.is_null() {
        return false;
    }
    let item = super::SendMessageW(
        ctx,
        lb,
        if combo { CB_GETCURSEL } else { LB_GETCURSEL },
        0,
        0,
    ) as i32;
    if item < 0 {
        return false;
    }
    let size = super::SendMessageW(
        ctx,
        lb,
        if combo {
            CB_GETLBTEXTLEN
        } else {
            LB_GETTEXTLEN
        },
        item as u32,
        0,
    ) as i32;
    if size < 0 {
        return false;
    }
    let Some(need_bytes) = (size as usize)
        .checked_add(2)
        .and_then(|n| n.checked_mul(2))
    else {
        return false;
    };
    const MAX_SELECT_BYTES: usize = 1 << 20;
    if need_bytes > MAX_SELECT_BYTES {
        return false;
    }
    let get_msg = if combo { CB_GETLBTEXT } else { LB_GETTEXT };
    let raw = if need_bytes <= 0x1000 {
        super::controls::with_guest_bytes(ctx, &vec![0u8; need_bytes], |ctx, at| {
            super::SendMessageW(ctx, lb, get_msg, item as u32, at);
            super::guestmem::str_w(&ctx.memory, at).unwrap_or_default()
        })
    } else {
        let ptr = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, need_bytes as u32)
            .unwrap_or(0);
        if ptr == 0 {
            return false;
        }
        super::SendMessageW(ctx, lb, get_msg, item as u32, ptr);
        let s = super::guestmem::str_w(&ctx.memory, ptr).unwrap_or_default();
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, ptr);
        s
    };

    let (is_dir_or_drive, result) = if let Some(inner) = raw.strip_prefix('[') {
        if let Some(drv) = inner.strip_prefix('-') {
            let ch = drv.chars().next().unwrap_or('c');
            (true, format!("{ch}:"))
        } else {
            let dir = inner.strip_suffix(']').unwrap_or(inner);
            (true, format!("{dir}\\"))
        }
    } else if !raw.contains('.') {
        (false, format!("{raw}."))
    } else {
        (false, raw)
    };

    if out_ptr != 0 && len > 0 {
        if wide {
            let units: Vec<u16> = result.encode_utf16().collect();
            let n = units.len().min((len as usize).saturating_sub(1));
            let mut out = Vec::with_capacity(n.saturating_add(1).saturating_mul(2));
            for u in units.get(..n).unwrap_or(&[]) {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
            crate::guest::write_user(&mut ctx.memory, out_ptr, &out);
        } else {
            let bytes: Vec<u8> = result
                .encode_utf16()
                .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
                .collect();
            let n = bytes.len().min((len as usize).saturating_sub(1));
            let mut out = Vec::with_capacity(n.saturating_add(1));
            out.extend_from_slice(bytes.get(..n).unwrap_or(&[]));
            out.push(0);
            crate::guest::write_user(&mut ctx.memory, out_ptr, &out);
        }
    }
    is_dir_or_drive
}

/// Wine: dlls/user32/dialog.c DlgDirListA.
#[win32_derive::dllexport]
pub fn DlgDirListA(
    ctx: &mut Context,
    hDlg: HWND,
    lpPathSpec: u32,
    nIDListBox: i32,
    nIDStaticPath: i32,
    uFileType: u32,
) -> i32 {
    dlg_dir_list(
        ctx,
        hDlg,
        lpPathSpec,
        nIDListBox,
        nIDStaticPath,
        uFileType,
        false,
        false,
    )
}

/// Wine: dlls/user32/dialog.c DlgDirListW.
#[win32_derive::dllexport]
pub fn DlgDirListW(
    ctx: &mut Context,
    hDlg: HWND,
    lpPathSpec: u32,
    nIDListBox: i32,
    nIDStaticPath: i32,
    uFileType: u32,
) -> i32 {
    dlg_dir_list(
        ctx,
        hDlg,
        lpPathSpec,
        nIDListBox,
        nIDStaticPath,
        uFileType,
        true,
        false,
    )
}

/// Wine: dlls/user32/dialog.c DlgDirListComboBoxA.
#[win32_derive::dllexport]
pub fn DlgDirListComboBoxA(
    ctx: &mut Context,
    hDlg: HWND,
    lpPathSpec: u32,
    nIDComboBox: i32,
    nIDStaticPath: i32,
    uFileType: u32,
) -> i32 {
    dlg_dir_list(
        ctx,
        hDlg,
        lpPathSpec,
        nIDComboBox,
        nIDStaticPath,
        uFileType,
        false,
        true,
    )
}

/// Wine: dlls/user32/dialog.c DlgDirListComboBoxW.
#[win32_derive::dllexport]
pub fn DlgDirListComboBoxW(
    ctx: &mut Context,
    hDlg: HWND,
    lpPathSpec: u32,
    nIDComboBox: i32,
    nIDStaticPath: i32,
    uFileType: u32,
) -> i32 {
    dlg_dir_list(
        ctx,
        hDlg,
        lpPathSpec,
        nIDComboBox,
        nIDStaticPath,
        uFileType,
        true,
        true,
    )
}

/// Wine: dlls/user32/dialog.c DlgDirSelectExA.
#[win32_derive::dllexport]
pub fn DlgDirSelectExA(
    ctx: &mut Context,
    hwndDlg: HWND,
    lpString: u32,
    chCount: i32,
    idListBox: i32,
) -> bool {
    dlg_dir_select(ctx, hwndDlg, lpString, chCount, idListBox, false, false)
}

/// Wine: dlls/user32/dialog.c DlgDirSelectExW.
#[win32_derive::dllexport]
pub fn DlgDirSelectExW(
    ctx: &mut Context,
    hwndDlg: HWND,
    lpString: u32,
    chCount: i32,
    idListBox: i32,
) -> bool {
    dlg_dir_select(ctx, hwndDlg, lpString, chCount, idListBox, true, false)
}

/// Wine: dlls/user32/dialog.c DlgDirSelectComboBoxExA.
#[win32_derive::dllexport]
pub fn DlgDirSelectComboBoxExA(
    ctx: &mut Context,
    hwndDlg: HWND,
    lpString: u32,
    cchOut: i32,
    idComboBox: i32,
) -> bool {
    dlg_dir_select(ctx, hwndDlg, lpString, cchOut, idComboBox, false, true)
}

/// Wine: dlls/user32/dialog.c DlgDirSelectComboBoxExW.
#[win32_derive::dllexport]
pub fn DlgDirSelectComboBoxExW(
    ctx: &mut Context,
    hwndDlg: HWND,
    lpString: u32,
    cchOut: i32,
    idComboBox: i32,
) -> bool {
    dlg_dir_select(ctx, hwndDlg, lpString, cchOut, idComboBox, true, true)
}

/// The guest address of dialog resource `p` (a name or MAKEINTRESOURCE) in `module`.
fn named_template_at(ctx: &Context, module: u32, p: u32, wide: bool) -> Option<u32> {
    let name: Vec<u16>;
    let rname = if p < 0x1_0000 {
        exe::ResourceName::Id(p)
    } else {
        name = template_name(ctx, p, wide).encode_utf16().collect();
        exe::ResourceName::Name(widestring::U16Str::from_slice(&name))
    };
    let state = crate::kernel32::lock();
    let b = state.find_resource_in(ctx, module, exe::ResourceName::Id(RT_DIALOG), rname)?;
    // (The resource is a slice of guest memory: its offset there is its address.)
    let off = (b.as_ptr() as usize).checked_sub(ctx.memory.bytes.as_ptr() as usize)?;
    u32::try_from(off).ok()
}

/// CreateDialogParamA/W: under THE SWITCH (dialog_modal) the template's dialog (dialog_create);
/// without the switch or a template, the old stand-in dialog without controls (faked,
/// create_dialog), which is never the host canvas.
pub(crate) fn create_dialog_param(
    ctx: &mut Context,
    hinstance: u32,
    template: u32,
    parent: HWND,
    dlgproc: u32,
    param: u64,
    wide: bool,
) -> HWND {
    if super::dialog_modal::mode() == super::dialog_modal::Mode::Fake {
        no_dialog_controls(); // (no controls are made from the template: issue 1032)
        // (Its default push button's id: the dialog's idResult, as DIALOG_CreateControls.)
        let default_id = named_template(ctx, hinstance, template, wide)
            .as_deref()
            .and_then(parse_template)
            .and_then(|t| t.default_id);
        return super::wnd::create_dialog_wide(
            ctx,
            parent.to_raw(),
            dlgproc,
            param,
            wide,
            default_id,
        );
    }
    if let Some(at) = named_template_at(ctx, hinstance, template, wide) {
        return super::dialog_create::create_indirect_wide(
            ctx,
            hinstance,
            at,
            parent.to_raw(),
            dlgproc,
            param,
            wide,
        );
    }
    no_dialog_controls(); // (no template: no controls; issue 1032)
    super::wnd::create_dialog_wide(ctx, parent.to_raw(), dlgproc, param, wide, None)
}

/// CheckDlgButton: BM_SETCHECK to the control (SendDlgItemMessageW); TRUE, with or without one.
// Wine: dlls/user32/dialog.c CheckDlgButton
#[win32_derive::dllexport(nolock)]
pub fn CheckDlgButton(
    ctx: &mut Context,
    hDlg: HWND,
    nIDButton: i32,
    uCheck: u32, /* DLG_BUTTON_CHECK_STATE */
) -> bool {
    const BM_SETCHECK: u32 = 0x00f1;
    SendDlgItemMessageW(ctx, hDlg, nIDButton, BM_SETCHECK, uCheck, 0);
    true
}

/// Dialogs here have no controls (their templates' items aren't made): the item functions find
/// none, reported (issue 1032: they failed silently).
fn no_dialog_controls() {
    crate::faked::faked!(
        "user32",
        "dialog item functions: dialogs have no controls (the template's items aren't made)"
    );
}

// provenance: wine-informed dlls/user32/dialog.c EndDialog (LGPL-2.1-or-later)
/// Wine: dlls/user32/dialog.c EndDialog: FALSE for a window that isn't a dialog
/// (DIALOG_get_info(hwnd, FALSE)); a dialog is hidden (SetWindowPos SWP_HIDEWINDOW), its owner
/// enabled, and a WM_NULL posted to wake its loop. TRUE. The result is kept for the modal loop
/// (dialog_modal), which runs only under THE SWITCH there.
pub fn EndDialog(ctx: &mut Context, hDlg: HWND, nResult: i32) -> bool {
    end_dialog(ctx, hDlg, nResult.into())
}

/// EndDialog with a 64-bit program's whole INT_PTR.
pub(crate) fn end_dialog(ctx: &mut Context, hDlg: HWND, result: i64) -> bool {
    if !super::wnd::is_dialog(ctx, hDlg.to_raw()) {
        return false;
    }
    // (Wine: dlgInfo->idResult = retval, DF_END: the modal loop, dialog_modal, ends with it.)
    with_info(|m| {
        if let Some(i) = m.get_mut(&hDlg.to_raw()) {
            i.id_result = result as u32;
            i.ended = true;
        }
    });
    with_end_results(|m| m.insert(hDlg.to_raw(), result));
    // (Not GetWindowLongA, which 64-bit code may not ask for this.)
    let owner = super::wnd::get_window_long(hDlg, -8); // GWLP_HWNDPARENT
    if owner != 0 {
        super::EnableWindow(ctx, HWND::from_raw(owner), true);
    }
    // Hidden as SetWindowPos(SWP_HIDEWINDOW | SWP_NOACTIVATE) hides it: no WM_SHOWWINDOW and no
    // activation messages (ShowWindow would send them).
    super::wnd::set_visible(hDlg, 0);
    super::PostMessageA(ctx, hDlg, 0, 0, 0); // WM_NULL
    true
}

/// SendDlgItemMessageA: the message to GetDlgItem's control (SendMessageA), 0 when the dialog
/// has no such control.
// Wine: dlls/user32/dialog.c SendDlgItemMessageA
#[win32_derive::dllexport(nolock)]
pub fn SendDlgItemMessageA(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let ctrl = super::GetDlgItem(ctx, hDlg, nIDDlgItem);
    if ctrl.is_null() {
        return 0;
    }
    super::SendMessageA(ctx, ctrl, Msg, wParam, lParam)
}

/// SendDlgItemMessageW: the message to GetDlgItem's control (SendMessageW), 0 when the dialog
/// has no such control.
// Wine: dlls/user32/dialog.c SendDlgItemMessageW
#[win32_derive::dllexport(nolock)]
pub fn SendDlgItemMessageW(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    Msg: u32,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let ctrl = super::GetDlgItem(ctx, hDlg, nIDDlgItem);
    if ctrl.is_null() {
        return 0;
    }
    super::SendMessageW(ctx, ctrl, Msg, wParam, lParam)
}

/// SetDlgItemTextA: WM_SETTEXT to the control (SendDlgItemMessageA); FALSE with no such control.
// Wine: dlls/user32/dialog.c SetDlgItemTextA
#[win32_derive::dllexport(nolock)]
pub fn SetDlgItemTextA(ctx: &mut Context, hDlg: HWND, nIDDlgItem: i32, lpString: u32) -> bool {
    const WM_SETTEXT: u32 = 0x000c;
    SendDlgItemMessageA(ctx, hDlg, nIDDlgItem, WM_SETTEXT, 0, lpString) != 0
}

/// GetDlgItemTextA: the buffer emptied, then WM_GETTEXT to the control (SendDlgItemMessageA):
/// the text's length, 0 with no such control.
// Wine: dlls/user32/dialog.c GetDlgItemTextA
#[win32_derive::dllexport(nolock)]
pub fn GetDlgItemTextA(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    lpString: u32,
    cchMax: i32,
) -> u32 {
    const WM_GETTEXT: u32 = 0x000d;
    if cchMax > 0 && lpString != 0 && !crate::guest::write_user(&mut ctx.memory, lpString, &[0]) {
        crate::guest::bad_pointer("GetDlgItemTextA", lpString);
    }
    SendDlgItemMessageA(ctx, hDlg, nIDDlgItem, WM_GETTEXT, cchMax as u32, lpString)
}

/// The guest addresses of the builtin DefDlgProcA and DefDlgProcW for a program that doesn't
/// import them (reserved.rs registers them on every path): the "#32770" class's and
/// create_dialog's window procedure, so GetWindowLong(GWL_WNDPROC), CallWindowProc and a
/// direct guest call reach them. Beside kernel32's and msvcrt's reserved addresses.
pub const DEF_DLG_PROC_A: u32 = 0xfafa_0006;
pub const DEF_DLG_PROC_W: u32 = 0xfafa_0007;

const DWLP_MSGRESULT: usize = 0;

/// DWLP_DLGPROC's offset: it follows DWLP_MSGRESULT, an LRESULT (winuser.h), so it is 4 in a
/// 32-bit program and 8 in a 64-bit one.
fn dwlp_dlgproc_at(long: bool) -> usize {
    if long { 8 } else { 4 }
}

/// Keep the dialog procedure at DWLP_DLGPROC, a pointer of the program's size.
pub(crate) fn set_dlg_proc(long: bool, hwnd: u32, dlgproc: u32) {
    if long {
        super::wnd::set_extra_qword(hwnd, dwlp_dlgproc_at(long), dlgproc.into());
    } else {
        super::wnd::set_extra_dword(hwnd, dwlp_dlgproc_at(long), dlgproc);
    }
}

/// The dialog procedure at DWLP_DLGPROC; 0 for none, and for a 64-bit program's value that
/// isn't an address of its memory (logged).
fn dlg_proc_of(long: bool, hwnd: u32) -> u32 {
    if !long {
        return super::wnd::extra_dword(hwnd, dwlp_dlgproc_at(long)).unwrap_or(0);
    }
    let value = super::wnd::extra_qword(hwnd, dwlp_dlgproc_at(long)).unwrap_or(0);
    u32::try_from(value).unwrap_or_else(|_| {
        log::warn!("DefDlgProc: DWLP_DLGPROC {value:#x} isn't the program's memory");
        0
    })
}

/// A dialog's DIALOGINFO (Wine: dlls/user32/defdlg.c DIALOG_get_info): only what's used here,
/// the default button's id (idResult). A window has one once create_dialog made it or
/// DefDlgProc ran for it (IsDialogMessage's "is a dialog" test, Wine's NtUserGetDialogInfo).
#[derive(Clone, Copy)]
struct DlgInfo {
    id_result: u32,
    /// EndDialog was called (Wine: DF_END): id_result is its result.
    ended: bool,
    /// Made from its template by dialog_create (mark_made): never the host canvas
    /// (wnd::take_host_window). (create_dialog's stand-in keeps its old behaviour.)
    made: bool,
    /// The control the focus goes back to (Wine: hwndFocus; DEFDLG_SaveFocus/RestoreFocus).
    focus: u32,
    /// Dialog base units (default 8x16 system font, overridden by dialog_create DS_SETFONT).
    x_base_unit: i32,
    y_base_unit: i32,
}

static DLG_INFO: std::sync::Mutex<Option<std::collections::HashMap<u32, DlgInfo>>> =
    std::sync::Mutex::new(None);

fn with_info<R>(f: impl FnOnce(&mut std::collections::HashMap<u32, DlgInfo>) -> R) -> R {
    let mut m = DLG_INFO.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(Default::default))
}

/// What EndDialog was last handed for a dialog, whole: DlgInfo's idResult keeps the low half.
static END_RESULTS: std::sync::Mutex<Option<std::collections::HashMap<u32, i64>>> =
    std::sync::Mutex::new(None);

fn with_end_results<R>(f: impl FnOnce(&mut std::collections::HashMap<u32, i64>) -> R) -> R {
    let mut m = END_RESULTS.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(Default::default))
}

/// EndDialog's whole result once it was called for `hwnd`.
pub(crate) fn ended_result(hwnd: u32) -> Option<i64> {
    let low = ended(hwnd)?;
    Some(with_end_results(|m| m.get(&hwnd).copied()).unwrap_or_else(|| (low as i32).into()))
}

/// The dialog's result as it stands: EndDialog's whole one, else its default id.
pub(crate) fn result_as_it_stands(hwnd: u32) -> Option<i64> {
    ended_result(hwnd).or_else(|| id_result(hwnd).map(|r| (r as i32).into()))
}

/// Make `hwnd`'s dialog info: idResult the template's default push button, else IDOK (Wine:
/// DIALOG_get_info's IDOK, DIALOG_CreateControls' BS_DEFPUSHBUTTON id; both before
/// WM_INITDIALOG, so a DM_SETDEFID there wins).
pub(crate) fn init_info(hwnd: u32, default_id: Option<u32>) {
    with_end_results(|m| m.remove(&hwnd));
    with_info(|m| {
        m.insert(
            hwnd,
            DlgInfo {
                id_result: default_id.unwrap_or(IDOK),
                ended: false,
                made: false,
                focus: 0,
                x_base_unit: 8,
                y_base_unit: 16,
            },
        )
    });
}

/// Record the dialog template's computed base units (Wine: DIALOGINFO.xBaseUnit/yBaseUnit).
pub(crate) fn set_base_units(hwnd: u32, bx: i32, by: i32) {
    with_info(|m| {
        if let Some(i) = m.get_mut(&hwnd) {
            i.x_base_unit = bx;
            i.y_base_unit = by;
        }
    });
}

/// EndDialog's result once it was called for `hwnd` (Wine: DF_END and idResult).
pub(crate) fn ended(hwnd: u32) -> Option<u32> {
    with_info(|m| m.get(&hwnd).filter(|i| i.ended).map(|i| i.id_result))
}

/// The dialog's result as it stands (Wine: dlgInfo->idResult): EndDialog's, else its default id.
pub(crate) fn id_result(hwnd: u32) -> Option<u32> {
    with_info(|m| m.get(&hwnd).map(|i| i.id_result))
}

/// Marks `hwnd` as made from its template (dialog_create).
pub(crate) fn mark_made(hwnd: u32) {
    with_info(|m| {
        if let Some(i) = m.get_mut(&hwnd) {
            i.made = true;
        }
    });
}

/// Whether `hwnd` was made from its template (mark_made).
pub(crate) fn made(hwnd: u32) -> bool {
    with_info(|m| m.get(&hwnd).is_some_and(|i| i.made))
}

/// DEFDLG_SaveFocus: the focus, when it is in dialog `hwnd`, is where WM_ACTIVATE/WM_SETFOCUS
/// put it back.
// provenance: wine-informed dlls/user32/defdlg.c DEFDLG_SaveFocus (LGPL-2.1-or-later)
fn save_focus(ctx: &mut Context, hwnd: u32) {
    let focus = super::GetFocus(ctx).to_raw();
    if focus == 0 || !super::IsChild(ctx, HWND::from_raw(hwnd), HWND::from_raw(focus)) {
        return;
    }
    with_info(|m| {
        if let Some(i) = m.get_mut(&hwnd) {
            i.focus = focus;
        }
    });
}

/// DEFDLG_RestoreFocus: the focus back on the saved control; with none (or the dialog itself),
/// unless `just_activate`, on the first visible enabled WS_TABSTOP control, else the first
/// visible enabled one. Nothing for a minimized dialog or after EndDialog. The saved control is
/// forgotten.
// provenance: wine-port dlls/user32/defdlg.c DEFDLG_RestoreFocus, DEFDLG_SetFocus (LGPL-2.1-or-later)
// (Wine's control flow step by step: a port, in part, as wnd.rs min_max_info.)
fn restore_focus(ctx: &mut Context, hwnd: u32, just_activate: bool) {
    const DLGC_HASSETSEL: u32 = 0x8;
    const WM_GETDLGCODE: u32 = 0x0087;
    const EM_SETSEL: u32 = 0x00b1;
    if super::IsIconic(ctx, HWND::from_raw(hwnd)) {
        return;
    }
    let Some(info) = with_info(|m| m.get(&hwnd).copied()) else {
        return;
    };
    if info.ended {
        return;
    }
    let mut focus = info.focus;
    if !super::wnd::is_window(focus) || focus == hwnd {
        if just_activate {
            return;
        }
        const WS_EX_CONTROLPARENT: u32 = 0x1_0000;
        if super::wnd::children(hwnd).into_iter().any(|c| {
            super::wnd::with_window(HWND::from_raw(c), |w| w.ex_style & WS_EX_CONTROLPARENT != 0)
                .unwrap_or(false)
        }) {
            crate::faked::faked!(
                "user32",
                "dialog focus: the first tab stop is looked for among the dialog's direct children only, not inside WS_EX_CONTROLPARENT ones (Wine: DIALOG_GetNextTabItem descends)"
            );
        }
        focus = super::wnd::next_tab_stop(hwnd, None, false)
            .or_else(|| super::wnd::first_visible_enabled_child(hwnd))
            .unwrap_or(0);
        if !super::wnd::is_window(focus) {
            return;
        }
    }
    if !just_activate
        && super::wnd::send_message(ctx, focus, WM_GETDLGCODE, 0, 0) & DLGC_HASSETSEL != 0
    {
        super::wnd::send_message(ctx, focus, EM_SETSEL, 0, u32::MAX);
    }
    super::SetFocus(ctx, HWND::from_raw(focus));
    with_info(|m| {
        if let Some(i) = m.get_mut(&hwnd) {
            i.focus = 0;
        }
    });
}

/// Whether `hwnd` has dialog info (Wine: NtUserGetDialogInfo(hwnd) != NULL).
pub(crate) fn has_info(hwnd: u32) -> bool {
    with_info(|m| m.contains_key(&hwnd))
}

/// DestroyWindow: the window's dialog info goes (Wine: DEFDLG_Proc WM_NCDESTROY).
pub(crate) fn forget(hwnd: u32) {
    with_info(|m| m.remove(&hwnd));
    with_end_results(|m| m.remove(&hwnd));
}

/// Some(wide) when `addr` is one of the reserved builtin dialog procedures.
pub(crate) fn reserved_dlg_proc(addr: u32) -> Option<bool> {
    match addr {
        DEF_DLG_PROC_A => Some(false),
        DEF_DLG_PROC_W => Some(true),
        _ => None,
    }
}

/// Some(wide) when `addr` is the builtin DefDlgProcA/W at any address: a reserved one, or the
/// program's own import, told by the block's function (not by try_proc_addr, which finds only
/// the lowest address of a builtin).
pub(crate) fn builtin_dlg_proc(ctx: &Context, addr: u32) -> Option<bool> {
    reserved_dlg_proc(addr).or_else(|| {
        let f = ctx.find_block(addr)?;
        if std::ptr::fn_addr_eq(f, super::DefDlgProcA_stdcall as runtime::ContFn) {
            Some(false)
        } else if std::ptr::fn_addr_eq(f, super::DefDlgProcW_stdcall as runtime::ContFn) {
            Some(true)
        } else {
            None
        }
    })
}

/// The address the program has DefDlgProcA (or W) at: its own import (GetWindowLong gives a
/// program that imports DefDlgProc its own address back), else the reserved one.
pub(crate) fn def_dlg_proc_addr(ctx: &Context, wide: bool) -> u32 {
    let (f, reserved): (runtime::ContFn, u32) = if wide {
        (super::DefDlgProcW_stdcall, DEF_DLG_PROC_W)
    } else {
        (super::DefDlgProcA_stdcall, DEF_DLG_PROC_A)
    };
    // (One scan of the block table per kind and table: ucdiff swaps ctx.blocks.)
    static CACHE: std::sync::Mutex<[(usize, u32); 2]> = std::sync::Mutex::new([(0, 0); 2]);
    let table = ctx.blocks.id();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let [a, w] = &mut *cache;
    let slot = if wide { w } else { a };
    if slot.0 != table {
        let addr = ctx
            .blocks
            .iter()
            .find(|&(a, g)| !crate::reserved::is_reserved(a) && std::ptr::fn_addr_eq(g, f))
            .map_or(reserved, |(a, _)| a);
        *slot = (table, addr);
    }
    slot.1
}

/// Wine: dlls/user32/defdlg.c USER_DefDlgProcA/W and DEFDLG_Proc. DWLP_MSGRESULT cleared, the
/// dialog procedure (DWLP_DLGPROC) called; when it returns 0 (and the window lives), WM_CLOSE
/// posts WM_COMMAND(IDCANCEL), DM_SETDEFID/DM_GETDEFID keep the default id, WM_GETFONT is 0 (no
/// dialog font here), WM_ACTIVATE saves or restores the focus and WM_SETFOCUS restores it
/// (save_focus/restore_focus), WM_NEXTDLGCTL moves no focus (faked: 0),
/// WM_ERASEBKGND is TRUE (faked: WM_CTLCOLORDLG's brush not painted), WM_SHOWWINDOW,
/// WM_NCDESTROY and the menu/mouse ones go to DefWindowProcA, WM_INITDIALOG, WM_VKEYTOITEM,
/// WM_COMPAREITEM and WM_CHARTOITEM to nothing, anything else to DefWindowProcA/W. The result
/// is the procedure's for WM_CTLCOLOR*, WM_COMPAREITEM, WM_VKEYTOITEM, WM_CHARTOITEM,
/// WM_QUERYDRAGICON and WM_INITDIALOG, else DWLP_MSGRESULT. (The dialog procedure gets the
/// message as it came, without Wine's A/W conversion, as everywhere here.)
pub(crate) fn def_dlg_proc(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    wide: bool,
) -> u32 {
    def_dlg_proc_wide(ctx, hwnd, msg, w.into(), l.into(), wide) as u32
}

/// def_dlg_proc with a 64-bit program's whole values and result: the dialog procedure's INT_PTR
/// says "handled" as a whole, DWLP_MSGRESULT is an LRESULT (rows: dialog.msgresult,
/// dialog.returns_high_only, dialog.ctlcolor_returns, testdata/user32_64_values.w64.wine.txt).
pub(crate) fn def_dlg_proc_wide(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    wide: bool,
) -> u64 {
    const WM_ACTIVATE: u32 = 0x0006;
    const WM_SETFOCUS: u32 = 0x0007;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_SHOWWINDOW: u32 = 0x0018;
    const WM_CTLCOLOR: u32 = 0x0019;
    const WM_NEXTDLGCTL: u32 = 0x0028;
    const WM_VKEYTOITEM: u32 = 0x002e;
    const WM_CHARTOITEM: u32 = 0x002f;
    const WM_GETFONT: u32 = 0x0031;
    const WM_QUERYDRAGICON: u32 = 0x0037;
    const WM_COMPAREITEM: u32 = 0x0039;
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_NCLBUTTONDOWN: u32 = 0x00a1;
    const WM_INITDIALOG: u32 = 0x0110;
    const WM_COMMAND: u32 = 0x0111;
    const WM_CTLCOLORMSGBOX: u32 = 0x0132;
    const WM_CTLCOLORSTATIC: u32 = 0x0138;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_ENTERMENULOOP: u32 = 0x0211;
    const DM_GETDEFID: u32 = 0x0400;
    const DM_SETDEFID: u32 = 0x0401;
    const DC_HASDEFID: u32 = 0x534b;
    const IDCANCEL: u32 = 2;
    // (Wine: DIALOG_get_info(hwnd, TRUE): any window DefDlgProc runs for becomes a dialog.)
    if super::wnd::is_window(hwnd) {
        with_info(|m| {
            m.entry(hwnd).or_insert(DlgInfo {
                id_result: IDOK,
                ended: false,
                made: false,
                focus: 0,
                x_base_unit: 8,
                y_base_unit: 16,
            });
        });
    }
    let long = ctx.cpu.long_mode();
    if long {
        super::wnd::set_extra_qword(hwnd, DWLP_MSGRESULT, 0);
    } else {
        super::wnd::set_extra_dword(hwnd, DWLP_MSGRESULT, 0);
    }
    let proc = dlg_proc_of(long, hwnd);
    // (DWLP_DLGPROC naming DefDlgProc itself, at any address, would call it again without end:
    // not called, as no procedure. A non-zero address that isn't code: logged, not called.)
    let result = if proc == 0 {
        0
    } else if proc == super::dialog_wine::MSGBOX_DLG_PROC {
        // (Our own message box procedure: its values are ids and handles.)
        super::wide::builtin_result(super::dialog_wine::msgbox_dlg_proc(
            ctx, hwnd, msg, w as u32, l as u32,
        ))
    } else if builtin_dlg_proc(ctx, proc).is_some() {
        crate::faked::faked!(
            "user32",
            "DefDlgProc: DWLP_DLGPROC is DefDlgProc itself: not called (Windows recurses until the stack overflows)"
        );
        0
    } else if let Some(f) = ctx.try_indirect32(proc) {
        super::message::in_window_proc(|| super::wide::call_window(ctx, f, hwnd, msg, w, l))
    } else {
        crate::guest::bad_pointer("DefDlgProc DWLP_DLGPROC", proc);
        0
    };
    let def_window_proc = |ctx: &mut Context, wide: bool| {
        let m = <Result<super::WM, u32> as crate::FromABIParam>::from_abi(msg);
        super::wide::def_window_proc(ctx, HWND::from_raw(hwnd), m, w, l, wide)
    };
    if result == 0 && super::wnd::is_window(hwnd) {
        match msg {
            WM_CLOSE => {
                // MAKEWPARAM(IDCANCEL, BN_CLICKED), GetDlgItem(IDCANCEL): no controls, NULL.
                super::PostMessageA(ctx, HWND::from_raw(hwnd), WM_COMMAND, IDCANCEL, 0);
                return 0;
            }
            DM_SETDEFID => {
                // (DEFDLG_SetDefId: idResult = wParam; no buttons to restyle here.)
                with_info(|m| {
                    m.entry(hwnd)
                        .or_insert(DlgInfo {
                            id_result: w as u32,
                            ended: false,
                            made: false,
                            focus: 0,
                            x_base_unit: 8,
                            y_base_unit: 16,
                        })
                        .id_result = w as u32;
                });
                return 1;
            }
            DM_GETDEFID => {
                // (idResult 0: DEFDLG_FindDefButton, which finds no control here.)
                let id = with_info(|m| m.get(&hwnd).map_or(0, |i| i.id_result));
                return if id != 0 {
                    u64::from((id & 0xffff) | (DC_HASDEFID << 16))
                } else {
                    0
                };
            }
            WM_GETFONT => {
                crate::faked::faked!(
                    "user32",
                    "DefDlgProc: WM_GETFONT is 0 (a DS_SETFONT template's font isn't made)"
                );
                return 0;
            }
            // (Wine: DEFDLG_Proc WM_ACTIVATE: wParam nonzero restores, zero saves.)
            WM_ACTIVATE if w != 0 => {
                restore_focus(ctx, hwnd, true);
                return 0;
            }
            WM_ACTIVATE => {
                save_focus(ctx, hwnd);
                return 0;
            }
            WM_SETFOCUS => {
                restore_focus(ctx, hwnd, false);
                return 0;
            }
            WM_NEXTDLGCTL => {
                crate::faked::faked!(
                    "user32",
                    "DefDlgProc: WM_NEXTDLGCTL moves no focus (GetNextDlgTabItem not done)"
                );
                return 0;
            }
            WM_ERASEBKGND => {
                crate::faked::faked!(
                    "user32",
                    "DefDlgProc: WM_ERASEBKGND paints no WM_CTLCOLORDLG background"
                );
                return 1;
            }
            // (DEFDLG_Proc calls DefWindowProcA for these, from DefDlgProcW too.)
            WM_SHOWWINDOW | WM_NCDESTROY | WM_ENTERMENULOOP | WM_LBUTTONDOWN | WM_NCLBUTTONDOWN => {
                return def_window_proc(ctx, false);
            }
            WM_INITDIALOG | WM_VKEYTOITEM | WM_COMPAREITEM | WM_CHARTOITEM => {}
            _ => return def_window_proc(ctx, wide),
        }
    }
    if (WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC).contains(&msg)
        || matches!(
            msg,
            WM_CTLCOLOR
                | WM_COMPAREITEM
                | WM_VKEYTOITEM
                | WM_CHARTOITEM
                | WM_QUERYDRAGICON
                | WM_INITDIALOG
        )
    {
        return result;
    }
    if long {
        super::wnd::extra_qword(hwnd, DWLP_MSGRESULT).unwrap_or(0)
    } else {
        super::wnd::extra_dword(hwnd, DWLP_MSGRESULT)
            .unwrap_or(0)
            .into()
    }
}

// Wine: dlls/user32/defdlg.c DefDlgProcA (USER_DefDlgProcA). Strict import gate (StarCraft).
pub fn DefDlgProcA(ctx: &mut Context, hDlg: HWND, Msg: u32, wParam: u32, lParam: u32) -> u32 {
    def_dlg_proc(ctx, hDlg.to_raw(), Msg, wParam, lParam, false)
}

// Wine: dlls/user32/defdlg.c DefDlgProcW (USER_DefDlgProcW).
pub fn DefDlgProcW(ctx: &mut Context, hDlg: HWND, Msg: u32, wParam: u32, lParam: u32) -> u32 {
    def_dlg_proc(ctx, hDlg.to_raw(), Msg, wParam, lParam, true)
}

/// Shared body for IsDialogMessageA/W (Wine: dlls/user32/dialog.c IsDialogMessageW): returns
/// FALSE for a message not targeting the dialog or one of its descendants. A WM_KEYDOWN asks
/// the window WM_GETDLGCODE first: a navigation key it does not want (Tab without DLGC_WANTTAB,
/// an arrow without DLGC_WANTARROWS, Enter, Escape, Cancel, Execute; none with
/// DLGC_WANTMESSAGE) is handled by `dialog_key` and neither translated nor dispatched (issue
/// 1173). Everything else is translated (TranslateMessage so a loop handing every message to
/// IsDialogMessage gets its WM_CHAR, issue 1163) and dispatched, returning TRUE. Mnemonics and
/// the MSGF_DIALOGBOX hook are not implemented (faked).
fn is_dialog_message(ctx: &mut Context, hDlg: HWND, lpMsg: Ptr<super::MSG>, wide: bool) -> bool {
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_GETDLGCODE: u32 = 0x0087;
    const DLGC_WANTARROWS: u32 = 0x1;
    const DLGC_WANTTAB: u32 = 0x2;
    const DLGC_WANTMESSAGE: u32 = 0x4;
    const VK_CANCEL: u32 = 0x03;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0d;
    const VK_ESCAPE: u32 = 0x1b;
    const VK_EXECUTE: u32 = 0x2b;
    // (The whole MSG must be readable, as DispatchMessage reads it.)
    let Some(msg) = super::layout::read_msg(ctx, lpMsg.addr).map(|m| m.low()) else {
        crate::guest::bad_pointer(
            if wide {
                "IsDialogMessageW"
            } else {
                "IsDialogMessageA"
            },
            lpMsg.addr,
        );
        return false;
    };
    let (hwnd, message, wparam) = (msg.hwnd.to_raw(), msg.message, msg.wParam);
    let dlg = hDlg.to_raw();
    if dlg == 0 || dlg == super::DESKTOP_HWND || !super::wnd::is_window(dlg) {
        return false;
    }
    if hwnd != dlg && !super::IsChild(ctx, hDlg, HWND::from_raw(hwnd)) {
        return false;
    }
    crate::faked::faked!(
        "user32",
        "IsDialogMessage: no mnemonics (DIALOG_IsAccelerator, WM_GETDLGCODE on WM_CHAR), no MSGF_DIALOGBOX hook; DS_CONTROL children not walked up to their dialog"
    );
    if message == WM_KEYDOWN {
        // Wine: IsDialogMessageW sends WM_GETDLGCODE to msg->hwnd on every WM_KEYDOWN
        // (send_to_window: the legacy host window's procedure too).
        let code = super::wnd::send_to_window(ctx, hwnd, WM_GETDLGCODE, wparam, lpMsg.addr);
        // (Wine reads msg->wParam again after the send: the procedure may have changed it.)
        let wparam = super::layout::read_msg(ctx, lpMsg.addr).map_or(wparam, |m| m.low().wParam);
        let dialogs = code & DLGC_WANTMESSAGE == 0
            && match wparam {
                VK_TAB => code & DLGC_WANTTAB == 0,
                0x25..=0x28 => code & DLGC_WANTARROWS == 0, // VK_LEFT..=VK_DOWN
                VK_CANCEL | VK_ESCAPE | VK_RETURN | VK_EXECUTE => true,
                _ => false,
            };
        if dialogs {
            return dialog_key(ctx, dlg, hwnd, wparam);
        }
    }
    super::TranslateMessage(ctx, Ptr::new(lpMsg.addr));
    if wide {
        super::DispatchMessageW(ctx, lpMsg);
    } else {
        super::DispatchMessageA(ctx, lpMsg);
    }
    true
}

/// ANSI variant of IsDialogMessageW (dispatches via DispatchMessageA).
// Wine: dlls/user32/dialog.c IsDialogMessageA
#[win32_derive::dllexport(nolock)]
pub fn IsDialogMessageA(ctx: &mut Context, hDlg: HWND, lpMsg: Ptr<super::MSG>) -> bool {
    is_dialog_message(ctx, hDlg, lpMsg, false)
}

/// Wine: dlls/user32/dialog.c IsDialogMessageW.
#[win32_derive::dllexport(nolock)]
pub fn IsDialogMessageW(ctx: &mut Context, hDlg: HWND, lpMsg: Ptr<super::MSG>) -> bool {
    is_dialog_message(ctx, hDlg, lpMsg, true)
}

/// Wine: dlls/user32/dialog.c CheckRadioButton: sends BM_SETCHECK(BST_CHECKED) to child
/// windows with id == `nIDCheckButton` and BM_SETCHECK(BST_UNCHECKED) to others in
/// `nIDFirstButton..=nIDLastButton`.
#[win32_derive::dllexport(nolock)]
pub fn CheckRadioButton(
    ctx: &mut Context,
    hDlg: HWND,
    nIDFirstButton: i32,
    nIDLastButton: i32,
    nIDCheckButton: i32,
) -> bool {
    const BM_SETCHECK: u32 = 0x00f1;
    const BST_UNCHECKED: u32 = 0;
    const BST_CHECKED: u32 = 1;
    const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
    let dlg = hDlg.to_raw();
    if !super::wnd::is_window(dlg) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let children: Vec<(u32, i32)> = {
        let st = super::lock();
        let mut stack = vec![dlg];
        let mut seen = std::collections::HashSet::from([dlg]);
        let mut out = Vec::new();
        while let Some(parent) = stack.pop() {
            for (&h, w) in &st.windows.windows {
                if w.parent == parent && seen.insert(h) {
                    out.push((h, w.id as i32));
                    stack.push(h);
                }
            }
        }
        out
    };
    for (child, id) in children {
        if id >= nIDFirstButton && id <= nIDLastButton {
            let state = if id == nIDCheckButton {
                BST_CHECKED
            } else {
                BST_UNCHECKED
            };
            super::wnd::send_message(ctx, child, BM_SETCHECK, state, 0);
        }
    }
    true
}

/// Wine: dlls/user32/dialog.c MapDialogRect: converts dialog template units in `lpRect` to
/// pixels using the dialog's base units (`xBaseUnit / 4`, `yBaseUnit / 8`).
// provenance: wine-port dlls/user32/dialog.c MapDialogRect (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn MapDialogRect(ctx: &mut Context, hDlg: HWND, lpRect: Ptr<crate::RECT>) -> bool {
    let Some((bx, by)) = with_info(|m| {
        m.get(&hDlg.to_raw())
            .map(|i| (i.x_base_unit, i.y_base_unit))
    }) else {
        return false;
    };
    let Some(mut r) = lpRect.read(&ctx.memory) else {
        crate::guest::bad_pointer("MapDialogRect", lpRect.addr);
        return false;
    };
    r.left = super::dialog_create::mul_div(r.left, bx, 4);
    r.right = super::dialog_create::mul_div(r.right, bx, 4);
    r.top = super::dialog_create::mul_div(r.top, by, 8);
    r.bottom = super::dialog_create::mul_div(r.bottom, by, 8);
    lpRect.write(&mut ctx.memory, r).is_some()
}

/// IsDialogMessage's navigation key `vk` the window didn't want, for dialog `dlg`
/// (Wine: dlls/user32/dialog.c IsDialogMessageW's VK_ cases): neither translated nor
/// dispatched; the result is IsDialogMessage's.
/// - Tab: a dialog gets WM_NEXTDLGCTL(Shift, 0); another window moves the focus to
///   GetNextDlgTabItem's (wnd::next_tab_stop: the tab stop after the focus' control, wrapping;
///   from outside, the first; Shift+Tab from none is NULL), FALSE when there's none.
/// - An arrow: WM_NEXTDLGCTL(GetNextDlgGroupItem's, TRUE): the control the key was for (no
///   group walk, faked); for the dialog itself, NULL for Left/Up and its first visible,
///   enabled child for Right/Down.
/// - Escape, Cancel: WM_COMMAND(IDCANCEL, GetDlgItem(IDCANCEL)).
/// - Enter, Execute: the focus child's BN_CLICKED when it's the default push button, else
///   DM_GETDEFID's id (when that control is missing or enabled), else IDOK.
fn dialog_key(ctx: &mut Context, dlg: u32, hwnd: u32, vk: u32) -> bool {
    const WM_GETDLGCODE: u32 = 0x0087;
    const WM_NEXTDLGCTL: u32 = 0x0028;
    const WM_COMMAND: u32 = 0x0111;
    const DM_GETDEFID: u32 = 0x0400;
    const DC_HASDEFID: u32 = 0x534b;
    const DLGC_DEFPUSHBUTTON: u32 = 0x0010;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0d;
    const VK_EXECUTE: u32 = 0x2b;
    const IDCANCEL: u32 = 2;
    let send = super::wnd::send_to_window;
    match vk {
        VK_TAB => {
            let shift = super::GetKeyState(ctx, 0x10) as u16 & 0x8000; // VK_SHIFT
            if has_info(dlg) {
                send(ctx, dlg, WM_NEXTDLGCTL, u32::from(shift), 0);
                return true;
            }
            // Wine: GetNextDlgTabItem(hDlg, the focus unless it's hDlg, Shift)
            // (DIALOG_GetNextTabItem): from a child, the next tab stop after it (before it
            // with Shift), wrapping; from a focus outside hDlg, the first (last) tab stop; from
            // none, Shift+Tab is NULL and Tab the first tab stop; with no tab stop, the focus
            // window itself (`retWnd ? retWnd : hwndCtrl`). NULL: FALSE.
            let focus = super::GetFocus(ctx).to_raw();
            let next = if focus != 0 && focus != dlg {
                super::wnd::next_tab_stop(dlg, Some(focus), shift != 0).or(Some(focus))
            } else if shift != 0 {
                None
            } else {
                super::wnd::next_tab_stop(dlg, None, false)
            };
            let Some(next) = next else {
                return false;
            };
            crate::faked::faked!(
                "user32",
                "IsDialogMessage: Tab on a window that isn't a dialog walks only its direct children (not WS_EX_CONTROLPARENT ones); no WM_GETDLGCODE/EM_SETSEL on the next control, no DIALOG_FixChildrenOnChangeFocus"
            );
            super::SetFocus(ctx, HWND::from_raw(next));
            true
        }
        0x25..=0x28 => {
            // VK_LEFT..=VK_DOWN.
            // Wine: WM_NEXTDLGCTL(GetNextDlgGroupItem(hDlg, msg->hwnd, ...), TRUE). The group
            // walk isn't done: the control itself (GetNextDlgGroupItem returns at least it),
            // NULL for hDlg itself; no radio-button check (BM_CLICK).
            crate::faked::faked!(
                "user32",
                "IsDialogMessage: an arrow sends WM_NEXTDLGCTL(the control itself, TRUE): no GetNextDlgGroupItem walk, no radio-button BM_CLICK"
            );
            let ctl = if super::IsChild(ctx, HWND::from_raw(dlg), HWND::from_raw(hwnd)) {
                hwnd
            } else if vk == 0x27 || vk == 0x28 {
                // (VK_RIGHT, VK_DOWN from the dialog: GetNextDlgGroupItem(hDlg, hDlg, FALSE),
                // the first visible, enabled child; Left/Up: NULL.)
                super::wnd::first_visible_enabled_child(dlg).unwrap_or(0)
            } else {
                0
            };
            send(ctx, dlg, WM_NEXTDLGCTL, ctl, 1);
            true
        }
        VK_RETURN | VK_EXECUTE => {
            let focus = super::GetFocus(ctx);
            let id = if super::IsChild(ctx, HWND::from_raw(dlg), focus)
                && send(ctx, focus.to_raw(), WM_GETDLGCODE, 0, 0) & DLGC_DEFPUSHBUTTON != 0
            {
                Some((super::GetDlgCtrlID(ctx, focus) as u32 & 0xffff, focus))
            } else {
                let dw = send(ctx, dlg, DM_GETDEFID, 0, 0);
                if dw >> 16 == DC_HASDEFID {
                    // (DIALOG_IdToHwnd: the control with that id, any depth; here a direct
                    // child.)
                    crate::faked::faked!(
                        "user32",
                        "IsDialogMessage: Enter finds the default id's control among direct children only (DIALOG_IdToHwnd searches every level)"
                    );
                    let def = super::GetDlgItem(ctx, HWND::from_raw(dlg), (dw & 0xffff) as i32);
                    (def.is_null() || super::IsWindowEnabled(ctx, def))
                        .then_some((dw & 0xffff, def))
                } else {
                    let ok = super::GetDlgItem(ctx, HWND::from_raw(dlg), IDOK as i32);
                    Some((IDOK, ok))
                }
            };
            // MAKEWPARAM(id, BN_CLICKED (0)).
            if let Some((id, from)) = id {
                send(ctx, dlg, WM_COMMAND, id, from.to_raw());
            }
            true
        }
        _ => {
            // VK_ESCAPE, VK_CANCEL.
            let cancel = super::GetDlgItem(ctx, HWND::from_raw(dlg), IDCANCEL as i32);
            send(ctx, dlg, WM_COMMAND, IDCANCEL, cancel.to_raw());
            true
        }
    }
}

/// IsDlgButtonChecked: the control's BM_GETCHECK (SendDlgItemMessageW); 0 (BST_UNCHECKED) without
/// one.
// Wine: dlls/user32/dialog.c IsDlgButtonChecked
#[win32_derive::dllexport(nolock)]
pub fn IsDlgButtonChecked(ctx: &mut Context, hDlg: HWND, nIDButton: i32) -> u32 {
    const BM_GETCHECK: u32 = 0x00f0;
    SendDlgItemMessageW(ctx, hDlg, nIDButton, BM_GETCHECK, 0, 0)
}

/// GetDlgItemInt: the control's text (WM_GETTEXT through SendDlgItemMessageA, 30 bytes) as a
/// decimal number: *lpTranslated FALSE first, TRUE once a number is read; 0 for no control, no
/// digits, or a value out of range (strtol/strtoul's ERANGE).
// Wine: dlls/user32/dialog.c GetDlgItemInt (strtol/strtoul of the text; FreeBSD:
// lib/libc/stdlib/strtol.c, strtoul.c for the conversion's rules, written here from them)
#[win32_derive::dllexport(nolock)]
pub fn GetDlgItemInt(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    lpTranslated: Ptr<u32>,
    bSigned: bool,
) -> u32 {
    const WM_GETTEXT: u32 = 0x000d;
    const LEN: u32 = 30;
    if lpTranslated.addr != 0 && lpTranslated.write(&mut ctx.memory, 0).is_none() {
        crate::guest::bad_pointer("GetDlgItemInt", lpTranslated.addr);
    }
    let buf = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, LEN);
    if buf == 0 {
        return 0;
    }
    let got = SendDlgItemMessageA(ctx, hDlg, nIDDlgItem, WM_GETTEXT, LEN, buf);
    let text = super::guestmem::str_a(&ctx.memory, buf).unwrap_or_default();
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, buf);
    if got == 0 {
        return 0;
    }
    let Some(value) = dlg_item_int(text.as_bytes(), bSigned) else {
        return 0;
    };
    if lpTranslated.addr != 0 {
        lpTranslated.write(&mut ctx.memory, 1);
    }
    value
}

/// strtol (signed) or strtoul's value of `s` as GetDlgItemInt takes it: leading white space, an
/// optional sign, decimal digits; None for no digits or a value out of the 32-bit range (ERANGE).
/// strtoul accepts a '-' and negates the value modulo 2^32.
// FreeBSD: lib/libc/stdlib/strtol.c, strtoul.c (the rules; written from them)
fn dlg_item_int(s: &[u8], signed: bool) -> Option<u32> {
    let mut rest = s
        .iter()
        .copied()
        .skip_while(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        .peekable();
    let neg = match rest.peek() {
        Some(b'-') => {
            rest.next();
            true
        }
        Some(b'+') => {
            rest.next();
            false
        }
        _ => false,
    };
    let mut digits = 0usize;
    let mut acc: u64 = 0;
    for c in rest.take_while(u8::is_ascii_digit) {
        digits = digits.saturating_add(1);
        acc = acc
            .saturating_mul(10)
            .saturating_add(u64::from(c.saturating_sub(b'0')));
    }
    if digits == 0 {
        return None;
    }
    if signed {
        let limit: u64 = if neg { 0x8000_0000 } else { 0x7fff_ffff };
        if acc > limit {
            return None;
        }
        let v = acc as u32;
        Some(if neg { v.wrapping_neg() } else { v })
    } else {
        let v = u32::try_from(acc).ok()?;
        Some(if neg { v.wrapping_neg() } else { v })
    }
}

/// GetDlgItemTextW: the buffer emptied, then WM_GETTEXT to the control (SendDlgItemMessageW):
/// the text's length, 0 with no such control.
// Wine: dlls/user32/dialog.c GetDlgItemTextW
#[win32_derive::dllexport(nolock)]
pub fn GetDlgItemTextW(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    lpString: Ptr<u16>, /* WSTR */
    cchMax: i32,
) -> u32 {
    const WM_GETTEXT: u32 = 0x000d;
    if cchMax > 0
        && lpString.addr != 0
        && !crate::guest::write_user(&mut ctx.memory, lpString.addr, &[0, 0])
    {
        crate::guest::bad_pointer("GetDlgItemTextW", lpString.addr);
    }
    SendDlgItemMessageW(
        ctx,
        hDlg,
        nIDDlgItem,
        WM_GETTEXT,
        cchMax as u32,
        lpString.addr,
    )
}

/// SetDlgItemInt: the value as decimal text ("%d" signed, "%u" not), WM_SETTEXT to the control
/// (SendDlgItemMessageA); TRUE, with or without one.
// Wine: dlls/user32/dialog.c SetDlgItemInt
#[win32_derive::dllexport(nolock)]
pub fn SetDlgItemInt(
    ctx: &mut Context,
    hDlg: HWND,
    nIDDlgItem: i32,
    uValue: u32,
    bSigned: bool,
) -> bool {
    const WM_SETTEXT: u32 = 0x000c;
    let text = if bSigned {
        format!("{}\0", uValue as i32)
    } else {
        format!("{uValue}\0")
    };
    let buf = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, text.len() as u32);
    if buf == 0 {
        return true;
    }
    crate::guest::write_bytes(&mut ctx.memory, buf, text.as_bytes());
    SendDlgItemMessageA(ctx, hDlg, nIDDlgItem, WM_SETTEXT, 0, buf);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, buf);
    true
}

/// SetDlgItemTextW: WM_SETTEXT to the control (SendDlgItemMessageW); FALSE with no such control.
// Wine: dlls/user32/dialog.c SetDlgItemTextW
#[win32_derive::dllexport(nolock)]
pub fn SetDlgItemTextW(ctx: &mut Context, hDlg: HWND, nIDDlgItem: i32, lpString: Ptr<u16>) -> bool {
    const WM_SETTEXT: u32 = 0x000c;
    SendDlgItemMessageW(ctx, hDlg, nIDDlgItem, WM_SETTEXT, 0, lpString.addr) != 0
}

// Wine: dlls/user32/dialog.c CreateDialogParamA (DIALOG_CreateIndirect of the template)
pub fn CreateDialogParamA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    create_dialog_param(
        ctx,
        hInstance,
        lpTemplateName,
        hWndParent,
        lpDialogFunc,
        dwInitParam.into(),
        false,
    )
}

// Wine: dlls/user32/dialog.c CreateDialogParamW (DIALOG_CreateIndirect of the template)
pub fn CreateDialogParamW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTemplateName: u32,
    hWndParent: HWND,
    lpDialogFunc: u32, /* DLGPROC */
    dwInitParam: u32,
) -> HWND {
    create_dialog_param(
        ctx,
        hInstance,
        lpTemplateName,
        hWndParent,
        lpDialogFunc,
        dwInitParam.into(),
        true,
    )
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

    /// DialogBoxIndirectParamA reads the template in guest memory (THESEUS_DIALOG=fake: the
    /// template's default button is the answer).
    #[test]
    fn indirect_reads_guest_memory() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::indirect_reads_guest_memory"),
            || {
                // SAFETY: in its own process (in_own_process), single-threaded here.
                unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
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
            },
        );
    }
}
