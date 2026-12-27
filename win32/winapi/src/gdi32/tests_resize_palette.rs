// provenance: clean
//! Unit tests for gdi32!ResizePalette (A5-19).

use crate::gdi32::{
    COLORREF, CreatePalette, CreateSolidBrush, DeleteObject, GetPaletteEntries, HGDIOBJ,
    ResizePalette, default_palette,
};

#[test]
fn resize_palette_grows_shrinks_and_validates() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    let lp = 0x2000u32;
    ctx.memory.write::<[u16; 2]>(lp, [0x300, 3]);
    ctx.memory
        .write::<[[u8; 4]; 3]>(lp + 4, [[10, 20, 30, 0], [40, 50, 60, 1], [70, 80, 90, 0]]);
    let hpal = CreatePalette(ctx, lp);
    assert!(!hpal.is_null());

    // Grow from 3 to 5: existing preserved, new zero-filled.
    assert!(ResizePalette(ctx, hpal, 5));
    let out = 0x2100u32;
    assert_eq!(GetPaletteEntries(ctx, hpal, 0, 10, out), 5);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out), [10, 20, 30, 0]);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out + 4), [40, 50, 60, 1]);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out + 8), [70, 80, 90, 0]);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out + 12), [0, 0, 0, 0]);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out + 16), [0, 0, 0, 0]);

    // Shrink to 2.
    assert!(ResizePalette(ctx, hpal, 2));
    assert_eq!(GetPaletteEntries(ctx, hpal, 0, 10, out), 2);
    assert_eq!(ctx.memory.read::<[u8; 4]>(out + 4), [40, 50, 60, 1]);

    // Zero size fails and leaves palette unchanged.
    assert!(!ResizePalette(ctx, hpal, 0));
    assert_eq!(GetPaletteEntries(ctx, hpal, 0, 10, out), 2);

    // Invalid handles and stock DEFAULT_PALETTE fail.
    assert!(!ResizePalette(ctx, HGDIOBJ::null(), 4));
    assert!(!ResizePalette(ctx, default_palette(), 4));
    let brush = CreateSolidBrush(ctx, COLORREF::from_rgb(1, 2, 3));
    assert!(!ResizePalette(ctx, brush, 4));
    assert!(DeleteObject(ctx, brush));
    assert!(DeleteObject(ctx, hpal));
}
