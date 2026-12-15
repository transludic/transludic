//! ChangeDisplaySettings(CDS_UPDATEREGISTRY | CDS_NORESET) stores the registry's mode and leaves
//! the current one; ChangeDisplaySettings(NULL) and a ddraw object's mode restoration then bring
//! back that stored mode. Expected values: Wine's ddraw1.c test_coop_level_mode_set_multi
//! (3893-3917, Windows' results), which failed with the registry mode fixed at the start mode.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const DEVMODE: u32 = 0x1000;
const OUT: u32 = 0x1200;
const CDS_UPDATEREGISTRY: u32 = 0x1;
const CDS_NORESET: u32 = 0x1000_0000;
const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;
const ENUM_REGISTRY_SETTINGS: u32 = 0xffff_fffe;

/// DEVMODEA: dmFields at 40, dmPelsWidth at 108, dmPelsHeight at 112.
fn devmode(ctx: &mut runtime::Context, w: u32, h: u32) {
    for i in 0..156 / 4 {
        ctx.memory.write::<u32>(DEVMODE + 4 * i, 0);
    }
    ctx.memory
        .write::<u32>(DEVMODE + 40, 0x0008_0000 | 0x0010_0000);
    ctx.memory.write::<u32>(DEVMODE + 108, w);
    ctx.memory.write::<u32>(DEVMODE + 112, h);
}

fn enum_size(ctx: &mut runtime::Context, which: u32) -> (u32, u32) {
    assert!(EnumDisplaySettingsA(ctx, 0, which, OUT));
    (
        ctx.memory.read::<u32>(OUT + 108),
        ctx.memory.read::<u32>(OUT + 112),
    )
}

#[test]
fn update_registry_noreset_then_restore() {
    in_own_process(
        concat!(module_path!(), "::update_registry_noreset_then_restore"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            let start = display_mode();
            let other = if (start.0, start.1) == (800, 600) {
                (640, 480)
            } else {
                (800, 600)
            };
            devmode(ctx, other.0, other.1);
            assert_eq!(
                ChangeDisplaySettingsA(ctx, DEVMODE, CDS_UPDATEREGISTRY | CDS_NORESET),
                0
            );
            // The current mode stays; the registry's is the new one.
            assert_eq!(display_mode(), start);
            assert_eq!(enum_size(ctx, ENUM_CURRENT_SETTINGS), (start.0, start.1));
            assert_eq!(enum_size(ctx, ENUM_REGISTRY_SETTINGS), other);
            // The registry's mode back (ChangeDisplaySettings(NULL, 0); ddraw's restore).
            assert_eq!(ChangeDisplaySettingsA(ctx, 0, 0), 0);
            assert_eq!(enum_size(ctx, ENUM_CURRENT_SETTINGS), other);
            // The screen stays at the start mode: that change is reported as faked (review of
            // ddwl-fixes: a registry change compared the mode with the new registry's).
            assert!(
                crate::faked::snapshot().iter().any(|s| s
                    .2
                    .starts_with("ChangeDisplaySettings: the mode is recorded")
                    && s.3 > 0),
                "{:?}",
                crate::faked::snapshot()
            );
            // CDS_NORESET alone changes nothing.
            devmode(ctx, start.0, start.1);
            assert_eq!(ChangeDisplaySettingsA(ctx, DEVMODE, CDS_NORESET), 0);
            assert_eq!(enum_size(ctx, ENUM_REGISTRY_SETTINGS), other);
            assert_eq!(enum_size(ctx, ENUM_CURRENT_SETTINGS), other);
            // Putting the start mode back in the registry, then applying it.
            assert_eq!(
                ChangeDisplaySettingsA(ctx, DEVMODE, CDS_UPDATEREGISTRY | CDS_NORESET),
                0
            );
            assert_eq!(enum_size(ctx, ENUM_CURRENT_SETTINGS), other);
            assert_eq!(ChangeDisplaySettingsA(ctx, 0, 0), 0);
            assert_eq!(display_mode(), start);
        },
    );
}
