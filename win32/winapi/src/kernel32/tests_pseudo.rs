//! The current-thread pseudo-handle and the TEB's process id (Crysis kernel32 review cause #3).
//! Expected values: Wine 12 dlls/kernel32/tests (process.c:451, thread.c:253-258 and 575-601,
//! sync.c:1404-1409) and dlls/kernelbase/thread.c (GetCurrentThread is (HANDLE)~1).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const PSEUDO: u32 = 0xffff_fffe;
const STILL_ACTIVE: u32 = 259;
const WAIT_TIMEOUT: u32 = 258;
const WAIT_FAILED: u32 = 0xffff_ffff;

/// A context whose thread has an object in the handle table, as program.rs makes it.
fn thread_context() -> runtime::Context {
    let mut ctx = context();
    init_state(0, 0..0);
    ctx.thread_handle = lock()
        .objects
        .add(Object::thread(ctx.thread_id, false))
        .to_raw();
    ctx
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/process.c:441-451, which
// compiles GetCurrentProcessId() as the read of TEB ClientId.UniqueProcess, fs:[0x20])
/// A new thread's TEB holds the process id at 0x20: the toolhelp snapshot's process is found
/// by it.
#[test]
fn teb_holds_the_process_id() {
    in_own_process(
        concat!(module_path!(), "::teb_holds_the_process_id"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x100_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x100_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            lock().init_thread(&mut ctx, 0);
            let teb = ctx.cpu.regs.fs_base;
            let pid = GetCurrentProcessId(&mut ctx);
            assert_ne!(pid, 0);
            assert_eq!(ctx.memory.read::<u32>(teb + 0x20), pid);
            assert_eq!(ctx.memory.read::<u32>(teb + 0x24), ctx.thread_id);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/thread.c GetCurrentThread (~1);
// kernel32 tests thread.c:253-258 and 575-601: SuspendThread/ResumeThread/GetExitCodeThread of
// GetCurrentThread() act on the caller; process.c test_DuplicateHandle: the duplicate is real)
/// GetCurrentThread() is 0xFFFFFFFE, and the thread calls take it as the calling thread:
/// ResumeThread (count 0), GetExitCodeThread (STILL_ACTIVE), QueueUserAPC, GetThreadPriority.
/// CloseHandle of it is TRUE and closes nothing.
#[test]
fn pseudo_handle_is_the_calling_thread() {
    in_own_process(
        concat!(module_path!(), "::pseudo_handle_is_the_calling_thread"),
        || {
            let mut ctx = thread_context();
            let h = GetCurrentThread(&mut ctx);
            assert_eq!(h.to_raw(), PSEUDO);
            assert_eq!(ResumeThread(&mut ctx, h), 0);
            let code = Ptr::<u32>::new(0x2000);
            assert!(GetExitCodeThread(&mut ctx, h, code));
            assert_eq!(ctx.memory.read::<u32>(0x2000), STILL_ACTIVE);
            assert_ne!(QueueUserAPC(&mut ctx, 0x1000, h, crate::Uptr(7)), 0);
            assert!(apc_pending(ctx.thread_id));
            assert_eq!(GetThreadPriority(&mut ctx, h), 0);
            assert!(CloseHandle(&mut ctx, h));
            let real = crate::HANDLE::from_raw(ctx.thread_handle);
            assert!(GetExitCodeThread(&mut ctx, real, Ptr::new(0x2000)));
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/sync.c:1404-1409: a waitable
// pseudo-handle times out in WaitForSingleObject; test_WaitForMultipleObjects: refused there)
/// WaitForSingleObject(GetCurrentThread(), 0): WAIT_TIMEOUT (the thread isn't signalled while it
/// runs); WaitForMultipleObjects refuses the pseudo-handle (WAIT_FAILED).
#[test]
fn pseudo_handle_waits() {
    in_own_process(concat!(module_path!(), "::pseudo_handle_waits"), || {
        let mut ctx = thread_context();
        let h = GetCurrentThread(&mut ctx);
        assert_eq!(WaitForSingleObject(&mut ctx, h, 0), WAIT_TIMEOUT);
        assert_eq!(WaitForSingleObjectEx(&mut ctx, h, 0, false), WAIT_TIMEOUT);
        ctx.memory.write::<u32>(0x2000, PSEUDO);
        assert_eq!(
            WaitForMultipleObjects(&mut ctx, 1, Ptr::new(0x2000), false, 0),
            WAIT_FAILED
        );
    });
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/thread.c:641-647, TerminateThread
// of another thread; the pseudo-handle names the caller, so a thread object with another id is
// untouched by ResumeThread of the pseudo-handle)
/// ResumeThread(GetCurrentThread()) acts on the caller, not on another suspended thread.
#[test]
fn pseudo_handle_is_not_another_thread() {
    in_own_process(
        concat!(module_path!(), "::pseudo_handle_is_not_another_thread"),
        || {
            let mut ctx = thread_context();
            let other = lock().objects.add(Object::thread(9, true));
            assert_eq!(ResumeThread(&mut ctx, crate::HANDLE::from_raw(PSEUDO)), 0);
            assert_eq!(ResumeThread(&mut ctx, other), 1);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/sync.c:3061-3066 and
// 3084-3087, test_QueueUserAPC)
/// NtQueueApcThread: a thread that has ended is STATUS_UNSUCCESSFUL with a routine and with
/// NULL, a handle that is no thread STATUS_INVALID_HANDLE; NULL on the calling thread's
/// pseudo-handle succeeds and queues nothing, so SleepEx(…, TRUE) is WAIT_OBJECT_0 (0), not
/// WAIT_IO_COMPLETION (queued, the wait jumped to 0: sync.c crashed).
#[test]
fn null_apc_routine_queues_nothing() {
    in_own_process(
        concat!(module_path!(), "::null_apc_routine_queues_nothing"),
        || {
            use crate::ntdll::NtQueueApcThread;
            const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
            const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
            let mut ctx = thread_context();
            let ended = lock().objects.add(Object::thread(77, false));
            thread_ended(ended, 77, 0xdeadbeef);
            let routine = crate::test_util::CALLBACK_1;
            assert_eq!(
                NtQueueApcThread(
                    &mut ctx,
                    ended,
                    routine,
                    crate::Uptr(1),
                    crate::Uptr(0),
                    crate::Uptr(0)
                ),
                STATUS_UNSUCCESSFUL
            );
            assert_eq!(
                NtQueueApcThread(
                    &mut ctx,
                    ended,
                    0,
                    crate::Uptr(0),
                    crate::Uptr(0),
                    crate::Uptr(0)
                ),
                STATUS_UNSUCCESSFUL
            );
            let bogus = crate::HANDLE::from_raw(0xdeadbeef);
            assert_eq!(
                NtQueueApcThread(
                    &mut ctx,
                    bogus,
                    routine,
                    crate::Uptr(1),
                    crate::Uptr(0),
                    crate::Uptr(0)
                ),
                STATUS_INVALID_HANDLE
            );
            let me = GetCurrentThread(&mut ctx);
            assert_eq!(
                NtQueueApcThread(
                    &mut ctx,
                    me,
                    0,
                    crate::Uptr(0),
                    crate::Uptr(0),
                    crate::Uptr(0)
                ),
                0
            );
            assert!(!apc_pending(ctx.thread_id));
            assert_eq!(SleepEx(&mut ctx, 0, true), 0);
        },
    );
}
