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
            assert!(CloseHandle(&mut ctx, hmap));
        },
    );
}
