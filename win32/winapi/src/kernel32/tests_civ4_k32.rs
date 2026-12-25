use crate::kernel32::{
    CloseHandle, CreateFileMappingA, EnumResourceLanguagesW, FindResourceExW, GetCurrentThread,
    GetLastError, GetStringTypeExW, GetThreadSelectorEntry, GetVolumeInformationW, MapViewOfFileEx,
    UnmapViewOfFile, lstrcpynW,
};
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

fn write_u16s(mem: &mut runtime::Memory, addr: u32, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    for (i, u) in units.iter().enumerate() {
        assert!(crate::guest::write_bytes(
            mem,
            addr + (i as u32) * 2,
            &u.to_le_bytes()
        ));
    }
}

fn read_u16s(mem: &runtime::Memory, addr: u32, max_units: usize) -> Vec<u16> {
    let mut out = Vec::new();
    for i in 0..max_units {
        let Some(b) = crate::guest::bytes(mem, addr + (i as u32) * 2, 2) else {
            break;
        };
        let u = u16::from_le_bytes([b[0], b[1]]);
        if u == 0 {
            break;
        }
        out.push(u);
    }
    out
}

#[test]
fn lstrcpynw_truncates_terminates_and_validates() {
    in_own_process(
        concat!(
            module_path!(),
            "::lstrcpynw_truncates_terminates_and_validates"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = true;

            let src = 0x1_0000;
            let dst = 0x1_1000;
            write_u16s(&mut ctx.memory, src, "Hello, World!");

            // Normal truncation to 6 code units (5 chars + NUL).
            assert_eq!(lstrcpynW(&mut ctx, dst, src, 6), dst);
            assert_eq!(
                String::from_utf16(&read_u16s(&ctx.memory, dst, 16)).unwrap(),
                "Hello"
            );

            // Count == 1 writes only NUL terminator.
            assert_eq!(lstrcpynW(&mut ctx, dst, src, 1), dst);
            assert_eq!(read_u16s(&ctx.memory, dst, 4), Vec::<u16>::new());

            // Count == 0 leaves destination untouched and returns dst.
            write_u16s(&mut ctx.memory, dst, "Keep");
            assert_eq!(lstrcpynW(&mut ctx, dst, src, 0), dst);
            assert_eq!(
                String::from_utf16(&read_u16s(&ctx.memory, dst, 16)).unwrap(),
                "Keep"
            );

            // NULL or null-page dst fails with ERROR_INVALID_PARAMETER (87).
            assert_eq!(lstrcpynW(&mut ctx, 0, src, 4), 0);
            assert_eq!(GetLastError(&mut ctx), 87);
            assert_eq!(lstrcpynW(&mut ctx, 0x100, src, 4), 0);
            assert_eq!(GetLastError(&mut ctx), 87);
        },
    );
}

#[test]
fn get_string_type_ex_w_and_volume_info_w() {
    in_own_process(
        concat!(module_path!(), "::get_string_type_ex_w_and_volume_info_w"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = true;

            // GetStringTypeExW: classify "A1 " with CT_CTYPE1 (1).
            let src = 0x1_0000;
            let out = 0x1_0100;
            write_u16s(&mut ctx.memory, src, "A1 ");
            assert!(GetStringTypeExW(
                &mut ctx,
                0x0409,
                1,
                Ptr::new(src),
                3,
                Ptr::new(out),
            ));
            let c0 = ctx.memory.read::<u16>(out);
            let c1 = ctx.memory.read::<u16>(out + 2);
            let c2 = ctx.memory.read::<u16>(out + 4);
            assert_ne!(c0 & 0x0001, 0, "A should have C1_UPPER");
            assert_ne!(c1 & 0x0004, 0, "1 should have C1_DIGIT");
            assert_ne!(c2 & 0x0008, 0, "space should have C1_SPACE");

            // GetVolumeInformationW: C:\ returns NTFS + serial + flags.
            let root = 0x1_0200;
            let vol_buf = 0x1_0300;
            let fs_buf = 0x1_0400;
            let serial_p = 0x1_0500;
            let maxlen_p = 0x1_0504;
            let flags_p = 0x1_0508;
            write_u16s(&mut ctx.memory, root, "C:\\");
            assert!(GetVolumeInformationW(
                &mut ctx, root, vol_buf, 32, serial_p, maxlen_p, flags_p, fs_buf, 32,
            ));
            assert_eq!(
                String::from_utf16(&read_u16s(&ctx.memory, fs_buf, 32)).unwrap(),
                "NTFS"
            );
            assert_eq!(ctx.memory.read::<u32>(maxlen_p), 255);
            assert_ne!(ctx.memory.read::<u32>(serial_p), 0);

            // Insufficient buffer fails with ERROR_INSUFFICIENT_BUFFER (122).
            assert!(!GetVolumeInformationW(
                &mut ctx, root, vol_buf, 32, 0, 0, 0, fs_buf, 2,
            ));
            assert_eq!(GetLastError(&mut ctx), 122);
        },
    );
}

#[test]
fn find_resource_ex_w_and_enum_resource_languages_w_missing() {
    in_own_process(
        concat!(
            module_path!(),
            "::find_resource_ex_w_and_enum_resource_languages_w_missing"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = true;
            crate::kernel32::init_state(0, 0..0);

            // Without a resource directory, both return 0 and ERROR_RESOURCE_DATA_NOT_FOUND (1812).
            let res = FindResourceExW(&mut ctx, 0, Ptr::new(6), Ptr::new(1), 0x0409);
            assert_eq!(res, 0);
            assert_eq!(GetLastError(&mut ctx), 1812);

            let ok = EnumResourceLanguagesW(&mut ctx, 0, 6, 1, 0x1_2000, 0);
            assert_eq!(ok, 0);
            assert_eq!(GetLastError(&mut ctx), 1812);
        },
    );
}

#[test]
fn map_view_of_file_ex_and_thread_selector_entry() {
    in_own_process(
        concat!(
            module_path!(),
            "::map_view_of_file_ex_and_thread_selector_entry"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = true;
            ctx.cpu.regs.fs_base = 0x0012_3000;
            crate::kernel32::init_state(0, 0..0);
            {
                let mut m = crate::kernel32::mappings();
                m.set_limit(0x40_0000);
                m.reserve_at("null".into(), 0, 0x1_0000);
            }

            // MapViewOfFileEx: unaligned non-NULL base fails with ERROR_MAPPED_ALIGNMENT (1132).
            let mapping = CreateFileMappingA(
                &mut ctx,
                HANDLE::from_raw(0xffff_ffff),
                0,
                0x04,
                0,
                0x1000,
                0,
            );
            assert_ne!(mapping.to_raw(), 0);
            let bad = MapViewOfFileEx(&mut ctx, mapping, 0x02, 0, 0, 0x1000, 0x0010_1234);
            assert_eq!(bad, 0);
            assert_eq!(GetLastError(&mut ctx), 1132);

            // NULL base maps cleanly and UnmapViewOfFile succeeds.
            let view = MapViewOfFileEx(&mut ctx, mapping, 0x02, 0, 0, 0x1000, 0);
            assert_ne!(view, 0);
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, mapping));

            // GetThreadSelectorEntry: FS (0x3b) encodes TEB base; CS (0x1b) & DS (0x23) encode flat segments.
            let entry_ptr = 0x2_0000;
            let cur = GetCurrentThread(&mut ctx).to_raw();
            assert!(GetThreadSelectorEntry(&mut ctx, cur, 0x3b, entry_ptr));
            let b = crate::guest::bytes(&ctx.memory, entry_ptr, 8).unwrap();
            let base = u32::from(u16::from_le_bytes([b[2], b[3]]))
                | (u32::from(b[4]) << 16)
                | (u32::from(b[7]) << 24);
            let limit =
                u32::from(u16::from_le_bytes([b[0], b[1]])) | (u32::from(b[6] & 0x0f) << 16);
            assert_eq!(base, 0x0012_3000);
            assert_eq!(limit, 0x0fff);
            assert_eq!(b[5] & 0x1f, 0x12);
            assert_eq!((b[5] >> 5) & 3, 3);
            assert_eq!(b[5] >> 7, 1);

            assert!(GetThreadSelectorEntry(&mut ctx, cur, 0x1b, entry_ptr));
            let b = crate::guest::bytes(&ctx.memory, entry_ptr, 8).unwrap();
            assert_eq!(b[5] & 0x1f, 0x1a);
            assert_eq!(b[6] >> 7, 1);

            assert!(GetThreadSelectorEntry(&mut ctx, cur, 0x23, entry_ptr));
            let b = crate::guest::bytes(&ctx.memory, entry_ptr, 8).unwrap();
            assert_eq!(b[5] & 0x1f, 0x12);
            assert_eq!(b[6] >> 7, 1);

            // Null selector returns zeroed entry.
            assert!(GetThreadSelectorEntry(&mut ctx, cur, 0, entry_ptr));
            assert_eq!(
                crate::guest::bytes(&ctx.memory, entry_ptr, 8).unwrap(),
                &[0u8; 8]
            );

            // Invalid selector (> 0xffff or unknown GDT) fails with ERROR_GEN_FAILURE (31).
            assert!(!GetThreadSelectorEntry(
                &mut ctx,
                cur,
                0xdead_beef,
                entry_ptr
            ));
            assert_eq!(GetLastError(&mut ctx), 31);
            assert!(!GetThreadSelectorEntry(&mut ctx, cur, 0x123, entry_ptr));
            assert_eq!(GetLastError(&mut ctx), 31);

            // Invalid thread handle fails with ERROR_INVALID_HANDLE (6).
            assert!(!GetThreadSelectorEntry(&mut ctx, 0, 0x3b, entry_ptr));
            assert_eq!(GetLastError(&mut ctx), 6);
        },
    );
}
