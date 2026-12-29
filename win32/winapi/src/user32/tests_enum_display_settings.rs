//! EnumDisplaySettings(Ex)A/W's DEVMODE header and fields. Ported from Wine's
//! dlls/user32/tests/sysparams.c test_EnumDisplaySettings (:3212-3290, :3343-3388) and
//! test_enum_display_settings (:3166-3190).
// Test code ported from Wine (dlls/user32/tests/sysparams.c), LGPL-2.1-or-later; attribution only.

use crate::user32::*;

const DM: u32 = 0x3000; // a DEVMODEW's room (220 bytes) and more
const NAME: u32 = 0x3400;
const MI: u32 = 0x3600;
const CURRENT: u32 = 0xffff_ffff;
const REGISTRY: u32 = 0xffff_fffe;
const DM_POSITION: u32 = 0x20;
/// sysparams.c setting_fields.
const SETTING_FIELDS: u32 =
    0x80 | 0x4_0000 | 0x8_0000 | 0x10_0000 | 0x20_0000 | 0x40_0000 | DM_POSITION;

fn fill(ctx: &mut runtime::Context, byte: u8) {
    ctx.memory.write::<[u8; 256]>(DM, [byte; 256]);
}

/// (dmSize, dmFields) of a DEVMODE whose name is `units` bytes (32 A, 64 W).
fn header(ctx: &runtime::Context, units: u32) -> (u16, u32) {
    (
        ctx.memory.read::<u16>(DM + units + 4),
        ctx.memory.read::<u32>(DM + units + 8),
    )
}

#[test]
fn bad_device_names_fail_untouched() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    for name in [&b"invalid\0"[..], b"\\\\.\\DISPLAY1\\Monitor0\0"] {
        ctx.memory.write::<[u8; 32]>(NAME, [0; 32]);
        crate::guest::write_bytes(&mut ctx.memory, NAME, name);
        fill(ctx, 0);
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(!EnumDisplaySettingsA(ctx, NAME, CURRENT, DM));
        assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
        assert_eq!(header(ctx, 32).1, 0, "dmFields unchanged");
    }
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"\\\\.\\display1\0");
    assert!(EnumDisplaySettingsA(ctx, NAME, CURRENT, DM));
}

#[test]
fn dm_size_and_setting_fields() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // :3244-3259: A, dmSize 0 or sizeof: set to offsetof(dmICMMethod), 124.
    for (units, size, ex) in [
        (32u32, 124u16, false),
        (64, 188, false),
        (32, 124, true),
        (64, 188, true),
    ] {
        for pre in [0u8, 0xcc] {
            fill(ctx, pre);
            let ok = match (units, ex) {
                (32, false) => EnumDisplaySettingsA(ctx, 0, CURRENT, DM),
                (_, false) => EnumDisplaySettingsW(ctx, 0, CURRENT, DM),
                (32, true) => EnumDisplaySettingsExA(ctx, 0, CURRENT, DM, 0),
                (_, true) => EnumDisplaySettingsExW(ctx, 0, CURRENT, DM, 0),
            };
            assert!(ok);
            let (got, fields) = header(ctx, units);
            assert_eq!(got, size);
            assert_eq!(fields & SETTING_FIELDS, SETTING_FIELDS, "{fields:#x}");
            // :3276-3282: nothing past dmSize is written.
            for i in u32::from(size)..256 {
                assert_eq!(ctx.memory.read::<u8>(DM + i), pre, "offset {i}");
            }
            // dmPosition 0,0.
            assert_eq!(ctx.memory.read::<[i32; 2]>(DM + units + 12), [0, 0]);
        }
    }
    // :3284-3299: the registry settings too.
    fill(ctx, 0xcc);
    assert!(EnumDisplaySettingsW(ctx, 0, REGISTRY, DM));
    assert_eq!(header(ctx, 64).0, 188);
    assert_eq!(header(ctx, 64).1 & SETTING_FIELDS, SETTING_FIELDS);
    // A listed mode has no position (Wine's modes: no DM_POSITION).
    fill(ctx, 0);
    assert!(EnumDisplaySettingsA(ctx, 0, 0, DM));
    assert_eq!(header(ctx, 32).1, SETTING_FIELDS & !DM_POSITION);
}

/// :3166-3190: through the monitor's szDevice, the current settings have the monitor's
/// position and size.
#[test]
fn current_settings_match_monitor() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    ctx.memory.write::<[u32; 18]>(MI, [0; 18]);
    ctx.memory.write::<u32>(MI, 72);
    let mon = MonitorFromPoint(ctx, crate::point_arg(0, 0), 1);
    assert!(GetMonitorInfoA(ctx, mon, MI));
    let rc = ctx.memory.read::<[i32; 4]>(MI + 4);
    fill(ctx, 0);
    ctx.memory.write::<u16>(DM + 36, 156);
    assert!(EnumDisplaySettingsA(ctx, MI + 40, CURRENT, DM));
    let fields = ctx.memory.read::<u32>(DM + 40);
    assert_eq!(
        fields & (DM_POSITION | 0x8_0000 | 0x10_0000),
        DM_POSITION | 0x8_0000 | 0x10_0000
    );
    assert_eq!(ctx.memory.read::<[i32; 2]>(DM + 44), [rc[0], rc[1]]);
    assert_eq!(ctx.memory.read::<u32>(DM + 108) as i32, rc[2] - rc[0]);
    assert_eq!(ctx.memory.read::<u32>(DM + 112) as i32, rc[3] - rc[1]);
}

/// An empty device name ("" / L"") is the primary, as NULL. No Wine test covers it; expected from
/// Wine's implementation: dlls/win32u/sysparams.c find_source (`name && name->Length`, else
/// find_primary_source), reached from NtUserEnumDisplaySettings via EnumDisplaySettingsExA/W.
#[test]
fn empty_device_name_is_the_primary() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    ctx.memory.write::<[u8; 32]>(NAME, [0; 32]);
    fill(ctx, 0);
    assert!(EnumDisplaySettingsA(ctx, NAME, CURRENT, DM), "\"\"");
    assert_ne!(header(ctx, 32).1, 0, "A: dmFields filled");
    fill(ctx, 0);
    assert!(EnumDisplaySettingsW(ctx, NAME, CURRENT, DM), "L\"\"");
    assert_ne!(header(ctx, 64).1, 0, "W: dmFields filled");
}
