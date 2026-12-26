//! Tests for wglChoosePixelFormatARB attribute filtering and wglGetPixelFormatAttribivARB
//! sync with opengl32::pixelformat::FORMATS (A4-21; Wine tests/opengl.c:4997, 5021, 5042).

use super::*;

fn write_i32s(ctx: &mut Context, base: u32, vals: &[i32]) {
    for (i, &v) in vals.iter().enumerate() {
        ctx.memory
            .write::<i32>(base.wrapping_add((i as u32).wrapping_mul(4)), v);
    }
}

#[test]
fn choose_filters_support_gdi_swap_method_and_sorts_by_depth() {
    const WGL_DRAW_TO_WINDOW_ARB: i32 = 0x2001;
    const WGL_SWAP_METHOD_ARB: i32 = 0x2007;
    const WGL_SUPPORT_GDI_ARB: i32 = 0x200f;
    const WGL_SUPPORT_OPENGL_ARB: i32 = 0x2010;
    const WGL_DEPTH_BITS_ARB: i32 = 0x2022;
    const WGL_STENCIL_BITS_ARB: i32 = 0x2023;
    const WGL_SWAP_EXCHANGE_ARB: i32 = 0x2028;
    const WGL_SWAP_COPY_ARB: i32 = 0x2029;
    const WGL_SWAP_UNDEFINED_ARB: i32 = 0x202a;

    let mut ctx = crate::test_util::context_with(0x10000);
    let attribs = 0x2000u32;
    let formats = 0x3000u32;
    let count = 0x3100u32;

    // 1. Both window+GL formats match; depth-0 (format 2) comes before depth-24 (format 1) per spec.
    write_i32s(
        &mut ctx,
        attribs,
        &[WGL_DRAW_TO_WINDOW_ARB, 1, WGL_SUPPORT_OPENGL_ARB, 1, 0],
    );
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 2);
    assert_eq!(ctx.memory.read::<i32>(formats), 2);
    assert_eq!(ctx.memory.read::<i32>(formats + 4), 1);

    // 2. Requesting WGL_SUPPORT_GDI_ARB = 1 yields 0 formats (neither format has PFD_SUPPORT_GDI).
    write_i32s(
        &mut ctx,
        attribs,
        &[
            WGL_DRAW_TO_WINDOW_ARB,
            1,
            WGL_SUPPORT_OPENGL_ARB,
            1,
            WGL_SUPPORT_GDI_ARB,
            1,
            0,
        ],
    );
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 0);

    // 3. WGL_SWAP_COPY_ARB yields 0 formats; EXCHANGE and UNDEFINED both yield our 2 formats.
    for (method, want) in [
        (WGL_SWAP_COPY_ARB, 0u32),
        (WGL_SWAP_EXCHANGE_ARB, 2u32),
        (WGL_SWAP_UNDEFINED_ARB, 2u32),
    ] {
        write_i32s(
            &mut ctx,
            attribs,
            &[
                WGL_SWAP_METHOD_ARB,
                method,
                WGL_SUPPORT_OPENGL_ARB,
                1,
                WGL_DRAW_TO_WINDOW_ARB,
                1,
                0,
            ],
        );
        assert!(wglChoosePixelFormatARB(
            &mut ctx, 0, attribs, 0, 8, formats, count
        ));
        assert_eq!(
            ctx.memory.read::<u32>(count),
            want,
            "swap method {method:#x}"
        );
    }

    // 4. Requesting depth >= 24, stencil >= 8 selects only format 1.
    write_i32s(
        &mut ctx,
        attribs,
        &[WGL_DEPTH_BITS_ARB, 24, WGL_STENCIL_BITS_ARB, 8, 0],
    );
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 1);
    assert_eq!(ctx.memory.read::<i32>(formats), 1);

    // 5. K27: WGL_DRAW_TO_PBUFFER_ARB (0x202d) = 1 yields 0 formats (no pbuffers).
    write_i32s(&mut ctx, attribs, &[0x202d, 1, 0]);
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 0);

    // 6. Y11: truly unknown attribute returns FALSE and leaves last error unchanged
    // (Wine dlls/opengl32/wgl.c:2106-2112; 0xC007000D is wglGetPixelFormatAttribivARB).
    crate::kernel32::set_last_error(0x1234);
    write_i32s(&mut ctx, attribs, &[0x9999, 1, 0]);
    assert!(!wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(crate::kernel32::last_error(), 0x1234);

    // 7. Y11: Wine's known transparent-value (0x2037..=0x203b), rectangle-texture (0x20a0..=0x20a1),
    // and float-component (0x20b0) attributes are accepted rather than failing the call.
    write_i32s(
        &mut ctx,
        attribs,
        &[
            0x2037, 0, 0x2038, 0, 0x2039, 0, 0x203a, 0, 0x203b, 0, 0x20a0, 0, 0x20a1, 0, 0x20b0, 0,
            0,
        ],
    );
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 2);
    write_i32s(&mut ctx, attribs, &[0x20b0, 1, 0]);
    assert!(wglChoosePixelFormatARB(
        &mut ctx, 0, attribs, 0, 8, formats, count
    ));
    assert_eq!(ctx.memory.read::<u32>(count), 0);
}

#[test]
fn get_pixel_format_attrib_matches_pixelformat_table() {
    let mut ctx = crate::test_util::context_with(0x10000);
    let attribs = 0x2000u32;
    let values = 0x2100u32;

    // Query count (format=0 allowed for WGL_NUMBER_PIXEL_FORMATS_ARB).
    write_i32s(&mut ctx, attribs, &[0x2000]);
    assert!(wglGetPixelFormatAttribivARB(
        &mut ctx, 0, 0, 0, 1, attribs, values
    ));
    assert_eq!(ctx.memory.read::<i32>(values), 2);

    // Format 1: depth 24, stencil 8, support_gdi 0, swap_method EXCHANGE.
    write_i32s(&mut ctx, attribs, &[0x2022, 0x2023, 0x200f, 0x2007]);
    assert!(wglGetPixelFormatAttribivARB(
        &mut ctx, 0, 1, 0, 4, attribs, values
    ));
    assert_eq!(ctx.memory.read::<i32>(values), 24);
    assert_eq!(ctx.memory.read::<i32>(values + 4), 8);
    assert_eq!(ctx.memory.read::<i32>(values + 8), 0);
    assert_eq!(ctx.memory.read::<i32>(values + 12), 0x2028);

    // Format 2: depth 0, stencil 0.
    assert!(wglGetPixelFormatAttribivARB(
        &mut ctx, 0, 2, 0, 2, attribs, values
    ));
    assert_eq!(ctx.memory.read::<i32>(values), 0);
    assert_eq!(ctx.memory.read::<i32>(values + 4), 0);

    // Out-of-range format fails with ERROR_INVALID_DATA (0xC007000D, Wine wgl.c:2179).
    assert!(!wglGetPixelFormatAttribivARB(
        &mut ctx, 0, 3, 0, 1, attribs, values
    ));
    assert_eq!(crate::kernel32::last_error(), 0xC007_000D);

    // Unknown attribute also fails with ERROR_INVALID_DATA (0xC007000D).
    write_i32s(&mut ctx, attribs, &[0x9999]);
    assert!(!wglGetPixelFormatAttribivARB(
        &mut ctx, 0, 1, 0, 1, attribs, values
    ));
    assert_eq!(crate::kernel32::last_error(), 0xC007_000D);
}
