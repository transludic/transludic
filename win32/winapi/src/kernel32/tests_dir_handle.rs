//! Tests for NtQueryObject(ObjectBasicInformation) and PEB CurrentDirectory.Handle (A1-20).

use super::*;
use crate::test_util::{context, in_own_process};

const FILE_TRAVERSE_SYNCHRONIZE: u32 = 0x0010_0020;

#[test]
fn peb_current_directory_handle_has_traverse_synchronize() {
    in_own_process(
        concat!(
            module_path!(),
            "::peb_current_directory_handle_has_traverse_synchronize"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x400_0000);
            let _dir = super::test_tmpdir::fresh_dir("winapi-cwdhandle");
            {
                let mut m = super::mappings();
                m.set_limit(0x400_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            init_state(0x40_0000, 0..0);
            lock().init_process(&mut ctx);

            let h = super::cwd_handle();
            assert_ne!(h, 0);
            let info = 0x2000;
            let used = 0x2080;
            assert_eq!(
                crate::ntdll::NtQueryObject(
                    &mut ctx,
                    crate::HANDLE::from_raw(h),
                    0,
                    info,
                    56,
                    used
                ),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(used), 56);
            assert_eq!(ctx.memory.read::<u32>(info + 4), FILE_TRAVERSE_SYNCHRONIZE);
            // Too small buffer fails with STATUS_INFO_LENGTH_MISMATCH.
            assert_eq!(
                crate::ntdll::NtQueryObject(
                    &mut ctx,
                    crate::HANDLE::from_raw(h),
                    0,
                    info,
                    16,
                    used
                ),
                0xc000_0004
            );
        },
    );
}
