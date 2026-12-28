// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
use runtime::Context;

use super::*;
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{DOOM, nth, row};
use crate::test_util::in_own_process;

const TEXT: u32 = 0x1_0000;
const INFO: u32 = 0x1_0100;

/// A call's result as the probe prints it, against the `number`th row `label`.
fn check(ctx: &mut Context, label: &str, number: usize, f: impl FnOnce(&mut Context) -> u32) {
    SetLastError(ctx, 0xdead_beef);
    let result = f(ctx) as i32;
    let got = format!("{result}, error {:x}", GetLastError(ctx));
    assert_eq!(got, nth(DOOM, label, number), "{label} {number}");
}

#[test]
fn menu_default_items_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::menu_default_items_as_recorded"),
        || {
            let mut ctx = crate::test_util::context_of(0x2_0000);
            let ctx = &mut ctx;
            crate::guest::write_bytes(&mut ctx.memory, TEXT, b"a\0");
            let m = CreateMenu(ctx);
            let sub = CreatePopupMenu(ctx);
            // MF_STRING, MF_GRAYED, MF_POPUP, MF_SEPARATOR.
            AppendMenuA(ctx, m, 0, 10, TEXT);
            AppendMenuA(ctx, m, 1, 11, TEXT);
            AppendMenuA(ctx, m, 0x10, sub, TEXT);
            AppendMenuA(ctx, m, 0x800, 0, 0);
            AppendMenuA(ctx, sub, 0, 20, TEXT);
            AppendMenuA(ctx, sub, 0, 21, TEXT);
            let get =
                |menu, by, flags| move |ctx: &mut Context| GetMenuDefaultItem(ctx, menu, by, flags);
            let set = |menu, item, by| {
                move |ctx: &mut Context| u32::from(SetMenuDefaultItem(ctx, menu, item, by))
            };
            check(ctx, "GetMenuDefaultItem none", 0, get(m, 0, 0));
            check(ctx, "GetMenuDefaultItem none, by position", 0, get(m, 1, 0));
            check(ctx, "SetMenuDefaultItem id 10", 0, set(m, 10, 0));
            check(ctx, "GetMenuDefaultItem", 0, get(m, 0, 0));
            check(ctx, "GetMenuDefaultItem by position", 0, get(m, 1, 0));
            check(ctx, "SetMenuDefaultItem position 1", 0, set(m, 1, 1));
            check(ctx, "GetMenuDefaultItem", 1, get(m, 0, 0));
            check(ctx, "GetMenuDefaultItem GMDI_USEDISABLED", 0, get(m, 0, 1));
            for (position, label) in [(0, "state of item 0"), (1, "state of item 1")] {
                // MENUITEMINFOA: cbSize, fMask MIIM_STATE; fState at 12.
                ctx.memory.write::<[u8; 48]>(INFO, [0; 48]);
                ctx.memory.write::<u32>(INFO, 48);
                ctx.memory.write::<u32>(INFO + 4, 1);
                assert!(GetMenuItemInfoA(ctx, m, position, true, INFO));
                let state = ctx.memory.read::<u32>(INFO + 12);
                assert_eq!(format!("{state:x}"), row(DOOM, label));
            }
            check(ctx, "SetMenuDefaultItem id 99", 0, set(m, 99, 0));
            check(ctx, "GetMenuDefaultItem GMDI_USEDISABLED", 1, get(m, 0, 1));
            check(ctx, "SetMenuDefaultItem position 9", 0, set(m, 9, 1));
            check(
                ctx,
                "SetMenuDefaultItem id 20 in the submenu",
                0,
                set(m, 20, 0),
            );
            check(ctx, "SetMenuDefaultItem sub, 21", 0, set(sub, 21, 0));
            check(
                ctx,
                "SetMenuDefaultItem position 2 (popup)",
                0,
                set(m, 2, 1),
            );
            check(
                ctx,
                "GetMenuDefaultItem popup is the popup's handle",
                0,
                |ctx| u32::from(GetMenuDefaultItem(ctx, m, 0, 0) == sub),
            );
            check(ctx, "GetMenuDefaultItem GMDI_GOINTOPOPUPS", 0, get(m, 0, 2));
            let label = "GetMenuDefaultItem GMDI_GOINTOPOPUPS by position";
            check(ctx, label, 0, get(m, 1, 2));
            check(ctx, "SetMenuDefaultItem sub, -1", 0, set(sub, u32::MAX, 0));
            let label = "GetMenuDefaultItem GMDI_GOINTOPOPUPS, sub without";
            check(ctx, label, 0, get(m, 1, 2));
            check(ctx, "SetMenuDefaultItem -1", 0, set(m, u32::MAX, 0));
            check(ctx, "GetMenuDefaultItem", 2, get(m, 0, 0));
            check(ctx, "SetMenuDefaultItem separator 3", 0, set(m, 3, 1));
            check(ctx, "GetMenuDefaultItem by position", 1, get(m, 1, 0));
            check(ctx, "SetMenuDefaultItem bad menu", 0, set(0x1234, 0, 1));
            check(ctx, "GetMenuDefaultItem bad menu", 0, get(0x1234, 0, 0));
            check(ctx, "GetMenuDefaultItem NULL", 0, get(0, 0, 0));
        },
    );
}
