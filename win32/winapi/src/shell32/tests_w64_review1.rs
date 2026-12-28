//! SHGetFileInfo for a 64-bit program: hIcon is written whole whatever it held, and a
//! structure in the null page is refused (ticket 3574). Recording:
//! testdata/w64_review1.w64.wine.txt, whose rows the tests name.
#![cfg(feature = "x64")]

use runtime::Context;

use super::*;
use crate::test_util::{call_win64, in_own_process};

const PATH: u32 = 0x1_0000;
const INFO: u32 = 0x1_1000;
const FILE_ATTRIBUTE_DIRECTORY: u64 = 0x10;
const SHGFI_USEFILEATTRIBUTES: u64 = 0x10;
const SHGFI_ICON: u64 = 0x100;
const SHGFI_DISPLAYNAME: u64 = 0x200;
/// sizeof(SHFILEINFOA) in a 64-bit program.
const SIZE: u32 = 360;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        PATH,
        b"C:\\windows\0"
    ));
    ctx
}

/// SHGetFileInfoA of the directory by its attributes: what it returned.
fn file_info(ctx: &mut Context, psfi: u32, flags: u64) -> u32 {
    let args = [
        PATH.into(),
        FILE_ATTRIBUTE_DIRECTORY,
        psfi.into(),
        SIZE.into(),
        SHGFI_USEFILEATTRIBUTES | flags,
    ];
    call_win64(ctx, SHGetFileInfoA_win64, &args) as u32
}

/// Row "icon, cb 360: 1, hIcon written, upper half 0". The lower half already holding the icon
/// must not keep the upper one from being written.
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit))
#[test]
fn hicon_is_written_whole_over_the_same_lower_half_64() {
    in_own_process(
        concat!(
            module_path!(),
            "::hicon_is_written_whole_over_the_same_lower_half_64"
        ),
        || {
            let mut ctx = setup();
            // The icon, which has to be the same in every call for the last one to say anything.
            let mut icons = [0u64; 2];
            for icon in &mut icons {
                assert!(crate::guest::fill(
                    &mut ctx.memory,
                    INFO,
                    SIZE as usize,
                    0xcc
                ));
                assert_eq!(file_info(&mut ctx, INFO, SHGFI_ICON), 1);
                *icon = ctx.memory.read::<u64>(INFO);
            }
            let [first, second] = icons;
            assert_eq!(first, second, "another icon each time: no test");
            assert!(first != 0 && first >> 32 == 0, "{first:#x}");

            let stale = 0xcccc_cccc_0000_0000 | first;
            ctx.memory.write::<u64>(INFO, stale);
            assert_eq!(file_info(&mut ctx, INFO, SHGFI_ICON), 1);
            let icon = ctx.memory.read::<u64>(INFO);
            assert_eq!(icon, first, "{icon:#x}");
        },
    );
}

/// No program has a structure in the first 4 KB (Windows faults there): a 64-bit program's is
/// refused as a 32-bit program's is, and nothing is written.
// provenance: clean (robustness (no recording: the access faults); a 32-bit program gets the same)
#[test]
fn file_info_in_the_null_page_is_refused_64() {
    in_own_process(
        concat!(module_path!(), "::file_info_in_the_null_page_is_refused_64"),
        || {
            let mut ctx = setup();
            const LOW: u32 = 0x100;
            // (fill and write_user refuse the null page; write_bytes doesn't.)
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                LOW,
                &[0xcc; SIZE as usize]
            ));
            let got = file_info(&mut ctx, LOW, SHGFI_DISPLAYNAME);
            let untouched = crate::guest::bytes(&ctx.memory, LOW, SIZE as usize)
                .is_some_and(|b| b.iter().all(|&b| b == 0xcc));
            assert!(untouched, "written to the null page");
            assert_eq!(got, 0);
        },
    );
}
