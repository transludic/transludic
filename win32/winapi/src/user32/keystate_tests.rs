//! SetKeyboardState, GetKeyboardState and GetKeyState. The expected values come from Wine:
//! dlls/user32/tests/input.c check_get_keyboard_state_/check_get_key_state_ (a down key's 0x80 bit;
//! GetKeyState's high bit, with bits 0x7e clear) and dlls/win32u/input.c NtUserGetKeyState (the
//! byte masked to 0x81 and sign-extended) and NtUserGetKeyboardState (each byte masked to 0x81).
//! The test runs in a process of its own because the key state is the process's.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn set_keyboard_state() {
    in_own_process(concat!(module_path!(), "::set_keyboard_state"), || {
        let mut ctx = context_of(0x10000);
        let ctx = &mut ctx;
        let (set, get) = (0x1000u32, 0x2000u32);
        for i in 0..256 {
            ctx.memory.write::<u8>(set + i, 0);
        }
        // input.c get_key_state_thread: keystate['C'] = 0xff; SetKeyboardState(keystate).
        ctx.memory.write::<u8>(set + b'C' as u32, 0xff);
        ctx.memory.write::<u8>(set + b'T' as u32, 0x01);
        assert!(SetKeyboardState(ctx, set));

        assert!(GetKeyboardState(ctx, get));
        assert_eq!(ctx.memory.read::<u8>(get + b'C' as u32), 0x81);
        assert_eq!(ctx.memory.read::<u8>(get + b'T' as u32), 0x01);
        assert_eq!(ctx.memory.read::<u8>(get + b'X' as u32), 0);

        assert_eq!(GetKeyState(ctx, b'C' as u32) as u16, 0xff81);
        assert_eq!(GetKeyState(ctx, b'T' as u32), 1);
        assert_eq!(GetKeyState(ctx, b'X' as u32), 0);

        // A NULL or unreadable key state: FALSE, ERROR_NOACCESS (Windows faults reading it).
        crate::kernel32::set_last_error(0);
        assert!(!SetKeyboardState(ctx, 0));
        assert_eq!(crate::kernel32::last_error(), 998);
        assert_eq!(
            GetKeyState(ctx, b'C' as u32) as u16,
            0xff81,
            "the state kept"
        );

        // Cleared again.
        ctx.memory.write::<u8>(set + b'C' as u32, 0);
        assert!(SetKeyboardState(ctx, set));
        assert_eq!(GetKeyState(ctx, b'C' as u32), 0);
    });
}
