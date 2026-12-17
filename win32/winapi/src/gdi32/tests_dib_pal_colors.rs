//! CreateDIBSection(DIB_PAL_COLORS): the colour table is the DC's selected palette's entries at
//! the header's WORD indices. Ported from Wine's dlls/gdi32/tests/bitmap.c test_dibsections
//! (the 1-bpp section over a two-entry palette, GetDIBColorTable read back; indices past the
//! palette taken modulo its size, as the 37-entry case); the NULL DC refusal and the modulo
//! are Wine's dlls/win32u/dib.c fill_color_table_from_pal_colors.

use runtime::Context;

use crate::{Ptr, gdi32};

const BMI: u32 = 0x3f_0000;
const LOGPAL: u32 = 0x3f_1000;
const OUT: u32 = 0x3f_2000;
const DIB_PAL_COLORS: u32 = 1;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A palette of `entries` (PALETTEENTRY as 0x00bbggrr).
fn palette(ctx: &mut Context, entries: &[u32]) -> gdi32::HGDIOBJ {
    let mut lp = vec![0x00, 0x03];
    lp.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for e in entries {
        lp.extend_from_slice(&e.to_le_bytes());
    }
    crate::guest::write_bytes(&mut ctx.memory, LOGPAL, &lp);
    gdi32::CreatePalette(ctx, LOGPAL)
}

/// A 16x16 BITMAPINFOHEADER of `bpp` bits and `clr_used`, followed by WORD `indices`.
fn bmi(ctx: &mut Context, bpp: u16, clr_used: u32, indices: &[u16]) {
    let mut b = Vec::new();
    for v in [40u32, 16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&bpp.to_le_bytes());
    for v in [0u32, 0, 0, 0, clr_used, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for i in indices {
        b.extend_from_slice(&i.to_le_bytes());
    }
    crate::guest::write_bytes(&mut ctx.memory, BMI, &b);
}

/// The section's colour table as 0x00rrggbb RGBQUADs, through a memory DC.
fn table(ctx: &mut Context, hdib: gdi32::HGDIOBJ, n: u32) -> Vec<u32> {
    let mem = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    gdi32::SelectObject(ctx, mem, hdib);
    assert_eq!(gdi32::GetDIBColorTable(ctx, mem, 0, n, OUT), n);
    (0..n)
        .map(|i| ctx.memory.read::<u32>(OUT + 4 * i) & 0x00ff_ffff)
        .collect()
}

#[test]
fn dib_pal_colors() {
    crate::test_util::in_own_process(concat!(module_path!(), "::dib_pal_colors"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
        // bitmap.c: palent[0] = ff,00,ff; palent[1] = 00,ff,00; indices 0, 1.
        let hpal = palette(ctx, &[0x00ff_00ff, 0x0000_ff00]);
        gdi32::SelectPalette(ctx, hdc, hpal, true);
        bmi(ctx, 1, 0, &[0, 1]);
        let hdib =
            gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BMI), DIB_PAL_COLORS, Ptr::new(0), 0, 0);
        assert!(!hdib.is_null());
        assert_eq!(table(ctx, hdib, 2), [0x00ff_00ff, 0x0000_ff00]);

        // Indices past the palette wrap; entries past biClrUsed are black.
        let hpal3 = palette(ctx, &[0x0000_0011, 0x0000_2200, 0x0033_0000]);
        gdi32::SelectPalette(ctx, hdc, hpal3, true);
        bmi(ctx, 4, 3, &[4, 2, 0]);
        let hdib =
            gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BMI), DIB_PAL_COLORS, Ptr::new(0), 0, 0);
        assert!(!hdib.is_null());
        assert_eq!(
            table(ctx, hdib, 4),
            [0x0000_2200, 0x0000_0033, 0x0011_0000, 0]
        );

        // No DC, no palette: no section.
        bmi(ctx, 1, 0, &[0, 1]);
        assert!(
            gdi32::CreateDIBSection(
                ctx,
                gdi32::HDC::null(),
                Ptr::new(BMI),
                DIB_PAL_COLORS,
                Ptr::new(0),
                0,
                0
            )
            .is_null()
        );
    });
}
