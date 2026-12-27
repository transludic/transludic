//! Unit tests for imagehlp GetImageUnusedHeaderBytes (PE32, PE32+, bound imports, error cases).

use super::*;

fn write_loaded_image(
    ctx: &mut Context,
    loaded: u32,
    mapped: u32,
    nt: u32,
    sections: u32,
    num_sections: u32,
) {
    ctx.memory
        .write::<u32>(loaded.wrapping_add(LI_MAPPED_ADDRESS), mapped);
    ctx.memory
        .write::<u32>(loaded.wrapping_add(LI_FILE_HEADER), nt);
    ctx.memory
        .write::<u32>(loaded.wrapping_add(LI_SECTIONS), sections);
    ctx.memory
        .write::<u32>(loaded.wrapping_add(LI_NUMBER_OF_SECTIONS), num_sections);
}

#[test]
fn unused_header_bytes_pe32_matches_wine_image_test() {
    let mut ctx = crate::test_util::context();
    // Same header layout as Wine dlls/imagehlp/tests/image.c:
    // e_lfanew = 0x50, sizeof(IMAGE_NT_HEADERS32) = 0xf8, 3 sections (120 bytes) -> end = 448,
    // SizeOfHeaders = 0x200 (512) -> 64 unused bytes.
    let (loaded, mapped, out_size) = (0x2000, 0x3000, 0x2100);
    let nt = mapped + 0x50;
    let opt = nt + 24;
    let sections = opt + 0xe0;

    ctx.memory.write::<u16>(mapped, 0x5a4d);
    ctx.memory.write::<u32>(mapped + 0x3c, 0x50);
    ctx.memory.write::<u32>(nt, 0x0000_4550);
    ctx.memory.write::<u16>(opt, 0x10b); // PE32
    ctx.memory.write::<u32>(opt + 60, 0x200); // SizeOfHeaders
    ctx.memory.write::<u32>(opt + 92, 16); // NumberOfRvaAndSizes

    // Section 0 (.text): raw size 0x200 at raw ptr 0x200
    ctx.memory.write::<u32>(sections + 16, 0x200);
    ctx.memory.write::<u32>(sections + 20, 0x200);
    // Section 1 (.bss): raw size 0, raw ptr 0
    // Section 2 (.idata): raw size 0x200 at raw ptr 0x400
    ctx.memory.write::<u32>(sections + 80 + 16, 0x200);
    ctx.memory.write::<u32>(sections + 80 + 20, 0x400);

    write_loaded_image(&mut ctx, loaded, mapped, nt, sections, 3);
    ctx.memory.write::<u32>(out_size, 0xdead_beef);

    let offset = GetImageUnusedHeaderBytes(&mut ctx, loaded, out_size);
    assert_eq!(offset, 448);
    assert_eq!(ctx.memory.read::<u32>(out_size), 64);
}

#[test]
fn unused_header_bytes_pe64_and_bound_import() {
    let mut ctx = crate::test_util::context();
    let (loaded, mapped, out_size) = (0x2000, 0x3000, 0x2100);
    let nt = mapped + 0x40;
    let opt = nt + 24;
    let sections = opt + 0xf0; // IMAGE_OPTIONAL_HEADER64 size = 0xf0

    ctx.memory.write::<u16>(opt, 0x20b); // PE32+
    ctx.memory.write::<u32>(opt + 60, 0x400); // SizeOfHeaders = 1024
    ctx.memory.write::<u32>(opt + 108, 16); // NumberOfRvaAndSizes
    // Bound import directory (entry 11 at opt + 112 + 11*8 = opt + 200):
    // Located right after 2 sections: 0x40 + 24 + 0xf0 + 80 = 0x198 (408), length 0x28 (40) -> 448.
    ctx.memory.write::<u32>(opt + 200, 408);
    ctx.memory.write::<u32>(opt + 204, 40);

    // Section 0 starts at 0x200 (512), earlier than SizeOfHeaders (1024), clamping header end.
    ctx.memory.write::<u32>(sections + 16, 0x100);
    ctx.memory.write::<u32>(sections + 20, 0x200);

    write_loaded_image(&mut ctx, loaded, mapped, nt, sections, 2);

    let offset = GetImageUnusedHeaderBytes(&mut ctx, loaded, out_size);
    assert_eq!(offset, 448);
    assert_eq!(ctx.memory.read::<u32>(out_size), 64);
}

#[test]
fn unused_header_bytes_invalid_args() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::set_last_error(0);
    assert_eq!(GetImageUnusedHeaderBytes(&mut ctx, 0, 0x2100), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    crate::kernel32::set_last_error(0);
    assert_eq!(GetImageUnusedHeaderBytes(&mut ctx, 0x2000, 0), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    // Sections < MappedAddress is invalid.
    write_loaded_image(&mut ctx, 0x2000, 0x4000, 0x4040, 0x3000, 1);
    crate::kernel32::set_last_error(0);
    assert_eq!(GetImageUnusedHeaderBytes(&mut ctx, 0x2000, 0x2100), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    // Blocker #6: huge guest-controlled NumberOfSections must not spin unboundedly.
    let (loaded, mapped, out_size) = (0x2000, 0x3000, 0x2100);
    let nt = mapped + 0x40;
    let opt = nt + 24;
    let sections = opt + 0xe0;
    ctx.memory.write::<u16>(opt, 0x10b);
    ctx.memory.write::<u32>(opt + 60, 0x200);
    ctx.memory.write::<u32>(opt + 92, 0);
    write_loaded_image(&mut ctx, loaded, mapped, nt, sections, 0x0500_0000);
    let off = GetImageUnusedHeaderBytes(&mut ctx, loaded, out_size);
    assert_ne!(off, 0);
    assert_eq!(ctx.memory.read::<u32>(out_size), 0);
}
