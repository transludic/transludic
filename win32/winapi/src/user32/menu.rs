//! Menus: menu objects and their items, as Wine's win32u keeps them (dlls/win32u/menu.c), so a
//! program can build, load, query and change them. Menus aren't drawn here (windows have no
//! non-client area, so there is no menu bar), and TrackPopupMenu shows nothing.
// provenance: wine-informed dlls/win32u/menu.c (LGPL-2.1-or-later)

use std::collections::BTreeMap;
use std::sync::Mutex;

use runtime::Context;

use super::{HMENU, HWND};
use crate::{Ptr, RECT};

// Item flags (winuser.h MF_*/MFT_*/MFS_*).
const MF_GRAYED: u32 = 0x1;
const MF_DISABLED: u32 = 0x2;
const MF_BITMAP: u32 = 0x4;
const MF_CHECKED: u32 = 0x8;
const MF_POPUP: u32 = 0x10;
const MF_MENUBARBREAK: u32 = 0x20;
const MF_MENUBREAK: u32 = 0x40;
const MF_END: u32 = 0x80;
const MF_OWNERDRAW: u32 = 0x100;
const MFT_RADIOCHECK: u32 = 0x200;
const MF_BYPOSITION: u32 = 0x400;
const MF_SEPARATOR: u32 = 0x800;
const MFS_DEFAULT: u32 = 0x1000;
const MF_SYSMENU: u32 = 0x2000;
const MFT_RIGHTORDER: u32 = 0x2000;
const MF_HELP: u32 = 0x4000;
const MF_MOUSESELECT: u32 = 0x8000;

/// win32u/menu.c MENUITEMINFO_TYPE_MASK, TYPE_MASK and MENUITEMINFO_STATE_MASK.
const ITEM_TYPE_MASK: u32 = MF_BITMAP
    | MF_OWNERDRAW
    | MF_SEPARATOR
    | MF_MENUBARBREAK
    | MF_MENUBREAK
    | MFT_RADIOCHECK
    | MFT_RIGHTORDER
    | MF_HELP;
const TYPE_MASK: u32 = ITEM_TYPE_MASK | MF_POPUP | MF_SYSMENU;
const ITEM_STATE_MASK: u32 = !TYPE_MASK & !(MF_BYPOSITION | MF_MOUSESELECT);

/// Menu handles: their own range, apart from windows' and GDI objects'.
const MENU_BASE: u32 = 0x00e0_0004;
const ERROR_INVALID_MENU_HANDLE: u32 = 1401;

#[derive(Clone, Default)]
pub(super) struct Item {
    pub(super) f_type: u32,
    pub(super) f_state: u32,
    pub(super) id: u32,
    pub(super) submenu: u32,
    /// None: no text (a separator, bitmap or owner-drawn item).
    text: Option<Vec<u16>>,
    /// dwItemData (MIIM_DATA; MF_OWNERDRAW's argument).
    data: u32,
    /// hbmpItem (MIIM_BITMAP; MF_BITMAP's argument).
    bmp_item: u32,
    /// hbmpChecked/hbmpUnchecked (MIIM_CHECKMARKS, SetMenuItemBitmaps).
    checked: u32,
    unchecked: u32,
}

#[derive(Default)]
pub(super) struct Menu {
    popup: bool,
    /// MF_SYSMENU: a window's system menu or its popup (GetSystemMenu).
    sys: bool,
    pub(super) items: Vec<Item>,
    /// MENUINFO's dwStyle, cyMax, hbrBack, dwContextHelpID and dwMenuData (Get/SetMenuInfo).
    style: u32,
    cy_max: u32,
    hbr_back: u32,
    help_id: u32,
    menu_data: u32,
    /// A window's bar whose items changed since it was last laid out: Wine's `menu->Height = 0`
    /// ("force size recalculate", insert_menu_item and NtUserSetMenuItemInfo), so GetMenuBarInfo's
    /// rcBar is empty until something lays the bar out again (lay_out: SetMenu, DrawMenuBar,
    /// GetMenuItemRect, MenuItemFromPoint, HiliteMenuItem; Wine menu.c test_GetMenuItemRect).
    stale: bool,
}

#[derive(Default)]
pub(super) struct Menus {
    pub(super) menus: BTreeMap<u32, Menu>,
    next: u32,
}

static MENUS: Mutex<Option<Menus>> = Mutex::new(None);

pub(super) fn with_menus<R>(f: impl FnOnce(&mut Menus) -> R) -> R {
    let mut m = MENUS.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(Menus::default))
}

pub(crate) fn is_menu(h: u32) -> bool {
    with_menus(|m| m.menus.contains_key(&h))
}

/// A menu item's type, text and bitmap: what the menu bar's layout (menubar.rs) measures.
pub(super) struct BarItem {
    pub(super) f_type: u32,
    pub(super) text: Option<Vec<u16>>,
    pub(super) bmp_item: u32,
}

/// Whether `h` is some window's menu bar (its id, on a window that may have one). A menu that
/// isn't, laid out when it's attached (SetMenu, CreateWindowEx's NCCALCSIZE), never goes stale.
fn is_window_bar(h: u32) -> bool {
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    super::lock()
        .windows
        .windows
        .values()
        .any(|w| w.id == h && w.style & (WS_CHILD | WS_POPUP) != WS_CHILD)
}

/// Wine: dlls/win32u/menu.c update_invalid_menu_bar_layout / calc_menu_bar_size: the bar
/// `hmenu` is laid out again (its rects are computed on demand by menubar.rs; this clears the
/// stale mark GetMenuBarInfo honours).
pub(super) fn lay_out(hmenu: u32) {
    with_menus(|m| {
        if let Some(menu) = m.menus.get_mut(&hmenu) {
            menu.stale = false;
        }
    });
}

/// Whether `hmenu`'s bar changed since it was last laid out (Wine: `!menu->Height`).
pub(super) fn is_stale(hmenu: u32) -> bool {
    with_menus(|m| m.menus.get(&hmenu).is_some_and(|menu| menu.stale))
}

/// A menu's items for the bar's layout, and whether it's a popup. None: not a menu.
pub(super) fn bar_items(hmenu: u32) -> Option<(bool, Vec<BarItem>)> {
    with_menus(|m| {
        let menu = m.menus.get(&hmenu)?;
        let items = menu.items.iter().map(|i| BarItem {
            f_type: i.f_type,
            text: i.text.clone(),
            bmp_item: i.bmp_item,
        });
        Some((menu.popup, items.collect()))
    })
}

/// win32u/menu.c find_menu_item: an item by position (MF_BYPOSITION) or by command id, searched
/// depth first through the popups; a popup whose own id matches is the fallback. (menu, pos).
fn find_item(m: &Menus, handle: u32, id: u32, flags: u32, depth: u32) -> Option<(u32, usize)> {
    let menu = m.menus.get(&handle)?;
    if flags & MF_BYPOSITION != 0 {
        let pos = usize::try_from(id).ok()?;
        return (pos < menu.items.len()).then_some((handle, pos));
    }
    let mut fallback = None;
    for (i, item) in menu.items.iter().enumerate() {
        if item.f_type & MF_POPUP != 0 {
            if depth < MAX_MENU_DEPTH {
                if let Some(found) = find_item(m, item.submenu, id, flags, depth.saturating_add(1))
                {
                    return Some(found);
                }
            }
            if item.id == id {
                fallback = Some((handle, i));
            }
        } else if item.id == id {
            return Some((handle, i));
        }
    }
    fallback
}

/// Wine's MAXMENUDEPTH: a popup that would make the hierarchy deeper (a loop included) is refused.
const MAX_MENU_DEPTH: u32 = 30;

/// win32u/menu.c menu_depth: the depth of the hierarchy under `h` (a loop runs past
/// MAX_MENU_DEPTH and stops there).
fn menu_depth(m: &Menus, h: u32, depth: u32) -> u32 {
    let depth = depth.saturating_add(1);
    if depth > MAX_MENU_DEPTH {
        return depth;
    }
    let mut sub_depth = depth;
    if let Some(menu) = m.menus.get(&h) {
        for item in &menu.items {
            if sub_depth > MAX_MENU_DEPTH {
                break;
            }
            // (Wine follows hSubMenu, not MF_POPUP: the item being set has its submenu stored
            // before it gets MF_POPUP, and a loop through it must count.)
            if item.submenu != 0 && m.menus.contains_key(&item.submenu) {
                sub_depth = sub_depth.max(menu_depth(m, item.submenu, depth));
            }
        }
    }
    sub_depth
}

/// Whether the submenu just stored at `at` makes the hierarchy too deep (or loops): win32u/menu.c
/// set_menu_item_info's menu_depth(submenu) > MAXMENUDEPTH check, which runs before the item
/// gets MF_POPUP (so the item's type isn't consulted here).
fn too_deep(m: &Menus, at: (u32, usize)) -> bool {
    m.menus
        .get(&at.0)
        .and_then(|menu| menu.items.get(at.1))
        .filter(|i| i.submenu != 0)
        .is_some_and(|i| menu_depth(m, i.submenu, 0) > MAX_MENU_DEPTH)
}

fn item_mut(m: &mut Menus, at: (u32, usize)) -> Option<&mut Item> {
    m.menus.get_mut(&at.0)?.items.get_mut(at.1)
}

fn create_menu(popup: bool) -> HMENU {
    with_menus(|m| {
        let h = MENU_BASE.wrapping_add(m.next.wrapping_mul(4));
        m.next = m.next.wrapping_add(1);
        m.menus.insert(
            h,
            Menu {
                popup,
                ..Menu::default()
            },
        );
        h
    })
}

/// Wine: dlls/win32u/menu.c NtUserCreateMenu: an empty menu.
#[win32_derive::dllexport(nolock)]
pub fn CreateMenu(_ctx: &mut Context) -> HMENU {
    create_menu(false)
}

/// Wine: dlls/win32u/menu.c NtUserCreatePopupMenu: an empty popup menu.
#[win32_derive::dllexport(nolock)]
pub fn CreatePopupMenu(_ctx: &mut Context) -> HMENU {
    create_menu(true)
}

fn destroy_menu(m: &mut Menus, h: u32, depth: u32) -> bool {
    let Some(menu) = m.menus.remove(&h) else {
        return false;
    };
    // Its popups go with it (win32u/menu.c NtUserDestroyMenu).
    if depth < MAX_MENU_DEPTH {
        for item in menu.items {
            if item.f_type & MF_POPUP != 0 {
                destroy_menu(m, item.submenu, depth.saturating_add(1));
            }
        }
    }
    true
}

/// Wine: dlls/win32u/menu.c NtUserDestroyMenu: the menu and, recursively, its popups; FALSE for
/// a handle that isn't a menu.
#[win32_derive::dllexport(nolock)]
pub fn DestroyMenu(_ctx: &mut Context, hMenu: HMENU) -> bool {
    with_menus(|m| destroy_menu(m, hMenu, 0))
}

/// Wine: dlls/user32/menu.c IsMenu (win32u/menu.c is_menu): FALSE with
/// ERROR_INVALID_MENU_HANDLE for a handle that isn't a menu.
#[win32_derive::dllexport(nolock)]
pub fn IsMenu(_ctx: &mut Context, hMenu: HMENU) -> bool {
    is_menu_or_error(hMenu)
}

/// win32u/menu.c is_menu: whether `h` is a menu, setting ERROR_INVALID_MENU_HANDLE when not.
fn is_menu_or_error(h: u32) -> bool {
    let ok = is_menu(h);
    if !ok {
        crate::kernel32::set_last_error(ERROR_INVALID_MENU_HANDLE);
    }
    ok
}

/// Whether an item's id is its popup: Wine: dlls/user32/menu.c (MENU_mnu2mnuii's
/// `(flags & MF_POPUP) && IsMenu(id)`): IsMenu runs only for MF_POPUP, and sets
/// ERROR_INVALID_MENU_HANDLE for an id that isn't a menu (the call still succeeds).
fn popup_id_is_menu(flags: u32, id: u32) -> bool {
    flags & MF_POPUP != 0 && is_menu_or_error(id)
}

/// A MENUITEMINFO's fields after its cbSize (MENUITEMINFOA and W share the layout; dwTypeData
/// is a char or WCHAR string, a bitmap handle in its low word for MIIM_TYPE + MFT_BITMAP).
#[derive(Clone, Copy, Default)]
struct Mii {
    mask: u32,
    f_type: u32,
    f_state: u32,
    id: u32,
    submenu: u32,
    checked: u32,
    unchecked: u32,
    data: u32,
    type_data: u32,
    cch: u32,
    bmp_item: u32,
}

const MIIM_STATE: u32 = 0x1;
const MIIM_ID: u32 = 0x2;
const MIIM_SUBMENU: u32 = 0x4;
const MIIM_CHECKMARKS: u32 = 0x8;
const MIIM_TYPE: u32 = 0x10;
const MIIM_DATA: u32 = 0x20;
const MIIM_STRING: u32 = 0x40;
const MIIM_BITMAP: u32 = 0x80;
const MIIM_FTYPE: u32 = 0x100;
/// sizeof(MENUITEMINFO), and the pre-Windows 2000 size without hbmpItem.
const MII_SIZE: u32 = 48;
const MII_SIZE_OLD: u32 = 44;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// MENU_ITEM_TYPE(f) == MF_STRING (user32/menu.c IS_STRING_ITEM).
fn is_string_item(f_type: u32) -> bool {
    f_type & (MF_BITMAP | MF_OWNERDRAW | MF_SEPARATOR) == 0
}

/// HBMMENU_CALLBACK (-1) through HBMMENU_POPUP_MINIMIZE (11): win32u/menu.c IS_MAGIC_BITMAP.
fn is_magic_bitmap(h: u32) -> bool {
    h != 0 && (h as i32) < 12 && (h as i32) >= -1
}

impl Mii {
    fn from_words(w: &[u32; 11]) -> Mii {
        let [
            mask,
            f_type,
            f_state,
            id,
            submenu,
            checked,
            unchecked,
            data,
            type_data,
            cch,
            bmp_item,
        ] = *w;
        Mii {
            mask,
            f_type,
            f_state,
            id,
            submenu,
            checked,
            unchecked,
            data,
            type_data,
            cch,
            bmp_item,
        }
    }
    fn words(&self) -> [u32; 11] {
        [
            self.mask,
            self.f_type,
            self.f_state,
            self.id,
            self.submenu,
            self.checked,
            self.unchecked,
            self.data,
            self.type_data,
            self.cch,
            self.bmp_item,
        ]
    }
}

/// The MENUITEMINFO at `p` and its cbSize: either size is taken, the old one with hbmpItem 0
/// (user32/menu.c GetMenuItemInfoA/W, MENU_NormalizeMenuItemInfoStruct). Another size or no
/// pointer: ERROR_INVALID_PARAMETER.
fn read_mii(ctx: &Context, p: u32, call: &str) -> Option<(Mii, u32)> {
    let size = if p == 0 {
        None
    } else {
        crate::guest::user_bytes(&ctx.memory, p, 4)
            .and_then(|b| b.first_chunk::<4>())
            .map(|&c| u32::from_le_bytes(c))
    };
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "user32",
            "menu items: a 64-bit program's MENUITEMINFO isn't read (error 87)"
        );
    }
    let Some(size) = size.filter(|&s| s == MII_SIZE || s == MII_SIZE_OLD) else {
        if p != 0 && crate::guest::user_bytes(&ctx.memory, p, 4).is_none() {
            crate::guest::bad_pointer(call, p);
        }
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return None;
    };
    let Some(b) = crate::guest::user_bytes(&ctx.memory, p, size as usize) else {
        crate::guest::bad_pointer(call, p);
        return None;
    };
    let mut w = [0u32; 11];
    let words = b.get(4..).unwrap_or_default().as_chunks::<4>().0;
    for (v, &c) in w.iter_mut().zip(words) {
        *v = u32::from_le_bytes(c);
    }
    Some((Mii::from_words(&w), size))
}

/// Write the MENUITEMINFO's first `size` bytes back (cbSize as the caller gave it).
fn write_mii(ctx: &mut Context, p: u32, size: u32, mii: &Mii, call: &str) -> bool {
    let mut bytes = size.to_le_bytes().to_vec();
    for w in mii.words() {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    bytes.truncate(size as usize);
    if !crate::guest::write_bytes(&mut ctx.memory, p, &bytes) {
        crate::guest::bad_pointer(call, p);
        return false;
    }
    true
}

/// user32/menu.c MENU_NormalizeMenuItemInfoStruct after the size check: MIIM_TYPE with
/// MIIM_STRING/FTYPE/BITMAP, or MIIM_FTYPE with MFT_BITMAP, is ERROR_INVALID_PARAMETER;
/// MIIM_TYPE becomes MIIM_FTYPE plus MIIM_STRING (a string item) or MIIM_BITMAP (MFT_BITMAP,
/// the bitmap in dwTypeData's low word).
fn normalize(mii: &mut Mii) -> bool {
    if (mii.mask & MIIM_TYPE != 0 && mii.mask & (MIIM_STRING | MIIM_FTYPE | MIIM_BITMAP) != 0)
        || (mii.mask & MIIM_FTYPE != 0 && mii.f_type & MF_BITMAP != 0)
    {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if mii.mask & MIIM_TYPE != 0 {
        mii.mask |= MIIM_FTYPE;
        if is_string_item(mii.f_type) {
            mii.mask |= MIIM_STRING;
        } else if mii.f_type & MF_BITMAP != 0 {
            mii.mask |= MIIM_BITMAP;
            mii.bmp_item = mii.type_data & 0xffff;
        }
    }
    true
}

/// win32u/menu.c set_menu_item_info on the item at `at`: the fields fMask names; `text` is
/// MIIM_STRING's (None: no string). A submenu that isn't a menu is ERROR_INVALID_PARAMETER;
/// one that loops back or nests too deep leaves the item without a submenu; both FALSE, the
/// fields after hSubMenu untouched. An item left with no text, bitmap or owner drawing is a
/// separator.
fn set_item_info(m: &mut Menus, at: (u32, usize), mii: &Mii, text: Option<Vec<u16>>) -> bool {
    let sub_exists = m.menus.contains_key(&mii.submenu);
    let Some(item) = item_mut(m, at) else {
        return false;
    };
    if mii.mask & MIIM_FTYPE != 0 {
        item.f_type = (item.f_type & !ITEM_TYPE_MASK) | (mii.f_type & ITEM_TYPE_MASK);
    }
    if mii.mask & MIIM_STRING != 0 {
        item.text = text;
    }
    if mii.mask & MIIM_STATE != 0 {
        item.f_state = mii.f_state & ITEM_STATE_MASK;
    }
    if mii.mask & MIIM_ID != 0 {
        item.id = mii.id;
    }
    if mii.mask & MIIM_SUBMENU != 0 {
        item.submenu = mii.submenu;
        if mii.submenu != 0 {
            if !sub_exists {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            if too_deep(m, at) {
                if let Some(item) = item_mut(m, at) {
                    item.submenu = 0;
                }
                return false;
            }
            if let Some(s) = m.menus.get_mut(&mii.submenu) {
                s.popup = true;
            }
            let Some(item) = item_mut(m, at) else {
                return false;
            };
            item.f_type |= MF_POPUP;
        } else {
            item.f_type &= !MF_POPUP;
        }
    }
    let Some(item) = item_mut(m, at) else {
        return false;
    };
    if mii.mask & MIIM_CHECKMARKS != 0 {
        item.checked = mii.checked;
        item.unchecked = mii.unchecked;
    }
    if mii.mask & MIIM_DATA != 0 {
        item.data = mii.data;
    }
    if mii.mask & MIIM_BITMAP != 0 {
        item.bmp_item = mii.bmp_item;
    }
    if item.text.is_none() && item.f_type & MF_OWNERDRAW == 0 && item.bmp_item == 0 {
        item.f_type |= MF_SEPARATOR;
    }
    // Wine: insert_menu_item and NtUserThunkedMenuItemInfo(NtUserSetMenuItemInfo):
    // menu->Height = 0, "force size recalculate".
    if is_window_bar(at.0)
        && let Some(menu) = m.menus.get_mut(&at.0)
    {
        menu.stale = true;
    }
    true
}

/// The MENUITEMINFO InsertMenu/AppendMenu/ModifyMenu make of (flags, id, the string argument
/// `raw`, its text): user32/menu.c MENU_mnu2mnuii. A string item without text is a separator
/// (setting text clears the bitmap and the other way round); a string starting with a
/// backspace is a help item; MF_BITMAP's bitmap and MF_OWNERDRAW's item data are `raw`;
/// MF_POPUP with a menu as the id makes it a popup; a separator is grayed and disabled;
/// MFS_DEFAULT isn't taken.
fn mnu2mnuii(
    mut flags: u32,
    id: u32,
    raw: u32,
    mut text: Option<Vec<u16>>,
    id_is_menu: bool,
) -> (Mii, Option<Vec<u16>>) {
    let mut mii = Mii {
        mask: MIIM_STATE | MIIM_ID | MIIM_FTYPE,
        ..Mii::default()
    };
    if is_string_item(flags) {
        mii.mask |= MIIM_STRING | MIIM_BITMAP;
        match &mut text {
            None => flags |= MF_SEPARATOR,
            Some(t) => {
                if t.first() == Some(&8) {
                    t.remove(0);
                    flags |= MF_HELP;
                }
            }
        }
    } else {
        text = None;
        if flags & MF_BITMAP != 0 {
            mii.mask |= MIIM_BITMAP | MIIM_STRING;
            mii.bmp_item = raw;
        }
    }
    if flags & MF_OWNERDRAW != 0 {
        mii.mask |= MIIM_DATA;
        mii.data = raw;
    }
    if flags & MF_POPUP != 0 && id_is_menu {
        mii.mask |= MIIM_SUBMENU;
        mii.submenu = id;
    }
    if flags & MF_SEPARATOR != 0 {
        flags |= MF_GRAYED | MF_DISABLED;
    }
    mii.f_state = flags & ITEM_STATE_MASK & !MFS_DEFAULT;
    mii.f_type = flags & ITEM_TYPE_MASK;
    mii.id = id;
    (mii, text)
}

/// The text argument of InsertMenu/AppendMenu/ModifyMenu: a string for a string item.
fn item_text(ctx: &Context, flags: u32, ptr: u32, wide: bool) -> Option<Vec<u16>> {
    if !is_string_item(flags) || ptr == 0 {
        return None;
    }
    super::guest_text(ctx, ptr, !wide)
}

/// win32u/menu.c insert_menu_item + set_menu_item_info: a new item before the one `pos` names
/// (by position or command), else at the end, but left of the MDI buttons (items whose bitmap
/// is HBMMENU_SYSTEM through HBMMENU_MBAR_CLOSE_D); taken out again if set_menu_item_info
/// fails (NtUserThunkedMenuItemInfo's NtUserRemoveMenu).
fn insert(hmenu: u32, pos: u32, flags: u32, mii: &Mii, text: Option<Vec<u16>>) -> bool {
    with_menus(|m| {
        let (target, index) = match find_item(m, hmenu, pos, flags, 0) {
            Some(at) => at,
            None => match m.menus.get(&hmenu) {
                Some(menu) => (hmenu, menu.items.len()),
                None => return false,
            },
        };
        let Some(menu) = m.menus.get_mut(&target) else {
            return false;
        };
        let mut index = index.min(menu.items.len());
        while let Some(prev) = index.checked_sub(1)
            && menu
                .items
                .get(prev)
                .is_some_and(|i| (1..=6).contains(&(i.bmp_item as i32)))
        {
            index = prev;
        }
        menu.items.insert(index, Item::default());
        if !set_item_info(m, (target, index), mii, text) {
            if let Some(menu) = m.menus.get_mut(&target) {
                menu.items.remove(index);
            }
            return false;
        }
        true
    })
}

/// A string or separator item inserted from winapi (mdi.rs: the Window menu's child entries),
/// as InsertMenuW with `text` for its string.
pub(crate) fn insert_item(h: u32, pos: u32, flags: u32, id: u32, text: Option<Vec<u16>>) -> bool {
    let (mii, text) = mnu2mnuii(flags, id, 0, text, popup_id_is_menu(flags, id));
    insert(h, pos, flags, &mii, text)
}

/// A bitmap item (MF_BITMAP, `bitmap` the handle or HBMMENU_* value) inserted from winapi
/// (mdi.rs: a maximized MDI child's buttons on the frame's menu bar), as InsertMenuW.
pub(crate) fn insert_bitmap_item(h: u32, pos: u32, flags: u32, id: u32, bitmap: u32) -> bool {
    let (mii, text) = mnu2mnuii(flags, id, bitmap, None, popup_id_is_menu(flags, id));
    insert(h, pos, flags, &mii, text)
}

fn insert_menu(ctx: &mut Context, h: u32, pos: u32, flags: u32, id: u32, s: u32, w: bool) -> bool {
    let text = item_text(ctx, flags, s, w);
    let (mii, text) = mnu2mnuii(flags, id, s, text, popup_id_is_menu(flags, id));
    insert(h, pos, flags, &mii, text)
}

/// Wine: dlls/user32/menu.c InsertMenuA (MENU_mnu2mnuii, NtUserInsertMenuItem).
pub fn InsertMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    insert_menu(ctx, hMenu, uPosition, uFlags, uIDNewItem, lpNewItem, false)
}

/// Wine: dlls/user32/menu.c InsertMenuW.
pub fn InsertMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    insert_menu(ctx, hMenu, uPosition, uFlags, uIDNewItem, lpNewItem, true)
}

/// Wine: dlls/user32/menu.c AppendMenuA: InsertMenu(-1, flags | MF_BYPOSITION).
pub fn AppendMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    insert_menu(
        ctx,
        hMenu,
        u32::MAX,
        uFlags | MF_BYPOSITION,
        uIDNewItem,
        lpNewItem,
        false,
    )
}

/// Wine: dlls/user32/menu.c AppendMenuW.
pub fn AppendMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    insert_menu(
        ctx,
        hMenu,
        u32::MAX,
        uFlags | MF_BYPOSITION,
        uIDNewItem,
        lpNewItem,
        true,
    )
}

/// Wine: dlls/user32/menu.c ModifyMenuA (MENU_mnu2mnuii, NtUserThunkedMenuItemInfo's
/// set_menu_item_info on the item found): FALSE for no such item.
pub fn ModifyMenuA(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    modify_menu(false, ctx, hMenu, uPosition, uFlags, uIDNewItem, lpNewItem)
}

/// Wine: dlls/user32/menu.c ModifyMenuW.
pub fn ModifyMenuW(
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    modify_menu(true, ctx, hMenu, uPosition, uFlags, uIDNewItem, lpNewItem)
}

fn modify_menu(
    wide: bool,
    ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    uIDNewItem: u32,
    lpNewItem: u32,
) -> bool {
    let text = item_text(ctx, uFlags, lpNewItem, wide);
    let (mii, text) = mnu2mnuii(
        uFlags,
        uIDNewItem,
        lpNewItem,
        text,
        popup_id_is_menu(uFlags, uIDNewItem),
    );
    with_menus(|m| {
        // No such item: FALSE, but SC_TASKLIST by command "exists" (Word 95's workaround in
        // NtUserThunkedMenuItemInfo).
        let Some(at) = find_item(m, hMenu, uPosition, uFlags, 0) else {
            return uPosition == SC_TASKLIST && uFlags & MF_BYPOSITION == 0;
        };
        set_item_info(m, at, &mii, text)
    })
}

/// win32u/menu.c get_menu_item_info into the caller's MENUITEMINFO (user32/menu.c
/// GetMenuItemInfoA/W copy cbSize bytes in and out). No such item: ERROR_MENU_ITEM_NOT_FOUND;
/// MIIM_TYPE with MIIM_STRING/FTYPE/BITMAP: ERROR_INVALID_PARAMETER. The string: as much as
/// fits cch (with its NUL), cch then the length copied; no buffer or cch 0: cch the full
/// length. hSubMenu is cleared unless MIIM_SUBMENU asks for it.
fn get_menu_item_info(ctx: &mut Context, h: u32, id: u32, bypos: bool, p: u32, wide: bool) -> bool {
    let call = if wide {
        "GetMenuItemInfoW"
    } else {
        "GetMenuItemInfoA"
    };
    let Some((mut mii, size)) = read_mii(ctx, p, call) else {
        return false;
    };
    let flags = if bypos { MF_BYPOSITION } else { 0 };
    let Some(item) = with_menus(|m| {
        let at = find_item(m, h, id, flags, 0)?;
        item_mut(m, at).map(|i| i.clone())
    }) else {
        crate::kernel32::set_last_error(ERROR_MENU_ITEM_NOT_FOUND);
        return false;
    };
    if mii.mask & MIIM_TYPE != 0 {
        if mii.mask & (MIIM_STRING | MIIM_FTYPE | MIIM_BITMAP) != 0 {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        mii.f_type = item.f_type & ITEM_TYPE_MASK;
        if item.bmp_item != 0 && !is_magic_bitmap(item.bmp_item) {
            mii.f_type |= MF_BITMAP;
        }
        mii.bmp_item = item.bmp_item;
        if mii.f_type & MF_BITMAP != 0 {
            mii.type_data = item.bmp_item;
            mii.cch = 0;
        } else if mii.f_type & (MF_OWNERDRAW | MF_SEPARATOR) != 0 {
            mii.type_data = 0;
            mii.cch = 0;
        }
    }
    if mii.mask & (MIIM_TYPE | MIIM_STRING) != 0 {
        let buf = mii.type_data;
        match &item.text {
            None => {
                if buf != 0 && mii.cch != 0 {
                    let nul: &[u8] = if wide { &[0, 0] } else { &[0] };
                    if !crate::guest::write_bytes(&mut ctx.memory, buf, nul) {
                        crate::guest::bad_pointer(call, buf);
                        return false;
                    }
                }
                mii.cch = 0;
            }
            Some(text) => {
                // (Code page 1252: one byte a character, so the A length is the W one.)
                let len = text.len() as u32;
                if buf != 0 && mii.cch != 0 {
                    let n = (len as usize).min(mii.cch.saturating_sub(1) as usize);
                    let head = text.get(..n).unwrap_or(&[]);
                    let bytes: Vec<u8> = if wide {
                        head.iter()
                            .flat_map(|c| c.to_le_bytes())
                            .chain([0, 0])
                            .collect()
                    } else {
                        head.iter()
                            .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
                            .chain([0])
                            .collect()
                    };
                    if !crate::guest::write_bytes(&mut ctx.memory, buf, &bytes) {
                        crate::guest::bad_pointer(call, buf);
                        return false;
                    }
                    // A substring copied: its length (cch - 1); else the string's.
                    mii.cch = if mii.cch <= len.saturating_add(1) {
                        mii.cch.saturating_sub(1)
                    } else {
                        len
                    };
                } else {
                    mii.cch = len;
                }
            }
        }
    }
    if mii.mask & MIIM_FTYPE != 0 {
        mii.f_type = item.f_type & ITEM_TYPE_MASK;
    }
    if mii.mask & MIIM_BITMAP != 0 {
        mii.bmp_item = item.bmp_item;
    }
    if mii.mask & MIIM_STATE != 0 {
        mii.f_state = item.f_state & ITEM_STATE_MASK;
    }
    if mii.mask & MIIM_ID != 0 {
        mii.id = item.id;
    }
    if mii.mask & MIIM_DATA != 0 {
        mii.data = item.data;
    }
    mii.submenu = if mii.mask & MIIM_SUBMENU != 0 {
        item.submenu
    } else {
        0
    };
    if mii.mask & MIIM_CHECKMARKS != 0 {
        mii.checked = item.checked;
        mii.unchecked = item.unchecked;
    }
    write_mii(ctx, p, size, &mii, call)
}

// provenance: wine-informed dlls/user32/menu.c GetMenuItemInfoA, dlls/win32u/menu.c get_menu_item_info (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c GetMenuItemInfoA (see get_menu_item_info).
#[win32_derive::dllexport(nolock)]
pub fn GetMenuItemInfoA(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPosition: bool,
    lpmii: u32,
) -> bool {
    get_menu_item_info(ctx, hmenu, item, fByPosition, lpmii, false)
}

// provenance: wine-informed dlls/user32/menu.c GetMenuItemInfoW, dlls/win32u/menu.c get_menu_item_info (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c GetMenuItemInfoW (see get_menu_item_info).
#[win32_derive::dllexport(nolock)]
pub fn GetMenuItemInfoW(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPosition: bool,
    lpmii: u32,
) -> bool {
    get_menu_item_info(ctx, hmenu, item, fByPosition, lpmii, true)
}

/// The normalized MENUITEMINFO of SetMenuItemInfo/InsertMenuItem and its MIIM_STRING text
/// (dwTypeData read as an A or W string; NULL: no text). None after the error is set.
fn read_set_info(ctx: &Context, p: u32, wide: bool, call: &str) -> Option<(Mii, Option<Vec<u16>>)> {
    let (mut mii, _) = read_mii(ctx, p, call)?;
    if !normalize(&mut mii) {
        return None;
    }
    let text = if mii.mask & MIIM_STRING != 0 && mii.type_data != 0 {
        super::guest_text(ctx, mii.type_data, !wide)
    } else {
        None
    };
    Some((mii, text))
}

/// A check-mark bitmap that isn't a bitmap (NtUserSetMenuItemInfo's get_gdi_object_type test).
fn not_bitmap(h: u32) -> bool {
    h != 0
        && !matches!(
            crate::gdi32::lock()
                .objects
                .get(crate::gdi32::HGDIOBJ::from_raw(h)),
            Some(crate::gdi32::Object::Bitmap(_))
        )
}

/// win32u/menu.c NtUserThunkedMenuItemInfo(NtUserSetMenuItemInfo): MIIM_CHECKMARKS with a
/// handle that isn't a bitmap is ERROR_INVALID_PARAMETER; no such item is FALSE (with no
/// error set) except SC_TASKLIST by command, which "exists" (TRUE, Word 95's workaround).
fn set_menu_item_info(ctx: &mut Context, h: u32, id: u32, bypos: bool, p: u32, wide: bool) -> bool {
    let call = if wide {
        "SetMenuItemInfoW"
    } else {
        "SetMenuItemInfoA"
    };
    let Some((mii, text)) = read_set_info(ctx, p, wide, call) else {
        return false;
    };
    if mii.mask & MIIM_CHECKMARKS != 0 && (not_bitmap(mii.checked) || not_bitmap(mii.unchecked)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let flags = if bypos { MF_BYPOSITION } else { 0 };
    with_menus(|m| match find_item(m, h, id, flags, 0) {
        Some(at) => set_item_info(m, at, &mii, text),
        None => id == SC_TASKLIST && !bypos,
    })
}

const SC_TASKLIST: u32 = 0xf130;

// provenance: wine-informed dlls/user32/menu.c SetMenuItemInfoA, dlls/win32u/menu.c set_menu_item_info (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c SetMenuItemInfoA (see set_menu_item_info).
#[win32_derive::dllexport(nolock)]
pub fn SetMenuItemInfoA(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPositon: bool,
    lpmii: u32,
) -> bool {
    set_menu_item_info(ctx, hmenu, item, fByPositon, lpmii, false)
}

// provenance: wine-informed dlls/user32/menu.c SetMenuItemInfoW, dlls/win32u/menu.c set_menu_item_info (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c SetMenuItemInfoW (see set_menu_item_info).
#[win32_derive::dllexport(nolock)]
pub fn SetMenuItemInfoW(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPositon: bool,
    lpmii: u32,
) -> bool {
    set_menu_item_info(ctx, hmenu, item, fByPositon, lpmii, true)
}

const MIM_MAXHEIGHT: u32 = 0x1;
const MIM_BACKGROUND: u32 = 0x2;
const MIM_HELPID: u32 = 0x4;
const MIM_MENUDATA: u32 = 0x8;
const MIM_STYLE: u32 = 0x10;
const MIM_APPLYTOSUBMENUS: u32 = 0x8000_0000;
/// sizeof(MENUINFO): cbSize, fMask, dwStyle, cyMax, hbrBack, dwContextHelpID, dwMenuData.
const MENUINFO_SIZE: u32 = 28;

/// Log that a 64-bit program's MENUINFO is refused (its size isn't MENUINFO_SIZE).
fn note_wide_menu_info(ctx: &Context) {
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "user32",
            "Get/SetMenuInfo: a 64-bit program's MENUINFO isn't read (error 87)"
        );
    }
}

/// win32u/menu.c set_menu_info: the fields fMask names; MIM_APPLYTOSUBMENUS sets them on every
/// popup below too. FALSE: no such menu.
fn set_menu_info(m: &mut Menus, h: u32, f: &[u32; 6], depth: u32) -> bool {
    let [mask, style, cy_max, hbr_back, help_id, menu_data] = *f;
    let Some(menu) = m.menus.get_mut(&h) else {
        return false;
    };
    if mask & MIM_BACKGROUND != 0 {
        menu.hbr_back = hbr_back;
    }
    if mask & MIM_HELPID != 0 {
        menu.help_id = help_id;
    }
    if mask & MIM_MAXHEIGHT != 0 {
        menu.cy_max = cy_max;
    }
    if mask & MIM_MENUDATA != 0 {
        menu.menu_data = menu_data;
    }
    if mask & MIM_STYLE != 0 {
        menu.style = style;
    }
    if mask & MIM_APPLYTOSUBMENUS != 0 && depth < MAX_MENU_DEPTH {
        let subs: Vec<u32> = menu
            .items
            .iter()
            .filter(|i| i.f_type & MF_POPUP != 0)
            .map(|i| i.submenu)
            .collect();
        for s in subs {
            set_menu_info(m, s, f, depth.saturating_add(1));
        }
    }
    true
}

// provenance: wine-informed dlls/user32/menu.c SetMenuInfo, dlls/win32u/menu.c NtUserThunkedMenuInfo (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c SetMenuInfo: no MENUINFO or a cbSize other than 28 is
/// ERROR_INVALID_PARAMETER; no such menu ERROR_INVALID_MENU_HANDLE (NtUserThunkedMenuInfo).
/// Menus aren't drawn here, so the style, background and height are only kept.
#[win32_derive::dllexport(nolock)]
pub fn SetMenuInfo(ctx: &mut Context, hmenu: HMENU, lpcmi: u32) -> bool {
    note_wide_menu_info(ctx);
    let Some(words) = (lpcmi != 0)
        .then(|| crate::guest::user_bytes(&ctx.memory, lpcmi, MENUINFO_SIZE as usize))
        .flatten()
        .map(|b| {
            let mut w = [0u32; 7];
            for (v, &c) in w.iter_mut().zip(b.as_chunks::<4>().0) {
                *v = u32::from_le_bytes(c);
            }
            w
        })
        .filter(|w| w[0] == MENUINFO_SIZE)
    else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let f = [words[1], words[2], words[3], words[4], words[5], words[6]];
    if !with_menus(|m| set_menu_info(m, hmenu, &f, 0)) {
        crate::kernel32::set_last_error(ERROR_INVALID_MENU_HANDLE);
        return false;
    }
    true
}

// provenance: wine-informed dlls/win32u/menu.c get_menu_info (LGPL-2.1-or-later)
/// Wine: dlls/win32u/menu.c get_menu_info: no MENUINFO, a cbSize other than 28 or no such
/// menu is ERROR_INVALID_PARAMETER; else the fields fMask names are filled in.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuInfo(ctx: &mut Context, hmenu: HMENU, lpcmi: u32) -> bool {
    note_wide_menu_info(ctx);
    let head = (lpcmi != 0)
        .then(|| crate::guest::user_bytes(&ctx.memory, lpcmi, 8))
        .flatten()
        .and_then(|b| b.as_chunks::<4>().0.first_chunk::<2>())
        .map(|&[size, mask]| (u32::from_le_bytes(size), u32::from_le_bytes(mask)));
    let vals = head.filter(|h| h.0 == MENUINFO_SIZE).and_then(|(_, mask)| {
        with_menus(|m| {
            m.menus.get(&hmenu).map(|menu| {
                (
                    mask,
                    [
                        menu.style,
                        menu.cy_max,
                        menu.hbr_back,
                        menu.help_id,
                        menu.menu_data,
                    ],
                )
            })
        })
    });
    let Some((mask, v)) = vals else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let bits = [
        MIM_STYLE,
        MIM_MAXHEIGHT,
        MIM_BACKGROUND,
        MIM_HELPID,
        MIM_MENUDATA,
    ];
    // MENUINFO: cbSize, fMask, then dwStyle, cyMax, hbrBack, dwContextHelpID, dwMenuData.
    let offsets = [8u32, 12, 16, 20, 24];
    for ((bit, val), off) in bits.iter().zip(v).zip(offsets) {
        if mask & bit != 0
            && !crate::guest::write_user(
                &mut ctx.memory,
                lpcmi.wrapping_add(off),
                &val.to_le_bytes(),
            )
        {
            crate::guest::bad_pointer("GetMenuInfo", lpcmi);
            return false;
        }
    }
    true
}

// provenance: wine-informed dlls/user32/menu.c GetMenuContextHelpId (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c GetMenuContextHelpId: GetMenuInfo's MIM_HELPID, 0 on failure.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuContextHelpId(_ctx: &mut Context, hmenu: HMENU) -> u32 {
    with_menus(|m| m.menus.get(&hmenu).map_or(0, |menu| menu.help_id))
}

// provenance: wine-informed dlls/win32u/menu.c NtUserSetMenuContextHelpId (LGPL-2.1-or-later)
/// Wine: dlls/win32u/menu.c NtUserSetMenuContextHelpId: FALSE (no error set) for no such menu.
#[win32_derive::dllexport(nolock)]
pub fn SetMenuContextHelpId(_ctx: &mut Context, hmenu: HMENU, id: u32) -> bool {
    let f = [MIM_HELPID, 0, 0, 0, id, 0];
    with_menus(|m| set_menu_info(m, hmenu, &f, 0))
}

/// win32u/menu.c NtUserThunkedMenuItemInfo(NtUserInsertMenuItem): insert_menu_item then
/// set_menu_item_info. No such menu: FALSE, except SC_TASKLIST by command (TRUE).
fn insert_menu_item(ctx: &mut Context, h: u32, pos: u32, bypos: bool, p: u32, wide: bool) -> bool {
    let call = if wide {
        "InsertMenuItemW"
    } else {
        "InsertMenuItemA"
    };
    let Some((mii, text)) = read_set_info(ctx, p, wide, call) else {
        return false;
    };
    let flags = if bypos { MF_BYPOSITION } else { 0 };
    if !is_menu(h) {
        return pos == SC_TASKLIST && !bypos;
    }
    insert(h, pos, flags, &mii, text)
}

// provenance: wine-informed dlls/user32/menu.c InsertMenuItemA, dlls/win32u/menu.c insert_menu_item (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c InsertMenuItemA (see insert_menu_item).
#[win32_derive::dllexport(nolock)]
pub fn InsertMenuItemA(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPosition: bool,
    lpmi: u32,
) -> bool {
    insert_menu_item(ctx, hmenu, item, fByPosition, lpmi, false)
}

// provenance: wine-informed dlls/user32/menu.c InsertMenuItemW, dlls/win32u/menu.c insert_menu_item (LGPL-2.1-or-later)
/// Wine: dlls/user32/menu.c InsertMenuItemW (see insert_menu_item).
#[win32_derive::dllexport(nolock)]
pub fn InsertMenuItemW(
    ctx: &mut Context,
    hmenu: HMENU,
    item: u32,
    fByPosition: bool,
    lpmi: u32,
) -> bool {
    insert_menu_item(ctx, hmenu, item, fByPosition, lpmi, true)
}

/// Wine: dlls/win32u/menu.c NtUserRemoveMenu: the item taken out (a popup's menu kept).
#[win32_derive::dllexport(nolock)]
pub fn RemoveMenu(_ctx: &mut Context, hMenu: HMENU, uPosition: u32, uFlags: u32) -> bool {
    with_menus(|m| {
        let Some((h, i)) = find_item(m, hMenu, uPosition, uFlags, 0) else {
            return false;
        };
        m.menus.get_mut(&h).is_some_and(|menu| {
            if i < menu.items.len() {
                menu.items.remove(i);
                true
            } else {
                false
            }
        })
    })
}

/// Wine: dlls/win32u/menu.c NtUserDeleteMenu: RemoveMenu, a popup's menu destroyed with it.
#[win32_derive::dllexport(nolock)]
pub fn DeleteMenu(_ctx: &mut Context, hMenu: HMENU, uPosition: u32, uFlags: u32) -> bool {
    with_menus(|m| {
        let Some((h, i)) = find_item(m, hMenu, uPosition, uFlags, 0) else {
            return false;
        };
        let Some(item) = m
            .menus
            .get_mut(&h)
            .and_then(|menu| (i < menu.items.len()).then(|| menu.items.remove(i)))
        else {
            return false;
        };
        if item.f_type & MF_POPUP != 0 {
            destroy_menu(m, item.submenu, 0);
        }
        true
    })
}

/// Wine: dlls/win32u/menu.c get_menu_item_count: -1 for a handle that isn't a menu.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuItemCount(_ctx: &mut Context, hMenu: HMENU) -> i32 {
    match with_menus(|m| m.menus.get(&hMenu).map(|menu| menu.items.len())) {
        Some(n) => i32::try_from(n).unwrap_or(i32::MAX),
        None => {
            crate::kernel32::set_last_error(ERROR_INVALID_MENU_HANDLE);
            -1
        }
    }
}

/// Wine: dlls/win32u/menu.c NtUserGetMenuItemID: the item's id at a position; -1 for a popup or
/// no such item.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuItemID(_ctx: &mut Context, hMenu: HMENU, nPos: i32) -> u32 {
    with_menus(|m| {
        let at = find_item(m, hMenu, nPos as u32, MF_BYPOSITION, 0)?;
        let item = item_mut(m, at)?;
        Some(if item.f_type & MF_POPUP != 0 {
            u32::MAX
        } else {
            item.id
        })
    })
    .unwrap_or(u32::MAX)
}

/// Wine: dlls/win32u/menu.c get_menu_state: a popup's (item count << 8) | its state and type's
/// low byte; another item's type | state; -1 for no such item.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuState(_ctx: &mut Context, hMenu: HMENU, uId: u32, uFlags: u32) -> u32 {
    with_menus(|m| {
        let at = find_item(m, hMenu, uId, uFlags, 0)?;
        let item = item_mut(m, at)?.clone();
        if item.f_type & MF_POPUP != 0 {
            let n = m.menus.get(&item.submenu)?.items.len() as u32;
            Some((n << 8) | ((item.f_state | item.f_type) & 0xff))
        } else {
            Some(item.f_type | item.f_state)
        }
    })
    .unwrap_or(u32::MAX)
}

const ERROR_MENU_ITEM_NOT_FOUND: u32 = 1456;

/// Wine: dlls/user32/menu.c SetMenuItemBitmaps: a non-zero handle that isn't a GDI bitmap
/// fails first (win32u/menu.c NtUserThunkedMenuItemInfo's NtUserSetMenuItemInfo check:
/// ERROR_INVALID_PARAMETER); no such item fails (get_menu_item_info:
/// ERROR_MENU_ITEM_NOT_FOUND); otherwise TRUE. Its MF_USECHECKBITMAPS
/// (0x200, the same bit as MFT_RADIOCHECK) is masked off by set_menu_item_info's
/// MENUITEMINFO_STATE_MASK, so the item's state is unchanged. The bitmaps are kept
/// (GetMenuItemInfo's MIIM_CHECKMARKS).
#[win32_derive::dllexport(nolock)]
pub fn SetMenuItemBitmaps(
    _ctx: &mut Context,
    hMenu: HMENU,
    uPosition: u32,
    uFlags: u32,
    hBitmapUnchecked: u32,
    hBitmapChecked: u32,
) -> bool {
    if not_bitmap(hBitmapUnchecked) || not_bitmap(hBitmapChecked) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let set = with_menus(|m| {
        let at = find_item(m, hMenu, uPosition, uFlags, 0)?;
        let item = item_mut(m, at)?;
        item.checked = hBitmapChecked;
        item.unchecked = hBitmapUnchecked;
        Some(())
    });
    if set.is_none() {
        crate::kernel32::set_last_error(ERROR_MENU_ITEM_NOT_FOUND);
        return false;
    }
    true
}

const TPM_NONOTIFY: u32 = 0x80;
const TPM_RETURNCMD: u32 = 0x100;
const WM_SETCURSOR: u32 = 0x0020;
const WM_INITMENU: u32 = 0x0116;
const WM_INITMENUPOPUP: u32 = 0x0117;
const WM_MENUSELECT: u32 = 0x011f;
const WM_UNINITMENUPOPUP: u32 = 0x0125;
const WM_ENTERMENULOOP: u32 = 0x0211;
const WM_EXITMENULOOP: u32 = 0x0212;
const HTCAPTION: u32 = 2;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// Wine: dlls/win32u/menu.c NtUserTrackPopupMenuEx, with the popup dismissed at once:
/// - A handle that isn't a menu fails (ERROR_INVALID_MENU_HANDLE), and so does an owner that
///   isn't a window (init_popup: ERROR_INVALID_WINDOW_HANDLE). Neither sends a message.
/// - init_tracking sends WM_ENTERMENULOOP(TRUE), WM_SETCURSOR(owner, HTCAPTION) and
///   WM_INITMENU, then WM_INITMENUPOPUP.
/// - track_menu's end for a dismissed popup sends WM_UNINITMENUPOPUP (its menu window is gone,
///   so NtUserTrackPopupMenuEx's own WM_UNINITMENUPOPUP doesn't fire) and then
///   WM_MENUSELECT(MAKEWPARAM(0, 0xffff), 0). It clears the last error and returns TRUE, or the
///   command (0) under TPM_RETURNCMD.
/// - exit_tracking sends WM_EXITMENULOOP(TRUE).
///
/// TPM_NONOTIFY leaves out WM_ENTERMENULOOP, WM_INITMENU, WM_INITMENUPOPUP and
/// WM_UNINITMENUPOPUP. Faked: the popup isn't shown or tracked, so the user can never pick an
/// item. The fake is kind "differs", which strict
/// mode accepts, since every call takes this path.
pub(crate) fn track_popup_menu(ctx: &mut Context, hmenu: u32, flags: u32, hwnd: u32) -> u32 {
    const ERROR_POPUP_ALREADY_ACTIVE: u32 = 1446;
    if !is_menu(hmenu) {
        crate::kernel32::set_last_error(ERROR_INVALID_MENU_HANDLE);
        return 0;
    }
    // A menu already being tracked (its popup window exists in Wine): FALSE with
    // ERROR_POPUP_ALREADY_ACTIVE, as a TrackPopupMenu from the owner's WM_ENTERMENULOOP gets.
    if !active_popups().insert(hmenu) {
        crate::kernel32::set_last_error(ERROR_POPUP_ALREADY_ACTIVE);
        return 0;
    }
    let r = track_active_popup(ctx, hmenu, flags, hwnd);
    active_popups().remove(&hmenu);
    r
}

/// The menus TrackPopupMenu is tracking now.
static ACTIVE_POPUPS: Mutex<std::collections::BTreeSet<u32>> =
    Mutex::new(std::collections::BTreeSet::new());

fn active_popups() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<u32>> {
    ACTIVE_POPUPS.lock().unwrap_or_else(|e| e.into_inner())
}

fn track_active_popup(ctx: &mut Context, hmenu: u32, flags: u32, hwnd: u32) -> u32 {
    if !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    let notify = flags & TPM_NONOTIFY == 0;
    // send_to_window: the legacy host window has no WndInfo but gets messages too.
    let send = super::wnd::send_to_window;
    if notify {
        send(ctx, hwnd, WM_ENTERMENULOOP, 1, 0);
    }
    send(ctx, hwnd, WM_SETCURSOR, hwnd, HTCAPTION);
    if notify {
        send(ctx, hwnd, WM_INITMENU, hmenu, 0);
        send(ctx, hwnd, WM_INITMENUPOPUP, hmenu, 0);
    }
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "TrackPopupMenu: the menu isn't shown; it is dismissed at once (no command)"
    );
    // An empty popup: track_menu returns FALSE before its loop (no WM_MENUSELECT); its menu
    // window still exists, so NtUserTrackPopupMenuEx sends WM_UNINITMENUPOPUP after
    // exit_tracking's WM_EXITMENULOOP. Wine: dlls/win32u/menu.c track_menu, test_emptypopup.
    // The last error is NO_ERROR, as test_menu_trackpopupmenu's empty-menu call accepts.
    let empty = with_menus(|m| m.menus.get(&hmenu).is_none_or(|x| x.items.is_empty()));
    if empty {
        send(ctx, hwnd, WM_EXITMENULOOP, 1, 0);
        if notify {
            send(ctx, hwnd, WM_UNINITMENUPOPUP, hmenu, 0);
        }
        crate::kernel32::set_last_error(0);
        return 0;
    }
    if is_menu(hmenu) && super::wnd::is_window(hwnd) {
        if notify {
            // MAKELPARAM(0, IS_SYSTEM_MENU): a popup is never the system menu.
            send(ctx, hwnd, WM_UNINITMENUPOPUP, hmenu, 0);
        }
        send(ctx, hwnd, WM_MENUSELECT, 0xffff_0000, 0);
    }
    send(ctx, hwnd, WM_EXITMENULOOP, 1, 0);
    crate::kernel32::set_last_error(0);
    u32::from(flags & TPM_RETURNCMD == 0)
}

/// Wine: dlls/win32u/menu.c get_sub_menu: the popup at a position, else 0.
#[win32_derive::dllexport(nolock)]
pub fn GetSubMenu(_ctx: &mut Context, hMenu: HMENU, nPos: i32) -> HMENU {
    with_menus(|m| {
        let at = find_item(m, hMenu, nPos as u32, MF_BYPOSITION, 0)?;
        let item = item_mut(m, at)?;
        Some(if item.f_type & MF_POPUP != 0 {
            item.submenu
        } else {
            0
        })
    })
    .unwrap_or(0)
}

/// Wine: dlls/win32u/menu.c NtUserCheckMenuItem: MF_CHECKED set or cleared; the previous
/// MF_CHECKED; -1 for no such item.
#[win32_derive::dllexport(nolock)]
pub fn CheckMenuItem(_ctx: &mut Context, hMenu: HMENU, uIDCheckItem: u32, uCheck: u32) -> u32 {
    with_menus(|m| {
        let at = find_item(m, hMenu, uIDCheckItem, uCheck, 0)?;
        let item = item_mut(m, at)?;
        let old = item.f_state & MF_CHECKED;
        if uCheck & MF_CHECKED != 0 {
            item.f_state |= MF_CHECKED;
        } else {
            item.f_state &= !MF_CHECKED;
        }
        Some(old)
    })
    .unwrap_or(u32::MAX)
}

/// Wine: dlls/win32u/menu.c NtUserEnableMenuItem: MF_GRAYED and MF_DISABLED set from the flags;
/// the previous two; -1 for no such item.
#[win32_derive::dllexport(nolock)]
pub fn EnableMenuItem(_ctx: &mut Context, hMenu: HMENU, uIDEnableItem: u32, uEnable: u32) -> u32 {
    with_menus(|m| {
        let at = find_item(m, hMenu, uIDEnableItem, uEnable, 0)?;
        let item = item_mut(m, at)?;
        let old = item.f_state & (MF_GRAYED | MF_DISABLED);
        item.f_state ^= (old ^ uEnable) & (MF_GRAYED | MF_DISABLED);
        Some(old)
    })
    .unwrap_or(u32::MAX)
}

/// HiliteMenuItem. Wine: dlls/win32u/menu.c NtUserHiliteMenuItem (find_menu_item, then
/// select_item); Windows, per dlls/user32/tests/menu.c test_menu_hilitemenuitem's todo_wine
/// rows (Microsoft's behaviour wins): no window fails with ERROR_INVALID_WINDOW_HANDLE and no
/// menu with ERROR_INVALID_MENU_HANDLE; otherwise TRUE, the item found (if any) getting
/// MF_HILITE set by MF_HILITE and cleared without it. Wine's select_item, which leaves an
/// unshown menu alone and moves the focus, isn't followed: menus aren't drawn here.
#[win32_derive::dllexport(nolock)]
pub fn HiliteMenuItem(
    _ctx: &mut Context,
    hWnd: HWND,
    hMenu: HMENU,
    uIDHiliteItem: u32,
    uHilite: u32,
) -> bool {
    const MF_HILITE: u32 = 0x80;
    if !super::wnd::is_window(hWnd.to_raw()) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    if !is_menu(hMenu) {
        crate::kernel32::set_last_error(ERROR_INVALID_MENU_HANDLE);
        return false;
    }
    with_menus(|m| {
        let at = find_item(m, hMenu, uIDHiliteItem, uHilite, 0)?;
        let item = item_mut(m, at)?;
        if uHilite & MF_HILITE != 0 {
            item.f_state |= MF_HILITE;
        } else {
            item.f_state &= !MF_HILITE;
        }
        // Wine: NtUserHiliteMenuItem -> select_item draws the item's menu, laying a stale bar
        // out first (calc_menu_bar_size when !menu->Height).
        if let Some(menu) = m.menus.get_mut(&at.0) {
            menu.stale = false;
        }
        Some(())
    });
    true
}

/// CheckMenuRadioItem. Wine: dlls/user32/menu.c CheckMenuRadioItem, dlls/win32u/menu.c
/// check_menu_radio_item: each item first..=last found (by command or position) on the same
/// menu as the first one found; the checked one gets MFT_RADIOCHECK and MFS_CHECKED, the others
/// lose MFS_CHECKED (keeping MFT_RADIOCHECK, as Windows does); separators are left alone. TRUE
/// when the checked one was reached.
#[win32_derive::dllexport(nolock)]
pub fn CheckMenuRadioItem(
    _ctx: &mut Context,
    hmenu: HMENU,
    first: u32,
    last: u32,
    check: u32,
    flags: u32,
) -> bool {
    with_menus(|m| {
        let mut first_menu = None;
        let mut done = false;
        let mut i = first;
        while i <= last {
            if let Some(at) = find_item(m, hmenu, i, flags, 0) {
                if *first_menu.get_or_insert(at.0) == at.0 {
                    if let Some(item) = item_mut(m, at) {
                        if item.f_type & MF_SEPARATOR == 0 {
                            if i == check {
                                item.f_type |= MFT_RADIOCHECK;
                                item.f_state |= MF_CHECKED;
                                done = true;
                            } else {
                                item.f_state &= !MF_CHECKED;
                            }
                        }
                    }
                }
            }
            if i == u32::MAX {
                break;
            }
            i = i.wrapping_add(1);
        }
        done
    })
}

/// GetMenuString's copy (win32u/menu.c get_menu_item_info, MIIM_STRING): with a buffer, at most
/// cch - 1 characters and a NUL, and the length copied; without one (or cch 0), the text's
/// length. 0 for no such item or no text.
fn get_menu_string(
    ctx: &mut Context,
    h: u32,
    item: u32,
    buf: u32,
    cch: i32,
    flags: u32,
    wide: bool,
) -> i32 {
    let Some(text) = with_menus(|m| {
        let at = find_item(m, h, item, flags, 0)?;
        Some(item_mut(m, at)?.text.clone())
    }) else {
        return 0;
    };
    let cch = u32::try_from(cch).unwrap_or(0);
    let Some(text) = text else {
        if buf != 0 && cch != 0 {
            let _ =
                crate::guest::write_bytes(&mut ctx.memory, buf, if wide { &[0, 0] } else { &[0] });
        }
        return 0;
    };
    let len = text.len();
    if buf == 0 || cch == 0 {
        return i32::try_from(len).unwrap_or(i32::MAX);
    }
    let n = len.min(cch.saturating_sub(1) as usize);
    let head = text.get(..n).unwrap_or(&[]);
    let mut bytes: Vec<u8> = if wide {
        head.iter()
            .flat_map(|c| c.to_le_bytes())
            .chain([0, 0])
            .collect()
    } else {
        head.iter()
            .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
            .chain([0])
            .collect()
    };
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &bytes) {
        bytes.clear();
        crate::guest::bad_pointer("GetMenuString", buf);
        return 0;
    }
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// Wine: dlls/user32/menu.c GetMenuStringA (get_menu_item_info with MIIM_STRING).
#[win32_derive::dllexport(nolock)]
pub fn GetMenuStringA(
    ctx: &mut Context,
    hMenu: HMENU,
    uIDItem: u32,
    lpString: u32,
    cchMax: i32,
    flags: u32,
) -> i32 {
    get_menu_string(ctx, hMenu, uIDItem, lpString, cchMax, flags, false)
}

/// Wine: dlls/user32/menu.c GetMenuStringW.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuStringW(
    ctx: &mut Context,
    hMenu: HMENU,
    uIDItem: u32,
    lpString: u32,
    cchMax: i32,
    flags: u32,
) -> i32 {
    get_menu_string(ctx, hMenu, uIDItem, lpString, cchMax, flags, true)
}

/// win32u/menu.c is_win_menu_disallowed: a child window (WS_CHILD without WS_POPUP) has no menu.
fn menu_disallowed(ctx: &mut Context, hwnd: HWND) -> bool {
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    super::GetWindowLongA(ctx, hwnd, -16) & (WS_CHILD | WS_POPUP) == WS_CHILD
}

/// Wine: dlls/user32/menu.c GetMenu: the window's GWLP_ID, which holds a top-level window's
/// menu.
#[win32_derive::dllexport(nolock)]
pub fn GetMenu(ctx: &mut Context, hWnd: HWND) -> HMENU {
    if super::wnd::with_window(hWnd, |_| ()).is_none() {
        // The legacy host window (no WndInfo): SetMenu's record, while it is a window.
        if !super::wnd::is_window(hWnd.to_raw()) {
            return 0;
        }
        return HOST_MENUS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hWnd.to_raw())
            .copied()
            .unwrap_or(0);
    }
    super::GetWindowLongA(ctx, hWnd, -12)
}

/// Menus SetMenu gave windows without a WndInfo (the legacy host window), whose GWLP_ID
/// SetWindowLong can't hold.
static HOST_MENUS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// The legacy host window's CreateWindowEx (no WndInfo): as win32u/window.c
/// NtUserCreateWindowEx, a window that isn't a child takes hMenu as its menu, and one that isn't
/// a menu fails the creation (ERROR_INVALID_MENU_HANDLE): Err.
pub(crate) fn host_create_menu(style: u32, hmenu: u32) -> Result<u32, ()> {
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    if style & (WS_CHILD | WS_POPUP) == WS_CHILD || hmenu == 0 {
        return Ok(0);
    }
    if !is_menu(hmenu) {
        crate::kernel32::set_last_error(1401);
        return Err(());
    }
    Ok(hmenu)
}

/// The legacy host window `hwnd` made with `menu` (host_create_menu's); none: its record goes.
pub(crate) fn set_host_menu(hwnd: u32, menu: u32) {
    let mut m = HOST_MENUS.lock().unwrap_or_else(|e| e.into_inner());
    if menu == 0 {
        m.remove(&hwnd);
    } else {
        m.insert(hwnd, menu);
    }
}

const SC_SIZE: u32 = 0xf000;
const SC_MOVE: u32 = 0xf010;
const SC_MINIMIZE: u32 = 0xf020;
const SC_MAXIMIZE: u32 = 0xf030;
const SC_CLOSE: u32 = 0xf060;
const SC_RESTORE: u32 = 0xf120;
const HBMMENU_POPUP_CLOSE: u32 = 8;
const HBMMENU_POPUP_RESTORE: u32 = 9;
const HBMMENU_POPUP_MAXIMIZE: u32 = 10;
const HBMMENU_POPUP_MINIMIZE: u32 = 11;
const MNS_CHECKORBMP: u32 = 0x0400_0000;

/// Each window's system menu (Wine's WND hSysMenu): the MF_SYSMENU menu whose one item is the
/// popup GetSystemMenu returns.
static SYS_MENUS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

fn sys_menus() -> std::sync::MutexGuard<'static, BTreeMap<u32, u32>> {
    SYS_MENUS.lock().unwrap_or_else(|e| e.into_inner())
}

// provenance: wine-data dlls/user32/user32.rc SYSMENU/SYSMENUMDI (fact: Windows' system menu
// items and command ids), wine-informed dlls/win32u/menu.c copy_sys_popup (LGPL-2.1-or-later)
/// win32u/menu.c copy_sys_popup: the default system popup (Windows' items: Restore, Move, Size,
/// Minimize, Maximize, a separator, Close, whose accelerator is Ctrl+F4 for an MDI child),
/// MF_SYSMENU, style MNS_CHECKORBMP, the HBMMENU_POPUP_* bitmaps on Close, Restore, Maximize
/// and Minimize, Close the default item.
fn copy_sys_popup(mdi: bool) -> u32 {
    let popup = create_menu(true);
    let close = if mdi {
        "&Close\tCtrl+F4"
    } else {
        "&Close\tAlt+F4"
    };
    let items: [(u32, Option<&str>); 7] = [
        (SC_RESTORE, Some("&Restore")),
        (SC_MOVE, Some("&Move")),
        (SC_SIZE, Some("&Size")),
        (SC_MINIMIZE, Some("Mi&nimize")),
        (SC_MAXIMIZE, Some("Ma&ximize")),
        (0, None),
        (SC_CLOSE, Some(close)),
    ];
    for (id, text) in items {
        let flags = if text.is_none() { MF_SEPARATOR } else { 0 };
        let text = text.map(|t| t.encode_utf16().collect());
        let (mii, text) = mnu2mnuii(flags, id, 0, text, false);
        insert(popup, u32::MAX, MF_BYPOSITION, &mii, text);
    }
    with_menus(|m| {
        if let Some(menu) = m.menus.get_mut(&popup) {
            menu.sys = true;
            menu.style = MNS_CHECKORBMP;
            for item in &mut menu.items {
                item.bmp_item = match item.id {
                    SC_CLOSE => HBMMENU_POPUP_CLOSE,
                    SC_RESTORE => HBMMENU_POPUP_RESTORE,
                    SC_MAXIMIZE => HBMMENU_POPUP_MAXIMIZE,
                    SC_MINIMIZE => HBMMENU_POPUP_MINIMIZE,
                    _ => item.bmp_item,
                };
                if item.id == SC_CLOSE {
                    item.f_state |= MFS_DEFAULT;
                }
            }
        }
    });
    popup
}

// provenance: wine-informed dlls/win32u/menu.c get_sys_menu (LGPL-2.1-or-later)
/// win32u/menu.c get_sys_menu: an MF_SYSMENU menu holding the system popup (`popup`, else a
/// fresh copy_sys_popup) as its one MF_SYSMENU | MF_POPUP item; a CS_NOCLOSE class loses
/// Close.
fn get_sys_menu(ctx: &mut Context, hwnd: HWND, popup: u32) -> u32 {
    const GWL_EXSTYLE: i32 = -20;
    const GCL_STYLE: i32 = -26;
    const WS_EX_MDICHILD: u32 = 0x40;
    const CS_NOCLOSE: u32 = 0x200;
    let outer = create_menu(false);
    let popup = if popup != 0 {
        popup
    } else {
        copy_sys_popup(super::GetWindowLongA(ctx, hwnd, GWL_EXSTYLE) & WS_EX_MDICHILD != 0)
    };
    if super::GetClassLongA(ctx, hwnd, GCL_STYLE) & CS_NOCLOSE != 0 {
        super::DeleteMenu(ctx, popup, SC_CLOSE, 0);
    }
    let mii = Mii {
        mask: MIIM_STATE | MIIM_ID | MIIM_FTYPE | MIIM_SUBMENU,
        f_type: MF_SYSMENU | MF_POPUP,
        id: popup,
        submenu: popup,
        ..Mii::default()
    };
    insert(
        outer,
        u32::MAX,
        MF_SYSMENU | MF_POPUP | MF_BYPOSITION,
        &mii,
        None,
    );
    with_menus(|m| {
        if let Some(menu) = m.menus.get_mut(&outer) {
            menu.sys = true;
            if let Some(item) = menu.items.first_mut() {
                item.f_type = MF_SYSMENU | MF_POPUP;
                item.f_state = 0;
            }
        }
        if let Some(menu) = m.menus.get_mut(&popup) {
            menu.sys = true;
        }
    });
    outer
}

// provenance: wine-informed dlls/win32u/menu.c NtUserGetSystemMenu (LGPL-2.1-or-later)
/// Wine: dlls/win32u/menu.c NtUserGetSystemMenu: `bRevert` destroys the window's system menu;
/// a window with WS_SYSMENU and none gets one (get_sys_menu); the result is its popup, or 0
/// for a revert or no window.
#[win32_derive::dllexport(nolock)]
pub fn GetSystemMenu(ctx: &mut Context, hWnd: HWND, bRevert: bool) -> HMENU {
    const WS_SYSMENU: u32 = 0x0008_0000;
    if super::wnd::with_window(hWnd, |_| ()).is_none() {
        return 0;
    }
    let hwnd = hWnd.to_raw();
    let mut sys = sys_menus().get(&hwnd).copied().unwrap_or(0);
    if sys != 0 && bRevert {
        DestroyMenu(ctx, sys);
        sys_menus().remove(&hwnd);
        sys = 0;
    }
    if sys == 0 && super::GetWindowLongA(ctx, hWnd, -16) & WS_SYSMENU != 0 {
        sys = get_sys_menu(ctx, hWnd, 0);
        sys_menus().insert(hwnd, sys);
    }
    if bRevert || sys == 0 {
        return 0;
    }
    GetSubMenu(ctx, sys, 0)
}

// provenance: wine-informed dlls/win32u/menu.c NtUserSetSystemMenu (LGPL-2.1-or-later)
/// Wine: dlls/win32u/menu.c NtUserSetSystemMenu: the window's system menu replaced by one
/// holding `hMenu` (get_sys_menu); FALSE for no window.
#[win32_derive::dllexport(nolock)]
pub fn SetSystemMenu(ctx: &mut Context, hWnd: HWND, hMenu: HMENU) -> bool {
    if super::wnd::with_window(hWnd, |_| ()).is_none() {
        return false;
    }
    let hwnd = hWnd.to_raw();
    let old = sys_menus().remove(&hwnd);
    if let Some(old) = old {
        DestroyMenu(ctx, old);
    }
    let sys = get_sys_menu(ctx, hWnd, hMenu);
    sys_menus().insert(hwnd, sys);
    true
}

/// A destroyed window's menus: the host menu entry dropped and its system menu destroyed
/// (Wine: dlls/win32u/window.c free_window_handle, NtUserDestroyMenu of hSysMenu).
pub(crate) fn window_destroyed(ctx: &mut Context, hwnd: u32) {
    set_host_menu(hwnd, 0);
    let sys = sys_menus().remove(&hwnd);
    if let Some(sys) = sys {
        DestroyMenu(ctx, sys);
    }
}

/// Wine: dlls/win32u/menu.c NtUserSetMenu (set_window_menu): FALSE for a handle that isn't a
/// menu or a child window; else the menu becomes the window's (GWLP_ID). TRUE.
#[win32_derive::dllexport(nolock)]
pub fn SetMenu(ctx: &mut Context, hWnd: HWND, hMenu: HMENU) -> bool {
    if hMenu != 0 && !is_menu(hMenu) {
        return false;
    }
    if !super::wnd::is_window(hWnd.to_raw()) || menu_disallowed(ctx, hWnd) {
        return false;
    }
    if super::wnd::with_window(hWnd, |_| ()).is_none() {
        HOST_MENUS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hWnd.to_raw(), hMenu);
        return true;
    }
    super::SetWindowLongA(ctx, hWnd, -12, hMenu);
    // (The SWP_FRAMECHANGED below lays the bar out: Wine's WM_NCCALCSIZE get_menu_bar_height.)
    lay_out(hMenu);
    // Wine: dlls/win32u/menu.c NtUserSetMenu: SetWindowPos(NOSIZE|NOMOVE|NOACTIVATE|NOZORDER|
    // FRAMECHANGED), so the client area is recomputed with (or without) the bar, the host canvas
    // refit to it and the position messages sent (issue 1697: ClientToScreen uses it).
    const SWP_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x10 | 0x20;
    super::SetWindowPos(ctx, hWnd, 0, 0, 0, 0, 0, SWP_FLAGS);
    true
}

/// Wine: dlls/win32u/menu.c NtUserDrawMenuBar: FALSE for a handle that isn't a window; TRUE
/// for a child window (it has no menu); else the frame is redrawn (SetWindowPos
/// SWP_FRAMECHANGED: there is no frame here).
#[win32_derive::dllexport(nolock)]
pub fn DrawMenuBar(ctx: &mut Context, hWnd: HWND) -> bool {
    if !super::wnd::is_window(hWnd.to_raw()) {
        return false;
    }
    // (Its SWP_FRAMECHANGED lays the window's bar out again: WM_NCCALCSIZE get_menu_bar_height.)
    let menu = GetMenu(ctx, hWnd);
    if menu != 0 {
        lay_out(menu);
    }
    true
}

/// The default check mark's size: MAKELONG(SM_CXMENUCHECK, SM_CYMENUCHECK). Wine:
/// dlls/user32/menu.c GetMenuCheckMarkDimensions.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuCheckMarkDimensions(ctx: &mut Context) -> u32 {
    const SM_CXMENUCHECK: u32 = 71;
    const SM_CYMENUCHECK: u32 = 72;
    let cx = super::GetSystemMetrics(ctx, SM_CXMENUCHECK) as u32 & 0xffff;
    let cy = super::GetSystemMetrics(ctx, SM_CYMENUCHECK) as u32 & 0xffff;
    cx | (cy << 16)
}

/// GetMenuItemRect: an item's place on the screen (menubar.rs lays out a window's bar; a popup,
/// never shown here, has an empty rect at the client area's origin). FALSE for a null rect
/// pointer or no such item. Wine: dlls/win32u/menu.c NtUserGetMenuItemRect.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuItemRect(
    ctx: &mut Context,
    hWnd: HWND,
    hMenu: HMENU,
    uItem: u32,
    lprcItem: Ptr<RECT>,
) -> bool {
    if lprcItem.addr == 0 {
        return false;
    }
    // Wine: NtUserGetMenuItemRect -> update_invalid_menu_bar_layout.
    lay_out(hMenu);
    let Some(r) = super::menubar::item_screen_rect(ctx, hWnd.to_raw(), hMenu, uItem) else {
        return false;
    };
    if lprcItem.write(&mut ctx.memory, r).is_none() {
        crate::guest::bad_pointer("GetMenuItemRect", lprcItem.addr);
        return false;
    }
    true
}

/// GetMenuBarInfo: a window's menu bar (OBJID_MENU) or system menu (OBJID_SYSMENU): rcBar is the
/// whole bar for item 0 (Windows' rect: the first item's left and top, the window's right less
/// the same margin), else item n - 1's; hMenu; no menu window and no focus here. FALSE: no such
/// menu, item out of range (the error untouched), cbSize not sizeof(MENUBARINFO)
/// (ERROR_INVALID_PARAMETER), OBJID_CLIENT on a window that isn't a popup menu's
/// (ERROR_INVALID_MENU_HANDLE; ERROR_INVALID_WINDOW_HANDLE for no window).
/// Wine: dlls/win32u/menu.c NtUserGetMenuBarInfo.
#[win32_derive::dllexport(nolock)]
pub fn GetMenuBarInfo(
    ctx: &mut Context,
    hwnd: HWND,
    idObject: i32,
    idItem: i32,
    pmbi: u32,
) -> bool {
    const OBJID_SYSMENU: i32 = -1;
    const OBJID_MENU: i32 = -3;
    const OBJID_CLIENT: i32 = -4;
    const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const MENUBARINFO_SIZE: u32 = 32;
    let hmenu = match idObject {
        OBJID_CLIENT => {
            // No popup menu windows here (popups aren't shown).
            crate::kernel32::set_last_error(if super::wnd::is_window(hwnd.to_raw()) {
                ERROR_INVALID_MENU_HANDLE
            } else {
                ERROR_INVALID_WINDOW_HANDLE
            });
            return false;
        }
        OBJID_MENU => GetMenu(ctx, hwnd),
        OBJID_SYSMENU => GetSystemMenu(ctx, hwnd, false),
        _ => return false,
    };
    if hmenu == 0 {
        return false;
    }
    let Some(size) = Ptr::<u32>::new(pmbi).read(&ctx.memory) else {
        crate::guest::bad_pointer("GetMenuBarInfo", pmbi);
        return false;
    };
    if size != MENUBARINFO_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(bar) = super::menubar::bar_rect(ctx, hwnd.to_raw(), hmenu, idItem) else {
        return false;
    };
    // MENUBARINFO: cbSize, rcBar, hMenu, hwndMenu, fBarFocused/fFocused bits.
    let ok = Ptr::<RECT>::new(pmbi.wrapping_add(4))
        .write(&mut ctx.memory, bar)
        .is_some()
        && Ptr::<[u32; 3]>::new(pmbi.wrapping_add(20))
            .write(&mut ctx.memory, [hmenu, 0, 0])
            .is_some();
    if !ok {
        crate::guest::bad_pointer("GetMenuBarInfo", pmbi);
    }
    ok
}

/// MenuItemFromPoint: the position of the item of `hWnd`'s bar `hMenu` under a screen point, or
/// -1 (a popup isn't shown here: -1). Wine: dlls/win32u/menu.c NtUserMenuItemFromPoint.
#[win32_derive::dllexport(nolock)]
pub fn MenuItemFromPoint(ctx: &mut Context, hWnd: HWND, hMenu: HMENU, pt: u64) -> i32 {
    let (x, y) = crate::point_xy(pt);
    // Wine: find_item_by_coords -> update_invalid_menu_bar_layout.
    lay_out(hMenu);
    super::menubar::item_from_point(ctx, hWnd.to_raw(), hMenu, x, y)
}

/// user32/menu.c MENU_ParseResource: a standard menu template's items (flags, an id unless a
/// popup, a NUL-terminated UTF-16 name), popups recursively, up to MF_END. The bytes after.
fn word(r: &[u8]) -> Option<(u16, &[u8])> {
    let (w, r) = r.split_first_chunk::<2>()?;
    Some((u16::from_le_bytes(*w), r))
}

fn parse_menu(data: &[u8], hmenu: u32, depth: u32) -> Option<&[u8]> {
    let mut rest = data;
    loop {
        let (flags, r) = word(rest)?;
        let flags = u32::from(flags);
        let end = flags & MF_END != 0;
        let flags = flags & !MF_END;
        let (id, r) = if flags & MF_POPUP == 0 {
            let (id, r) = word(r)?;
            (u32::from(id), r)
        } else {
            (0, r)
        };
        let mut text = Vec::new();
        let mut r = r;
        loop {
            let (c, next) = word(r)?;
            r = next;
            if c == 0 {
                break;
            }
            text.push(c);
        }
        rest = r;
        if flags & MF_POPUP != 0 {
            if depth >= MAX_MENU_DEPTH {
                return None;
            }
            let sub = create_menu(true);
            rest = parse_menu(rest, sub, depth.saturating_add(1))?;
            let (mii, text) = mnu2mnuii(flags, sub, 0, Some(text), true);
            insert(hmenu, u32::MAX, flags | MF_BYPOSITION, &mii, text);
        } else {
            let text = (!text.is_empty()).then_some(text);
            let (mii, text) = mnu2mnuii(flags, id, 0, text, false);
            insert(hmenu, u32::MAX, flags | MF_BYPOSITION, &mii, text);
        }
        if end {
            return Some(rest);
        }
    }
}

/// Wine: dlls/user32/menu.c LoadMenuIndirectW: a version 0 template (its header offset skipped)
/// as a new menu; 0 if it is cut short. An extended (version 1) template isn't read: 0 (faked:
/// Wine's MENUEX_ParseResource reads it).
fn load_menu_template(data: &[u8]) -> HMENU {
    let Some((head, _)) = data.split_first_chunk::<4>() else {
        return 0;
    };
    let version = u16::from_le_bytes([head[0], head[1]]);
    let offset = usize::from(u16::from_le_bytes([head[2], head[3]]));
    if version != 0 {
        crate::faked::faked!(
            "user32",
            "LoadMenu: an extended (MENUEX) template isn't read"
        );
        return 0;
    }
    let Some(items) = data.get(4usize.saturating_add(offset)..) else {
        return 0;
    };
    let h = create_menu(false);
    if parse_menu(items, h, 0).is_none() {
        with_menus(|m| destroy_menu(m, h, 0));
        return 0;
    }
    h
}

/// The id a "#..." resource name gives: Wine's get_res_nameW, RtlUnicodeStringToInteger(base
/// 10): leading white space and a sign skipped, digits up to the first non-digit (none: 0), the
/// value wrapping as a ULONG (a minus negates it); a value with a high word is None
/// (ERROR_INVALID_PARAMETER).
fn res_id(digits: &[u16]) -> Option<u32> {
    let mut it = digits
        .iter()
        .copied()
        .skip_while(|&c| c <= u16::from(b' '))
        .peekable();
    let mut negative = false;
    if let Some(&c) = it.peek() {
        if c == u16::from(b'-') || c == u16::from(b'+') {
            negative = c == u16::from(b'-');
            it.next();
        }
    }
    let mut value = 0u32;
    for c in it {
        let Some(d) = char::from_u32(u32::from(c)).and_then(|ch| ch.to_digit(10)) else {
            break;
        };
        value = value.wrapping_mul(10).wrapping_add(d);
    }
    if negative {
        value = value.wrapping_neg();
    }
    (value >> 16 == 0).then_some(value)
}

fn load_menu(ctx: &mut Context, hinstance: u32, name: u32, wide: bool) -> HMENU {
    const RT_MENU: u32 = 4;
    let units;
    let name = if name < 0x1_0000 {
        exe::ResourceName::Id(name)
    } else {
        let Some(s) = super::guest_text(ctx, name, !wide) else {
            return 0;
        };
        // A string name as the loader takes it: "#123" is the id 123, anything else matches
        // without regard to case (Wine: dlls/kernelbase/loader.c get_res_nameW, '#' with
        // RtlUnicodeStringToInteger, else RtlUpcaseUnicodeString).
        if s.first() == Some(&u16::from(b'#')) {
            match res_id(s.get(1..).unwrap_or(&[])) {
                Some(id) => exe::ResourceName::Id(id),
                None => {
                    crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
                    return 0;
                }
            }
        } else {
            units = s
                .iter()
                .map(|&c| {
                    // Only a one-to-one mapping (RtlUpcaseUnicodeString maps unit for unit).
                    char::from_u32(u32::from(c))
                        .map(char::to_uppercase)
                        .filter(|u| u.len() == 1)
                        .and_then(|mut u| u.next())
                        .and_then(|ch| u16::try_from(u32::from(ch)).ok())
                        .unwrap_or(c)
                })
                .collect::<Vec<u16>>();
            exe::ResourceName::Name(widestring::U16Str::from_slice(&units))
        }
    };
    let data = crate::kernel32::lock()
        .find_resource_in(ctx, hinstance, exe::ResourceName::Id(RT_MENU), name)
        .map(|d| d.to_vec());
    match data {
        Some(d) => load_menu_template(&d),
        None => {
            crate::kernel32::set_last_error(1814); // ERROR_RESOURCE_NAME_NOT_FOUND
            0
        }
    }
}

/// Wine: dlls/user32/menu.c LoadMenuA: FindResource(RT_MENU), then LoadMenuIndirect; 0 if
/// there's no such resource.
#[win32_derive::dllexport(nolock)]
pub fn LoadMenuA(ctx: &mut Context, hInstance: u32, lpMenuName: u32) -> HMENU {
    load_menu(ctx, hInstance, lpMenuName, false)
}

/// Wine: dlls/user32/menu.c LoadMenuW.
#[win32_derive::dllexport(nolock)]
pub fn LoadMenuW(ctx: &mut Context, hInstance: u32, lpMenuName: u32) -> HMENU {
    load_menu(ctx, hInstance, lpMenuName, true)
}

/// Wine: dlls/user32/menu.c LoadMenuIndirectA (LoadMenuIndirectW's).
#[win32_derive::dllexport(nolock)]
pub fn LoadMenuIndirectA(ctx: &mut Context, lpMenuTemplate: u32) -> HMENU {
    load_menu_indirect(ctx, lpMenuTemplate)
}

/// Wine: dlls/user32/menu.c LoadMenuIndirectW (the A form is the same template).
#[win32_derive::dllexport(nolock)]
pub fn LoadMenuIndirectW(ctx: &mut Context, lpMenuTemplate: u32) -> HMENU {
    load_menu_indirect(ctx, lpMenuTemplate)
}

/// A template's size isn't given: the bytes from it to the end of guest memory, at most 64 KB
/// (the most that is memory: a search for the longest readable run).
fn load_menu_indirect(ctx: &mut Context, template: u32) -> HMENU {
    let (mut lo, mut hi) = (0usize, 0x1_0000usize);
    while lo < hi {
        // (lo < hi: no overflow or underflow.)
        let mid = lo.saturating_add(hi.saturating_sub(lo).saturating_add(1) >> 1);
        if crate::guest::bytes(&ctx.memory, template, mid).is_some() {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    match crate::guest::bytes(&ctx.memory, template, lo) {
        Some(d) if lo >= 4 => {
            let d = d.to_vec();
            load_menu_template(&d)
        }
        _ => 0,
    }
}
