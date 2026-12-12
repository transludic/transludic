//! VirtualQuery and VirtualProtect outside VirtualAlloc's memory (issue 1456): read/write
//! private pages, not read/write/execute; an image's sections their own protections.
// provenance: clean (Windows' documented section mapping; Wine 12 ddraw check_vtbl_protection
// wants PAGE_READWRITE or PAGE_WRITECOPY for data)

use super::*;
use crate::test_util::{context, in_own_process};

const INFO: u32 = 0x3000;

#[test]
fn heap_memory_is_read_write() {
    in_own_process(
        concat!(module_path!(), "::heap_memory_is_read_write"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            assert_eq!(VirtualQuery(&mut ctx, 0x2_1234, INFO, 28), 28);
            let info: [u32; 7] =
                std::array::from_fn(|i| ctx.memory.read::<u32>(INFO + 4 * i as u32));
            // Base, allocation base, PAGE_READWRITE, a page, MEM_COMMIT, PAGE_READWRITE, MEM_PRIVATE.
            assert_eq!(
                info,
                [0x2_1000, 0x2_1000, 0x04, 0x1000, 0x1000, 0x04, 0x2_0000]
            );
            // VirtualProtect there gives back the same protection.
            assert!(VirtualProtect(&mut ctx, 0x2_1000, 0x1000, 0x02, 0x3100));
            assert_eq!(ctx.memory.read::<u32>(0x3100), 0x04);
        },
    );
}

/// An image's headers are read-only and each section has its header's protection, for the
/// section's page-rounded extent.
#[test]
fn image_sections_have_their_protections() {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    let base = 0x10_0000u32;
    let w16 = |ctx: &mut runtime::Context, a: u32, v: u16| ctx.memory.write::<u16>(base + a, v);
    let w32 = |ctx: &mut runtime::Context, a: u32, v: u32| ctx.memory.write::<u32>(base + a, v);
    w16(&mut ctx, 0, 0x5a4d);
    w32(&mut ctx, 0x3c, 0x80);
    w32(&mut ctx, 0x80, 0x4550);
    w16(&mut ctx, 0x86, 4); // sections
    w16(&mut ctx, 0x94, 0xe0); // SizeOfOptionalHeader
    let table = 0x80 + 24 + 0xe0;
    // (VirtualSize, VirtualAddress, SizeOfRawData, Characteristics)
    let sections = [
        (0x1800, 0x1000, 0x1800, 0x6000_0020u32), // .text: execute, read
        (0x0100, 0x3000, 0x0200, 0x4000_0040),    // .rdata: read
        (0x0300, 0x4000, 0x0200, 0xc000_0040),    // .data: read, write
        (0x1000, 0x5000, 0x0000, 0xe000_0020),    // execute, read, write
    ];
    for (i, &(vsize, va, raw, ch)) in sections.iter().enumerate() {
        let h = table + 40 * i as u32;
        w32(&mut ctx, h + 8, vsize);
        w32(&mut ctx, h + 12, va);
        w32(&mut ctx, h + 16, raw);
        w32(&mut ctx, h + 36, ch);
    }
    let q = |rva| super::system::image_section(&ctx.memory, base, rva);
    assert_eq!(q(0x10), Some((0, 0x1000, 0x02)));
    assert_eq!(q(0x1000), Some((0x1000, 0x2000, 0x20)));
    assert_eq!(q(0x2fff), Some((0x1000, 0x2000, 0x20)));
    assert_eq!(q(0x3000), Some((0x3000, 0x1000, 0x02)));
    assert_eq!(q(0x4100), Some((0x4000, 0x1000, 0x08)));
    assert_eq!(q(0x5000), Some((0x5000, 0x1000, 0x80)));
    assert_eq!(q(0x6000), None);
    assert_eq!(
        super::system::image_section(&ctx.memory, 0x20_0000, 0),
        None
    );
}
