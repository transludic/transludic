//! Tests that NtMapViewOfSection honours non-NULL *BaseAddress (maps at the requested address,
//! rejects misaligned addresses with STATUS_MAPPED_ALIGNMENT, and rejects occupied or
//! unplaceable addresses with STATUS_CONFLICTING_ADDRESSES instead of silently mapping elsewhere)
//! (C7).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
const STATUS_MAPPED_ALIGNMENT: u32 = 0xc000_0220;
const STATUS_INVALID_PARAMETER_4: u32 = 0xc000_00f2;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn nt_map_view_of_section_honors_fixed_base_address() {
    in_own_process(
        concat!(
            module_path!(),
            "::nt_map_view_of_section_honors_fixed_base_address"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x80_0000);
            let dir = super::test_tmpdir::fresh_dir("winapi-ntbase");
            init_state(0x40_0000, 0..0);
            {
                let mut m = super::mappings();
                m.set_limit(0x80_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }

            let payload = b"FIXED_BASE_TEST_DATA";
            std::fs::write(dir.join("data.bin"), payload).unwrap();
            put_a(&mut ctx, 0x2000, "data.bin");
            let hf = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                GENERIC_READ,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!hf.is_invalid());
            let hmap = CreateFileMappingA(&mut ctx, hf, 0, PAGE_READONLY, 0, 0, 0);
            assert!(!hmap.is_null());

            let cur = crate::HANDLE::from_raw(0xffff_ffff);
            let base_ptr = 0x2100;
            let size_ptr = 0x2104;

            // 1. Free 64 KiB-aligned requested base must be mapped at that exact address.
            let wanted = 0x20_0000u32;
            ctx.memory.write::<u32>(base_ptr, wanted);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    hmap,
                    cur,
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READONLY,
                ),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(base_ptr), wanted);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, wanted, payload.len()),
                Some(payload.as_slice())
            );

            // 2. Mapping again at the same (now occupied) base must fail with
            // STATUS_CONFLICTING_ADDRESSES and leave *BaseAddress unchanged.
            ctx.memory.write::<u32>(base_ptr, wanted);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    hmap,
                    cur,
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READONLY,
                ),
                STATUS_CONFLICTING_ADDRESSES
            );
            assert_eq!(ctx.memory.read::<u32>(base_ptr), wanted);

            // 3. Unaligned (not 64 KiB aligned without AT_ROUND_TO_PAGE) -> STATUS_MAPPED_ALIGNMENT.
            ctx.memory.write::<u32>(base_ptr, 0x30_1000);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    hmap,
                    cur,
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READONLY,
                ),
                STATUS_MAPPED_ALIGNMENT
            );

            // 4. Base address violating ZeroBits -> STATUS_INVALID_PARAMETER_4.
            ctx.memory.write::<u32>(base_ptr, 0x30_0000);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    hmap,
                    cur,
                    base_ptr,
                    12, // limit < 0x10_0000
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READONLY,
                ),
                STATUS_INVALID_PARAMETER_4
            );

            // 5. Paging-file (shared) section with a non-matching fixed base must not silently
            // succeed at a different address.
            let shm = CreateFileMappingA(
                &mut ctx,
                crate::HANDLE::invalid(),
                0,
                PAGE_READWRITE,
                0,
                0x2000,
                0,
            );
            assert!(!shm.is_null());
            ctx.memory.write::<u32>(base_ptr, 0x30_0000);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    shm,
                    cur,
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READWRITE,
                ),
                STATUS_CONFLICTING_ADDRESSES
            );

            assert!(UnmapViewOfFile(&mut ctx, wanted));
            assert!(CloseHandle(&mut ctx, shm));
            assert!(CloseHandle(&mut ctx, hmap));
            assert!(CloseHandle(&mut ctx, hf));
        },
    );
}
