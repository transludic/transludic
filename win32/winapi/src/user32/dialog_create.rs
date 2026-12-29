// provenance-default: wine-informed (own structure, 2026-12-13 dlgmodal slice 1; behaviour from Wine's dlls/user32/dialog.c DIALOG_ParseTemplate32, DIALOG_GetControl32, DIALOG_CreateIndirect, DIALOG_CreateControls32)
//! A dialog made from its template: the dialog window through CreateWindowEx, with the template's
//! style, caption and size (dialog units through the font's base units), then one control per
//! item, then WM_INITDIALOG. The template's layout is Windows' ABI (DLGTEMPLATE, DLGTEMPLATEEX,
//! DLGITEMTEMPLATE(EX)).

use runtime::Context;

use crate::{RECT, user32::HWND};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_EX_DLGMODALFRAME: u32 = 0x1;
const WS_EX_NOPARENTNOTIFY: u32 = 0x4;
const WS_EX_CONTROLPARENT: u32 = 0x1_0000;
const DS_ABSALIGN: u32 = 0x1;
const DS_3DLOOK: u32 = 0x4;
const DS_NOFAILCREATE: u32 = 0x10;
const DS_SETFONT: u32 = 0x40;
const DS_MODALFRAME: u32 = 0x80;
const DS_CONTROL: u32 = 0x400;
const DS_CENTER: u32 = 0x800;
const DS_CENTERMOUSE: u32 = 0x1000;
const WM_GETDLGCODE: u32 = 0x0087;
const EM_SETSEL: u32 = 0x00b1;
const DLGC_HASSETSEL: u32 = 0x8;
const BS_TYPEMASK: u32 = 0xf;
const BS_DEFPUSHBUTTON: u32 = 1;
const WM_INITDIALOG: u32 = 0x0110;
/// SM_CXDLGFRAME, SM_CYDLGFRAME.
const DLG_FRAME: i32 = 3;
/// The template's x of CW_USEDEFAULT16.
const CW_USEDEFAULT16: i32 = -0x8000;
const CW_USEDEFAULT: i32 = i32::MIN;

/// A sz_Or_Ord field: nothing, an ordinal, or a string at a guest address.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Name {
    None,
    Ord(u16),
    Str { at: u32, text: String },
}

#[derive(Debug)]
pub(crate) struct Item {
    pub style: u32,
    pub ex_style: u32,
    pub rect: [i32; 4],
    pub id: u32,
    pub class: Name,
    pub text: Name,
    /// Where the text field is in the template (an ordinal text's pointer, for a Unicode dialog).
    pub text_at: u32,
    /// The creation data (its size word first), 0 when there is none.
    pub data_at: u32,
}

#[derive(Debug)]
pub(crate) struct Template {
    pub style: u32,
    pub ex_style: u32,
    pub rect: [i32; 4],
    pub menu: Name,
    pub class: Name,
    pub title: Name,
    /// DS_SETFONT's point size and face.
    pub font: Option<(u16, String)>,
    pub items: Vec<Item>,
}

/// Little-endian reads of guest memory from `base`, None past its end.
struct Reader<'a> {
    mem: &'a [u8],
    base: u32,
    off: u32,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let at = usize::try_from(self.base.checked_add(self.off)?).ok()?;
        let b = self.mem.get(at..at.checked_add(N)?)?;
        self.off = self.off.checked_add(N as u32)?;
        b.try_into().ok()
    }
    fn u16(&mut self) -> Option<u16> {
        self.bytes::<2>().map(u16::from_le_bytes)
    }
    fn i16(&mut self) -> Option<i32> {
        self.bytes::<2>().map(|b| i32::from(i16::from_le_bytes(b)))
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes::<4>().map(u32::from_le_bytes)
    }
    fn addr(&self) -> u32 {
        self.base.wrapping_add(self.off)
    }
    fn align4(&mut self) {
        // (DWORD alignment of the address: templates are DWORD aligned in memory.)
        let a = self.addr();
        self.off = self.off.wrapping_add(a.wrapping_neg() & 3);
    }
    fn rect(&mut self) -> Option<[i32; 4]> {
        Some([self.i16()?, self.i16()?, self.i16()?, self.i16()?])
    }
    fn string(&mut self) -> Option<String> {
        let mut units = Vec::new();
        loop {
            match self.u16()? {
                0 => break,
                u => units.push(u),
            }
        }
        Some(String::from_utf16_lossy(&units))
    }
    fn name(&mut self) -> Option<Name> {
        let at = self.addr();
        match self.u16()? {
            0 => Some(Name::None),
            0xffff => Some(Name::Ord(self.u16()?)),
            _ => {
                self.off = self.off.checked_sub(2)?;
                Some(Name::Str {
                    at,
                    text: self.string()?,
                })
            }
        }
    }
}

/// The template at guest address `at`; None when it is cut short by the end of memory.
// Wine: dlls/user32/dialog.c DIALOG_ParseTemplate32, DIALOG_GetControl32 (the layout is the
// documented DLGTEMPLATE/DLGTEMPLATEEX ABI)
pub(crate) fn parse(mem: &[u8], at: u32) -> Option<Template> {
    let mut r = Reader {
        mem,
        base: at,
        off: 0,
    };
    let (version, signature) = (r.u16()?, r.u16()?);
    let ex = version == 1 && signature == 0xffff;
    let (style, ex_style) = if ex {
        r.u32()?; // helpID
        let ex_style = r.u32()?;
        (r.u32()?, ex_style)
    } else {
        r.off = 0;
        let style = r.u32()?;
        (style, r.u32()?)
    };
    let count = r.u16()?;
    let rect = r.rect()?;
    let menu = r.name()?;
    let class = r.name()?;
    let title = r.name()?;
    let font = if style & DS_SETFONT != 0 {
        let points = r.u16()?;
        if ex {
            r.u16()?; // weight
            r.bytes::<2>()?; // italic, charset
        }
        Some((points, r.string()?))
    } else {
        None
    };
    let mut items = Vec::new();
    for _ in 0..count {
        r.align4();
        let (style, ex_style, rect, id) = if ex {
            r.u32()?; // helpID
            let ex_style = r.u32()?;
            let style = r.u32()?;
            let rect = r.rect()?;
            (style, ex_style, rect, r.u32()?)
        } else {
            let style = r.u32()?;
            let ex_style = r.u32()?;
            let rect = r.rect()?;
            (style, ex_style, rect, u32::from(r.u16()?))
        };
        let class = r.name()?;
        let text_at = r.addr();
        let text = r.name()?;
        let data_at = r.addr();
        let extra = r.u16()?;
        r.off = r.off.checked_add(u32::from(extra))?;
        items.push(Item {
            style,
            ex_style,
            rect,
            id,
            class,
            text,
            text_at,
            data_at: if extra != 0 { data_at } else { 0 },
        });
    }
    Some(Template {
        style,
        ex_style,
        rect,
        menu,
        class,
        title,
        font,
        items,
    })
}

/// The class of a predefined control's ordinal (DLGITEMTEMPLATE: 0x80 Button .. 0x85 ComboBox;
/// 0 .. 5 name the same classes, as Wine's DIALOG_GetControl32 takes them).
fn ordinal_class(ord: u16) -> Option<&'static str> {
    Some(match ord {
        0 | 0x80 => "Button",
        1 | 0x81 => "Edit",
        2 | 0x82 => "Static",
        3 | 0x83 => "ListBox",
        4 | 0x84 => "ScrollBar",
        5 | 0x85 => "ComboBox",
        _ => return None,
    })
}

/// The font's dialog base units (average character width, height) at 96 dpi. MS Sans Serif 8,
/// the dialog font of the era (and MS Shell Dlg, which maps to it): 6 x 13; no DS_SETFONT: the
/// System font's, 8 x 16 (GetDialogBaseUnits). Other faces and sizes: scaled from 6 x 13 by the
/// point size, logged (no font metrics here).
pub(crate) fn base_units(font: Option<&(u16, String)>) -> (i32, i32) {
    let Some((points, face)) = font else {
        return (8, 16);
    };
    let face = face.to_ascii_lowercase();
    let known = matches!(
        face.as_str(),
        "ms sans serif" | "ms shell dlg" | "ms shell dlg 2" | "tahoma"
    );
    if *points == 8 && known {
        return (6, 13);
    }
    crate::faked::faked!(
        "user32",
        "dialog font base units: only MS Sans Serif 8 (6 x 13) is measured; other faces and sizes are scaled from it"
    );
    let p = i32::from(*points).max(1);
    (mul_div(6, p, 8).max(1), mul_div(13, p, 8).max(1))
}

/// Where a span of `size` starts centred between `lo` and `hi`: (lo + hi - size) / 2.
fn centred(lo: i32, hi: i32, size: i32) -> i32 {
    let twice = i64::from(lo)
        .saturating_add(i64::from(hi))
        .saturating_sub(i64::from(size));
    i32::try_from(twice.checked_div(2).unwrap_or(0)).unwrap_or(0)
}

/// MulDiv for positive divisors: a * b / c rounded half away from zero.
pub(super) fn mul_div(a: i32, b: i32, c: i32) -> i32 {
    let n = i64::from(a).saturating_mul(i64::from(b));
    let c = i64::from(c);
    let half = c.checked_div(2).unwrap_or(0);
    let q = if n >= 0 {
        n.saturating_add(half)
    } else {
        n.saturating_sub(half)
    }
    .checked_div(c)
    .unwrap_or(0);
    i32::try_from(q).unwrap_or(if q < 0 { i32::MIN } else { i32::MAX })
}

/// Strings handed to CreateWindowEx (class names the template gives as ordinals, ANSI copies for
/// an ANSI dialog): built in one guest block, freed once the dialog is made.
struct Strings {
    data: Vec<u8>,
    /// (offset in data) of each string, in order.
    wide: bool,
}

impl Strings {
    /// Adds `s` and returns its offset.
    fn add(&mut self, s: &str) -> u32 {
        let off = self.data.len() as u32;
        if self.wide {
            for u in s.encode_utf16().chain([0]) {
                self.data.extend_from_slice(&u.to_le_bytes());
            }
        } else {
            for u in s.encode_utf16() {
                self.data
                    .push(crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'));
            }
            self.data.push(0);
        }
        off
    }
    /// Adds raw bytes and returns their offset.
    fn add_raw(&mut self, b: &[u8]) -> u32 {
        let off = self.data.len() as u32;
        self.data.extend_from_slice(b);
        off
    }
}

/// Where a name goes as a CreateWindowEx argument: a template string as is (wide) or copied
/// (ANSI), an ordinal as Windows passes one ("\xff" + the ordinal for ANSI, the template's
/// 0xffff + ordinal for Unicode: Wine's test_create_controls), or 0.
enum Arg {
    Guest(u32),
    Block(u32),
    /// A value passed as is (the dialog class's ordinal: an atom).
    Raw(u32),
}

fn text_arg(s: &mut Strings, name: &Name, ord_at: u32) -> Arg {
    match name {
        Name::None => {
            if s.wide {
                Arg::Block(s.add(""))
            } else {
                Arg::Block(s.add_raw(&[0]))
            }
        }
        Name::Str { at, text } => {
            if s.wide {
                Arg::Guest(*at)
            } else {
                Arg::Block(s.add(text))
            }
        }
        Name::Ord(n) => {
            if s.wide {
                Arg::Guest(ord_at)
            } else {
                let [lo, hi] = n.to_le_bytes();
                Arg::Block(s.add_raw(&[0xff, lo, hi, 0]))
            }
        }
    }
}

fn class_arg(s: &mut Strings, name: &Name, default: &str) -> Option<Arg> {
    Some(match name {
        Name::None => Arg::Block(s.add(default)),
        Name::Str { at, text } => {
            if s.wide {
                Arg::Guest(*at)
            } else {
                Arg::Block(s.add(text))
            }
        }
        Name::Ord(n) => Arg::Block(s.add(ordinal_class(*n)?)),
    })
}

/// The dialog's class: as class_arg, but an ordinal is passed on as an atom (Wine:
/// DIALOG_ParseTemplate32 makes it an int resource).
fn dialog_class_arg(s: &mut Strings, name: &Name) -> Arg {
    match name {
        Name::Ord(n) => Arg::Raw(u32::from(*n)),
        _ => class_arg(s, name, "#32770").unwrap_or(Arg::Raw(0)),
    }
}

/// The name THESEUS_DIALOG_AUTO and the log know an in-memory template by: its caption, stable
/// across runs where its address may not be; "#indirect" without one.
pub(crate) fn indirect_name(mem: &[u8], at: u32) -> String {
    match parse(mem, at).map(|t| t.title) {
        Some(Name::Str { text, .. }) if !text.is_empty() => text,
        _ => "#indirect".to_string(),
    }
}

/// The address of a string name in the template (0 for none or an ordinal).
fn name_at(name: &Name) -> u32 {
    match name {
        Name::Str { at, .. } => *at,
        _ => 0,
    }
}

/// The first control Tab reaches: the first visible, enabled WS_TABSTOP child (Wine:
/// GetNextDlgTabItem(hwnd, 0, FALSE) as DIALOG_CreateIndirect asks it).
fn first_tab_stop(dlg: u32) -> u32 {
    super::wnd::children(dlg)
        .into_iter()
        .find(|&h| {
            super::wnd::with_window(HWND::from_raw(h), |w| w.style).is_some_and(|s| {
                s & (WS_TABSTOP | WS_VISIBLE | WS_DISABLED) == WS_TABSTOP | WS_VISIBLE
            })
        })
        .unwrap_or(0)
}

/// The control a dialog's focus starts on: the first tab stop, else the first visible enabled
/// control (Wine: DIALOG_CreateIndirect's GetNextDlgTabItem, then GetNextDlgGroupItem).
fn first_focus(dlg: u32) -> u32 {
    match first_tab_stop(dlg) {
        0 => super::wnd::children(dlg)
            .into_iter()
            .find(|&h| {
                super::wnd::with_window(HWND::from_raw(h), |w| w.style)
                    .is_some_and(|s| s & (WS_VISIBLE | WS_DISABLED) == WS_VISIBLE)
            })
            .unwrap_or(0),
        h => h,
    }
}

/// CreateDialogIndirectParam (and CreateDialogParam's resource template): the dialog and its
/// controls, WM_INITDIALOG, shown if the template says WS_VISIBLE. NULL when the template is
/// unreadable, a class isn't known, or a control can't be made (without DS_NOFAILCREATE).
// Wine: dlls/user32/dialog.c DIALOG_CreateIndirect, DIALOG_CreateControls32
// (The u32 name is what hidden code calls.)
#[allow(dead_code)]
pub(crate) fn create_indirect(
    ctx: &mut Context,
    hinstance: u32,
    template_at: u32,
    owner: u32,
    dlgproc: u32,
    param: u32,
    wide: bool,
) -> HWND {
    create_indirect_wide(
        ctx,
        hinstance,
        template_at,
        owner,
        dlgproc,
        param.into(),
        wide,
    )
}

/// create_indirect with a 64-bit program's whole dwInitParam (WM_INITDIALOG's lParam).
pub(crate) fn create_indirect_wide(
    ctx: &mut Context,
    hinstance: u32,
    template_at: u32,
    owner: u32,
    dlgproc: u32,
    param: u64,
    wide: bool,
) -> HWND {
    let Some(t) = parse(&ctx.memory.bytes, template_at) else {
        log::warn!("CreateDialog: the template at {template_at:#x} is cut short");
        return HWND::null();
    };
    if t.menu != Name::None {
        crate::faked::faked!("user32", "dialog template menu: not loaded");
    }
    if t.font.is_some() {
        crate::faked::faked!(
            "user32",
            "dialog template font (DS_SETFONT): no font is made and no WM_SETFONT is sent to the dialog or its controls; only its base units are used"
        );
    }
    let (bx, by) = base_units(t.font.as_ref());
    let mut style = t.style;
    let mut ex_style = t.ex_style;
    if style & DS_CONTROL != 0 {
        style &= !(WS_CAPTION | WS_SYSMENU);
    }
    style |= DS_3DLOOK;
    if style & DS_MODALFRAME != 0 {
        ex_style |= WS_EX_DLGMODALFRAME;
    }
    if style & DS_CONTROL != 0 || style & WS_CHILD == 0 {
        ex_style |= WS_EX_CONTROLPARENT;
    }
    let [tx, ty, tcx, tcy] = t.rect;
    let client = RECT {
        left: 0,
        top: 0,
        right: mul_div(tcx, bx, 4),
        bottom: mul_div(tcy, by, 8),
    };
    let r = super::wnd::adjust_window_rect(client, style, false, ex_style);
    let (cx, cy) = (
        r.right.saturating_sub(r.left),
        r.bottom.saturating_sub(r.top),
    );
    let (mut x, mut y) = (r.left, r.top);
    if tx == CW_USEDEFAULT16 {
        (x, y) = (CW_USEDEFAULT, CW_USEDEFAULT);
    } else {
        let work = super::window::desktop_rect();
        if style & DS_CENTERMOUSE != 0 && style & DS_CENTER == 0 {
            crate::faked::faked!(
                "user32",
                "dialog DS_CENTERMOUSE: centred on the work area, not on the mouse"
            );
        }
        if style & (DS_CENTER | DS_CENTERMOUSE) != 0 {
            x = centred(work.left, work.right, cx);
            y = centred(work.top, work.bottom, cy);
        } else {
            x = x.saturating_add(mul_div(tx, bx, 4));
            y = y.saturating_add(mul_div(ty, by, 8));
            if style & (WS_CHILD | DS_ABSALIGN) == 0
                && owner != 0
                && let Some((dx, dy)) = super::wnd::client_offset(owner)
            {
                x = x.saturating_add(dx);
                y = y.saturating_add(dy);
            }
        }
        if style & WS_CHILD == 0 {
            // (Kept on the desktop's work area.)
            let over_x = x
                .saturating_add(cx)
                .saturating_add(DLG_FRAME)
                .saturating_sub(work.right);
            if over_x > 0 {
                x = x.saturating_sub(over_x);
            }
            let over_y = y
                .saturating_add(cy)
                .saturating_add(DLG_FRAME)
                .saturating_sub(work.bottom);
            if over_y > 0 {
                y = y.saturating_sub(over_y);
            }
            x = x.max(work.left);
            y = y.max(work.top);
        }
    }

    // The strings CreateWindowEx gets, in one guest block.
    let mut s = Strings {
        data: Vec::new(),
        wide,
    };
    let dlg_class = dialog_class_arg(&mut s, &t.class);
    let dlg_title = text_arg(&mut s, &t.title, name_at(&t.title));
    let mut items = Vec::new();
    for item in &t.items {
        let Some(class) = class_arg(&mut s, &item.class, "") else {
            log::warn!(
                "CreateDialog: control {:#x}'s class {:?} is unknown",
                item.id,
                item.class
            );
            if t.style & DS_NOFAILCREATE != 0 {
                continue;
            }
            return HWND::null();
        };
        let text = text_arg(&mut s, &item.text, item.text_at);
        items.push((item, class, text));
    }
    let block = if s.data.is_empty() {
        0
    } else {
        let len = s.data.len() as u32;
        let at = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, len);
        if at == 0 {
            return HWND::null();
        }
        crate::guest::write_bytes(&mut ctx.memory, at, &s.data);
        at
    };
    let resolve = |a: &Arg| match a {
        Arg::Guest(g) | Arg::Raw(g) => *g,
        Arg::Block(off) => block.wrapping_add(*off),
    };
    let dlg = make(
        ctx,
        &t,
        (style, ex_style),
        [x, y, cx, cy],
        resolve(&dlg_class),
        resolve(&dlg_title),
        owner,
        hinstance,
        param,
        wide,
        dlgproc,
        (bx, by),
        &items
            .iter()
            .map(|(i, c, tx)| (*i, resolve(c), resolve(tx)))
            .collect::<Vec<_>>(),
    );
    if block != 0 {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, block);
    }
    let Some(dlg) = dlg else {
        return HWND::null();
    };
    if dlgproc != 0 {
        let focus = first_focus(dlg);
        let set = super::wnd::send_message_wide(ctx, dlg, WM_INITDIALOG, focus.into(), param);
        // (TRUE: the default focus, found again as WM_INITDIALOG may have changed the tab order;
        // not for a hidden DS_CONTROL dialog.)
        if set != 0
            && super::wnd::is_window(dlg)
            && (t.style & DS_CONTROL == 0 || t.style & WS_VISIBLE != 0)
        {
            match first_focus(dlg) {
                0 if t.style & WS_CHILD == 0 => {
                    super::SetFocus(ctx, HWND::from_raw(dlg));
                }
                0 => {}
                focus => {
                    if super::wnd::send_message(ctx, focus, WM_GETDLGCODE, 0, 0) & DLGC_HASSETSEL
                        != 0
                    {
                        super::wnd::send_message(ctx, focus, EM_SETSEL, 0, i32::MAX as u32);
                    }
                    super::SetFocus(ctx, HWND::from_raw(focus));
                }
            }
        }
    }
    // (Only when WM_INITDIALOG didn't show it already.)
    let h = HWND::from_raw(dlg);
    if t.style & WS_VISIBLE != 0
        && super::wnd::is_window(dlg)
        && super::GetWindowLongA(ctx, h, -16) & WS_VISIBLE == 0
    {
        super::ShowWindow(ctx, h, 1); // SW_SHOWNORMAL
    }
    HWND::from_raw(dlg)
}

/// The dialog window, then its controls; None (the dialog destroyed) when one can't be made.
#[allow(clippy::too_many_arguments)]
fn make(
    ctx: &mut Context,
    t: &Template,
    (style, ex_style): (u32, u32),
    xywh: [i32; 4],
    class: u32,
    title: u32,
    owner: u32,
    hinstance: u32,
    param: u64,
    wide: bool,
    dlgproc: u32,
    (bx, by): (i32, i32),
    items: &[(&Item, u32, u32)],
) -> Option<u32> {
    // (Created hidden: shown after WM_INITDIALOG when the template has WS_VISIBLE.)
    let dlg = super::wnd::create_dialog_window(
        ctx,
        ex_style,
        class,
        title,
        style & !WS_VISIBLE,
        xywh,
        owner,
        hinstance,
        param,
        wide,
    )?
    .to_raw();
    if dlg == 0 {
        return None;
    }
    super::dialog::set_dlg_proc(ctx.cpu.long_mode(), dlg, dlgproc);
    let mut default_id = None;
    for &(item, class, text) in items {
        let [x, y, cx, cy] = item.rect;
        // (A DLGTEMPLATEEX id is a DWORD that reaches hMenu and GWLP_ID with its sign:
        // testdata/user32_64_structs.w64.wine.txt "dialog templateex id". A classic one, a
        // WORD, is positive either way.)
        let id = i64::from(item.id as i32) as u64;
        let ctl = super::wnd::create_window_ex_wide(
            ctx,
            item.ex_style | WS_EX_NOPARENTNOTIFY,
            class,
            text,
            item.style | WS_CHILD,
            [
                mul_div(x, bx, 4),
                mul_div(y, by, 8),
                mul_div(cx, bx, 4),
                mul_div(cy, by, 8),
            ],
            dlg,
            id,
            hinstance,
            item.data_at.into(),
            wide,
        )
        .map_or(0, |h| h.to_raw());
        if ctl == 0 {
            log::warn!("CreateDialog: control {:#x} wasn't made", item.id);
            if t.style & DS_NOFAILCREATE != 0 {
                continue;
            }
            super::DestroyWindow(ctx, HWND::from_raw(dlg));
            return None;
        }
        // (A later default push button takes over from an earlier one: Wine's
        // DIALOG_CreateControls32 sets idResult to the last.)
        if class_is_button(&item.class) && item.style & BS_TYPEMASK == BS_DEFPUSHBUTTON {
            default_id = Some(item.id & 0xffff);
        }
    }
    super::dialog::init_info(dlg, default_id);
    super::dialog::set_base_units(dlg, bx, by);
    super::dialog::mark_made(dlg);
    Some(dlg)
}

fn class_is_button(name: &Name) -> bool {
    match name {
        Name::Ord(n) => *n == 0x80 || *n == 0,
        Name::Str { text, .. } => text.eq_ignore_ascii_case("button"),
        Name::None => false,
    }
}
