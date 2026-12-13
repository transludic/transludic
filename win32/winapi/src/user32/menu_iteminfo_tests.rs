//! MENUITEMINFO: InsertMenuItem, SetMenuItemInfo and GetMenuItemInfo (A and W), from Wine's
//! dlls/user32/tests/menu.c test_menu_iteminfo, test_menu_bmp_and_string and
//! test_menu_setmenuinfo expectations, and dlls/win32u/menu.c get/set_menu_item_info.

use runtime::Context;

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const MII: u32 = 0x1_0000;
const BUF: u32 = 0x1_1000;
const TXT: u32 = 0x1_2000;

const MIIM_STATE: u32 = 0x1;
const MIIM_ID: u32 = 0x2;
const MIIM_SUBMENU: u32 = 0x4;
const MIIM_CHECKMARKS: u32 = 0x8;
const MIIM_TYPE: u32 = 0x10;
const MIIM_DATA: u32 = 0x20;
const MIIM_STRING: u32 = 0x40;
const MIIM_BITMAP: u32 = 0x80;
const MIIM_FTYPE: u32 = 0x100;
const MFT_BITMAP: u32 = 0x4;
const MFT_SEPARATOR: u32 = 0x800;
const MF_POPUP: u32 = 0x10;
const MF_BITMAP: u32 = 0x4;
const MF_GRAYED: u32 = 0x1;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn wstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    let mut n = 0;
    for c in s.encode_utf16() {
        ctx.memory.write::<u16>(at + 2 * n, c);
        n += 1;
    }
    ctx.memory.write::<u16>(at + 2 * n, 0);
    at
}

/// A MENUITEMINFO at MII: cbSize then the 11 fields (fMask .. hbmpItem).
fn put_mii(ctx: &mut Context, size: u32, f: [u32; 11]) {
    for i in 0..48 / 4 {
        ctx.memory.write::<u32>(MII + 4 * i, 0x8181_8181);
    }
    ctx.memory.write::<u32>(MII, size);
    for (i, v) in f.iter().enumerate() {
        ctx.memory.write::<u32>(MII + 4 + 4 * i as u32, *v);
    }
}

/// Field i (0 = fMask .. 10 = hbmpItem).
fn field(ctx: &Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(MII + 4 + 4 * i)
}

const F_TYPE: u32 = 1;
const F_STATE: u32 = 2;
const F_ID: u32 = 3;
const F_SUBMENU: u32 = 4;
const F_CHECKED: u32 = 5;
const F_UNCHECKED: u32 = 6;
const F_DATA: u32 = 7;
const F_TYPEDATA: u32 = 8;
const F_CCH: u32 = 9;
const F_BMP: u32 = 10;

fn get_a(ctx: &mut Context, menu: u32, mask: u32, cch: u32) -> bool {
    put_mii(
        ctx,
        48,
        [mask, 0, 0, 0, 0x8181_8181, 0, 0, 0x8181_8181, BUF, cch, 0],
    );
    for i in 0..0x20 {
        ctx.memory.write::<u8>(BUF + i, 0x81);
    }
    GetMenuItemInfoA(ctx, menu, 0, true, MII)
}

fn buf_a(ctx: &Context) -> String {
    let mut s = String::new();
    for i in 0..0x20 {
        let b = ctx.memory.read::<u8>(BUF + i);
        if b == 0 {
            break;
        }
        s.push(b as char);
    }
    s
}

/// test_menu_bmp_and_string: an item inserted with MIIM_STRING only is a string item with
/// state 0 and id 0; GetMenuItemInfoA's cch is the string's length, hSubMenu cleared, fields
/// not asked for (dwItemData) left as they were.
#[test]
fn insert_string_only_then_get() {
    in_own_process(
        concat!(module_path!(), "::insert_string_only_then_get"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let menu = CreateMenu(ctx);
            let s = cstr(ctx, TXT, "string");
            put_mii(ctx, 48, [MIIM_STRING, 0, 0, 0, 0, 0, 0, 0, s, 6, 0]);
            assert!(InsertMenuItemA(ctx, menu, 0, true, MII));
            let mask = MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING | MIIM_BITMAP;
            assert!(get_a(ctx, menu, mask, 0x20));
            assert_eq!(field(ctx, F_TYPE), 0);
            assert_eq!(field(ctx, F_STATE), 0);
            assert_eq!(field(ctx, F_ID), 0);
            assert_eq!(field(ctx, F_SUBMENU), 0);
            assert_eq!(field(ctx, F_DATA), 0x8181_8181);
            assert_eq!(field(ctx, F_TYPEDATA), BUF);
            assert_eq!(field(ctx, F_CCH), 6);
            assert_eq!(buf_a(ctx), "string");
            assert_eq!(field(ctx, F_BMP), 0);
        },
    );
}

/// test_menu_iteminfo's first rows: MIIM_TYPE MFT_STRING gives back the text and cch 4;
/// MIIM_TYPE MFT_BITMAP gives fType MFT_BITMAP, dwTypeData the bitmap, cch 0, hbmpItem the
/// bitmap.
#[test]
fn type_string_and_bitmap() {
    in_own_process(concat!(module_path!(), "::type_string_and_bitmap"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreateMenu(ctx);
        let s = cstr(ctx, TXT, "wine");
        put_mii(ctx, 48, [MIIM_TYPE, 0, 0, 0, 0, 0, 0, 0, s, 0, 0]);
        assert!(InsertMenuItemA(ctx, menu, 0, true, MII));
        assert!(get_a(ctx, menu, MIIM_TYPE, 80));
        assert_eq!(field(ctx, F_TYPE), 0);
        assert_eq!(field(ctx, F_CCH), 4);
        assert_eq!(buf_a(ctx), "wine");
        assert!(RemoveMenu(ctx, menu, 0, MF_BYPOSITION_U));

        let hbm = crate::gdi32::CreateBitmap(ctx, 1, 1, 1, 1, 0).to_raw();
        put_mii(
            ctx,
            48,
            [MIIM_TYPE, MFT_BITMAP, 0, 0, 0, 0, 0, 0, hbm, 6, 0],
        );
        assert!(InsertMenuItemA(ctx, menu, 0, true, MII));
        assert!(get_a(ctx, menu, MIIM_TYPE, 80));
        assert_eq!(field(ctx, F_TYPE), MFT_BITMAP);
        assert_eq!(field(ctx, F_TYPEDATA), hbm);
        assert_eq!(field(ctx, F_CCH), 0);
        assert_eq!(field(ctx, F_BMP), hbm);
    });
}

const MF_BYPOSITION_U: u32 = 0x400;

/// GetMenuItemInfoA: a cch too small copies cch - 1 characters and their NUL and returns
/// cch - 1; cbSize other than 48 or 44 is ERROR_INVALID_PARAMETER; 44 works; MIIM_TYPE with
/// MIIM_STRING is ERROR_INVALID_PARAMETER; no such item is ERROR_MENU_ITEM_NOT_FOUND.
#[test]
fn get_errors_and_truncation() {
    in_own_process(
        concat!(module_path!(), "::get_errors_and_truncation"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let menu = CreateMenu(ctx);
            let s = cstr(ctx, TXT, "wine");
            put_mii(
                ctx,
                48,
                [MIIM_STRING | MIIM_ID, 0, 0, 5, 0, 0, 0, 0, s, 0, 0],
            );
            assert!(InsertMenuItemA(ctx, menu, 0, true, MII));
            assert!(get_a(ctx, menu, MIIM_STRING, 3));
            assert_eq!(field(ctx, F_CCH), 2);
            assert_eq!(buf_a(ctx), "wi");

            put_mii(ctx, 40, [MIIM_ID, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            set_last_error(0xdeadbeef);
            assert!(!GetMenuItemInfoA(ctx, menu, 0, true, MII));
            assert_eq!(last_error(), 87);

            put_mii(ctx, 44, [MIIM_ID, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert!(GetMenuItemInfoA(ctx, menu, 0, true, MII));
            assert_eq!(field(ctx, F_ID), 5);
            // (Only 44 bytes written back: hbmpItem untouched.)
            assert_eq!(field(ctx, F_BMP), 0);

            put_mii(
                ctx,
                48,
                [MIIM_TYPE | MIIM_STRING, 0, 0, 0, 0, 0, 0, 0, BUF, 8, 0],
            );
            set_last_error(0xdeadbeef);
            assert!(!GetMenuItemInfoA(ctx, menu, 0, true, MII));
            assert_eq!(last_error(), 87);

            put_mii(ctx, 48, [MIIM_ID, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            set_last_error(0xdeadbeef);
            assert!(!GetMenuItemInfoA(ctx, menu, 3, true, MII));
            assert_eq!(last_error(), 1456);
            // By command.
            assert!(GetMenuItemInfoA(ctx, menu, 5, false, MII));
        },
    );
}

/// SetMenuItemInfo: MIIM_ID and MIIM_DATA and MIIM_STATE change only those; an invalid
/// combination (MIIM_TYPE | MIIM_FTYPE) is ERROR_INVALID_PARAMETER; no such item is FALSE,
/// except SC_TASKLIST by command (TRUE); a check-mark handle that isn't a bitmap is
/// ERROR_INVALID_PARAMETER.
#[test]
fn set_fields() {
    in_own_process(concat!(module_path!(), "::set_fields"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreateMenu(ctx);
        let s = cstr(ctx, TXT, "item");
        assert!(AppendMenuA(ctx, menu, 0, 7, s));
        put_mii(
            ctx,
            48,
            [
                MIIM_ID | MIIM_DATA | MIIM_STATE,
                0,
                MF_GRAYED,
                9,
                0,
                0,
                0,
                0x1234,
                0,
                0,
                0,
            ],
        );
        assert!(SetMenuItemInfoA(ctx, menu, 7, false, MII));
        assert!(get_a(
            ctx,
            menu,
            MIIM_ID | MIIM_DATA | MIIM_STATE | MIIM_STRING,
            0x20
        ));
        assert_eq!(field(ctx, F_ID), 9);
        assert_eq!(field(ctx, F_DATA), 0x1234);
        assert_eq!(field(ctx, F_STATE), MF_GRAYED);
        assert_eq!(buf_a(ctx), "item");

        put_mii(
            ctx,
            48,
            [MIIM_TYPE | MIIM_FTYPE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        set_last_error(0xdeadbeef);
        assert!(!SetMenuItemInfoA(ctx, menu, 0, true, MII));
        assert_eq!(last_error(), 87);

        put_mii(ctx, 48, [MIIM_ID, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0]);
        assert!(!SetMenuItemInfoA(ctx, menu, 0xf000, false, MII));
        assert!(SetMenuItemInfoA(ctx, menu, 0xf130, false, MII));

        put_mii(
            ctx,
            48,
            [MIIM_CHECKMARKS, 0, 0, 0, 0, 0x1234, 0, 0, 0, 0, 0],
        );
        set_last_error(0xdeadbeef);
        assert!(!SetMenuItemInfoA(ctx, menu, 0, true, MII));
        assert_eq!(last_error(), 87);
    });
}

/// InsertMenu with MF_BITMAP keeps the bitmap as hbmpItem (MENU_mnu2mnuii) and
/// SetMenuItemBitmaps keeps the check marks (MIIM_CHECKMARKS); a popup gives hSubMenu with
/// MIIM_SUBMENU; MIIM_SUBMENU with a handle that isn't a menu fails with
/// ERROR_INVALID_PARAMETER and InsertMenuItem takes the item out again.
#[test]
fn bitmap_checkmarks_submenu() {
    in_own_process(
        concat!(module_path!(), "::bitmap_checkmarks_submenu"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let menu = CreateMenu(ctx);
            let hbm = crate::gdi32::CreateBitmap(ctx, 1, 1, 1, 1, 0).to_raw();
            assert!(AppendMenuA(ctx, menu, MF_BITMAP, 4, hbm));
            assert!(get_a(ctx, menu, MIIM_BITMAP | MIIM_FTYPE, 0));
            assert_eq!(field(ctx, F_BMP), hbm);
            assert_eq!(field(ctx, F_TYPE), MFT_BITMAP);

            assert!(SetMenuItemBitmaps(ctx, menu, 4, 0, hbm, 0));
            assert!(get_a(ctx, menu, MIIM_CHECKMARKS, 0));
            assert_eq!(field(ctx, F_CHECKED), 0);
            assert_eq!(field(ctx, F_UNCHECKED), hbm);

            let sub = CreatePopupMenu(ctx);
            let s = cstr(ctx, TXT, "sub");
            assert!(InsertMenuA(
                ctx,
                menu,
                0,
                MF_BYPOSITION_U | MF_POPUP,
                sub,
                s
            ));
            assert!(get_a(ctx, menu, MIIM_SUBMENU | MIIM_FTYPE, 0));
            assert_eq!(field(ctx, F_SUBMENU), sub);
            assert_eq!(field(ctx, F_TYPE), 0);
            assert!(get_a(ctx, menu, MIIM_FTYPE, 0));
            assert_eq!(field(ctx, F_SUBMENU), 0);

            let n = GetMenuItemCount(ctx, menu);
            put_mii(ctx, 48, [MIIM_SUBMENU, 0, 0, 0, 0x4321, 0, 0, 0, 0, 0, 0]);
            set_last_error(0xdeadbeef);
            assert!(!InsertMenuItemA(ctx, menu, 0, true, MII));
            assert_eq!(last_error(), 87);
            assert_eq!(GetMenuItemCount(ctx, menu), n);

            // An item with no text, bitmap or owner drawing is a separator.
            put_mii(ctx, 48, [MIIM_ID, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0]);
            assert!(InsertMenuItemA(ctx, menu, 0, true, MII));
            assert!(get_a(ctx, menu, MIIM_FTYPE, 0));
            assert_eq!(field(ctx, F_TYPE), MFT_SEPARATOR);
        },
    );
}

/// The W calls: the same layout with a WCHAR string.
#[test]
fn wide() {
    in_own_process(concat!(module_path!(), "::wide"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreateMenu(ctx);
        let s = wstr(ctx, TXT, "Wine");
        put_mii(
            ctx,
            48,
            [MIIM_STRING | MIIM_ID, 0, 0, 2, 0, 0, 0, 0, s, 0, 0],
        );
        assert!(InsertMenuItemW(ctx, menu, 0, true, MII));
        put_mii(ctx, 48, [MIIM_STRING, 0, 0, 0, 0, 0, 0, 0, BUF, 0x10, 0]);
        assert!(GetMenuItemInfoW(ctx, menu, 2, false, MII));
        assert_eq!(field(ctx, F_CCH), 4);
        let got: Vec<u16> = (0..5)
            .map(|i| ctx.memory.read::<u16>(BUF + 2 * i))
            .collect();
        assert_eq!(got, [0x57, 0x69, 0x6e, 0x65, 0]);
        let n = wstr(ctx, TXT, "X");
        put_mii(ctx, 48, [MIIM_STRING, 0, 0, 0, 0, 0, 0, 0, n, 0, 0]);
        assert!(SetMenuItemInfoW(ctx, menu, 0, true, MII));
        put_mii(ctx, 48, [MIIM_STRING, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(GetMenuItemInfoW(ctx, menu, 0, true, MII));
        assert_eq!(field(ctx, F_CCH), 1);
    });
}
