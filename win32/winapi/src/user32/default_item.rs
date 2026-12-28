// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! GetMenuDefaultItem and SetMenuDefaultItem. The default item is the one with MFS_DEFAULT in
//! its state.

#![allow(non_snake_case)]

use runtime::Context;

use super::menu::{Menus, with_menus};

const MF_GRAYED_OR_DISABLED: u32 = 0x3;
const MF_POPUP: u32 = 0x10;
const MFS_DEFAULT: u32 = 0x1000;
const GMDI_USEDISABLED: u32 = 1;
const GMDI_GOINTOPOPUPS: u32 = 2;
/// As deep as a menu hierarchy gets (MAX_MENU_DEPTH in menu.rs).
const MAX_DEPTH: u32 = 30;
const NONE: u32 = u32::MAX;

fn default_of(m: &Menus, menu: u32, by_position: bool, flags: u32, depth: u32) -> u32 {
    let found = m.menus.get(&menu).and_then(|menu| {
        menu.items
            .iter()
            .enumerate()
            .find(|(_, item)| item.f_state & MFS_DEFAULT != 0)
    });
    let Some((position, item)) = found else {
        return NONE;
    };
    if flags & GMDI_USEDISABLED == 0 && item.f_state & MF_GRAYED_OR_DISABLED != 0 {
        return NONE;
    }
    if flags & GMDI_GOINTOPOPUPS != 0 && item.f_type & MF_POPUP != 0 && depth < MAX_DEPTH {
        let inner = default_of(m, item.submenu, by_position, flags, depth.saturating_add(1));
        if inner != NONE {
            return inner;
        }
    }
    if by_position {
        u32::try_from(position).unwrap_or(NONE)
    } else {
        item.id
    }
}

/// The default item's id, or with fByPos its position; -1 without one. A grayed or disabled
/// one counts only with GMDI_USEDISABLED. With GMDI_GOINTOPOPUPS a default popup gives its own
/// default item, or itself if it has none.
///
/// Wine: the recorded rows "GetMenuDefaultItem ...".
#[win32_derive::dllexport]
pub fn GetMenuDefaultItem(_ctx: &mut Context, hMenu: u32, fByPos: u32, gmdiFlags: u32) -> u32 {
    with_menus(|m| default_of(m, hMenu, fByPos != 0, gmdiFlags, 0))
}

/// Makes the item of this menu (not of its popups) the default one, or none with uItem -1; by
/// id, every item that has the id. The previous default is cleared even when there is no such
/// item.
///
/// Wine: the recorded rows "SetMenuDefaultItem ...".
#[win32_derive::dllexport]
pub fn SetMenuDefaultItem(_ctx: &mut Context, hMenu: u32, uItem: u32, fByPos: u32) -> bool {
    with_menus(|m| {
        let Some(menu) = m.menus.get_mut(&hMenu) else {
            return false;
        };
        for item in &mut menu.items {
            item.f_state &= !MFS_DEFAULT;
        }
        if uItem == NONE {
            return true;
        }
        let position = usize::try_from(uItem).ok();
        let mut found = false;
        for (i, item) in menu.items.iter_mut().enumerate() {
            let named = if fByPos != 0 {
                position == Some(i)
            } else {
                item.id == uItem
            };
            if named {
                item.f_state |= MFS_DEFAULT;
                found = true;
            }
        }
        found
    })
}
