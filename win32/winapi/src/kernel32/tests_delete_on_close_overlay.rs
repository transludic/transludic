// Wine: dlls/kernelbase/file.c DeleteFileW, server/fd.c unlink_closed_fd
use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// C4: With THESEUS_OVERLAY set, closing a FILE_FLAG_DELETE_ON_CLOSE handle to a file that exists
/// in both the game folder and the overlay must remove the real copy underneath (just like
/// DeleteFile / wide::delete_file) as well as whiting it out, without touching the shared overlay.
#[test]
fn delete_on_close_with_overlay_removes_real_copy() {
    in_own_process(
        concat!(
            module_path!(),
            "::delete_on_close_with_overlay_removes_real_copy"
        ),
        || {
            let root = std::env::temp_dir().join(format!("winapi-docov-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("Save")).unwrap();
            std::fs::create_dir_all(root.join("ov").join("Save")).unwrap();
            let real_file = root.join("Save").join("both.dat");
            let ov_file = root.join("ov").join("Save").join("both.dat");
            std::fs::write(&real_file, b"real-data").unwrap();
            std::fs::write(&ov_file, b"overlay-data").unwrap();

            std::env::set_current_dir(&root).unwrap();
            // SAFETY: single-threaded isolated test process before kernel32 reads THESEUS_OVERLAY.
            unsafe { std::env::set_var("THESEUS_OVERLAY", "ov") };

            let mut ctx = context();
            init_state(0x40_0000, 0..0);

            const GENERIC_READ: u32 = 0x8000_0000;
            const FILE_SHARE_READ: u32 = 1;
            const FILE_SHARE_DELETE: u32 = 4;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;

            let p = put_cstr(&mut ctx, 0x2000, "Save\\both.dat");
            let h = CreateFileA(
                &mut ctx,
                crate::Ptr::new(p),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                FILE_FLAG_DELETE_ON_CLOSE,
                0,
            );
            assert!(!h.is_invalid(), "CreateFileA failed: {}", last_error());
            assert!(CloseHandle(&mut ctx, h));

            // Real copy must be deleted, shared overlay untouched, and path whited out.
            assert!(
                !real_file.exists(),
                "underlying real copy must be removed on DELETE_ON_CLOSE"
            );
            assert!(ov_file.exists(), "shared overlay file must remain intact");
            assert_eq!(
                GetFileAttributesA(&mut ctx, crate::Ptr::new(p)),
                u32::MAX,
                "deleted file must no longer be visible through overlay"
            );

            let _ = std::fs::remove_dir_all(&root);
        },
    );
}
