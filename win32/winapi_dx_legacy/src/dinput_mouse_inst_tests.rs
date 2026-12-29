//! Mouse button specific instance numbers (3..=7, matching EnumObjects / Wine mouse.c)
//! in custom DIDATAFORMAT GetDeviceState reads (C24).

use super::*;
use crate::test_util::{context_with, in_own_process};

const DF: u32 = 0x2000;
const OBJS: u32 = 0x2100;
const GUID_BTN_AT: u32 = 0x2200;
const STATE: u32 = 0x2300;
const DEV: u32 = 0x5000;

const DIDFT_BUTTON: u32 = 0x0000_000c;
const DIDFT_ANYINSTANCE: u32 = 0x00ff_ff00;
const DIDFT_OPTIONAL: u32 = 0x8000_0000;

fn write_guid(ctx: &mut Context, addr: u32, g: GUID) {
    ctx.memory.write::<[u8; 16]>(addr, guid_bytes(&g));
}

#[test]
fn mouse_button_specific_instances_offset_by_three() {
    in_own_process(
        concat!(
            module_path!(),
            "::mouse_button_specific_instances_offset_by_three"
        ),
        || {
            let mut ctx = context_with(0x10_0000);
            let ctx = &mut ctx;
            lock().devices.insert(
                DEV,
                Device {
                    kind: DeviceKind::Mouse,
                    acquired: false,
                    legacy: false,
                    latch: Default::default(),
                    event: 0,
                    data_format: None,
                },
            );
            write_guid(ctx, GUID_BTN_AT, GUID_BUTTON);

            // Instances 3, 4, 5 are mouse buttons 0, 1, 2 (axes take 0, 1, 2);
            // instances 0..=2 are not mouse buttons and must stay 0 when marked optional.
            let entries: [(u32, u32); 5] = [
                (0, DIDFT_BUTTON | (3 << 8)),                  // Button 0 -> ofs 0
                (1, DIDFT_BUTTON | (4 << 8)),                  // Button 1 -> ofs 1
                (2, DIDFT_BUTTON | (5 << 8)),                  // Button 2 -> ofs 2
                (3, DIDFT_OPTIONAL | DIDFT_BUTTON | (0 << 8)), // invalid button inst 0 -> stays 0
                (4, DIDFT_OPTIONAL | DIDFT_BUTTON | (2 << 8)), // invalid button inst 2 -> stays 0
            ];
            for (i, (ofs, ty)) in entries.iter().enumerate() {
                ctx.memory
                    .write::<[u32; 4]>(OBJS + (i as u32) * 16, [GUID_BTN_AT, *ofs, *ty, 0]);
            }
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 8, 5, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, DEV, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, DEV), DI_OK);

            // Press mouse buttons 0 and 1 (left and right); leave buttons 2 and 3 up.
            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.mouse.buttons = [user32::KEY_DOWN, user32::KEY_DOWN, 0, 0];
            }
            ctx.memory.write::<[u8; 8]>(STATE, [0xff; 8]);
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 8, STATE),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<[u8; 8]>(STATE),
                [0x80, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
                "instances 3 and 4 must map to mouse buttons 0 and 1; instances 0 and 2 must not"
            );

            // DIDFT_ANYINSTANCE still maps sequentially to buttons 0, 1, 2.
            assert_eq!(IDirectInputDevice::Unacquire(ctx, DEV), DI_OK);
            for i in 0..3u32 {
                ctx.memory.write::<[u32; 4]>(
                    OBJS + i * 16,
                    [GUID_BTN_AT, i, DIDFT_BUTTON | DIDFT_ANYINSTANCE, 0],
                );
            }
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 4, 3, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, DEV, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, DEV), DI_OK);
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 4, STATE),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<[u8; 4]>(STATE), [0x80, 0x80, 0x00, 0x00]);

            // R14: mixing specific button instance 3 (button 0) with DIDFT_ANYINSTANCE must
            // bind the any-instance entry to the next unmatched button (button 1), not button 0.
            assert_eq!(IDirectInputDevice::Unacquire(ctx, DEV), DI_OK);
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_BTN_AT, 0, DIDFT_BUTTON | (3 << 8), 0]);
            ctx.memory.write::<[u32; 4]>(
                OBJS + 16,
                [GUID_BTN_AT, 1, DIDFT_BUTTON | DIDFT_ANYINSTANCE, 0],
            );
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 4, 2, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, DEV, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, DEV), DI_OK);
            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.mouse.buttons = [0, user32::KEY_DOWN, 0, 0];
            }
            ctx.memory.write::<[u8; 4]>(STATE, [0xff; 4]);
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 4, STATE),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<[u8; 4]>(STATE),
                [0x00, 0x80, 0x00, 0x00],
                "any-instance button after instance 3 must read mouse button 1"
            );
        },
    );
}
