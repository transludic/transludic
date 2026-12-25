//! Tests for GetLongPathNameA/W NULL buffer guard and \\?\ / MAX_PATH checks (A1-09).

use super::*;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + (i as u32) * 2, u);
    }
}

#[test]
fn get_long_path_null_buf_and_long_prefix_limits() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_long_path_null_buf_and_long_prefix_limits"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            ctx.memory.null_page = false;
            let dir = super::test_tmpdir::fresh_dir("winapi-pathlong");
            std::fs::write(dir.join("longfilename.txt"), b"ok").unwrap();
            init_state(0x40_0000, 0..0);

            // NULL buffer with nonzero size must return required length without writing to addr 0.
            ctx.memory.write::<u32>(0, 0x1122_3344);
            put_a(&mut ctx, 0x2000, "\\\\?\\C:\\longfilename.txt");
            let n = GetLongPathNameA(&mut ctx, 0x2000, 0, 260);
            assert_eq!(n, "\\\\?\\C:\\longfilename.txt".len() as u32 + 1);
            assert_eq!(ctx.memory.read::<u32>(0), 0x1122_3344);

            // Missing \\?\ path returns 0 with ERROR_FILE_NOT_FOUND (2), not the unwalked input.
            let seg = "X".repeat(160);
            let long_dir = format!("C:\\{seg}");
            let long_file = format!("{long_dir}\\{seg}");
            let prefixed_dir = format!("\\\\?\\{long_dir}");
            let prefixed_file = format!("\\\\?\\{long_file}");

            put_w(&mut ctx, 0x3000, &prefixed_dir);
            assert!(CreateDirectoryW(&mut ctx, crate::Ptr::new(0x3000), 0));

            // Over-MAX_PATH without \\?\ -> ERROR_PATH_NOT_FOUND (3).
            put_w(&mut ctx, 0x3000, &long_file);
            set_last_error(0xdead_beef);
            assert_eq!(GetLongPathNameW(&mut ctx, 0x3000, 0, 0), 0);
            assert_eq!(last_error(), 3);

            // Over-MAX_PATH WITH \\?\ when file does not exist -> ERROR_FILE_NOT_FOUND (2).
            put_w(&mut ctx, 0x3000, &prefixed_file);
            set_last_error(0xdead_beef);
            assert_eq!(GetLongPathNameW(&mut ctx, 0x3000, 0, 0), 0);
            assert_eq!(last_error(), 2);

            // Once created, WITH \\?\ succeeds and without \\?\ still fails with ERROR_PATH_NOT_FOUND.
            std::fs::write(dir.join(&seg).join(&seg), b"hi").unwrap();
            assert_eq!(
                GetLongPathNameW(&mut ctx, 0x3000, 0, 0),
                prefixed_file.len() as u32 + 1
            );
            put_w(&mut ctx, 0x3000, &long_file);
            set_last_error(0xdead_beef);
            assert_eq!(GetLongPathNameW(&mut ctx, 0x3000, 0, 0), 0);
            assert_eq!(last_error(), 3);
        },
    );
}
