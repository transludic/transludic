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

/// Issue 3645: --layout's image of a module follows the same rules (check_fixture_sections). It
/// copied the file's start into a .bss with a raw size and file offset 0, as Watcom's linker
/// writes it (nocturne.exe: 0x29af800 bytes, more than the file has), or panicked.
#[test]
fn layout_image_has_the_sections_as_the_loader_maps_them() {
    let image = |f: &[u8]| {
        let exe::Parse::PE(pe) = exe::parse(f).unwrap() else {
            panic!("not a PE file");
        };
        crate::layout::map_image(f, &pe)
    };
    let check = |f: &[u8]| {
        let img = image(f).unwrap();
        check_fixture_sections(&|va, len| img[va as usize..][..len].to_vec());
    };
    let mut f = pe_with_flagged_sections();
    check(&f);
    // .bss, the second section, with more raw data than the file has.
    let bss = 0x40 + 24 + 0xe0 + 40;
    assert_eq!(&f[bss..bss + 4], b".bss");
    f[bss + 16..bss + 20].copy_from_slice(&0x29a_f800u32.to_le_bytes());
    check(&f);
    for name in BAD_SECTIONS {
        let e = image(&pe_with_bad_section(name))
            .err()
            .unwrap_or_else(|| panic!("{name}: the image was read"));
        assert!(format!("{e:#}").contains(name), "{name}: {e:#}");
    }
}

/// Issue 3633: a DLL without a code section and without an entry point (only resources or data)
/// is refused with a message that names its sections; tc panicked on it.
#[test]
fn file_without_code_is_refused() {
    let mut f = pe_with_flagged_sections();
    let set = |f: &mut Vec<u8>, at: usize, v: u32| f[at..at + 4].copy_from_slice(&v.to_le_bytes());
    // .text, the third section, is initialized data; AddressOfEntryPoint is 0; a DLL.
    let text = 0x40 + 24 + 0xe0 + 2 * 40;
    assert_eq!(&f[text..text + 5], b".text");
    set(&mut f, text + 36, 0x4000_0040);
    set(&mut f, 0x40 + 24 + 16, 0);
    f[0x40 + 22..0x40 + 24].copy_from_slice(&0x2103u16.to_le_bytes());
    let e = load_exe_at(&mut Memory::default(), f, None, None)
        .err()
        .expect("a file without code loaded");
    let e = format!("{e:#}");
    assert!(
        e.contains("marked as code") && e.contains(".rdata, .bss, .text, .big, .odd, .tail"),
        "{e}"
    );
}
