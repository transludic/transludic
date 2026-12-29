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
            keybd_event(ctx, 0x41, 0x1e, 0, 0.into());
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

/// GetRegisteredRawInputDevices writes count * sizeof(RAWINPUTDEVICE) (12) bytes and no more
/// (Wine: NtUserGetRegisteredRawInputDevices copies the registered array): the dword after the
/// last one stays as it was.
#[test]
fn registered_devices_stay_within_the_buffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::registered_devices_stay_within_the_buffer"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            devices(ctx, &[(1, 2, 0, 0), (1, 6, 0, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 2, 12));
            ctx.memory.write::<[u32; 8]>(DATA, [0xcccc_cccc; 8]);
            ctx.memory.write::<u32>(COUNT, 2);
            assert_eq!(GetRegisteredRawInputDevices(ctx, DATA, COUNT, 12), 2);
            assert_eq!(ctx.memory.read::<u32>(DATA + 12), 1 | 6 << 16);
            assert_eq!(ctx.memory.read::<u32>(DATA + 24), 0xcccc_cccc, "canary");
        },
    );
}

/// A WM_INPUT's data stays readable while the message is queued, however many arrive before
/// the program retrieves them (a load stall with the mouse moving): each handle, retrieved in
/// turn, reads its own motion.
#[test]
fn queued_wm_input_keeps_its_data() {
    in_own_process(
        concat!(module_path!(), "::queued_wm_input_keeps_its_data"),
        || {
            const MOUSEEVENTF_MOVE: u32 = 1;
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            assert!(SetCursorPos(ctx, 50, 50));
            drain(ctx);
            devices(ctx, &[(1, 2, RIDEV_NOLEGACY, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            for i in 0..600 {
                // Right and back: the cursor stays inside the screen.
                let dx: i32 = if i % 2 == 0 { 1 } else { -1 };
                mouse_event(ctx, MOUSEEVENTF_MOVE, dx as u32, 0, 0, 0);
            }
            let got = drain(ctx);
            let inputs: Vec<u32> = got
                .iter()
                .filter(|m| m.0 == WM_INPUT)
                .map(|m| m.2)
                .collect();
            assert_eq!(inputs.len(), 600);
            for (i, &handle) in inputs.iter().enumerate() {
                ctx.memory.write::<u32>(P, 40);
                assert_eq!(
                    GetRawInputData(ctx, handle, RID_INPUT, DATA, P, 16),
                    40,
                    "event {i}"
                );
                let dx: i32 = if i % 2 == 0 { 1 } else { -1 };
                assert_eq!(ctx.memory.read::<i32>(DATA + 28), dx, "event {i}");
            }
        },
    );
}

/// RAWMOUSE fields of a WM_INPUT: (usButtonFlags, lLastX, lLastY, ulExtraInformation).
fn raw_mouse(ctx: &mut Context, handle: u32) -> (u32, i32, i32, u32) {
    ctx.memory.write::<u32>(P, 40);
    assert_eq!(GetRawInputData(ctx, handle, RID_INPUT, DATA, P, 16), 40);
    let r = ctx.memory.read::<[u32; 10]>(DATA);
    (r[5] & 0xffff, r[7] as i32, r[8] as i32, r[9])
}

fn inputs(got: &[(u32, u32, u32)]) -> Vec<u32> {
    got.iter()
        .filter(|m| m.0 == WM_INPUT)
        .map(|m| m.2)
        .collect()
}

/// A host pointer's absolute moves give raw motion from its own previous position: none for
/// the first (no motion known yet), and a SetCursorPos warp in between isn't motion (a program
/// that re-centres the cursor each frame must not see its warps).
#[test]
fn host_moves_give_device_motion() {
    in_own_process(
        concat!(module_path!(), "::host_moves_give_device_motion"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            devices(ctx, &[(1, 2, 0, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            drain(ctx);
            let at = |x, y| {
                let st = super::lock();
                let size = super::window::host_window_size_in(&st).unwrap_or((640, 480));
                st.input.mouse.at_in(x, y, size)
            };
            super::input::inject_host(host::Message::MouseMove(at(60, 40)));
            let got = drain(ctx);
            assert!(inputs(&got).is_empty(), "first move: {got:x?}");
            assert!(SetCursorPos(ctx, 10, 10));
            drain(ctx);
            super::input::inject_host(host::Message::MouseMove(at(62, 39)));
            let got = inputs(&drain(ctx));
            assert_eq!(got.len(), 1);
            assert_eq!(raw_mouse(ctx, got[0]), (0, 2, -1, 0));
        },
    );
}

/// One WM_INPUT per event (Wine: queue_mouse_message's one rawmouse_init): a move with a press
/// is one RAWMOUSE with both, and its extra info.
#[test]
fn one_wm_input_per_mouse_event() {
    in_own_process(
        concat!(module_path!(), "::one_wm_input_per_mouse_event"),
        || {
            const MOVE_LEFTDOWN: u32 = 0x3;
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            assert!(SetCursorPos(ctx, 50, 50));
            devices(ctx, &[(1, 2, 0, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            drain(ctx);
            mouse_event(ctx, MOVE_LEFTDOWN, 2, 0, 0, 0x1234);
            let got = inputs(&drain(ctx));
            assert_eq!(got.len(), 1);
            assert_eq!(raw_mouse(ctx, got[0]), (1, 2, 0, 0x1234));
        },
    );
}

/// Hook answers: WH_MOUSE_LL hooks see input after its raw input is queued (Wine:
/// queue_mouse_message), so one that drops the move, or moves the cursor, changes no WM_INPUT;
/// a dropped press leaves the button up although a later message of the event carries buttons.
#[test]
fn mouse_ll_hook_leaves_raw_input_alone() {
    in_own_process(
        concat!(module_path!(), "::mouse_ll_hook_leaves_raw_input_alone"),
        || {
            use crate::test_util::{CALLBACK_3, ON_CALLBACK};
            const WH_MOUSE_LL: i32 = 14;
            const LEFTDOWN_RIGHTDOWN: u32 = 0x2 | 0x8;
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            assert!(SetCursorPos(ctx, 50, 50));
            devices(ctx, &[(1, 2, 0, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            drain(ctx);
            // Drops moves and left presses, and warps the cursor while at it.
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    assert!(SetCursorPos(ctx, 20, 20));
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_MOUSEMOVE || a[1] == 0x201);
                }))
            });
            assert_ne!(
                SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0),
                0
            );
            mouse_event(ctx, 1, 5, 5, 0, 0);
            let got = drain(ctx);
            assert!(got.iter().all(|m| m.0 != WM_MOUSEMOVE));
            let raws = inputs(&got);
            assert_eq!(raws.len(), 1);
            assert_eq!(raw_mouse(ctx, raws[0]), (0, 5, 5, 0));

            mouse_event(ctx, LEFTDOWN_RIGHTDOWN, 0, 0, 0, 0);
            let got = drain(ctx);
            assert!(got.iter().all(|m| m.0 != 0x201), "{got:x?}");
            assert!(got.iter().any(|m| m.0 == 0x204), "{got:x?}");
            assert!(GetAsyncKeyState(ctx, 1) as u16 & 0x8000 == 0, "left is up");
            assert!(
                GetAsyncKeyState(ctx, 2) as u16 & 0x8000 != 0,
                "right is down"
            );
        },
    );
}

/// The touch path's moves for a program that draws its own cursor (MouseTo, cursor_to's
/// steps) are mouse motion too: each a WM_INPUT, and no WM_MOUSEMOVE under RIDEV_NOLEGACY.
#[test]
fn touch_steps_are_raw_motion() {
    in_own_process(
        concat!(module_path!(), "::touch_steps_are_raw_motion"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            ShowCursor(ctx, false);
            assert!(SetCursorPos(ctx, 50, 50));
            devices(ctx, &[(1, 2, RIDEV_NOLEGACY, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            drain(ctx);
            assert!(super::lock().input.mouse.drives_own());
            super::input::inject_host(host::Message::MouseTo {
                x: 53,
                y: 50,
                home: false,
            });
            let got = drain(ctx);
            assert!(got.iter().all(|m| m.0 != WM_MOUSEMOVE), "{got:x?}");
            assert!(!inputs(&got).is_empty(), "{got:x?}");
        },
    );
}

/// Keys: RIDEV_NOLEGACY's either bit drops the legacy messages (Wine), and the right shift
/// key's RAWKEYBOARD has no RI_KEY_E0 (Wine: queue_keyboard_message).
#[test]
fn keyboard_nolegacy_bit_and_right_shift() {
    in_own_process(
        concat!(module_path!(), "::keyboard_nolegacy_bit_and_right_shift"),
        || {
            const RIDEV_EXCLUDE: u32 = 0x10;
            const KEYEVENTF_EXTENDEDKEY: u32 = 1;
            let mut ctx = context();
            let ctx = &mut ctx;
            create_host_window("raw", 100, 100);
            devices(ctx, &[(1, 6, RIDEV_EXCLUDE, 0)]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            drain(ctx);
            keybd_event(ctx, 0xa1, 0x36, KEYEVENTF_EXTENDEDKEY, 0.into());
            let got = drain(ctx);
            let kinds: Vec<u32> = got.iter().map(|m| m.0).collect();
            assert_eq!(kinds, [WM_INPUT]);
            ctx.memory.write::<u32>(P, 32);
            assert_eq!(GetRawInputData(ctx, got[0].2, RID_INPUT, DATA, P, 16), 32);
            let r = ctx.memory.read::<[u32; 8]>(DATA);
            assert_eq!(r[4], 0x36, "MakeCode 0x36, Flags without RI_KEY_E0");
        },
    );
}
