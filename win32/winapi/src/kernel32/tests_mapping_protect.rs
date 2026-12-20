//! CreateFileMapping's protection check (Wine's kernel32 tests virtual.c 4216-4220, which pass on
//! Windows: PAGE_EXECUTE must fail with ERROR_INVALID_PARAMETER; Wine kernelbase/sync.c
//! CreateFileMappingW accepts only read-only, write-copy, read-write and their execute forms,
//! with the SEC_* flags taken off).

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn file_mapping_protection_is_checked() {
    in_own_process(
        concat!(module_path!(), "::file_mapping_protection_is_checked"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            mappings().set_limit(0x40_0000);
            super::osversion::set_for_test(super::osversion::by_name("winxp"));
            let paging = crate::HANDLE::invalid();
            for bad in [0x10u32, 0x01, 0x06, 0x10 | 0x0800_0000, 0] {
                set_last_error(0xdeadbeef);
                let m = CreateFileMappingA(&mut ctx, paging, 0, bad, 0, 0x1000, 0);
                assert!(m.is_null(), "protect {bad:#x}");
                assert_eq!(last_error(), 87, "protect {bad:#x}");
            }
            for good in [0x02u32, 0x04, 0x08, 0x20, 0x40, 0x80, 0x04 | 0x0800_0000] {
                let m = CreateFileMappingA(&mut ctx, paging, 0, good, 0, 0x1000, 0);
                assert!(!m.is_null(), "protect {good:#x}: error {}", last_error());
            }
            // On a Windows 9x version 0 is read-only (Wine's "Win9x compatibility").
            super::osversion::set_for_test(super::osversion::by_name("win98"));
            let m = CreateFileMappingA(&mut ctx, paging, 0, 0, 0, 0x1000, 0);
            assert!(!m.is_null(), "protect 0 on win98: error {}", last_error());
        },
    );
}
