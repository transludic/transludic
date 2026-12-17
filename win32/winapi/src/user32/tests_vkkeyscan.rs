//! VkKeyScanA/W/ExA/ExW: the virtual key and shift state that type a character on the US layout.
//! Expected values from Wine's US keyboard table and its lookup (dlls/win32u/input.c kbdus_tables,
//! kbd_tables_wchar_to_vkey; dlls/user32/input.c VkKeyScanA): the high byte is 1 for shift, 2 for
//! control, 3 for both; -1 for a character no key types.

use crate::{test_util::context_of, user32::*};

#[test]
fn vk_key_scan_us_layout() {
    let mut ctx = context_of(0x1_0000);
    let ctx = &mut ctx;
    for (ch, want) in [
        (b'a', 0x0041u16),
        (b'z', 0x005a),
        (b'A', 0x0141),
        (b'1', 0x0031),
        (b'!', 0x0131),
        (b'@', 0x0132),
        (b'^', 0x0136),
        (b'*', 0x0138), // shift+8 comes before the keypad's VK_MULTIPLY
        (b'+', 0x01bb), // shift+= before VK_ADD
        (b'-', 0x00bd), // VK_OEM_MINUS before VK_SUBTRACT
        (b'.', 0x00be), // VK_OEM_PERIOD before VK_DECIMAL
        (b'/', 0x00bf),
        (b'0', 0x0030), // the digit row before the keypad
        (b'`', 0x00c0),
        (b'~', 0x01c0),
        (b'\\', 0x00dc),
        (b'|', 0x01dc),
        (b'[', 0x00db),
        (b'}', 0x01dd),
        (b'\'', 0x00de),
        (b'"', 0x01de),
        (b' ', 0x0020),
        (b'\t', 0x0009),
        (b'\r', 0x000d),
        (b'\n', 0x020d), // control+return
        (0x08, 0x0008),  // backspace
        (0x7f, 0x0208),  // control+backspace
        (0x1b, 0x001b),  // escape, ahead of control+[
        (0x1c, 0x02dc),  // control+backslash
        (0x1d, 0x02dd),  // control+]
        (0x1e, 0x0336),  // control+shift+6
        (0x1f, 0x03bd),  // control+shift+minus
        (0x03, 0x0003),  // VK_CANCEL
        (0x00, 0x0332),  // control+shift+2
        (0x01, 0x0241),  // control+A
        (0x1a, 0x025a),  // control+Z
        (0xe9, 0xffff),  // é: no key on the US layout
        (0x80, 0xffff),
    ] {
        assert_eq!(
            VkKeyScanA(ctx, u32::from(ch)) as u16,
            want,
            "VkKeyScanA({ch:#x})"
        );
        assert_eq!(
            VkKeyScanExA(ctx, u32::from(ch), 0x0409_0409) as u16,
            want,
            "VkKeyScanExA({ch:#x})"
        );
        // Code page 1252 maps ASCII to the same code points and 0x80-0xff to wide characters
        // past ASCII, so VkKeyScanW agrees on every byte.
        assert_eq!(
            VkKeyScanW(ctx, u16::from(ch)) as u16,
            want,
            "VkKeyScanW({ch:#x})"
        );
    }
    // Only the low byte of the CHAR's stack slot counts.
    assert_eq!(VkKeyScanA(ctx, 0xffff_ff61), 0x41);
    // Wide characters past ASCII: none on the US layout.
    assert_eq!(VkKeyScanW(ctx, 0x20ac), -1);
    assert_eq!(VkKeyScanExW(ctx, 0x00e9, 0x0409_0409), -1);
    assert_eq!(VkKeyScanExW(ctx, u16::from(b'Q'), 0x0409_0409), 0x0151);
}
