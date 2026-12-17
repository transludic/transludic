//! The console screen buffer that keeps what is written, its modes, reading it back, a second
//! screen buffer and console input (Crysis kernel32 review cause #2). Expected values: Wine 12
//! dlls/kernel32/tests/console.c (testWriteSimple 268-290, testWriteNotWrappedNotProcessed
//! 292-330, test_new_screen_buffer_properties 1060-1075, testWaitForConsoleInput 1165-1215) and
//! programs/conhost/conhost.c (the default modes).

use super::*;
use crate::test_util::{context, in_own_process};

const TEST_ATTRIB: u16 = 0x0010 | 0x0002; // BACKGROUND_BLUE | FOREGROUND_GREEN
const OUT: u32 = 0x2000;
const TEXT: u32 = 0x3000;
const BUF: u32 = 0x4000;
const WAIT_TIMEOUT: u32 = 258;

fn handles() -> (u32, u32) {
    let [input, output, _] = file::CONSOLE_HANDLES;
    (input, output)
}

fn coord(x: i16, y: i16) -> u32 {
    (x as u16 as u32) | ((y as u16 as u32) << 16)
}

/// The cell at (x, y): its character (ReadConsoleOutputCharacterA) and attributes.
fn cell(ctx: &mut runtime::Context, h: u32, x: i16, y: i16) -> (u8, u16) {
    assert!(ReadConsoleOutputCharacterA(
        ctx,
        h,
        BUF,
        1,
        coord(x, y),
        OUT
    ));
    assert_eq!(ctx.memory.read::<u32>(OUT), 1);
    let ch = ctx.memory.read::<u8>(BUF);
    assert!(ReadConsoleOutputAttribute(ctx, h, BUF, 1, coord(x, y), OUT));
    (ch, ctx.memory.read::<u16>(BUF))
}

fn cursor(ctx: &mut runtime::Context, h: u32) -> (i16, i16) {
    assert!(GetConsoleScreenBufferInfo(ctx, h, OUT));
    (
        ctx.memory.read::<i16>(OUT + 4),
        ctx.memory.read::<i16>(OUT + 6),
    )
}

fn text(ctx: &mut runtime::Context, s: &[u8]) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, TEXT, s);
    s.len() as u32
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/console.c testWriteSimple
// 268-290: WriteConsoleA and then WriteFile of "abcdefg" from (0,0) leave the text with the
// current attributes, the cursor after it and the next cell blank)
#[test]
fn write_simple_keeps_the_text() {
    in_own_process(
        concat!(module_path!(), "::write_simple_keeps_the_text"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert!(AllocConsole(&mut ctx));
            let (_, out) = handles();
            assert!(SetConsoleTextAttribute(
                &mut ctx,
                out,
                u32::from(TEST_ATTRIB)
            ));
            let n = text(&mut ctx, b"abcdefg");
            assert!(WriteConsoleA(&mut ctx, out, TEXT, n, OUT, 0));
            assert_eq!(ctx.memory.read::<u32>(OUT), 7);
            for (x, &b) in b"abcdefg".iter().enumerate() {
                assert_eq!(cell(&mut ctx, out, x as i16, 0), (b, TEST_ATTRIB));
            }
            assert_eq!(cursor(&mut ctx, out), (7, 0));
            assert_eq!(cell(&mut ctx, out, 7, 0).0, b' ');
            let w = WriteFile(
                &mut ctx,
                out,
                crate::Ptr::new(TEXT),
                n,
                crate::Ptr::new(OUT),
                crate::Ptr::new(0),
            );
            assert_ne!(w, 0);
            for x in 0..14 {
                assert_eq!(
                    cell(&mut ctx, out, x, 0),
                    (b"abcdefg"[x as usize % 7], TEST_ATTRIB)
                );
            }
            assert_eq!(cursor(&mut ctx, out), (14, 0));
            // WriteConsoleW goes to the same cells.
            crate::guest::write_bytes(&mut ctx.memory, TEXT, &[b'Z', 0]);
            assert!(WriteConsoleW(&mut ctx, out, TEXT, 1, OUT, 0));
            assert!(ReadConsoleOutputCharacterW(
                &mut ctx,
                out,
                BUF,
                1,
                coord(14, 0),
                OUT
            ));
            assert_eq!(ctx.memory.read::<u16>(BUF), u16::from(b'Z'));
        },
    );
}

// provenance: clean (expected values: programs/conhost/conhost.c: a screen buffer starts
// ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT, the input 0x1f7; kernel32 tests
// console.c testWriteNotWrappedNotProcessed 300-318: with both cleared, "123" from (width-3, 0)
// fills the row's last three cells, and processed output's "\n" moves to the next row;
// kernelbase/console.c console_ioctl: a non-console handle is ERROR_INVALID_HANDLE)
#[test]
fn modes_and_wrapping() {
    in_own_process(concat!(module_path!(), "::modes_and_wrapping"), || {
        let mut ctx = context();
        init_state(0, 0..0);
        let (input, out) = handles();
        // No console: ERROR_INVALID_HANDLE.
        assert!(!GetConsoleMode(&mut ctx, out, OUT));
        assert_eq!(GetLastError(&mut ctx), 6);
        assert!(AllocConsole(&mut ctx));
        assert!(GetConsoleMode(&mut ctx, out, OUT));
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);
        assert!(GetConsoleMode(&mut ctx, input, OUT));
        assert_eq!(ctx.memory.read::<u32>(OUT), 0x1f7);
        assert!(!GetConsoleMode(&mut ctx, 0x1234, OUT));
        assert_eq!(GetLastError(&mut ctx), 6);

        let n = text(&mut ctx, b"ab\ncd");
        assert!(WriteConsoleA(&mut ctx, out, TEXT, n, OUT, 0));
        assert_eq!(cell(&mut ctx, out, 0, 1).0, b'c');
        assert_eq!(cursor(&mut ctx, out), (2, 1));

        assert!(SetConsoleMode(&mut ctx, out, 0));
        assert!(GetConsoleMode(&mut ctx, out, OUT));
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert!(SetConsoleCursorPosition(&mut ctx, out, coord(77, 0)));
        let n = text(&mut ctx, b"123");
        assert!(WriteConsoleA(&mut ctx, out, TEXT, n, OUT, 0));
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);
        for (i, &b) in b"123".iter().enumerate() {
            assert_eq!(cell(&mut ctx, out, 77 + i as i16, 0).0, b);
        }
        // Not wrapped: the next row is untouched.
        assert_eq!(cell(&mut ctx, out, 0, 1).0, b'c');
    });
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/console.c
// test_new_screen_buffer_properties 1060-1075: the new buffer answers GetConsoleScreenBufferInfo;
// kernelbase/console.c CreateConsoleScreenBuffer: other flags are ERROR_INVALID_PARAMETER;
// console_ioctl: a failed ioctl on a closed handle is ERROR_INVALID_HANDLE)
#[test]
fn second_screen_buffer() {
    in_own_process(concat!(module_path!(), "::second_screen_buffer"), || {
        let mut ctx = context();
        init_state(0, 0..0);
        assert!(AllocConsole(&mut ctx));
        let (_, out) = handles();
        assert_eq!(
            CreateConsoleScreenBuffer(&mut ctx, 0xc000_0000, 0, 0, 2, 0),
            u32::MAX
        );
        assert_eq!(GetLastError(&mut ctx), 87);
        let h = CreateConsoleScreenBuffer(&mut ctx, 0xc000_0000, 0, 0, 1, 0);
        assert_ne!(h, u32::MAX);
        assert!(GetConsoleScreenBufferInfo(&mut ctx, h, OUT));
        assert_eq!(ctx.memory.read::<i16>(OUT), 80);
        assert!(SetConsoleActiveScreenBuffer(&mut ctx, h));
        let n = text(&mut ctx, b"xy");
        assert!(WriteConsoleA(&mut ctx, h, TEXT, n, OUT, 0));
        assert_eq!(cell(&mut ctx, h, 1, 0).0, b'y');
        assert_eq!(cell(&mut ctx, out, 1, 0).0, b' ');
        assert!(GetConsoleMode(&mut ctx, h, OUT));
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);
        assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
        assert!(!GetConsoleScreenBufferInfo(&mut ctx, h, OUT));
        assert_eq!(GetLastError(&mut ctx), 6);
    });
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/console.c
// testWaitForConsoleInput 1165-1215: WriteConsoleInputW is TRUE and signals the input handle;
// after FlushConsoleInputBuffer a wait on it times out; kernelbase/console.c console_ioctl:
// a failed ioctl, here the input write on an output handle, is ERROR_INVALID_HANDLE)
#[test]
fn console_input_is_waitable() {
    in_own_process(
        concat!(module_path!(), "::console_input_is_waitable"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert!(AllocConsole(&mut ctx));
            let (input, _) = handles();
            let hin = crate::HANDLE::from_raw(input);
            assert_eq!(WaitForSingleObject(&mut ctx, hin, 0), WAIT_TIMEOUT);
            // KEY_EVENT, key down, repeat 1, VK_RETURN, '\r'.
            let mut rec = [0u8; 20];
            rec[0] = 1;
            rec[4] = 1;
            rec[8] = 1;
            rec[10] = 0x0d;
            rec[12] = 0x0d;
            rec[14] = b'\r';
            crate::guest::write_bytes(&mut ctx.memory, BUF, &rec);
            assert!(WriteConsoleInputW(&mut ctx, input, BUF, 1, OUT));
            assert_eq!(ctx.memory.read::<u32>(OUT), 1);
            assert_eq!(WaitForSingleObject(&mut ctx, hin, 0), 0);
            assert!(GetNumberOfConsoleInputEvents(&mut ctx, input, OUT));
            assert_eq!(ctx.memory.read::<u32>(OUT), 1);
            assert!(FlushConsoleInputBuffer(&mut ctx, input));
            assert_eq!(WaitForSingleObject(&mut ctx, hin, 0), WAIT_TIMEOUT);
            // Not the input handle: ERROR_INVALID_HANDLE.
            let (_, out) = handles();
            assert!(!WriteConsoleInputW(&mut ctx, out, BUF, 1, OUT));
            assert_eq!(GetLastError(&mut ctx), 6);
        },
    );
}
