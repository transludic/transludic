//! Custom DIDATAFORMAT storage in SetDataFormat and formatted reads (including overlapped
//! slider and POV defaults) in GetDeviceState (Wine: dlls/dinput/tests/device8.c).

use super::*;
use crate::test_util::{context_with, in_own_process};

const DF: u32 = 0x2000;
const OBJS: u32 = 0x2100;
const GUID_KEY_AT: u32 = 0x2200;
const GUID_POV_AT: u32 = 0x2220;
const GUID_SLIDER_AT: u32 = 0x2240;
const STATE: u32 = 0x2300;
const DEV: u32 = 0x5000;

const DIDFT_AXIS: u32 = 0x0000_0003;
const DIDFT_BUTTON: u32 = 0x0000_000c;
const DIDFT_POV: u32 = 0x0000_0010;
const DIDFT_ANYINSTANCE: u32 = 0x00ff_ff00;
const DIDFT_OPTIONAL: u32 = 0x8000_0000;

fn write_guid(ctx: &mut Context, addr: u32, g: GUID) {
    let (d1, d2, d3, d4) = g.0;
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&d1.to_le_bytes());
    b[4..6].copy_from_slice(&d2.to_le_bytes());
    b[6..8].copy_from_slice(&d3.to_le_bytes());
    b[8..16].copy_from_slice(&d4);
    ctx.memory.write::<[u8; 16]>(addr, b);
}

#[test]
fn custom_data_format_overlapped_slider_and_pov() {
    in_own_process(
        concat!(
            module_path!(),
            "::custom_data_format_overlapped_slider_and_pov"
        ),
        || {
            let mut ctx = context_with(0x10_0000);
            let ctx = &mut ctx;
            lock().devices.insert(
                DEV,
                Device {
                    kind: DeviceKind::Keyboard,
                    acquired: false,
                    legacy: false,
                    latch: Default::default(),
                    event: 0,
                    data_format: None,
                },
            );
            write_guid(ctx, GUID_KEY_AT, GUID_KEY);
            write_guid(ctx, GUID_POV_AT, input_guid(0xA36D02F2, 0xC9F3));
            write_guid(ctx, GUID_SLIDER_AT, input_guid(0xA36D02E4, 0xC9F3));

            let write_keys = |ctx: &mut Context, extra_guid: u32, extra_ty: u32| {
                // DIK_A=0x1e, DIK_S=0x1f, DIK_D=0x20, DIK_F=0x21
                for (i, dik) in [0x1eu32, 0x1f, 0x20, 0x21].iter().enumerate() {
                    ctx.memory.write::<[u32; 4]>(
                        OBJS + (i as u32) * 16,
                        [
                            GUID_KEY_AT,
                            i as u32,
                            DIDFT_OPTIONAL | DIDFT_BUTTON | (dik << 8),
                            0,
                        ],
                    );
                }
                ctx.memory
                    .write::<[u32; 4]>(OBJS + 4 * 16, [extra_guid, 0, extra_ty, 0]);
                ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 8, 5, OBJS]);
            };

            // 1. Overlapped slider format: size 8, key D pressed -> keys[2] == 0x80, extra == 0.
            write_keys(
                ctx,
                GUID_SLIDER_AT,
                DIDFT_OPTIONAL | DIDFT_AXIS | DIDFT_ANYINSTANCE,
            );
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, DEV, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, DEV), DI_OK);

            // Press DIK_D (scancode 0x20).
            let key = host::KeyMessage {
                scancode: 0x20,
                vkey: b'D',
                extended: false,
                repeat: false,
                time: None,
            };
            user32::state().input.borrow_mut().on_key(&key, true);
            ctx.memory.write::<[u8; 8]>(STATE, [0xff; 8]);
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 8, STATE),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<[u8; 8]>(STATE),
                [0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00]
            );
            // Wrong cbData returns DIERR_INVALIDPARAM.
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 256, STATE),
                DIERR_INVALIDPARAM
            );

            // 2. Overlapped POV format: unmatched optional POV writes 0xffffffff over keys[0..4].
            assert_eq!(IDirectInputDevice::Unacquire(ctx, DEV), DI_OK);
            write_keys(
                ctx,
                GUID_POV_AT,
                DIDFT_OPTIONAL | DIDFT_POV | DIDFT_ANYINSTANCE,
            );
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, DEV, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, DEV), DI_OK);
            ctx.memory.write::<[u8; 8]>(STATE, [0xaa; 8]);
            assert_eq!(
                IDirectInputDevice::GetDeviceState(ctx, DEV, 8, STATE),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<[u8; 8]>(STATE),
                [0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00]
            );
        },
    );
}
