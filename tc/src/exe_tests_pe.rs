//! tc's PE loader (exe::load_pe): which section bytes land in the image.

use crate::{Module, exe::load_exe_at, memory::Memory};

include!("exe_tests_pe_fixture.rs");

/// Issue 1903. Expected from Wine (dlls/ntdll/unix/virtual.c map_image_into_view), the
/// behaviour of Windows' loader: a section's raw data is mapped whatever its IMAGE_SCN_CNT_*
/// flags say; only a section without a file offset or raw size is left zero. tc mapped raw data
/// for CODE / INITIALIZED_DATA sections only, so an unpacked exe whose .rdata and .data carry
/// just UNINITIALIZED_DATA (rct2demo) read zeros for its constants (DirectDrawCreateEx's IID).
#[test]
fn section_raw_data_ignores_content_flags() {
    let pattern = pattern();
    let mut mem = Memory::default();
    let Module::Windows(m) =
        load_exe_at(&mut mem, pe_with_flagged_sections(&pattern), None, None).unwrap()
    else {
        panic!("not a Windows module");
    };
    assert_eq!(m.image_base, 0x40_0000);
    assert_eq!(mem.slice(0x40_1000, 0x200), &pattern[..]);
    // No file offset: nothing is read (not the file's headers at offset 0).
    assert_eq!(mem.slice(0x40_2000, 0x100), &[0u8; 0x100][..]);
}
