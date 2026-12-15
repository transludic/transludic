//! pe-interp's image mapping (parse_pe): which section bytes land in the image.

include!("../../../tc/src/exe_tests_pe_fixture.rs");

/// Issue 1903, as tc's exe_tests_pe.rs. Expected from Wine (dlls/ntdll/unix/virtual.c
/// map_image_into_view), the behaviour of Windows' loader: a section's raw data is mapped
/// whatever its IMAGE_SCN_CNT_* flags say; only a section without a file offset or raw size is
/// left zero. rct2demo's unpacked rct2.exe has .rdata/.data flagged UNINITIALIZED_DATA only, and
/// read DirectDrawCreateEx's IID as zeros (DDERR_INVALIDPARAMS, then a call through NULL).
#[test]
fn section_raw_data_ignores_content_flags() {
    let pattern = pattern();
    let pe = super::parse_pe(
        "t.exe".into(),
        "t.exe".into(),
        &pe_with_flagged_sections(&pattern),
    )
    .unwrap();
    assert_eq!(pe.preferred, 0x40_0000);
    assert_eq!(&pe.image[0x1000..0x1200], &pattern[..]);
    // No file offset: nothing is read (not the file's headers at offset 0).
    assert_eq!(&pe.image[0x2000..0x2100], &[0u8; 0x100][..]);
}
