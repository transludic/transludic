//! pe-interp's image mapping (parse_pe): which section bytes land in the image.

include!("../../../tc/src/exe_tests_pe_fixture.rs");

/// Issue 1903 and its review, as tc's exe_tests_pe.rs: the fixture's sections as Wine maps them
/// (check_fixture_sections), with Wine's 0x200-byte sector rounding of the file range (.odd).
/// rct2demo's unpacked rct2.exe has .rdata/.data flagged UNINITIALIZED_DATA only, and read
/// DirectDrawCreateEx's IID as zeros (DDERR_INVALIDPARAMS, then a call through NULL).
#[test]
fn section_raw_data_as_wine_maps_it() {
    let pe = super::parse_pe("t.exe".into(), "t.exe".into(), &pe_with_flagged_sections()).unwrap();
    assert_eq!(pe.preferred, 0x40_0000);
    assert_eq!(pe.image.len(), 0x1_0000);
    check_fixture_sections(&|va, len| pe.image[va as usize..][..len].to_vec());
}

/// Wine (dlls/ntdll/unix/virtual.c map_image_into_view) fails the load of an image with a
/// section past SizeOfImage (.far, .over) or raw data past the file's end (.trunc, .past).
#[test]
fn bad_section_fails_the_load() {
    for name in BAD_SECTIONS {
        let r = super::parse_pe("t.exe".into(), "t.exe".into(), &pe_with_bad_section(name));
        let e = r
            .err()
            .unwrap_or_else(|| panic!("{name}: the image loaded"));
        assert!(
            e.contains(name) && e.contains("Wine refuses"),
            "{name}: {e}"
        );
    }
}
