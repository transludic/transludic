//! GetMenuInfo/SetMenuInfo and the context help id: Wine's dlls/user32/tests/menu.c
//! test_menu_getmenuinfo and test_menu_setmenuinfo expectations (win32u/menu.c get_menu_info,
//! set_menu_info, NtUserThunkedMenuInfo).

use runtime::Context;

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const MI: u32 = 0x1_0000;
const TXT: u32 = 0x1_2000;
const MIM_STYLE: u32 = 0x10;
const MIM_HELPID: u32 = 0x4;
const MIM_MENUDATA: u32 = 0x8;
const MIM_APPLYTOSUBMENUS: u32 = 0x8000_0000;
const MNS_CHECKORBMP: u32 = 0x0400_0000;
const MNS_NOCHECK: u32 = 0x8000_0000;
const MF_POPUP: u32 = 0x10;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// A MENUINFO at MI: cbSize, fMask, dwStyle, cyMax, hbrBack, dwContextHelpID, dwMenuData.
fn put_mi(ctx: &mut Context, w: [u32; 7]) {
    for (i, v) in w.iter().enumerate() {
        ctx.memory.write::<u32>(MI + 4 * i as u32, *v);
    }
}

fn mi(ctx: &Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(MI + 4 * i)
}

/// test_menu_getmenuinfo: cbSize 0 or no such menu is ERROR_INVALID_PARAMETER; a good one
/// succeeds and leaves the error alone; a NULL MENUINFO fails.
#[test]
fn get_menu_info_checks() {
    in_own_process(concat!(module_path!(), "::get_menu_info_checks"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreatePopupMenu(ctx);
        put_mi(ctx, [0, 0, 0, 0, 0, 0, 0]);
        set_last_error(0xdeadbeef);
        assert!(!GetMenuInfo(ctx, menu, MI));
        assert_eq!(last_error(), 87);
        put_mi(ctx, [28, 0, 0, 0, 0, 0, 0]);
        set_last_error(0xdeadbeef);
        assert!(GetMenuInfo(ctx, menu, MI));
        assert_eq!(last_error(), 0xdeadbeef);
        set_last_error(0xdeadbeef);
        assert!(!GetMenuInfo(ctx, 0, MI));
        assert_eq!(last_error(), 87);
        assert!(!GetMenuInfo(ctx, menu, 0));
    });
}

/// test_menu_setmenuinfo: a cbSize other than sizeof(MENUINFO) is ERROR_INVALID_PARAMETER;
/// no such menu ERROR_INVALID_MENU_HANDLE; MIM_STYLE comes back; MIM_APPLYTOSUBMENUS reaches
/// the popup below, without it only the menu itself changes. The help id through
/// Get/SetMenuContextHelpId.
#[test]
fn set_menu_info_style_and_submenus() {
    in_own_process(
        concat!(module_path!(), "::set_menu_info_style_and_submenus"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let menu = CreateMenu(ctx);
            let sub = CreatePopupMenu(ctx);
            crate::guest::write_bytes(&mut ctx.memory, TXT, b"sub\0");
            assert!(AppendMenuA(ctx, menu, MF_POPUP, sub, TXT));

            put_mi(ctx, [27, MIM_STYLE, MNS_CHECKORBMP, 0, 0, 0, 0]);
            set_last_error(0xdeadbeef);
            assert!(!SetMenuInfo(ctx, menu, MI));
            assert_eq!(last_error(), 87);
            put_mi(ctx, [28, MIM_STYLE, MNS_CHECKORBMP, 0, 0, 0, 0]);
            set_last_error(0xdeadbeef);
            assert!(!SetMenuInfo(ctx, 0x1234, MI));
            assert_eq!(last_error(), 1401);

            assert!(SetMenuInfo(ctx, menu, MI));
            put_mi(ctx, [28, MIM_STYLE, 0xdead, 0, 0, 0, 0]);
            assert!(GetMenuInfo(ctx, menu, MI));
            assert_eq!(mi(ctx, 2), MNS_CHECKORBMP);
            put_mi(ctx, [28, MIM_STYLE, 0xdead, 0, 0, 0, 0]);
            assert!(GetMenuInfo(ctx, sub, MI));
            assert_eq!(mi(ctx, 2), 0);

            put_mi(
                ctx,
                [
                    28,
                    MIM_STYLE | MIM_APPLYTOSUBMENUS | MIM_MENUDATA,
                    MNS_NOCHECK,
                    0,
                    0,
                    0,
                    0x55,
                ],
            );
            assert!(SetMenuInfo(ctx, menu, MI));
            put_mi(ctx, [28, MIM_STYLE | MIM_MENUDATA, 0, 0, 0, 0, 0]);
            assert!(GetMenuInfo(ctx, sub, MI));
            assert_eq!(mi(ctx, 2), MNS_NOCHECK);
            assert_eq!(mi(ctx, 6), 0x55);
            // Fields fMask doesn't name are left alone.
            put_mi(ctx, [28, MIM_HELPID, 7, 7, 7, 7, 7]);
            assert!(GetMenuInfo(ctx, sub, MI));
            assert_eq!([mi(ctx, 2), mi(ctx, 5)], [7, 0]);

            assert!(SetMenuContextHelpId(ctx, menu, 42));
            assert_eq!(GetMenuContextHelpId(ctx, menu), 42);
            assert!(!SetMenuContextHelpId(ctx, 0x1234, 1));
            assert_eq!(GetMenuContextHelpId(ctx, 0x1234), 0);
        },
    );
}
