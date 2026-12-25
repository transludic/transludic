// Wine: server/fd.c inode_destroy, server/mapping.c mapping_destroy
use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// C3: A FILE_FLAG_DELETE_ON_CLOSE file with an open file mapping must stay on disk while the
/// mapping is open and be deleted when the last mapping closes (not prematurely on CloseHandle(file),
/// and never left behind after CloseHandle(mapping)).
#[test]
fn delete_on_close_waits_for_last_mapping_and_deletes_on_release() {
    in_own_process(
        concat!(
            module_path!(),
            "::delete_on_close_waits_for_last_mapping_and_deletes_on_release"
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
            let dir = std::env::temp_dir().join(format!("winapi-docmap-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();

            const GENERIC_READ: u32 = 0x8000_0000;
            const GENERIC_WRITE: u32 = 0x4000_0000;
            const FILE_SHARE_READ: u32 = 1;
            const FILE_SHARE_WRITE: u32 = 2;
            const FILE_SHARE_DELETE: u32 = 4;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            const PAGE_READWRITE: u32 = 0x04;

            let path_ptr = put_cstr(&mut ctx, 0x2000, "mapped_tmp.bin");
            let hf = CreateFileA(
                &mut ctx,
                crate::Ptr::new(path_ptr),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                crate::Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                FILE_FLAG_DELETE_ON_CLOSE,
                0,
            );
            assert!(!hf.is_invalid());
            let host_path = dir.join("mapped_tmp.bin");
            assert!(host_path.exists());

            // Write 4 bytes so the file is non-empty and mappable.
            ctx.memory.write::<u32>(0x2100, 0x1234_5678);
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    hf.to_raw(),
                    crate::Ptr::new(0x2100),
                    4,
                    crate::Ptr::new(0x2110),
                    crate::Ptr::new(0),
                ),
                0
            );

            // Create two mappings referencing the file, then close the file handle.
            let m1 = CreateFileMappingA(&mut ctx, hf, 0, PAGE_READWRITE, 0, 4, 0);
            assert!(!m1.is_null());
            let m2 = CreateFileMappingA(&mut ctx, hf, 0, PAGE_READWRITE, 0, 4, 0);
            assert!(!m2.is_null());

            assert!(CloseHandle(&mut ctx, hf));
            assert!(
                host_path.exists(),
                "DELETE_ON_CLOSE file must stay on disk while mappings are still open"
            );

            // Closing the first mapping still leaves m2 holding the file.
            assert!(CloseHandle(&mut ctx, m1));
            assert!(
                host_path.exists(),
                "DELETE_ON_CLOSE file must stay on disk while second mapping is open"
            );

            // Closing the last mapping releases the kept file and deletes it.
            assert!(CloseHandle(&mut ctx, m2));
            assert!(
                !host_path.exists(),
                "DELETE_ON_CLOSE file must be deleted when last mapping closes"
            );

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
