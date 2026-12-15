//! tc's PE loader (exe::load_pe): which section bytes land in the image.

use crate::{Module, exe::load_exe_at, memory::Memory};

include!("exe_tests_pe_fixture.rs");

/// Issues 1903 and its review: the fixture's sections as Wine maps them
/// (check_fixture_sections). tc mapped raw data for CODE / INITIALIZED_DATA sections only, so an
/// unpacked exe whose .rdata and .data carry just UNINITIALIZED_DATA (rct2demo) read zeros for
/// its constants (DirectDrawCreateEx's IID).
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
