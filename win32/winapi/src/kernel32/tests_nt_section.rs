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

fn put_bytes(img: &mut [u8], off: usize, src: &[u8]) {
    if let Some(slot) = img.get_mut(off..off.saturating_add(src.len())) {
        for (d, &s) in slot.iter_mut().zip(src) {
            *d = s;
        }
    }
}

fn minimal_pe32(image_base: u32, dll_charact: u16, has_clr: bool) -> Vec<u8> {
    let mut img = vec![0u8; 0x480];
    put_bytes(&mut img, 0, b"MZ");
    put_bytes(&mut img, 0x3c, &0x80u32.to_le_bytes());
    let nt = 0x80;
    put_bytes(&mut img, nt, b"PE\0\0");
    // FileHeader: Machine=i386(0x14c), NumberOfSections=0, SizeOfOptionalHeader=0xe0, Charact=0x2102
    put_bytes(&mut img, nt.saturating_add(4), &0x014cu16.to_le_bytes());
    put_bytes(&mut img, nt.saturating_add(20), &0x00e0u16.to_le_bytes());
    put_bytes(&mut img, nt.saturating_add(22), &0x2102u16.to_le_bytes());
    // OptionalHeader32 at nt + 24
    let oh = nt.saturating_add(24);
    put_bytes(&mut img, oh, &0x010bu16.to_le_bytes());
    put_bytes(&mut img, oh.saturating_add(28), &image_base.to_le_bytes());
    put_bytes(&mut img, oh.saturating_add(56), &0x2000u32.to_le_bytes()); // SizeOfImage
    put_bytes(&mut img, oh.saturating_add(68), &3u16.to_le_bytes()); // Subsystem CUI
    put_bytes(&mut img, oh.saturating_add(70), &dll_charact.to_le_bytes());
    put_bytes(
        &mut img,
        oh.saturating_add(88),
        &0x1234_5678u32.to_le_bytes(),
    ); // OptionalHeader.LoaderFlags (ignored)
    put_bytes(&mut img, oh.saturating_add(92), &16u32.to_le_bytes()); // NumberOfRvaAndSizes
    if has_clr {
        // IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR (index 14 -> oh + 96 + 14*8 = oh + 208)
        put_bytes(&mut img, oh.saturating_add(208), &0x2008u32.to_le_bytes());
        put_bytes(&mut img, oh.saturating_add(212), &0x48u32.to_le_bytes());
    }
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

            // 2. SEC_IMAGE mapping: SectionImageInformation caches PE metadata at CreateFileMapping
            // time (survives CloseHandle(hf)), reports on-disk ImageFileSize (0x480 != SizeOfImage
            // 0x2000) and CLR-based LoaderFlags (0 for native PE), and NtMapViewOfSection reports
            // STATUS_IMAGE_NOT_AT_BASE when DYNAMIC_BASE is absent and mapped elsewhere.
            let pe_path = dir.join("test.dll");
            std::fs::write(&pe_path, minimal_pe32(0x1000_0000, 0, false)).unwrap();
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
            assert_eq!(ctx.memory.read::<u32>(info + 36), 0); // LoaderFlags = 0 (no CLR dir)
            assert_eq!(ctx.memory.read::<u32>(info + 40), 0x480); // ImageFileSize = on-disk size

            // 3. CLR PE sets LoaderFlags = 1 even after hFile is closed.
            let clr_path = dir.join("clr.dll");
            std::fs::write(&clr_path, minimal_pe32(0x1000_0000, 0x40, true)).unwrap();
            put_a(&mut ctx, 0x2340, "clr.dll");
            let hf_clr = CreateFileA(
                &mut ctx,
                Ptr::new(0x2340),
                GENERIC_READ,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!hf_clr.is_invalid());
            let clr_map =
                CreateFileMappingA(&mut ctx, hf_clr, 0, SEC_IMAGE | PAGE_READONLY, 0, 0, 0);
            assert!(!clr_map.is_null());
            assert!(CloseHandle(&mut ctx, hf_clr));
            assert_eq!(
                crate::ntdll::NtQuerySection(&mut ctx, clr_map, 1, info, 48, ret_len),
                0
            );
            assert_eq!(ctx.memory.read::<u8>(info + 35), 0x04); // ImageDynamicallyRelocated
            assert_eq!(ctx.memory.read::<u32>(info + 36), 1); // LoaderFlags = 1 (CLR present)
            assert_eq!(ctx.memory.read::<u32>(info + 40), 0x480); // ImageFileSize
            assert!(CloseHandle(&mut ctx, clr_map));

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
