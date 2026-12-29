//! ToAscii/ToAsciiEx and TranslateMessage with Ctrl (issue 1800). Ported from Wine's
//! dlls/user32/tests/input.c test_ToAscii (passes on Windows, US layout); the other Ctrl column
//! values are the US layout's (Wine: dlls/win32u/input.c kbdus_tables).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::queue_status_tests::{context, window},
    user32::*,
};

const STATE: u32 = 0x1_0000;
const CH: u32 = 0x1_0200;
const MSGP: u32 = 0x1_0800;
const SC_RETURN: u32 = 0x1c;
const SC_A: u32 = 0x1e;
const VK_RETURN: u32 = 0x0d;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_LSHIFT: u32 = 0xa0;
const VK_LCONTROL: u32 = 0xa2;

fn to_ascii(ctx: &mut Context, vk: u32, scan: u32, state: u32) -> (i32, u16) {
    ctx.memory.write::<u16>(CH, 0xffff);
    let ret = ToAscii(ctx, vk, scan, state, CH, 0);
    (ret, ctx.memory.read::<u16>(CH))
}

fn press(ctx: &mut Context, vk: u32) {
    ctx.memory
        .write::<u8>(STATE + vk, ctx.memory.read::<u8>(STATE + vk) | 0x80);
}

// provenance: wine-data dlls/user32/tests/input.c test_ToAscii
#[test]
fn to_ascii_ctrl_and_null_state() {
    let mut ctx = context_of(0x2_0000);
    let ctx = &mut ctx;
    ctx.memory.write::<[u8; 256]>(STATE, [0; 256]);
    assert_eq!(
        to_ascii(ctx, VK_RETURN, SC_RETURN, STATE),
        (1, b'\r' as u16)
    );
    assert_eq!(to_ascii(ctx, b'A' as u32, SC_A, STATE), (1, b'a' as u16));

    press(ctx, VK_CONTROL);
    press(ctx, VK_LCONTROL);
    assert_eq!(
        to_ascii(ctx, VK_RETURN, SC_RETURN, STATE),
        (1, b'\n' as u16)
    );
    assert_eq!(to_ascii(ctx, b'A' as u32, SC_A, STATE), (1, 1));
    // The US layout's Ctrl column (kbdus_tables vk_to_wchars3).
    assert_eq!(to_ascii(ctx, 0xdb, 0x1a, STATE), (1, 0x1b)); // [
    assert_eq!(to_ascii(ctx, 0xdc, 0x2b, STATE), (1, 0x1c)); // backslash
    assert_eq!(to_ascii(ctx, 0x08, 0x0e, STATE), (1, 0x7f)); // backspace
    assert_eq!(to_ascii(ctx, b'1' as u32, 0x02, STATE).0, 0);

    press(ctx, VK_SHIFT);
    press(ctx, VK_LSHIFT);
    assert_eq!(to_ascii(ctx, VK_RETURN, SC_RETURN, STATE).0, 0);
    // Ctrl+Shift column (vk_to_wchars4).
    assert_eq!(to_ascii(ctx, b'6' as u32, 0x07, STATE), (1, 0x1e));
    assert_eq!(to_ascii(ctx, b'2' as u32, 0x03, STATE), (1, 0));

    // Ctrl+Alt: no character (the US layout has no AltGr).
    ctx.memory.write::<[u8; 256]>(STATE, [0; 256]);
    press(ctx, VK_CONTROL);
    press(ctx, VK_MENU);
    assert_eq!(to_ascii(ctx, b'A' as u32, SC_A, STATE).0, 0);

    assert_eq!(to_ascii(ctx, VK_RETURN, SC_RETURN, 0).0, 0);
    assert_eq!(to_ascii(ctx, b'A' as u32, SC_A, 0).0, 0);
    assert_eq!(
        ToAsciiEx(ctx, VK_RETURN, SC_RETURN, 0, CH, 0, 0x0409_0409),
        0
    );
    assert_eq!(ToAsciiEx(ctx, b'A' as u32, SC_A, 0, CH, 0, 0x0409_0409), 0);
}

// provenance: wine-informed dlls/win32u/input.c kbd_tables_vkey_to_wchar
/// TranslateMessage's WM_CHAR for Ctrl+A is 1 (the key state of the messages taken).
#[test]
fn translate_ctrl_a_is_1() {
    in_own_process(concat!(module_path!(), "::translate_ctrl_a_is_1"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        window(ctx);
        keybd_event(ctx, VK_CONTROL, 0x1d, 0, 0.into());
        keybd_event(ctx, b'A' as u32, 0x1e, 0, 0.into());
        let mut chars = vec![];
        for _ in 0..20 {
            if !PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, 1) {
                break;
            }
            let m: [u32; 3] = ctx.memory.read(MSGP);
            if m[1] == 0x0102 {
                chars.push(m[2]);
            }
            TranslateMessage(ctx, Ptr::new(MSGP));
        }
        assert_eq!(chars, [1]);
    });
}

const WSTR: u32 = 0x1_0400;

// provenance: wine-data dlls/user32/tests/input.c test_ToUnicode (utests) and test_ToAscii
/// ToUnicode: the US layout's characters with Shift/Ctrl/Alt, the NUL after them, an empty
/// string for keys without one, 0 for a NULL state.
#[test]
fn to_unicode_utests() {
    const SHIFT: u32 = 1;
    const CTRL: u32 = 2;
    const MENU: u32 = 4;
    const VK_TAB: u32 = 0x09;
    const VK_SPACE: u32 = 0x20;
    const VK_LMENU: u32 = 0xa4;
    // (vk or 0, modifiers, char looked up when vk is 0, expected return, expected string)
    let utests: &[(u32, u32, u8, i32, &[u16])] = &[
        (0, 0, b'a', 1, &[b'a' as u16]),
        (0, SHIFT, b'a', 1, &[b'A' as u16]),
        (0, MENU, b'a', 1, &[b'a' as u16]),
        (0, SHIFT | MENU, b'a', 1, &[b'A' as u16]),
        (0, SHIFT | CTRL | MENU, b'a', 0, &[]),
        (0, CTRL, b'a', 1, &[1]),
        (0, SHIFT | CTRL, b'a', 1, &[1]),
        (VK_TAB, CTRL, 0, 0, &[]),
        (VK_TAB, SHIFT | CTRL, 0, 0, &[]),
        (VK_RETURN, CTRL, 0, 1, &[b'\n' as u16]),
        (VK_RETURN, SHIFT | CTRL, 0, 0, &[]),
        (0, CTRL, b'4', 0, &[]),
        (0, SHIFT | CTRL, b'4', 0, &[]),
        (0, CTRL, b'!', 0, &[]),
        (0, CTRL, b'"', 0, &[]),
        (0, CTRL, b'#', 0, &[]),
        (0, CTRL, b'$', 0, &[]),
        (0, CTRL, b'%', 0, &[]),
        (0, CTRL, b'\'', 0, &[]),
        (0, CTRL, b'(', 0, &[]),
        (0, CTRL, b')', 0, &[]),
        (0, CTRL, b'*', 0, &[]),
        (0, CTRL, b'+', 0, &[]),
        (0, CTRL, b',', 0, &[]),
        (0, CTRL, b'-', 0, &[]),
        (0, CTRL, b'.', 0, &[]),
        (0, CTRL, b'/', 0, &[]),
        (0, CTRL, b':', 0, &[]),
        (0, CTRL, b';', 0, &[]),
        (0, CTRL, b'<', 0, &[]),
        (0, CTRL, b'=', 0, &[]),
        (0, CTRL, b'>', 0, &[]),
        (0, CTRL, b'?', 0, &[]),
        (0, CTRL, b'@', 1, &[]),
        (0, CTRL, b'[', 1, &[0x1b]),
        (0, CTRL, b'\\', 1, &[0x1c]),
        (0, CTRL, b']', 1, &[0x1d]),
        (0, CTRL, b'^', 1, &[0x1e]),
        (0, CTRL, b'_', 1, &[0x1f]),
        (0, CTRL, b'`', 0, &[]),
        (VK_SPACE, 0, 0, 1, &[b' ' as u16]),
        (VK_SPACE, SHIFT, 0, 1, &[b' ' as u16]),
        (VK_SPACE, CTRL, 0, 1, &[b' ' as u16]),
    ];
    let mut ctx = context_of(0x2_0000);
    let ctx = &mut ctx;
    ctx.memory.write::<[u8; 256]>(STATE, [0; 256]);

    ctx.memory.write::<u16>(WSTR + 2, 0xaa);
    assert_eq!(ToUnicode(ctx, VK_RETURN, SC_RETURN, STATE, WSTR, 4, 0), 1);
    assert_eq!(ctx.memory.read::<u16>(WSTR), b'\r' as u16);
    assert_eq!(
        ctx.memory.read::<u16>(WSTR + 2),
        0,
        "NUL-terminated when there's room"
    );

    for (i, &(vk, mods, chr, ret, buf)) in utests.iter().enumerate() {
        let (mut vk, mut mods) = (vk, mods);
        if vk == 0 {
            let r = VkKeyScanW(ctx, u16::from(chr));
            if r == -1 {
                continue;
            }
            vk = (r & 0xff) as u32;
            if r & 0x100 != 0 {
                mods |= SHIFT;
            }
            if r & 0x200 != 0 {
                mods |= CTRL;
            }
        }
        let scan = MapVirtualKeyW(ctx, vk, 0);
        let set = |ctx: &mut Context, vks: [u32; 2], on: bool| {
            for v in vks {
                ctx.memory.write::<u8>(STATE + v, if on { 0x80 } else { 0 });
            }
        };
        set(ctx, [VK_SHIFT, VK_LSHIFT], mods & SHIFT != 0);
        set(ctx, [VK_CONTROL, VK_LCONTROL], mods & CTRL != 0);
        set(ctx, [VK_MENU, VK_LMENU], mods & MENU != 0);
        ctx.memory.write::<u16>(WSTR, 0xcd);
        ctx.memory.write::<u16>(WSTR + 2, 0);
        assert_eq!(
            ToUnicode(ctx, vk, scan, STATE, WSTR, 4, 0),
            ret,
            "{i}: return"
        );
        // (lstrcmpW against the expected string: the units up to the NUL.)
        let got: Vec<u16> = (0..4)
            .map(|k| ctx.memory.read::<u16>(WSTR + 2 * k))
            .take_while(|&c| c != 0)
            .collect();
        assert_eq!(got, buf, "{i}: string");
    }

    for (vk, scan) in [(VK_TAB, 0x0f), (VK_RETURN, SC_RETURN), (b'A' as u32, SC_A)] {
        assert_eq!(ToUnicode(ctx, vk, scan, 0, WSTR, 4, 0), 0);
        assert_eq!(ToUnicodeEx(ctx, vk, scan, 0, WSTR, 4, 0, 0x0409_0409), 0);
    }

    // test_ToAscii: ToUnicode('A') with no keys down is "a" (input.c:3567, US layout).
    ctx.memory.write::<[u8; 256]>(STATE, [0; 256]);
    ctx.memory.write::<u16>(WSTR, 0);
    assert_eq!(ToUnicode(ctx, b'A' as u32, SC_A, STATE, WSTR, 16, 0), 1);
    assert_eq!(
        [
            ctx.memory.read::<u16>(WSTR),
            ctx.memory.read::<u16>(WSTR + 2)
        ],
        [b'a' as u16, 0]
    );
}

// provenance: wine-informed dlls/win32u/input.c NtUserToUnicodeEx
/// A zero size writes nothing; size 1 writes the character without a NUL; a key-up scan code
/// (bit 15) makes no character, for ToAscii too.
#[test]
fn to_unicode_size_and_key_up() {
    let mut ctx = context_of(0x2_0000);
    let ctx = &mut ctx;
    ctx.memory.write::<[u8; 256]>(STATE, [0; 256]);
    ctx.memory.write::<[u16; 2]>(WSTR, [0xcd, 0xcd]);
    assert_eq!(ToUnicode(ctx, b'A' as u32, SC_A, STATE, WSTR, 0, 0), 0);
    assert_eq!(ctx.memory.read::<[u16; 2]>(WSTR), [0xcd, 0xcd]);
    assert_eq!(ToUnicode(ctx, b'A' as u32, SC_A, STATE, WSTR, 1, 0), 1);
    assert_eq!(ctx.memory.read::<[u16; 2]>(WSTR), [b'a' as u16, 0xcd]);
    assert_eq!(
        ToUnicode(ctx, b'A' as u32, SC_A | 0x8000, STATE, WSTR, 4, 0),
        0
    );
    assert_eq!(ctx.memory.read::<u16>(WSTR), 0);
    assert_eq!(to_ascii(ctx, b'A' as u32, SC_A | 0x8000, STATE).0, 0);
}
