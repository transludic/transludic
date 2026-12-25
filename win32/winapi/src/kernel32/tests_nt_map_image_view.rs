//! Tests that NtMapViewOfSection of a SEC_IMAGE section maps the full reported ViewSize with
//! PE sections laid out at their VirtualAddress (C6).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const PAGE_READONLY: u32 = 0x02;
const SEC_IMAGE: u32 = 0x0100_0000;
const MEM_IMAGE: u32 = 0x100_0000;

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

/// Minimal PE32 on disk (0x400 bytes) with SizeOfImage = 0x3000 and a single `.data` section at
/// RVA 0x2000 (file offset 0x200, size 0x200) containing a known marker.
fn pe32_with_section() -> Vec<u8> {
    let mut img = vec![0u8; 0x400];
    put_bytes(&mut img, 0, b"MZ");
    put_bytes(&mut img, 0x3c, &0x40u32.to_le_bytes());
    let nt = 0x40;
    put_bytes(&mut img, nt, b"PE\0\0");
    // FileHeader: i386, NumberOfSections=1, SizeOfOptionalHeader=0xe0, Characteristics=0x2102
    put_bytes(&mut img, nt + 4, &0x014cu16.to_le_bytes());
    put_bytes(&mut img, nt + 6, &1u16.to_le_bytes());
    put_bytes(&mut img, nt + 20, &0x00e0u16.to_le_bytes());
    put_bytes(&mut img, nt + 22, &0x2102u16.to_le_bytes());
    let oh = nt + 24;
    put_bytes(&mut img, oh, &0x010bu16.to_le_bytes()); // PE32
    put_bytes(&mut img, oh + 28, &0x1000_0000u32.to_le_bytes()); // ImageBase
    put_bytes(&mut img, oh + 32, &0x1000u32.to_le_bytes()); // SectionAlignment
    put_bytes(&mut img, oh + 36, &0x200u32.to_le_bytes()); // FileAlignment
    put_bytes(&mut img, oh + 56, &0x3000u32.to_le_bytes()); // SizeOfImage
    put_bytes(&mut img, oh + 60, &0x200u32.to_le_bytes()); // SizeOfHeaders
    put_bytes(&mut img, oh + 68, &3u16.to_le_bytes()); // Subsystem
    put_bytes(&mut img, oh + 92, &16u32.to_le_bytes()); // NumberOfRvaAndSizes
    // Section header 0 at oh + 0xe0 = 0x138
    let sh = oh + 0xe0;
    put_bytes(&mut img, sh, b".data\0\0\0");
    put_bytes(&mut img, sh + 8, &0x200u32.to_le_bytes()); // VirtualSize
    put_bytes(&mut img, sh + 12, &0x2000u32.to_le_bytes()); // VirtualAddress
    put_bytes(&mut img, sh + 16, &0x200u32.to_le_bytes()); // SizeOfRawData
    put_bytes(&mut img, sh + 20, &0x200u32.to_le_bytes()); // PointerToRawData
    put_bytes(&mut img, sh + 36, &0xc000_0040u32.to_le_bytes()); // initialized R/W data
    // Section payload at file offset 0x200
    put_bytes(&mut img, 0x200, &0xdead_beefu32.to_le_bytes());
    img
}

#[test]
fn nt_map_view_of_sec_image_maps_full_size_of_image_and_sections() {
    in_own_process(
        concat!(
            module_path!(),
            "::nt_map_view_of_sec_image_maps_full_size_of_image_and_sections"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x80_0000);
            let dir = super::test_tmpdir::fresh_dir("winapi-ntimg");
            init_state(0x40_0000, 0..0);
            {
                let mut m = super::mappings();
                m.set_limit(0x80_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }

            std::fs::write(dir.join("sec.dll"), pe32_with_section()).unwrap();
            put_a(&mut ctx, 0x2000, "sec.dll");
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
            let hmap = CreateFileMappingA(&mut ctx, hf, 0, SEC_IMAGE | PAGE_READONLY, 0, 0, 0);
            assert!(!hmap.is_null());
            assert!(CloseHandle(&mut ctx, hf));

            let base_ptr = 0x2100;
            let size_ptr = 0x2104;
            ctx.memory.write::<u32>(base_ptr, 0);
            ctx.memory.write::<u32>(size_ptr, 0);
            let status = crate::ntdll::NtMapViewOfSection(
                &mut ctx,
                hmap,
                crate::HANDLE::from_raw(0xffff_ffff),
                base_ptr,
                0,
                0,
                0,
                size_ptr,
                1,
                0,
                PAGE_READONLY,
            );
            assert!(status == 0 || status == 0x4000_0003);
            let base = ctx.memory.read::<u32>(base_ptr);
            let view_size = ctx.memory.read::<u32>(size_ptr);
            assert_ne!(base, 0);
            assert_eq!(view_size, 0x3000);

            // Headers at `base` must report a 1-page PAGE_READONLY region (matching virtual.c:4298),
            // and the `.data` section at RVA 0x2000 (beyond the 0x400-byte on-disk file) must also
            // be mapped as MEM_IMAGE with AllocationBase == base.
            let mbi = 0x2200;
            assert_eq!(VirtualQuery(&mut ctx, base, mbi, 28), 28);
            assert_eq!(ctx.memory.read::<u32>(mbi + 4), base); // AllocationBase
            assert_eq!(ctx.memory.read::<u32>(mbi + 12), 0x1000); // RegionSize (headers page)
            assert_eq!(ctx.memory.read::<u32>(mbi + 20), PAGE_READONLY); // Protect
            assert_eq!(ctx.memory.read::<u32>(mbi + 24), MEM_IMAGE); // Type

            assert_eq!(VirtualQuery(&mut ctx, base + 0x2000, mbi, 28), 28);
            assert_eq!(ctx.memory.read::<u32>(mbi + 4), base); // AllocationBase
            assert_eq!(ctx.memory.read::<u32>(mbi + 12), 0x1000); // RegionSize (section page)
            assert_eq!(ctx.memory.read::<u32>(mbi + 16), 0x1000); // MEM_COMMIT
            assert_eq!(ctx.memory.read::<u32>(mbi + 24), MEM_IMAGE); // Type

            // The section's payload must be laid out at base + VirtualAddress (0x2000).
            assert_eq!(ctx.memory.read::<u32>(base + 0x2000), 0xdead_beef);

            // And another mapping must not overlap [base, base + view_size).
            assert!(!mappings().reserve_at("collide".into(), base + 0x2000, 0x1000));

            assert!(UnmapViewOfFile(&mut ctx, base));

            // R17: Explicit ViewSize != 0 on SEC_IMAGE must still lay out sections by RVA, not raw bytes.
            ctx.memory.write::<u32>(base_ptr, 0);
            ctx.memory.write::<u32>(size_ptr, 0x3000);
            let status2 = crate::ntdll::NtMapViewOfSection(
                &mut ctx,
                hmap,
                crate::HANDLE::from_raw(0xffff_ffff),
                base_ptr,
                0,
                0,
                0,
                size_ptr,
                1,
                0,
                PAGE_READONLY,
            );
            assert!(status2 == 0 || status2 == 0x4000_0003);
            let base2 = ctx.memory.read::<u32>(base_ptr);
            assert_ne!(base2, 0);
            assert_eq!(ctx.memory.read::<u32>(size_ptr), 0x3000);
            assert_eq!(
                ctx.memory.read::<u32>(base2 + 0x2000),
                0xdead_beef,
                "SEC_IMAGE with explicit ViewSize must lay out section at its VirtualAddress"
            );
            assert!(UnmapViewOfFile(&mut ctx, base2));

            let view3 = MapViewOfFile(&mut ctx, hmap, 4 /* FILE_MAP_READ */, 0, 0, 0x3000);
            assert_ne!(view3, 0);
            assert_eq!(ctx.memory.read::<u32>(view3 + 0x2000), 0xdead_beef);
            assert!(UnmapViewOfFile(&mut ctx, view3));

            assert!(CloseHandle(&mut ctx, hmap));

            // R13: A .bss section with SizeOfRawData > 0 and PointerToRawData == 0 must stay
            // zeroed (not copy "MZ" from file offset 0), and an oversized SizeOfRawData must be
            // clamped to the section's mapped virtual size so it does not clobber the next section.
            let mut img2 = vec![0xaa_u8; 0x3000];
            for b in img2.iter_mut().take(0x200) {
                *b = 0;
            }
            put_bytes(&mut img2, 0, b"MZ");
            put_bytes(&mut img2, 0x3c, &0x40u32.to_le_bytes());
            let nt = 0x40;
            put_bytes(&mut img2, nt, b"PE\0\0");
            put_bytes(&mut img2, nt + 4, &0x014cu16.to_le_bytes());
            put_bytes(&mut img2, nt + 6, &3u16.to_le_bytes()); // 3 sections
            put_bytes(&mut img2, nt + 20, &0x00e0u16.to_le_bytes());
            put_bytes(&mut img2, nt + 22, &0x2102u16.to_le_bytes());
            let oh = nt + 24;
            put_bytes(&mut img2, oh, &0x010bu16.to_le_bytes());
            put_bytes(&mut img2, oh + 28, &0x1000_0000u32.to_le_bytes());
            put_bytes(&mut img2, oh + 32, &0x1000u32.to_le_bytes()); // SectionAlignment
            put_bytes(&mut img2, oh + 36, &0x200u32.to_le_bytes()); // FileAlignment
            put_bytes(&mut img2, oh + 56, &0x4000u32.to_le_bytes()); // SizeOfImage
            put_bytes(&mut img2, oh + 60, &0x200u32.to_le_bytes()); // SizeOfHeaders
            put_bytes(&mut img2, oh + 68, &3u16.to_le_bytes());
            put_bytes(&mut img2, oh + 92, &16u32.to_le_bytes());
            let sh0 = oh + 0xe0;
            // Section 0: .bss at RVA 0x1000 with raw_size=0x200, raw_off=0 (must stay zeroed).
            put_bytes(&mut img2, sh0, b".bss\0\0\0\0");
            put_bytes(&mut img2, sh0 + 8, &0x1000u32.to_le_bytes());
            put_bytes(&mut img2, sh0 + 12, &0x1000u32.to_le_bytes());
            put_bytes(&mut img2, sh0 + 16, &0x200u32.to_le_bytes());
            put_bytes(&mut img2, sh0 + 20, &0u32.to_le_bytes());
            put_bytes(&mut img2, sh0 + 36, &0xc000_0080u32.to_le_bytes());
            // Section 1: .data at RVA 0x2000 with VirtualSize=0x200 (1 page mapped) but oversized
            // SizeOfRawData=0x2000 (must clamp to 0x1000 so RVA 0x3000 is not overwritten).
            let sh1 = sh0 + 40;
            put_bytes(&mut img2, sh1, b".data\0\0\0");
            put_bytes(&mut img2, sh1 + 8, &0x200u32.to_le_bytes());
            put_bytes(&mut img2, sh1 + 12, &0x2000u32.to_le_bytes());
            put_bytes(&mut img2, sh1 + 16, &0x2000u32.to_le_bytes());
            put_bytes(&mut img2, sh1 + 20, &0x200u32.to_le_bytes());
            put_bytes(&mut img2, sh1 + 36, &0xc000_0040u32.to_le_bytes());
            // Section 2: .bss2 at RVA 0x3000 (uninitialized, must remain zeroed despite sh1's raw_size).
            let sh2 = sh1 + 40;
            put_bytes(&mut img2, sh2, b".bss2\0\0\0");
            put_bytes(&mut img2, sh2 + 8, &0x1000u32.to_le_bytes());
            put_bytes(&mut img2, sh2 + 12, &0x3000u32.to_le_bytes());
            put_bytes(&mut img2, sh2 + 16, &0u32.to_le_bytes());
            put_bytes(&mut img2, sh2 + 20, &0u32.to_le_bytes());
            put_bytes(&mut img2, sh2 + 36, &0xc000_0080u32.to_le_bytes());
            put_bytes(&mut img2, 0x200, &0x1122_3344u32.to_le_bytes());

            std::fs::write(dir.join("bss.dll"), img2).unwrap();
            put_a(&mut ctx, 0x2000, "bss.dll");
            let hf2 = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                GENERIC_READ,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!hf2.is_invalid());
            let hmap2 = CreateFileMappingA(&mut ctx, hf2, 0, SEC_IMAGE | PAGE_READONLY, 0, 0, 0);
            assert!(!hmap2.is_null());
            assert!(CloseHandle(&mut ctx, hf2));
            let bss_view = MapViewOfFile(&mut ctx, hmap2, 4, 0, 0, 0);
            assert_ne!(bss_view, 0);
            assert_eq!(
                ctx.memory.read::<u32>(bss_view + 0x1000),
                0,
                ".bss with PointerToRawData == 0 must stay zeroed, not copy MZ header"
            );
            assert_eq!(ctx.memory.read::<u32>(bss_view + 0x2000), 0x1122_3344);
            assert_eq!(
                ctx.memory.read::<u32>(bss_view + 0x3000),
                0,
                "section copy must clamp to mapped VirtualSize and not overwrite next section"
            );
            assert!(UnmapViewOfFile(&mut ctx, bss_view));
            assert!(CloseHandle(&mut ctx, hmap2));
        },
    );
}
