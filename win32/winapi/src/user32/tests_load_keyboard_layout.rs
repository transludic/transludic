//! LoadKeyboardLayoutEx. Expected values from Wine (dlls/user32/input.c LoadKeyboardLayoutEx and
//! tests/input.c test_LoadKeyboardLayoutEx): a NULL layout to replace gives NULL; otherwise Wine's
//! semi-stub returns its default layout, which for us is the one US layout GetKeyboardLayout gives.

use crate::{test_util::context_of, user32::*};

#[test]
fn load_keyboard_layout_ex_null_layout_is_null() {
    let mut ctx = context_of(0x1_0000);
    assert_eq!(LoadKeyboardLayoutEx(&mut ctx, 0, 0, 0), 0);
}

#[test]
fn load_keyboard_layout_ex_returns_the_current_layout() {
    let mut ctx = context_of(0x1_0000);
    let current = GetKeyboardLayout(&mut ctx, 0);
    assert_eq!(LoadKeyboardLayoutEx(&mut ctx, current, 0, 0), current);
    assert_eq!(LoadKeyboardLayoutEx(&mut ctx, 0x0429_0429, 0, 0), current);
}
