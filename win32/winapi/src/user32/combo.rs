// SPDX-License-Identifier: LGPL-2.1-or-later
//! The ComboBox control (user32's builtin "ComboBox" class): CBS_SIMPLE, CBS_DROPDOWN and
//! CBS_DROPDOWNLIST, built from an Edit part (id 1001) and a "ComboLBox" list part (id 1000,
//! listbox.rs with the combo as its owner). CB_* messages, CBN_* notifications, CBS_SORT,
//! owner-draw (WM_MEASUREITEM/DRAWITEM/DELETEITEM/COMPAREITEM passed on as ODT_COMBOBOX), the
//! drop-down list (F4, Alt+arrows, clicks, closed on focus loss), GetComboBoxInfo.
//!
//! Ported from Wine's dlls/user32/combo.c (the layout of the text area, button and list,
//! the part creation, the drop-down and roll-up, the notifications), and kept here so it can
//! be replaced as a unit. Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/user32/combo.c COMBO_NCCreate COMBO_Create CBGetTextAreaHeight CBForceDummyResize CBCalcPlacement CBGetDroppedControlRect CBPaintText COMBO_Paint CBUpdateLBox CBUpdateEdit CBDropDown CBRollUp COMBO_FlipListbox COMBO_SetFocus COMBO_KillFocus COMBO_Command COMBO_ItemOp COMBO_GetText CBResetPos COMBO_Size COMBO_Font COMBO_SetItemHeight COMBO_SelectString COMBO_LButtonDown COMBO_LButtonUp COMBO_MouseMove GetComboBoxInfo ComboWndProc_common, edit.c EDIT_CheckCombo (LGPL-2.1-or-later)

use super::controls::{self, client, send_as, send_struct};
use crate::user32::HWND;
use runtime::Context;
use std::collections::HashMap;

const CB_ERR: u32 = u32::MAX;
const CB_OKAY: u32 = 0;
const LB_ERR: i32 = -1;

const CBS_SIMPLE: u32 = 0x1;
const CBS_DROPDOWN: u32 = 0x2;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CBS_OWNERDRAWFIXED: u32 = 0x10;
const CBS_OWNERDRAWVARIABLE: u32 = 0x20;
const CBS_AUTOHSCROLL: u32 = 0x40;
const CBS_OEMCONVERT: u32 = 0x80;
const CBS_SORT: u32 = 0x100;
const CBS_HASSTRINGS: u32 = 0x200;
const CBS_NOINTEGRALHEIGHT: u32 = 0x400;
const CBS_DISABLENOSCROLL: u32 = 0x800;
const CBS_UPPERCASE: u32 = 0x2000;
const CBS_LOWERCASE: u32 = 0x4000;

const CBN_ERRSPACE: u32 = 0xffff;
const CBN_SELCHANGE: u32 = 1;
const CBN_DBLCLK: u32 = 2;
const CBN_SETFOCUS: u32 = 3;
const CBN_KILLFOCUS: u32 = 4;
const CBN_EDITCHANGE: u32 = 5;
const CBN_EDITUPDATE: u32 = 6;
const CBN_DROPDOWN: u32 = 7;
const CBN_CLOSEUP: u32 = 8;
const CBN_SELENDOK: u32 = 9;
const CBN_SELENDCANCEL: u32 = 10;

// Wine's controls.h CBF_* (the combo's wState).
const CBF_DROPPED: u32 = 0x0001;
const CBF_BUTTONDOWN: u32 = 0x0002;
const CBF_NOROLLUP: u32 = 0x0004;
const CBF_MEASUREITEM: u32 = 0x0008;
const CBF_FOCUSED: u32 = 0x0010;
const CBF_CAPTURE: u32 = 0x0020;
const CBF_EDIT: u32 = 0x0040;
const CBF_NORESIZE: u32 = 0x0080;
const CBF_NOTIFY: u32 = 0x0100;
const CBF_NOREDRAW: u32 = 0x0200;
const CBF_SELCHANGE: u32 = 0x0400;
const CBF_NOEDITNOTIFY: u32 = 0x1000;
const CBF_NOLBSELECT: u32 = 0x2000;
const CBF_BEENFOCUSED: u32 = 0x4000;
const CBF_EUI: u32 = 0x8000;

pub(crate) const ID_CB_LISTBOX: u32 = 1000;
pub(crate) const ID_CB_EDIT: u32 = 1001;

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_EX_CLIENTEDGE: u32 = 0x200;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const WS_EX_NOPARENTNOTIFY: u32 = 0x4;

const LBS_NOTIFY: u32 = 0x1;
const LBS_SORT: u32 = 0x2;
const LBS_HASSTRINGS: u32 = 0x40;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const LBS_DISABLENOSCROLL: u32 = 0x1000;
pub(crate) const LBS_COMBOBOX: u32 = 0x8000;

const ES_LEFT: u32 = 0;
const ES_UPPERCASE: u32 = 0x8;
const ES_LOWERCASE: u32 = 0x10;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_NOHIDESEL: u32 = 0x100;
pub(crate) const ES_COMBO: u32 = 0x200;
const ES_OEMCONVERT: u32 = 0x400;

const ODT_COMBOBOX: u32 = 3;
const ODA_DRAWENTIRE: u32 = 1;
const ODS_SELECTED: u32 = 1;
const ODS_DISABLED: u32 = 4;
const ODS_FOCUS: u32 = 0x10;
const ODS_COMBOBOXEDIT: u32 = 0x1000;

const VK_RETURN: u32 = 0x0d;
const VK_ESCAPE: u32 = 0x1b;
const VK_PRIOR: u32 = 0x21;
const VK_NEXT: u32 = 0x22;
const VK_UP: u32 = 0x26;
const VK_DOWN: u32 = 0x28;
const VK_F4: u32 = 0x73;

// The look's sizes (Wine: COMBO_XBORDERSIZE etc.).
const BORDER: i32 = 2;
const EDIT_BUTTON_SPACE: i32 = 0;
const EDIT_PADDING: i32 = 1;

// The list and edit messages the combo passes on.
const LB_ADDSTRING: u32 = 0x180;
const LB_INSERTSTRING: u32 = 0x181;
const LB_DELETESTRING: u32 = 0x182;
const LB_RESETCONTENT: u32 = 0x184;
const LB_SETCURSEL: u32 = 0x186;
const LB_GETCURSEL: u32 = 0x188;
const LB_GETTEXT: u32 = 0x189;
const LB_GETTEXTLEN: u32 = 0x18a;
const LB_GETCOUNT: u32 = 0x18b;
const LB_SELECTSTRING: u32 = 0x18c;
const LB_DIR: u32 = 0x18d;
const LB_GETTOPINDEX: u32 = 0x18e;
const LB_FINDSTRING: u32 = 0x18f;
const LB_SETTOPINDEX: u32 = 0x197;
const LB_GETITEMDATA: u32 = 0x199;
const LB_SETITEMDATA: u32 = 0x19a;
const LB_SETCARETINDEX: u32 = 0x19e;
const LB_SETITEMHEIGHT: u32 = 0x1a0;
const LB_GETITEMHEIGHT: u32 = 0x1a1;
const LB_FINDSTRINGEXACT: u32 = 0x1a2;
const LB_SETLOCALE: u32 = 0x1a5;
const LB_GETLOCALE: u32 = 0x1a6;
const LB_GETHORIZONTALEXTENT: u32 = 0x193;
const LB_SETHORIZONTALEXTENT: u32 = 0x194;
const LB_INITSTORAGE: u32 = 0x1a8;
pub(crate) const LB_CARETON: u32 = 0x1a3;
pub(crate) const LB_CARETOFF: u32 = 0x1a4;
const EM_GETSEL: u32 = 0xb0;
const EM_SETSEL: u32 = 0xb1;
const EM_LIMITTEXT: u32 = 0xc5;

const WM_SETTEXT: u32 = 0x0c;
const WM_GETTEXT: u32 = 0x0d;
const WM_GETTEXTLENGTH: u32 = 0x0e;
const WM_SETFONT: u32 = 0x30;
const WM_KEYDOWN: u32 = 0x100;
const WM_SYSKEYDOWN: u32 = 0x104;
const WM_COMMAND: u32 = 0x111;
const WM_LBUTTONDOWN: u32 = 0x201;
const WM_MEASUREITEM: u32 = 0x2c;
const WM_DRAWITEM: u32 = 0x2b;
const WM_CTLCOLORLISTBOX: u32 = 0x134;

/// One combo's state (Wine's HEADCOMBO). Rects are [left, top, right, bottom].
#[derive(Clone, Default)]
struct Combo {
    style: u32,
    state: u32,
    owner: u32,
    list: u32,
    edit: u32,
    font: u32,
    item_height: i32,
    fixed_owner_draw_height: i32,
    dropped_width: i32,
    dropped_index: i32,
    text_rect: [i32; 4],
    button_rect: [i32; 4],
    dropped_rect: [i32; 4],
}

impl Combo {
    fn kind(&self) -> u32 {
        self.style & CBS_DROPDOWNLIST
    }
    fn ownerdrawn(&self) -> bool {
        self.style & (CBS_OWNERDRAWFIXED | CBS_OWNERDRAWVARIABLE) != 0
    }
    fn has_strings(&self) -> bool {
        self.style & CBS_HASSTRINGS != 0
    }
}

static COMBOS: std::sync::Mutex<Option<HashMap<u32, Combo>>> = std::sync::Mutex::new(None);
fn combos() -> std::sync::MutexGuard<'static, Option<HashMap<u32, Combo>>> {
    COMBOS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Run `f` on the combo's state. Never held across a message: the parts call back in.
fn with<R>(hwnd: u32, f: impl FnOnce(&mut Combo) -> R) -> Option<R> {
    combos().as_mut()?.get_mut(&hwnd).map(f)
}

fn get(hwnd: u32) -> Option<Combo> {
    with(hwnd, |c| c.clone())
}

fn flags(hwnd: u32) -> u32 {
    with(hwnd, |c| c.state).unwrap_or(0)
}

fn set_flags(hwnd: u32, on: u32) {
    with(hwnd, |c| c.state |= on);
}

fn clear_flags(hwnd: u32, off: u32) {
    with(hwnd, |c| c.state &= !off);
}

fn send(ctx: &mut Context, to: u32, msg: u32, w: u32, l: u32) -> u32 {
    if to == 0 {
        return 0;
    }
    super::wnd::send_message(ctx, to, msg, w, l)
}

/// WM_COMMAND(MAKEWPARAM(id, code), combo) to the owner (Wine: CB_NOTIFY).
fn notify(ctx: &mut Context, hwnd: u32, code: u32) {
    let owner = with(hwnd, |c| c.owner).unwrap_or(0);
    let (_, _, id) = controls::window_info(hwnd);
    send(
        ctx,
        owner,
        WM_COMMAND,
        (id & 0xffff) | ((code & 0xffff) << 16),
        hwnd,
    );
}

/// A guest buffer of `units` UTF-16 units filled by `msg` to `to` (LB_GETTEXT, WM_GETTEXT):
/// the text it wrote, up to the returned length.
fn get_text_w(ctx: &mut Context, to: u32, msg: u32, w: u32, units: u32) -> Option<Vec<u16>> {
    // (A heap buffer of the whole size: LB_GETTEXT writes all of the item whatever the
    // buffer, so stack scratch space could be overrun.)
    let cap = units.saturating_add(1);
    let size = cap.checked_mul(2)?;
    let at = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4));
    if at == 0 {
        return None;
    }
    let n = send_as(ctx, to, msg, w, at, true);
    let text = (n as i32 != LB_ERR).then(|| {
        let n = n.min(cap.saturating_sub(1));
        (0..n)
            .map(|i| ctx.memory.read::<u16>(at.wrapping_add(i.wrapping_mul(2))))
            .collect()
    });
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, at);
    text
}

/// `text` sent as a W string to `to` (WM_SETTEXT, LB_FINDSTRING).
fn send_text_w(ctx: &mut Context, to: u32, msg: u32, w: u32, text: &[u16]) -> u32 {
    // (On the guest heap: an item's text has no length limit.)
    let mut b: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
    b.extend_from_slice(&[0, 0]);
    let Ok(size) = u32::try_from(b.len()) else {
        return 0;
    };
    let at = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size);
    if at == 0 || !crate::guest::write_bytes(&mut ctx.memory, at, &b) {
        return 0;
    }
    let r = send_as(ctx, to, msg, w, at, true);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, at);
    r
}

/// The list item `i`'s text (LB_GETTEXTLEN, LB_GETTEXT).
fn list_text(ctx: &mut Context, list: u32, i: i32) -> Option<Vec<u16>> {
    let len = send_as(ctx, list, LB_GETTEXTLEN, i as u32, 0, true) as i32;
    if len == LB_ERR {
        return None;
    }
    get_text_w(ctx, list, LB_GETTEXT, i as u32, len.max(0) as u32)
}

fn font_text_height(ctx: &mut Context, hwnd: u32, font: u32) -> i32 {
    controls::font_height(ctx, hwnd, font).saturating_add(4)
}

/// WM_NCCREATE (Wine: COMBO_NCCreate): the scroll bar and border styles dropped.
fn nc_create(hwnd: u32, style: u32) -> u32 {
    let clean = style & !(WS_BORDER | WS_HSCROLL | WS_VSCROLL);
    let ex = super::wnd::with_window(HWND::from_raw(hwnd), |w| {
        w.style = clean;
        w.ex_style &= !WS_EX_CLIENTEDGE;
        w.ex_style
    })
    .unwrap_or(0);
    let mut c = Combo {
        style: clean,
        ..Default::default()
    };
    if style & (CBS_OWNERDRAWFIXED | CBS_OWNERDRAWVARIABLE) == 0 {
        c.style |= CBS_HASSTRINGS;
    }
    if ex & WS_EX_NOPARENTNOTIFY == 0 {
        c.state |= CBF_NOTIFY;
    }
    combos().get_or_insert_with(HashMap::new).insert(hwnd, c);
    1
}

/// The text area's height: CB_SETITEMHEIGHT's or the font's + 4, or the owner's
/// WM_MEASUREITEM answer the first time for an owner-draw combo. Wine: CBGetTextAreaHeight.
fn text_area_height(ctx: &mut Context, hwnd: u32, clip_item_height: bool) -> i32 {
    let Some(c) = get(hwnd) else { return 0 };
    if clip_item_height && !c.ownerdrawn() {
        let th = font_text_height(ctx, hwnd, c.font);
        with(hwnd, |c| c.item_height = c.item_height.max(th));
    }
    let Some(c) = get(hwnd) else { return 0 };
    let mut item_height = c.item_height;
    if c.ownerdrawn() && c.state & CBF_MEASUREITEM != 0 {
        clear_flags(hwnd, CBF_MEASUREITEM);
        let (_, _, id) = controls::window_info(hwnd);
        let (cw, _) = client(hwnd);
        let (_, mis) = send_struct(
            ctx,
            c.owner,
            WM_MEASUREITEM,
            id,
            [
                ODT_COMBOBOX,
                id,
                u32::MAX,
                cw as u32,
                item_height.wrapping_sub(2) as u32,
                0,
            ],
        );
        let measured = (mis[4] as i32).wrapping_add(2);
        if c.style & CBS_OWNERDRAWFIXED != 0 {
            let (_, mis) = send_struct(
                ctx,
                c.owner,
                WM_MEASUREITEM,
                id,
                [ODT_COMBOBOX, id, 0, cw as u32, c.item_height as u32, 0],
            );
            with(hwnd, |c| c.fixed_owner_draw_height = mis[4] as i32);
        }
        item_height = measured;
        with(hwnd, |c| c.item_height = measured);
    }
    item_height
}

/// The text area, button and dropped list rects from the client rect. Wine: CBCalcPlacement.
fn calc_placement(ctx: &mut Context, hwnd: u32) {
    let (cw, ch) = client(hwnd);
    let height = text_area_height(ctx, hwnd, false);
    let cx_vscroll = super::GetSystemMetrics(ctx, 2);
    with(hwnd, |c| {
        let mut t = [
            BORDER,
            BORDER,
            cw.wrapping_sub(BORDER),
            ch.wrapping_sub(BORDER),
        ];
        t[3] = t[1].wrapping_add(height);
        let mut b = t;
        if c.kind() == CBS_SIMPLE {
            b[0] = 0;
            b[2] = 0;
            b[3] = 0;
        } else {
            b[0] = b[2].wrapping_sub(cx_vscroll);
            t[2] = b[0];
        }
        if c.kind() == CBS_DROPDOWN {
            t[2] = t[2].wrapping_sub(EDIT_BUTTON_SPACE);
        }
        if c.kind() != CBS_DROPDOWNLIST {
            t = [
                t[0].wrapping_add(EDIT_PADDING),
                t[1].wrapping_add(EDIT_PADDING),
                t[2].wrapping_sub(EDIT_PADDING),
                t[3].wrapping_sub(EDIT_PADDING),
            ];
        }
        if c.kind() == CBS_SIMPLE {
            c.dropped_rect = [0, t[3].wrapping_add(BORDER), cw, ch];
        } else if c.dropped_width < b[2].wrapping_add(BORDER) {
            c.dropped_rect[2] = c.dropped_rect[0].wrapping_add(b[2]).wrapping_add(BORDER);
            if c.kind() == CBS_DROPDOWN {
                c.dropped_rect[2] = c.dropped_rect[2].wrapping_sub(EDIT_BUTTON_SPACE);
            }
        } else {
            c.dropped_rect[2] = c.dropped_rect[0].wrapping_add(c.dropped_width);
        }
        if t[2] < t[0] {
            t[2] = t[0];
        }
        c.text_rect = t;
        c.button_rect = b;
    });
}

/// The parts moved to their rects. Wine: CBResetPos.
fn reset_pos(ctx: &mut Context, hwnd: u32, redraw: bool) {
    let Some(c) = get(hwnd) else { return };
    let drop = c.kind() != CBS_SIMPLE;
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_NOREDRAW: u32 = 0x8;
    const SWP_NOACTIVATE: u32 = 0x10;
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | if drop { SWP_NOREDRAW } else { 0 };
    if c.state & CBF_EDIT != 0 && c.edit != 0 {
        let t = c.text_rect;
        super::SetWindowPos(
            ctx,
            HWND::from_raw(c.edit),
            0,
            t[0],
            t[1],
            t[2].wrapping_sub(t[0]),
            t[3].wrapping_sub(t[1]),
            flags,
        );
    }
    if c.list != 0 {
        let d = c.dropped_rect;
        super::SetWindowPos(
            ctx,
            HWND::from_raw(c.list),
            0,
            d[0],
            d[1],
            d[2].wrapping_sub(d[0]),
            d[3].wrapping_sub(d[1]),
            flags,
        );
    }
    if drop {
        if flags_of(hwnd) & CBF_DROPPED != 0 {
            clear_flags(hwnd, CBF_DROPPED);
            super::ShowWindow(ctx, HWND::from_raw(c.list), 0);
        }
        if redraw && flags_of(hwnd) & CBF_NOREDRAW == 0 {
            invalidate(ctx, hwnd);
        }
    }
}

fn flags_of(hwnd: u32) -> u32 {
    flags(hwnd)
}

fn invalidate(ctx: &mut Context, hwnd: u32) {
    super::InvalidateRect(ctx, HWND::from_raw(hwnd), crate::Ptr::new(0), true);
}

/// A resize to the text area's height that keeps the dropped rect: the layout redone.
/// Wine: CBForceDummyResize.
fn force_dummy_resize(ctx: &mut Context, hwnd: u32) {
    let h = text_area_height(ctx, hwnd, false).wrapping_add(2 * BORDER);
    let r = controls::window_rect(ctx, hwnd);
    set_flags(hwnd, CBF_NORESIZE);
    const SWP_NOMOVE: u32 = 0x2;
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_NOACTIVATE: u32 = 0x10;
    super::SetWindowPos(
        ctx,
        HWND::from_raw(hwnd),
        0,
        0,
        0,
        r[2].wrapping_sub(r[0]),
        h,
        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    clear_flags(hwnd, CBF_NORESIZE);
    calc_placement(ctx, hwnd);
    reset_pos(ctx, hwnd, false);
}

/// WM_CREATE: the list and edit parts made. Wine: COMBO_Create.
fn create(ctx: &mut Context, hwnd: u32, parent: u32, style: u32, wide: bool) -> u32 {
    with(hwnd, |c| {
        if c.kind() == 0 {
            c.style |= CBS_SIMPLE;
        }
        if c.kind() != CBS_DROPDOWNLIST {
            c.state |= CBF_EDIT;
        }
        c.owner = parent;
        c.dropped_width = 0;
    });
    let ih = font_text_height(ctx, hwnd, 0);
    with(hwnd, |c| {
        c.item_height = ih;
        c.state |= CBF_MEASUREITEM;
    });
    if parent == 0 && style & WS_VISIBLE != 0 {
        log::warn!("ComboBox {hwnd:#x}: no owner for a visible combo");
        return u32::MAX;
    }
    let (cw, ch) = client(hwnd);
    with(hwnd, |c| c.dropped_rect = [0, 0, cw, ch]);
    calc_placement(ctx, hwnd);
    let Some(c) = get(hwnd) else { return u32::MAX };
    if c.kind() != CBS_SIMPLE {
        let mut d = c.dropped_rect;
        d[1] = c.text_rect[3].wrapping_add(BORDER);
        if c.kind() == CBS_DROPDOWN {
            d[0] = d[0].wrapping_add(EDIT_BUTTON_SPACE);
        }
        d[3] = d[3].max(d[1]);
        d[2] = d[2].max(d[0]);
        let d = controls::map_rect(ctx, hwnd, 0, d);
        with(hwnd, |c| c.dropped_rect = d);
    }
    let Some(c) = get(hwnd) else { return u32::MAX };
    let mut lb_style = (LBS_NOTIFY | LBS_COMBOBOX | WS_BORDER | WS_CLIPSIBLINGS | WS_CHILD)
        | (style & (WS_VSCROLL | CBS_OWNERDRAWFIXED | CBS_OWNERDRAWVARIABLE));
    if c.style & CBS_SORT != 0 {
        lb_style |= LBS_SORT;
    }
    if c.style & CBS_HASSTRINGS != 0 {
        lb_style |= LBS_HASSTRINGS;
    }
    if c.style & CBS_NOINTEGRALHEIGHT != 0 {
        lb_style |= LBS_NOINTEGRALHEIGHT;
    }
    if c.style & CBS_DISABLENOSCROLL != 0 {
        lb_style |= LBS_DISABLENOSCROLL;
    }
    let mut lb_ex = 0;
    if c.kind() == CBS_SIMPLE {
        lb_style = (lb_style | WS_VISIBLE) & !WS_BORDER;
        lb_ex |= WS_EX_CLIENTEDGE;
    } else {
        // Wine: dlls/user32/combo.c COMBO_Create (WS_CHILD drops WS_EX_TOPMOST until
        // CB_SHOWDROPDOWN's SetWindowPos(HWND_TOPMOST); tests/combo.c test_listbox_styles).
        lb_ex |= WS_EX_TOOLWINDOW;
    }
    let d = c.dropped_rect;
    let list = controls::create_part(
        ctx,
        lb_ex,
        "ComboLBox",
        lb_style,
        [d[0], d[1], d[2].wrapping_sub(d[0]), d[3].wrapping_sub(d[1])],
        hwnd,
        ID_CB_LISTBOX,
        hwnd,
        wide,
    );
    if list == 0 {
        log::warn!("ComboBox {hwnd:#x}: the list part wasn't made");
        return u32::MAX;
    }
    with(hwnd, |c| c.list = list);
    if c.state & CBF_EDIT != 0 {
        let mut es = WS_CHILD | WS_VISIBLE | ES_NOHIDESEL | ES_LEFT | ES_COMBO;
        if c.style & CBS_OEMCONVERT != 0 {
            es |= ES_OEMCONVERT;
        }
        if c.style & CBS_AUTOHSCROLL != 0 {
            es |= ES_AUTOHSCROLL;
        }
        if c.style & CBS_LOWERCASE != 0 {
            es |= ES_LOWERCASE;
        } else if c.style & CBS_UPPERCASE != 0 {
            es |= ES_UPPERCASE;
        }
        if !super::IsWindowEnabled(ctx, HWND::from_raw(hwnd)) {
            es |= WS_DISABLED;
        }
        let t = c.text_rect;
        let edit = controls::create_part(
            ctx,
            0,
            "Edit",
            es,
            [t[0], t[1], t[2].wrapping_sub(t[0]), t[3].wrapping_sub(t[1])],
            hwnd,
            ID_CB_EDIT,
            0,
            wide,
        );
        if edit == 0 {
            log::warn!("ComboBox {hwnd:#x}: the edit part wasn't made");
            return u32::MAX;
        }
        with(hwnd, |c| c.edit = edit);
    }
    if c.kind() != CBS_SIMPLE {
        // The list is a top-level window while it drops down (Wine: "the trick with parent").
        super::SetParent(
            ctx,
            HWND::from_raw(list),
            HWND::from_raw(super::DESKTOP_HWND),
        );
        force_dummy_resize(ctx, hwnd);
    }
    0
}

/// The list's selection from the edit's text (LB_FINDSTRING): the index found. Wine:
/// CBUpdateLBox.
fn update_lbox(ctx: &mut Context, hwnd: u32, select: bool) -> i32 {
    let Some(c) = get(hwnd) else { return LB_ERR };
    let mut idx = LB_ERR;
    let len = send_as(ctx, c.edit, WM_GETTEXTLENGTH, 0, 0, true) as i32;
    if len > 0
        && let Some(text) = get_text_w(
            ctx,
            c.edit,
            WM_GETTEXT,
            (len as u32).wrapping_add(1),
            len as u32,
        )
    {
        idx = send_text_w(ctx, c.list, LB_FINDSTRING, u32::MAX, &text) as i32;
    }
    send(
        ctx,
        c.list,
        LB_SETCURSEL,
        if select { idx as u32 } else { u32::MAX },
        0,
    );
    send(ctx, c.list, LB_SETCARETINDEX, idx.max(0) as u32, 0);
    send(ctx, c.list, LB_SETTOPINDEX, idx.max(0) as u32, 0);
    idx
}

/// The list item `index`'s text into the edit (all of it selected when focused). Wine:
/// CBUpdateEdit.
fn update_edit(ctx: &mut Context, hwnd: u32, index: i32) {
    let Some(c) = get(hwnd) else { return };
    let text = if index >= 0 {
        list_text(ctx, c.list, index).unwrap_or_default()
    } else {
        Vec::new()
    };
    if c.has_strings() {
        set_flags(hwnd, CBF_NOEDITNOTIFY | CBF_NOLBSELECT);
        send_text_w(ctx, c.edit, WM_SETTEXT, 0, &text);
        clear_flags(hwnd, CBF_NOEDITNOTIFY | CBF_NOLBSELECT);
    }
    if flags(hwnd) & CBF_FOCUSED != 0 {
        send(ctx, c.edit, EM_SETSEL, 0, u32::MAX);
    }
}

/// The list dropped down below the combo. Wine: CBDropDown.
fn drop_down(ctx: &mut Context, hwnd: u32) {
    notify(ctx, hwnd, CBN_DROPDOWN);
    set_flags(hwnd, CBF_DROPPED);
    let Some(c) = get(hwnd) else { return };
    if c.kind() == CBS_DROPDOWN {
        let i = update_lbox(ctx, hwnd, true);
        with(hwnd, |c| c.dropped_index = i);
        if flags(hwnd) & CBF_CAPTURE == 0 && i >= 0 {
            update_edit(ctx, hwnd, i);
        }
    } else {
        let i = send(ctx, c.list, LB_GETCURSEL, 0, 0) as i32;
        with(hwnd, |c| c.dropped_index = i);
        send(ctx, c.list, LB_SETTOPINDEX, i.max(0) as u32, 0);
        send(ctx, c.list, LB_CARETON, 0, 0);
    }
    let Some(c) = get(hwnd) else { return };
    let mut rect = controls::window_rect(ctx, hwnd);
    if c.kind() == CBS_DROPDOWN {
        rect[0] = rect[0].wrapping_add(EDIT_BUTTON_SPACE);
    }
    let mut height = c.dropped_rect[3].wrapping_sub(c.dropped_rect[1]);
    let lr = controls::window_rect(ctx, c.list);
    height = height.max(lr[3].wrapping_sub(lr[1]));
    let n = send(ctx, c.list, LB_GETCOUNT, 0, 0) as i32;
    if n > 0 {
        let ih = send(ctx, c.list, LB_GETITEMHEIGHT, 0, 0) as i32;
        let total = ih.saturating_mul(n);
        if total < height.wrapping_sub(BORDER) {
            height = total.saturating_add(BORDER);
        }
    }
    let mut r = [
        rect[0],
        rect[3],
        rect[0].wrapping_add(c.dropped_rect[2].wrapping_sub(c.dropped_rect[0])),
        rect[3].wrapping_add(height),
    ];
    // (Above the combo when it would leave the screen: the primary monitor's work area is
    // the screen here, there being no taskbar.)
    let screen_bottom = super::GetSystemMetrics(ctx, 1);
    if r[3] > screen_bottom {
        r[1] = rect[1].wrapping_sub(height).max(0);
        r[3] = r[1].wrapping_add(height).min(screen_bottom);
    }
    const HWND_TOPMOST: u32 = u32::MAX;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_SHOWWINDOW: u32 = 0x40;
    super::SetWindowPos(
        ctx,
        HWND::from_raw(c.list),
        HWND_TOPMOST,
        r[0],
        r[1],
        r[2].wrapping_sub(r[0]),
        r[3].wrapping_sub(r[1]),
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    if flags(hwnd) & CBF_NOREDRAW == 0 {
        invalidate(ctx, hwnd);
    }
    super::EnableWindow(ctx, HWND::from_raw(c.list), true);
    if super::GetCapture(ctx).to_raw() != hwnd {
        super::SetCapture(ctx, HWND::from_raw(c.list));
    }
}

/// The list hidden: CBN_SELENDOK/CBN_SELENDCANCEL, then CBN_CLOSEUP. Wine: CBRollUp.
fn roll_up(ctx: &mut Context, hwnd: u32, ok: bool, _button: bool) {
    notify(ctx, hwnd, if ok { CBN_SELENDOK } else { CBN_SELENDCANCEL });
    let Some(c) = get(hwnd) else { return };
    if !super::wnd::is_window(hwnd) || c.kind() == CBS_SIMPLE || c.state & CBF_DROPPED == 0 {
        return;
    }
    clear_flags(hwnd, CBF_DROPPED);
    super::ShowWindow(ctx, HWND::from_raw(c.list), 0);
    if super::GetCapture(ctx).to_raw() == c.list {
        super::ReleaseCapture(ctx);
    }
    if flags(hwnd) & CBF_NOREDRAW == 0 {
        invalidate(ctx, hwnd);
    }
    notify(ctx, hwnd, CBN_CLOSEUP);
}

/// Show or hide the list: whether it is now dropped. Wine: COMBO_FlipListbox.
pub(crate) fn flip(ctx: &mut Context, hwnd: u32, ok: bool, redraw_button: bool) -> bool {
    if flags(hwnd) & CBF_DROPPED != 0 {
        roll_up(ctx, hwnd, ok, redraw_button);
        return false;
    }
    drop_down(ctx, hwnd);
    true
}

fn set_focus(ctx: &mut Context, hwnd: u32) {
    let Some(c) = get(hwnd) else { return };
    if c.state & CBF_FOCUSED != 0 {
        return;
    }
    if c.kind() == CBS_DROPDOWNLIST {
        send(ctx, c.list, LB_CARETON, 0, 0);
    }
    if c.state & CBF_EDIT == 0 {
        invalidate(ctx, hwnd);
    }
    notify(ctx, hwnd, CBN_SETFOCUS);
    set_flags(hwnd, CBF_FOCUSED);
}

fn kill_focus(ctx: &mut Context, hwnd: u32) {
    if flags(hwnd) & CBF_FOCUSED == 0 {
        return;
    }
    roll_up(ctx, hwnd, false, true);
    if !super::wnd::is_window(hwnd) {
        return;
    }
    let Some(c) = get(hwnd) else { return };
    if c.kind() == CBS_DROPDOWNLIST {
        send(ctx, c.list, LB_CARETOFF, 0, 0);
    }
    clear_flags(hwnd, CBF_FOCUSED);
    if c.state & CBF_EDIT == 0 {
        invalidate(ctx, hwnd);
    }
    notify(ctx, hwnd, CBN_KILLFOCUS);
}

/// WM_COMMAND from a part. Wine: COMBO_Command.
fn command(ctx: &mut Context, hwnd: u32, w: u32, from: u32) -> u32 {
    let Some(c) = get(hwnd) else { return 0 };
    let code = w >> 16;
    if c.state & CBF_EDIT != 0 && from == c.edit && from != 0 {
        match code {
            0x100 => set_focus(ctx, hwnd),  // EN_SETFOCUS
            0x200 => kill_focus(ctx, hwnd), // EN_KILLFOCUS
            0x300 => {
                // EN_CHANGE
                if flags(hwnd) & CBF_NOLBSELECT != 0 {
                    clear_flags(hwnd, CBF_NOLBSELECT);
                } else {
                    let dropped = flags(hwnd) & CBF_DROPPED != 0;
                    update_lbox(ctx, hwnd, dropped);
                }
                if flags(hwnd) & CBF_NOEDITNOTIFY == 0 {
                    notify(ctx, hwnd, CBN_EDITCHANGE);
                }
            }
            0x400 => {
                // EN_UPDATE
                if flags(hwnd) & CBF_NOEDITNOTIFY == 0 {
                    notify(ctx, hwnd, CBN_EDITUPDATE);
                }
            }
            0x500 => notify(ctx, hwnd, CBN_ERRSPACE), // EN_ERRSPACE
            _ => {}
        }
    } else if from == c.list && from != 0 {
        match code as u16 as i16 {
            -2 => notify(ctx, hwnd, CBN_ERRSPACE), // LBN_ERRSPACE
            2 => notify(ctx, hwnd, CBN_DBLCLK),    // LBN_DBLCLK
            1 | 3 => {
                // LBN_SELCHANGE, LBN_SELCANCEL: rolled up unless the arrow keys move the
                // selection in the dropped list.
                if flags(hwnd) & CBF_NOROLLUP == 0 {
                    roll_up(ctx, hwnd, code == 1, true);
                } else {
                    clear_flags(hwnd, CBF_NOROLLUP);
                }
                notify(ctx, hwnd, CBN_SELCHANGE);
                if code == 1 {
                    if flags(hwnd) & CBF_EDIT != 0 {
                        set_flags(hwnd, CBF_NOLBSELECT);
                    }
                    paint_text(ctx, hwnd, None);
                }
            }
            _ => {}
        }
    }
    0
}

/// The text field: the edit part's text from the list's selection, or (CBS_DROPDOWNLIST)
/// painted here, by the owner for an owner-draw combo. Wine: CBPaintText.
fn paint_text(ctx: &mut Context, hwnd: u32, paint_dc: Option<crate::gdi32::HDC>) {
    let Some(c) = get(hwnd) else { return };
    let id = send(ctx, c.list, LB_GETCURSEL, 0, 0) as i32;
    let text = if id != LB_ERR {
        list_text(ctx, c.list, id).unwrap_or_default()
    } else {
        Vec::new()
    };
    if c.state & CBF_EDIT != 0 {
        if c.has_strings() {
            send_text_w(ctx, c.edit, WM_SETTEXT, 0, &text);
        }
        if flags(hwnd) & CBF_FOCUSED != 0 {
            send(ctx, c.edit, EM_SETSEL, 0, 0x7fff_ffff);
        }
        return;
    }
    if c.state & CBF_NOREDRAW != 0 || !super::IsWindowVisible(ctx, HWND::from_raw(hwnd)) {
        return;
    }
    let dc = match paint_dc {
        Some(dc) => dc,
        None => super::GetDC(ctx, HWND::from_raw(hwnd)),
    };
    let old_font = (c.font != 0)
        .then(|| crate::gdi32::SelectObject(ctx, dc, crate::gdi32::HGDIOBJ::from_raw(c.font)));
    let t = c.text_rect;
    let r = inflate(t, -1);
    let brush = prepare_colors(ctx, hwnd, dc);
    controls::fill(ctx, dc, r, brush);
    let focused = c.state & CBF_FOCUSED != 0 && c.state & CBF_DROPPED == 0;
    if c.ownerdrawn() {
        let (_, _, ctl) = controls::window_info(hwnd);
        let mut st = ODS_COMBOBOXEDIT;
        if focused {
            st |= ODS_SELECTED | ODS_FOCUS;
        }
        if !super::IsWindowEnabled(ctx, HWND::from_raw(hwnd)) {
            st |= ODS_DISABLED;
        }
        let data = send(ctx, c.list, LB_GETITEMDATA, id as u32, 0);
        let dis = [
            ODT_COMBOBOX,
            ctl,
            id as u32,
            ODA_DRAWENTIRE,
            st,
            hwnd,
            dc.to_raw(),
            r[0] as u32,
            r[1] as u32,
            r[2] as u32,
            r[3] as u32,
            data,
        ];
        send_struct(ctx, c.owner, WM_DRAWITEM, ctl, dis);
    } else {
        if focused {
            let hb = super::GetSysColorBrush(ctx, 13);
            controls::fill(ctx, dc, r, hb);
            let bk = super::GetSysColor(ctx, 13);
            let fg = super::GetSysColor(ctx, 14);
            crate::gdi32::SetBkColor(ctx, dc, bk);
            crate::gdi32::SetTextColor(ctx, dc, fg);
        }
        controls::text_out(
            ctx,
            dc,
            r[0].wrapping_add(1),
            r[1].wrapping_add(1),
            r,
            &text,
        );
    }
    if let Some(old) = old_font {
        crate::gdi32::SelectObject(ctx, dc, old);
    }
    if paint_dc.is_none() {
        super::ReleaseDC(ctx, HWND::from_raw(hwnd), dc);
    }
}

/// The background brush: the owner's WM_CTLCOLORLISTBOX (CBS_DROPDOWNLIST) or
/// WM_CTLCOLOREDIT answer, COLOR_WINDOW without one. Wine: COMBO_PrepareColors.
fn prepare_colors(ctx: &mut Context, hwnd: u32, dc: crate::gdi32::HDC) -> u32 {
    let Some(c) = get(hwnd) else { return 0 };
    let enabled = super::IsWindowEnabled(ctx, HWND::from_raw(hwnd));
    let msg = if enabled && c.state & CBF_EDIT == 0 {
        WM_CTLCOLORLISTBOX
    } else {
        0x133 // WM_CTLCOLOREDIT (Wine: a disabled combo asks as WM_CTLCOLORSTATIC)
    };
    let msg = if enabled { msg } else { 0x138 };
    let b = send(ctx, c.owner, msg, dc.to_raw(), hwnd);
    if b != 0 {
        b
    } else {
        super::GetSysColorBrush(ctx, 5)
    }
}

/// WM_PAINT. Wine: COMBO_Paint (the sunken border drawn as a frame, the button as a face
/// with an arrow).
fn paint(ctx: &mut Context, hwnd: u32, wdc: u32) {
    let ps_bytes = [0u8; 64];
    controls::with_guest_bytes(ctx, &ps_bytes, |ctx, ps| {
        let h = HWND::from_raw(hwnd);
        let dc = if wdc != 0 {
            crate::gdi32::HDC::from_raw(wdc)
        } else {
            super::BeginPaint(ctx, h, crate::Ptr::new(ps))
        };
        if let Some(c) = get(hwnd)
            && c.state & CBF_NOREDRAW == 0
            && !dc.is_null()
        {
            let brush = prepare_colors(ctx, hwnd, dc);
            if c.state & CBF_EDIT == 0 {
                controls::fill(ctx, dc, c.text_rect, brush);
            }
            // The border (EDGE_SUNKEN): shadow above and left, highlight below and right.
            let outer = if c.kind() != CBS_SIMPLE {
                let (cw, ch) = client(hwnd);
                [0, 0, cw, ch]
            } else {
                let t = c.text_rect;
                inflate(t, EDIT_PADDING + BORDER)
            };
            let shadow = super::GetSysColorBrush(ctx, 16);
            let light = super::GetSysColorBrush(ctx, 20);
            frame(ctx, dc, outer, shadow, light);
            let b = c.button_rect;
            if b[2] > b[0] {
                let face = super::GetSysColorBrush(ctx, 15);
                controls::fill(ctx, dc, b, face);
                let arrow = super::GetSysColorBrush(ctx, 18);
                let cx = b[0].wrapping_add(b[2].wrapping_sub(b[0]).wrapping_shr(1));
                let cy = b[1]
                    .wrapping_add(b[3].wrapping_sub(b[1]).wrapping_shr(1))
                    .wrapping_sub(1);
                for k in 0..4i32 {
                    let y = cy.wrapping_add(k);
                    let row = [
                        cx.wrapping_sub(3).wrapping_add(k),
                        y,
                        cx.wrapping_add(4).wrapping_sub(k),
                        y.wrapping_add(1),
                    ];
                    controls::fill(ctx, dc, row, arrow);
                }
            }
            if c.kind() != CBS_DROPDOWNLIST {
                let t = c.text_rect;
                let wb = super::GetSysColorBrush(ctx, 5);
                frame(ctx, dc, inflate(t, EDIT_PADDING), wb, wb);
            }
            if c.state & CBF_EDIT == 0 {
                paint_text(ctx, hwnd, Some(dc));
            }
        }
        if wdc == 0 {
            super::EndPaint(ctx, h, crate::Ptr::new(ps));
        }
    });
}

/// `r` grown by `by` on each side (shrunk for a negative `by`).
fn inflate(r: [i32; 4], by: i32) -> [i32; 4] {
    [
        r[0].wrapping_sub(by),
        r[1].wrapping_sub(by),
        r[2].wrapping_add(by),
        r[3].wrapping_add(by),
    ]
}

/// A one-pixel frame: `tl` on the top and left edges, `br` on the bottom and right.
fn frame(ctx: &mut Context, dc: crate::gdi32::HDC, r: [i32; 4], tl: u32, br: u32) {
    let (r1, b1) = (r[1].wrapping_add(1), r[3].wrapping_sub(1));
    let (l1, rr1) = (r[0].wrapping_add(1), r[2].wrapping_sub(1));
    controls::fill(ctx, dc, [r[0], r[1], r[2], r1], tl);
    controls::fill(ctx, dc, [r[0], r[1], l1, r[3]], tl);
    controls::fill(ctx, dc, [r[0], b1, r[2], r[3]], br);
    controls::fill(ctx, dc, [rr1, r[1], r[2], r[3]], br);
}

/// WM_SIZE: a drop-down combo kept at its text area's height (a taller size goes to the
/// dropped list). Wine: COMBO_Size.
fn size(ctx: &mut Context, hwnd: u32) {
    let Some(c) = get(hwnd) else { return };
    if c.list == 0 || c.state & CBF_NORESIZE != 0 {
        return;
    }
    if c.kind() != CBS_SIMPLE {
        let r = controls::window_rect(ctx, hwnd);
        let (cur_h, cur_w) = (r[3].wrapping_sub(r[1]), r[2].wrapping_sub(r[0]));
        let new_h = text_area_height(ctx, hwnd, true).wrapping_add(2 * BORDER);
        if cur_h > new_h {
            with(hwnd, |c| {
                c.dropped_rect[3] = c.dropped_rect[1].wrapping_add(cur_h.wrapping_sub(new_h))
            });
        }
        if cur_h != new_h {
            set_flags(hwnd, CBF_NORESIZE);
            const SWP_NOMOVE: u32 = 0x2;
            const SWP_NOZORDER: u32 = 0x4;
            const SWP_NOREDRAW: u32 = 0x8;
            const SWP_NOACTIVATE: u32 = 0x10;
            super::SetWindowPos(
                ctx,
                HWND::from_raw(hwnd),
                0,
                0,
                0,
                cur_w,
                new_h,
                SWP_NOZORDER | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOREDRAW,
            );
            clear_flags(hwnd, CBF_NORESIZE);
        }
    }
    calc_placement(ctx, hwnd);
    reset_pos(ctx, hwnd, false);
}

/// WM_SETFONT. Wine: COMBO_Font.
fn set_font(ctx: &mut Context, hwnd: u32, font: u32, redraw: u32) {
    with(hwnd, |c| c.font = font);
    let Some(c) = get(hwnd) else { return };
    if !c.ownerdrawn() {
        let h = font_text_height(ctx, hwnd, font);
        with(hwnd, |c| c.item_height = h);
    }
    if c.state & CBF_EDIT != 0 {
        send(ctx, c.edit, WM_SETFONT, font, redraw);
    }
    send(ctx, c.list, WM_SETFONT, font, redraw);
    if c.kind() == CBS_SIMPLE {
        calc_placement(ctx, hwnd);
        reset_pos(ctx, hwnd, true);
    } else {
        force_dummy_resize(ctx, hwnd);
    }
}

/// CB_SETITEMHEIGHT. Wine: COMBO_SetItemHeight.
fn set_item_height(ctx: &mut Context, hwnd: u32, index: i32, height: i32) -> u32 {
    let Some(c) = get(hwnd) else { return CB_ERR };
    if index == -1 {
        if height < 32768 {
            with(hwnd, |c| c.item_height = height.wrapping_add(2));
            if c.kind() == CBS_SIMPLE {
                calc_placement(ctx, hwnd);
                reset_pos(ctx, hwnd, true);
            } else {
                force_dummy_resize(ctx, hwnd);
            }
            return height as u32;
        }
        CB_ERR
    } else if c.ownerdrawn() {
        send(ctx, c.list, LB_SETITEMHEIGHT, index as u32, height as u32)
    } else {
        CB_ERR
    }
}

/// WM_GETTEXT: the edit's text, or the selected item's (truncated to the buffer). Wine:
/// COMBO_GetTextW/A.
fn get_text(ctx: &mut Context, hwnd: u32, count: u32, buf: u32, wide: bool) -> u32 {
    let Some(c) = get(hwnd) else { return 0 };
    if c.state & CBF_EDIT != 0 {
        return send_as(ctx, c.edit, WM_GETTEXT, count, buf, wide);
    }
    if count == 0 || buf == 0 {
        return 0;
    }
    let idx = send(ctx, c.list, LB_GETCURSEL, 0, 0) as i32;
    let text = if idx != LB_ERR {
        list_text(ctx, c.list, idx)
    } else {
        None
    };
    let Some(text) = text else {
        controls::write_text(ctx, buf, &[], wide);
        return 0;
    };
    // (The ANSI count is in bytes: cp1252 is one byte a character.)
    let n = text.len().min((count as usize).saturating_sub(1));
    if !controls::write_text(ctx, buf, text.get(..n).unwrap_or(&[]), wide) {
        return 0;
    }
    if text.len() >= count as usize {
        count
    } else {
        n as u32
    }
}

/// WM_LBUTTONDOWN. Wine: COMBO_LButtonDown.
fn lbutton_down(ctx: &mut Context, hwnd: u32, l: u32) {
    let Some(c) = get(hwnd) else { return };
    let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
    let b = c.button_rect;
    let on_button = x >= b[0] && x < b[2] && y >= b[1] && y < b[3];
    if c.kind() == CBS_DROPDOWNLIST || (on_button && c.kind() == CBS_DROPDOWN) {
        set_flags(hwnd, CBF_BUTTONDOWN);
        if c.state & CBF_DROPPED != 0 {
            clear_flags(hwnd, CBF_BUTTONDOWN);
            roll_up(ctx, hwnd, true, false);
            if !super::wnd::is_window(hwnd) {
                return;
            }
            if flags(hwnd) & CBF_CAPTURE != 0 {
                clear_flags(hwnd, CBF_CAPTURE);
                super::ReleaseCapture(ctx);
            }
        } else {
            super::SetCapture(ctx, HWND::from_raw(hwnd));
            set_flags(hwnd, CBF_CAPTURE);
            drop_down(ctx, hwnd);
        }
        if on_button {
            invalidate(ctx, hwnd);
        }
    }
}

/// WM_LBUTTONUP. Wine: COMBO_LButtonUp.
fn lbutton_up(ctx: &mut Context, hwnd: u32) {
    let Some(c) = get(hwnd) else { return };
    if c.state & CBF_CAPTURE != 0 {
        clear_flags(hwnd, CBF_CAPTURE);
        if c.kind() == CBS_DROPDOWN {
            let i = update_lbox(ctx, hwnd, true);
            if i >= 0 {
                set_flags(hwnd, CBF_NOLBSELECT);
                update_edit(ctx, hwnd, i);
                clear_flags(hwnd, CBF_NOLBSELECT);
            }
        }
        super::ReleaseCapture(ctx);
        super::SetCapture(ctx, HWND::from_raw(c.list));
    }
    if flags(hwnd) & CBF_BUTTONDOWN != 0 {
        clear_flags(hwnd, CBF_BUTTONDOWN);
        invalidate(ctx, hwnd);
    }
}

/// WM_MOUSEMOVE while tracking: the pointer reaching the list hands the tracking over.
/// Wine: COMBO_MouseMove.
fn mouse_move(ctx: &mut Context, hwnd: u32, w: u32, l: u32) {
    let Some(c) = get(hwnd) else { return };
    let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
    if c.state & CBF_BUTTONDOWN != 0 {
        let b = c.button_rect;
        if !(x >= b[0] && x < b[2] && y >= b[1] && y < b[3]) {
            clear_flags(hwnd, CBF_BUTTONDOWN);
            invalidate(ctx, hwnd);
        }
    }
    let (lw, lh) = client(c.list);
    let p = controls::map_rect(ctx, hwnd, c.list, [x, y, x, y]);
    if p[0] >= 0 && p[0] < lw && p[1] >= 0 && p[1] < lh {
        clear_flags(hwnd, CBF_CAPTURE);
        super::ReleaseCapture(ctx);
        if c.kind() == CBS_DROPDOWN {
            update_lbox(ctx, hwnd, true);
        }
        send(ctx, c.list, WM_LBUTTONDOWN, w, l);
    }
}

/// GetComboBoxInfo's fields: (item rect, button rect, button state, combo, edit, list).
fn info(hwnd: u32) -> Option<[u32; 13]> {
    let c = get(hwnd)?;
    const STATE_SYSTEM_PRESSED: u32 = 0x8;
    const STATE_SYSTEM_INVISIBLE: u32 = 0x8000;
    let b = c.button_rect;
    let mut st = 0;
    if c.state & CBF_BUTTONDOWN != 0 {
        st |= STATE_SYSTEM_PRESSED;
    }
    if b[0] >= b[2] || b[1] >= b[3] {
        st |= STATE_SYSTEM_INVISIBLE;
    }
    let t = c.text_rect;
    Some([
        t[0] as u32,
        t[1] as u32,
        t[2] as u32,
        t[3] as u32,
        b[0] as u32,
        b[1] as u32,
        b[2] as u32,
        b[3] as u32,
        st,
        hwnd,
        c.edit,
        c.list,
        0,
    ])
}

/// COMBOBOXINFO (cbSize 52; 64 in a 64-bit program, whose window handles are 8 bytes) filled;
/// FALSE for a window that isn't a combo or a short cbSize.
fn fill_info(ctx: &mut Context, hwnd: u32, p: u32) -> bool {
    if p == 0 {
        return false;
    }
    let Some(size) = read_u32(&ctx.memory, p) else {
        crate::guest::bad_pointer("GetComboBoxInfo pcbi", p);
        return false;
    };
    let long = ctx.cpu.long_mode();
    if size < if long { 64 } else { 52 } {
        return false;
    }
    let Some(f) = info(hwnd) else { return false };
    // From cbSize on: two rectangles and stateButton, then the three windows.
    let b: Vec<u8> = f
        .iter()
        .take(12)
        .enumerate()
        .flat_map(|(i, v)| {
            let window = long && i >= 9;
            v.to_le_bytes()
                .into_iter()
                .chain([0; 4])
                .take(if window { 8 } else { 4 })
        })
        .collect();
    crate::guest::write_user(&mut ctx.memory, p.wrapping_add(4), &b)
}

/// Wine: dlls/user32/combo.c GetComboBoxInfo.
#[win32_derive::dllexport(nolock)]
pub fn GetComboBoxInfo(ctx: &mut Context, hwndCombo: HWND, pcbi: u32) -> bool {
    fill_info(ctx, hwndCombo.to_raw(), pcbi)
}

/// Case-convert a string the program passed (CBS_LOWERCASE/UPPERCASE), in place for W (as
/// Windows does), a copy for A.
fn convert_case(ctx: &mut Context, hwnd: u32, l: u32, wide: bool) -> Option<Vec<u16>> {
    let style = with(hwnd, |c| c.style).unwrap_or(0);
    if style & (CBS_LOWERCASE | CBS_UPPERCASE) == 0 || l == 0 {
        return None;
    }
    let text = controls::read_text(ctx, l, wide)?;
    let conv: Vec<u16> = text
        .iter()
        .map(|&c| {
            let s = String::from_utf16_lossy(&[c]);
            let t = if style & CBS_LOWERCASE != 0 {
                s.to_lowercase()
            } else {
                s.to_uppercase()
            };
            let u: Vec<u16> = t.encode_utf16().collect();
            if u.len() == 1 {
                u.first().copied().unwrap_or(c)
            } else {
                c
            }
        })
        .collect();
    if wide {
        controls::write_text(ctx, l, &conv, true);
        return None;
    }
    Some(conv)
}

/// CB_ADDSTRING/CB_INSERTSTRING to the list, case-converted for CBS_LOWERCASE/UPPERCASE.
fn add_string(ctx: &mut Context, hwnd: u32, lb_msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    let list = with(hwnd, |c| c.list).unwrap_or(0);
    match convert_case(ctx, hwnd, l, wide) {
        Some(conv) => {
            let b = controls::encode(&conv, false);
            let mut b = b;
            b.push(0);
            controls::with_guest_bytes(ctx, &b, |ctx, at| send_as(ctx, list, lb_msg, w, at, false))
        }
        None => send_as(ctx, list, lb_msg, w, l, wide),
    }
}

/// The ComboBox window procedure. Wine: ComboWndProc_common.
pub(super) fn proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    const WM_NCCREATE: u32 = 0x81;
    const WM_NCDESTROY: u32 = 0x82;
    const WM_CREATE: u32 = 0x1;
    if msg == WM_NCCREATE {
        let style = ctx.memory.read::<u32>(l.wrapping_add(0x20));
        return nc_create(hwnd, style);
    }
    let Some(c) = get(hwnd) else {
        return controls::def(ctx, hwnd, msg, w, l, wide);
    };
    match msg {
        WM_NCDESTROY => {
            if c.kind() != CBS_SIMPLE && c.list != 0 && super::wnd::is_window(c.list) {
                super::DestroyWindow(ctx, HWND::from_raw(c.list));
            }
            if let Some(m) = combos().as_mut() {
                m.remove(&hwnd);
            }
            controls::def(ctx, hwnd, msg, w, l, wide)
        }
        WM_CREATE => {
            let parent = ctx.memory.read::<u32>(l.wrapping_add(0xc));
            let style = ctx.memory.read::<u32>(l.wrapping_add(0x20));
            create(ctx, hwnd, parent, style, wide)
        }
        0x0f | 0x318 => {
            // WM_PAINT, WM_PRINTCLIENT (wParam may be a DC)
            paint(ctx, hwnd, if msg == 0x318 { w } else { 0 });
            0
        }
        0x14 => 1, // WM_ERASEBKGND: all painting in WM_PAINT, as Windows
        0x87 => {
            // WM_GETDLGCODE: Return/Escape wanted while dropped.
            let mut r = 0x1 | 0x80; // DLGC_WANTARROWS | DLGC_WANTCHARS
            if l != 0 && read_u32(&ctx.memory, l.wrapping_add(4)) == Some(WM_KEYDOWN) {
                let vk = read_u32(&ctx.memory, l.wrapping_add(8));
                if matches!(vk, Some(VK_RETURN | VK_ESCAPE)) && c.state & CBF_DROPPED != 0 {
                    r |= 0x4; // DLGC_WANTMESSAGE
                }
            }
            r
        }
        0x05 => {
            size(ctx, hwnd);
            1
        }
        0x30 => {
            set_font(ctx, hwnd, w, l);
            1
        }
        0x31 => c.font, // WM_GETFONT
        0x07 => {
            // WM_SETFOCUS: to the edit (all its text selected the first time).
            if c.state & CBF_EDIT != 0 {
                super::SetFocus(ctx, HWND::from_raw(c.edit));
                if c.state & CBF_BEENFOCUSED == 0 {
                    send(ctx, c.edit, EM_SETSEL, 0, u32::MAX);
                    set_flags(hwnd, CBF_BEENFOCUSED);
                }
            } else {
                set_focus(ctx, hwnd);
            }
            1
        }
        0x08 => {
            // WM_KILLFOCUS: unless the focus went to a part.
            if w == 0 || (w != c.edit && w != c.list) {
                kill_focus(ctx, hwnd);
            }
            1
        }
        WM_COMMAND => command(ctx, hwnd, w, l),
        WM_GETTEXT => get_text(ctx, hwnd, w, l, wide),
        WM_SETTEXT | WM_GETTEXTLENGTH | 0x303 => {
            // (WM_CLEAR)
            if msg == WM_GETTEXTLENGTH && c.state & CBF_EDIT == 0 {
                let j = send(ctx, c.list, LB_GETCURSEL, 0, 0) as i32;
                if j == -1 {
                    return 0;
                }
                return send_as(ctx, c.list, LB_GETTEXTLEN, j as u32, 0, wide);
            }
            if c.state & CBF_EDIT != 0 {
                set_flags(hwnd, CBF_NOEDITNOTIFY);
                let r = send_as(ctx, c.edit, msg, w, l, wide);
                clear_flags(hwnd, CBF_NOEDITNOTIFY);
                return r;
            }
            CB_ERR
        }
        0x300..=0x302 => {
            // WM_CUT, WM_COPY, WM_PASTE
            if c.state & CBF_EDIT != 0 {
                send_as(ctx, c.edit, msg, w, l, wide)
            } else {
                CB_ERR
            }
        }
        0x2b | 0x2c | 0x2d | 0x39 => {
            // WM_DRAWITEM, WM_MEASUREITEM, WM_DELETEITEM, WM_COMPAREITEM from the list: as
            // ODT_COMBOBOX items of the combo, to its owner. Wine: COMBO_ItemOp.
            let (_, _, id) = controls::window_info(hwnd);
            if l != 0 {
                let mut words = vec![ODT_COMBOBOX, id];
                // The item's window: DELETEITEMSTRUCT +12 (hwndItem, before itemData),
                // DRAWITEMSTRUCT +20, COMPAREITEMSTRUCT +8.
                let hwnd_at = match msg {
                    0x2d => Some(12),
                    0x2b => Some(20),
                    0x39 => Some(8),
                    _ => None,
                };
                let mut b: Vec<u8> = words.drain(..).flat_map(|v| v.to_le_bytes()).collect();
                crate::guest::write_user(&mut ctx.memory, l, &b);
                if let Some(o) = hwnd_at {
                    b = hwnd.to_le_bytes().to_vec();
                    crate::guest::write_user(&mut ctx.memory, l.wrapping_add(o), &b);
                }
            }
            send(ctx, c.owner, msg, id, l)
        }
        0x0a => {
            // WM_ENABLE
            if c.state & CBF_EDIT != 0 {
                super::EnableWindow(ctx, HWND::from_raw(c.edit), w != 0);
            }
            super::EnableWindow(ctx, HWND::from_raw(c.list), w != 0);
            invalidate(ctx, hwnd);
            1
        }
        0x0b => {
            // WM_SETREDRAW
            if w != 0 {
                clear_flags(hwnd, CBF_NOREDRAW);
            } else {
                set_flags(hwnd, CBF_NOREDRAW);
            }
            if c.state & CBF_EDIT != 0 {
                send(ctx, c.edit, msg, w, l);
            }
            send(ctx, c.list, msg, w, l);
            0
        }
        WM_SYSKEYDOWN => {
            // Alt+Up/Down
            if (l >> 16) & 0x2000 != 0 && (w == VK_UP || w == VK_DOWN) {
                flip(ctx, hwnd, false, false);
            }
            0
        }
        WM_KEYDOWN | 0x102 | 0x286 => {
            // WM_KEYDOWN, WM_CHAR, WM_IME_CHAR
            if msg == WM_KEYDOWN {
                if (w == VK_RETURN || w == VK_ESCAPE) && c.state & CBF_DROPPED != 0 {
                    roll_up(ctx, hwnd, w == VK_RETURN, false);
                    return 1;
                }
                if w == VK_F4 && c.state & CBF_EUI == 0 {
                    flip(ctx, hwnd, false, false);
                    return 1;
                }
            }
            let target = if c.state & CBF_EDIT != 0 {
                c.edit
            } else {
                c.list
            };
            send_as(ctx, target, msg, w, l, wide)
        }
        WM_LBUTTONDOWN => {
            if flags(hwnd) & CBF_FOCUSED == 0 {
                super::SetFocus(ctx, HWND::from_raw(hwnd));
            }
            if flags(hwnd) & CBF_FOCUSED != 0 {
                lbutton_down(ctx, hwnd, l);
            }
            1
        }
        0x202 => {
            lbutton_up(ctx, hwnd);
            1
        }
        0x200 => {
            if c.state & CBF_CAPTURE != 0 {
                mouse_move(ctx, hwnd, w, l);
            }
            1
        }
        0x20a => {
            // WM_MOUSEWHEEL
            if w & (0x4 | 0x8) != 0 {
                return controls::def(ctx, hwnd, msg, w, l, wide);
            }
            let delta = (w >> 16) as i16;
            if delta > 0 {
                return proc(ctx, hwnd, WM_KEYDOWN, VK_UP, 0, wide);
            }
            if delta < 0 {
                return proc(ctx, hwnd, WM_KEYDOWN, VK_DOWN, 0, wide);
            }
            1
        }
        0x19 | 0x132..=0x138 => {
            // WM_CTLCOLOR*: the owner's.
            if c.owner != 0 {
                return send(ctx, c.owner, msg, w, l);
            }
            controls::def(ctx, hwnd, msg, w, l, wide)
        }
        0x143 => add_string(ctx, hwnd, LB_ADDSTRING, 0, l, wide), // CB_ADDSTRING
        0x14a => add_string(ctx, hwnd, LB_INSERTSTRING, w, l, wide), // CB_INSERTSTRING
        0x144 => send_as(ctx, c.list, LB_DELETESTRING, w, 0, wide), // CB_DELETESTRING
        0x14d => {
            // CB_SELECTSTRING
            let index = send_as(ctx, c.list, LB_SELECTSTRING, w, l, wide) as i32;
            if index >= 0 {
                if c.state & CBF_EDIT != 0 {
                    update_edit(ctx, hwnd, index);
                } else {
                    invalidate(ctx, hwnd);
                }
            }
            index as u32
        }
        0x14c => send_as(ctx, c.list, LB_FINDSTRING, w, l, wide), // CB_FINDSTRING
        0x158 => send_as(ctx, c.list, LB_FINDSTRINGEXACT, w, l, wide), // CB_FINDSTRINGEXACT
        0x153 => set_item_height(ctx, hwnd, w as i32, l as i32),  // CB_SETITEMHEIGHT
        0x154 => {
            // CB_GETITEMHEIGHT
            if (w as i32) >= 0 {
                return send(ctx, c.list, LB_GETITEMHEIGHT, w, 0);
            }
            text_area_height(ctx, hwnd, false) as u32
        }
        0x14b => {
            // CB_RESETCONTENT
            send(ctx, c.list, LB_RESETCONTENT, 0, 0);
            if c.state & CBF_EDIT != 0 && c.has_strings() {
                send_text_w(ctx, c.edit, WM_SETTEXT, 0, &[]);
            } else {
                invalidate(ctx, hwnd);
            }
            1
        }
        0x161 => send(ctx, c.list, LB_INITSTORAGE, w, l), // CB_INITSTORAGE
        0x15d => send(ctx, c.list, LB_GETHORIZONTALEXTENT, 0, 0), // CB_GETHORIZONTALEXTENT
        0x15e => send(ctx, c.list, LB_SETHORIZONTALEXTENT, w, 0), // CB_SETHORIZONTALEXTENT
        0x15b => send(ctx, c.list, LB_GETTOPINDEX, 0, 0), // CB_GETTOPINDEX
        0x15a => send(ctx, c.list, LB_GETLOCALE, 0, 0),   // CB_GETLOCALE
        0x159 => send(ctx, c.list, LB_SETLOCALE, w, 0),   // CB_SETLOCALE
        0x160 | 0x15f => {
            // CB_SETDROPPEDWIDTH, CB_GETDROPPEDWIDTH
            if msg == 0x160 {
                if c.kind() == CBS_SIMPLE || (w as i32) >= 32768 {
                    return CB_ERR;
                }
                let dw = c.dropped_rect[2].wrapping_sub(c.dropped_rect[0]);
                if (w as i32) >= dw {
                    with(hwnd, |c| c.dropped_width = w as i32);
                } else if w != 0 {
                    with(hwnd, |c| c.dropped_width = 0);
                }
                calc_placement(ctx, hwnd);
            }
            let Some(c) = get(hwnd) else { return CB_ERR };
            if c.dropped_width != 0 {
                return c.dropped_width as u32;
            }
            c.dropped_rect[2].wrapping_sub(c.dropped_rect[0]) as u32
        }
        0x152 => {
            // CB_GETDROPPEDCONTROLRECT: the combo's top left, the list's width. Its height
            // is the combo's and the list's together for a drop-down combo, as Windows
            // (combo.c test_changesize's todo_wine: a combo sized 2 pixels taller than its
            // text area has a dropped rect its window's height + 2); Wine's is the list's.
            if l != 0 {
                let r = controls::window_rect(ctx, hwnd);
                let d = c.dropped_rect;
                let top = if c.kind() == CBS_SIMPLE { r[1] } else { r[3] };
                let out = [
                    r[0],
                    r[1],
                    r[0].wrapping_add(d[2].wrapping_sub(d[0])),
                    top.wrapping_add(d[3].wrapping_sub(d[1])),
                ];
                let b: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
                if !crate::guest::write_user(&mut ctx.memory, l, &b) {
                    crate::guest::bad_pointer("CB_GETDROPPEDCONTROLRECT", l);
                }
            }
            CB_OKAY
        }
        0x157 => (c.state & CBF_DROPPED != 0) as u32, // CB_GETDROPPEDSTATE
        0x145 => send_as(ctx, c.list, LB_DIR, w, l, wide), // CB_DIR
        0x14f => {
            // CB_SHOWDROPDOWN
            if c.kind() != CBS_SIMPLE {
                if w != 0 {
                    if c.state & CBF_DROPPED == 0 {
                        drop_down(ctx, hwnd);
                    }
                } else if c.state & CBF_DROPPED != 0 {
                    roll_up(ctx, hwnd, false, true);
                }
            }
            1
        }
        0x146 => send(ctx, c.list, LB_GETCOUNT, 0, 0), // CB_GETCOUNT
        0x147 => send(ctx, c.list, LB_GETCURSEL, 0, 0), // CB_GETCURSEL
        0x14e => {
            // CB_SETCURSEL: no LBN_SELCHANGE, the text field updated here.
            let r = send(ctx, c.list, LB_SETCURSEL, w, 0);
            if (r as i32) >= 0 {
                send(ctx, c.list, LB_SETTOPINDEX, w, 0);
            }
            paint_text(ctx, hwnd, None);
            clear_flags(hwnd, CBF_SELCHANGE);
            r
        }
        0x148 => send_as(ctx, c.list, LB_GETTEXT, w, l, wide), // CB_GETLBTEXT
        0x149 => send_as(ctx, c.list, LB_GETTEXTLEN, w, 0, wide), // CB_GETLBTEXTLEN
        0x150 => send(ctx, c.list, LB_GETITEMDATA, w, 0),      // CB_GETITEMDATA
        0x151 => send(ctx, c.list, LB_SETITEMDATA, w, l),      // CB_SETITEMDATA
        0x140 => {
            // CB_GETEDITSEL
            if c.state & CBF_EDIT != 0 {
                return send(ctx, c.edit, EM_GETSEL, w, l);
            }
            CB_ERR
        }
        0x142 => {
            // CB_SETEDITSEL
            if c.state & CBF_EDIT != 0 {
                let a = (l & 0xffff) as i16 as i32 as u32;
                let b = (l >> 16) as i16 as i32 as u32;
                return send(ctx, c.edit, EM_SETSEL, a, b);
            }
            CB_ERR
        }
        0x155 => {
            // CB_SETEXTENDEDUI
            if c.kind() == CBS_SIMPLE {
                return CB_ERR;
            }
            if w != 0 {
                set_flags(hwnd, CBF_EUI);
            } else {
                clear_flags(hwnd, CBF_EUI);
            }
            CB_OKAY
        }
        0x156 => (c.state & CBF_EUI != 0) as u32, // CB_GETEXTENDEDUI
        0x164 => fill_info(ctx, hwnd, l) as u32,  // CB_GETCOMBOBOXINFO
        0x141 => {
            // CB_LIMITTEXT
            if c.state & CBF_EDIT != 0 {
                return send(ctx, c.edit, EM_LIMITTEXT, w, l);
            }
            1
        }
        _ => controls::def(ctx, hwnd, msg, w, l, wide),
    }
}

// ---- The hooks listbox.rs and edit.rs use for a combo's parts. ----

/// Whether `hwnd` is a combo (has combo state).
pub(crate) fn is_combo(hwnd: u32) -> bool {
    hwnd != 0 && with(hwnd, |_| ()).is_some()
}

/// The fixed owner-draw item height a drop-down combo measured for its list (Wine:
/// fixedOwnerDrawHeight), when the combo is a drop-down one.
pub(crate) fn fixed_height(combo: u32) -> Option<i32> {
    with(combo, |c| {
        (c.style & CBS_DROPDOWN != 0).then_some(c.fixed_owner_draw_height)
    })
    .flatten()
}

/// (Is a drop-down kind, CBF_EUI, CBF_DROPPED, the edit part, dropped index).
pub(crate) fn list_view(combo: u32) -> Option<(bool, bool, bool, u32, i32)> {
    with(combo, |c| {
        (
            c.kind() != CBS_SIMPLE,
            c.state & CBF_EUI != 0,
            c.state & CBF_DROPPED != 0,
            c.edit,
            c.dropped_index,
        )
    })
}

pub(crate) fn set_dropped_index(combo: u32, i: i32) {
    with(combo, |c| c.dropped_index = i);
}

/// The list moves its selection by keyboard while shown: the combo doesn't roll it up.
pub(crate) fn set_norollup(combo: u32) {
    set_flags(combo, CBF_NOROLLUP);
}

/// The list part was destroyed.
pub(crate) fn list_gone(combo: u32, list: u32) {
    with(combo, |c| {
        if c.list == list && c.kind() != CBS_SIMPLE {
            c.list = 0;
        }
    });
}

/// The edit part's keys for the combo (F4, Up, Down, Page Up/Down, Alt+arrows): true when
/// the combo took the key. Wine: EDIT_CheckCombo.
pub(crate) fn edit_key(ctx: &mut Context, edit: u32, msg: u32, key: u32) -> bool {
    let (_, combo, _) = controls::window_info(edit);
    let Some(list) = with(combo, |c| c.list).filter(|&l| l != 0) else {
        return false;
    };
    let mut dropped = true;
    let mut eui = 0;
    if key == VK_UP || key == VK_DOWN {
        if send(ctx, combo, 0x156, 0, 0) != 0 {
            eui = 1;
        }
        if msg == WM_KEYDOWN || eui != 0 {
            dropped = send(ctx, combo, 0x157, 0, 0) != 0;
        }
    }
    let mut key = key;
    match msg {
        WM_KEYDOWN => {
            if !dropped && eui != 0 && (key == VK_UP || key == VK_DOWN) {
                send(ctx, combo, 0x155, 0, 0);
                key = VK_F4;
                eui = 2;
            }
            send(ctx, list, WM_KEYDOWN, key, 0);
        }
        WM_SYSKEYDOWN => {
            if eui != 0 {
                send(ctx, combo, 0x14f, (!dropped) as u32, 0);
            } else {
                send(ctx, list, WM_KEYDOWN, VK_F4, 0);
            }
        }
        _ => {}
    }
    if eui == 2 {
        send(ctx, combo, 0x155, 1, 0);
    }
    let _ = (VK_PRIOR, VK_NEXT);
    true
}

/// A u32 of guest user memory, None when unreadable.
fn read_u32(mem: &runtime::Memory, at: u32) -> Option<u32> {
    crate::guest::user_bytes(mem, at, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}
