//! The clipboard's synthesized formats and setting rule for a 64-bit caller.
//!
//! Order and errors: Wine's dlls/user32/tests/clipboard.c (test_synthesized,
//! set_clipboard_data_thread).

use crate::{
    test_util::{call_win64, context_of, in_own_process},
    user32::*,
};

const CF_TEXT: u64 = 1;
const CF_OEMTEXT: u64 = 7;
const CF_UNICODETEXT: u64 = 13;
const CF_LOCALE: u64 = 16;

#[test]
fn text_formats_for_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::text_formats_for_a_64_bit_caller"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let text = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, 5);
            let p = crate::kernel32::GlobalLock(ctx, text);
            crate::guest::write_bytes(&mut ctx.memory, p, b"wide\0");
            crate::kernel32::GlobalUnlock(ctx, text);

            assert_eq!(call_win64(ctx, OpenClipboard_win64, &[0]), 1);
            assert_eq!(call_win64(ctx, EmptyClipboard_win64, &[]), 1);
            assert_eq!(
                call_win64(ctx, SetClipboardData_win64, &[CF_TEXT, u64::from(text)]),
                u64::from(text)
            );
            assert_eq!(call_win64(ctx, CloseClipboard_win64, &[]), 1);
            assert_eq!(
                call_win64(ctx, SetClipboardData_win64, &[CF_TEXT, u64::from(text)]),
                0,
                "not open"
            );
            assert_eq!(call_win64(ctx, CountClipboardFormats_win64, &[]), 4);

            assert_eq!(call_win64(ctx, OpenClipboard_win64, &[0]), 1);
            let mut seen = Vec::new();
            let mut format = 0;
            for _ in 0..8 {
                format = call_win64(ctx, EnumClipboardFormats_win64, &[format]);
                if format == 0 {
                    break;
                }
                seen.push(format);
            }
            assert_eq!(seen, [CF_TEXT, CF_LOCALE, CF_OEMTEXT, CF_UNICODETEXT]);
            let wide = call_win64(ctx, GetClipboardData_win64, &[CF_UNICODETEXT]) as u32;
            assert_ne!(wide, 0);
            let p = crate::kernel32::GlobalLock(ctx, wide);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, p, 10),
                Some(&b"w\0i\0d\0e\0\0\0"[..])
            );
            crate::kernel32::GlobalUnlock(ctx, wide);
            assert_eq!(call_win64(ctx, CloseClipboard_win64, &[]), 1);
        },
    );
}
