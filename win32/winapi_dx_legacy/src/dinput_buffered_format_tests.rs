//! Buffered GetDeviceData maps dwOfs through the custom DIDATAFORMAT and skips
//! events for device objects absent from the format (C26).

use super::*;
use crate::test_util::{context_with, in_own_process};

const DF: u32 = 0x2000;
const OBJS: u32 = 0x2100;
const GUID_X_AT: u32 = 0x2200;
const GUID_BTN_AT: u32 = 0x2220;
const GUID_KEY_AT: u32 = 0x2240;
const EVENTS: u32 = 0x2400;
const COUNT: u32 = 0x2500;
const MOUSE: u32 = 0x5000;
const KBD: u32 = 0x5100;

const DIDFT_AXIS: u32 = 0x0000_0003;
const DIDFT_BUTTON: u32 = 0x0000_000c;
const DIDFT_ANYINSTANCE: u32 = 0x00ff_ff00;

fn write_guid(ctx: &mut Context, addr: u32, g: GUID) {
    ctx.memory.write::<[u8; 16]>(addr, guid_bytes(&g));
}

#[test]
fn get_device_data_maps_custom_format_and_skips_unmapped_objects() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_device_data_maps_custom_format_and_skips_unmapped_objects"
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
            write_guid(ctx, GUID_X_AT, GUID_XAXIS);
            write_guid(ctx, GUID_BTN_AT, GUID_BUTTON);
            write_guid(ctx, GUID_KEY_AT, GUID_KEY);

            // 1. Custom mouse format: Button 0 (inst 3) at ofs 0, X axis at ofs 4; Y omitted.
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_BTN_AT, 0, DIDFT_BUTTON | (3 << 8), 0]);
            ctx.memory
                .write::<[u32; 4]>(OBJS + 16, [GUID_X_AT, 4, DIDFT_AXIS | DIDFT_ANYINSTANCE, 0]);
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 8, 2, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, MOUSE), DI_OK);

            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.set_buffer_size(false, 16);
                // Anchor initial position, then move by (dx=10, dy=20) and press left button.
                input.move_to(0, 0);
                input.move_to(10, 20);
                input.on_mouse(
                    &host::MouseMessage {
                        x: 10,
                        y: 20,
                        button: host::MouseButton::Left,
                        buttons: host::MouseButton::Left,
                        time: Some(100),
                    },
                    (0, 0),
                );
            }

            // Peek 1 event: should see X axis mapped to ofs 4, without draining.
            ctx.memory.write::<u32>(COUNT, 1);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, MOUSE, 16, EVENTS, COUNT, DIGDD_PEEK),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 1);
            assert_eq!(ctx.memory.read::<u32>(EVENTS), 4, "X mapped to ofs 4");
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 10);

            // Non-peek read of 1 event: takes X (ofs 4); next read of 4 skips Y and takes button 0 (ofs 0).
            ctx.memory.write::<u32>(COUNT, 1);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, MOUSE, 16, EVENTS, COUNT, 0),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 1);
            assert_eq!(ctx.memory.read::<u32>(EVENTS), 4);
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 10);

            ctx.memory.write::<u32>(COUNT, 4);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, MOUSE, 16, EVENTS, COUNT, 0),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<u32>(COUNT),
                1,
                "Y axis event must be skipped"
            );
            assert_eq!(
                ctx.memory.read::<u32>(EVENTS),
                0,
                "Button 0 mapped to ofs 0"
            );
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 0x80);

            // 2. Custom keyboard format: only DIK_D (0x20) at ofs 2; DIK_A (0x1e) omitted.
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_KEY_AT, 2, DIDFT_BUTTON | (0x20 << 8), 0]);
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 4, 1, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, KBD, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, KBD), DI_OK);

            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.set_buffer_size(true, 16);
                input.on_key(
                    &host::KeyMessage {
                        scancode: 0x1e,
                        vkey: b'A',
                        extended: false,
                        repeat: false,
                        time: Some(200),
                    },
                    true,
                );
                input.on_key(
                    &host::KeyMessage {
                        scancode: 0x20,
                        vkey: b'D',
                        extended: false,
                        repeat: false,
                        time: Some(201),
                    },
                    true,
                );
            }

            ctx.memory.write::<u32>(COUNT, 4);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, KBD, 16, EVENTS, COUNT, 0),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<u32>(COUNT),
                1,
                "unmapped DIK_A must be skipped"
            );
            assert_eq!(ctx.memory.read::<u32>(EVENTS), 2, "DIK_D mapped to ofs 2");
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 0x80);

            // 3. NULL rgdod with !peek and finite *pdwInOut drains only that many mapped events.
            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.on_key(
                    &host::KeyMessage {
                        scancode: 0x20,
                        vkey: b'D',
                        extended: false,
                        repeat: false,
                        time: Some(300),
                    },
                    true,
                );
                input.on_key(
                    &host::KeyMessage {
                        scancode: 0x20,
                        vkey: b'D',
                        extended: false,
                        repeat: false,
                        time: Some(301),
                    },
                    false,
                );
            }
            ctx.memory.write::<u32>(COUNT, 0);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, KBD, 16, 0, COUNT, 0),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);

            ctx.memory.write::<u32>(COUNT, 1);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, KBD, 16, 0, COUNT, 0),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 1);

            ctx.memory.write::<u32>(COUNT, 4);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, KBD, 16, EVENTS, COUNT, 0),
                DI_OK
            );
            assert_eq!(
                ctx.memory.read::<u32>(COUNT),
                1,
                "second event must survive a 1-event NULL-buffer discard"
            );
            assert_eq!(ctx.memory.read::<u32>(EVENTS), 2);
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 0);

            // 4. R15: DIGDD_PEEK with count == 0 must write 0 bytes and report count 0.
            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.on_key(
                    &host::KeyMessage {
                        scancode: 0x20,
                        vkey: b'D',
                        extended: false,
                        repeat: false,
                        time: Some(350),
                    },
                    true,
                );
            }
            ctx.memory.write::<[u32; 4]>(EVENTS, [0xdead_beef; 4]);
            ctx.memory.write::<u32>(COUNT, 0);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, KBD, 16, EVENTS, COUNT, DIGDD_PEEK),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
            assert_eq!(
                ctx.memory.read::<[u32; 4]>(EVENTS),
                [0xdead_beef; 4],
                "DIGDD_PEEK with count=0 must not write past the caller's 0-element array"
            );

            // 5. R14 + R22: mouse format with specific button instance 3 at ofs 0 and
            // DIDFT_ANYINSTANCE button at ofs 1 (binds to button 1, omits axes). Moving the
            // mouse 20 times must not overflow an 8-event buffer, and a right-click must arrive
            // at ofs 1 with DI_OK.
            assert_eq!(IDirectInputDevice::Unacquire(ctx, MOUSE), DI_OK);
            ctx.memory
                .write::<[u32; 4]>(OBJS, [GUID_BTN_AT, 0, DIDFT_BUTTON | (3 << 8), 0]);
            ctx.memory.write::<[u32; 4]>(
                OBJS + 16,
                [GUID_BTN_AT, 1, DIDFT_BUTTON | DIDFT_ANYINSTANCE, 0],
            );
            ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 4, 2, OBJS]);
            assert_eq!(IDirectInputDevice::SetDataFormat(ctx, MOUSE, DF), DI_OK);
            assert_eq!(IDirectInputDevice::Acquire(ctx, MOUSE), DI_OK);
            {
                let mut u32_st = user32::lock();
                let input = &mut u32_st.input;
                input.set_buffer_size(false, 8);
                // Clear previous button state, anchor, then generate 20 moves (40 axis deltas).
                input.on_mouse(
                    &host::MouseMessage {
                        x: 0,
                        y: 0,
                        button: host::MouseButton::Left,
                        buttons: host::MouseButton::empty(),
                        time: Some(400),
                    },
                    (0, 0),
                );
                input.set_buffer_size(false, 8);
                for step in 1..=20 {
                    input.move_to(step * 2, step * 3);
                }
                input.on_mouse(
                    &host::MouseMessage {
                        x: 40,
                        y: 60,
                        button: host::MouseButton::Right,
                        buttons: host::MouseButton::Right,
                        time: Some(450),
                    },
                    (0, 0),
                );
            }
            ctx.memory.write::<u32>(COUNT, 8);
            assert_eq!(
                IDirectInputDevice::GetDeviceData(ctx, MOUSE, 16, EVENTS, COUNT, 0),
                DI_OK,
                "unmapped axis moves must not overflow the button-only buffer"
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 1);
            assert_eq!(
                ctx.memory.read::<u32>(EVENTS),
                1,
                "right-click (button 1) must map to ofs 1"
            );
            assert_eq!(ctx.memory.read::<u32>(EVENTS + 4), 0x80);
        },
    );
}
