//! Virtual memory of a CREATE_SUSPENDED child before its first ResumeThread (child_vm.rs) and
//! after it (xproc.rs). On Windows the suspended child's address space exists already:
//! VirtualAllocEx, VirtualQueryEx and NtAllocateVirtualMemory work in it before it runs.
//! Expected values: Wine 12 dlls/kernel32/tests/virtual.c test_VirtualAllocEx (96-104: a NULL
//! handle; 287-357: reserve, query, commit, query, free, run here against a suspended child
//! instead of a running one; the VirtualProtectEx lines are left out), dlls/ntdll/tests/virtual.c
//! test_NtAllocateVirtualMemory (247-285: the free statuses); a taken address
//! STATUS_CONFLICTING_ADDRESSES / ERROR_INVALID_ADDRESS (Wine dlls/ntdll/unix/virtual.c
//! allocate_virtual_memory, map_view at an address; dlls/ntdll/error.h); an ended process
//! STATUS_PROCESS_IS_TERMINATING (Wine server queue_apc).

use super::*;
use crate::ntdll::{NtAllocateVirtualMemory, NtFreeVirtualMemory};
use crate::test_util::{context, context_with, in_own_process};

const BASE: u32 = 0x3200;
const SIZE: u32 = 0x3204;
const PI: u32 = 0x3000;
const MBI: u32 = 0x3400;
const CREATE_SUSPENDED: u32 = 0x4;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_FREE: u32 = 0x1_0000;
const MEM_PRIVATE: u32 = 0x2_0000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const STATUS_SUCCESS: u32 = 0;
const STATUS_MEMORY_NOT_ALLOCATED: u32 = 0xc000_00a0;
const STATUS_PROCESS_IS_TERMINATING: u32 = 0xc000_010a;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_ADDRESS: u32 = 487;

fn h(v: u32) -> crate::HANDLE {
    crate::HANDLE::from_raw(v)
}

fn process_context() -> runtime::Context {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    ctx.memory.null_page = false;
    init_state(0x40_0000, 0..0);
    ctx
}

/// NtAllocateVirtualMemory(process, &base, 0, &size, ty, prot): (status, base, size).
fn nt_alloc(ctx: &mut runtime::Context, process: u32, base: u32, size: u32, ty: u32) -> [u32; 3] {
    ctx.memory.write::<u32>(BASE, base);
    ctx.memory.write::<u32>(SIZE, size);
    let status = NtAllocateVirtualMemory(ctx, h(process), BASE, 0, SIZE, ty, PAGE_READWRITE);
    [
        status,
        ctx.memory.read::<u32>(BASE),
        ctx.memory.read::<u32>(SIZE),
    ]
}

/// NtFreeVirtualMemory(process, &base, &size, ty): (status, base, size).
fn nt_free(ctx: &mut runtime::Context, process: u32, base: u32, size: u32, ty: u32) -> [u32; 3] {
    ctx.memory.write::<u32>(BASE, base);
    ctx.memory.write::<u32>(SIZE, size);
    let status = NtFreeVirtualMemory(ctx, h(process), BASE, SIZE, ty);
    [
        status,
        ctx.memory.read::<u32>(BASE),
        ctx.memory.read::<u32>(SIZE),
    ]
}

/// VirtualQueryEx: (base, alloc base, alloc protect, size, state, protect, type).
fn query(ctx: &mut runtime::Context, hp: u32, addr: u32) -> [u32; 7] {
    assert_eq!(
        VirtualQueryEx(ctx, hp, addr, MBI, 28),
        28,
        "VirtualQueryEx({addr:#x})"
    );
    std::array::from_fn(|i| ctx.memory.read::<u32>(MBI + 4 * i as u32))
}

/// CreateProcessA("prog.exe", CREATE_SUSPENDED): (process, thread).
fn create_suspended(ctx: &mut runtime::Context) -> (u32, u32) {
    for (i, &b) in b"prog.exe\0".iter().enumerate() {
        ctx.memory.write::<u8>(0x2000 + i as u32, b);
    }
    assert!(CreateProcessA(
        ctx,
        0x2000,
        0,
        0,
        0,
        false,
        CREATE_SUSPENDED,
        0,
        0,
        0,
        PI
    ));
    (ctx.memory.read::<u32>(PI), ctx.memory.read::<u32>(PI + 4))
}

/// The child of `suspended_child_virtual_alloc_ex` (a no-op run on its own): starts as a
/// process does (init_process: the parent's allocations, then its service), then waits for the
/// parent's TerminateProcess.
#[test]
fn vm_child() {
    if std::env::var_os("THESEUS_CHILD_VM_TEST_CHILD").as_deref() != Some("1".as_ref()) {
        return;
    }
    let mut ctx = context_with(0x800_0000);
    init_state(0, 0..0);
    mappings().alloc("test: page 0".into(), 0x1000);
    lock().init_process(&mut ctx);
    std::thread::sleep(std::time::Duration::from_secs(60));
    std::process::exit(3);
}

fn vm_child_spawner(_exe: Option<&std::path::Path>) -> Option<std::process::Command> {
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args([
        "--exact",
        "kernel32::tests_child_vm::vm_child",
        "--test-threads=1",
        "--nocapture",
    ])
    .env("THESEUS_CHILD_VM_TEST_CHILD", "1");
    Some(cmd)
}

/// virtual.c test_VirtualAllocEx against a suspended child (as on Windows, its address space
/// is there before it runs), then an allocation made while suspended is the child's once
/// ResumeThread starts it: freed there over the channel, once.
#[test]
fn suspended_child_virtual_alloc_ex() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_virtual_alloc_ex"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-childvm");
            let mut ctx = process_context();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(vm_child_spawner);

            // 96-104: this process; a NULL handle.
            let a = VirtualAllocEx(
                &mut ctx,
                0xffff_ffff,
                0,
                0x8000,
                MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            );
            assert_ne!(a, 0);
            assert!(!VirtualFreeEx(&mut ctx, 0, a, 0, MEM_RELEASE));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                VirtualAllocEx(&mut ctx, 0, 0, 0x8000, MEM_COMMIT, PAGE_EXECUTE_READWRITE),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(VirtualFreeEx(&mut ctx, 0xffff_ffff, a, 0, MEM_RELEASE));

            let (hp, ht) = create_suspended(&mut ctx);
            // 287-290: 0 bytes.
            set_last_error(0xdead_beef);
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, 0, 0, MEM_RESERVE, PAGE_NOACCESS),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            // 292-304: a reservation, not committed.
            let addr1 = VirtualAllocEx(&mut ctx, hp, 0, 0xfffc, MEM_RESERVE, PAGE_NOACCESS);
            assert_ne!(addr1, 0);
            // Not this process's memory.
            assert!(super::vprot::query(addr1).is_none());
            assert_eq!(
                query(&mut ctx, hp, addr1),
                [
                    addr1,
                    addr1,
                    PAGE_NOACCESS,
                    0x10000,
                    MEM_RESERVE,
                    0,
                    MEM_PRIVATE
                ]
            );
            // 312-325: its first page committed.
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, addr1, 0x1000, MEM_COMMIT, PAGE_NOACCESS),
                addr1
            );
            assert_eq!(
                query(&mut ctx, hp, addr1),
                [
                    addr1,
                    addr1,
                    PAGE_NOACCESS,
                    0x1000,
                    MEM_COMMIT,
                    PAGE_NOACCESS,
                    MEM_PRIVATE
                ]
            );
            // 343-357: the free checks.
            assert!(!VirtualFreeEx(&mut ctx, hp, addr1, 0x10000, 0));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(VirtualFreeEx(&mut ctx, hp, addr1, 0x10000, MEM_DECOMMIT));
            assert_eq!(query(&mut ctx, hp, addr1)[4], MEM_RESERVE);
            assert!(!VirtualFreeEx(&mut ctx, hp, addr1, 1, MEM_RELEASE));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(VirtualFreeEx(&mut ctx, hp, addr1, 0, MEM_RELEASE));
            // Gone (an image-less child with no allocations answers VirtualQueryEx as a running
            // one's, child.rs suspended_query; a second release shows it instead).
            assert!(!VirtualFreeEx(&mut ctx, hp, addr1, 0, MEM_RELEASE));
            assert_eq!(last_error(), ERROR_INVALID_ADDRESS);

            // An allocation left for the child, then its first ResumeThread.
            let b = VirtualAllocEx(
                &mut ctx,
                hp,
                0,
                0x8000,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            );
            assert_ne!(b, 0);
            assert_eq!(
                query(&mut ctx, hp, b),
                [
                    b,
                    b,
                    PAGE_READWRITE,
                    0x8000,
                    MEM_COMMIT,
                    PAGE_READWRITE,
                    MEM_PRIVATE
                ]
            );
            assert_eq!(ResumeThread(&mut ctx, h(ht)), 1);
            // The child has it: freed there (ntdll virtual.c 247-285), once.
            assert_eq!(
                nt_free(&mut ctx, hp, b, 0, MEM_RELEASE),
                [STATUS_SUCCESS, b, 0x8000]
            );
            assert_eq!(
                nt_free(&mut ctx, hp, b, 0, MEM_RELEASE)[0],
                STATUS_MEMORY_NOT_ALLOCATED
            );
            assert!(TerminateProcess(&mut ctx, hp, 0));
            assert_eq!(WaitForSingleObject(&mut ctx, h(hp), 10_000), 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// ntdll's NtAllocateVirtualMemory / NtFreeVirtualMemory of a suspended child answer at once
/// (its host process isn't running to be asked), in its memory, not ours; a child ended
/// without running is STATUS_PROCESS_IS_TERMINATING.
#[test]
fn nt_allocate_in_suspended_child() {
    in_own_process(
        concat!(module_path!(), "::nt_allocate_in_suspended_child"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-childvm");
            let mut ctx = process_context();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            // The child must never run here.
            set_spawner(|_| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", "exit 7"]);
                Some(cmd)
            });
            let (hp, _ht) = create_suspended(&mut ctx);
            let [st, base, n] = nt_alloc(&mut ctx, hp, 0, 0x1000, MEM_RESERVE | MEM_COMMIT);
            assert_eq!((st, n), (STATUS_SUCCESS, 0x1000));
            assert_ne!(base, 0);
            assert!(super::vprot::query(base).is_none());
            assert_eq!(
                nt_free(&mut ctx, hp, base, 0, MEM_RELEASE),
                [STATUS_SUCCESS, base, 0x1000]
            );
            assert_eq!(
                nt_free(&mut ctx, hp, base, 0, MEM_RELEASE)[0],
                STATUS_MEMORY_NOT_ALLOCATED
            );
            assert!(TerminateProcess(&mut ctx, hp, 0));
            assert_eq!(
                nt_alloc(&mut ctx, hp, 0, 0x1000, MEM_RESERVE | MEM_COMMIT)[0],
                STATUS_PROCESS_IS_TERMINATING
            );
            assert_eq!(
                nt_free(&mut ctx, hp, base, 0, MEM_RELEASE)[0],
                STATUS_PROCESS_IS_TERMINATING
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A suspended child's image takes its addresses: a reservation there is
/// ERROR_INVALID_ADDRESS; one below it is free, and the free memory before it ends there.
#[test]
fn suspended_child_image_is_taken() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_image_is_taken"),
        || {
            use super::tests_child_image::{IMAGE_BASE, exe_image};
            let dir = super::test_tmpdir::fresh_dir("winapi-childvm");
            let mut ctx = process_context();
            const R: u32 = 0x4000_0000;
            std::fs::write(dir.join("prog.exe"), exe_image(R)).unwrap();
            set_spawner(|_| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", "exit 7"]);
                Some(cmd)
            });
            let (hp, _ht) = create_suspended(&mut ctx);
            assert_eq!(
                VirtualAllocEx(
                    &mut ctx,
                    hp,
                    IMAGE_BASE,
                    0x1000,
                    MEM_RESERVE,
                    PAGE_READWRITE
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_ADDRESS);
            let below = IMAGE_BASE - 0x10000;
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, below, 0x1000, MEM_RESERVE, PAGE_READWRITE),
                below
            );
            let free = query(&mut ctx, hp, 0x10000);
            assert_eq!(
                (free[0], free[3], free[4]),
                (0x10000, below - 0x10000, MEM_FREE)
            );
            assert_eq!(
                query(&mut ctx, hp, IMAGE_BASE)[0..2],
                [IMAGE_BASE, IMAGE_BASE]
            );
            assert!(TerminateProcess(&mut ctx, hp, 0));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
