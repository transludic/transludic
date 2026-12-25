//! Tests for latching `want_data` on Watch in ReadDirectoryChangesW (A1-19, change.c:711-712).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const STATUS_NOTIFY_ENUM_DIR: u32 = 0x10c;
const FILE_LIST_DIRECTORY: u32 = 1;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x2;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn null_buffer_first_call_latches_want_data_false() {
    in_own_process(
        concat!(
            module_path!(),
            "::null_buffer_first_call_latches_want_data_false"
        ),
        || {
            let mut ctx = context();
            let _dir = super::test_tmpdir::fresh_dir("winapi-dirlatch");
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, "C:\\watchdir");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2000), 0));

            let hdir = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                FILE_LIST_DIRECTORY,
                7,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                0,
            );
            assert!(!hdir.is_invalid());
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let ov = 0x2400;
            for off in (0..20).step_by(4) {
                ctx.memory.write::<u32>(ov + off, 0);
            }
            ctx.memory.write::<u32>(ov + 16, ev.to_raw());

            // First call with NULL buffer and 0 length latches want_data = false.
            assert!(ReadDirectoryChangesW(
                &mut ctx,
                hdir,
                0,
                0,
                false,
                FILE_NOTIFY_CHANGE_DIR_NAME,
                0,
                ov,
                0,
            ));
            put_a(&mut ctx, 0x2100, "C:\\watchdir\\sub");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2100), 0));
            assert_eq!(ctx.memory.read::<u32>(ov), STATUS_NOTIFY_ENUM_DIR);
            assert_eq!(ctx.memory.read::<u32>(ov + 4), 0);

            // Second call WITH a buffer still reports STATUS_NOTIFY_ENUM_DIR and 0 bytes.
            let buf = 0x3000;
            ctx.memory.write::<u32>(buf, 0);
            ctx.memory.write::<u32>(ov, 0);
            ctx.memory.write::<u32>(ov + 4, 0);
            assert!(ReadDirectoryChangesW(
                &mut ctx,
                hdir,
                buf,
                0x1000,
                false,
                FILE_NOTIFY_CHANGE_DIR_NAME,
                0,
                ov,
                0,
            ));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2100)));
            assert_eq!(ctx.memory.read::<u32>(ov), STATUS_NOTIFY_ENUM_DIR);
            assert_eq!(ctx.memory.read::<u32>(ov + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(buf), 0);

            assert!(CloseHandle(&mut ctx, ev));
            assert!(CloseHandle(&mut ctx, hdir));
        },
    );
}
