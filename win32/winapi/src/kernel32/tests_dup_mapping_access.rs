// Wine: dlls/ntdll/unix/virtual.c virtual_map_section, dlls/kernelbase/memory.c MapViewOfFileEx
use super::*;
use crate::test_util::{context, in_own_process};

/// C1: A file-mapping handle duplicated with only FILE_MAP_READ or FILE_MAP_WRITE (without
/// SECTION_QUERY) must still allow MapViewOfFile for those rights, while refusing ungranted ones.
#[test]
fn dup_mapping_with_file_map_read_or_write_maps() {
    in_own_process(
        concat!(
            module_path!(),
            "::dup_mapping_with_file_map_read_or_write_maps"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            const PAGE_READWRITE: u32 = 0x04;
            const FILE_MAP_WRITE: u32 = 0x02;
            const FILE_MAP_READ: u32 = 0x04;

            let map = CreateFileMappingA(
                &mut ctx,
                crate::HANDLE::invalid(),
                0,
                PAGE_READWRITE,
                0,
                0x2000,
                0,
            );
            assert!(!map.is_null());

            // Duplicate with FILE_MAP_READ only (no SECTION_QUERY).
            let out = 0x1_0100;
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                map.to_raw(),
                0xffff_ffff,
                out,
                FILE_MAP_READ,
                false,
                0,
            ));
            let dup_r = crate::HANDLE::from_raw(ctx.memory.read::<u32>(out));
            let view_r = MapViewOfFile(&mut ctx, dup_r, FILE_MAP_READ, 0, 0, 0);
            assert_ne!(
                view_r, 0,
                "FILE_MAP_READ duplicate must map with FILE_MAP_READ"
            );
            assert!(UnmapViewOfFile(&mut ctx, view_r));
            // Must still refuse FILE_MAP_WRITE.
            assert_eq!(MapViewOfFile(&mut ctx, dup_r, FILE_MAP_WRITE, 0, 0, 0), 0);
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, dup_r));

            // Duplicate with FILE_MAP_WRITE only (no SECTION_QUERY).
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                map.to_raw(),
                0xffff_ffff,
                out,
                FILE_MAP_WRITE,
                false,
                0,
            ));
            let dup_w = crate::HANDLE::from_raw(ctx.memory.read::<u32>(out));
            let view_w = MapViewOfFile(&mut ctx, dup_w, FILE_MAP_WRITE, 0, 0, 0);
            assert_ne!(
                view_w, 0,
                "FILE_MAP_WRITE duplicate must map with FILE_MAP_WRITE"
            );
            assert!(UnmapViewOfFile(&mut ctx, view_w));
            // Must still refuse FILE_MAP_READ.
            assert_eq!(MapViewOfFile(&mut ctx, dup_w, FILE_MAP_READ, 0, 0, 0), 0);
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, dup_w));

            // Duplicate with FILE_MAP_READ | FILE_MAP_WRITE (no SECTION_QUERY).
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                map.to_raw(),
                0xffff_ffff,
                out,
                FILE_MAP_READ | FILE_MAP_WRITE,
                false,
                0,
            ));
            let dup_rw = crate::HANDLE::from_raw(ctx.memory.read::<u32>(out));
            let view_rw = MapViewOfFile(&mut ctx, dup_rw, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0);
            assert_ne!(
                view_rw, 0,
                "FILE_MAP_READ|FILE_MAP_WRITE duplicate must map"
            );
            assert!(UnmapViewOfFile(&mut ctx, view_rw));
            assert!(CloseHandle(&mut ctx, dup_rw));

            assert!(CloseHandle(&mut ctx, map));
        },
    );
}
