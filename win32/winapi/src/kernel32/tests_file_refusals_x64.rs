//! The file refusals from 64-bit code (tests_file_refusals.rs has the rules).
// Expected values: Wine's dlls/kernel32/tests/file.c test_move_file 6543-6547 and 6562-6569,
// test_DeleteFileW 1965-1966; replacing a mapped file from tools/wineprobe/file_mapped.wine.txt.

use super::test_tmpdir::fresh_dir;
use super::*;
use crate::test_util::{call_win64, context, in_own_process};
use runtime::Context;

const FROM: u32 = 0x2000;
const TO: u32 = 0x3000;

fn put(ctx: &mut Context, addr: u32, name: &str) -> u64 {
    for (i, b) in name.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    u64::from(addr)
}

#[test]
fn an_open_file_is_neither_deleted_nor_moved() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_open_file_is_neither_deleted_nor_moved"
        ),
        || {
            let dir = fresh_dir("winapi-refuse64");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write("held", b"held").unwrap();
            let name = put(&mut ctx, FROM, "held");
            // GENERIC_READ, FILE_SHARE_READ, no attributes, OPEN_EXISTING.
            let h = call_win64(
                &mut ctx,
                CreateFileA_win64,
                &[name, 0x8000_0000, 1, 0, 3, 0x80, 0],
            );
            assert_ne!(h as u32, u32::MAX);
            let name = put(&mut ctx, FROM, "held");
            assert_eq!(call_win64(&mut ctx, DeleteFileA_win64, &[name]) as u32, 0);
            assert_eq!(GetLastError(&mut ctx), 32);
            let to = put(&mut ctx, TO, "moved");
            assert_eq!(call_win64(&mut ctx, MoveFileA_win64, &[name, to]) as u32, 0);
            assert_eq!(GetLastError(&mut ctx), 32);
            assert_eq!(std::fs::read("held").unwrap(), b"held");
            assert_eq!(call_win64(&mut ctx, DeleteFileW_win64, &[0]) as u32, 0);
            assert_eq!(GetLastError(&mut ctx), 3);
            assert_eq!(call_win64(&mut ctx, CloseHandle_win64, &[h]) as u32, 1);
            let name = put(&mut ctx, FROM, "held");
            assert_eq!(call_win64(&mut ctx, DeleteFileA_win64, &[name]) as u32, 1);
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(dir);
        },
    );
}

#[test]
fn a_data_mapped_file_is_not_replaced() {
    in_own_process(
        concat!(module_path!(), "::a_data_mapped_file_is_not_replaced"),
        || {
            let dir = fresh_dir("winapi-refuse-mapped64");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write("mapped", b"mapped").unwrap();
            std::fs::write("other", b"other").unwrap();
            let name = put(&mut ctx, FROM, "mapped");
            // GENERIC_READ, FILE_SHARE_READ, no attributes, OPEN_EXISTING.
            let h = call_win64(
                &mut ctx,
                CreateFileA_win64,
                &[name, 0x8000_0000, 1, 0, 3, 0x80, 0],
            );
            // PAGE_READONLY; the mapping outlives the handle.
            let m = call_win64(&mut ctx, CreateFileMappingA_win64, &[h, 0, 2, 0, 0, 0]);
            assert_ne!(m as u32, 0);
            assert_eq!(call_win64(&mut ctx, CloseHandle_win64, &[h]) as u32, 1);
            let (from, to) = (put(&mut ctx, FROM, "other"), put(&mut ctx, TO, "mapped"));
            // MOVEFILE_REPLACE_EXISTING.
            assert_eq!(
                call_win64(&mut ctx, MoveFileExA_win64, &[from, to, 1]) as u32,
                0
            );
            assert_eq!(GetLastError(&mut ctx), 5);
            assert_eq!(std::fs::read("mapped").unwrap(), b"mapped");
            assert_eq!(call_win64(&mut ctx, CloseHandle_win64, &[m]) as u32, 1);
            assert_eq!(
                call_win64(&mut ctx, MoveFileExA_win64, &[from, to, 1]) as u32,
                1
            );
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(dir);
        },
    );
}
