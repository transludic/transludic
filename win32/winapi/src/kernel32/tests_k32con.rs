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
        // The buffer isn't made active (conhost screen_buffer_activate): logged as faked!.
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|s| s.0 == "differs" && s.2.contains("SetConsoleActiveScreenBuffer")),
            "{:?}",
            crate::faked::snapshot()
        );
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

// provenance: clean (expected values: Wine 12.0-rc1 server/console.c
// console_device_lookup_name 1407-1412: opening \\Device\\ConDrv\\ScreenBuffer with no console is
// STATUS_INVALID_HANDLE, ERROR_INVALID_HANDLE through kernelbase/console.c
// CreateConsoleScreenBuffer's set_ntstatus; the inherited console that isn't modelled is faked!)
#[test]
fn screen_buffer_without_console() {
    in_own_process(
        concat!(module_path!(), "::screen_buffer_without_console"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert_eq!(
                CreateConsoleScreenBuffer(&mut ctx, 0xc000_0000, 0, 0, 1, 0),
                u32::MAX
            );
            assert_eq!(GetLastError(&mut ctx), 6);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.2.contains("CreateConsoleScreenBuffer") && s.3 == 1),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

// provenance: clean (expected values: Wine 12.0-rc1 programs/conhost/conhost.c
// create_screen_buffer: every cell is empty_char_info, ' ' with attributes 0x0007 (32, 146-148);
// the buffer's current attributes are the active buffer's (101))
#[test]
fn new_screen_buffer_is_blank() {
    in_own_process(
        concat!(module_path!(), "::new_screen_buffer_is_blank"),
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
            let h = CreateConsoleScreenBuffer(&mut ctx, 0xc000_0000, 0, 0, 1, 0);
            assert_ne!(h, u32::MAX);
            assert!(GetConsoleScreenBufferInfo(&mut ctx, h, OUT));
            assert_eq!(ctx.memory.read::<u16>(OUT + 8), TEST_ATTRIB);
            let (w, hgt) = (ctx.memory.read::<i16>(OUT), ctx.memory.read::<i16>(OUT + 2));
            assert_eq!(cell(&mut ctx, h, 0, 0), (b' ', 0x0007));
            assert_eq!(cell(&mut ctx, h, w - 1, hgt - 1), (b' ', 0x0007));
        },
    );
}

// provenance: clean (expected values: Wine 12.0-rc1 programs/conhost/conhost.c
// create_screen_buffer: the new buffer's cursor is 25 high and visible (90-91), not the active
// buffer's)
#[test]
fn new_screen_buffer_cursor() {
    in_own_process(
        concat!(module_path!(), "::new_screen_buffer_cursor"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert!(AllocConsole(&mut ctx));
            let (_, out) = handles();
            ctx.memory.write::<[u32; 2]>(OUT + 0x100, [100, 0]);
            assert!(SetConsoleCursorInfo(&mut ctx, out, OUT + 0x100));
            let h = CreateConsoleScreenBuffer(&mut ctx, 0xc000_0000, 0, 0, 1, 0);
            assert_ne!(h, u32::MAX);
            assert!(GetConsoleCursorInfo(&mut ctx, h, OUT));
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [25, 1]);
        },
    );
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

/// waitreg's TEST_HOOK for the console wait: each wait thread's CALLBACK_2 is
/// testWaitForConsoleInput's signaled_function (SetEvent of its context; the TimerOrWaitFired
/// it got is kept).
static CONSOLE_WAIT_FIRED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
/// What each signaled_function call found at RegisterWaitForSingleObject's phNewWaitObject.
static CONSOLE_WAIT_SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// What each unregistering callback found at phNewWaitObject, and its UnregisterWait of that.
static UNREGISTER_SEEN: std::sync::Mutex<Vec<(u32, bool)>> = std::sync::Mutex::new(Vec::new());

/// waitreg's TEST_HOOK for a wait on an object already signalled: the callback, run at once,
/// unregisters the handle it finds at phNewWaitObject, then sets its context.
fn install_unregistering_function() {
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
            let w = ctx.memory.read::<u32>(OUT + 0x100);
            let ok = UnregisterWait(ctx, w);
            UNREGISTER_SEEN.lock().unwrap().push((w, ok));
            SetEvent(ctx, crate::HANDLE::from_raw(a[0]));
        }))
    });
}

fn install_signaled_function() {
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
            CONSOLE_WAIT_FIRED.lock().unwrap().push(a[1]);
            CONSOLE_WAIT_SEEN
                .lock()
                .unwrap()
                .push(ctx.memory.read::<u32>(OUT + 0x100));
            SetEvent(ctx, crate::HANDLE::from_raw(a[0]));
        }))
    });
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/console.c
// testWaitForConsoleInput 1176-1203: RegisterWaitForSingleObject on the console input is TRUE,
// WriteConsoleInputW fires the callback with timeout FALSE, UnregisterWait succeeds; after
// FlushConsoleInputBuffer the completion wait times out and UnregisterWait is TRUE;
// Wine 12.0-rc1 dlls/ntdll/threadpool.c RtlRegisterWait 3441-3445: *out is stored with the wait
// registered, and left alone on failure; a NULL out faults in Wine, here the logged bad-pointer
// divergence; kernel32/tests/thread.c test_RegisterWaitForSingleObject: UnregisterWait from
// the callback is TRUE)
/// RegisterWaitForSingleObject (the BOOL export, not the Ex one) waits on the console input.
/// It was missing: console.c failed 1178 and then waited forever at 1190 (the timeout).
#[test]
fn register_wait_on_console_input() {
    in_own_process(
        concat!(module_path!(), "::register_wait_on_console_input"),
        || {
            let mut ctx = crate::test_util::context_with(0x800_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x800_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
                assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
            }
            lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
            *waitreg::TEST_HOOK.lock().unwrap() = Some(install_signaled_function);
            assert!(AllocConsole(&mut ctx));
            let (input, _) = handles();
            let hin = crate::HANDLE::from_raw(input);
            let (null, no_name) = (crate::Ptr::new(0), crate::Ptr::new(0));
            let complete = CreateEventW(&mut ctx, null, false, false, no_name);
            let cb = crate::test_util::CALLBACK_2;
            let wait = OUT + 0x100;
            // Success case.
            assert!(RegisterWaitForSingleObject(
                &mut ctx,
                crate::Ptr::new(wait),
                hin,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                8
            ));
            let w = ctx.memory.read::<u32>(wait);
            assert_ne!(w, 0);
            let mut rec = [0u8; 20];
            rec[0] = 1;
            rec[4] = 1;
            rec[8] = 1;
            rec[10] = 0x0d;
            rec[12] = 0x0d;
            rec[14] = b'\r';
            crate::guest::write_bytes(&mut ctx.memory, BUF, &rec);
            assert!(WriteConsoleInputW(&mut ctx, input, BUF, 1, OUT));
            assert_eq!(WaitForSingleObject(&mut ctx, complete, 5000), 0);
            assert_eq!(*CONSOLE_WAIT_FIRED.lock().unwrap(), [0]);
            // RtlRegisterWait stores *out before any callback can run (threadpool.c 3441-3445).
            assert_eq!(*CONSOLE_WAIT_SEEN.lock().unwrap(), [w]);
            assert!(UnregisterWait(&mut ctx, w) || GetLastError(&mut ctx) == 997);
            // Timeout case.
            assert!(FlushConsoleInputBuffer(&mut ctx, input));
            assert!(RegisterWaitForSingleObject(
                &mut ctx,
                crate::Ptr::new(wait),
                hin,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                8
            ));
            assert_eq!(WaitForSingleObject(&mut ctx, complete, 100), WAIT_TIMEOUT);
            let w = ctx.memory.read::<u32>(wait);
            assert!(UnregisterWait(&mut ctx, w));
            // An object already signalled: the callback runs at once, finds the handle at
            // phNewWaitObject and unregisters it (Wine stores *out and registers the wait under
            // waitqueue.cs, threadpool.c RtlRegisterWait 3441-3445; from the callback: TRUE).
            *waitreg::TEST_HOOK.lock().unwrap() = Some(install_unregistering_function);
            let signalled = CreateEventW(
                &mut ctx,
                crate::Ptr::new(0),
                false,
                true,
                crate::Ptr::new(0),
            );
            assert!(RegisterWaitForSingleObject(
                &mut ctx,
                crate::Ptr::new(wait),
                signalled,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                0
            ));
            let w = ctx.memory.read::<u32>(wait);
            assert_eq!(WaitForSingleObject(&mut ctx, complete, 5000), 0);
            assert_eq!(*UNREGISTER_SEEN.lock().unwrap(), [(w, true)]);
            assert_eq!(waitreg::registered(), 0);
            // phNewWaitObject NULL: Wine's RtlRegisterWait writes *out unchecked and faults; here
            // that is the logged bad-pointer divergence: FALSE, ERROR_NOACCESS, no wait.
            assert!(!RegisterWaitForSingleObject(
                &mut ctx,
                crate::Ptr::new(0),
                signalled,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                0
            ));
            assert_eq!(GetLastError(&mut ctx), 998);
            assert_eq!(waitreg::registered(), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "guest" && s.2.contains("ERROR_NOACCESS")),
                "{:?}",
                crate::faked::snapshot()
            );
            // No wait thread: FALSE, and *phNewWaitObject untouched, as Wine leaves *out when
            // RtlRegisterWait fails.
            crate::guest::write_bytes(&mut ctx.memory, wait, &0xdead_beefu32.to_le_bytes());
            thread::FAIL_SPAWN.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(!RegisterWaitForSingleObject(
                &mut ctx,
                crate::Ptr::new(wait),
                signalled,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                0
            ));
            thread::FAIL_SPAWN.store(false, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(GetLastError(&mut ctx), 8);
            assert_eq!(ctx.memory.read::<u32>(wait), 0xdead_beef);
            assert_eq!(waitreg::registered(), 0);
        },
    );
}
