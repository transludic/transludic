// SPDX-License-Identifier: LGPL-2.1-or-later
//! The ListBox control (user32's builtin "ListBox" class): LB_* messages, single, multiple
//! and extended selection, owner-draw (WM_MEASUREITEM, WM_DRAWITEM, WM_DELETEITEM,
//! WM_COMPAREITEM), LBN_* notifications, painting through GDI, mouse and keyboard selection.
//!
//! Ported from Wine's dlls/user32/listbox.c (the selection, caret and anchor rules, the
//! creation style fix-ups, LB_ITEMFROMPOINT's hit test), and kept here so it can be replaced
//! as a unit. Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/user32/listbox.c LISTBOX_Create LISTBOX_SetSelection LISTBOX_SelectItemRange LISTBOX_MoveCaret LISTBOX_HandleLButtonDown LISTBOX_HandleKeyDown LISTBOX_WindowProc (LGPL-2.1-or-later)

use super::combo;
use super::controls::{self, client, send_struct};
use crate::user32::HWND;
use runtime::Context;
use std::collections::HashMap;

const LB_OKAY: u32 = 0;
const LB_ERR: u32 = u32::MAX;
const LB_ERRSPACE: u32 = 0xffff_fffe;

const LBS_NOTIFY: u32 = 0x1;
const LBS_SORT: u32 = 0x2;
const LBS_NOREDRAW: u32 = 0x4;
const LBS_MULTIPLESEL: u32 = 0x8;
const LBS_OWNERDRAWFIXED: u32 = 0x10;
const LBS_OWNERDRAWVARIABLE: u32 = 0x20;
const LBS_HASSTRINGS: u32 = 0x40;
const LBS_MULTICOLUMN: u32 = 0x200;
const LBS_WANTKEYBOARDINPUT: u32 = 0x400;
const LBS_EXTENDEDSEL: u32 = 0x800;
const LBS_NODATA: u32 = 0x2000;
const LBS_NOSEL: u32 = 0x4000;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;

const LBN_SELCHANGE: u32 = 1;
const LBN_DBLCLK: u32 = 2;
const LBN_SELCANCEL: u32 = 3;
const LBN_SETFOCUS: u32 = 4;
const LBN_KILLFOCUS: u32 = 5;

const ODT_LISTBOX: u32 = 2;
const ODA_DRAWENTIRE: u32 = 1;
const ODS_SELECTED: u32 = 1;
const ODS_FOCUS: u32 = 0x10;

const WM_MEASUREITEM: u32 = 0x2c;
const WM_DRAWITEM: u32 = 0x2b;
const WM_DELETEITEM: u32 = 0x2d;
const WM_COMPAREITEM: u32 = 0x39;
const WM_VKEYTOITEM: u32 = 0x2e;
const WM_CHARTOITEM: u32 = 0x2f;
const WM_CTLCOLORLISTBOX: u32 = 0x134;

#[derive(Clone, Default)]
struct Item {
    text: Vec<u16>,
    data: u32,
    selected: bool,
    /// LBS_OWNERDRAWVARIABLE's own height.
    height: i32,
}

/// One listbox's state (Wine keeps the same fields in its LB_DESCR).
#[derive(Default)]
struct Lb {
    /// The style as the control uses it: WM_CREATE's fix-ups applied (LBS_EXTENDEDSEL implies
    /// LBS_MULTIPLESEL; FIXED wins over VARIABLE; LBS_NODATA only with a plain FIXED list).
    style: u32,
    items: Vec<Item>,
    top: i32,
    selected: i32,
    focus: i32,
    anchor: i32,
    item_height: i32,
    column_width: i32,
    horz_extent: i32,
    font: u32,
    locale: u32,
    in_focus: bool,
    captured: bool,
    caret_on: bool,
    redraw: bool,
    /// Wine: LBS_DISPLAYCHANGED — display changed while WM_SETREDRAW(FALSE) was active.
    dirty: bool,
    tabs: Vec<i32>,
    /// LB_INITSTORAGE's reserved item count (Wine: items_size, LB_ARRAY_GRANULARITY steps).
    reserved: i32,
    /// The combo this list is the part of (Wine: lphc), 0 for a plain list: the list's
    /// owner, whose drop-down its keys and clicks drive.
    combo: u32,
}

static LISTBOXES: std::sync::Mutex<Option<HashMap<u32, Lb>>> = std::sync::Mutex::new(None);

fn with<R>(hwnd: u32, f: impl FnOnce(&mut Lb) -> R) -> Option<R> {
    let mut guard = LISTBOXES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_mut().and_then(|m| m.get_mut(&hwnd).map(f))
}

impl Lb {
    fn count(&self) -> i32 {
        i32::try_from(self.items.len()).unwrap_or(i32::MAX)
    }
    fn ownerdraw(&self) -> bool {
        self.style & (LBS_OWNERDRAWFIXED | LBS_OWNERDRAWVARIABLE) != 0
    }
    fn has_strings(&self) -> bool {
        !self.ownerdraw() || self.style & LBS_HASSTRINGS != 0
    }
    fn variable(&self) -> bool {
        self.style & LBS_OWNERDRAWVARIABLE != 0
    }
    /// Wine: IS_MULTISELECT.
    fn multi(&self) -> bool {
        self.style & (LBS_MULTIPLESEL | LBS_EXTENDEDSEL) != 0 && self.style & LBS_NOSEL == 0
    }
    fn valid(&self, i: i32) -> bool {
        i >= 0 && i < self.count()
    }
    fn item(&self, i: i32) -> Option<&Item> {
        usize::try_from(i).ok().and_then(|i| self.items.get(i))
    }
    fn item_mut(&mut self, i: i32) -> Option<&mut Item> {
        usize::try_from(i).ok().and_then(|i| self.items.get_mut(i))
    }
    fn height_of(&self, i: i32) -> i32 {
        if self.variable() {
            self.item(i).map_or(self.item_height, |it| it.height)
        } else {
            self.item_height
        }
    }
    fn is_selected(&self, i: i32) -> bool {
        if self.style & LBS_MULTIPLESEL != 0 {
            self.item(i).is_some_and(|it| it.selected)
        } else {
            self.valid(i) && i == self.selected
        }
    }

    /// Items that fit in the client height from the top item (at least 1).
    fn page_size(&self, hwnd: u32) -> i32 {
        let (_, h) = client(hwnd);
        if self.variable() {
            let mut y = 0i32;
            let mut n = 0i32;
            let mut i = self.top;
            while i < self.count() {
                y = y.saturating_add(self.height_of(i));
                if y > h {
                    break;
                }
                n = n.saturating_add(1);
                i = i.saturating_add(1);
            }
            n.max(1)
        } else {
            h.checked_div(self.item_height.max(1)).unwrap_or(1).max(1)
        }
    }

    /// Items per column and visible columns (LBS_MULTICOLUMN).
    fn columns(&self, hwnd: u32) -> (i32, i32) {
        let (w, h) = client(hwnd);
        let per = h.checked_div(self.item_height.max(1)).unwrap_or(1).max(1);
        (
            per,
            w.checked_div(self.column_width.max(1)).unwrap_or(1).max(1),
        )
    }

    /// The item's rectangle in client coordinates. Wine: LISTBOX_GetItemRect.
    fn rect(&self, hwnd: u32, i: i32) -> [i32; 4] {
        let (w, _) = client(hwnd);
        if self.style & LBS_MULTICOLUMN != 0 {
            let (per, _) = self.columns(hwnd);
            let col = i.div_euclid(per).wrapping_sub(self.top.div_euclid(per));
            let row = i.rem_euclid(per);
            let left = col.wrapping_mul(self.column_width);
            let top = row.wrapping_mul(self.item_height);
            return [
                left,
                top,
                left.wrapping_add(self.column_width),
                top.wrapping_add(self.item_height),
            ];
        }
        let right = w.max(self.horz_extent);
        let top = if self.variable() {
            if i >= self.top {
                (self.top..i)
                    .map(|k| self.height_of(k))
                    .fold(0i32, |a, b| a.wrapping_add(b))
            } else {
                (i..self.top)
                    .map(|k| self.height_of(k))
                    .fold(0i32, |a, b| a.wrapping_add(b))
                    .wrapping_neg()
            }
        } else {
            i.wrapping_sub(self.top).wrapping_mul(self.item_height)
        };
        [0, top, right, top.wrapping_add(self.height_of(i))]
    }

    /// The item at client (x, y), or -1 past the last one. Wine: LISTBOX_GetItemFromPoint.
    fn item_at(&self, hwnd: u32, x: i32, y: i32) -> i32 {
        if self.style & LBS_MULTICOLUMN != 0 {
            let (per, _) = self.columns(hwnd);
            let col = x.div_euclid(self.column_width.max(1));
            let row = y
                .div_euclid(self.item_height.max(1))
                .max(0)
                .min(per.saturating_sub(1).max(0));
            let i = self
                .top
                .div_euclid(per)
                .wrapping_mul(per)
                .wrapping_add(col.wrapping_mul(per))
                .wrapping_add(row);
            return if self.valid(i) { i } else { -1 };
        }
        let mut i = self.top;
        if y < 0 {
            let mut yy = y;
            while i > 0 && yy < 0 {
                i = i.saturating_sub(1);
                yy = yy.saturating_add(self.height_of(i));
            }
            return i;
        }
        let mut top = 0i32;
        while i < self.count() {
            let h = self.height_of(i);
            if y < top.saturating_add(h) {
                return i;
            }
            top = top.saturating_add(h);
            i = i.saturating_add(1);
        }
        -1
    }

    /// The highest top item that still fills the page. Wine: LISTBOX_SetTopItem's clamp.
    fn max_top(&self, hwnd: u32) -> i32 {
        if self.style & LBS_MULTICOLUMN != 0 {
            let (per, cols) = self.columns(hwnd);
            let total_cols = self
                .count()
                .saturating_add(per)
                .saturating_sub(1)
                .div_euclid(per);
            return total_cols.saturating_sub(cols).max(0).saturating_mul(per);
        }
        if self.variable() {
            let (_, h) = client(hwnd);
            let mut i = self.count().saturating_sub(1);
            let mut y = 0i32;
            while i >= 0 {
                y = y.saturating_add(self.height_of(i));
                if y > h {
                    break;
                }
                i = i.saturating_sub(1);
            }
            return i
                .saturating_add(1)
                .max(0)
                .min(self.count().max(1).saturating_sub(1).max(0));
        }
        self.count().saturating_sub(self.page_size(hwnd)).max(0)
    }

    /// Sync the window's scroll bars with the list's count, page size and top index.
    /// For `LBS_MULTICOLUMN`, update `SB_HORZ` in columns and reset `SB_VERT` to 0..0.
    // Wine: dlls/user32/listbox.c LISTBOX_UpdateScroll
    fn update_vscroll(&self, hwnd: u32) {
        const WS_HSCROLL: u32 = 0x0010_0000;
        const WS_VSCROLL: u32 = 0x0020_0000;
        const SB_HORZ: i32 = 0;
        const SB_VERT: i32 = 1;
        if !self.redraw {
            return;
        }
        if self.style & LBS_MULTICOLUMN != 0 {
            let (per, cols) = self.columns(hwnd);
            if self.style & WS_HSCROLL != 0 {
                let max = self
                    .count()
                    .saturating_sub(1)
                    .max(0)
                    .checked_div(per)
                    .unwrap_or(0);
                let pos = self.top.max(0).checked_div(per).unwrap_or(0);
                super::mfc::update_scroll_bar(hwnd, SB_HORZ, 0, max, cols.max(1) as u32, pos);
            }
            if self.style & WS_VSCROLL != 0 {
                super::mfc::update_scroll_bar(hwnd, SB_VERT, 0, 0, 0, 0);
            }
            return;
        }
        if self.style & WS_VSCROLL == 0 {
            return;
        }
        let max = self.count().saturating_sub(1).max(0);
        let page = self.page_size(hwnd).max(0) as u32;
        super::mfc::update_scroll_bar(hwnd, SB_VERT, 0, max, page, self.top);
    }

    fn set_top(&mut self, hwnd: u32, i: i32) {
        let mut i = i.min(self.max_top(hwnd)).max(0);
        if self.style & LBS_MULTICOLUMN != 0 {
            let (per, _) = self.columns(hwnd);
            i = i.saturating_sub(i.rem_euclid(per));
        }
        self.top = i;
        self.update_vscroll(hwnd);
    }

    /// Scroll so item `i` is visible. Wine: LISTBOX_MakeItemVisible.
    fn make_visible(&mut self, hwnd: u32, i: i32) {
        if !self.valid(i) {
            return;
        }
        if i < self.top {
            self.set_top(hwnd, i);
        } else if self.style & LBS_MULTICOLUMN == 0 {
            let page = self.page_size(hwnd);
            if i >= self.top.saturating_add(page) {
                self.set_top(hwnd, i.saturating_sub(page).saturating_add(1));
            }
        } else {
            let (per, cols) = self.columns(hwnd);
            if i >= self.top.saturating_add(per.saturating_mul(cols)) {
                self.set_top(
                    hwnd,
                    i.div_euclid(per)
                        .saturating_sub(cols)
                        .saturating_add(1)
                        .saturating_mul(per),
                );
            }
        }
    }

    /// Select or deselect items first..=last (-1: to the end); multiple-selection lists only.
    /// Wine: LISTBOX_SelectItemRange.
    fn select_range(&mut self, first: i32, last: i32, on: bool) -> u32 {
        if self.style & LBS_NOSEL != 0 || self.style & LBS_MULTIPLESEL == 0 {
            return LB_ERR;
        }
        if self.items.is_empty() {
            return LB_OKAY;
        }
        let last = if last == -1 || last >= self.count() {
            self.count().saturating_sub(1)
        } else {
            last
        };
        let first = first.max(0);
        for i in first..=last {
            if let Some(it) = self.item_mut(i) {
                it.selected = on;
            }
        }
        LB_OKAY
    }

    /// Wine: LISTBOX_SetSelection. Some(changed single selection) for the notification.
    fn set_selection(&mut self, i: i32, on: bool) -> (u32, bool) {
        if self.style & LBS_NOSEL != 0 {
            self.selected = i;
            return (LB_ERR, false);
        }
        if i < -1 || i >= self.count() {
            return (LB_ERR, false);
        }
        if self.style & LBS_MULTIPLESEL != 0 {
            let r = if i == -1 {
                self.select_range(0, -1, on)
            } else {
                self.select_range(i, i, on)
            };
            return (r, true);
        }
        if i == self.selected {
            return (LB_OKAY, false);
        }
        self.selected = i;
        (LB_OKAY, true)
    }

    /// Move the caret to `i`, selecting as the style does. Wine: LISTBOX_MoveCaret.
    fn move_caret(&mut self, hwnd: u32, i: i32) {
        if !self.valid(i) {
            return;
        }
        if self.style & LBS_EXTENDEDSEL != 0 {
            if self.anchor != -1 {
                let (first, last) = (i.min(self.anchor), i.max(self.anchor));
                if first > 0 {
                    self.select_range(0, first.saturating_sub(1), false);
                }
                self.select_range(last.saturating_add(1), -1, false);
                self.select_range(first, last, true);
            }
        } else if self.style & LBS_MULTIPLESEL == 0 {
            self.set_selection(i, true);
        }
        self.focus = i;
        self.make_visible(hwnd, i);
    }

    /// The insertion point for `text` (or `data`) in a sorted list.
    fn sorted_pos(&self, ctx: &mut Context, hwnd: u32, text: &[u16], data: u32) -> i32 {
        let mut lo = 0;
        let mut hi = self.count();
        while lo < hi {
            let mid = lo.wrapping_add(hi.wrapping_sub(lo).wrapping_shr(1));
            let Some(it) = self.item(mid) else { break };
            let less = if self.has_strings() {
                // Windows ranks "[dir]" and "[-d-]" entries after plain strings (Wine's
                // test_LB_FINDSTRING, todo_wine there: Wine sorts by CompareString alone).
                match rank(&it.text)
                    .cmp(&rank(text))
                    .then_with(|| cmp_nocase(self.locale, &it.text, text))
                {
                    // (Wine: LISTBOX_FindStringPos: an equal item's index)
                    std::cmp::Ordering::Equal => return mid,
                    o => o == std::cmp::Ordering::Greater,
                }
            } else {
                // Wine: LISTBOX_FindStringPos's WM_COMPAREITEM to the owner.
                let (parent, id) = owner_id(hwnd);
                let (r, _) = send_struct(
                    ctx,
                    parent,
                    WM_COMPAREITEM,
                    id,
                    [
                        ODT_LISTBOX,
                        id,
                        hwnd,
                        mid as u32,
                        it.data,
                        u32::MAX,
                        data,
                        self.locale,
                    ],
                );
                (r as i32) > 0
            };
            if less {
                hi = mid;
            } else {
                lo = mid.saturating_add(1);
            }
        }
        lo
    }

    /// Where LB_DIR puts `name` in a sorted list: files, then "[dir]"s, then "[-d-]" drives,
    /// each by name; the end of an unsorted one. Wine: LISTBOX_FindFileStrPos.
    fn file_pos(&self, name: &[u16]) -> usize {
        if !self.has_strings() || self.style & LBS_SORT == 0 {
            return self.items.len();
        }
        let (r, loc) = (rank(name), self.locale);
        self.items
            .iter()
            .position(|it| {
                let ri = rank(&it.text);
                ri > r || (ri == r && cmp_nocase(loc, &it.text, name).is_gt())
            })
            .unwrap_or(self.items.len())
    }

    /// Wine: LISTBOX_FindString. A prefix search also matches past a leading "[" or "[-"
    /// (LB_DIR's directory and drive entries); LBS_NODATA lists and empty strings find nothing.
    fn find(&self, start: i32, text: &[u16], data: u32, exact: bool) -> u32 {
        const ERROR_INVALID_PARAMETER: u32 = 87;
        if self.style & LBS_NODATA != 0 {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return LB_ERR;
        }
        let n = self.count();
        if self.has_strings() && text.is_empty() {
            return LB_ERR;
        }
        let mut index = start.saturating_add(1);
        if index >= n || index < 0 {
            index = 0;
        }
        let loc = self.locale;
        let prefix = |item: &[u16]| {
            let p = item.get(..text.len()).unwrap_or(item);
            cmp_nocase(loc, text, p).is_eq()
        };
        for _ in 0..n {
            if let Some(it) = self.item(index) {
                let hit = if self.has_strings() {
                    let t = it.text.as_slice();
                    if exact {
                        cmp_nocase(loc, text, t).is_eq()
                    } else {
                        prefix(t)
                            || (t.first() == Some(&u16::from(b'['))
                                && (prefix(t.get(1..).unwrap_or(&[]))
                                    || (t.get(1) == Some(&u16::from(b'-'))
                                        && prefix(t.get(2..).unwrap_or(&[])))))
                    }
                } else {
                    it.data == data
                };
                if hit {
                    return index as u32;
                }
            }
            index = index.saturating_add(1);
            if index >= n {
                index = 0;
            }
        }
        LB_ERR
    }
}

/// LB_DIR: the files matching `spec` (lower case, short names), "[dir]" entries with
/// DDL_DIRECTORY, "[-c-]" with DDL_DRIVES; the index of the last one added, LB_ERR for none.
/// Wine: LISTBOX_Directory and LISTBOX_FindFileStrPos. (Files are
/// FILE_ATTRIBUTE_ARCHIVE, as FindFirstFile reports them; the one drive is C:.)
fn directory(hwnd: u32, attrib: u32, spec: &str) -> u32 {
    const DDL_DIRECTORY: u32 = 0x10;
    const DDL_DRIVES: u32 = 0x4000;
    const DDL_EXCLUSIVE: u32 = 0x8000;
    const ATTRIBS: u32 = 0x1 | 0x2 | 0x4 | 0x20;
    // (FindFirstFile reports every file as FILE_ATTRIBUTE_ARCHIVE here: kernel32 file.rs.)
    const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
    let mut names: Vec<Vec<u16>> = Vec::new();
    if attrib != DDL_DRIVES | DDL_EXCLUSIVE {
        for e in crate::kernel32::find_entries(spec) {
            let name = e.name.to_lowercase();
            if e.is_dir {
                if attrib & DDL_DIRECTORY == 0 || e.name == "." {
                    continue;
                }
                names.push(format!("[{name}]").encode_utf16().collect());
            } else {
                if attrib & DDL_EXCLUSIVE != 0 && attrib & ATTRIBS != FILE_ATTRIBUTE_ARCHIVE {
                    continue;
                }
                names.push(name.encode_utf16().collect());
            }
        }
    }
    with(hwnd, |lb| {
        let mut maxinsert: i64 = -1;
        for name in names {
            let pos = lb.file_pos(&name);
            let height = lb.item_height;
            lb.items.insert(
                pos,
                Item {
                    text: name,
                    height,
                    ..Default::default()
                },
            );
            let pos = pos as i64;
            if pos <= maxinsert {
                maxinsert = maxinsert.saturating_add(1);
            } else {
                maxinsert = pos;
            }
        }
        let mut ret = maxinsert as i32 as u32;
        if attrib & DDL_DRIVES != 0 {
            let height = lb.item_height;
            lb.items.push(Item {
                text: "[-c-]".encode_utf16().collect(),
                height,
                ..Default::default()
            });
            ret = (lb.count() as u32).wrapping_sub(1);
        }
        ret
    })
    .unwrap_or(LB_ERR)
}

/// A sorted list's group: plain strings, then "[dir]"s, then "[-d-]" drives.
fn rank(t: &[u16]) -> u8 {
    match (t.first(), t.get(1)) {
        (Some(&0x5b), Some(&0x2d)) => 2,
        (Some(&0x5b), _) => 1,
        _ => 0,
    }
}

/// CompareStringW(locale, NORM_IGNORECASE). Wine: LISTBOX_lstrcmpiW.
fn cmp_nocase(locale: u32, a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    crate::kernel32::compare_nocase(locale, a, b).cmp(&0)
}

fn create(ctx: &mut Context, hwnd: u32) {
    let (style, parent, id) = controls::window_info(hwnd);
    let mut style = style;
    // Wine: LISTBOX_Create's style fix-ups.
    if style & LBS_EXTENDEDSEL != 0 {
        style |= LBS_MULTIPLESEL;
    }
    if style & LBS_MULTICOLUMN != 0 {
        style &= !LBS_OWNERDRAWVARIABLE;
    }
    if style & LBS_OWNERDRAWVARIABLE != 0 {
        style |= LBS_NOINTEGRALHEIGHT;
    }
    if style & (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_SORT) != LBS_OWNERDRAWFIXED {
        style &= !LBS_NODATA;
    }
    if style & LBS_OWNERDRAWFIXED != 0 {
        style &= !LBS_OWNERDRAWVARIABLE;
    }
    if style & LBS_NOINTEGRALHEIGHT == 0 {
        crate::faked::faked!(
            "user32",
            "ListBox: the control isn't shrunk to a whole number of items (LBS_NOINTEGRALHEIGHT is assumed)"
        );
    }
    let mut lb = Lb {
        style,
        selected: -1,
        anchor: -1,
        column_width: 150,
        caret_on: style & LBS_NOSEL == 0,
        redraw: style & LBS_NOREDRAW == 0,
        locale: 0x409,
        ..Default::default()
    };
    // A ComboLBox made by a combo (Wine: LISTBOX_Create with lphc): owned by the combo, the
    // caret off until it drops down, a drop-down's fixed owner-draw height the combo's.
    if style & combo::LBS_COMBOBOX != 0 && combo::is_combo(parent) {
        lb.combo = parent;
        lb.caret_on = false;
    }
    lb.item_height = controls::font_height(ctx, hwnd, 0).max(1);
    let combo_fixed = if style & LBS_OWNERDRAWFIXED != 0 && lb.combo != 0 {
        combo::fixed_height(lb.combo)
    } else {
        None
    };
    if let Some(h) = combo_fixed {
        lb.item_height = h.max(1);
    } else if style & LBS_OWNERDRAWFIXED != 0 && parent != 0 {
        // Wine: LISTBOX_Create's WM_MEASUREITEM for a fixed owner-draw list.
        let (_, mis) = send_struct(
            ctx,
            parent,
            WM_MEASUREITEM,
            id,
            [ODT_LISTBOX, id, 0, 0, lb.item_height as u32, 0],
        );
        lb.item_height = (mis[4] as i32).max(1);
    }
    LISTBOXES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(hwnd, lb);
}

/// Add an item at `at` (-1: the end; None: sorted), sending WM_MEASUREITEM for a variable
/// owner-draw list. Wine: LISTBOX_InsertItem.
fn insert(ctx: &mut Context, hwnd: u32, at: Option<i32>, l: u32, wide: bool) -> u32 {
    let Some((has_strings, nodata, sorted)) = with(hwnd, |lb| {
        (
            lb.has_strings(),
            lb.style & LBS_NODATA != 0,
            lb.style & LBS_SORT != 0,
        )
    }) else {
        return LB_ERR;
    };
    let (text, data) = if has_strings && !nodata {
        (controls::read_text(ctx, l, wide).unwrap_or_default(), 0)
    } else {
        (Vec::new(), if nodata { 0 } else { l })
    };
    let pos = match at {
        Some(-1) => None,
        Some(i) => Some(i),
        None if sorted => {
            let Some(lb) = LISTBOXES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
                .and_then(|m| m.remove(&hwnd))
            else {
                return LB_ERR;
            };
            let p = lb.sorted_pos(ctx, hwnd, &text, data);
            LISTBOXES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .insert(hwnd, lb);
            Some(p)
        }
        None => None,
    };
    let Some((index, variable, item_height)) = with(hwnd, |lb| {
        let n = lb.count();
        let index = pos.unwrap_or(n);
        if index < 0 || index > n {
            return None;
        }
        let item = Item {
            text: text.clone(),
            data,
            selected: false,
            height: lb.item_height,
        };
        lb.items.insert(index as usize, item);
        // The selection, caret and anchor follow their items.
        if lb.style & LBS_MULTIPLESEL == 0 && lb.selected >= index {
            lb.selected = lb.selected.saturating_add(1);
        }
        if lb.anchor >= index && lb.anchor != -1 {
            lb.anchor = lb.anchor.saturating_add(1);
        }
        if lb.focus >= index && lb.count() > 1 {
            lb.focus = lb.focus.saturating_add(1);
        }
        lb.update_vscroll(hwnd);
        Some((index, lb.variable(), lb.item_height))
    })
    .flatten() else {
        return LB_ERR;
    };
    if variable {
        let (parent, id) = owner_id(hwnd);
        if parent != 0 {
            // MEASUREITEMSTRUCT; itemData is the string (UTF-16, on the stack) when the list
            // has strings.
            let h = measure(
                ctx,
                parent,
                id,
                index,
                item_height,
                has_strings,
                &text,
                data,
            );
            with(hwnd, |lb| {
                if let Some(it) = lb.item_mut(index) {
                    it.height = h.clamp(1, 255);
                }
            });
        }
    }
    invalidate(ctx, hwnd);
    index as u32
}

#[allow(clippy::too_many_arguments)]
fn measure(
    ctx: &mut Context,
    parent: u32,
    id: u32,
    index: i32,
    height: i32,
    has_strings: bool,
    text: &[u16],
    data: u32,
) -> i32 {
    let saved = ctx.cpu.regs.esp;
    let mut item_data = data;
    if has_strings {
        let len = (text.len() as u32).wrapping_add(1).wrapping_mul(2);
        let at = (saved.wrapping_sub(len.wrapping_add(0x40))) & !0xf;
        let mut b: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
        b.extend_from_slice(&[0, 0]);
        crate::guest::write_bytes(&mut ctx.memory, at, &b);
        ctx.cpu.regs.esp = at;
        item_data = at;
    }
    let (_, mis) = send_struct(
        ctx,
        parent,
        WM_MEASUREITEM,
        id,
        [ODT_LISTBOX, id, index as u32, 0, height as u32, item_data],
    );
    ctx.cpu.regs.esp = saved;
    mis[4] as i32
}

/// WM_DELETEITEM to the owner for an owner-draw item or one with data. Wine: LISTBOX_DeleteItem.
fn delete_item(ctx: &mut Context, hwnd: u32, i: i32) {
    let Some((send, data)) = with(hwnd, |lb| {
        let data = lb.item(i).map_or(0, |it| it.data);
        (lb.ownerdraw() || data != 0, data)
    }) else {
        return;
    };
    let (parent, id) = owner_id(hwnd);
    if send && parent != 0 {
        send_struct(
            ctx,
            parent,
            WM_DELETEITEM,
            id,
            [ODT_LISTBOX, id, i as u32, hwnd, data],
        );
    }
}

fn remove(ctx: &mut Context, hwnd: u32, i: i32) -> u32 {
    if !with(hwnd, |lb| lb.valid(i)).unwrap_or(false) {
        return LB_ERR;
    }
    delete_item(ctx, hwnd, i);
    let r = with(hwnd, |lb| {
        if !lb.valid(i) {
            return LB_ERR;
        }
        lb.items.remove(i as usize);
        let n = lb.count();
        if lb.style & LBS_MULTIPLESEL == 0 {
            if lb.selected == i {
                lb.selected = -1;
            } else if lb.selected > i {
                lb.selected = lb.selected.saturating_sub(1);
            }
        }
        if lb.focus > i || (lb.focus == i && lb.focus >= n) {
            lb.focus = lb.focus.saturating_sub(1).max(0);
        }
        if lb.anchor > i || lb.anchor >= n {
            lb.anchor = lb.anchor.saturating_sub(1);
        }
        if lb.top > i {
            lb.top = lb.top.saturating_sub(1);
        }
        lb.set_top(hwnd, lb.top);
        n as u32
    })
    .unwrap_or(LB_ERR);
    invalidate(ctx, hwnd);
    r
}

fn reset(ctx: &mut Context, hwnd: u32) {
    let n = with(hwnd, |lb| lb.count()).unwrap_or(0);
    for i in 0..n {
        delete_item(ctx, hwnd, i);
    }
    with(hwnd, |lb| {
        lb.items.clear();
        lb.top = 0;
        lb.selected = -1;
        lb.focus = 0;
        lb.anchor = -1;
        lb.update_vscroll(hwnd);
    });
    invalidate(ctx, hwnd);
}

fn invalidate(ctx: &mut Context, hwnd: u32) {
    let should_inv = with(hwnd, |lb| {
        if lb.redraw {
            true
        } else {
            lb.dirty = true;
            false
        }
    })
    .unwrap_or(false);
    if should_inv {
        super::InvalidateRect(ctx, HWND::from_raw(hwnd), crate::Ptr::new(0), true);
    }
}

/// The list's owner and id: its combo for a combo's list (Wine: descr->owner), else its
/// parent.
fn owner_id(hwnd: u32) -> (u32, u32) {
    let (_, parent, id) = controls::window_info(hwnd);
    let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
    (if combo != 0 { combo } else { parent }, id)
}

/// WM_COMMAND(MAKEWPARAM(id, code), list) to the owner (Wine: SEND_NOTIFICATION).
fn notify(ctx: &mut Context, hwnd: u32, code: u32) {
    let (owner, id) = owner_id(hwnd);
    if owner != 0 {
        const WM_COMMAND: u32 = 0x111;
        super::wnd::send_message(ctx, owner, WM_COMMAND, (id & 0xffff) | (code << 16), hwnd);
    }
}

fn notify_if(ctx: &mut Context, hwnd: u32, code: u32) {
    if with(hwnd, |lb| {
        lb.style & LBS_NOTIFY != 0 && !lb.items.is_empty()
    })
    .unwrap_or(false)
    {
        notify(ctx, hwnd, code);
    }
}

/// WM_PAINT: each visible item drawn (WM_DRAWITEM to the owner for an owner-draw list), the
/// rest filled with the background. Wine: LISTBOX_Paint.
fn paint(ctx: &mut Context, hwnd: u32) {
    let saved = ctx.cpu.regs.esp;
    let ps = (saved.wrapping_sub(0x100)) & !0xf;
    ctx.cpu.regs.esp = ps;
    let h = HWND::from_raw(hwnd);
    let dc = super::BeginPaint(ctx, h, crate::Ptr::new(ps));
    let state = with(hwnd, |lb| {
        let (w, ht) = client(hwnd);
        let mut items = Vec::new();
        if lb.redraw {
            let mut i = lb.top;
            while i < lb.count() {
                let r = lb.rect(hwnd, i);
                if r[1] >= ht || r[0] >= w {
                    break;
                }
                let st = if lb.is_selected(i) && lb.style & LBS_NOSEL == 0 {
                    ODS_SELECTED
                } else {
                    0
                } | if lb.in_focus && lb.focus == i {
                    ODS_FOCUS
                } else {
                    0
                };
                let it = lb.item(i).cloned().unwrap_or_default();
                items.push((i, r, st, it));
                i = i.saturating_add(1);
            }
        }
        (lb.redraw, lb.ownerdraw(), lb.font, items, w, ht)
    });
    if let Some((true, ownerdraw, font, items, w, ht)) = state {
        let (parent, id) = owner_id(hwnd);
        let brush = if parent != 0 {
            super::wnd::send_message(ctx, parent, WM_CTLCOLORLISTBOX, dc.to_raw(), hwnd)
        } else {
            0
        };
        let brush = if brush != 0 {
            brush
        } else {
            super::GetSysColorBrush(ctx, 5)
        };
        if font != 0 {
            crate::gdi32::SelectObject(ctx, dc, crate::gdi32::HGDIOBJ::from_raw(font));
        }
        let mut bottom = 0;
        for (i, r, st, it) in items {
            bottom = bottom.max(r[3]);
            if ownerdraw && parent != 0 {
                let d = [
                    ODT_LISTBOX,
                    id,
                    i as u32,
                    ODA_DRAWENTIRE,
                    st,
                    hwnd,
                    dc.to_raw(),
                    r[0] as u32,
                    r[1] as u32,
                    r[2] as u32,
                    r[3] as u32,
                    it.data,
                ];
                send_struct(ctx, parent, WM_DRAWITEM, id, d);
                continue;
            }
            // Only a selected item takes the highlight colours; the others keep the
            // DC's, which WM_CTLCOLORLISTBOX may have set (Wine: LISTBOX_PaintItem).
            let saved = (st & ODS_SELECTED != 0).then(|| {
                let bkc = super::GetSysColor(ctx, 13);
                let fgc = super::GetSysColor(ctx, 14);
                (
                    crate::gdi32::SetBkColor(ctx, dc, bkc),
                    crate::gdi32::SetTextColor(ctx, dc, fgc),
                )
            });
            // (One line of an item is drawn: its text capped, so the scratch space below
            // the stack pointer stays small.)
            let text = it.text.get(..it.text.len().min(0x400)).unwrap_or(&[]);
            let at = ctx.cpu.regs.esp.wrapping_sub(
                16u32
                    .wrapping_add(2u32.wrapping_mul(text.len() as u32))
                    .wrapping_add(0x20),
            ) & !0xf;
            for (k, v) in r.iter().enumerate() {
                ctx.memory_write_u32(at.wrapping_add(4u32.wrapping_mul(k as u32)), *v as u32);
            }
            let s: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, at.wrapping_add(16), &s);
            const ETO_OPAQUE: u32 = 2;
            crate::gdi32::ExtTextOutW(
                ctx,
                dc,
                r[0].wrapping_add(1),
                r[1],
                ETO_OPAQUE,
                at,
                at.wrapping_add(16),
                text.len() as u32,
                0,
            );
            if let Some((bk, fg)) = saved {
                crate::gdi32::SetBkColor(ctx, dc, bk);
                crate::gdi32::SetTextColor(ctx, dc, fg);
            }
        }
        if bottom < ht {
            let at = ctx.cpu.regs.esp.wrapping_sub(0x20) & !0xf;
            for (k, v) in [0, bottom, w, ht].iter().enumerate() {
                ctx.memory_write_u32(at.wrapping_add(4u32.wrapping_mul(k as u32)), *v as u32);
            }
            super::FillRect(ctx, dc, crate::Ptr::new(at), brush);
        }
    }
    super::EndPaint(ctx, h, crate::Ptr::new(ps));
    ctx.cpu.regs.esp = saved;
}

trait WriteU32 {
    fn memory_write_u32(&mut self, at: u32, v: u32);
}
impl WriteU32 for Context {
    fn memory_write_u32(&mut self, at: u32, v: u32) {
        crate::guest::write_bytes(&mut self.memory, at, &v.to_le_bytes());
    }
}

fn key_down(ctx: &mut Context, hwnd: u32, vk: u32) -> u32 {
    let Some((style, focus, n, force)) = with(hwnd, |lb| {
        (
            lb.style,
            lb.focus,
            lb.count(),
            !lb.multi() && lb.selected != lb.focus,
        )
    }) else {
        return 0;
    };
    // Wine's bForceSelection: a single-selection list whose focus item isn't the selected
    // one selects the focus item itself on a navigation key.
    let mut force = force;
    let mut caret = -1;
    if style & LBS_WANTKEYBOARDINPUT != 0 {
        let (parent, _) = owner_id(hwnd);
        if parent != 0 {
            let r = super::wnd::send_message(
                ctx,
                parent,
                WM_VKEYTOITEM,
                (vk & 0xffff) | ((focus as u32) << 16),
                hwnd,
            ) as i32;
            if r == -2 {
                return 0;
            }
            if r >= 0 {
                caret = r;
            }
        }
    }
    if caret == -1 {
        let page = with(hwnd, |lb| lb.page_size(hwnd)).unwrap_or(1);
        let per = with(hwnd, |lb| lb.columns(hwnd).0).unwrap_or(1);
        let multicol = style & LBS_MULTICOLUMN != 0;
        caret = match vk {
            0x25 if multicol => {
                // VK_LEFT
                force = false;
                focus.saturating_sub(per).max(0)
            }
            0x27 if multicol => {
                // VK_RIGHT
                force = false;
                focus.saturating_add(per).min(n.saturating_sub(1))
            }
            0x25 | 0x26 => focus.saturating_sub(1).max(0), // VK_LEFT, VK_UP
            0x27 | 0x28 => focus.saturating_add(1).min(n.saturating_sub(1)), // VK_RIGHT, VK_DOWN
            0x21 => focus.saturating_sub(page).saturating_add(1).max(0), // VK_PRIOR
            0x22 => focus
                .saturating_add(page)
                .saturating_sub(1)
                .min(n.saturating_sub(1)), // VK_NEXT
            0x24 => 0,                                     // VK_HOME
            0x23 => n.saturating_sub(1),                   // VK_END
            0x20 if style & LBS_MULTIPLESEL != 0 && style & LBS_EXTENDEDSEL == 0 => {
                // VK_SPACE: toggles the caret item (Wine: LISTBOX_HandleKeyDown).
                with(hwnd, |lb| {
                    let on = !lb.is_selected(focus);
                    lb.set_selection(focus, on);
                });
                notify_if(ctx, hwnd, LBN_SELCHANGE);
                invalidate(ctx, hwnd);
                return 0;
            }
            _ => {
                force = false;
                -1
            }
        };
    }
    if force {
        caret = focus;
    }
    if caret < 0 || caret >= n {
        return 0;
    }
    let shift = super::GetKeyState(ctx, 0x10) as u16 & 0x8000 != 0;
    with(hwnd, |lb| {
        if (lb.style & LBS_EXTENDEDSEL != 0 && !shift) || !lb.multi() {
            lb.anchor = caret;
        }
        lb.move_caret(hwnd, caret);
        if lb.style & LBS_MULTIPLESEL != 0 {
            lb.selected = caret;
        } else {
            lb.set_selection(caret, true);
        }
    });
    // (A combo's shown list keeps showing while the arrows move its selection.)
    let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
    if combo != 0 && style & LBS_NOTIFY != 0 && super::IsWindowVisible(ctx, HWND::from_raw(hwnd)) {
        combo::set_norollup(combo);
    }
    notify_if(ctx, hwnd, LBN_SELCHANGE);
    invalidate(ctx, hwnd);
    0
}

fn button_down(ctx: &mut Context, hwnd: u32, keys: u32, x: i32, y: i32) {
    let Some((caret_on, in_focus)) = with(hwnd, |lb| (lb.caret_on, lb.in_focus)) else {
        return;
    };
    if !caret_on && in_focus {
        return;
    }
    if !in_focus {
        // A combo's list gives the focus to the combo's edit, else the combo.
        let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
        let target = match combo::list_view(combo) {
            Some((_, _, _, edit, _)) if edit != 0 => edit,
            Some(_) => combo,
            None => hwnd,
        };
        super::SetFocus(ctx, HWND::from_raw(target));
    }
    let index = with(hwnd, |lb| lb.item_at(hwnd, x, y)).unwrap_or(-1);
    if index == -1 {
        return;
    }
    super::SetCapture(ctx, HWND::from_raw(hwnd));
    const MK_SHIFT: u32 = 4;
    const MK_CONTROL: u32 = 8;
    let notify_sel = with(hwnd, |lb| {
        lb.captured = true;
        if lb.style & (LBS_EXTENDEDSEL | LBS_MULTIPLESEL) != 0 {
            if keys & MK_SHIFT == 0 {
                lb.anchor = index;
            }
            if keys & MK_CONTROL != 0 {
                lb.focus = index;
                let on = !lb.is_selected(index);
                lb.set_selection(index, on).1
            } else {
                lb.move_caret(hwnd, index);
                let on = if lb.style & LBS_EXTENDEDSEL != 0 {
                    lb.is_selected(index)
                } else {
                    !lb.is_selected(index)
                };
                lb.set_selection(index, on).1
            }
        } else {
            lb.anchor = index;
            lb.move_caret(hwnd, index);
            lb.set_selection(index, true).1
        }
    })
    .unwrap_or(false);
    let _ = notify_sel;
    invalidate(ctx, hwnd);
}

/// A combo's list's WM_KEYDOWN: F4 (Up/Down with the extended UI) drops the combo down or
/// rolls it up. Wine: LISTBOX_WindowProc's WM_KEYDOWN.
fn combo_key(ctx: &mut Context, hwnd: u32, vk: u32) -> bool {
    let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
    let Some((drop, eui, dropped, _, _)) = combo::list_view(combo) else {
        return false;
    };
    if drop && ((!eui && vk == 0x73) || (eui && !dropped && (vk == 0x26 || vk == 0x28))) {
        combo::flip(ctx, combo, false, false);
        return true;
    }
    false
}

/// The selection back to the one the list dropped down with. Wine: LISTBOX_SetCaretIndex and
/// LISTBOX_SetSelection with lphc->droppedIndex.
fn combo_revert(hwnd: u32, combo: u32) {
    let di = combo::list_view(combo).map_or(-1, |v| v.4);
    with(hwnd, |lb| {
        lb.move_caret(hwnd, di);
        if di == -1 {
            lb.set_selection(-1, false);
        }
    });
}

/// A combo's list's WM_LBUTTONDOWN/DBLCLK: inside, as a list; outside the list, the selection
/// reverted and the list rolled up. Wine: LISTBOX_HandleLButtonDownCombo (its scroll bar
/// hand-over aside: the list has no scroll bars here).
fn combo_button(ctx: &mut Context, hwnd: u32, combo: u32, msg: u32, keys: u32, l: u32) {
    let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
    let (w, h) = client(hwnd);
    if x >= 0 && x < w && y >= 0 && y < h {
        if msg == 0x201 {
            let sel = with(
                hwnd,
                |lb| if lb.items.is_empty() { -1 } else { lb.selected },
            )
            .unwrap_or(-1);
            combo::set_dropped_index(combo, sel);
            button_down(ctx, hwnd, keys, x, y);
        } else {
            notify_if(ctx, hwnd, LBN_DBLCLK);
        }
        return;
    }
    super::ReleaseCapture(ctx);
    let wr = controls::window_rect(ctx, hwnd);
    let p = controls::map_rect(ctx, hwnd, 0, [x, y, x, y]);
    if !(p[0] >= wr[0] && p[0] < wr[2] && p[1] >= wr[1] && p[1] < wr[3]) {
        combo_revert(hwnd, combo);
        combo::flip(ctx, combo, false, false);
    } else if super::IsWindowVisible(ctx, HWND::from_raw(hwnd)) {
        super::SetCapture(ctx, HWND::from_raw(hwnd));
    }
}

pub(crate) fn proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    const WM_CREATE: u32 = 0x1;
    const WM_NCDESTROY: u32 = 0x82;
    const WM_NCCREATE: u32 = 0x81;
    // Made once: at WM_CREATE (Wine: LISTBOX_Create), or at the first later message.
    if msg != WM_NCCREATE && msg != WM_NCDESTROY && with(hwnd, |_| ()).is_none() {
        create(ctx, hwnd);
    }
    if msg == WM_CREATE {
        return 0;
    }
    let ix = w as i32;
    match msg {
        WM_NCDESTROY => {
            let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
            if combo != 0 {
                combo::list_gone(combo, hwnd);
            }
            reset(ctx, hwnd);
            if let Some(m) = LISTBOXES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
            {
                m.remove(&hwnd);
            }
            controls::def(ctx, hwnd, msg, w, l, wide)
        }
        0x180 => insert(ctx, hwnd, None, l, wide), // LB_ADDSTRING
        0x181 => insert(ctx, hwnd, Some(ix), l, wide), // LB_INSERTSTRING
        0x182 => remove(ctx, hwnd, ix),            // LB_DELETESTRING
        0x184 => {
            // LB_RESETCONTENT
            reset(ctx, hwnd);
            0
        }
        0x183 | 0x19b => {
            // LB_SELITEMRANGEEX (first, last; last < first deselects), LB_SELITEMRANGE
            let r = with(hwnd, |lb| {
                if msg == 0x183 {
                    let (first, last) = (w as i32, l as i32);
                    if last >= first {
                        lb.select_range(first, last, true)
                    } else {
                        lb.select_range(last, first, false)
                    }
                } else {
                    let (a, b) = ((l & 0xffff) as i32, (l >> 16) as i32);
                    lb.select_range(a.min(b), a.max(b), w != 0)
                }
            })
            .unwrap_or(LB_ERR);
            invalidate(ctx, hwnd);
            r
        }
        0x185 => {
            // LB_SETSEL (Wine: LISTBOX_WindowProc LB_SETSEL)
            let r = with(hwnd, |lb| {
                let i = l as i32;
                if !lb.multi() {
                    return LB_ERR;
                }
                let (r, _) = lb.set_selection(i, w != 0);
                if r != LB_ERR && w != 0 {
                    lb.anchor = i;
                    if i != -1 && lb.valid(i) {
                        lb.focus = i;
                        lb.make_visible(hwnd, i);
                    }
                }
                r
            })
            .unwrap_or(LB_ERR);
            invalidate(ctx, hwnd);
            r
        }
        0x186 => {
            // LB_SETCURSEL (Wine: dlls/user32/listbox.c LB_SETCURSEL; Windows also allows
            // programmatic selection on LBS_NOSEL and returns the selected index).
            let r = with(hwnd, |lb| {
                if lb.multi() {
                    return LB_ERR;
                }
                if lb.style & LBS_NOSEL != 0 {
                    if ix < -1 || ix >= lb.count() {
                        return LB_ERR;
                    }
                    lb.selected = ix;
                    if lb.valid(ix) {
                        lb.make_visible(hwnd, ix);
                    }
                    return ix as u32;
                }
                if lb.valid(ix) {
                    lb.focus = ix;
                    lb.make_visible(hwnd, ix);
                }
                match lb.set_selection(ix, true).0 {
                    LB_ERR => LB_ERR,
                    _ => lb.selected as u32,
                }
            })
            .unwrap_or(LB_ERR);
            invalidate(ctx, hwnd);
            r
        }
        0x187 => with(hwnd, |lb| {
            if lb.valid(ix) {
                lb.is_selected(ix) as u32
            } else {
                LB_ERR
            }
        })
        .unwrap_or(LB_ERR), // LB_GETSEL
        0x188 => with(hwnd, |lb| {
            // LB_GETCURSEL
            if lb.items.is_empty() {
                LB_ERR
            } else if !lb.multi() || lb.selected != -1 {
                lb.selected as u32
            } else {
                lb.focus as u32
            }
        })
        .unwrap_or(LB_ERR),
        0x189 => {
            // LB_GETTEXT
            let Some((valid, has, text, data)) = with(hwnd, |lb| {
                let it = lb.item(ix).cloned().unwrap_or_default();
                (lb.valid(ix), lb.has_strings(), it.text, it.data)
            }) else {
                return LB_ERR;
            };
            if !valid {
                return LB_ERR;
            }
            if !has {
                crate::guest::write_bytes(&mut ctx.memory, l, &data.to_le_bytes());
                return 4;
            }
            if !controls::write_text(ctx, l, &text, wide) {
                return LB_ERR;
            }
            (controls::encode(&text, wide).len() as u32)
                .checked_div(if wide { 2 } else { 1 })
                .unwrap_or(0)
        }
        0x18a => with(hwnd, |lb| match lb.item(ix) {
            // LB_GETTEXTLEN
            None => LB_ERR,
            Some(_) if !lb.has_strings() => 4,
            Some(it) => (controls::encode(&it.text, wide).len() as u32)
                .checked_div(if wide { 2 } else { 1 })
                .unwrap_or(0),
        })
        .unwrap_or(LB_ERR),
        0x18b => with(hwnd, |lb| lb.count() as u32).unwrap_or(0), // LB_GETCOUNT
        0x18c | 0x18f | 0x1a2 => {
            // LB_SELECTSTRING, LB_FINDSTRING, LB_FINDSTRINGEXACT
            let has = with(hwnd, |lb| lb.has_strings()).unwrap_or(true);
            let text = if has {
                controls::read_text(ctx, l, wide).unwrap_or_default()
            } else {
                Vec::new()
            };
            let r = with(hwnd, |lb| {
                let r = lb.find(ix, &text, l, msg == 0x1a2);
                if msg == 0x18c && r != LB_ERR {
                    lb.move_caret(hwnd, r as i32);
                    lb.set_selection(r as i32, true);
                }
                r
            })
            .unwrap_or(LB_ERR);
            if msg == 0x18c {
                invalidate(ctx, hwnd);
            }
            r
        }
        0x18e => with(hwnd, |lb| lb.top as u32).unwrap_or(0), // LB_GETTOPINDEX
        0x190 => with(hwnd, |lb| {
            // LB_GETSELCOUNT
            if !lb.multi() {
                LB_ERR
            } else {
                lb.items.iter().filter(|it| it.selected).count() as u32
            }
        })
        .unwrap_or(LB_ERR),
        0x191 => {
            // LB_GETSELITEMS
            let Some(sel) = with(hwnd, |lb| {
                lb.multi().then(|| {
                    (0..lb.count())
                        .filter(|&i| lb.is_selected(i))
                        .take(w as usize)
                        .collect::<Vec<i32>>()
                })
            })
            .flatten() else {
                return LB_ERR;
            };
            let b: Vec<u8> = sel.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, l, &b);
            sel.len() as u32
        }
        0x192 => {
            // LB_SETTABSTOPS
            crate::faked::faked!(
                "user32",
                "ListBox LB_SETTABSTOPS: the stops are kept but items are drawn without tab expansion"
            );
            let n = w.min(256);
            let tabs = (0..n)
                .map(|k| ctx.memory_read_i32(l.wrapping_add(4u32.wrapping_mul(k))))
                .collect();
            with(hwnd, |lb| lb.tabs = tabs);
            1
        }
        0x193 => with(hwnd, |lb| lb.horz_extent as u32).unwrap_or(0), // LB_GETHORIZONTALEXTENT
        0x194 => {
            with(hwnd, |lb| lb.horz_extent = (w & 0xffff) as i32);
            0
        }
        0x195 => {
            with(hwnd, |lb| {
                lb.column_width = (w as i32).max(1);
                lb.update_vscroll(hwnd);
            });
            LB_OKAY
        }
        0x197 => {
            // LB_SETTOPINDEX
            let r = with(hwnd, |lb| {
                if !lb.valid(ix) {
                    return LB_ERR;
                }
                lb.set_top(hwnd, ix);
                LB_OKAY
            })
            .unwrap_or(LB_ERR);
            invalidate(ctx, hwnd);
            r
        }
        0x198 => {
            // LB_GETITEMRECT
            let Some((ok, r)) = with(hwnd, |lb| {
                let ok = lb.valid(ix) || (ix == 0 && lb.items.is_empty());
                (ok, lb.rect(hwnd, ix))
            }) else {
                return LB_ERR;
            };
            if !ok {
                return LB_ERR;
            }
            let b: Vec<u8> = r.iter().flat_map(|v| v.to_le_bytes()).collect();
            if !crate::guest::write_user(&mut ctx.memory, l, &b) {
                return LB_ERR;
            }
            let (cw, ch) = client(hwnd);
            (r[0] < cw && r[2] > 0 && r[1] < ch && r[3] > 0) as u32
        }
        0x199 => with(hwnd, |lb| match lb.item(ix) {
            // LB_GETITEMDATA
            None => LB_ERR,
            Some(it) => it.data,
        })
        .unwrap_or(LB_ERR),
        0x19a => with(hwnd, |lb| {
            // LB_SETITEMDATA (LBS_NODATA keeps none)
            let nodata = lb.style & LBS_NODATA != 0;
            match lb.item_mut(ix) {
                None => LB_ERR,
                Some(it) => {
                    if !nodata {
                        it.data = l;
                    }
                    1
                }
            }
        })
        .unwrap_or(LB_ERR),
        0x19c => with(hwnd, |lb| {
            // LB_SETANCHORINDEX
            if ix < -1 || ix >= lb.count() {
                return LB_ERR;
            }
            lb.anchor = ix;
            LB_OKAY
        })
        .unwrap_or(LB_ERR),
        0x19d => with(hwnd, |lb| lb.anchor as u32).unwrap_or(LB_ERR), // LB_GETANCHORINDEX
        0x19e => {
            // LB_SETCARETINDEX
            let r = with(hwnd, |lb| {
                if (!lb.multi() && lb.selected != -1) || lb.style & LBS_NOSEL != 0 || !lb.valid(ix)
                {
                    return LB_ERR;
                }
                lb.focus = ix;
                lb.make_visible(hwnd, ix);
                LB_OKAY
            })
            .unwrap_or(LB_ERR);
            invalidate(ctx, hwnd);
            r
        }
        0x19f => with(hwnd, |lb| lb.focus as u32).unwrap_or(0), // LB_GETCARETINDEX
        0x1a0 => {
            // LB_SETITEMHEIGHT
            if l > 0xff {
                return LB_ERR;
            }
            // (0 is 1: Wine's LISTBOX_SetItemHeight.)
            let h = (l as i32).max(1);
            with(hwnd, |lb| {
                if lb.variable() {
                    if let Some(it) = lb.item_mut(ix) {
                        it.height = h;
                        return LB_OKAY;
                    }
                    return LB_ERR;
                }
                lb.item_height = h;
                lb.set_top(hwnd, lb.top);
                LB_OKAY
            })
            .unwrap_or(LB_ERR)
        }
        0x1a1 => with(hwnd, |lb| {
            // LB_GETITEMHEIGHT
            if lb.variable() && lb.valid(ix) {
                lb.height_of(ix) as u32
            } else {
                lb.item_height as u32
            }
        })
        .unwrap_or(LB_ERR),
        0x1a5 => with(hwnd, |lb| std::mem::replace(&mut lb.locale, w)).unwrap_or(LB_ERR), // LB_SETLOCALE
        0x1a6 => with(hwnd, |lb| lb.locale).unwrap_or(LB_ERR), // LB_GETLOCALE
        0x1a7 => {
            // LB_SETCOUNT: LBS_NODATA only (Wine: ERROR_SETCOUNT_ON_BAD_LB).
            let r = with(hwnd, |lb| {
                if lb.style & LBS_NODATA == 0 {
                    return LB_ERR;
                }
                // (Each item is kept here, not a bare count as Windows': a count past what a
                // list can hold is LB_ERRSPACE, never a host allocation the guest sizes.)
                const MAX_NODATA_ITEMS: usize = 0x10_0000;
                let n = (w as i32).max(0) as usize;
                if n > MAX_NODATA_ITEMS {
                    crate::faked::faked!(
                        "user32",
                        "ListBox LB_SETCOUNT: an LBS_NODATA list holds at most 1M items (LB_ERRSPACE past that)"
                    );
                    return LB_ERRSPACE;
                }
                lb.items.resize(
                    n,
                    Item {
                        height: lb.item_height,
                        ..Default::default()
                    },
                );
                if lb.selected >= lb.count() {
                    lb.selected = -1;
                }
                if lb.focus >= lb.count() {
                    lb.focus = lb.count().saturating_sub(1).max(0);
                }
                if lb.anchor >= lb.count() {
                    lb.anchor = -1;
                }
                lb.set_top(hwnd, lb.top);
                LB_OKAY
            })
            .unwrap_or(LB_ERR);
            if r == LB_ERR {
                const ERROR_SETCOUNT_ON_BAD_LB: u32 = 1433;
                crate::kernel32::set_last_error(ERROR_SETCOUNT_ON_BAD_LB);
            }
            invalidate(ctx, hwnd);
            r
        }
        0x1a8 => with(hwnd, |lb| {
            // LB_INITSTORAGE: room for wParam more items; the reserved count, which only grows.
            // Wine: LISTBOX_InitStorage, resize_storage.
            let round = |n: i64| (n.saturating_add(15) & !15).min(i64::from(i32::MAX)) as i32;
            if lb.count() > lb.reserved {
                lb.reserved = round(i64::from(lb.count()));
            }
            let need = i64::from(lb.count()).saturating_add(i64::from(w as i32).max(0));
            if need > i64::from(lb.reserved) {
                lb.reserved = round(need);
            }
            lb.reserved as u32
        })
        .unwrap_or(LB_ERR),
        0x1a9 => with(hwnd, |lb| {
            // LB_ITEMFROMPOINT (Wine: the high word is a hit test on the item)
            if lb.items.is_empty() {
                return 0x1ffff;
            }
            let (cw, ch) = client(hwnd);
            let (mut x, mut y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
            let mut hit = true;
            if x < 0 || y < 0 || x >= cw || y >= ch {
                x = x.min(cw.saturating_sub(1)).max(0);
                y = y.min(ch.saturating_sub(1)).max(0);
                hit = false;
            }
            let mut i = lb.item_at(hwnd, x, y);
            if i == -1 {
                i = lb.count().saturating_sub(1);
                hit = false;
            }
            (i as u32 & 0xffff) | if hit { 0 } else { 0x10000 }
        })
        .unwrap_or(LB_ERR),
        0x1b2 => with(hwnd, |lb| lb.page_size(hwnd) as u32).unwrap_or(0), // LB_GETLISTBOXINFO
        0x18d => {
            // LB_DIR
            let spec = controls::read_text(ctx, l, wide).unwrap_or_default();
            let r = directory(hwnd, w, &String::from_utf16_lossy(&spec));
            invalidate(ctx, hwnd);
            r
        }
        0x196 => {
            // LB_ADDFILE
            crate::faked::faked!("user32", "ListBox: LB_ADDFILE isn't modelled: LB_ERR");
            LB_ERR
        }
        0x30 => {
            // WM_SETFONT
            let h = controls::font_height(ctx, hwnd, w).max(1);
            with(hwnd, |lb| {
                lb.font = w;
                if !lb.ownerdraw() {
                    lb.item_height = h;
                    lb.set_top(hwnd, lb.top);
                }
            });
            if l & 0xffff != 0 {
                invalidate(ctx, hwnd);
            }
            0
        }
        0x31 => with(hwnd, |lb| lb.font).unwrap_or(0), // WM_GETFONT
        0x0b => {
            // WM_SETREDRAW (Wine: dlls/user32/listbox.c LISTBOX_SetRedraw)
            if w != 0 {
                let need_inv = with(hwnd, |lb| {
                    if lb.redraw {
                        return false;
                    }
                    lb.redraw = true;
                    let dirty = std::mem::take(&mut lb.dirty);
                    if dirty {
                        let max_top = lb.max_top(hwnd);
                        if lb.top > max_top {
                            lb.top = max_top;
                        }
                    }
                    lb.update_vscroll(hwnd);
                    dirty
                })
                .unwrap_or(false);
                if need_inv {
                    super::InvalidateRect(ctx, HWND::from_raw(hwnd), crate::Ptr::new(0), true);
                }
            } else {
                with(hwnd, |lb| lb.redraw = false);
            }
            0
        }
        0x05 => {
            // WM_SIZE
            with(hwnd, |lb| lb.set_top(hwnd, lb.top));
            0
        }
        0x0f => {
            // WM_PAINT
            paint(ctx, hwnd);
            0
        }
        0x14 => 1, // WM_ERASEBKGND: the paint fills it
        0x07 => {
            // WM_SETFOCUS
            with(hwnd, |lb| {
                lb.in_focus = true;
                lb.caret_on = lb.style & LBS_NOSEL == 0;
            });
            notify(ctx, hwnd, LBN_SETFOCUS);
            invalidate(ctx, hwnd);
            0
        }
        0x08 => {
            // WM_KILLFOCUS: a click in progress ends as WM_LBUTTONUP would (the capture
            // released, LBN_SELCHANGE; Wine's test_missing_lbuttonup).
            with(hwnd, |lb| lb.in_focus = false);
            if with(hwnd, |lb| std::mem::take(&mut lb.captured)).unwrap_or(false) {
                if super::GetCapture(ctx).to_raw() == hwnd {
                    super::ReleaseCapture(ctx);
                }
                notify_if(ctx, hwnd, LBN_SELCHANGE);
            }
            notify(ctx, hwnd, LBN_KILLFOCUS);
            invalidate(ctx, hwnd);
            0
        }
        0x87 => 0x1 | 0x80, // WM_GETDLGCODE: DLGC_WANTARROWS | DLGC_WANTCHARS (Wine)
        0x100 => {
            // WM_KEYDOWN
            if combo_key(ctx, hwnd, w) {
                return 0;
            }
            key_down(ctx, hwnd, w)
        }
        0x1a3 => {
            // LB_CARETON
            with(hwnd, |lb| lb.caret_on = true);
            invalidate(ctx, hwnd);
            LB_OKAY
        }
        0x1a4 => {
            // LB_CARETOFF
            with(hwnd, |lb| lb.caret_on = false);
            invalidate(ctx, hwnd);
            LB_OKAY
        }
        0x102 => {
            // WM_CHAR: the next item starting with the character (WM_CHARTOITEM first for
            // LBS_WANTKEYBOARDINPUT: Wine's LISTBOX_HandleChar).
            let Some((has, focus, want)) = with(hwnd, |lb| {
                (
                    lb.has_strings(),
                    lb.focus,
                    lb.style & LBS_WANTKEYBOARDINPUT != 0,
                )
            }) else {
                return 0;
            };
            let (parent, _) = owner_id(hwnd);
            let mut target = -1;
            if want && parent != 0 {
                let r = super::wnd::send_message(
                    ctx,
                    parent,
                    WM_CHARTOITEM,
                    (w & 0xffff) | ((focus as u32) << 16),
                    hwnd,
                ) as i32;
                if r == -2 {
                    return 0;
                }
                target = r;
            }
            if target < 0 && has {
                let c = [w as u16];
                target = with(hwnd, |lb| lb.find(focus, &c, 0, false) as i32).unwrap_or(-1);
            }
            if target >= 0 {
                with(hwnd, |lb| {
                    if lb.valid(target) {
                        lb.anchor = target;
                        lb.move_caret(hwnd, target);
                        if lb.style & LBS_MULTIPLESEL == 0 {
                            lb.set_selection(target, true);
                        }
                    }
                });
                notify_if(ctx, hwnd, LBN_SELCHANGE);
                invalidate(ctx, hwnd);
            }
            0
        }
        0x201 | 0x203 if with(hwnd, |lb| lb.combo).unwrap_or(0) != 0 => {
            let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
            combo_button(ctx, hwnd, combo, msg, w, l);
            0
        }
        0x201 => {
            // WM_LBUTTONDOWN
            button_down(
                ctx,
                hwnd,
                w,
                (l & 0xffff) as i16 as i32,
                (l >> 16) as i16 as i32,
            );
            0
        }
        0x202 => {
            // WM_LBUTTONUP (Wine: LISTBOX_HandleLButtonUp: LBN_SELCHANGE once the capture ends)
            // A combo's list released outside it (or the combo's (-1, -1) on focus loss)
            // reverts to the selection it dropped down with.
            let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
            if combo != 0 {
                let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
                let (cw, ch) = client(hwnd);
                if l == u32::MAX || !(x >= 0 && x < cw && y >= 0 && y < ch) {
                    combo_revert(hwnd, combo);
                }
            }
            if with(hwnd, |lb| std::mem::take(&mut lb.captured)).unwrap_or(false) {
                if super::GetCapture(ctx).to_raw() == hwnd {
                    super::ReleaseCapture(ctx);
                }
                notify_if(ctx, hwnd, LBN_SELCHANGE);
            }
            0
        }
        0x203 => {
            // WM_LBUTTONDBLCLK
            notify_if(ctx, hwnd, LBN_DBLCLK);
            0
        }
        0x200 => {
            // WM_MOUSEMOVE: a drag with the button down moves the selection; over a combo's
            // dropped list, the pointer alone does (Wine: the capture simulated).
            let (cx, cy) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
            let (cw, ch) = client(hwnd);
            let combo = with(hwnd, |lb| lb.combo).unwrap_or(0);
            let tracks = combo::list_view(combo).is_some_and(|v| v.0)
                && cx >= 0
                && cx < cw
                && cy >= 0
                && cy < ch;
            if tracks {
                let i = with(hwnd, |lb| lb.item_at(hwnd, cx, cy)).unwrap_or(-1);
                if i >= 0 {
                    with(hwnd, |lb| lb.move_caret(hwnd, i));
                    invalidate(ctx, hwnd);
                }
            } else if with(hwnd, |lb| lb.captured).unwrap_or(false) {
                let (x, y) = ((l & 0xffff) as i16 as i32, (l >> 16) as i16 as i32);
                let i = with(hwnd, |lb| lb.item_at(hwnd, x, y)).unwrap_or(-1);
                if i >= 0 {
                    with(hwnd, |lb| {
                        if lb.style & LBS_MULTIPLESEL == 0 || lb.style & LBS_EXTENDEDSEL != 0 {
                            lb.move_caret(hwnd, i);
                        }
                    });
                    invalidate(ctx, hwnd);
                }
            }
            0
        }
        0x1f => {
            // WM_CANCELMODE
            if with(hwnd, |lb| std::mem::take(&mut lb.captured)).unwrap_or(false)
                && super::GetCapture(ctx).to_raw() == hwnd
            {
                super::ReleaseCapture(ctx);
            }
            0
        }
        _ => {
            let _ = LBN_SELCANCEL;
            controls::def(ctx, hwnd, msg, w, l, wide)
        }
    }
}

trait ReadI32 {
    fn memory_read_i32(&self, at: u32) -> i32;
}
impl ReadI32 for Context {
    fn memory_read_i32(&self, at: u32) -> i32 {
        crate::guest::bytes(&self.memory, at, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, i32::from_le_bytes)
    }
}
