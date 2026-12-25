//! Regression tests for C17: ChangeDisplaySettings accepts DM_BITSPERPEL=0
//! (keep current depth / any depth) and DM_DISPLAYFREQUENCY=0 or 1 (hardware default).
//! Wine: dlls/win32u/sysparams.c find_display_mode / source_get_full_mode.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const DISP_CHANGE_SUCCESSFUL: i32 = 0;
const DISP_CHANGE_BADMODE: i32 = -2;
const CDS_TEST: u32 = 0x2;
const DM_BITSPERPEL: u32 = 0x0004_0000;
const DM_PELSWIDTH: u32 = 0x0008_0000;
const DM_PELSHEIGHT: u32 = 0x0010_0000;
const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

fn write_devmode_a(
    ctx: &mut runtime::Context,
    addr: u32,
    fields: u32,
    bpp: u32,
    w: u32,
    h: u32,
    freq: u32,
) {
    ctx.memory.write::<[u8; 156]>(addr, [0; 156]);
    ctx.memory.write::<u16>(addr + 36, 156); // dmSize
    ctx.memory.write::<u32>(addr + 40, fields); // dmFields
    ctx.memory.write::<u32>(addr + 104, bpp); // dmBitsPerPel
    ctx.memory.write::<u32>(addr + 108, w); // dmPelsWidth
    ctx.memory.write::<u32>(addr + 112, h); // dmPelsHeight
    ctx.memory.write::<u32>(addr + 120, freq); // dmDisplayFrequency
}

#[test]
fn change_display_settings_accepts_zero_bpp_and_default_freq() {
    in_own_process(
        concat!(
            module_path!(),
            "::change_display_settings_accepts_zero_bpp_and_default_freq"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let dm = 0x1_0000;

            // DM_BITSPERPEL with 0 bits: keep current depth (Wine find_display_mode).
            write_devmode_a(
                ctx,
                dm,
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL,
                0,
                800,
                600,
                0,
            );
            assert_eq!(
                ChangeDisplaySettingsA(ctx, dm, CDS_TEST),
                DISP_CHANGE_SUCCESSFUL
            );

            // DM_DISPLAYFREQUENCY with 1 Hz: hardware default (Wine find_display_mode: > 1).
            write_devmode_a(
                ctx,
                dm,
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                0,
                800,
                600,
                1,
            );
            assert_eq!(
                ChangeDisplaySettingsA(ctx, dm, CDS_TEST),
                DISP_CHANGE_SUCCESSFUL
            );

            // DM_DISPLAYFREQUENCY with 0 Hz: hardware default.
            write_devmode_a(
                ctx,
                dm,
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                0,
                800,
                600,
                0,
            );
            assert_eq!(
                ChangeDisplaySettingsA(ctx, dm, CDS_TEST),
                DISP_CHANGE_SUCCESSFUL
            );

            // Both DM_BITSPERPEL=0 and DM_DISPLAYFREQUENCY=1 with explicit size.
            write_devmode_a(
                ctx,
                dm,
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY,
                0,
                800,
                600,
                1,
            );
            assert_eq!(
                ChangeDisplaySettingsA(ctx, dm, CDS_TEST),
                DISP_CHANGE_SUCCESSFUL
            );

            // Unsupported refresh rate (> 1 and != 60) still returns DISP_CHANGE_BADMODE.
            write_devmode_a(
                ctx,
                dm,
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                0,
                800,
                600,
                144,
            );
            assert_eq!(
                ChangeDisplaySettingsA(ctx, dm, CDS_TEST),
                DISP_CHANGE_BADMODE
            );
        },
    );
}
