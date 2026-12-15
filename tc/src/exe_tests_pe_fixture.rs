// The PE fixture of tc's exe_tests_pe.rs, also include!d by win32/pe-interp's tests_sections.rs.

/// Bytes that are never all zero, different for each `seed`.
fn pattern(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed) | 1)
        .collect()
}

/// A PE32 exe at 0x400000, SectionAlignment 0x2000 (above a page), SizeOfImage 0xe001, headers
/// 0x400 bytes, no directories, 0x3b00 bytes long (not a whole number of 0x200-byte sectors).
/// Its sections (file offset, raw size, VA, VirtualSize, flags):
/// - `.rdata` (0x400, 0x200, 0x2000, 0x200), IMAGE_SCN_CNT_UNINITIALIZED_DATA | MEM_READ
///   (0x40000080) only: `pattern(1, 0x200)`. An unpacked dump keeps a packer's flags like these
///   (rct2demo's rct2.exe, issue 1903).
/// - `.bss` (none, 0x200, 0x4000, 0x100): a raw size but no file offset.
/// - `.text` (0x600, 0x200, 0x6000, 1): a `ret`, the entry point.
/// - `.big` (0x800, 0x3000, 0x8000, 0x800): `pattern(2, 0x3000)`, raw data past the mapped size
///   (0x800 rounded to the 0x2000 alignment, where a page rounding would give 0x1000).
/// - `.odd` (0x3810, 0x1f8, 0xc000, 0x400): a file offset and raw size off the 0x200 sectors,
///   over `pattern(3, 0x300)` at 0x3800, up to the file's end.
/// - `.tail` (none, 0, 0xe000, 0x100): mapped up to 0x10000, inside SizeOfImage rounded up to
///   the section alignment (not to a page: 0xf000).
fn pe_with_flagged_sections() -> Vec<u8> {
    pe_fixture(None)
}

/// The fixture with one more section, one Wine's loader refuses (the whole image fails to load):
/// - `.far` (0x400, 0x200, 0x12000, 0x200): past SizeOfImage.
/// - `.over` (0x400, 0x200, 0xe000, 0x2001): starts inside SizeOfImage, its mapped size
///   (0x4000) ends past it.
/// - `.trunc` (0x3a00, 0x400, 0xe000, 0x200): raw data ending (0x3e00) past the file's last
///   sector (0x3c00).
/// - `.past` (0x3b00, 0x100, 0xe000, 0x200): a file offset at the file's end (its sector-rounded
///   data, 0x3a00..0x3c00, would fit).
fn pe_with_bad_section(name: &str) -> Vec<u8> {
    let sec: Sec = match name {
        ".far" => (b".far", 0x200, 0x1_2000, 0x200, 0x400, 0x4000_0040),
        ".over" => (b".over", 0x2001, 0xe000, 0x200, 0x400, 0x4000_0040),
        ".trunc" => (b".trunc", 0x200, 0xe000, 0x400, 0x3a00, 0x4000_0040),
        ".past" => (b".past", 0x200, 0xe000, 0x100, 0x3b00, 0x4000_0040),
        _ => panic!("no bad section {name}"),
    };
    pe_fixture(Some(sec))
}

/// The bad sections of pe_with_bad_section.
const BAD_SECTIONS: [&str; 4] = [".far", ".over", ".trunc", ".past"];

/// (name, VirtualSize, VirtualAddress, SizeOfRawData, PointerToRawData, Characteristics)
type Sec = (&'static [u8], u32, u32, u32, u32, u32);

fn pe_fixture(extra: Option<Sec>) -> Vec<u8> {
    let mut f = vec![0u8; 0x3b00];
    f[0..2].copy_from_slice(b"MZ");
    f[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    let pe = 0x40;
    f[pe..pe + 4].copy_from_slice(b"PE\0\0");
    let w16 = |f: &mut Vec<u8>, at: usize, v: u16| f[at..at + 2].copy_from_slice(&v.to_le_bytes());
    let w32 = |f: &mut Vec<u8>, at: usize, v: u32| f[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let mut table: Vec<Sec> = vec![
        (b".rdata", 0x200, 0x2000, 0x200, 0x400, 0x4000_0080),
        (b".bss", 0x100, 0x4000, 0x200, 0, 0xc000_0080),
        (b".text", 0x1, 0x6000, 0x200, 0x600, 0x6000_0020),
        (b".big", 0x800, 0x8000, 0x3000, 0x800, 0x4000_0040),
        (b".odd", 0x400, 0xc000, 0x1f8, 0x3810, 0x4000_0040),
        (b".tail", 0x100, 0xe000, 0, 0, 0xc000_0080),
    ];
    table.extend(extra);
    w16(&mut f, pe + 4, 0x14c); // i386
    w16(&mut f, pe + 6, table.len() as u16);
    w16(&mut f, pe + 20, 0xe0); // optional header size
    w16(&mut f, pe + 22, 0x0103); // relocs stripped, executable, 32-bit
    let opt = pe + 24;
    w16(&mut f, opt, 0x10b);
    w32(&mut f, opt + 16, 0x6000); // entry
    w32(&mut f, opt + 28, 0x40_0000); // ImageBase
    w32(&mut f, opt + 32, 0x2000); // SectionAlignment
    w32(&mut f, opt + 36, 0x200); // FileAlignment
    w16(&mut f, opt + 40, 4); // OS version
    w16(&mut f, opt + 48, 4); // subsystem version
    w32(&mut f, opt + 56, 0xe001); // SizeOfImage
    w32(&mut f, opt + 60, 0x400); // SizeOfHeaders
    w16(&mut f, opt + 68, 2); // GUI
    w32(&mut f, opt + 72, 0x10_0000); // stack reserve
    w32(&mut f, opt + 76, 0x1000); // stack commit
    w32(&mut f, opt + 80, 0x10_0000); // heap reserve
    w32(&mut f, opt + 84, 0x1000); // heap commit
    w32(&mut f, opt + 92, 16); // NumberOfRvaAndSizes
    let sec = opt + 0xe0;
    for (k, (name, vsize, va, raw_size, raw_off, flags)) in table.into_iter().enumerate() {
        let s = sec + 40 * k;
        f[s..s + name.len()].copy_from_slice(name);
        w32(&mut f, s + 8, vsize);
        w32(&mut f, s + 12, va);
        w32(&mut f, s + 16, raw_size);
        w32(&mut f, s + 20, raw_off);
        w32(&mut f, s + 36, flags);
    }
    f[0x400..0x600].copy_from_slice(&pattern(1, 0x200));
    f[0x600] = 0xc3; // ret
    f[0x800..0x3800].copy_from_slice(&pattern(2, 0x3000));
    f[0x3800..0x3b00].copy_from_slice(&pattern(3, 0x300));
    f
}

/// What the fixture's sections hold once mapped, for `read(va, len)` of the image at its base.
/// Expected from Wine (dlls/ntdll/unix/virtual.c map_image_into_view, the behaviour of Windows'
/// loader): raw data is mapped whatever the IMAGE_SCN_CNT_* flags say (issue 1903), at most the
/// mapped size (VirtualSize rounded to max(SectionAlignment - 1, page mask) + 1), and nothing
/// for a section without a file offset. The file is read in 0x200-byte sectors whatever
/// FileAlignment says: from PointerToRawData rounded down, for the raw size plus that rounding,
/// rounded up; the part of the last sector past the file's end reads as zeros.
fn check_fixture_sections(read: &dyn Fn(u32, usize) -> Vec<u8>) {
    assert_eq!(read(0x2000, 0x200), pattern(1, 0x200), ".rdata");
    assert_eq!(read(0x4000, 0x100), vec![0; 0x100], ".bss");
    let big = pattern(2, 0x3000);
    // The first 0x2000 bytes (the alignment's rounding; a page's would stop at 0x1000)...
    assert_eq!(
        read(0x8000, 0x2000),
        big[..0x2000],
        ".big within its mapped size"
    );
    // ...and none past it.
    assert_eq!(
        read(0xa000, 0x1000),
        vec![0; 0x1000],
        ".big past its mapped size"
    );
    // .odd: file 0x3800..0x3c00 (0x3810 rounded down; 0x10 + 0x1f8 rounded up to 0x400), so
    // the 0x10 bytes before its file offset and the rest of its sectors, then zeros where the
    // file ends (0x3b00).
    assert_eq!(read(0xc000, 0x300), pattern(3, 0x300), ".odd, its sectors");
    assert_eq!(read(0xc300, 0xd00), vec![0; 0xd00], ".odd past the file");
}
