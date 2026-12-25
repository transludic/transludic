//! Unit tests for MapVirtualKeyExW and GetKeyNameTextA/W.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn key_name_text_and_map_virtual_key_ex_w() {
    in_own_process(
        concat!(module_path!(), "::key_name_text_and_map_virtual_key_ex_w"),
        || {
            let mut ctx = context_of(0x10_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);

            // MapVirtualKeyExW matches MapVirtualKeyW.
            assert_eq!(MapVirtualKeyExW(ctx, b'A' as u32, 0, 0), 0x1e);
            assert_eq!(MapVirtualKeyExW(ctx, 0x1e, 1, 0), b'A' as u32);

            let buf = 0x1_0000;
            // Scancode 0x1e = 'A'
            assert_eq!(GetKeyNameTextA(ctx, 0x1e << 16, buf, 32), 1);
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 2).unwrap(), b"A\0");

            // Extended scancode 0x48 = "Up"
            assert_eq!(GetKeyNameTextA(ctx, (0x48 << 16) | (1 << 24), buf, 32), 2);
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 3).unwrap(), b"Up\0");

            // Wide "Space" (scancode 0x39)
            assert_eq!(GetKeyNameTextW(ctx, 0x39 << 16, buf, 32), 5);
            let got_w: Vec<u16> = (0..5)
                .map(|i| ctx.memory.read::<u16>(buf + i * 2))
                .collect();
            let exp_w: Vec<u16> = "Space".encode_utf16().collect();
            assert_eq!(got_w, exp_w);

            // Truncation respects cchSize including NUL.
            assert_eq!(GetKeyNameTextA(ctx, 0x39 << 16, buf, 3), 2);
            assert_eq!(crate::guest::bytes(&ctx.memory, buf, 3).unwrap(), b"Sp\0");
        },
    );
}
