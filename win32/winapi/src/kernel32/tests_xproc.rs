//! NtAllocateVirtualMemory / NtFreeVirtualMemory in this process and in a child's (xproc.rs,
//! issue 1906), and the channel under them. Expected values: Wine 12 dlls/ntdll/tests/virtual.c
//! test_NtAllocateVirtualMemory (121-133, 185-189, 247-285) and dlls/kernel32/tests/sync.c
//! test_apc_deadlock (2849-2858: an allocation and free in a child, which sleeps alertably, with
//! its thread suspended between them); statuses for a thread handle and an ended process: Wine's
//! server (get_process_from_handle, queue_apc's STATUS_PROCESS_IS_TERMINATING); zero_bits:
//! virtual.c 142-200 (1..20: success at an address under the limit, or STATUS_NO_MEMORY; 21:
//! STATUS_NO_MEMORY or STATUS_INVALID_PARAMETER).

use super::*;
use crate::ntdll::{NtAllocateVirtualMemory, NtFreeVirtualMemory};
use crate::test_util::{context, in_own_process};

const ME: u32 = 0xffff_ffff; // NtCurrentProcess()
const BASE: u32 = 0x3200;
const SIZE: u32 = 0x3204;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;
const PAGE_READWRITE: u32 = 4;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const STATUS_SUCCESS: u32 = 0;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_NO_MEMORY: u32 = 0xc000_0017;
const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
const STATUS_OBJECT_TYPE_MISMATCH: u32 = 0xc000_0024;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_FREE_VM_NOT_AT_BASE: u32 = 0xc000_009f;
const STATUS_MEMORY_NOT_ALLOCATED: u32 = 0xc000_00a0;
const STATUS_INVALID_PARAMETER_3: u32 = 0xc000_00f1;
const STATUS_PROCESS_IS_TERMINATING: u32 = 0xc000_010a;

fn process_context() -> runtime::Context {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    ctx.memory.null_page = false;
    init_state(0x40_0000, 0..0);
    ctx
}

/// NtAllocateVirtualMemory(process, &base, zero_bits, &size, ty, prot): (status, base, size).
fn alloc(
    ctx: &mut runtime::Context,
    process: u32,
    base: u32,
    zero_bits: u32,
    size: u32,
    ty: u32,
    prot: u32,
) -> (u32, u32, u32) {
    ctx.memory.write::<u32>(BASE, base);
    ctx.memory.write::<u32>(SIZE, size);
    let status = NtAllocateVirtualMemory(
        ctx,
        crate::HANDLE::from_raw(process),
        BASE,
        zero_bits,
        SIZE,
        ty,
        prot,
    );
    (
        status,
        ctx.memory.read::<u32>(BASE),
        ctx.memory.read::<u32>(SIZE),
    )
}

/// NtFreeVirtualMemory(process, &base, &size, ty): (status, base, size).
fn free(
    ctx: &mut runtime::Context,
    process: u32,
    base: u32,
    size: u32,
    ty: u32,
) -> (u32, u32, u32) {
    ctx.memory.write::<u32>(BASE, base);
    ctx.memory.write::<u32>(SIZE, size);
    let status = NtFreeVirtualMemory(ctx, crate::HANDLE::from_raw(process), BASE, SIZE, ty);
    (
        status,
        ctx.memory.read::<u32>(BASE),
        ctx.memory.read::<u32>(SIZE),
    )
}

/// In this process: an allocation, the 64 KiB conflict, 22 zero bits, size 0; the free checks
/// and sizes of ntdll's virtual.c 247-285; a second release of the same base.
#[test]
fn own_process_allocate_and_free() {
    in_own_process(
        concat!(module_path!(), "::own_process_allocate_and_free"),
        || {
            let mut ctx = process_context();
            let rc = MEM_RESERVE | MEM_COMMIT;
            let (st, a1, n) = alloc(&mut ctx, ME, 0, 0, 0x1000, rc, PAGE_EXECUTE_READWRITE);
            assert_eq!((st, n), (STATUS_SUCCESS, 0x1000));
            assert_ne!(a1, 0);
            let (st, ..) = alloc(
                &mut ctx,
                ME,
                a1 + 0x1000,
                0,
                0x1000,
                rc,
                PAGE_EXECUTE_READWRITE,
            );
            assert_eq!(st, STATUS_CONFLICTING_ADDRESSES);
            let (st, ..) = alloc(&mut ctx, ME, 0, 22, 0x1000, rc, PAGE_EXECUTE_READWRITE);
            assert_eq!(st, STATUS_INVALID_PARAMETER_3);
            let (st, ..) = alloc(&mut ctx, ME, 0, 0, 0, rc, PAGE_READWRITE);
            assert_eq!(st, STATUS_INVALID_PARAMETER);
            assert_eq!(free(&mut ctx, ME, a1, 0, MEM_RELEASE).0, STATUS_SUCCESS);

            let (st, a1, n) = alloc(&mut ctx, ME, 0, 0, 0x10000, rc, PAGE_EXECUTE_READWRITE);
            assert_eq!((st, n), (STATUS_SUCCESS, 0x10000));
            assert_eq!(
                free(&mut ctx, ME, a1 + 0x1fff, 2, MEM_DECOMMIT),
                (STATUS_SUCCESS, a1 + 0x1000, 0x2000)
            );
            assert_eq!(
                free(&mut ctx, ME, a1 + 0x1001, 0, MEM_DECOMMIT),
                (STATUS_FREE_VM_NOT_AT_BASE, a1 + 0x1001, 0)
            );
            assert_eq!(
                free(&mut ctx, ME, a1 + 0xffe, 0, MEM_DECOMMIT),
                (STATUS_SUCCESS, a1, 0)
            );
            assert_eq!(
                free(&mut ctx, ME, a1 + 0x1001, 0, MEM_RELEASE),
                (STATUS_FREE_VM_NOT_AT_BASE, a1 + 0x1001, 0)
            );
            assert_eq!(
                free(&mut ctx, ME, a1 + 0xfff, 0, MEM_RELEASE),
                (STATUS_SUCCESS, a1, 0x10000)
            );
            assert_eq!(
                free(&mut ctx, ME, a1, 0, MEM_RELEASE).0,
                STATUS_MEMORY_NOT_ALLOCATED
            );
            // Not a process handle.
            assert_eq!(
                alloc(&mut ctx, 0x1234, 0, 0, 0x1000, rc, PAGE_READWRITE).0,
                STATUS_INVALID_HANDLE
            );
        },
    );
}

/// The child side of `child_allocates_and_frees_for_its_parent` and
/// `messages_to_another_process_window` (a no-op run on its own): serve the parent's requests
/// until it ends this process. Its "message loop": a message sent to its window returns
/// msg + wParam + lParam; one posted is posted back to the parent's first window as msg + 1.
#[test]
fn serving_child() {
    if std::env::var_os("THESEUS_XPROC_TEST_CHILD").is_none() {
        return;
    }
    let mut ctx = process_context();
    super::xproc::serve_parent(&mut ctx);
    // The parent's TerminateProcess ends it; bounded in case the parent is gone.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < end {
        super::xproc::run_sends(&mut |[_, m, w, l]| m.wrapping_add(w).wrapping_add(l));
        for [_, m, w, l] in super::xproc::take_posts() {
            let parents = super::xproc::hwnd_floor_of(0x100) + 4;
            assert!(super::xproc::post_foreign(parents, m + 1, w, l));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::process::exit(3);
}

/// This test binary again, as `serving_child`.
fn serving_child_spawner(_exe: Option<&std::path::Path>) -> Option<std::process::Command> {
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args([
        "--exact",
        "kernel32::tests_xproc::serving_child",
        "--test-threads=1",
        "--nocapture",
    ])
    .env("THESEUS_XPROC_TEST_CHILD", "1");
    Some(cmd)
}

/// sync.c test_apc_deadlock's loop: allocations and frees in a child process (in its memory,
/// not ours), also while its thread is suspended; a thread handle is the wrong type; a child
/// that has ended is STATUS_PROCESS_IS_TERMINATING. The suspended half is weak: child.rs's
/// SuspendThread of a child's thread is faked (counted, the child keeps running), so this
/// shows only that the request doesn't need the child's guest threads, not that it is served
/// while they are really stopped.
#[test]
fn child_allocates_and_frees_for_its_parent() {
    in_own_process(
        concat!(module_path!(), "::child_allocates_and_frees_for_its_parent"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-xproc");
            let mut ctx = process_context();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(serving_child_spawner);
            let cmdline = 0x2000;
            for (i, &b) in b"prog.exe apc_deadlock\0".iter().enumerate() {
                ctx.memory.write::<u8>(cmdline + i as u32, b);
            }
            assert!(CreateProcessA(
                &mut ctx, 0, cmdline, 0, 0, false, 0, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            let ht = ctx.memory.read::<u32>(0x3004);
            let rc = MEM_RESERVE | MEM_COMMIT;
            for i in 0..200 {
                if i % 2 == 1 {
                    assert_eq!(SuspendThread(&mut ctx, crate::HANDLE::from_raw(ht)), 0);
                }
                let (st, base, n) = alloc(&mut ctx, hp, 0, 0, 0x1000, rc, PAGE_READWRITE);
                assert_eq!((st, n), (STATUS_SUCCESS, 0x1000), "allocation {i}");
                assert_ne!(base, 0);
                // The child's memory, not ours.
                assert!(super::vprot::query(base).is_none());
                assert_eq!(
                    free(&mut ctx, hp, base, 0, MEM_RELEASE),
                    (STATUS_SUCCESS, base, 0x1000),
                    "free {i}"
                );
                assert_eq!(
                    free(&mut ctx, hp, base, 0, MEM_RELEASE).0,
                    STATUS_MEMORY_NOT_ALLOCATED
                );
                if i % 2 == 1 {
                    assert_eq!(ResumeThread(&mut ctx, crate::HANDLE::from_raw(ht)), 1);
                }
            }
            // zero_bits goes to the child: 20 leaves 0x000-0xfff, where nothing fits.
            let (st, base, _) = alloc(&mut ctx, hp, 0, 20, 0x1000, rc, PAGE_READWRITE);
            assert!(
                st == STATUS_NO_MEMORY || (st == STATUS_SUCCESS && base >> 12 == 0),
                "zero_bits 20 in the child: {st:#x} {base:#x}"
            );
            assert_eq!(
                alloc(&mut ctx, ht, 0, 0, 0x1000, rc, PAGE_READWRITE).0,
                STATUS_OBJECT_TYPE_MISMATCH
            );
            assert!(TerminateProcess(&mut ctx, hp, 0));
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 10_000),
                0
            );
            assert_eq!(
                alloc(&mut ctx, hp, 0, 0, 0x1000, rc, PAGE_READWRITE).0,
                STATUS_PROCESS_IS_TERMINATING
            );
            assert_eq!(
                free(&mut ctx, hp, 0x10000, 0, MEM_RELEASE).0,
                STATUS_PROCESS_IS_TERMINATING
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The channel itself: requests both ways over one socket pair, answered by each end's handler
/// and matched to their callers; a call to an end that is gone gets None.
#[cfg(unix)]
use super::xproc::Link;

#[cfg(unix)]
#[test]
fn link_carries_requests_both_ways() {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let la = Link::start(a, "test a", Box::new(|k, w| vec![k, w.iter().sum()])).unwrap();
    let lb = Link::start(b, "test b", Box::new(|k, w| vec![k + 100, w.len() as u32])).unwrap();
    assert_eq!(la.call(7, &[1, 2, 3]), Some(vec![107, 3]));
    assert_eq!(lb.call(5, &[1, 2, 3]), Some(vec![5, 6]));
    // Concurrent callers each get their own reply.
    let threads: Vec<_> = (0..8u32)
        .map(|i| {
            let la = la.clone();
            std::thread::spawn(move || la.call(i, &[0; 5]))
        })
        .collect();
    for (i, t) in threads.into_iter().enumerate() {
        assert_eq!(t.join().unwrap(), Some(vec![i as u32 + 100, 5]));
    }
    let (c, d) = std::os::unix::net::UnixStream::pair().unwrap();
    let lc = Link::start(c, "test c", Box::new(|_, _| vec![])).unwrap();
    drop(d);
    assert_eq!(lc.call(1, &[]), None);
}

/// zero_bits (virtual.c 142-200): an allocation ends under 0xffffffff >> zero_bits, or is
/// STATUS_NO_MEMORY; one refused leaves nothing allocated.
#[test]
fn own_process_zero_bits() {
    in_own_process(concat!(module_path!(), "::own_process_zero_bits"), || {
        let mut ctx = process_context();
        let rc = MEM_RESERVE | MEM_COMMIT;
        let (st, first, _) = alloc(&mut ctx, ME, 0, 0, 0x1000, rc, PAGE_READWRITE);
        assert_eq!(st, STATUS_SUCCESS);
        assert_eq!(free(&mut ctx, ME, first, 0, MEM_RELEASE).0, STATUS_SUCCESS);
        for zero_bits in [1, 2, 9, 12, 16, 20] {
            let (st, base, _) = alloc(&mut ctx, ME, 0, zero_bits, 0x1000, rc, PAGE_READWRITE);
            assert!(
                st == STATUS_SUCCESS || st == STATUS_NO_MEMORY,
                "zero_bits {zero_bits}: {st:#x}"
            );
            if st == STATUS_SUCCESS {
                assert_eq!(
                    base >> (32 - zero_bits),
                    0,
                    "zero_bits {zero_bits}: {base:#x}"
                );
                assert_eq!(free(&mut ctx, ME, base, 0, MEM_RELEASE).0, STATUS_SUCCESS);
            } else {
                // Nothing left behind where the allocation would have gone.
                assert!(
                    super::vprot::query(first).is_none(),
                    "zero_bits {zero_bits}"
                );
            }
        }
        // 20 leaves only the first page, never allocatable (64 KiB granularity).
        assert_eq!(
            alloc(&mut ctx, ME, 0, 20, 0x1000, rc, PAGE_READWRITE).0,
            STATUS_NO_MEMORY
        );
        let st = alloc(&mut ctx, ME, 0, 21, 0x1000, rc, PAGE_EXECUTE_READWRITE).0;
        assert!(
            st == STATUS_NO_MEMORY || st == STATUS_INVALID_PARAMETER,
            "21: {st:#x}"
        );
        assert!(super::vprot::query(first).is_none());
    });
}

/// The Nt* functions leave the thread's last error alone (they return a status; Wine's never
/// call SetLastError), on success and on failure, in the TEB too.
#[test]
fn nt_calls_keep_last_error() {
    in_own_process(
        concat!(module_path!(), "::nt_calls_keep_last_error"),
        || {
            let mut ctx = process_context();
            ctx.cpu.regs.fs_base = 0x5000; // a TEB: LastErrorValue at +0x34
            let teb_error = 0x5034;
            SetLastError(&mut ctx, 0x1234);
            let rc = MEM_RESERVE | MEM_COMMIT;
            let check = |ctx: &mut runtime::Context, what: &str| {
                flush_last_error(ctx);
                assert_eq!(ctx.memory.read::<u32>(teb_error), 0x1234, "{what}: TEB");
                assert_eq!(GetLastError(ctx), 0x1234, "{what}");
            };
            let (st, a, _) = alloc(&mut ctx, ME, 0, 0, 0x1000, rc, PAGE_READWRITE);
            assert_eq!(st, STATUS_SUCCESS);
            check(&mut ctx, "allocation");
            let st = alloc(&mut ctx, ME, a, 0, 0x1000, rc, PAGE_READWRITE).0;
            assert_eq!(st, STATUS_CONFLICTING_ADDRESSES);
            check(&mut ctx, "conflicting allocation");
            assert_eq!(free(&mut ctx, ME, a, 0, MEM_RELEASE).0, STATUS_SUCCESS);
            check(&mut ctx, "free");
            assert_eq!(
                free(&mut ctx, ME, a, 0, MEM_RELEASE).0,
                STATUS_MEMORY_NOT_ALLOCATED
            );
            check(&mut ctx, "free of nothing");
            assert_eq!(
                alloc(&mut ctx, ME, 0, 20, 0x1000, rc, PAGE_READWRITE).0,
                STATUS_NO_MEMORY
            );
            check(&mut ctx, "zero_bits refusal");
        },
    );
}

/// Which handles name a process (Wine server/handle.c get_handle_obj): this process's own id
/// opened acts here; a thread's handle, NtCurrentThread() (-2) and an event are
/// STATUS_OBJECT_TYPE_MISMATCH; no handle at all is STATUS_INVALID_HANDLE.
#[test]
fn process_handles() {
    in_own_process(concat!(module_path!(), "::process_handles"), || {
        let mut ctx = process_context();
        let rc = MEM_RESERVE | MEM_COMMIT;
        let pid = GetCurrentProcessId(&mut ctx);
        let me = OpenProcess(&mut ctx, 0x1f_0fff, false, pid);
        assert_ne!(me, 0);
        let (st, a, _) = alloc(&mut ctx, me, 0, 0, 0x1000, rc, PAGE_READWRITE);
        assert_eq!(st, STATUS_SUCCESS);
        assert!(super::vprot::query(a).is_some(), "in this process");
        assert_eq!(free(&mut ctx, me, a, 0, MEM_RELEASE).0, STATUS_SUCCESS);
        let event = CreateEventA(
            &mut ctx,
            crate::Ptr::new(0),
            true,
            false,
            crate::Ptr::new(0),
        );
        assert_ne!(event.to_raw(), 0);
        for h in [0xffff_fffe, event.to_raw()] {
            assert_eq!(
                alloc(&mut ctx, h, 0, 0, 0x1000, rc, PAGE_READWRITE).0,
                STATUS_OBJECT_TYPE_MISMATCH,
                "{h:#x}"
            );
            assert_eq!(
                free(&mut ctx, h, 0x10000, 0, MEM_RELEASE).0,
                STATUS_OBJECT_TYPE_MISMATCH,
                "{h:#x}"
            );
        }
        assert_eq!(
            free(&mut ctx, 0x1234, 0x10000, 0, MEM_RELEASE).0,
            STATUS_INVALID_HANDLE
        );
    });
}

/// A request whose handler panics is still answered (STATUS_UNSUCCESSFUL) and the link goes on;
/// a broken stream ends the reader, and the other end then reads the end of the stream rather
/// than waiting.
#[cfg(unix)]
#[test]
fn link_survives_a_panicking_handler_and_closes() {
    use std::io::{Read, Write};
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let la = Link::start(a, "test a", Box::new(|_, _| vec![])).unwrap();
    let _lb = Link::start(
        b,
        "test b",
        Box::new(|k, _| {
            assert_ne!(k, 1, "request 1 panics");
            vec![k]
        }),
    )
    .unwrap();
    assert_eq!(la.call(1, &[]), Some(vec![0xc000_0001]));
    assert_eq!(la.call(2, &[]), Some(vec![2]));

    let (mut c, d) = std::os::unix::net::UnixStream::pair().unwrap();
    let ld = Link::start(d, "test d", Box::new(|k, _| vec![k])).unwrap();
    // A frame longer than any payload: the reader stops.
    c.write_all(&[3, 0, 0, 0, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff])
        .unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut buf = [0u8; 4];
    assert_eq!(c.read(&mut buf).unwrap(), 0, "end of stream");
    assert!(ld.is_closed());
    assert_eq!(ld.call(1, &[]), None);
}

/// Messages to another process's windows (issue 1463; Windows' HWNDs are system-wide: Wine
/// server/queue.c send_message, win32u/message.c send_inter_thread_message): a window number
/// names its process; a post to the child's window is queued there (the child posts one back
/// to ours), a send waits for the child's message loop and returns its result; a number no
/// process owns is refused.
#[cfg(unix)]
#[test]
fn messages_to_another_process_window() {
    in_own_process(
        concat!(module_path!(), "::messages_to_another_process_window"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-xproc-msg");
            let mut ctx = process_context();
            assert_eq!(GetCurrentProcessId(&mut ctx), 0x100);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(serving_child_spawner);
            let cmdline = 0x2000;
            for (i, &b) in b"prog.exe cursoricon\0".iter().enumerate() {
                ctx.memory.write::<u8>(cmdline + i as u32, b);
            }
            assert!(CreateProcessA(
                &mut ctx, 0, cmdline, 0, 0, false, 0, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            let pid = ctx.memory.read::<u32>(0x3008);
            let mine = super::xproc::hwnd_floor() + 4;
            let theirs = super::xproc::hwnd_floor_of(pid) + 4;
            assert_ne!(mine, theirs);
            assert_eq!(super::xproc::send_foreign(theirs, 0x401, 2, 3), Some(0x406));
            assert!(super::xproc::post_foreign(theirs, 0x500, 7, 8));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let mut got = Vec::new();
            while got.is_empty() && std::time::Instant::now() < end {
                got = super::xproc::take_posts();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(got, vec![[mine, 0x501, 7, 8]]);
            // A number no process owns.
            assert!(!super::xproc::post_foreign(0x7000_0000, 0x500, 0, 0));
            assert_eq!(super::xproc::send_foreign(0x7000_0000, 0x401, 0, 0), None);
            assert!(TerminateProcess(&mut ctx, hp, 0));
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 10_000),
                0
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
