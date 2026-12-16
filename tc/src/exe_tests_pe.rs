//! tc's PE loader (exe::load_pe): which section bytes land in the image.

use crate::{Module, exe::load_exe_at, memory::Memory};

include!("exe_tests_pe_fixture.rs");

/// Issues 1903 and its review: the fixture's sections as Wine maps them
/// (check_fixture_sections), with Wine's 0x200-byte sector rounding of the file range (.odd).
/// tc mapped raw data for CODE / INITIALIZED_DATA sections only, so an unpacked exe whose
/// .rdata and .data carry just UNINITIALIZED_DATA (rct2demo) read zeros for its constants
/// (DirectDrawCreateEx's IID).
#[test]
fn section_raw_data_as_wine_maps_it() {
    let mut mem = Memory::default();
    let Module::Windows(m) = load_exe_at(&mut mem, pe_with_flagged_sections(), None, None).unwrap()
    else {
        panic!("not a Windows module");
    };
    assert_eq!(m.image_base, 0x40_0000);
    check_fixture_sections(&|va, len| mem.slice(0x40_0000 + va, len as u32).to_vec());
}

/// Wine (dlls/ntdll/unix/virtual.c map_image_into_view) fails the load of an image with a
/// section past SizeOfImage (.far, .over) or raw data past the file's end (.trunc, .past).
#[test]
fn bad_section_fails_the_load() {
    for name in BAD_SECTIONS {
        let mut mem = Memory::default();
        let r = load_exe_at(&mut mem, pe_with_bad_section(name), None, None);
        let e = r
            .err()
            .unwrap_or_else(|| panic!("{name}: the image loaded"));
        let e = format!("{e:#}");
        assert!(
            e.contains(name) && e.contains("Wine refuses"),
            "{name}: {e}"
        );
    }
}
