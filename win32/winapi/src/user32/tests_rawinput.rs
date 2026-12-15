//! Raw input (rawinput.rs). Expected values ported from Wine's dlls/user32/tests/input.c
//! (attribution only): test_RegisterRawInputDevices (argument checks, the registered list in
//! usage order, RIDEV_INPUTSINK needing a target, RIDEV_DEVNOTIFY arrivals only for a target),
//! test_GetRawInputData (a NULL handle) and test_SendInput_keyboard_messages' raw_legacy /
//! raw_nolegacy (a WM_INPUT before the legacy message; none of those with RIDEV_NOLEGACY). The
//! RAWMOUSE of a relative move is MSDN's (MOUSE_MOVE_RELATIVE, lLastX/lLastY the motion).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const P: u32 = 0x1_0000;
const DEVS: u32 = 0x1_0100;
const COUNT: u32 = 0x1_0200;
const MSGBUF: u32 = 0x1_0300;
const DATA: u32 = 0x1_0400;
const RIDEV_REMOVE: u32 = 1;
const RIDEV_NOLEGACY: u32 = 0x30;
const RIDEV_INPUTSINK: u32 = 0x100;
const RIDEV_DEVNOTIFY: u32 = 0x2000;
const WM_INPUT: u32 = 0xff;
const WM_INPUT_DEVICE_CHANGE: u32 = 0xfe;
const WM_MOUSEMOVE: u32 = 0x200;
const WM_KEYDOWN: u32 = 0x100;
const RID_INPUT: u32 = 0x1000_0003;
const PM_REMOVE: u32 = 1;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    super::rawinput::reset();
    ctx
}

/// RAWINPUTDEVICEs at DEVS: (page, usage, flags, target).
fn devices(ctx: &mut Context, devs: &[(u16, u16, u32, u32)]) {
    for (i, d) in devs.iter().enumerate() {
        let at = DEVS + 12 * i as u32;
        ctx.memory
            .write::<u32>(at, u32::from(d.0) | u32::from(d.1) << 16);
        ctx.memory.write::<u32>(at + 4, d.2);
        ctx.memory.write::<u32>(at + 8, d.3);
    }
}

fn last_error(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

/// Every queued input message (message, wParam, lParam), removed.
fn drain(ctx: &mut Context) -> Vec<(u32, u32, u32)> {
    let mut out = Vec::new();
    // (The host window starts invalid: validated, or WM_PAINT comes back forever.)
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    for _ in 0..1000 {
        if !PeekMessageA(ctx, Ptr::new(MSGBUF), HWND::null(), 0, 0, PM_REMOVE) {
            break;
        }
        let m = ctx.memory.read::<[u32; 4]>(MSGBUF);
        // (Input messages only: no paints or timers.)
        if matches!(m[1], 0xfe | 0xff | 0x100..=0x109 | 0x200..=0x20e) {
            out.push((m[1], m[2], m[3]));
        }
    }
    out
}

#[test]
fn register_raw_input_devices() {
    in_own_process(
        concat!(module_path!(), "::register_raw_input_devices"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = create_host_window("raw", 100, 100);
            drain(ctx);
            // HID_USAGE_GENERIC_GAMEPAD (5), HID_USAGE_GENERIC_JOYSTICK (4).
            devices(ctx, &[(1, 5, 0, 0), (1, 4, 0, 0)]);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!RegisterRawInputDevices(ctx, 0, 0, 0));
            assert_eq!(last_error(ctx), 87);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!RegisterRawInputDevices(ctx, DEVS, 2, 0));
            assert_eq!(last_error(ctx), 87);
            // A 64-bit RAWINPUTDEVICE's size isn't a 32-bit program's sizeof(rid) (12; Wine's
            // input.c passes sizeof(rid) and expects TRUE).
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!RegisterRawInputDevices(ctx, DEVS, 2, 16));
            assert_eq!(last_error(ctx), 87);
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));

            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(GetRegisteredRawInputDevices(ctx, 0, 0, 0), u32::MAX);
            assert_eq!(last_error(ctx), 87);
            assert_eq!(GetRegisteredRawInputDevices(ctx, 0, COUNT, 0), u32::MAX);
            ctx.memory.write::<u32>(COUNT, 0);
            assert_eq!(GetRegisteredRawInputDevices(ctx, 0, COUNT, 12), 0);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 2);
            ctx.memory.write::<u32>(COUNT, 0);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(GetRegisteredRawInputDevices(ctx, DEVS, COUNT, 12), u32::MAX);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
            assert_eq!(last_error(ctx), 87);
            ctx.memory.write::<u32>(COUNT, 1);
            assert_eq!(GetRegisteredRawInputDevices(ctx, DEVS, COUNT, 12), u32::MAX);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 2);
            assert_eq!(last_error(ctx), 122);
            ctx.memory.write::<[u32; 8]>(DEVS, [0; 8]);
            ctx.memory.write::<u32>(COUNT, 2);
            assert_eq!(GetRegisteredRawInputDevices(ctx, DEVS, COUNT, 12), 2);
            assert_eq!(ctx.memory.read::<u32>(DEVS), 1 | 4 << 16);
            assert_eq!(ctx.memory.read::<u32>(DEVS + 12), 1 | 5 << 16);

            // RIDEV_INPUTSINK needs a target.
            devices(
                ctx,
                &[(1, 4, RIDEV_INPUTSINK, 0), (1, 5, RIDEV_INPUTSINK, 0)],
            );
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!RegisterRawInputDevices(ctx, DEVS, 2, 12));
            assert_eq!(last_error(ctx), 87);
            let h = hwnd.to_raw();
            devices(
                ctx,
                &[(1, 4, RIDEV_INPUTSINK, h), (1, 5, RIDEV_INPUTSINK, h)],
            );
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));

            // RIDEV_DEVNOTIFY: arrivals of the mouse and keyboard, only to a target.
            devices(
                ctx,
                &[(1, 2, RIDEV_DEVNOTIFY, 0), (1, 6, RIDEV_DEVNOTIFY, 0)],
            );
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));
            assert!(drain(ctx).iter().all(|m| m.0 != WM_INPUT_DEVICE_CHANGE));
            devices(
                ctx,
                &[(1, 2, RIDEV_DEVNOTIFY, h), (1, 6, RIDEV_DEVNOTIFY, h)],
            );
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));
            let changes = drain(ctx)
                .iter()
                .filter(|m| m.0 == WM_INPUT_DEVICE_CHANGE)
                .count();
            assert!(changes >= 2, "got {changes} messages");

            // RIDEV_REMOVE with a target is refused; without, the usage goes.
            devices(ctx, &[(1, 4, RIDEV_REMOVE, h)]);
            assert!(!RegisterRawInputDevices(ctx, DEVS, 1, 12));
            devices(ctx, &[(1, 4, RIDEV_REMOVE, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            ctx.memory.write::<u32>(COUNT, 0);
            assert_eq!(GetRegisteredRawInputDevices(ctx, 0, COUNT, 12), 0);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);

            // A NULL raw input handle.
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(GetRawInputData(ctx, 0, RID_INPUT, 0, P, 16), u32::MAX);
            assert_eq!(last_error(ctx), 6);
        },
    );
}

/// A registered mouse gets a WM_INPUT before each WM_MOUSEMOVE, its RAWMOUSE the relative
/// motion; with RIDEV_NOLEGACY only the WM_INPUT. The keyboard's: the key's scan code, VKey and
/// message.
#[test]
fn wm_input_for_mouse_and_keyboard() {
    in_own_process(
        concat!(module_path!(), "::wm_input_for_mouse_and_keyboard"),
        || {
            const MOUSEEVENTF_MOVE: u32 = 1;
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            assert!(SetCursorPos(ctx, 50, 50));
            drain(ctx);
            // Nothing registered: no WM_INPUT.
            mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 3, 0, 0);
            let got = drain(ctx);
            assert!(got.iter().all(|m| m.0 != WM_INPUT));
            assert!(got.iter().any(|m| m.0 == WM_MOUSEMOVE));

            devices(ctx, &[(1, 2, 0, 0), (1, 6, 0, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));
            mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 3, 0, 0);
            let got = drain(ctx);
            let kinds: Vec<u32> = got.iter().map(|m| m.0).collect();
            assert_eq!(kinds, [WM_INPUT, WM_MOUSEMOVE]);
            let (_, wparam, handle) = got[0];
            assert_eq!(wparam & 0xff, 0); // RIM_INPUT
            ctx.memory.write::<u32>(P, 0);
            assert_eq!(GetRawInputData(ctx, handle, RID_INPUT, 0, P, 16), 0);
            assert_eq!(ctx.memory.read::<u32>(P), 40);
            assert_eq!(
                GetRawInputData(ctx, handle, RID_INPUT, DATA, P, 15),
                u32::MAX
            );
            assert_eq!(last_error(ctx), 87);
            ctx.memory.write::<u32>(P, 39);
            assert_eq!(
                GetRawInputData(ctx, handle, RID_INPUT, DATA, P, 16),
                u32::MAX
            );
            assert_eq!(last_error(ctx), 122);
            ctx.memory.write::<u32>(P, 40);
            assert_eq!(GetRawInputData(ctx, handle, RID_INPUT, DATA, P, 16), 40);
            let r = ctx.memory.read::<[u32; 10]>(DATA);
            assert_eq!((r[0], r[1], r[3]), (0, 40, 0)); // RIM_TYPEMOUSE, dwSize, wParam
            assert_eq!(r[4] & 0xffff, 0); // usFlags: MOUSE_MOVE_RELATIVE
            assert_eq!(r[5], 0); // no button
            assert_eq!((r[7] as i32, r[8] as i32), (5, 3));

            // RIDEV_NOLEGACY: no WM_MOUSEMOVE.
            devices(ctx, &[(1, 2, RIDEV_NOLEGACY, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            mouse_event(ctx, MOUSEEVENTF_MOVE, 2, 0, 0, 0);
            let kinds: Vec<u32> = drain(ctx).iter().map(|m| m.0).collect();
            assert_eq!(kinds, [WM_INPUT]);

            // The keyboard: WM_INPUT, then WM_KEYDOWN.
            keybd_event(ctx, 0x41, 0x1e, 0, 0);
            let got = drain(ctx);
            let kinds: Vec<u32> = got.iter().map(|m| m.0).collect();
            assert_eq!(kinds, [WM_INPUT, WM_KEYDOWN]);
            ctx.memory.write::<u32>(P, 32);
            assert_eq!(GetRawInputData(ctx, got[0].2, RID_INPUT, DATA, P, 16), 32);
            let r = ctx.memory.read::<[u32; 8]>(DATA);
            assert_eq!((r[0], r[1]), (1, 32)); // RIM_TYPEKEYBOARD
            assert_eq!(r[4], 0x1e); // MakeCode, Flags 0 (a press)
            assert_eq!(r[5] >> 16, 0x41); // VKey
            assert_eq!(r[6], WM_KEYDOWN); // Message
        },
    );
}
