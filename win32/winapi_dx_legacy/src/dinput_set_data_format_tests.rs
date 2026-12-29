//! SetDataFormat validation: rejects dwSize == 0 and required objects absent from
//! the device, and logs faked! when DIDF_ABSAXIS is requested on a mouse (C32).

use super::*;
use crate::test_util::{context_with, in_own_process};

const DF: u32 = 0x2000;
const OBJS: u32 = 0x2100;
const GUID_BTN_AT: u32 = 0x2200;
const GUID_POV_AT: u32 = 0x2220;
const GUID_X_AT: u32 = 0x2240;
const MOUSE: u32 = 0x5000;
const KBD: u32 = 0x5100;

const DIDF_ABSAXIS: u32 = 0x0000_0001;
const DIDF_RELAXIS: u32 = 0x0000_0002;
const DIDFT_AXIS: u32 = 0x0000_0003;
const DIDFT_BUTTON: u32 = 0x0000_000c;
const DIDFT_POV: u32 = 0x0000_0010;
const DIDFT_ANYINSTANCE: u32 = 0x00ff_ff00;
const DIDFT_OPTIONAL: u32 = 0x8000_0000;

fn write_guid(ctx: &mut Context, addr: u32, g: GUID) {
    ctx.memory.write::<[u8; 16]>(addr, guid_bytes(&g));
}

#[test]
fn set_data_format_validates_size_required_objects_and_logs_absaxis() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_data_format_validates_size_required_objects_and_logs_absaxis"
        ),
        || {
            let mut ctx = context_with(0x10_0000);
            let ctx = &mut ctx;
            lock().devices.insert(
                MOUSE,
                Device {
                    kind: DeviceKind::Mouse,
                    acquired: false,
                    legacy: false,
                    latch: Default::default(),
                    event: 0,
                    data_format: None,
                },
            );
            lock().devices.insert(
                KBD,
                Device {
                    kind: DeviceKind::Keyboard,
                    acquired: false,
                    legacy: false,
                    latch: Default::default(),
                    event: 0,
                    data_format: None,
                },
            );
            write_guid(ctx, GUID_BTN_AT, GUID_BUTTON);
            write_guid(ctx, GUID_POV_AT, input_guid(0xA36D02F2, 0xC9F3));
            write_guid(ctx, GUID_X_AT, GUID_XAXIS);

            // 1. dwSize == 0 must be refused (Wine: device.c dinput_device_SetDataFormat).
            ctx.memory.write::<[u32; 6]>(DF, [0, 0, 0, 0, 0, 0]);
            assert_eq!(
                IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF),
                DIERR_INVALIDPARAM,
                "dwSize == 0 must return DIERR_INVALIDPARAM"
            );

            // 2. 8 required buttons on a 5-button mouse must be refused so the program can fall back.
            for i in 0..8u32 {
                ctx.memory.write::<[u32; 4]>(
                    OBJS + i * 16,
                    [GUID_BTN_AT, i, DIDFT_BUTTON | DIDFT_ANYINSTANCE, 0],
                );
            }
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_RELAXIS, 8, 8, OBJS]);
            assert_eq!(
                IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF),
                DIERR_INVALIDPARAM,
                "8 required mouse buttons must fail"
            );

            // 3. Fallback to 4 required buttons succeeds; 2 required + 6 optional (c_dfDIMouse2) succeeds.
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_RELAXIS, 4, 4, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);

            for i in 2..8u32 {
                ctx.memory.write::<[u32; 4]>(
                    OBJS + i * 16,
                    [
                        GUID_BTN_AT,
                        i,
                        DIDFT_OPTIONAL | DIDFT_BUTTON | DIDFT_ANYINSTANCE,
                        0,
                    ],
                );
            }
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_RELAXIS, 8, 8, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);

            // 4. Required POV on mouse fails; optional POV succeeds.
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_POV_AT, 0, DIDFT_POV | DIDFT_ANYINSTANCE, 0]);
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_RELAXIS, 4, 1, OBJS]);
            assert_eq!(
                IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF),
                DIERR_INVALIDPARAM,
                "required POV on mouse must fail"
            );
            ctx.memory.write::<[u32; 4]>(
                OBJS,
                [
                    GUID_POV_AT,
                    0,
                    DIDFT_OPTIONAL | DIDFT_POV | DIDFT_ANYINSTANCE,
                    0,
                ],
            );
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);

            // 5. Required axis on keyboard fails.
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_X_AT, 0, DIDFT_AXIS | DIDFT_ANYINSTANCE, 0]);
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_RELAXIS, 4, 1, OBJS]);
            assert_eq!(
                IDirectInputDevice::SetDataFormat(ctx, KBD, DF),
                DIERR_INVALIDPARAM,
                "required axis on keyboard must fail"
            );

            // 6. DIDF_ABSAXIS on mouse succeeds and records a faked! entry.
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_X_AT, 0, DIDFT_AXIS | DIDFT_ANYINSTANCE, 0]);
            ctx.memory
                .write::<[u32; 6]>(DF, [24, 16, DIDF_ABSAXIS, 4, 1, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);
            let faked = crate::faked::snapshot();
            assert!(
                faked.iter().any(|(_, area, what, count)| {
                    *area == "dinput" && *count > 0 && what.contains("DIDF_ABSAXIS")
                }),
                "expected faked! entry for DIDF_ABSAXIS on mouse, got {faked:?}"
            );
        },
    );
}
