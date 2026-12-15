//! pe-interp's image mapping (parse_pe): which section bytes land in the image.

include!("../../../tc/src/exe_tests_pe_fixture.rs");

/// Issue 1903 and its review, as tc's exe_tests_pe.rs: the fixture's sections as Wine maps them
/// (check_fixture_sections). rct2demo's unpacked rct2.exe has .rdata/.data flagged
/// UNINITIALIZED_DATA only, and read DirectDrawCreateEx's IID as zeros (DDERR_INVALIDPARAMS,
/// then a call through NULL). The fixture's `.far` section lies past SizeOfImage: it is skipped,
/// without a panic.
#[test]
fn section_raw_data_as_wine_maps_it() {
    let pe = super::parse_pe("t.exe".into(), "t.exe".into(), &pe_with_flagged_sections()).unwrap();
    assert_eq!(pe.preferred, 0x40_0000);
    assert_eq!(pe.image.len(), 0xe000);
    check_fixture_sections(&|va, len| pe.image[va as usize..][..len].to_vec());
}
