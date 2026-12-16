//! The Crysis worklist's kernel32 exports (sysinfo2.rs, console_rect.rs, waitreg.rs). Expected
//! values come from Wine's conformance tests where it has them (kernel32/tests/power.c, heap.c,
//! actctx.c, sync.c, thread.c, console.c) and otherwise from Wine's implementation, each cited.

use runtime::Context;

use super::{last_error, set_last_error};
use crate::{HANDLE, Ptr};

/// A context with kernel32's state (objects, heaps), as tests_heapcreate.rs makes it.
fn k32_context() -> Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    super::init_state(0x40_0000, 0..0);
    let mut m = super::mappings();
    m.set_limit(0x800_0000);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    ctx
}

fn err_of(ok: bool) -> (bool, u32) {
    (ok, last_error())
}

// Wine: kernel32/tests/power.c test_GetSystemPowerStatus (no battery: BATTERY_FLAG_NO_BATTERY,
// BatteryLifePercent and both life times unknown) with dlls/kernel32/powermgnt.c's ACLineStatus
// from powrprof's SystemBatteryState (AcOnLine TRUE).
#[test]
fn system_power_status() {
    let mut ctx = crate::test_util::context();
    crate::guest::fill(&mut ctx.memory, 0x2000, 12, 0x23);
    assert!(super::GetSystemPowerStatus(&mut ctx, 0x2000));
    assert_eq!(ctx.memory.read::<[u8; 4]>(0x2000), [1, 128, 255, 0]);
    assert_eq!(ctx.memory.read::<[u32; 2]>(0x2004), [u32::MAX, u32::MAX]);
}

// Wine: dlls/kernelbase/memory.c GetLogicalProcessorInformation (no length: ERROR_INVALID_PARAMETER;
// too small: ERROR_INSUFFICIENT_BUFFER with the length needed); 24-byte i386 entries.
#[test]
fn logical_processor_information() {
    let mut ctx = crate::test_util::context();
    set_last_error(0);
    assert_eq!(
        err_of(super::GetLogicalProcessorInformation(&mut ctx, 0x3000, 0)),
        (false, 87)
    );
    ctx.memory.write::<u32>(0x2000, 0);
    assert_eq!(
        err_of(super::GetLogicalProcessorInformation(&mut ctx, 0, 0x2000)),
        (false, 122)
    );
    let need = ctx.memory.read::<u32>(0x2000);
    assert_eq!(need, 72);
    assert!(super::GetLogicalProcessorInformation(
        &mut ctx, 0x3000, 0x2000
    ));
    // A core, a package and a NUMA node, each of the one CPU.
    let rels: Vec<[u32; 2]> = (0..3)
        .map(|i| ctx.memory.read::<[u32; 2]>(0x3000 + 24 * i))
        .collect();
    assert_eq!(rels, [[1, 0], [1, 3], [1, 1]]);
}

// Wine: kernel32/tests/heap.c test_HeapCreate HeapQueryInformation rows (not a heap: ERROR_NOACCESS (Wine passes 0, where this test state has its process heap),
// size untouched; no buffer: ERROR_INSUFFICIENT_BUFFER with size 4; a buffer: compat 0).
#[test]
fn heap_query_information() {
    crate::test_util::in_own_process(concat!(module_path!(), "::heap_query_information"), || {
        let mut ctx = k32_context();
        let heap = super::HeapCreate(&mut ctx, 0, 0, 0);
        assert_ne!(heap, 0);
        ctx.memory.write::<u32>(0x2000, 0);
        assert_eq!(
            err_of(super::HeapQueryInformation(
                &mut ctx,
                0x1234_0000,
                0,
                0x2004,
                4,
                0x2000
            )),
            (false, 998)
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        assert_eq!(
            err_of(super::HeapQueryInformation(&mut ctx, heap, 0, 0, 0, 0x2000)),
            (false, 122)
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 4);
        assert_eq!(
            err_of(super::HeapQueryInformation(&mut ctx, heap, 0, 0, 0, 0)),
            (false, 122)
        );
        ctx.memory.write::<u32>(0x2004, 0xdead_beef);
        assert!(super::HeapQueryInformation(&mut ctx, heap, 0, 0x2004, 5, 0));
        assert_eq!(ctx.memory.read::<u32>(0x2004), 0);
        // Wine's RtlQueryHeapInformation: another class is STATUS_INVALID_INFO_CLASS.
        assert_eq!(
            err_of(super::HeapQueryInformation(&mut ctx, heap, 1, 0x2004, 4, 0)),
            (false, 87)
        );
    });
}

// Microsoft's Heap32ListFirst docs: a snapshot without heap information is FALSE with
// ERROR_NO_MORE_FILES (Wine: FIXME FALSE).
#[test]
fn heap32_walk_is_empty() {
    let mut ctx = crate::test_util::context();
    set_last_error(0);
    assert_eq!(
        err_of(super::Heap32ListFirst(&mut ctx, 0, 0x2000)),
        (false, 18)
    );
    assert_eq!(
        err_of(super::Heap32ListNext(&mut ctx, 0, 0x2000)),
        (false, 18)
    );
    assert_eq!(
        err_of(super::Heap32First(&mut ctx, 0x2000, 0, 0)),
        (false, 18)
    );
    assert_eq!(err_of(super::Heap32Next(&mut ctx, 0x2000)), (false, 18));
}

// Wine: kernel32/tests/actctx.c test_find_string_fail (section 100: ERROR_SXS_SECTION_NOT_FOUND;
// DLL redirection, nothing found: ERROR_SXS_KEY_NOT_FOUND; no data, no string, cbSize 0 or 35:
// ERROR_INVALID_PARAMETER).
#[test]
fn find_actctx_section_string() {
    let mut ctx = crate::test_util::context();
    let name = 0x2100;
    for (i, c) in "testlib.dll\0".encode_utf16().enumerate() {
        ctx.memory.write::<u16>(name + 2 * i as u32, c);
    }
    let data = 0x2400;
    let mut find = |ctx: &mut Context, cb: u32, section: u32, s: u32, d: u32| {
        ctx.memory.write::<u32>(data, cb);
        set_last_error(0);
        err_of(super::FindActCtxSectionStringW(ctx, 0, 0, section, s, d))
    };
    assert_eq!(find(&mut ctx, 64, 100, name, data), (false, 14000));
    assert_eq!(find(&mut ctx, 64, 2, name, data), (false, 14007));
    assert_eq!(find(&mut ctx, 64, 2, name, 0), (false, 87));
    assert_eq!(find(&mut ctx, 64, 2, 0, data), (false, 87));
    assert_eq!(find(&mut ctx, 0, 2, name, data), (false, 87));
    assert_eq!(find(&mut ctx, 35, 2, name, data), (false, 87));
}

// Wine: dlls/kernelbase/file.c DeviceIoControl (no device: the driver's
// STATUS_INVALID_DEVICE_REQUEST; a bad handle STATUS_INVALID_HANDLE; the OVERLAPPED's Internal set
// to STATUS_PENDING first; *returned untouched on an error).
#[test]
fn device_io_control_without_devices() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::device_io_control_without_devices"),
        || {
            let mut ctx = k32_context();
            ctx.memory.write::<u32>(0x2000, 0x1234);
            assert_eq!(
                err_of(super::DeviceIoControl(
                    &mut ctx, 0x4321, 0x2d1400, 0, 0, 0, 0, 0x2000, 0x2010
                )),
                (false, 6)
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(0x2010), [0x103, 0]);
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0x1234);
        },
    );
}

// Wine: kernel32/tests/sync.c test_signalandwait.
#[test]
fn signal_object_and_wait() {
    crate::test_util::in_own_process(concat!(module_path!(), "::signal_object_and_wait"), || {
        let mut ctx = k32_context();
        let ctx = &mut ctx;
        let null = HANDLE::null();
        assert_eq!(
            super::SignalObjectAndWait(ctx, null, null, 0, false),
            0xffff_ffff
        );
        let e0 = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));
        let e1 = super::CreateEventW(ctx, Ptr::new(0), true, true, Ptr::new(0));
        assert_eq!(
            super::SignalObjectAndWait(ctx, e0, null, 0, false),
            0xffff_ffff
        );
        assert_eq!(
            super::SignalObjectAndWait(ctx, null, e0, 0, false),
            0xffff_ffff
        );
        assert_eq!(super::SignalObjectAndWait(ctx, e0, e1, 0, false), 0);
        for _ in 0..100 {
            assert_eq!(super::SignalObjectAndWait(ctx, e0, e0, 0, false), 0);
        }
        assert_eq!(super::WaitForSingleObject(ctx, e0, 0), 0x102);
        assert_eq!(super::SignalObjectAndWait(ctx, e0, e0, 0, false), 0);
        assert!(super::ResetEvent(ctx, e1));
        assert_eq!(super::SignalObjectAndWait(ctx, e0, e1, 0, false), 0x102);
        let s0 = super::CreateSemaphoreW(ctx, Ptr::new(0), 0, 1, Ptr::new(0));
        let s1 = super::CreateSemaphoreW(ctx, Ptr::new(0), 1, 1, Ptr::new(0));
        assert_eq!(super::SignalObjectAndWait(ctx, s0, s1, 0, false), 0);
        set_last_error(0);
        assert_eq!(
            super::SignalObjectAndWait(ctx, s0, s1, 0, false),
            0xffff_ffff
        );
        // A thread's handle can't be signalled (Wine's test uses a file).
        set_last_error(0);
        let me = super::GetCurrentThread(ctx);
        assert_eq!(
            super::SignalObjectAndWait(ctx, me, e1, 0, false),
            0xffff_ffff
        );
        assert_eq!(last_error(), 6);
    });
}

// Wine: kernel32/tests/thread.c test_RegisterWaitForSingleObject (UnregisterWait(NULL):
// ERROR_INVALID_HANDLE) and dlls/ntdll/threadpool.c (a handle that can't be waited on is
// STATUS_INVALID_HANDLE once the wait starts; refused up front here). The callback path needs a
// spawned guest thread, which the unit-test context doesn't set up.
#[test]
fn registered_waits() {
    crate::test_util::in_own_process(concat!(module_path!(), "::registered_waits"), || {
        let mut ctx = k32_context();
        let ctx = &mut ctx;
        set_last_error(0);
        assert_eq!(err_of(super::UnregisterWait(ctx, 0)), (false, 6));
        let cb = crate::test_util::CALLBACK_2;
        let null = HANDLE::null();
        set_last_error(0);
        assert!(super::RegisterWaitForSingleObjectEx(ctx, null, cb, 0, u32::MAX, 8).is_null());
        assert_eq!(last_error(), 6);
    });
}

const OUT: u32 = 0x2000;

fn console(ctx: &mut Context) -> u32 {
    assert!(super::AllocConsole(ctx));
    super::GetStdHandle(ctx, -11i32 as u32)
}

fn rect(ctx: &mut Context, at: u32, r: [i16; 4]) {
    ctx.memory.write::<[i16; 4]>(at, r);
}

fn coord(x: i16, y: i16) -> u32 {
    u32::from(x as u16) | (u32::from(y as u16) << 16)
}

// Wine: kernel32/tests/console.c test_GetLargestConsoleWindowSize (bad handle: {0,0},
// ERROR_INVALID_HANDLE), test_SetConsoleActiveScreenBuffer / testScreenBuffer (bad handle:
// ERROR_INVALID_HANDLE), test_SetConsoleScreenBufferSize-style rows from conhost.c
// set_output_info (smaller than the window: ERROR_INVALID_PARAMETER), and SetConsoleWindowInfo's
// range checks there.
#[test]
fn console_window_and_buffer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::console_window_and_buffer"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            set_last_error(0);
            assert_eq!(super::GetLargestConsoleWindowSize(ctx, u32::MAX), 0);
            assert_eq!(last_error(), 6);
            assert_eq!(
                err_of(super::SetConsoleActiveScreenBuffer(ctx, u32::MAX)),
                (false, 6)
            );
            let h = console(ctx);
            // conhost's max window on the probe's display, 80 x 46 (console.rs MAX_WINDOW).
            assert_eq!(super::GetLargestConsoleWindowSize(ctx, h), 80 | (46 << 16));
            assert!(super::SetConsoleActiveScreenBuffer(ctx, h));
            set_last_error(0);
            assert_eq!(
                err_of(super::SetConsoleScreenBufferSize(ctx, h, coord(79, 150))),
                (false, 87)
            );
            assert!(super::SetConsoleScreenBufferSize(ctx, h, coord(80, 150)));

            // Absolute: rows 10..=34; relative: one row further down.
            rect(ctx, 0x3000, [0, 10, 79, 34]);
            assert!(super::SetConsoleWindowInfo(ctx, h, true, 0x3000));
            rect(ctx, 0x3000, [0, 1, 0, 1]);
            assert!(super::SetConsoleWindowInfo(ctx, h, false, 0x3000));
            assert!(super::GetConsoleScreenBufferInfo(ctx, h, OUT));
            assert_eq!(ctx.memory.read::<[i16; 4]>(OUT + 10), [0, 11, 79, 35]);
            for bad in [
                [-1, 0, 79, 24],
                [0, 0, 80, 24],
                [5, 0, 4, 24],
                [0, 0, 79, 150],
            ] {
                rect(ctx, 0x3000, bad);
                set_last_error(0);
                assert_eq!(
                    err_of(super::SetConsoleWindowInfo(ctx, h, true, 0x3000)),
                    (false, 87)
                );
            }
        },
    );
}

// Wine: dlls/kernelbase/console.c WriteConsoleOutputA/W and ReadConsoleOutputA/W with conhost.c
// write_output/read_output (the clipping and error rules, and the region each returns).
#[test]
fn console_output_rectangles() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::console_output_rectangles"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            let h = console(ctx);
            // A 3 x 2 CHAR_INFO source: 'A'..'F', attributes 0x10..0x15.
            let src = 0x4000;
            for i in 0..6u32 {
                ctx.memory
                    .write::<[u16; 2]>(src + 4 * i, [0x41 + i as u16, 0x10 + i as u16]);
            }
            // Into (78, 5): the third column is past the buffer's right edge.
            rect(ctx, 0x3000, [78, 5, 80, 6]);
            assert!(super::WriteConsoleOutputA(
                ctx,
                h,
                src,
                coord(3, 2),
                coord(0, 0),
                0x3000
            ));
            assert_eq!(ctx.memory.read::<[i16; 4]>(0x3000), [78, 5, 79, 6]);
            // Read back (78, 5)-(79, 6) into a 2 x 2 array.
            let dst = 0x5000;
            rect(ctx, 0x3000, [78, 5, 79, 6]);
            assert!(super::ReadConsoleOutputA(
                ctx,
                h,
                dst,
                coord(2, 2),
                coord(0, 0),
                0x3000
            ));
            assert_eq!(ctx.memory.read::<[i16; 4]>(0x3000), [78, 5, 79, 6]);
            assert_eq!(
                ctx.memory.read::<[[u16; 2]; 4]>(dst),
                [[0x41, 0x10], [0x42, 0x11], [0x44, 0x13], [0x45, 0x14]]
            );
            // A source coordinate past the source: nothing written, TRUE, the region emptied.
            rect(ctx, 0x3000, [0, 0, 2, 1]);
            assert!(super::WriteConsoleOutputA(
                ctx,
                h,
                src,
                coord(3, 2),
                coord(3, 0),
                0x3000
            ));
            assert_eq!(ctx.memory.read::<[i16; 4]>(0x3000), [0, 0, -1, 1]);
            // An inside-out region: W's ERROR_INVALID_PARAMETER (write), ERROR_NOT_ENOUGH_MEMORY (read).
            rect(ctx, 0x3000, [2, 0, 1, 1]);
            set_last_error(0);
            // (A's own clip makes the width 0 first: TRUE, as Wine.)
            assert!(super::WriteConsoleOutputA(
                ctx,
                h,
                src,
                coord(3, 2),
                coord(0, 0),
                0x3000
            ));
            rect(ctx, 0x3000, [2, 0, 1, 1]);
            assert_eq!(
                err_of(super::ReadConsoleOutputA(
                    ctx,
                    h,
                    dst,
                    coord(2, 2),
                    coord(0, 0),
                    0x3000
                )),
                (false, 8)
            );
            // A destination coordinate outside the destination: ERROR_INVALID_FUNCTION, region emptied.
            rect(ctx, 0x3000, [0, 0, 1, 1]);
            assert_eq!(
                err_of(super::ReadConsoleOutputA(
                    ctx,
                    h,
                    dst,
                    coord(2, 2),
                    coord(2, 0),
                    0x3000
                )),
                (false, 1)
            );
            assert_eq!(ctx.memory.read::<[i16; 4]>(0x3000), [0, 0, -1, -1]);
            // A start past the screen buffer: conhost's STATUS_INVALID_PARAMETER.
            rect(ctx, 0x3000, [80, 0, 81, 1]);
            assert_eq!(
                err_of(super::ReadConsoleOutputA(
                    ctx,
                    h,
                    dst,
                    coord(2, 2),
                    coord(0, 0),
                    0x3000
                )),
                (false, 87)
            );
        },
    );
}
