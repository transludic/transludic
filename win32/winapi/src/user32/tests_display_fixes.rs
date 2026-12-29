//! Display API fixes (A2-07): EnumDisplayMonitors callback return, ChangeDisplaySettingsEx
//! device name + W dmSize validation, EnumDisplayDevices DeviceID/DeviceKey, and
//! EnumDisplaySettingsEx dmSize clamping.

use crate::{
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const DISP_CHANGE_SUCCESSFUL: i32 = 0;
const DISP_CHANGE_BADMODE: i32 = -2;
const DISP_CHANGE_BADPARAM: i32 = -5;
const CDS_TEST: u32 = 0x2;
const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;

#[test]
fn enum_display_monitors_honors_callback_return() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_display_monitors_honors_callback_return"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, _a| {
                    ctx.cpu.regs.eax = 0;
                }))
            });
            assert!(!EnumDisplayMonitors(ctx, 0, 0, CALLBACK_4, 0.into()));

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, _a| {
                    ctx.cpu.regs.eax = 1;
                }))
            });
            assert!(EnumDisplayMonitors(ctx, 0, 0, CALLBACK_4, 0.into()));
        },
    );
}

#[test]
fn change_display_settings_validates_device_and_wide_dmsize() {
    in_own_process(
        concat!(
            module_path!(),
            "::change_display_settings_validates_device_and_wide_dmsize"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let dm = 0x1_0000;
            let dmw = 0x1_0400;
            let bad = 0x1_0800;
            crate::guest::write_bytes(&mut ctx.memory, bad, b"invalid\0");
            assert!(EnumDisplaySettingsA(ctx, 0, ENUM_CURRENT_SETTINGS, dm));
            assert_eq!(
                ChangeDisplaySettingsExA(ctx, bad, dm, 0, CDS_TEST, 0),
                DISP_CHANGE_BADPARAM
            );

            assert!(EnumDisplaySettingsW(ctx, 0, ENUM_CURRENT_SETTINGS, dmw));
            // dmSize = 187 (< 188) fails with DISP_CHANGE_BADMODE for W.
            ctx.memory.write::<u16>(dmw + 68, 187);
            assert_eq!(
                ChangeDisplaySettingsExW(ctx, 0, dmw, 0, CDS_TEST, 0),
                DISP_CHANGE_BADMODE
            );
            assert_eq!(
                ChangeDisplaySettingsW(ctx, dmw, CDS_TEST),
                DISP_CHANGE_BADMODE
            );
            // dmSize = 188 succeeds.
            ctx.memory.write::<u16>(dmw + 68, 188);
            assert_eq!(
                ChangeDisplaySettingsExW(ctx, 0, dmw, 0, CDS_TEST, 0),
                DISP_CHANGE_SUCCESSFUL
            );
        },
    );
}

#[test]
fn enum_display_devices_fills_id_and_key_and_ex_clamps_dmsize() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_display_devices_fills_id_and_key_and_ex_clamps_dmsize"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let dd = 0x1_0000;
            ctx.memory.write::<[u8; 424]>(dd, [0; 424]);
            ctx.memory.write::<u32>(dd, 424);
            assert!(EnumDisplayDevicesA(ctx, 0, 0, dd, 0));
            let id = crate::guest::cstr(&ctx.memory, dd + 168).unwrap();
            assert!(
                id.starts_with(b"PCI\\VEN_"),
                "{:?}",
                String::from_utf8_lossy(&id)
            );

            let adapter = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, adapter, b"\\\\.\\DISPLAY1\0");
            ctx.memory.write::<[u8; 424]>(dd, [0; 424]);
            ctx.memory.write::<u32>(dd, 424);
            assert!(EnumDisplayDevicesA(ctx, adapter, 0, dd, 0));
            let mid = crate::guest::cstr(&ctx.memory, dd + 168).unwrap();
            let mkey = crate::guest::cstr(&ctx.memory, dd + 296).unwrap();
            assert!(mid.starts_with(b"MONITOR\\"));
            assert!(mkey.starts_with(b"\\Registry\\Machine\\System\\CurrentControlSet\\Control\\Class\\{4d36e96e-e325-11ce-bfc1-08002be10318}\\"));

            // EnumDisplaySettingsExA with small dmSize (FIELD_OFFSET(DEVMODEA, dmFields) == 40)
            // preserves dmSize and leaves dmFields untouched.
            let dm = 0x1_0800;
            ctx.memory.write::<[u8; 256]>(dm, [0; 256]);
            ctx.memory.write::<u16>(dm + 36, 40);
            assert!(EnumDisplaySettingsExA(ctx, 0, ENUM_CURRENT_SETTINGS, dm, 0));
            assert_eq!(ctx.memory.read::<u16>(dm + 36), 40);
            assert_eq!(ctx.memory.read::<u32>(dm + 40), 0);

            // dmSize = 41 writes DM_POSITION | DM_DISPLAYORIENTATION and leaves dmPelsWidth 0.
            ctx.memory.write::<[u8; 256]>(dm, [0; 256]);
            ctx.memory.write::<u16>(dm + 36, 41);
            assert!(EnumDisplaySettingsExA(ctx, 0, ENUM_CURRENT_SETTINGS, dm, 0));
            assert_eq!(ctx.memory.read::<u16>(dm + 36), 41);
            assert_eq!(ctx.memory.read::<u32>(dm + 40), 0x20 | 0x80);
            assert_eq!(ctx.memory.read::<u32>(dm + 108), 0);

            // Detach request (DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT with w=0, h=0) succeeds.
            ctx.memory.write::<[u8; 256]>(dm, [0; 256]);
            ctx.memory.write::<u16>(dm + 36, 156);
            ctx.memory
                .write::<u32>(dm + 40, 0x20 | 0x8_0000 | 0x10_0000);
            assert_eq!(
                ChangeDisplaySettingsExA(ctx, adapter, dm, 0, 0x1 | 0x1000_0000, 0),
                0
            );
        },
    );
}
