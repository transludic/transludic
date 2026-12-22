//! NtAllocateVirtualMemory / NtFreeVirtualMemory in this process and in a child's (xproc.rs,
//! issue 1906), and the channel under them. Expected values: Wine 12 dlls/ntdll/tests/virtual.c
//! test_NtAllocateVirtualMemory (121-133, 185-189, 247-285) and dlls/kernel32/tests/sync.c
//! test_apc_deadlock (2849-2858: an allocation and free in a child, which sleeps alertably, with
//! its thread suspended between them); statuses for a thread handle and an ended process: Wine's
//! server (get_process_from_handle, queue_apc's STATUS_PROCESS_IS_TERMINATING); zero_bits:
//! virtual.c 142-200 (1..20: success at an address under the limit, or STATUS_NO_MEMORY; 21:
//! STATUS_NO_MEMORY or STATUS_INVALID_PARAMETER).

use super::*;
use crate::Ptr;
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

/// The child side of `child_allocates_and_frees_for_its_parent` (a no-op run on its own): serve
/// the parent's requests until it ends this process.
#[test]
fn serving_child() {
    if std::env::var_os("THESEUS_XPROC_TEST_CHILD").as_deref() != Some("1".as_ref()) {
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
            // A hang guard only (issue 2569): a loaded machine may be slow to reap the child.
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 60_000),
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

// ---- messages to another process's windows (issue 1463), through user32's entry points.
// Windows' HWNDs are system-wide (Wine server/queue.c send_message, win32u/message.c
// send_inter_thread_message, send_notify_message): the parent's PostMessageA/SendMessageA/
// SendNotifyMessageA to the child's window reach the child's message loop (gui_child), and the
// child's to the parent's window reach this one's GetMessageA/PeekMessageA/MsgWait.

mod gui {
    use crate::{
        FromABIParam, Ptr,
        test_util::{CALLBACK_4, ON_CALLBACK, context_of},
        user32::*,
    };
    use runtime::Context;

    pub const MSGP: u32 = 0x1_0800;
    const STR: u32 = 0x1_0000;
    const WCX: u32 = 0x1_0900;
    const CMDLINE: u32 = 0x1_a000;
    const PI: u32 = 0x1_b000;
    /// The parent's first window (process 0x100's floor + 4), where the child sends and posts.
    pub const PARENTS: u32 = 0x1_0014;

    /// A process's context as user32's tests make it.
    pub fn context() -> Context {
        let ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        ctx
    }

    /// The window procedure (CALLBACK_4): `f(hwnd, msg, w, l)`'s answer, else DefWindowProcA's.
    pub fn wndproc(f: impl Fn(&mut Context, [u32; 4]) -> Option<u32> + 'static) {
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                let m = [a[0], a[1], a[2], a[3]];
                ctx.cpu.regs.eax = match f(ctx, m) {
                    Some(r) => r,
                    None => {
                        let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                        DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3])
                    }
                };
            }))
        });
    }

    /// A top-level window of a class whose procedure is CALLBACK_4.
    pub fn window(ctx: &mut Context) -> u32 {
        for (i, &b) in b"XprocTest\0".iter().enumerate() {
            ctx.memory.write::<u8>(STR + i as u32, b);
        }
        let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
        ctx.memory.write(WCX, wcx);
        RegisterClassExA(ctx, WCX);
        CreateWindowExA(
            ctx,
            0,
            Ptr::new(STR),
            Ptr::new(0),
            0x00cf_0000, // WS_OVERLAPPEDWINDOW
            0,
            0,
            CW::from_abi(100),
            CW::from_abi(100),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        )
        .to_raw()
    }

    /// CreateProcessA of the test's child (the spawner set): (process handle, process id).
    pub fn create_child(ctx: &mut Context) -> (u32, u32) {
        let dir = crate::kernel32::test_tmpdir::fresh_dir("winapi-xproc-gui");
        std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
        for (i, &b) in b"prog.exe child\0".iter().enumerate() {
            ctx.memory.write::<u8>(CMDLINE + i as u32, b);
        }
        assert!(crate::kernel32::CreateProcessA(
            ctx, 0, CMDLINE, 0, 0, false, 0, 0, 0, 0, PI
        ));
        (ctx.memory.read::<u32>(PI), ctx.memory.read::<u32>(PI + 8))
    }

    /// The next message GetMessageA takes in [min, max]: (hwnd, message, wParam, lParam).
    pub fn get(ctx: &mut Context, min: u32, max: u32) -> [u32; 4] {
        assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), min, max), 1);
        let m: [u32; 4] = ctx.memory.read(MSGP);
        m
    }
}

/// The child side of the user32 tests (a no-op run on its own): one window, whose procedure
/// answers 0x401 with msg + wParam + lParam; on 0x402 sends 0x600 to the parent's window and
/// answers its result + 1; posts 0x501 back for a posted 0x500, sends 0x601 for a posted 0x502,
/// posts 0x504 back for 0x503 (SendNotifyMessage); on 0x404 sends 0x602 to the parent's window
/// until it answers nonzero (5 s at most) and answers that; and a GetMessageA/DispatchMessageA
/// loop.
#[test]
fn gui_child() {
    if std::env::var_os("THESEUS_XPROC_TEST_CHILD").as_deref() != Some("gui".as_ref()) {
        return;
    }
    use crate::user32::*;
    // In case the parent is gone; as long as the parent's own watchdog (with_gui_child), so a
    // child slow to start on a loaded machine still outlives the parent's waits (issue 2569).
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(180));
        std::process::exit(3);
    });
    let mut ctx = gui::context();
    super::xproc::serve_parent(&mut ctx);
    let parents = HWND::from_raw(gui::PARENTS);
    gui::wndproc(move |ctx, [_, m, w, l]| match m {
        0x401 => Some(m + w + l),
        0x402 => Some(SendMessageA(ctx, parents, 0x600, w, l).wrapping_add(1)),
        0x500 | 0x503 => {
            assert!(PostMessageA(ctx, parents, m + 1, w, l));
            Some(0)
        }
        0x502 => {
            SendMessageA(ctx, parents, 0x601, w, l);
            Some(0)
        }
        0x404 => {
            // Asks the parent's window (0x602) every 20 ms, for up to 5 s, until it answers.
            let mut r = 0;
            for _ in 0..250 {
                r = SendMessageA(ctx, parents, 0x602, 0, 0);
                if r != 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Some(r)
        }
        _ => None,
    });
    let me = gui::window(&mut ctx);
    assert_eq!(me, super::xproc::hwnd_floor() + 4);
    while GetMessageA(&mut ctx, Ptr::new(gui::MSGP), HWND::null(), 0, 0) > 0 {
        DispatchMessageA(&mut ctx, Ptr::new(gui::MSGP));
    }
    std::process::exit(3);
}

fn gui_child_spawner(_exe: Option<&std::path::Path>) -> Option<std::process::Command> {
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args([
        "--exact",
        "kernel32::tests_xproc::gui_child",
        "--test-threads=1",
        "--nocapture",
    ])
    .env("THESEUS_XPROC_TEST_CHILD", "gui");
    Some(cmd)
}

/// Runs `f(ctx, child's window)` in a process of its own with a window of its own (the
/// parent's, gui::PARENTS) whose procedure is `proc`, and a gui_child, once the child's window
/// answers; bounded (a deadlock fails the test instead of hanging). The bounds are hang guards
/// only, each 60 s or more: a loaded machine may be slow to start the child (issue 2569).
#[cfg(unix)]
fn with_gui_child(
    test: &str,
    proc: impl Fn(&mut runtime::Context, [u32; 4]) -> Option<u32> + 'static,
    f: impl FnOnce(&mut runtime::Context, u32),
) {
    use crate::user32::*;
    in_own_process(test, || {
        // Past the two 60 s waits below together, so each fails with its own message first.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(180));
            eprintln!("deadlocked");
            std::process::exit(3);
        });
        let mut ctx = gui::context();
        let ctx = &mut ctx;
        gui::wndproc(proc);
        assert_eq!(gui::window(ctx), gui::PARENTS);
        set_spawner(gui_child_spawner);
        let (hp, pid) = gui::create_child(ctx);
        let theirs = super::xproc::hwnd_floor_of(pid) + 4;
        let child = HWND::from_raw(theirs);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while SendMessageA(ctx, child, 0x401, 2, 3) != 0x406 {
            assert!(
                std::time::Instant::now() < end,
                "the child's window never came"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        f(ctx, theirs);
        assert!(TerminateProcess(ctx, hp, 0));
        assert_eq!(
            WaitForSingleObject(ctx, crate::HANDLE::from_raw(hp), 60_000),
            0
        );
    });
}

/// The first child's id is above this process's (0x100) even when nothing asked for this
/// process's id first (child.rs: current_process_id() before NEXT_ID): else it is 0 and its
/// windows' numbers are this process's.
#[cfg(unix)]
#[test]
fn first_child_id_without_own_id_asked() {
    in_own_process(
        concat!(module_path!(), "::first_child_id_without_own_id_asked"),
        || {
            let mut ctx = gui::context();
            set_spawner(serving_child_spawner);
            let (hp, pid) = gui::create_child(&mut ctx);
            assert_eq!(pid, 0x200);
            assert_ne!(pid, GetCurrentProcessId(&mut ctx));
            assert!(TerminateProcess(&mut ctx, hp, 0));
        },
    );
}

/// PostMessageA / SendMessageA to the child's window: the send returns its window procedure's
/// result (with_gui_child's 0x401), the post reaches its loop, whose post back reaches this
/// process's GetMessageA for our window.
#[cfg(unix)]
#[test]
fn post_and_send_to_another_process_window() {
    use crate::user32::*;
    with_gui_child(
        concat!(module_path!(), "::post_and_send_to_another_process_window"),
        |_, _| None,
        |ctx, theirs| {
            let child = HWND::from_raw(theirs);
            assert_eq!(SendMessageA(ctx, child, 0x401, 0x10, 0x20), 0x431);
            assert!(PostMessageA(ctx, child, 0x500, 7, 8));
            assert_eq!(gui::get(ctx, 0x501, 0x501), [gui::PARENTS, 0x501, 7, 8]);
        },
    );
}

/// SendMessage between two processes both ways at once: the child's window procedure sends to
/// ours while our SendMessageA waits for it; ours runs meanwhile (Windows: a thread waiting in
/// SendMessage processes the messages sent to it; Wine wait_message_reply), so neither waits
/// for good.
#[cfg(unix)]
#[test]
fn send_to_a_process_that_sends_back() {
    use crate::user32::*;
    with_gui_child(
        concat!(module_path!(), "::send_to_a_process_that_sends_back"),
        |_, [_, m, w, _]| (m == 0x600).then(|| 0x70 + w),
        |ctx, theirs| {
            assert_eq!(SendMessageA(ctx, HWND::from_raw(theirs), 0x402, 5, 0), 0x76);
        },
    );
}

/// A post to a number in the child's range with no window there (never made, or destroyed:
/// DefWindowProc's WM_CLOSE) is FALSE with ERROR_INVALID_WINDOW_HANDLE, as Windows' to any
/// window that doesn't exist; so is one no process owns.
#[cfg(unix)]
#[test]
fn post_to_another_process_missing_window() {
    use crate::user32::*;
    with_gui_child(
        concat!(module_path!(), "::post_to_another_process_missing_window"),
        |_, _| None,
        |ctx, theirs| {
            for hwnd in [theirs + 4, 0x7000_0000] {
                crate::kernel32::set_last_error(0);
                assert!(!PostMessageA(ctx, HWND::from_raw(hwnd), 0x500, 0, 0));
                assert_eq!(crate::kernel32::last_error(), 1400);
            }
            let child = HWND::from_raw(theirs);
            assert_eq!(SendMessageA(ctx, child, 0x10, 0, 0), 0); // WM_CLOSE
            crate::kernel32::set_last_error(0);
            assert!(!PostMessageA(ctx, child, 0x500, 0, 0));
            assert_eq!(crate::kernel32::last_error(), 1400);
        },
    );
}

/// The waits end for another process's messages: MsgWaitForMultipleObjects returns
/// WAIT_OBJECT_0 + 0 (the queue) for its post (QS_POSTMESSAGE) and for its SendMessage waiting
/// on us (QS_SENDMESSAGE, also in GetQueueStatus), which PeekMessageA then runs.
#[cfg(unix)]
#[test]
fn waits_end_for_another_process_messages() {
    use crate::user32::*;
    const QS_POSTMESSAGE: u32 = 0x8;
    const QS_SENDMESSAGE: u32 = 0x40;
    let sent = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = sent.clone();
    with_gui_child(
        concat!(module_path!(), "::waits_end_for_another_process_messages"),
        move |_, [_, m, w, _]| {
            (m == 0x601).then(|| {
                seen.set(w);
                0
            })
        },
        |ctx, theirs| {
            let child = HWND::from_raw(theirs);
            assert!(PostMessageA(ctx, child, 0x500, 1, 0));
            assert_eq!(
                MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, 10_000, QS_POSTMESSAGE),
                0
            );
            assert_ne!(GetQueueStatus(ctx, QS_POSTMESSAGE) >> 16, 0);
            assert_eq!(gui::get(ctx, 0x501, 0x501)[1], 0x501);

            assert!(PostMessageA(ctx, child, 0x502, 9, 0));
            assert_eq!(
                MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, 10_000, QS_SENDMESSAGE),
                0
            );
            assert_eq!(
                GetQueueStatus(ctx, QS_SENDMESSAGE),
                QS_SENDMESSAGE << 16 | QS_SENDMESSAGE
            );
            assert!(!PeekMessageA(
                ctx,
                Ptr::new(gui::MSGP),
                HWND::null(),
                0x601,
                0x601,
                1
            ));
            assert_eq!(sent.get(), 9);
        },
    );
}

/// SendNotifyMessageA to the child's window: TRUE at once, and the child runs it (its
/// procedure posts 0x504 back); to a number with no window: FALSE, ERROR_INVALID_WINDOW_HANDLE.
#[cfg(unix)]
#[test]
fn send_notify_to_another_process_window() {
    use crate::user32::*;
    with_gui_child(
        concat!(module_path!(), "::send_notify_to_another_process_window"),
        |_, _| None,
        |ctx, theirs| {
            assert!(SendNotifyMessageA(ctx, HWND::from_raw(theirs), 0x503, 4, 0));
            assert_eq!(gui::get(ctx, 0x504, 0x504), [gui::PARENTS, 0x504, 4, 0]);
            crate::kernel32::set_last_error(0);
            assert!(!SendNotifyMessageA(
                ctx,
                HWND::from_raw(theirs + 4),
                0x503,
                4,
                0
            ));
            assert_eq!(crate::kernel32::last_error(), 1400);
        },
    );
}

/// IsWindow and GetWindowThreadProcessId don't see another process's windows (FALSE / 0, where
/// Windows sees every window): logged as faked (differs), so a program that asks is noticed.
#[cfg(unix)]
#[test]
fn other_window_functions_log_another_process_window() {
    use crate::user32::*;
    with_gui_child(
        concat!(
            module_path!(),
            "::other_window_functions_log_another_process_window"
        ),
        |_, _| None,
        |ctx, theirs| {
            let child = HWND::from_raw(theirs);
            assert!(!IsWindow(ctx, child));
            assert_eq!(GetWindowThreadProcessId(ctx, child, 0), 0);
            let log = crate::faked::snapshot();
            for what in ["IsWindow: another", "GetWindowThreadProcessId: another"] {
                assert!(
                    log.iter()
                        .any(|(_, area, w, n)| *area == "user32" && w.starts_with(what) && *n > 0),
                    "no faked line {what}"
                );
            }
        },
    );
}

/// SendNotifyMessageA to this process's own window runs its procedure before returning TRUE
/// (Wine process_message: the current thread's window, at once), with no "another thread"
/// line; HWND_BROADCAST reaches every top-level window; a number no process has is FALSE with
/// ERROR_INVALID_WINDOW_HANDLE.
#[test]
fn send_notify_to_own_window() {
    use crate::user32::*;
    in_own_process(
        concat!(module_path!(), "::send_notify_to_own_window"),
        || {
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let log = seen.clone();
            gui::wndproc(move |_, [h, m, w, _]| {
                (m >= 0x450).then(|| {
                    log.borrow_mut().push([h, m, w]);
                    0
                })
            });
            let mut ctx = gui::context();
            let ctx = &mut ctx;
            let mine = gui::window(ctx);
            assert!(SendNotifyMessageA(ctx, HWND::from_raw(mine), 0x450, 3, 0));
            assert_eq!(*seen.borrow(), vec![[mine, 0x450, 3]]);
            // Broadcasts (HWND_BROADCAST, HWND_TOPMOST): TRUE, and only a message below WM_USER or
            // a registered one arrives (Wine user32/tests/msg.c 18992 test_broadcast:
            // msg_expected = msg < WM_USER || msg >= 0xc000).
            for (to, m) in [
                (0xffff, 0x451),
                (0xffff_ffff, 0x452),
                (0xffff, 0xc123),
                (0xffff_ffff, 0xc124),
            ] {
                assert!(SendNotifyMessageA(ctx, HWND::from_raw(to), m, 4, 0));
            }
            assert_eq!(
                seen.borrow().get(1..).map(|s| s.to_vec()),
                Some(vec![[mine, 0xc123, 4], [mine, 0xc124, 4]])
            );
            crate::kernel32::set_last_error(0);
            assert!(!SendNotifyMessageA(
                ctx,
                HWND::from_raw(0x7000_0000),
                0x452,
                0,
                0
            ));
            assert_eq!(crate::kernel32::last_error(), 1400);
            assert!(
                !crate::faked::snapshot()
                    .iter()
                    .any(|(_, _, w, _)| w
                        .starts_with("SendNotifyMessage: a window of another thread")),
                "a same-thread call logged as another thread's"
            );
        },
    );
}

/// This (main) thread as user32's threaded tests make it, so a guest thread 2 counts as alive
/// (kernel32 thread_alive) and sends to its windows are queued for it (sent.rs).
#[cfg(unix)]
fn as_threaded_main(ctx: &mut runtime::Context) {
    crate::gil::first_thread();
    ctx.thread_id = 1;
    let mut k = crate::kernel32::lock();
    k.next_thread_id = k.next_thread_id.max(4);
}

/// A guest thread `tid` of this process running `body` (with a context of its own, and this
/// file's gui window procedure on its host thread); `done` is set when it returns.
#[cfg(unix)]
fn spawn_guest(
    tid: u32,
    done: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    body: impl FnOnce(&mut runtime::Context) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    let done = done.clone();
    std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            ctx.thread_id = tid;
            body(&mut ctx);
            done.store(true, std::sync::atomic::Ordering::SeqCst);
        })
    })
}

/// A cycle through another process and another thread (review round 1 of issue 2213, finding
/// 6): the main thread's SendMessageA to a worker's window waits while the worker's procedure
/// sends to the child's window, whose procedure sends back to the main thread's window. The
/// main thread's wait runs that send from the other process (Wine: wait_message_reply's
/// process_sent_messages takes every sent message, from any thread or process), so the chain
/// ends: the child's 0x600 answer 0x75 (0x70 + 5), + 1 from the child's 0x402.
#[cfg(unix)]
#[test]
fn a_cross_thread_send_wait_runs_another_process_sends() {
    use crate::user32::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    };
    with_gui_child(
        concat!(
            module_path!(),
            "::a_cross_thread_send_wait_runs_another_process_sends"
        ),
        |_, [_, m, w, _]| (m == 0x600).then(|| 0x70 + w),
        |ctx, theirs| {
            as_threaded_main(ctx);
            let (stop, hwnd) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU32::new(0)),
            );
            let done = Arc::new(AtomicBool::new(false));
            let (s, h) = (stop.clone(), hwnd.clone());
            let t = spawn_guest(2, &done, move |ctx| {
                gui::wndproc(move |ctx, [_, m, w, _]| {
                    (m == 0x700).then(|| SendMessageA(ctx, HWND::from_raw(theirs), 0x402, w, 0))
                });
                h.store(gui::window(ctx), Ordering::SeqCst);
                while !s.load(Ordering::SeqCst) {
                    PeekMessageA(ctx, Ptr::new(gui::MSGP), HWND::null(), 0, 0, 1);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            while hwnd.load(Ordering::SeqCst) == 0 {
                crate::kernel32::Sleep(ctx, 5);
            }
            let worker = HWND::from_raw(hwnd.load(Ordering::SeqCst));
            assert_eq!(SendMessageA(ctx, worker, 0x700, 5, 0), 0x76);
            stop.store(true, Ordering::SeqCst);
            crate::gil::blocking(|| t.join().unwrap());
            assert!(done.load(Ordering::SeqCst));
        },
    );
}

/// The other way round (finding 6): while the main thread's SendMessageA waits for the child's
/// window, a worker's SendMessageA to the main thread's window runs (Wine: wait_message_reply's
/// process_sent_messages). The child's 0x404 asks our window (0x602) until the worker's 0x701
/// has run here: without it, it answers 0 after 5 s.
#[cfg(unix)]
#[test]
fn another_process_send_wait_runs_this_process_sends() {
    use crate::user32::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    };
    let ran = Arc::new(AtomicU32::new(0));
    let seen = ran.clone();
    with_gui_child(
        concat!(
            module_path!(),
            "::another_process_send_wait_runs_this_process_sends"
        ),
        move |ctx, [_, m, w, _]| match m {
            0x701 => {
                assert_eq!(ctx.thread_id, 1); // the main thread
                seen.store(w, Ordering::SeqCst);
                Some(0x33)
            }
            0x602 => Some(seen.load(Ordering::SeqCst)),
            _ => None,
        },
        |ctx, theirs| {
            as_threaded_main(ctx);
            let mine = gui::PARENTS;
            let done = Arc::new(AtomicBool::new(false));
            let got = Arc::new(AtomicU32::new(0));
            let g = got.clone();
            let t = spawn_guest(2, &done, move |ctx| {
                g.store(
                    SendMessageA(ctx, HWND::from_raw(mine), 0x701, 9, 0),
                    Ordering::SeqCst,
                );
            });
            assert_eq!(SendMessageA(ctx, HWND::from_raw(theirs), 0x404, 0, 0), 9);
            crate::gil::blocking(|| t.join().unwrap());
            assert_eq!(ran.load(Ordering::SeqCst), 9);
            assert_eq!(got.load(Ordering::SeqCst), 0x33);
        },
    );
}
