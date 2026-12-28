// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! IsCharLowerA, HideCaret and DisableProcessWindowsGhosting.

use crate::HANDLE;
use crate::recorded3625::{DOOM, row};
use crate::test_util::context;
use crate::user32::{DisableProcessWindowsGhosting, HideCaret, IsCharLowerA};

#[test]
fn is_char_lower_a_as_recorded() {
    let mut ctx = context();
    let mut got = String::new();
    for first in (0u32..256).step_by(8) {
        let mut bits = 0u32;
        for j in 0..8 {
            // The program passes a signed CHAR: the upper bytes of the slot are its sign.
            let ch = (first + j) as u8 as i8 as u32;
            if IsCharLowerA(&mut ctx, ch) {
                bits |= 1 << j;
            }
        }
        got.push_str(&format!(" {bits:02x}"));
    }
    let want = DOOM
        .lines()
        .find_map(|l| l.strip_prefix("IsCharLowerA:"))
        .unwrap_or_default();
    assert_eq!(got, want);
}

#[test]
fn hide_caret_without_a_caret() {
    let mut ctx = context();
    for (label, window) in [
        ("HideCaret without a caret", HANDLE::from_raw(0x1234)),
        ("HideCaret NULL without a caret", HANDLE::null()),
    ] {
        crate::kernel32::SetLastError(&mut ctx, 0xdead_beef);
        let ok = HideCaret(&mut ctx, window);
        let error = crate::kernel32::GetLastError(&mut ctx);
        assert_eq!(
            format!("{}, error {error:x}", u32::from(ok)),
            row(DOOM, label),
            "{label}"
        );
    }
}

#[test]
fn disable_ghosting_leaves_the_last_error() {
    let mut ctx = context();
    crate::kernel32::SetLastError(&mut ctx, 0xdead_beef);
    DisableProcessWindowsGhosting(&mut ctx);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0xdead_beef);
}
