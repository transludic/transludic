//! NtAllocateVirtualMemory / NtFreeVirtualMemory in this process and in a child's (xproc.rs,
//! issue 1906), and the channel under them. Expected values: Wine 12 dlls/ntdll/tests/virtual.c
//! test_NtAllocateVirtualMemory (121-133, 185-189, 247-285) and dlls/kernel32/tests/sync.c
//! test_apc_deadlock (2849-2858: an allocation and free in a child, which sleeps alertably, with
//! its thread suspended between them); statuses for a thread handle and an ended process: Wine's
//! server (get_process_from_handle, queue_apc's STATUS_PROCESS_IS_TERMINATING).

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

/// The child side of `child_allocates_and_frees_for_its_parent` (a no-op run on its own): serve
/// the parent's requests until it ends this process.
#[test]
fn serving_child() {
    if std::env::var_os("THESEUS_XPROC_TEST_CHILD").is_none() {
        return;
    }
    let mut ctx = process_context();
    super::xproc::serve_parent(&mut ctx);
    // The parent's TerminateProcess ends it; bounded in case the parent is gone.
    std::thread::sleep(std::time::Duration::from_secs(60));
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
/// that has ended is STATUS_PROCESS_IS_TERMINATING.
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
#[test]
fn link_carries_requests_both_ways() {
    use super::xproc::Link;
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
