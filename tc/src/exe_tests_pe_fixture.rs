// The PE fixture of tc's exe_tests_pe.rs, also include!d by win32/pe-interp's tests_sections.rs.

/// A PE32 exe at 0x400000 (SizeOfImage 0x4000, no directories) with three sections:
/// `.rdata` at 0x1000, IMAGE_SCN_CNT_UNINITIALIZED_DATA | MEM_READ (0x40000080) only, whose raw
/// data (0x200 bytes at file offset 0x200) is `pattern`; and `.bss` at 0x2000 with a raw size but
/// no file offset (0xc0000080); and `.text` at 0x3000 (a `ret`, the entry point). An unpacked dump
/// keeps a packer's flags like `.rdata`'s (rct2demo's rct2.exe, issue 1903).
fn pe_with_flagged_sections(pattern: &[u8; 0x200]) -> Vec<u8> {
    let mut f = vec![0u8; 0x600];
    f[0..2].copy_from_slice(b"MZ");
    f[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    let pe = 0x40;
    f[pe..pe + 4].copy_from_slice(b"PE\0\0");
    let w16 = |f: &mut Vec<u8>, at: usize, v: u16| f[at..at + 2].copy_from_slice(&v.to_le_bytes());
    let w32 = |f: &mut Vec<u8>, at: usize, v: u32| f[at..at + 4].copy_from_slice(&v.to_le_bytes());
    w16(&mut f, pe + 4, 0x14c); // i386
    w16(&mut f, pe + 6, 3); // sections
    w16(&mut f, pe + 20, 0xe0); // optional header size
    w16(&mut f, pe + 22, 0x0103); // relocs stripped, executable, 32-bit
    let opt = pe + 24;
    w16(&mut f, opt, 0x10b);
    w32(&mut f, opt + 16, 0x3000); // entry
    w32(&mut f, opt + 28, 0x40_0000); // ImageBase
    w32(&mut f, opt + 32, 0x1000); // SectionAlignment
    w32(&mut f, opt + 36, 0x200); // FileAlignment
    w16(&mut f, opt + 40, 4); // OS version
    w16(&mut f, opt + 48, 4); // subsystem version
    w32(&mut f, opt + 56, 0x4000); // SizeOfImage
    w32(&mut f, opt + 60, 0x200); // SizeOfHeaders
    w16(&mut f, opt + 68, 2); // GUI
    w32(&mut f, opt + 72, 0x10_0000); // stack reserve
    w32(&mut f, opt + 76, 0x1000); // stack commit
    w32(&mut f, opt + 80, 0x10_0000); // heap reserve
    w32(&mut f, opt + 84, 0x1000); // heap commit
    w32(&mut f, opt + 92, 16); // NumberOfRvaAndSizes
    let sec = opt + 0xe0;
    // (name, VirtualSize, VirtualAddress, SizeOfRawData, PointerToRawData, Characteristics)
    let table: [(&[u8], u32, u32, u32, u32, u32); 3] = [
        (b".rdata", 0x200, 0x1000, 0x200, 0x200, 0x4000_0080),
        (b".bss", 0x100, 0x2000, 0x200, 0, 0xc000_0080),
        (b".text", 0x1, 0x3000, 0x200, 0x400, 0x6000_0020),
    ];
    for (k, (name, vsize, va, raw_size, raw_off, flags)) in table.into_iter().enumerate() {
        let s = sec + 40 * k;
        f[s..s + name.len()].copy_from_slice(name);
        w32(&mut f, s + 8, vsize);
        w32(&mut f, s + 12, va);
        w32(&mut f, s + 16, raw_size);
        w32(&mut f, s + 20, raw_off);
        w32(&mut f, s + 36, flags);
    }
    f[0x200..0x400].copy_from_slice(pattern);
    f[0x400] = 0xc3; // ret
    f
}

fn pattern() -> [u8; 0x200] {
    std::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(1))
}
