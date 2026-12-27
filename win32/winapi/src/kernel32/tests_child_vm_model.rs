//! The model of a CREATE_SUSPENDED child's allocations before it runs (child_vm.rs Ledger,
//! apply), and what reads it (child.rs suspended_read, suspended_query), path by path.
//! Expected values: Wine 12 dlls/ntdll/tests/virtual.c test_NtAllocateVirtualMemory (162-181: the
//! zero_bits loop; 247-285: the NtFreeVirtualMemory rows), dlls/kernel32/tests/virtual.c
//! test_VirtualAlloc (364-485: reserve, commit, MEM_RESET, decommit, query) and
//! test_ReadProcessMemory (4650-4686: a read through a no-access page), run on the model instead
//! of this process. Where no test row exists the status is the implementation's: Wine
//! dlls/ntdll/unix/virtual.c allocate_virtual_memory (5018-5021: a fixed reservation rounded
//! down to 64 KiB, the size to the page past addr+size; 5090-5098: find_view or
//! STATUS_NOT_MAPPED_VIEW, a file view STATUS_ALREADY_COMMITTED), map_view at a taken address
//! (STATUS_CONFLICTING_ADDRESSES), NtFreeVirtualMemory (5391-5393: FREE_VM_NOT_AT_BASE,
//! UNABLE_TO_FREE_VM).

use super::child_vm::{Busy, Ledger};
use super::*;
use crate::test_util::in_own_process;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_RESET: u32 = 0x8_0000;
const MEM_TOP_DOWN: u32 = 0x10_0000;
const MEM_FREE: u32 = 0x1_0000;
const MEM_PRIVATE: u32 = 0x2_0000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const STATUS_SUCCESS: u32 = 0;
const STATUS_NO_MEMORY: u32 = 0xc000_0017;
const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
const STATUS_NOT_MAPPED_VIEW: u32 = 0xc000_0019;
const STATUS_UNABLE_TO_FREE_VM: u32 = 0xc000_001a;
const STATUS_ALREADY_COMMITTED: u32 = 0xc000_0021;
const STATUS_FREE_VM_NOT_AT_BASE: u32 = 0xc000_009f;
const STATUS_PROCESS_IS_TERMINATING: u32 = 0xc000_010a;
const ERROR_PARTIAL_COPY: u32 = 299;
const ERROR_INVALID_ADDRESS: u32 = 487;

const PEB: (u32, u32) = (0x7ffd_f000, 0x7ffe_0000);
const IMAGE: (u32, u32) = (0x0040_0000, 0x0041_0000);

fn busy() -> Busy {
    Busy {
        peb: Some(PEB),
        image: Some(IMAGE),
    }
}

/// VirtualQuery's fields of the model at `addr`: (base, alloc base, alloc protect, size, state,
/// protect, type).
fn q(l: &Ledger, addr: u32) -> [u32; 7] {
    let m = l.query(addr).expect("in an allocation");
    [
        m.base,
        m.alloc_base,
        m.alloc_prot,
        m.size,
        m.state,
        m.protect,
        m.kind,
    ]
}

/// ntdll virtual.c 247-285: the NtFreeVirtualMemory rows, and a query after the partial
/// decommit (the reserved run between two committed ones).
#[test]
fn free_rows() {
    let mut l = Ledger::default();
    let b = &busy();
    let [st, a, n] = l.alloc(
        b,
        0,
        0x10000,
        MEM_RESERVE | MEM_COMMIT,
        PAGE_EXECUTE_READWRITE,
        0,
    );
    assert_eq!((st, n), (STATUS_SUCCESS, 0x10000));
    // 252-257: +0x1fff, 2 bytes: the two pages it touches.
    assert_eq!(
        l.free(false, a + 0x1fff, 2, MEM_DECOMMIT),
        [STATUS_SUCCESS, a + 0x1000, 0x2000]
    );
    let rw = PAGE_EXECUTE_READWRITE;
    assert_eq!(q(&l, a), [a, a, rw, 0x1000, MEM_COMMIT, rw, MEM_PRIVATE]);
    assert_eq!(
        q(&l, a + 0x1000),
        [a + 0x1000, a, rw, 0x2000, MEM_RESERVE, 0, MEM_PRIVATE]
    );
    assert_eq!(
        q(&l, a + 0x3000),
        [a + 0x3000, a, rw, 0xd000, MEM_COMMIT, rw, MEM_PRIVATE]
    );
    // 259-264: 0 bytes not at the base.
    assert_eq!(
        l.free(false, a + 0x1001, 0, MEM_DECOMMIT),
        [STATUS_FREE_VM_NOT_AT_BASE, a + 0x1001, 0]
    );
    // 266-271: 0 bytes in the base's page: all of it, reported as 0 bytes.
    assert_eq!(
        l.free(false, a + 0xffe, 0, MEM_DECOMMIT),
        [STATUS_SUCCESS, a, 0]
    );
    assert_eq!(q(&l, a), [a, a, rw, 0x10000, MEM_RESERVE, 0, MEM_PRIVATE]);
    // 273-278, 280-285.
    assert_eq!(
        l.free(false, a + 0x1001, 0, MEM_RELEASE),
        [STATUS_FREE_VM_NOT_AT_BASE, a + 0x1001, 0]
    );
    // Past the allocation's end (5392-5393).
    assert_eq!(
        l.free(false, a + 0x1000, 0x10000, MEM_DECOMMIT),
        [STATUS_UNABLE_TO_FREE_VM, a + 0x1000, 0x10000]
    );
    assert_eq!(
        l.free(false, a + 0xfff, 0, MEM_RELEASE),
        [STATUS_SUCCESS, a, 0x10000]
    );
    assert!(l.query(a).is_none());
    assert!(l.is_empty());
}

/// A fixed reservation is rounded down to 64 KiB, its size to the page past addr+size; a
/// second one over it is STATUS_CONFLICTING_ADDRESSES, one beside it is made.
#[test]
fn fixed_reservations() {
    let mut l = Ledger::default();
    let b = &busy();
    assert_eq!(
        l.alloc(b, 0x50_1234, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, 0x50_0000, 0x3000]
    );
    assert_eq!(
        l.alloc(b, 0x50_2000, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
        [STATUS_CONFLICTING_ADDRESSES, 0x50_2000, 0x1000]
    );
    assert_eq!(
        l.alloc(b, 0x51_0000, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, 0x51_0000, 0x1000]
    );
    // The image's addresses are taken too.
    assert_eq!(
        l.alloc(b, IMAGE.0, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0)[0],
        STATUS_CONFLICTING_ADDRESSES
    );
}

/// A commit needs one allocation to hold it (STATUS_NOT_MAPPED_VIEW outside one or past its
/// end); in the image (a file view) it is STATUS_ALREADY_COMMITTED; across the image's end
/// STATUS_NOT_MAPPED_VIEW.
#[test]
fn commit_outside_a_reservation() {
    let mut l = Ledger::default();
    let b = &busy();
    let a = 0x50_0000;
    assert_eq!(
        l.alloc(b, a, 0x10000, MEM_RESERVE, PAGE_READWRITE, 0)[0],
        STATUS_SUCCESS
    );
    assert_eq!(
        l.alloc(b, 0x60_0000, 0x1000, MEM_COMMIT, PAGE_READWRITE, 0),
        [STATUS_NOT_MAPPED_VIEW, 0x60_0000, 0x1000]
    );
    assert_eq!(
        l.alloc(b, a + 0xf000, 0x2000, MEM_COMMIT, PAGE_READWRITE, 0),
        [STATUS_NOT_MAPPED_VIEW, a + 0xf000, 0x2000]
    );
    assert_eq!(q(&l, a + 0xf000)[4], MEM_RESERVE);
    assert_eq!(
        l.alloc(b, a + 0xf000, 0x1000, MEM_COMMIT, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, a + 0xf000, 0x1000]
    );
    assert_eq!(
        l.alloc(b, IMAGE.0 + 0x1000, 0x1000, MEM_COMMIT, PAGE_READWRITE, 0),
        [STATUS_ALREADY_COMMITTED, IMAGE.0 + 0x1000, 0x1000]
    );
    assert_eq!(
        l.alloc(b, IMAGE.1 - 0x1000, 0x2000, MEM_COMMIT, PAGE_READWRITE, 0)[0],
        STATUS_NOT_MAPPED_VIEW
    );
}

/// kernel32 virtual.c 364-485 on the model: MEM_RESET of a committed or a reserved page in an
/// allocation succeeds and changes nothing; commits and a decommit split and join the runs; a
/// MEM_RESET past the allocation is STATUS_NOT_MAPPED_VIEW (ERROR_INVALID_ADDRESS).
#[test]
fn virtual_alloc_rows() {
    let mut l = Ledger::default();
    let b = &busy();
    let [st, a, n] = l.alloc(b, 0, 0xfffc, MEM_RESERVE, PAGE_READONLY, 0);
    assert_eq!((st, n), (STATUS_SUCCESS, 0x10000));
    assert_eq!(
        q(&l, a),
        [a, a, PAGE_READONLY, 0x10000, MEM_RESERVE, 0, MEM_PRIVATE]
    );
    assert_eq!(
        l.alloc(b, a, 0x1000, MEM_COMMIT, PAGE_NOACCESS, 0),
        [STATUS_SUCCESS, a, 0x1000]
    );
    assert_eq!(
        q(&l, a),
        [
            a,
            a,
            PAGE_READONLY,
            0x1000,
            MEM_COMMIT,
            PAGE_NOACCESS,
            MEM_PRIVATE
        ]
    );
    // 433-440.
    assert_eq!(
        l.alloc(b, a, 0x1000, MEM_RESET, PAGE_NOACCESS, 0),
        [STATUS_SUCCESS, a, 0x1000]
    );
    assert_eq!(q(&l, a)[3..6], [0x1000, MEM_COMMIT, PAGE_NOACCESS]);
    // 442-448.
    assert_eq!(
        l.alloc(b, a + 0x1000, 0x1000, MEM_RESET, PAGE_NOACCESS, 0),
        [STATUS_SUCCESS, a + 0x1000, 0x1000]
    );
    assert_eq!(q(&l, a + 0x1000)[3..6], [0xf000, MEM_RESERVE, 0]);
    // 450-469.
    assert_eq!(
        l.alloc(b, a + 0x2000, 0x1000, MEM_COMMIT, PAGE_READONLY, 0)[0],
        STATUS_SUCCESS
    );
    assert_eq!(
        l.alloc(b, a + 0x3000, 0x1000, MEM_COMMIT, PAGE_READWRITE, 0)[0],
        STATUS_SUCCESS
    );
    assert_eq!(q(&l, a + 0x1000)[3..6], [0x1000, MEM_RESERVE, 0]);
    assert_eq!(q(&l, a + 0x2000)[3..6], [0x1000, MEM_COMMIT, PAGE_READONLY]);
    assert_eq!(
        q(&l, a + 0x3000)[3..6],
        [0x1000, MEM_COMMIT, PAGE_READWRITE]
    );
    // 471-479.
    assert_eq!(
        l.free(false, a + 0x2000, 0x2000, MEM_DECOMMIT)[0],
        STATUS_SUCCESS
    );
    assert_eq!(q(&l, a + 0x1000)[3..6], [0xf000, MEM_RESERVE, 0]);
    // 481-485.
    let [st, ..] = l.alloc(b, a + 0xf000, 0x2000, MEM_RESET, PAGE_NOACCESS, 0);
    assert_eq!(st, STATUS_NOT_MAPPED_VIEW);
    assert_eq!(super::xproc::status_error(st), ERROR_INVALID_ADDRESS);
    // Outside every view; inside the image (find_view finds it).
    assert_eq!(
        l.alloc(b, 0x60_0000, 0x1000, MEM_RESET, PAGE_NOACCESS, 0)[0],
        STATUS_NOT_MAPPED_VIEW
    );
    assert_eq!(
        l.alloc(b, IMAGE.0, 0x1000, MEM_RESET, PAGE_NOACCESS, 0)[0],
        STATUS_SUCCESS
    );
}

/// ntdll virtual.c 162-181: with zero_bits, an allocation (MEM_TOP_DOWN) is under
/// 1 << (32 - zero_bits) or STATUS_NO_MEMORY; released each time.
#[test]
fn zero_bits_rows() {
    let mut l = Ledger::default();
    let b = &busy();
    let mut made = 0;
    for zero_bits in 2..=20u32 {
        let [st, a, _] = l.alloc(
            b,
            0,
            0x1000,
            MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN,
            PAGE_READWRITE,
            zero_bits,
        );
        assert!(
            st == STATUS_SUCCESS || st == STATUS_NO_MEMORY,
            "{zero_bits}: {st:#x}"
        );
        if st == STATUS_SUCCESS {
            made += 1;
            assert_eq!(a >> (32 - zero_bits), 0, "{zero_bits}: {a:#x}");
            assert_eq!(l.free(false, a, 0, MEM_RELEASE)[0], STATUS_SUCCESS);
        }
    }
    assert!(made > 0);
}

/// The search: bottom-up the lowest 64 KiB boundary from 0x10000 that is free (here past
/// something mapped there); MEM_TOP_DOWN the highest under the end of the guest's user space.
#[test]
fn placement() {
    let mut l = Ledger::default();
    let b = &Busy {
        peb: Some(PEB),
        image: Some((0x1_0000, 0x2_3000)),
    };
    assert_eq!(
        l.alloc(b, 0, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, 0x3_0000, 0x1000]
    );
    assert_eq!(
        l.alloc(b, 0, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, 0x4_0000, 0x1000]
    );
    let end = 0x7fff_0000u32.min(u32::try_from(runtime::guest_size()).unwrap_or(u32::MAX));
    let top = (end - 0x1000) & !0xffff;
    assert_eq!(
        l.alloc(b, 0, 0x1000, MEM_RESERVE | MEM_TOP_DOWN, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, top, 0x1000]
    );
    assert_eq!(
        l.alloc(b, 0, 0x1000, MEM_RESERVE | MEM_TOP_DOWN, PAGE_READWRITE, 0),
        [STATUS_SUCCESS, top - 0x10000, 0x1000]
    );
}

/// Past this build's guest memory an address can't be made in the child: refused (logged).
#[test]
fn clamped_to_the_guest() {
    let end = u64::try_from(runtime::guest_size()).unwrap_or(u64::MAX);
    if end >= 0x7fff_0000 {
        return; // a 2 GB+ guest holds all of user space
    }
    let mut l = Ledger::default();
    let at = u32::try_from(end).unwrap_or(0);
    assert_eq!(
        l.alloc(&busy(), at, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0)[0],
        STATUS_CONFLICTING_ADDRESSES
    );
    assert!(l.is_empty());
}

/// The hand-over: each reservation, then each run of committed pages with one protection.
#[test]
fn handover_runs() {
    let mut l = Ledger::default();
    let b = &busy();
    let a = 0x50_0000;
    assert_eq!(
        l.alloc(b, a, 0x10000, MEM_RESERVE, PAGE_READWRITE, 0)[0],
        STATUS_SUCCESS
    );
    for (at, n, prot) in [
        (a, 0x2000, PAGE_READWRITE),
        (a + 0x3000, 0x1000, PAGE_READONLY),
        (a + 0x4000, 0x1000, PAGE_READWRITE),
        (a + 0xf000, 0x1000, PAGE_READWRITE),
    ] {
        assert_eq!(l.alloc(b, at, n, MEM_COMMIT, prot, 0)[0], STATUS_SUCCESS);
    }
    assert_eq!(
        l.alloc(
            b,
            0x60_0000,
            0x1000,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_NOACCESS,
            0
        )[0],
        STATUS_SUCCESS
    );
    assert_eq!(
        l.handover().as_deref(),
        Some(
            "500000,10000,2000,4;500000,2000,1000,4;503000,1000,1000,2;504000,1000,1000,4;\
             50f000,1000,1000,4;600000,1000,2000,1;600000,1000,1000,1;"
        )
    );
}

/// ReadProcessMemory of the model: committed readable pages are zeros; a reserved page or a
/// no-access one isn't read (kernel32 virtual.c 4668-4677: a read through one fails whole).
#[test]
fn readable_pages() {
    let mut l = Ledger::default();
    let b = &busy();
    let a = 0x50_0000;
    l.alloc(b, a, 0x10000, MEM_RESERVE, PAGE_READWRITE, 0);
    l.alloc(b, a, 0x2000, MEM_COMMIT, PAGE_READWRITE, 0);
    l.alloc(b, a + 0x2000, 0x1000, MEM_COMMIT, PAGE_NOACCESS, 0);
    assert_eq!(
        l.readable(u64::from(a) + 0x10),
        Some(Ok(u64::from(a) + 0x2000))
    );
    assert_eq!(l.readable(u64::from(a) + 0x2000), Some(Err(())));
    assert_eq!(l.readable(u64::from(a) + 0x3000), Some(Err(())));
    assert_eq!(l.readable(0x60_0000), None);
}

fn process_context() -> runtime::Context {
    let mut ctx = crate::test_util::context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    ctx.memory.null_page = false;
    init_state(0x40_0000, 0..0);
    ctx
}

/// The child's side of the hand-over: a malformed entry is skipped, a reservation that can't
/// be made (taken here) has its commit runs skipped too, the rest are made.
#[test]
fn apply_handover_entries() {
    in_own_process(concat!(module_path!(), "::apply_handover_entries"), || {
        let mut ctx = process_context();
        let a = VirtualAllocEx(
            &mut ctx,
            0xffff_ffff,
            0,
            0x10000,
            MEM_RESERVE,
            PAGE_READWRITE,
        );
        assert_ne!(a, 0);
        // Taken here: the reservation fails, and its commit run (read-only) must not land in
        // the reservation that holds the address.
        let taken = format!("{a:x},10000,2000,4;{a:x},1000,1000,2;");
        assert_eq!(super::child_vm::apply(&mut ctx, &taken), 0);
        assert_eq!(super::vprot::query(a).map(|m| m.state), Some(MEM_RESERVE));
        // Malformed, past user space.
        assert_eq!(
            super::child_vm::apply(
                &mut ctx,
                "zz;1,2,3;1,2,3,4,5;7fff0000,10000,2000,4;7fff0000,1000,1000,4;"
            ),
            0
        );
        // Free here: made, with its commit run.
        assert!(VirtualFreeEx(&mut ctx, 0xffff_ffff, a, 0, MEM_RELEASE));
        let ok = format!("{a:x},10000,2000,4;{a:x},1000,1000,2;");
        assert_eq!(super::child_vm::apply(&mut ctx, &ok), 2);
        let m = super::vprot::query(a).expect("made");
        assert_eq!((m.state, m.protect), (MEM_COMMIT, PAGE_READONLY));
    });
}

/// A CREATE_SUSPENDED child of a file with no image: its allocations read as zeros (not this
/// process's bytes at that address), the rest of its memory isn't readable, its PEB page is
/// there for VirtualQueryEx as for an allocation; once ended, the model answers
/// STATUS_PROCESS_IS_TERMINATING (a TerminateProcess between the handle check and it).
#[test]
fn suspended_child_without_image() {
    in_own_process(
        concat!(module_path!(), "::suspended_child_without_image"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-childvm");
            let mut ctx = process_context();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(|_| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", "exit 7"]);
                Some(cmd)
            });
            for (i, &c) in b"prog.exe\0".iter().enumerate() {
                ctx.memory.write::<u8>(0x2000 + i as u32, c);
            }
            assert!(CreateProcessA(
                &mut ctx, 0x2000, 0, 0, 0, false, 0x4, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            // Here: a page of 0x55 at `a`.
            let a = VirtualAllocEx(
                &mut ctx,
                0xffff_ffff,
                0,
                0x3000,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            );
            assert_ne!(a, 0);
            for i in 0..0x3000 {
                ctx.memory.write::<u8>(a + i, 0x55);
            }
            // There: a committed page, then a no-access one, at the same address.
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, a, 0x10000, MEM_RESERVE, PAGE_READWRITE),
                a
            );
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, a, 0x1000, MEM_COMMIT, PAGE_READWRITE),
                a
            );
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, a + 0x1000, 0x1000, MEM_COMMIT, PAGE_NOACCESS),
                a + 0x1000
            );
            // The destination: memory of this process's own.
            let buf = VirtualAllocEx(
                &mut ctx,
                0xffff_ffff,
                0,
                0x3000,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            );
            assert_ne!(buf, 0);
            let got = buf + 0x2800;
            let fill = |ctx: &mut runtime::Context| {
                for i in 0..0x2000 {
                    ctx.memory.write::<u8>(buf + i, 0xaa);
                }
                ctx.memory.write::<u32>(got, 1);
            };
            fill(&mut ctx);
            assert!(ReadProcessMemory(
                &mut ctx,
                hp,
                a,
                buf,
                crate::Uptr(0x1000),
                got
            ));
            assert_eq!(ctx.memory.read::<u32>(got), 0x1000);
            assert!((0..0x1000).all(|i| ctx.memory.read::<u8>(buf + i) == 0));
            // 4668-4672: through the no-access page, nothing.
            fill(&mut ctx);
            assert!(!ReadProcessMemory(
                &mut ctx,
                hp,
                a,
                buf,
                crate::Uptr(0x2000),
                got
            ));
            assert_eq!(ctx.memory.read::<u32>(got), 0);
            assert_eq!(last_error(), ERROR_PARTIAL_COPY);
            // A reserved page; memory that is free there.
            assert!(!ReadProcessMemory(
                &mut ctx,
                hp,
                a + 0x2000,
                buf,
                crate::Uptr(4),
                got
            ));
            assert_eq!(last_error(), ERROR_PARTIAL_COPY);
            assert!(!ReadProcessMemory(
                &mut ctx,
                hp,
                a + 0x10000,
                buf,
                crate::Uptr(4),
                got
            ));
            assert_eq!(last_error(), ERROR_PARTIAL_COPY);

            // The PEB page: taken, and shown so.
            assert_eq!(
                VirtualAllocEx(&mut ctx, hp, PEB.0, 0x1000, MEM_RESERVE, PAGE_READWRITE),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_ADDRESS);
            let mbi = buf + 0x2900;
            assert_eq!(VirtualQueryEx(&mut ctx, hp, PEB.0, mbi, 28), 28);
            assert_eq!(
                std::array::from_fn::<u32, 7, _>(|i| ctx.memory.read::<u32>(mbi + 4 * i as u32)),
                [
                    PEB.0,
                    PEB.0,
                    PAGE_READWRITE,
                    0x1000,
                    MEM_COMMIT,
                    PAGE_READWRITE,
                    MEM_PRIVATE
                ]
            );
            assert_eq!(VirtualQueryEx(&mut ctx, hp, PEB.0 - 0x10000, mbi, 28), 28);
            assert_eq!(
                (
                    ctx.memory.read::<u32>(mbi + 12),
                    ctx.memory.read::<u32>(mbi + 16)
                ),
                (0x10000, MEM_FREE)
            );

            // Ended: the model answers for it, not a channel it never had.
            let state = super::child::child_of(hp, false).expect("a child");
            assert!(TerminateProcess(&mut ctx, hp, 0));
            let mut s = state.lock().unwrap();
            assert_eq!(
                s.suspended_alloc(0, 0x1000, MEM_RESERVE, PAGE_READWRITE, 0),
                Some([STATUS_PROCESS_IS_TERMINATING, 0, 0x1000])
            );
            assert_eq!(
                s.suspended_free(a, 0, MEM_RELEASE),
                Some([STATUS_PROCESS_IS_TERMINATING, a, 0])
            );
            drop(s);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
