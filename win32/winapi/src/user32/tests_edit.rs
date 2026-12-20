//! The Edit control's messages. Expected values are Wine's own checks, ported from
//! dlls/user32/tests/edit.c (test_edit_control_limittext, test_espassword's
//! EM_GETPASSWORDCHAR, test_edit_control_3's EM_REPLACESEL limit, the EM_SETSEL/EM_GETSEL
//! ordering of test_edit_control_1).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const TEXT: u32 = 0x1_1000;
const BUF: u32 = 0x1_2000;
const ES_MULTILINE: u32 = 0x4;
const ES_UPPERCASE: u32 = 0x8;
const ES_PASSWORD: u32 = 0x20;
const ES_READONLY: u32 = 0x800;
const ES_NUMBER: u32 = 0x2000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn put(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn edit(ctx: &mut runtime::Context, style: u32, title: &[u8]) -> u32 {
    put(ctx, NAME, b"EDIT");
    put(ctx, TEXT, title);
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(TEXT),
        style,
        10,
        10,
        CW::from_abi(300),
        CW::from_abi(30),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h.to_raw()
}

fn text(ctx: &mut runtime::Context, h: u32) -> Vec<u8> {
    let n = send_message(ctx, h, 0xd, 100, BUF);
    crate::guest::bytes(&ctx.memory, BUF, n as usize)
        .unwrap()
        .to_vec()
}

#[test]
fn edit_limit_and_selection() {
    in_own_process(
        concat!(module_path!(), "::edit_limit_and_selection"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let h = edit(ctx, 0, b"Test Text");
            assert_eq!(text(ctx, h), b"Test Text");
            assert_eq!(send_message(ctx, h, 0xd5, 0, 0), 30000);
            send_message(ctx, h, 0xc5, 0, 0);
            assert_eq!(send_message(ctx, h, 0xd5, 0, 0), 2147483646);
            let m = edit(ctx, ES_MULTILINE, b"");
            assert_eq!(send_message(ctx, m, 0xd5, 0, 0), 30000);
            send_message(ctx, m, 0xc5, 0, 0);
            assert_eq!(send_message(ctx, m, 0xd5, 0, 0), 4294967295);
            // EM_SETSEL(5, 2): EM_GETSEL is ordered.
            send_message(ctx, h, 0xb1, 5, 2);
            assert_eq!(send_message(ctx, h, 0xb0, 0, 0), 2 | (5 << 16));
            // EM_SETSEL(0, -1) selects everything; EM_REPLACESEL takes the limit.
            send_message(ctx, h, 0xc5, 5, 0);
            send_message(ctx, h, 0xb1, 0, u32::MAX);
            put(ctx, TEXT, b"Hello, no wine");
            send_message(ctx, h, 0xc2, 0, TEXT);
            assert_eq!(text(ctx, h), b"Hello");
            // WM_SETTEXT ignores the limit (Wine: EDIT_WM_SetText).
            put(ctx, TEXT, b"abcdefgh");
            assert_eq!(send_message(ctx, h, 0xc, 0, TEXT), 1);
            assert_eq!(text(ctx, h), b"abcdefgh");
            assert_eq!(send_message(ctx, h, 0xe, 0, 0), 8);
            assert_eq!(send_message(ctx, h, 0xb0, 0, 0), 0);
            assert_eq!(send_message(ctx, h, 0xb8, 0, 0), 0);
        },
    );
}

#[test]
fn edit_styles_filter_chars() {
    in_own_process(
        concat!(module_path!(), "::edit_styles_filter_chars"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            // test_espassword: '*' by default.
            let p = edit(ctx, ES_PASSWORD, b"");
            assert_eq!(send_message(ctx, p, 0xd2, 0, 0), u32::from(b'*'));
            // ES_NUMBER refuses non-digits; ES_UPPERCASE converts; ES_READONLY refuses all.
            let n = edit(ctx, ES_NUMBER, b"");
            for c in b"1a2" {
                send_message(ctx, n, 0x102, u32::from(*c), 0);
            }
            assert_eq!(text(ctx, n), b"12");
            assert_eq!(send_message(ctx, n, 0xb8, 0, 0), 1);
            let u = edit(ctx, ES_UPPERCASE, b"");
            send_message(ctx, u, 0x102, u32::from(b'q'), 0);
            assert_eq!(text(ctx, u), b"Q");
            let r = edit(ctx, ES_READONLY, b"x");
            send_message(ctx, r, 0x102, u32::from(b'y'), 0);
            send_message(ctx, r, 0x102, 8, 0);
            assert_eq!(text(ctx, r), b"x");
            // Backspace deletes before the caret.
            send_message(ctx, u, 0x102, 8, 0);
            assert_eq!(text(ctx, u), b"");
            // A multi-line control's lines.
            let m = edit(ctx, ES_MULTILINE, b"ab\r\ncde");
            assert_eq!(send_message(ctx, m, 0xba, 0, 0), 2);
            assert_eq!(send_message(ctx, m, 0xbb, 1, 0), 4);
            assert_eq!(send_message(ctx, m, 0xc1, 4, 0), 3);
            assert_eq!(send_message(ctx, m, 0xc9, 5, 0), 1);
        },
    );
}
