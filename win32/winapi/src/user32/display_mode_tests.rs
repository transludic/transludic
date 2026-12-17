//! ChangeDisplaySettings records the display mode (ddmode step 1), as Wine's
//! dlls/win32u/sysparams.c NtUserChangeDisplaySettings and the checks of Wine's
//! dlls/user32/tests/monitor.c test_ChangeDisplaySettingsEx: a supported mode becomes the
//! current one (EnumDisplaySettings(ENUM_CURRENT_SETTINGS) reports it), CDS_TEST changes
//! nothing, an unsupported mode is DISP_CHANGE_BADMODE, and no devmode restores the registry
//! mode.

use super::*;
use crate::test_util::{context, in_own_process};

const DM: u32 = 0x2000;

/// A DEVMODEA asking for `fields` (DM_* bits) of (bpp, w, h).
fn devmode(ctx: &mut Context, fields: u32, bpp: u32, w: u32, h: u32) {
    ctx.memory[DM..][..156].fill(0);
    ctx.memory.write::<u16>(DM + 36, 156); // dmSize
    ctx.memory.write::<u32>(DM + 40, fields);
    ctx.memory.write::<u32>(DM + 104, bpp);
    ctx.memory.write::<u32>(DM + 108, w);
    ctx.memory.write::<u32>(DM + 112, h);
}

fn current(ctx: &mut Context) -> (u32, u32, u32) {
    let out = 0x3000;
    assert!(EnumDisplaySettingsA(ctx, 0, ENUM_CURRENT_SETTINGS, out));
    (
        ctx.memory.read::<u32>(out + 108),
        ctx.memory.read::<u32>(out + 112),
        ctx.memory.read::<u32>(out + 104),
    )
}

#[test]
fn change_display_settings_records_the_mode() {
    in_own_process(
        concat!(module_path!(), "::change_display_settings_records_the_mode"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let registry = {
                let (w, h) = crate::user32::screen();
                (w, h, 32)
            };
            assert_eq!(current(ctx), registry);
            let wh = DM_PELSWIDTH | DM_PELSHEIGHT;
            // CDS_TEST: answered, nothing changes.
            devmode(ctx, wh, 0, 800, 600);
            assert_eq!(ChangeDisplaySettingsA(ctx, DM, CDS_TEST), 0);
            assert_eq!(current(ctx), registry);
            // A mode the adapter has: the current one (CDS_FULLSCREEN = 4).
            assert_eq!(ChangeDisplaySettingsA(ctx, DM, 4), 0);
            assert_eq!(current(ctx), (800, 600, 32));
            // A field left out keeps the current value.
            devmode(ctx, DM_BITSPERPEL, 16, 0, 0);
            assert_eq!(ChangeDisplaySettingsExA(ctx, 0, DM, 0, 0, 0), 0);
            assert_eq!(current(ctx), (800, 600, 16));
            // A size the adapter lacks: DISP_CHANGE_BADMODE, nothing changes.
            devmode(ctx, wh, 0, 123, 45);
            assert_eq!(ChangeDisplaySettingsA(ctx, DM, 0), DISP_CHANGE_BADMODE);
            assert_eq!(current(ctx), (800, 600, 16));
            // No devmode: the registry mode again.
            assert_eq!(ChangeDisplaySettingsA(ctx, 0, 0), 0);
            assert_eq!(current(ctx), registry);
            assert_eq!(display_mode(), registry);
        },
    );
}
