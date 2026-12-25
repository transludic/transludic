//! Tests for `FlushViewOfFile` (file write-back, shared views, range validation, closed handles).

use super::{CreationDisposition, MoveMethod};
use crate::kernel32::{
    CloseHandle, CreateFileA, CreateFileMappingA, FlushViewOfFile, GetLastError, MapViewOfFile,
    MapViewOfFileEx, ReadFile, SetCurrentDirectoryA, SetFilePointer, SetLastError, UnmapViewOfFile,
    VirtualAlloc, VirtualFree, WriteFile,
};
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

fn write_cstr(mem: &mut runtime::Memory, addr: u32, s: &str) {
    let bytes = s.as_bytes();
    assert!(crate::guest::write_bytes(mem, addr, bytes));
    assert!(crate::guest::write_bytes(
        mem,
        addr + bytes.len() as u32,
        &[0]
    ));
}

#[test]
fn flush_view_writes_back_writable_file_view_and_validates_ranges() {
    in_own_process(
        concat!(
            module_path!(),
            "::flush_view_writes_back_writable_file_view_and_validates_ranges"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = true;
            let dir = super::test_tmpdir::fresh_dir("winapi-flushview");
            std::fs::create_dir_all(dir.join("TEMP")).unwrap();
            crate::kernel32::init_state(0, 0..0);
            {
                let mut m = crate::kernel32::mappings();
                m.set_limit(0x40_0000);
                m.reserve_at("null".into(), 0, 0x1_0000);
            }
            let path_ptr = 0x2_0000;
            let buf_ptr = 0x2_1000;
            let count_ptr = 0x2_2000;
            write_cstr(&mut ctx.memory, path_ptr, "C:\\TEMP");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(path_ptr)));
            write_cstr(&mut ctx.memory, path_ptr, "C:\\TEMP\\mapped.bin");

            let hfile = CreateFileA(
                &mut ctx,
                Ptr::new(path_ptr),
                0xc000_0000, // GENERIC_READ | GENERIC_WRITE
                0x0000_0003, // FILE_SHARE_READ | FILE_SHARE_WRITE
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert_ne!(hfile.to_raw(), u32::MAX);
            let initial = b"Hello, FlushViewOfFile world!!!";
            assert!(crate::guest::write_bytes(&mut ctx.memory, buf_ptr, initial));
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    hfile.to_raw(),
                    Ptr::new(buf_ptr),
                    initial.len() as u32,
                    Ptr::new(count_ptr),
                    Ptr::new(0),
                ),
                0
            );

            let hmap = CreateFileMappingA(
                &mut ctx, hfile, 0, 0x04, // PAGE_READWRITE
                0, 0, 0,
            );
            assert_ne!(hmap.to_raw(), 0);
            let view = MapViewOfFile(&mut ctx, hmap, 0x02 /* FILE_MAP_WRITE */, 0, 0, 0);
            assert_ne!(view, 0);

            // Modify mapped view and flush whole view (size == 0).
            let patch = b"FLUSHED";
            assert!(crate::guest::write_bytes(&mut ctx.memory, view, patch));
            assert!(FlushViewOfFile(&mut ctx, view, 0));

            // Read back through the file handle to confirm disk/backing persistence.
            assert_eq!(
                SetFilePointer(&mut ctx, hfile, 0, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN)),
                0
            );
            assert!(ReadFile(
                &mut ctx,
                hfile,
                Ptr::new(buf_ptr),
                initial.len() as u32,
                Ptr::new(count_ptr),
                Ptr::new(0),
            ));
            let got = crate::guest::bytes(&ctx.memory, buf_ptr, initial.len()).unwrap();
            assert_eq!(&got[..patch.len()], patch);
            assert_eq!(&got[patch.len()..], &initial[patch.len()..]);

            // A write-copy view's changes are private: flushing it leaves the file alone.
            let cview = MapViewOfFile(&mut ctx, hmap, 0x01 /* FILE_MAP_COPY */, 0, 0, 0);
            assert_ne!(cview, 0);
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                cview,
                b"PRIVATE"
            ));
            assert!(FlushViewOfFile(&mut ctx, cview, 0));
            assert!(UnmapViewOfFile(&mut ctx, cview));
            let host_bytes = std::fs::read(dir.join("TEMP").join("mapped.bin")).unwrap();
            assert_eq!(&host_bytes[..7], b"FLUSHED");

            // The address is rounded down to its page before the range is checked (Wine's
            // NtFlushVirtualMemory): 0x800 + 0x900 runs past the page, 0 + 0x900 doesn't.
            assert!(FlushViewOfFile(&mut ctx, view + 0x800, 0x900));

            // Close original file handle, mutate again, and flush a non-zero subrange via path.
            assert!(CloseHandle(&mut ctx, hfile));
            let patch2 = b"UPDATED";
            assert!(crate::guest::write_bytes(&mut ctx.memory, view + 7, patch2));
            assert!(FlushViewOfFile(&mut ctx, view + 7, patch2.len() as u32));

            let host_bytes = std::fs::read(dir.join("TEMP").join("mapped.bin")).unwrap();
            assert_eq!(&host_bytes[..7], b"FLUSHED");
            assert_eq!(&host_bytes[7..14], b"UPDATED");

            // Range past view end fails with ERROR_INVALID_PARAMETER (87).
            SetLastError(&mut ctx, 0);
            assert!(!FlushViewOfFile(&mut ctx, view, 0x2000));
            assert_eq!(GetLastError(&mut ctx), 87);

            // Unmapped and NULL addresses fail with ERROR_INVALID_PARAMETER (87).
            SetLastError(&mut ctx, 0);
            assert!(!FlushViewOfFile(&mut ctx, 0, 0));
            assert_eq!(GetLastError(&mut ctx), 87);
            SetLastError(&mut ctx, 0);
            assert!(!FlushViewOfFile(&mut ctx, 0x30_0000, 16));
            assert_eq!(GetLastError(&mut ctx), 87);

            // Overflowing base + size fails with ERROR_INVALID_PARAMETER (87).
            SetLastError(&mut ctx, 0);
            assert!(!FlushViewOfFile(&mut ctx, view, u32::MAX));
            assert_eq!(GetLastError(&mut ctx), 87);

            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, hmap));

            // After unmapping, flushing the old address fails with ERROR_INVALID_PARAMETER.
            SetLastError(&mut ctx, 0);
            assert!(!FlushViewOfFile(&mut ctx, view, 0));
            assert_eq!(GetLastError(&mut ctx), 87);

            // Paging-file shared view flush succeeds (including MapViewOfFileEx with fixed base).
            let smap =
                CreateFileMappingA(&mut ctx, HANDLE::from_raw(u32::MAX), 0, 0x04, 0, 0x2000, 0);
            assert_ne!(smap.to_raw(), 0);
            let sview = MapViewOfFileEx(&mut ctx, smap, 0x02, 0, 0, 0x2000, 0);
            assert_ne!(sview, 0);
            assert!(FlushViewOfFile(&mut ctx, sview, 0x1000));
            assert!(FlushViewOfFile(&mut ctx, sview, 0));
            assert!(!FlushViewOfFile(&mut ctx, sview, 0x3000));
            assert_eq!(GetLastError(&mut ctx), 87);
            assert!(UnmapViewOfFile(&mut ctx, sview));
            assert!(CloseHandle(&mut ctx, smap));

            // VirtualAlloc region flush succeeds (Wine maps STATUS_NOT_MAPPED_DATA -> TRUE).
            let va = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 0x04);
            assert_ne!(va, 0);
            assert!(FlushViewOfFile(&mut ctx, va, 0x1000));
            assert!(!FlushViewOfFile(&mut ctx, va, 0x2000));
            assert_eq!(GetLastError(&mut ctx), 87);
            assert!(VirtualFree(&mut ctx, Ptr::new(va), 0, 0x8000));

            // A reservation is one view however its pages are committed: 0x3000 reserved with
            // only the first page committed flushes as a whole.
            let va = VirtualAlloc(&mut ctx, Ptr::new(0), 0x3000, 0x2000, 0x04);
            assert_ne!(va, 0);
            assert_eq!(
                VirtualAlloc(&mut ctx, Ptr::new(va), 0x1000, 0x1000, 0x04),
                va
            );
            assert!(FlushViewOfFile(&mut ctx, va, 0x3000));
            assert!(FlushViewOfFile(&mut ctx, va + 0x2000, 0));
            assert!(!FlushViewOfFile(&mut ctx, va, 0x3001));
            assert!(VirtualFree(&mut ctx, Ptr::new(va), 0, 0x8000));

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
