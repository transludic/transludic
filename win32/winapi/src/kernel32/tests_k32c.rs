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
                crate::Uptr(4),
                0x2000
            )),
            (false, 998)
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        assert_eq!(
            err_of(super::HeapQueryInformation(
                &mut ctx,
                heap,
                0,
                0,
                crate::Uptr(0),
                0x2000
            )),
            (false, 122)
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 4);
        assert_eq!(
            err_of(super::HeapQueryInformation(
                &mut ctx,
                heap,
                0,
                0,
                crate::Uptr(0),
                0
            )),
            (false, 122)
        );
        ctx.memory.write::<u32>(0x2004, 0xdead_beef);
        assert!(super::HeapQueryInformation(
            &mut ctx,
            heap,
            0,
            0x2004,
            crate::Uptr(5),
            0
        ));
        assert_eq!(ctx.memory.read::<u32>(0x2004), 0);
        // Wine's RtlQueryHeapInformation: another class is STATUS_INVALID_INFO_CLASS.
        assert_eq!(
            err_of(super::HeapQueryInformation(
                &mut ctx,
                heap,
                1,
                0x2004,
                crate::Uptr(4),
                0
            )),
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

// Wine: dlls/kernelbase/file.c DeviceIoControl (a bad handle STATUS_INVALID_HANDLE; the
// OVERLAPPED's Internal set to STATUS_PENDING first; *returned untouched on an error).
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

// Wine: server/fd.c default_fd_ioctl (a code no handler takes: STATUS_NOT_SUPPORTED,
// ERROR_NOT_SUPPORTED), which regular files (server/file.c), pipes and mailslots fall back to.
#[test]
fn device_io_control_on_a_file() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::device_io_control_on_a_file"),
        || {
            let mut ctx = k32_context();
            assert!(super::mappings().reserve_at("heap".into(), 0x20_0000, 0x4_0000));
            super::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
            let root = std::env::temp_dir().join(format!("winapi-k32c-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::env::set_current_dir(&root).unwrap();
            let h = super::file::create_file(
                "ioctl.dat",
                0xc000_0000, // GENERIC_READ | GENERIC_WRITE
                super::CreationDisposition::CREATE_ALWAYS,
                0x80, // FILE_ATTRIBUTE_NORMAL
                None,
            );
            assert!(!h.is_null() && h.to_raw() != u32::MAX);
            ctx.memory.write::<u32>(0x2000, 0x1234);
            set_last_error(0);
            assert_eq!(
                err_of(super::DeviceIoControl(
                    &mut ctx,
                    h.to_raw(),
                    0x2d1400, // IOCTL_STORAGE_QUERY_PROPERTY: ntdll passes it to the server
                    0,
                    0,
                    0,
                    0,
                    0x2000,
                    0
                )),
                (false, 50)
            );
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0x1234);
            assert!(super::CloseHandle(&mut ctx, h));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

// Wine: dlls/kernelbase/console.c WriteConsoleOutputA/W (the region clipped to the source:
// Right = Left + width - 1, Bottom = Top + height - 1) and programs/conhost/conhost.c
// write_output, whose x and y are unsigned: a Left past the buffer writes nothing and leaves
// kernelbase's region (kernel32/tests/console.c test_WriteConsoleOutput's (200, 7, 211, 8) row,
// and one the source clips); a negative Top is a y past the buffer, so the first cell ends the
// write (break: nothing written) and Bottom is min(y + height, buffer height) - 1 in unsigned
// arithmetic (no Wine test covers it).
#[test]
fn console_output_outside_the_buffer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::console_output_outside_the_buffer"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            let h = console(ctx);
            let src = 0x4000;
            for i in 0..(23 * 17) {
                ctx.memory
                    .write::<[u16; 2]>(src + 4 * i, [0x41 + (i % 26) as u16, 0x10]);
            }
            // Negative Tops. Rows 0 and 1 before and after: unchanged.
            let rows = |ctx: &mut Context| {
                rect(ctx, 0x3000, [0, 0, 2, 1]);
                assert!(super::ReadConsoleOutputA(
                    ctx,
                    h,
                    0x5000,
                    coord(3, 2),
                    coord(0, 0),
                    0x3000
                ));
                ctx.memory.read::<[[u16; 2]; 6]>(0x5000)
            };
            let before = rows(ctx);
            for (region, want) in [
                ([0, -1, 2, 0], [0, -1, 2, 0]),         // y + 2 wraps to 1: Bottom 0
                ([0, -1, 2, -1], [0, -1, 2, -1]),       // y + 1 wraps to 0: Bottom -1
                ([0, -100, 2, -99], [0, -100, 2, 149]), // no wrap: the buffer's last row
            ] {
                rect(ctx, 0x3000, region);
                assert!(super::WriteConsoleOutputA(
                    ctx,
                    h,
                    src,
                    coord(3, 2),
                    coord(0, 0),
                    0x3000
                ));
                let got = ctx.memory.read::<[i16; 4]>(0x3000);
                assert_eq!(rows(ctx), before, "{region:?} wrote cells");
                assert_eq!(got, want, "{region:?}");
            }
            for (region, size, at, want) in [
                (
                    [200, 7, 211, 8],
                    coord(23, 17),
                    coord(2, 3),
                    [200, 7, 211, 8],
                ),
                (
                    [200, 7, 230, 8],
                    coord(23, 17),
                    coord(2, 3),
                    [200, 7, 220, 8],
                ),
            ] {
                rect(ctx, 0x3000, region);
                assert!(super::WriteConsoleOutputA(ctx, h, src, size, at, 0x3000));
                assert_eq!(ctx.memory.read::<[i16; 4]>(0x3000), want, "{region:?}");
            }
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

/// What the registered-wait tests' callback does (WAIT_MODE): SetEvent its context (Wine's
/// signaled_function and timeout_function), signal WAIT_STARTED then wait for its context
/// (wait_complete_function, with a handshake for Wine's Sleep(50)), or only yield (a callback
/// that is called again and again).
const SIGNAL: u32 = 0;
const BLOCK: u32 = 1;
const YIELD: u32 = 2;
/// Signal WAIT_STARTED, sleep, then set WAIT_RETURNED (Wine's Sleep(50) before it returns).
const SLOW: u32 = 3;
static WAIT_RETURNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WAIT_MODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SIGNAL);
static WAIT_STARTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// (thread id, Context, TimerOrWaitFired) of each callback, recorded as it starts.
static WAIT_SEEN: std::sync::Mutex<Vec<(u32, u32, u32)>> = std::sync::Mutex::new(Vec::new());

fn wait_seen() -> Vec<(u32, u32, u32)> {
    WAIT_SEEN.lock().unwrap().clone()
}

/// waitreg's TEST_HOOK: each wait thread's CALLBACK_2 is a WAITORTIMERCALLBACK doing WAIT_MODE.
fn install_wait_callback() {
    use std::sync::atomic::Ordering::SeqCst;
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            WAIT_SEEN.lock().unwrap().push((ctx.thread_id, a[0], a[1]));
            let event = HANDLE::from_raw(a[0]);
            match WAIT_MODE.load(SeqCst) {
                SIGNAL => {
                    super::SetEvent(ctx, event);
                }
                BLOCK => {
                    super::SetEvent(ctx, HANDLE::from_raw(WAIT_STARTED.load(SeqCst)));
                    assert_eq!(super::WaitForSingleObject(ctx, event, u32::MAX), 0);
                }
                SLOW => {
                    super::SetEvent(ctx, HANDLE::from_raw(WAIT_STARTED.load(SeqCst)));
                    super::Sleep(ctx, 50);
                    WAIT_RETURNED.store(true, SeqCst);
                }
                _ => super::Sleep(ctx, 1),
            }
        }))
    });
}

/// k32_context with a process heap, as thread creation needs (iocb.rs's test).
fn thread_context() -> Context {
    let ctx = k32_context();
    assert!(super::mappings().reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    super::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    *super::waitreg::TEST_HOOK.lock().unwrap() = Some(install_wait_callback);
    ctx
}

/// Hand over until the worker reaches the state under test. The own-process
/// watchdog covers hangs, including a worker that never finishes.
fn wait_until(ctx: &mut Context, mut done: impl FnMut() -> bool) {
    while !done() {
        super::Sleep(ctx, 1);
    }
}

/// UnregisterWait drops the registration's reference to the cancel event. The
/// worker drops the last one after its last callback (waitreg.rs).
fn wait_for_worker_exit(ctx: &mut Context, w: HANDLE) {
    wait_until(ctx, || super::lock().objects.object(w).is_none());
}

// Wine: ntdll/tests/threadpool.c RtlDeregisterWaitEx: before the wait is satisfied, with
// INVALID_HANDLE_VALUE or an event, success; while the callback runs, INVALID_HANDLE_VALUE returns
// success once it has returned, an event STATUS_PENDING at once and the event is signalled as the
// callback returns. (Through kernel32 STATUS_PENDING is FALSE, ERROR_IO_PENDING.)
#[test]
fn unregister_wait_ex() {
    crate::test_util::in_own_process(concat!(module_path!(), "::unregister_wait_ex"), || {
        use std::sync::atomic::Ordering::SeqCst;
        let mut ctx = thread_context();
        let ctx = &mut ctx;
        let cb = crate::test_util::CALLBACK_2;
        let never = super::CreateEventW(ctx, Ptr::new(0), true, false, Ptr::new(0));
        let go = super::CreateEventW(ctx, Ptr::new(0), true, true, Ptr::new(0));
        let release = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));
        let done = super::CreateEventW(ctx, Ptr::new(0), true, false, Ptr::new(0));
        let started = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));
        WAIT_STARTED.store(started.to_raw(), SeqCst);
        let register = |ctx: &mut Context, object: HANDLE| {
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                object,
                cb,
                release.to_raw().into(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            w
        };

        // No callback running.
        for completion in [u32::MAX, done.to_raw()] {
            let w = register(ctx, never);
            assert!(super::UnregisterWaitEx(ctx, w.to_raw(), completion));
            wait_for_worker_exit(ctx, w);
        }
        assert_eq!(super::WaitForSingleObject(ctx, done, 0), 0);
        assert!(super::ResetEvent(ctx, done));

        // An event, the callback running.
        WAIT_MODE.store(BLOCK, SeqCst);
        let w = register(ctx, go);
        assert_eq!(super::WaitForSingleObject(ctx, started, u32::MAX), 0);
        set_last_error(0);
        assert_eq!(
            err_of(super::UnregisterWaitEx(ctx, w.to_raw(), done.to_raw())),
            (false, 997)
        );
        assert_eq!(super::WaitForSingleObject(ctx, done, 0), 0x102);
        assert!(super::SetEvent(ctx, release));
        assert_eq!(super::WaitForSingleObject(ctx, done, u32::MAX), 0);
        wait_for_worker_exit(ctx, w);

        // INVALID_HANDLE_VALUE, the callback running.
        WAIT_MODE.store(SLOW, SeqCst);
        let w = register(ctx, go);
        assert_eq!(super::WaitForSingleObject(ctx, started, u32::MAX), 0);
        assert!(super::UnregisterWaitEx(ctx, w.to_raw(), u32::MAX));
        assert!(WAIT_RETURNED.load(SeqCst));
        wait_for_worker_exit(ctx, w);

        set_last_error(0);
        assert_eq!(
            err_of(super::UnregisterWaitEx(ctx, 0, u32::MAX)),
            (false, 6)
        );
    });
}

// Wine: kernel32/tests/thread.c test_RegisterWaitForSingleObject: the signalled case (the
// callback gets FALSE; UnregisterWait once it has finished: TRUE), the cancel case (UnregisterWait
// before the object is signalled: TRUE), UnregisterWait while the callback runs (FALSE,
// ERROR_IO_PENDING), the timeout case (a 0 ms timeout: TRUE), UnregisterWait(NULL)
// (ERROR_INVALID_HANDLE). The callbacks and the test synchronize through events.
#[test]
fn registered_wait_callbacks() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::registered_wait_callbacks"),
        || {
            use std::sync::atomic::Ordering::SeqCst;
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            let cb = crate::test_util::CALLBACK_2;
            let handle = super::CreateEventW(ctx, Ptr::new(0), true, true, Ptr::new(0));
            let complete = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));

            // Signalled.
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            assert_eq!(super::WaitForSingleObject(ctx, complete, u32::MAX), 0);
            let seen = wait_seen();
            assert_eq!(seen.len(), 1, "{seen:x?}");
            assert_ne!(seen[0].0, ctx.thread_id, "callback on the caller's thread");
            assert_eq!((seen[0].1, seen[0].2), (complete.to_raw(), 0));
            wait_until(ctx, || super::waitreg::idle(w.to_raw()));
            assert!(super::UnregisterWait(ctx, w.to_raw()));

            // Cancelled before the object is signalled: no callback.
            assert!(super::ResetEvent(ctx, handle));
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            assert!(super::UnregisterWait(ctx, w.to_raw()));
            assert!(super::SetEvent(ctx, handle));
            wait_for_worker_exit(ctx, w);
            assert_eq!(wait_seen().len(), 1);

            // UnregisterWait while the callback runs.
            WAIT_MODE.store(BLOCK, SeqCst);
            let started = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));
            WAIT_STARTED.store(started.to_raw(), SeqCst);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            assert_eq!(super::WaitForSingleObject(ctx, started, u32::MAX), 0);
            set_last_error(0);
            assert_eq!(err_of(super::UnregisterWait(ctx, w.to_raw())), (false, 997));
            assert!(super::SetEvent(ctx, complete));
            wait_for_worker_exit(ctx, w);
            WAIT_MODE.store(SIGNAL, SeqCst);
            let n = wait_seen().len();
            assert_eq!(n, 2);

            // A 0 ms timeout: TimerOrWaitFired TRUE.
            assert!(super::ResetEvent(ctx, handle));
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                cb,
                complete.to_raw().into(),
                0,
                8,
            );
            assert!(!w.is_null());
            assert_eq!(super::WaitForSingleObject(ctx, complete, u32::MAX), 0);
            let seen = wait_seen();
            assert_eq!(seen.len(), n + 1, "{seen:x?}");
            assert_eq!((seen[n].1, seen[n].2), (complete.to_raw(), 1));
            wait_until(ctx, || super::waitreg::idle(w.to_raw()));
            assert!(super::UnregisterWait(ctx, w.to_raw()));

            set_last_error(0xdead_beef);
            assert_eq!(err_of(super::UnregisterWait(ctx, 0)), (false, 6));
        },
    );
}

// Review of crysk32c-fixes (round 1), from Wine dlls/ntdll/threadpool.c RtlDeregisterWaitEx
// (TpSetWait(NULL): no callback starts after deregistration; STATUS_PENDING while one is pending
// or running): an object that stays signalled (a manual-reset event, a wait without
// WT_EXECUTEONLYONCE) fires no callback once UnregisterWait has returned, and neither does a
// signalled one unregistered at once.
#[test]
fn unregistered_wait_stops_firing() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::unregistered_wait_stops_firing"),
        || {
            use std::sync::atomic::Ordering::SeqCst;
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            let cb = crate::test_util::CALLBACK_2;
            let handle = super::CreateEventW(ctx, Ptr::new(0), true, true, Ptr::new(0));
            let complete = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));

            // Repeating, on a manual-reset event left signalled.
            WAIT_MODE.store(YIELD, SeqCst);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                cb,
                complete.to_raw().into(),
                u32::MAX,
                0,
            );
            assert!(!w.is_null());
            wait_until(ctx, || wait_seen().len() >= 3);
            set_last_error(0);
            let r = err_of(super::UnregisterWait(ctx, w.to_raw()));
            let n = wait_seen().len();
            assert!(r == (true, 0) || r == (false, 997), "{r:?}");
            wait_for_worker_exit(ctx, w);
            // TRUE: none was granted. ERROR_IO_PENDING: one was, and may count itself after `n`.
            let late = wait_seen().len() - n;
            assert!(
                late <= usize::from(!r.0),
                "{late} callbacks after UnregisterWait {r:?}"
            );

            // Signalled, unregistered at once: TRUE and no callback after it, or ERROR_IO_PENDING.
            WAIT_MODE.store(SIGNAL, SeqCst);
            for _ in 0..20 {
                let before = wait_seen().len();
                let w = super::RegisterWaitForSingleObjectEx(
                    ctx,
                    handle,
                    cb,
                    complete.to_raw().into(),
                    u32::MAX,
                    8,
                );
                assert!(!w.is_null());
                set_last_error(0);
                let r = err_of(super::UnregisterWait(ctx, w.to_raw()));
                // (The callback may be over already: threads run at once.)
                let n = wait_seen().len();
                wait_for_worker_exit(ctx, w);
                match r {
                    (true, _) => assert_eq!(wait_seen().len(), n, "callback after TRUE"),
                    other => assert_eq!(other, (false, 997)),
                }
                assert!(wait_seen().len() <= before + 1, "more than one callback");
            }
        },
    );
}

// Wine: dlls/kernelbase/sync.c RegisterWaitForSingleObjectEx (normalize_std_handle, then
// RtlRegisterWait, which validates nothing) and dlls/ntdll/threadpool.c (TpSetWait(NULL) queues
// no wait; waitqueue_thread_proc times a wait out before waiting, so an object that can't be
// waited on still gets its timeout callbacks); a failed thread start is NULL with
// ERROR_NOT_ENOUGH_MEMORY (thread.rs's create_thread, as CreateThread) and leaves nothing
// registered.
#[test]
fn registered_wait_handles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::registered_wait_handles"), || {
        let mut ctx = thread_context();
        let ctx = &mut ctx;
        let cb = crate::test_util::CALLBACK_2;
        let complete = super::CreateEventW(ctx, Ptr::new(0), false, false, Ptr::new(0));

        // NULL: registered, never fires.
        let w = super::RegisterWaitForSingleObjectEx(
            ctx,
            HANDLE::null(),
            cb,
            complete.to_raw().into(),
            0,
            8,
        );
        assert!(!w.is_null());
        assert_eq!(super::WaitForSingleObject(ctx, complete, 200), 0x102);
        assert!(super::UnregisterWait(ctx, w.to_raw()));
        // Not an object: registered, and its timeout fires.
        let w = super::RegisterWaitForSingleObjectEx(
            ctx,
            HANDLE::from_raw(0x4321),
            cb,
            complete.to_raw().into(),
            0,
            8,
        );
        assert!(!w.is_null());
        assert_eq!(super::WaitForSingleObject(ctx, complete, u32::MAX), 0);
        assert_eq!(
            wait_seen().last().map(|s| (s.1, s.2)),
            Some((complete.to_raw(), 1))
        );
        wait_until(ctx, || super::waitreg::idle(w.to_raw()));
        assert!(super::UnregisterWait(ctx, w.to_raw()));

        // STD_INPUT_HANDLE stands for the standard input's handle.
        let handle = super::CreateEventW(ctx, Ptr::new(0), true, true, Ptr::new(0));
        assert!(super::SetStdHandle(ctx, -10i32 as u32, handle.to_raw()));
        let w = super::RegisterWaitForSingleObjectEx(
            ctx,
            HANDLE::from_raw(-10i32 as u32),
            cb,
            complete.to_raw().into(),
            u32::MAX,
            8,
        );
        assert!(!w.is_null());
        assert_eq!(super::WaitForSingleObject(ctx, complete, u32::MAX), 0);
        assert_eq!(
            wait_seen().last().map(|s| (s.1, s.2)),
            Some((complete.to_raw(), 0))
        );
        wait_until(ctx, || super::waitreg::idle(w.to_raw()));
        assert!(super::UnregisterWait(ctx, w.to_raw()));

        // The thread can't start.
        let before = super::waitreg::registered();
        super::thread::FAIL_SPAWN.store(true, std::sync::atomic::Ordering::Relaxed);
        set_last_error(0);
        let w = super::RegisterWaitForSingleObjectEx(
            ctx,
            handle,
            cb,
            complete.to_raw().into(),
            u32::MAX,
            8,
        );
        super::thread::FAIL_SPAWN.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(w.is_null());
        assert_eq!(last_error(), 8);
        assert_eq!(super::waitreg::registered(), before);
    });
}

const OUT: u32 = 0x2000;

fn console(ctx: &mut Context) -> u32 {
    // The console's input event is a kernel32 object (k32con-fixes), as in a running program.
    super::init_state(0, 0..0);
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
