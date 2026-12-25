use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

#[test]
fn nul_device_and_delete_on_close() {
    in_own_process(
        concat!(module_path!(), "::nul_device_and_delete_on_close"),
        || {
            let mut ctx = context();
            init_state(0x10_0000, 0..0);
            let dir = std::env::temp_dir().join(format!("winapi-nul-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();

            for spelling in ["NUL", "nul:", "\\\\.\\NUL", "//./nul", "C:\\nul"] {
                let p = put_cstr(&mut ctx, 0x2000, spelling);
                let h = CreateFileA(
                    &mut ctx,
                    crate::Ptr::new(p),
                    0xc000_0000,
                    3,
                    crate::Ptr::new(0),
                    Ok(CreationDisposition::OPEN_EXISTING),
                    0,
                    0,
                );
                assert!(!h.is_invalid(), "{spelling} should open");
                assert_eq!(GetFileType(&mut ctx, h.to_raw()), 2, "FILE_TYPE_CHAR");

                // Write discards all bytes and reports full count.
                let buf = put_cstr(&mut ctx, 0x2100, "discard me");
                let written = 0x2200;
                assert_eq!(
                    WriteFile(
                        &mut ctx,
                        h.to_raw(),
                        crate::Ptr::new(buf),
                        10,
                        crate::Ptr::new(written),
                        crate::Ptr::new(0),
                    ),
                    1
                );
                assert_eq!(ctx.memory.read::<u32>(written), 10);

                // Read returns EOF (0 bytes, TRUE).
                let read = 0x2204;
                ctx.memory.write::<u32>(read, 99);
                assert!(ReadFile(
                    &mut ctx,
                    h,
                    crate::Ptr::new(0x2300),
                    16,
                    crate::Ptr::new(read),
                    crate::Ptr::new(0),
                ));
                assert_eq!(ctx.memory.read::<u32>(read), 0);
                assert_eq!(GetFileSize(&mut ctx, h, crate::Ptr::new(0)), 0);
                assert_eq!(
                    SetFilePointer(
                        &mut ctx,
                        h,
                        0,
                        crate::Ptr::new(0),
                        Ok(MoveMethod::FILE_BEGIN)
                    ),
                    0
                );
                assert!(FlushFileBuffers(&mut ctx, h));
                assert!(CloseHandle(&mut ctx, h));
            }

            // FILE_FLAG_DELETE_ON_CLOSE unlinks the file when the last handle closes.
            let fp = put_cstr(&mut ctx, 0x2000, "temp_del.txt");
            let h = CreateFileA(
                &mut ctx,
                crate::Ptr::new(fp),
                0xc000_0000,
                7,
                crate::Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x0400_0000, // FILE_FLAG_DELETE_ON_CLOSE
                0,
            );
            assert!(!h.is_invalid());
            assert!(dir.join("temp_del.txt").exists());
            assert!(CloseHandle(&mut ctx, h));
            assert!(!dir.join("temp_del.txt").exists());

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
