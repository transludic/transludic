//! The key state that injected keys leave when their messages are retrieved (GetKeyboardState)
//! and the messages they make. Expected values ported from Wine's dlls/user32/tests/input.c
//! test_SendInput_keyboard_messages (attribution only), as Windows has them (todo_state and
//! todo_value rows are where Wine differs): rshift, rshift_ext, lshift_ext, shift_ext,
//! lrshift_ext, rshift_scan (924-963, 1167-1192), unicode, unicode_vkey_ctrl,
//! unicode_vkey_packet (1206-1282), raw_vk_packet_legacy (1566-1570) and numpad_scan_numlock
//! (1293-1314).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};
use runtime::Context;

const INPUTS: u32 = 0x1_0000;
const MSGBUF: u32 = 0x1_0100;
const STATE: u32 = 0x1_0200;
const PM_REMOVE: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 1;
const KEYEVENTF_KEYUP: u32 = 2;
const KEYEVENTF_UNICODE: u32 = 4;
const KEYEVENTF_SCANCODE: u32 = 8;
const WM_KEYDOWN: u32 = 0x100;
const WM_KEYUP: u32 = 0x101;
const WM_CHAR: u32 = 0x102;
const VK_SHIFT: usize = 0x10;
const VK_CONTROL: usize = 0x11;
const VK_LSHIFT: usize = 0xa0;
const VK_RSHIFT: usize = 0xa1;
const VK_LCONTROL: usize = 0xa2;
const VK_PACKET: usize = 0xe7;
const VK_NUMPAD4: usize = 0x64;
const VK_LEFT: usize = 0x25;
/// MAKELONG(1, scan | KF_UP | KF_REPEAT): a key-up's lParam.
const UP: u32 = 0xc000_0000;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    create_host_window("keys", 100, 100);
    ctx
}

/// One INPUT_KEYBOARD through SendInput.
fn send(ctx: &mut Context, vk: u16, scan: u16, flags: u32) {
    ctx.memory.write::<u32>(INPUTS, 1); // INPUT_KEYBOARD
    ctx.memory
        .write::<u32>(INPUTS + 4, u32::from(vk) | u32::from(scan) << 16);
    ctx.memory.write::<u32>(INPUTS + 8, flags);
    ctx.memory.write::<u32>(INPUTS + 12, 0);
    ctx.memory.write::<u32>(INPUTS + 16, 0);
    assert_eq!(SendInput(ctx, 1, INPUTS, 28), 1);
}

/// The queued input messages (message, wParam, lParam), each removed and translated, as the
/// test's message loop does.
fn pump(ctx: &mut Context) -> Vec<(u32, u32, u32)> {
    let mut out = Vec::new();
    // (The host window starts invalid: validated, or WM_PAINT comes back forever.)
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    for _ in 0..100 {
        if !PeekMessageW(ctx, Ptr::new(MSGBUF), HWND::null(), 0, 0, PM_REMOVE) {
            break;
        }
        let m = ctx.memory.read::<[u32; 4]>(MSGBUF);
        if (0x100..=0x109).contains(&m[1]) {
            out.push((m[1], m[2], m[3]));
            TranslateMessage(ctx, Ptr::new(MSGBUF));
        }
    }
    out
}

/// The keys GetKeyboardState reports down.
fn down(ctx: &mut Context) -> Vec<usize> {
    assert!(GetKeyboardState(ctx, STATE));
    (1..256)
        .filter(|&vk| ctx.memory[STATE + vk as u32] & 0x80 != 0)
        .collect()
}

fn clear(ctx: &mut Context) {
    for vk in 0..256 {
        ctx.memory[STATE + vk] = 0;
    }
    assert!(SetKeyboardState(ctx, STATE));
}

#[test]
fn injected_shift_sides() {
    in_own_process(concat!(module_path!(), "::injected_shift_sides"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        pump(ctx);
        // rshift: VK_RSHIFT without the extended flag is the right shift (Wine: the left).
        send(ctx, VK_RSHIFT as u16, 1, 0);
        assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_SHIFT as u32, 0x0001_0001)]);
        assert_eq!(down(ctx), [VK_SHIFT, VK_RSHIFT]);
        send(ctx, VK_RSHIFT as u16, 2, KEYEVENTF_KEYUP);
        assert_eq!(pump(ctx), [(WM_KEYUP, VK_SHIFT as u32, UP | 0x0002_0001)]);
        assert_eq!(down(ctx), [0usize; 0]);
        // lshift_ext, shift_ext: extended is the right shift.
        for vk in [VK_LSHIFT, VK_SHIFT] {
            clear(ctx);
            send(ctx, vk as u16, 1, KEYEVENTF_EXTENDEDKEY);
            pump(ctx);
            assert_eq!(down(ctx), [VK_SHIFT, VK_RSHIFT], "vkey {vk:#x}");
            send(ctx, vk as u16, 2, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
            pump(ctx);
            assert_eq!(down(ctx), [0usize; 0]);
        }
        // rshift_ext.
        send(ctx, VK_RSHIFT as u16, 1, KEYEVENTF_EXTENDEDKEY);
        pump(ctx);
        assert_eq!(down(ctx), [VK_SHIFT, VK_RSHIFT]);
        send(
            ctx,
            VK_RSHIFT as u16,
            2,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
        );
        pump(ctx);
        assert_eq!(down(ctx), [0usize; 0]);
        // lrshift_ext: releasing the right shift leaves the left (and VK_SHIFT) down.
        send(ctx, VK_LSHIFT as u16, 1, 0);
        send(ctx, VK_RSHIFT as u16, 2, KEYEVENTF_EXTENDEDKEY);
        pump(ctx);
        assert_eq!(down(ctx), [VK_SHIFT, VK_LSHIFT, VK_RSHIFT]);
        send(
            ctx,
            VK_RSHIFT as u16,
            3,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
        );
        pump(ctx);
        assert_eq!(down(ctx), [VK_SHIFT, VK_LSHIFT]);
        send(ctx, VK_LSHIFT as u16, 4, KEYEVENTF_KEYUP);
        pump(ctx);
        assert_eq!(down(ctx), [0usize; 0]);
        // rshift_scan: the right shift's scan code is the left shift's state.
        send(ctx, 0, 0x36, KEYEVENTF_SCANCODE);
        assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_SHIFT as u32, 0x0036_0001)]);
        assert_eq!(down(ctx), [VK_SHIFT, VK_LSHIFT]);
        send(ctx, 0, 0x36, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP);
        pump(ctx);
        assert_eq!(down(ctx), [0usize; 0]);
    });
}

#[test]
fn unicode_input_is_a_packet_key() {
    in_own_process(
        concat!(module_path!(), "::unicode_input_is_a_packet_key"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            pump(ctx);
            // unicode: WM_KEYDOWN VK_PACKET (scan 0), then the whole character as WM_CHAR.
            send(ctx, 0, 0x3c0, KEYEVENTF_UNICODE);
            assert_eq!(
                pump(ctx),
                [(WM_KEYDOWN, VK_PACKET as u32, 1), (WM_CHAR, 0x3c0, 1)]
            );
            assert_eq!(down(ctx), [VK_PACKET]);
            send(ctx, 0, 0x3c0, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            assert_eq!(pump(ctx), [(WM_KEYUP, VK_PACKET as u32, UP | 1)]);
            assert_eq!(down(ctx), [0usize; 0]);
            // unicode_vkey_packet: wVk VK_PACKET keeps the scan code's low byte.
            send(ctx, VK_PACKET as u16, 0x3c0, KEYEVENTF_UNICODE);
            assert_eq!(
                pump(ctx),
                [(WM_KEYDOWN, VK_PACKET as u32, 1), (WM_CHAR, 0xc0, 1)]
            );
            send(
                ctx,
                VK_PACKET as u16,
                0x3c0,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
            );
            pump(ctx);
            // raw_vk_packet_legacy: VK_PACKET without KEYEVENTF_UNICODE has no character.
            send(ctx, VK_PACKET as u16, 1, 0);
            assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_PACKET as u32, 0x0001_0001)]);
            assert_eq!(down(ctx), [VK_PACKET]);
            send(ctx, VK_PACKET as u16, 2, KEYEVENTF_KEYUP);
            pump(ctx);
            // unicode_vkey_ctrl: another vkey is that key, with the scan code's low byte.
            send(ctx, VK_CONTROL as u16, 0x3c0, KEYEVENTF_UNICODE);
            assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_CONTROL as u32, 0x00c0_0001)]);
            assert_eq!(down(ctx), [VK_CONTROL, VK_LCONTROL]);
            send(
                ctx,
                VK_CONTROL as u16,
                0x3c0,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
            );
            pump(ctx);
            assert_eq!(down(ctx), [0usize; 0]);
        },
    );
}

#[test]
fn numpad_scan_codes_follow_numlock() {
    in_own_process(
        concat!(module_path!(), "::numpad_scan_codes_follow_numlock"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            pump(ctx);
            // numpad_scan: NumLock off, the keypad's 4 is VK_LEFT.
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE);
            assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_LEFT as u32, 0x004b_0001)]);
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP);
            pump(ctx);
            // numpad_scan_numlock: NumLock on, it is VK_NUMPAD4 (Wine: VK_LEFT).
            send(ctx, 0, 0x45, KEYEVENTF_SCANCODE);
            send(ctx, 0, 0x45, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP);
            pump(ctx);
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE);
            assert_eq!(
                pump(ctx),
                [
                    (WM_KEYDOWN, VK_NUMPAD4 as u32, 0x004b_0001),
                    (WM_CHAR, '4' as u32, 0x004b_0001)
                ]
            );
            assert_eq!(down(ctx), [VK_NUMPAD4]);
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP);
            assert_eq!(pump(ctx), [(WM_KEYUP, VK_NUMPAD4 as u32, UP | 0x004b_0001)]);
            // Shift held un-NumLocks the keypad (Wine: server/queue.c queue_keyboard_message,
            // "send numpad vkeys if NumLock is active" and VK_SHIFT up): VK_LEFT, no character.
            send(ctx, VK_SHIFT as u16, 0, 0);
            pump(ctx);
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE);
            assert_eq!(pump(ctx), [(WM_KEYDOWN, VK_LEFT as u32, 0x004b_0001)]);
            send(ctx, 0, 0x4b, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP);
            send(ctx, VK_SHIFT as u16, 0, KEYEVENTF_KEYUP);
            pump(ctx);
        },
    );
}

/// One SendInput array: NumLock pressed and released, then the keypad's 4. Wine's server takes
/// the INPUTs in order (server/queue.c queue_keyboard_message per input), so the 4 sees
/// NumLock on: VK_NUMPAD4. And NumLock pressed again in the next array, then the 4: VK_LEFT.
#[test]
fn numlock_within_one_send_input() {
    in_own_process(
        concat!(module_path!(), "::numlock_within_one_send_input"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            pump(ctx);
            let keys: [(u16, u32); 4] = [
                (0x45, KEYEVENTF_SCANCODE),
                (0x45, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
                (0x4b, KEYEVENTF_SCANCODE),
                (0x4b, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
            ];
            let send_all = |ctx: &mut Context| {
                for (i, (scan, flags)) in (0u32..).zip(keys) {
                    let at = INPUTS + i * 28;
                    ctx.memory.write::<u32>(at, 1); // INPUT_KEYBOARD
                    ctx.memory.write::<u32>(at + 4, u32::from(scan) << 16);
                    ctx.memory.write::<u32>(at + 8, flags);
                    ctx.memory.write::<u32>(at + 12, 0);
                    ctx.memory.write::<u32>(at + 16, 0);
                }
                assert_eq!(SendInput(ctx, 4, INPUTS, 28), 4);
            };
            send_all(ctx);
            let msgs = pump(ctx);
            assert!(
                msgs.contains(&(WM_KEYDOWN, VK_NUMPAD4 as u32, 0x004b_0001)),
                "{msgs:x?}"
            );
            send_all(ctx);
            let msgs = pump(ctx);
            assert!(
                msgs.contains(&(WM_KEYDOWN, VK_LEFT as u32, 0x004b_0001)),
                "{msgs:x?}"
            );
        },
    );
}
