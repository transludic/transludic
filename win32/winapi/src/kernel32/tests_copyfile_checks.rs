use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

#[test]
fn copy_file_null_sharing_and_mapped_dest() {
    in_own_process(
        concat!(module_path!(), "::copy_file_null_sharing_and_mapped_dest"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let dir = std::env::temp_dir().join(format!("winapi-copyfile-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("src.txt"), b"hello").unwrap();
            std::fs::write(dir.join("dst.txt"), b"world").unwrap();
            std::env::set_current_dir(&dir).unwrap();

            let src_a = put_cstr(&mut ctx, 0x2000, "src.txt");
            let dst_a = put_cstr(&mut ctx, 0x2100, "dst.txt");
            let p = crate::Ptr::<u8>::new;

            // NULL checks -> ERROR_PATH_NOT_FOUND (3).
            assert!(!CopyFileA(&mut ctx, p(0), p(dst_a), true));
            assert_eq!(last_error(), 3);
            assert!(!CopyFileA(&mut ctx, p(src_a), p(0), true));
            assert_eq!(last_error(), 3);

            // Read-locked source (GENERIC_READ, FILE_SHARE_WRITE) -> ERROR_SHARING_VIOLATION (32).
            let h = CreateFileA(
                &mut ctx,
                p(src_a),
                0x8000_0000,
                2,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_invalid());
            assert!(!CopyFileA(&mut ctx, p(src_a), p(dst_a), false));
            assert_eq!(last_error(), 32);
            assert!(CloseHandle(&mut ctx, h));

            // DELETE-locked dest (DELETE, FILE_SHARE_READ|WRITE|DELETE) -> ERROR_SHARING_VIOLATION (32).
            let h = CreateFileA(
                &mut ctx,
                p(dst_a),
                0x0001_0000,
                7,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_invalid());
            assert!(!CopyFileA(&mut ctx, p(src_a), p(dst_a), false));
            assert_eq!(last_error(), 32);
            assert!(CloseHandle(&mut ctx, h));

            // Mapped dest opened with FILE_SHARE_READ|FILE_SHARE_WRITE -> ERROR_USER_MAPPED_FILE (1224).
            let h = CreateFileA(
                &mut ctx,
                p(dst_a),
                0x8000_0000,
                3,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_invalid());
            let map = CreateFileMappingA(&mut ctx, h, 0, 0x02, 0, 0, 0);
            assert!(!map.is_null());
            assert!(!CopyFileA(&mut ctx, p(src_a), p(dst_a), false));
            assert_eq!(last_error(), 1224);
            assert!(CloseHandle(&mut ctx, map));
            assert!(CloseHandle(&mut ctx, h));

            // After closing mapping & handle, copy succeeds.
            assert!(CopyFileA(&mut ctx, p(src_a), p(dst_a), false));
            assert_eq!(std::fs::read(dir.join("dst.txt")).unwrap(), b"hello");

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
