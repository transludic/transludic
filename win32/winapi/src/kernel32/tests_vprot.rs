//! VirtualAlloc, VirtualProtect and VirtualQuery protections (vprot.rs). Expected values: Wine 12
//! dlls/kernel32/tests/virtual.c (test_VirtualAlloc_protection, test_VirtualProtect 3546-3556).
//! A topic module of its own, so new tests don't append to the shared test files.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const INFO: u32 = 0x3000;
const OLD: u32 = 0x3100;

/// VirtualQuery's 32-bit MEMORY_BASIC_INFORMATION at INFO: BaseAddress, AllocationBase,
/// AllocationProtect, RegionSize, State, Protect, Type.
fn query(ctx: &mut runtime::Context, addr: u32) -> [u32; 7] {
    assert_eq!(VirtualQuery(ctx, addr, INFO, 28), 28);
    std::array::from_fn(|i| ctx.memory.read::<u32>(INFO + 4 * i as u32))
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/virtual.c
// test_VirtualAlloc_protection 3743-3775)
/// Each protection VirtualAlloc(MEM_COMMIT) accepts reads back from VirtualQuery as the page's
/// and the allocation's protection, one page, committed and private; a commit again at the base
/// succeeds; the others fail with ERROR_INVALID_PARAMETER.
#[test]
fn virtual_alloc_protections_read_back() {
    in_own_process(
        concat!(module_path!(), "::virtual_alloc_protections_read_back"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            for prot in (0..=0xf).chain((0x10..=0xf0).step_by(0x10)) {
                set_last_error(0xdeadbeef);
                let base = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x1000, prot);
                if matches!(prot, 0x01 | 0x02 | 0x04 | 0x10 | 0x20 | 0x40) {
                    assert_ne!(base, 0, "{prot:#x}");
                    let q = query(&mut ctx, base);
                    assert_eq!(
                        q,
                        [base, base, prot, 0x1000, 0x1000, prot, 0x2_0000],
                        "{prot:#x}"
                    );
                    assert_eq!(
                        VirtualAlloc(&mut ctx, Ptr::new(base), 0x1000, 0x1000, prot),
                        base
                    );
                    assert!(VirtualFree(&mut ctx, Ptr::new(base), 0, 0x8000));
                } else {
                    assert_eq!(base, 0, "{prot:#x}");
                    assert_eq!(last_error(), 87, "{prot:#x}");
                }
            }
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/virtual.c test_VirtualProtect
// 3546-3556 and its prot_set/prot_get table)
/// VirtualProtect with no place for the old protection fails with ERROR_NOACCESS; on a
/// PAGE_NOACCESS page it returns PAGE_NOACCESS as the old one; a new one is read back and
/// returned by the next call; write-copy and mixed protections fail with
/// ERROR_INVALID_PARAMETER. Reserved pages: MEM_RESERVE, and protecting one fails with
/// ERROR_INVALID_ADDRESS until it is committed; MEM_DECOMMIT makes it reserved again.
#[test]
fn virtual_protect_records_protections() {
    in_own_process(
        concat!(module_path!(), "::virtual_protect_records_protections"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            let base = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 0x01);
            assert_ne!(base, 0);
            set_last_error(0xdeadbeef);
            assert!(!VirtualProtect(&mut ctx, base, 0x1000, 0x02, 0));
            assert_eq!(last_error(), 998);
            assert!(VirtualProtect(&mut ctx, base, 0x1000, 0x01, OLD));
            assert_eq!(ctx.memory.read::<u32>(OLD), 0x01);
            for prot in [0x02, 0x04, 0x10, 0x20, 0x40] {
                assert!(VirtualProtect(&mut ctx, base, 0x1000, prot, OLD));
                assert_eq!(ctx.memory.read::<u32>(OLD), 0x01);
                let q = query(&mut ctx, base);
                assert_eq!(q, [base, base, 0x01, 0x1000, 0x1000, prot, 0x2_0000]);
                assert!(VirtualProtect(&mut ctx, base, 0x1000, 0x01, OLD));
                assert_eq!(ctx.memory.read::<u32>(OLD), prot);
            }
            for prot in [0, 0x03, 0x08, 0x0c, 0x30, 0x80, 0xc0] {
                set_last_error(0xdeadbeef);
                assert!(
                    !VirtualProtect(&mut ctx, base, 0x1000, prot, OLD),
                    "{prot:#x}"
                );
                assert_eq!(last_error(), 87, "{prot:#x}");
            }

            let r = VirtualAlloc(&mut ctx, Ptr::new(0), 0x3000, 0x2000, 0x04);
            assert_ne!(r, 0);
            assert_eq!(
                query(&mut ctx, r + 0x1000),
                [r + 0x1000, r, 0x04, 0x2000, 0x2000, 0, 0x2_0000]
            );
            set_last_error(0xdeadbeef);
            assert!(!VirtualProtect(&mut ctx, r, 0x1000, 0x02, OLD));
            assert_eq!(last_error(), 487);
            assert_eq!(
                VirtualAlloc(&mut ctx, Ptr::new(r + 0x1000), 0x1000, 0x1000, 0x02),
                r + 0x1000
            );
            assert_eq!(
                query(&mut ctx, r),
                [r, r, 0x04, 0x1000, 0x2000, 0, 0x2_0000]
            );
            assert_eq!(query(&mut ctx, r + 0x1000)[3..6], [0x1000, 0x1000, 0x02]);
            assert!(VirtualProtect(&mut ctx, r + 0x1000, 0x1000, 0x04, OLD));
            assert_eq!(ctx.memory.read::<u32>(OLD), 0x02);
            assert!(VirtualFree(&mut ctx, Ptr::new(r + 0x1000), 0x1000, 0x4000));
            assert_eq!(query(&mut ctx, r + 0x1000)[4], 0x2000);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/memory.c VirtualProtectEx
// 568-569: Win9x accepts a NULL old protection; dlls/ntdll/unix/virtual.c get_vprot_flags
// checks only the low byte)
/// Under a Win9x version (THESEUS_WINVER=win98) VirtualProtect with a NULL lpflOldProtect
/// succeeds and changes the protection; bits above the low byte (PAGE_TARGETS_INVALID) are
/// accepted by VirtualAlloc and VirtualProtect.
#[test]
fn virtual_protect_win9x_null_old_and_high_bits() {
    in_own_process(
        concat!(
            module_path!(),
            "::virtual_protect_win9x_null_old_and_high_bits"
        ),
        || {
            // Safety: this test runs alone in its own process; nothing else reads the
            // environment concurrently.
            unsafe { std::env::set_var("THESEUS_WINVER", "win98") };
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            assert_ne!(GetVersion(&mut ctx) & 0x8000_0000, 0);
            let base = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 0x4000_0004);
            assert_ne!(base, 0);
            assert!(VirtualProtect(&mut ctx, base, 0x1000, 0x02, 0));
            assert_eq!(query(&mut ctx, base)[5], 0x02);
            assert!(VirtualProtect(&mut ctx, base, 0x1000, 0x4000_0004, OLD));
            assert_eq!(ctx.memory.read::<u32>(OLD), 0x02);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/ntdll/unix/virtual.c NtFreeVirtualMemory
// and NtAllocateVirtualMemory; status to Win32 error: dlls/ntdll/error.h)
/// VirtualFree: a free type other than MEM_DECOMMIT or MEM_RELEASE (0, both, other bits) is
/// ERROR_INVALID_PARAMETER and leaves the pages committed; MEM_DECOMMIT of size 0 away from
/// the base is ERROR_INVALID_ADDRESS (STATUS_FREE_VM_NOT_AT_BASE) and changes nothing.
/// VirtualAlloc(MEM_COMMIT) running past its reservation fails with ERROR_INVALID_ADDRESS and
/// commits nothing.
#[test]
fn virtual_free_types_and_commit_past_reservation() {
    in_own_process(
        concat!(
            module_path!(),
            "::virtual_free_types_and_commit_past_reservation"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            let base = VirtualAlloc(&mut ctx, Ptr::new(0), 0x2000, 0x3000, 0x04);
            assert_ne!(base, 0);
            for ty in [0, 0xc000, 0x4001, 0x1000] {
                set_last_error(0xdeadbeef);
                assert!(
                    !VirtualFree(&mut ctx, Ptr::new(base), 0x1000, ty),
                    "{ty:#x}"
                );
                assert_eq!(last_error(), 87, "{ty:#x}");
                assert_eq!(query(&mut ctx, base)[4], 0x1000, "{ty:#x}");
            }
            set_last_error(0xdeadbeef);
            assert!(!VirtualFree(&mut ctx, Ptr::new(base + 0x1000), 0, 0x4000));
            assert_eq!(last_error(), 487);
            assert_eq!(query(&mut ctx, base + 0x1000)[4], 0x1000);

            let r = VirtualAlloc(&mut ctx, Ptr::new(0), 0x2000, 0x2000, 0x04);
            assert_ne!(r, 0);
            set_last_error(0xdeadbeef);
            assert_eq!(
                VirtualAlloc(&mut ctx, Ptr::new(r + 0x1000), 0x2000, 0x1000, 0x04),
                0
            );
            assert_eq!(last_error(), 487);
            assert_eq!(query(&mut ctx, r + 0x1000)[4], 0x2000);
        },
    );
}

// Wine: dlls/kernel32/tests/virtual.c 4371-4378 (VirtualAlloc(MEM_COMMIT) inside a mapped view
// with each protection), ntdll/unix/virtual.c set_protection
/// A commit inside a mapped view may ask for write-copy; a new private allocation may not
/// (ERROR_INVALID_PARAMETER).
#[test]
fn virtual_alloc_write_copy_in_mapped_view() {
    in_own_process(
        concat!(module_path!(), "::virtual_alloc_write_copy_in_mapped_view"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let paging = crate::HANDLE::invalid(); // INVALID_HANDLE_VALUE
            let m = CreateFileMappingA(&mut ctx, paging, 0, 0x04, 0, 0x1000, 0); // PAGE_READWRITE
            assert!(!m.is_null());
            let view = MapViewOfFile(&mut ctx, m, 1, 0, 0, 0); // FILE_MAP_COPY
            assert_ne!(view, 0, "error {}", last_error());
            set_last_error(0xdeadbeef);
            let p = VirtualAlloc(&mut ctx, Ptr::new(view), 0x1000, 0x1000, 0x08);
            assert_eq!(p, view, "error {}", last_error());
            set_last_error(0xdeadbeef);
            assert_eq!(VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 0x08), 0);
            assert_eq!(last_error(), 87);
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
        },
    );
}
