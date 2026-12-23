//! GetConsoleCursorInfo, FillConsoleOutputAttribute, WriteConsoleOutputCharacterA, WriteConsoleW,
//! ReadConsoleW and ReadConsoleInputW. Expected values from Wine's dlls/kernelbase/console.c (the
//! NULL-pointer checks: ERROR_INVALID_ACCESS; the handle refused before a console exists:
//! ERROR_INVALID_HANDLE; WriteConsoleW's count is the length asked) and programs/conhost/conhost.c
//! (fill_output / write_output: cells from (x, y) on, wrapping at a row's end, cut at the 80 x 150
//! buffer's end; a new console's cursor is 25% and visible, from tools/wineprobe/kernel32_console.c's
//! Wine 12 run), never from this implementation's output.

use super::*;

fn rd(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read::<u32>(a)
}

fn at(x: i16, y: i16) -> u32 {
    (x as u16 as u32) | ((y as u16 as u32) << 16)
}

#[test]
fn console_more_as_wine() {
    crate::test_util::in_own_process(concat!(module_path!(), "::console_more_as_wine"), || {
        let mut ctx = crate::test_util::context();
        // The console's input event lives in kernel32's handle table, as in a running program.
        crate::kernel32::init_state(0, 0..0);
        let ctx = &mut ctx;
        let out = super::super::GetStdHandle(ctx, -11i32 as u32);
        let stdin = super::super::GetStdHandle(ctx, -10i32 as u32);
        let (info, n, text) = (0x2000, 0x2100, 0x3000);

        // No console yet: the handle is refused.
        super::super::set_last_error(0);
        assert!(!GetConsoleCursorInfo(ctx, out, info));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_HANDLE);

        assert!(AllocConsole(ctx));
        // A new console's cursor: 25%, visible.
        assert!(GetConsoleCursorInfo(ctx, out, info));
        assert_eq!((rd(ctx, info), rd(ctx, info + 4)), (25, 1));
        assert!(!GetConsoleCursorInfo(ctx, out, 0));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_ACCESS);
        assert!(!GetConsoleCursorInfo(ctx, stdin, info), "an input handle");

        // FillConsoleOutputAttribute: NULL count refused; a fill wraps and is cut at the end.
        assert!(!FillConsoleOutputAttribute(ctx, out, 0x1e, 5, at(0, 0), 0));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_ACCESS);
        assert!(FillConsoleOutputAttribute(
            ctx,
            out,
            0x1e,
            100,
            at(70, 0),
            n
        ));
        assert_eq!(rd(ctx, n), 100);
        assert!(FillConsoleOutputAttribute(
            ctx,
            out,
            0x1e,
            100,
            at(70, 149),
            n
        ));
        assert_eq!(rd(ctx, n), 10, "cut at the buffer's end");
        assert!(FillConsoleOutputAttribute(ctx, out, 0x1e, 5, at(0, 150), n));
        assert_eq!(rd(ctx, n), 0, "a row past the buffer");

        // WriteConsoleOutputCharacterA: the same wrapping and cut; NULL text with a length or a
        // NULL count is ERROR_INVALID_ACCESS.
        for (i, b) in b"hello".iter().enumerate() {
            ctx.memory.write::<u8>(text + i as u32, *b);
        }
        assert!(WriteConsoleOutputCharacterA(
            ctx,
            out,
            text,
            5,
            at(78, 0),
            n
        ));
        assert_eq!(rd(ctx, n), 5);
        assert!(WriteConsoleOutputCharacterA(
            ctx,
            out,
            text,
            5,
            at(77, 149),
            n
        ));
        assert_eq!(rd(ctx, n), 3);
        // conhost.c write_output: a start column past the row (or negative, as unsigned) writes
        // nothing.
        assert!(WriteConsoleOutputCharacterA(
            ctx,
            out,
            text,
            5,
            at(80, 0),
            n
        ));
        assert_eq!(rd(ctx, n), 0);
        assert!(WriteConsoleOutputCharacterA(
            ctx,
            out,
            text,
            5,
            at(-1, 1),
            n
        ));
        assert_eq!(rd(ctx, n), 0);
        assert!(WriteConsoleOutputCharacterA(ctx, out, 0, 0, at(0, 0), n));
        assert_eq!(rd(ctx, n), 0);
        assert!(!WriteConsoleOutputCharacterA(ctx, out, 0, 5, at(0, 0), n));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_ACCESS);
        assert!(!WriteConsoleOutputCharacterA(
            ctx,
            out,
            text,
            5,
            at(0, 0),
            0
        ));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_ACCESS);

        // WriteConsoleW: the count asked.
        for (i, c) in "hi".encode_utf16().enumerate() {
            ctx.memory.write::<u16>(text + 2 * i as u32, c);
        }
        assert!(WriteConsoleW(ctx, out, text, 2, n, 0));
        assert_eq!(rd(ctx, n), 2);
        // Not the screen buffer: FALSE, ERROR_INVALID_HANDLE, count 0 (Wine's console ioctl).
        ctx.memory.write::<u32>(n, 7);
        assert!(!WriteConsoleW(ctx, stdin, text, 2, n, 0));
        assert_eq!(super::super::GetLastError(ctx), ERROR_INVALID_HANDLE);
        assert_eq!(rd(ctx, n), 0);

        // No console input here: reads fail with ERROR_INVALID_HANDLE and a count of 0.
        ctx.memory.write::<u32>(n, 7);
        assert!(!ReadConsoleW(ctx, stdin, text, 4, n, 0));
        assert_eq!(
            (rd(ctx, n), super::super::GetLastError(ctx)),
            (0, ERROR_INVALID_HANDLE)
        );
        // ReadConsoleInputW on a screen buffer: refused the same way.
        ctx.memory.write::<u32>(n, 7);
        assert!(!ReadConsoleInputW(ctx, out, text, 1, n));
        assert_eq!(
            (rd(ctx, n), super::super::GetLastError(ctx)),
            (0, ERROR_INVALID_HANDLE)
        );
        assert!(FreeConsole(ctx));
    });
}
