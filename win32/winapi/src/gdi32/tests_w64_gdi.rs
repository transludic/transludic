//! A 64-bit program's gdi32 structures with pointers (ticket 3574): BITMAP, DIBSECTION,
//! LOGBRUSH, EXTLOGPEN and CreateDIBSection's *ppvBits. Recordings:
//! testdata/layouts3.wine.txt (32-bit) and testdata/layouts3.w64.wine.txt, whose rows the
//! tests name. Buffers are poisoned, so that a stale half shows.

use runtime::Context;

use crate::gdi32::*;
use crate::kernel32;
use crate::test_util::in_own_process;

/// BITMAPINFO, *ppvBits, the object asked for and a LOGBRUSH.
const BMI: u32 = 0x1_0000;
const PBITS: u32 = 0x1_0100;
const OUT: u32 = 0x1_0200;
const BRUSH: u32 = 0x1_0300;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn poison(ctx: &mut Context, at: u32, len: usize) {
    assert!(crate::guest::fill(&mut ctx.memory, at, len, 0xcc));
}

/// A BITMAPINFOHEADER of 5 x 3, BI_RGB.
fn header(ctx: &mut Context, bit_count: u16) {
    poison(ctx, BMI, 64);
    for (at, value) in [
        (0u32, 40u32),
        (4, 5),
        (8, 3),
        (16, 0),
        (20, 0),
        (32, 0),
        (36, 0),
    ] {
        ctx.memory.write::<u32>(BMI + at, value);
    }
    ctx.memory.write::<u16>(BMI + 12, 1);
    ctx.memory.write::<u16>(BMI + 14, bit_count);
    ctx.memory.write::<u32>(BMI + 24, 0);
    ctx.memory.write::<u32>(BMI + 28, 0);
}

#[cfg(feature = "x64")]
#[test]
fn dib_section_64() {
    in_own_process(concat!(module_path!(), "::dib_section_64"), || {
        use crate::test_util::call_win64;
        let mut ctx = setup();
        // Row "CreateDIBSection, 7 bits: 0, upper half written".
        header(&mut ctx, 7);
        ctx.memory.write::<u64>(PBITS, 0xcccc_cccc_cccc_cccc);
        let args = [0, BMI.into(), 0, PBITS.into(), 0, 0];
        assert_eq!(call_win64(&mut ctx, CreateDIBSection_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u64>(PBITS), 0);
        // Row "CreateDIBSection: 1, upper half written".
        header(&mut ctx, 32);
        ctx.memory.write::<u64>(PBITS, 0xcccc_cccc_cccc_cccc);
        let bitmap = call_win64(&mut ctx, CreateDIBSection_win64, &args);
        assert_ne!(bitmap, 0);
        let bits = ctx.memory.read::<u64>(PBITS);
        assert!(bits != 0 && bits >> 32 == 0, "{bits:#x}");

        // Row "GetObject NULL: 32".
        let get = GetObjectW_win64;
        assert_eq!(call_win64(&mut ctx, get, &[bitmap, 0, 0]), 32);
        // Too short for a BITMAP: nothing.
        poison(&mut ctx, OUT, 128);
        assert_eq!(call_win64(&mut ctx, get, &[bitmap, 31, OUT.into()]), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0xcccc_cccc);
        // Row "GetObject BITMAP: 32, 5x3, stride 20, planes 1 bits 32, pixels the same 1", also
        // for a buffer that holds no DIBSECTION.
        for count in [32u64, 103] {
            poison(&mut ctx, OUT, 128);
            assert_eq!(call_win64(&mut ctx, get, &[bitmap, count, OUT.into()]), 32);
            assert_eq!(ctx.memory.read::<[u32; 4]>(OUT), [0, 5, 3, 20]);
            assert_eq!(ctx.memory.read::<[u16; 2]>(OUT + 16), [1, 32]);
            assert_eq!(ctx.memory.read::<u64>(OUT + 24), bits);
            assert_eq!(ctx.memory.read::<u32>(OUT + 32), 0xcccc_cccc);
        }
        // Row "GetObject DIBSECTION: 104, header 40, height 3, section 0, offset 0".
        poison(&mut ctx, OUT, 128);
        assert_eq!(
            call_win64(&mut ctx, GetObjectA_win64, &[bitmap, 104, OUT.into()]),
            104
        );
        assert_eq!(ctx.memory.read::<u64>(OUT + 24), bits);
        assert_eq!(ctx.memory.read::<u32>(OUT + 32), 40);
        assert_eq!(ctx.memory.read::<u32>(OUT + 36), 5);
        assert_eq!(ctx.memory.read::<u32>(OUT + 40), 3);
        assert_eq!(ctx.memory.read::<u64>(OUT + 88), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 96), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 104), 0xcccc_cccc);
    });
}

#[test]
fn dib_section_32() {
    in_own_process(concat!(module_path!(), "::dib_section_32"), || {
        let mut ctx = setup();
        header(&mut ctx, 32);
        poison(&mut ctx, PBITS, 8);
        let bitmap = CreateDIBSection(
            &mut ctx,
            HDC::null(),
            crate::Ptr::new(BMI),
            0,
            crate::Ptr::new(PBITS),
            0,
            0,
        );
        // Row "CreateDIBSection: 1, upper half none".
        assert!(!bitmap.is_null());
        assert_eq!(ctx.memory.read::<u32>(PBITS + 4), 0xcccc_cccc);
        let bits = ctx.memory.read::<u32>(PBITS);
        let handle = crate::HANDLE::from_raw(bitmap.to_raw());
        // Rows "GetObject NULL: 24", "BITMAP: 24, ..." and "DIBSECTION: 84, ...".
        assert_eq!(GetObjectW(&mut ctx, handle, 0, 0), 24);
        poison(&mut ctx, OUT, 128);
        assert_eq!(GetObjectW(&mut ctx, handle, 84, OUT), 84);
        assert_eq!(ctx.memory.read::<[u32; 4]>(OUT), [0, 5, 3, 20]);
        assert_eq!(ctx.memory.read::<u32>(OUT + 20), bits);
        assert_eq!(ctx.memory.read::<u32>(OUT + 24), 40);
        assert_eq!(ctx.memory.read::<u32>(OUT + 32), 3);
        assert_eq!(ctx.memory.read::<u32>(OUT + 84), 0xcccc_cccc);
    });
}

#[cfg(feature = "x64")]
#[test]
fn brush_and_pen_64() {
    in_own_process(concat!(module_path!(), "::brush_and_pen_64"), || {
        use crate::test_util::call_win64;
        const BS_HATCHED: u32 = 2;
        const PS_GEOMETRIC: u64 = 0x1_0000;
        let mut ctx = setup();
        // LOGBRUSH: 16 bytes, lbHatch at +8 (row "LOGBRUSH: 16 bytes").
        poison(&mut ctx, BRUSH, 16);
        ctx.memory.write::<u32>(BRUSH, BS_HATCHED);
        ctx.memory.write::<u32>(BRUSH + 4, 0x0000_ff00);
        ctx.memory.write::<u64>(BRUSH + 8, 3);
        let brush = call_win64(&mut ctx, CreateBrushIndirect_win64, &[BRUSH.into()]);
        assert_ne!(brush, 0);
        let get = GetObjectW_win64;
        assert_eq!(call_win64(&mut ctx, get, &[brush, 0, 0]), 16);
        poison(&mut ctx, OUT, 64);
        assert_eq!(call_win64(&mut ctx, get, &[brush, 16, OUT.into()]), 16);
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [BS_HATCHED, 0x0000_ff00]);
        assert_eq!(ctx.memory.read::<u64>(OUT + 8), 3);
        assert_eq!(ctx.memory.read::<u32>(OUT + 16), 0xcccc_cccc);

        // EXTLOGPEN without style entries: offsetof(EXTLOGPEN, elpStyleEntry) is 28. Wine:
        // dlls/gdi32/tests/pen.c (the sizes GetObject gives for an extended pen).
        ctx.memory.write::<u32>(BRUSH, 0);
        ctx.memory.write::<u64>(BRUSH + 8, 0);
        let args = [PS_GEOMETRIC, 5, BRUSH.into(), 0, 0];
        let pen = call_win64(&mut ctx, ExtCreatePen_win64, &args);
        assert_ne!(pen, 0);
        assert_eq!(call_win64(&mut ctx, get, &[pen, 0, 0]), 28);
        assert_eq!(call_win64(&mut ctx, get, &[pen, 27, OUT.into()]), 0);
        poison(&mut ctx, OUT, 64);
        assert_eq!(call_win64(&mut ctx, get, &[pen, 64, OUT.into()]), 28);
        assert_eq!(
            ctx.memory.read::<[u32; 4]>(OUT),
            [PS_GEOMETRIC as u32, 5, 0, 0x0000_ff00]
        );
        assert_eq!(ctx.memory.read::<u64>(OUT + 16), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 24), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 28), 0xcccc_cccc);
    });
}

/// Row "BITMAP: 32 bytes", "BITMAP.bmBits +24": CreateBitmapIndirect reads it there.
#[cfg(feature = "x64")]
#[test]
fn bitmap_indirect_64() {
    in_own_process(concat!(module_path!(), "::bitmap_indirect_64"), || {
        use crate::test_util::call_win64;
        let mut ctx = setup();
        poison(&mut ctx, OUT, 32);
        for (at, value) in [(0u32, 0u32), (4, 2), (8, 1), (12, 8), (16, 0x20_0001)] {
            ctx.memory.write::<u32>(OUT + at, value);
        }
        ctx.memory.write::<u64>(OUT + 24, u64::from(BRUSH));
        ctx.memory.write::<u64>(BRUSH, 0x0011_2233_0044_5566);
        let bitmap = call_win64(&mut ctx, CreateBitmapIndirect_win64, &[OUT.into()]);
        assert_ne!(bitmap, 0);
        poison(&mut ctx, BMI, 8);
        let args = [bitmap, 8, BMI.into()];
        assert_eq!(call_win64(&mut ctx, GetBitmapBits_win64, &args), 8);
        assert_eq!(ctx.memory.read::<u64>(BMI), 0x0011_2233_0044_5566);
    });
}
