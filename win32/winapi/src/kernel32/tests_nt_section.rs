//! Tests for ntdll!NtQuerySection and ntdll!NtMapViewOfSection (A1-03).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const SEC_IMAGE: u32 = 0x0100_0000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn minimal_pe32(image_base: u32, dll_charact: u16) -> Vec<u8> {
    let mut img = vec![0u8; 0x400];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let nt = 0x80;
    img[nt..nt + 4].copy_from_slice(b"PE\0\0");
    // FileHeader: Machine=i386(0x14c), NumberOfSections=0, SizeOfOptionalHeader=0xe0, Charact=0x2102
    img[nt + 4..nt + 6].copy_from_slice(&0x014cu16.to_le_bytes());
    img[nt + 20..nt + 22].copy_from_slice(&0x00e0u16.to_le_bytes());
    img[nt + 22..nt + 24].copy_from_slice(&0x2102u16.to_le_bytes());
    // OptionalHeader32 at nt + 24
    let oh = nt + 24;
    img[oh..oh + 2].copy_from_slice(&0x010bu16.to_le_bytes());
    img[oh + 28..oh + 32].copy_from_slice(&image_base.to_le_bytes());
    img[oh + 56..oh + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
    img[oh + 68..oh + 70].copy_from_slice(&3u16.to_le_bytes()); // Subsystem CUI
    img[oh + 70..oh + 72].copy_from_slice(&dll_charact.to_le_bytes());
    img
}

#[test]
fn nt_query_and_map_section_basic_and_image() {
    in_own_process(
        concat!(module_path!(), "::nt_query_and_map_section_basic_and_image"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x80_0000);
            let dir = super::test_tmpdir::fresh_dir("winapi-ntsec");
            init_state(0x40_0000, 0..0);
            {
                let mut m = super::mappings();
                m.set_limit(0x80_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }

            // 1. Anonymous mapping: SectionBasicInformation succeeds, SectionImageInformation fails.
            let m = CreateFileMappingA(
                &mut ctx,
                crate::HANDLE::invalid(),
                0,
                PAGE_READWRITE,
                0,
                0x2000,
                0,
            );
            assert!(!m.is_null());
            let info = 0x2000;
            let ret_len = 0x2100;
            assert_eq!(
                crate::ntdll::NtQuerySection(&mut ctx, m, 0, info, 16, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(ret_len), 16);
            assert_eq!(ctx.memory.read::<u64>(info + 8), 0x2000);
            assert_eq!(
                crate::ntdll::NtQuerySection(&mut ctx, m, 1, info, 48, ret_len),
                0xc000_0049 // STATUS_SECTION_NOT_IMAGE
            );

            // Map via NtMapViewOfSection.
            let base_ptr = 0x2200;
            let size_ptr = 0x2204;
            ctx.memory.write::<u32>(base_ptr, 0);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    m,
                    crate::HANDLE::from_raw(0xffff_ffff),
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READWRITE,
                ),
                0
            );
            let view = ctx.memory.read::<u32>(base_ptr);
            assert_ne!(view, 0);
            assert_eq!(ctx.memory.read::<u32>(size_ptr), 0x2000);
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));

            // 2. SEC_IMAGE mapping: SectionImageInformation reports dynamic base flag & NtMapViewOfSection
            // reports STATUS_IMAGE_NOT_AT_BASE when DYNAMIC_BASE is absent and mapped elsewhere.
            let pe_path = dir.join("test.dll");
            std::fs::write(&pe_path, minimal_pe32(0x1000_0000, 0)).unwrap();
            put_a(&mut ctx, 0x2300, "test.dll");
            let hf = CreateFileA(
                &mut ctx,
                Ptr::new(0x2300),
                GENERIC_READ | GENERIC_WRITE,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!hf.is_invalid());
            let img_map = CreateFileMappingA(&mut ctx, hf, 0, SEC_IMAGE | PAGE_READONLY, 0, 0, 0);
            assert!(!img_map.is_null());
            assert!(CloseHandle(&mut ctx, hf));

            assert_eq!(
                crate::ntdll::NtQuerySection(&mut ctx, img_map, 1, info, 48, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(ret_len), 48);
            assert_eq!(ctx.memory.read::<u16>(info + 32), 0x014c); // i386
            assert_eq!(ctx.memory.read::<u8>(info + 34), 0); // ImageContainsCode = 0
            assert_eq!(ctx.memory.read::<u8>(info + 35), 0); // ImageDynamicallyRelocated = 0

            ctx.memory.write::<u32>(base_ptr, 0);
            ctx.memory.write::<u32>(size_ptr, 0);
            assert_eq!(
                crate::ntdll::NtMapViewOfSection(
                    &mut ctx,
                    img_map,
                    crate::HANDLE::from_raw(0xffff_ffff),
                    base_ptr,
                    0,
                    0,
                    0,
                    size_ptr,
                    1,
                    0,
                    PAGE_READONLY,
                ),
                0x4000_0003 // STATUS_IMAGE_NOT_AT_BASE
            );
            let mapped = ctx.memory.read::<u32>(base_ptr);
            assert_ne!(mapped, 0);
            assert!(UnmapViewOfFile(&mut ctx, mapped));
            assert!(CloseHandle(&mut ctx, img_map));
        },
    );
}
