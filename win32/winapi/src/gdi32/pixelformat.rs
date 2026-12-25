//! Pixel formats and SwapBuffers, which OpenGlDrv looks up by name: one double-buffered
//! 32-bit RGBA format with a 24-bit depth buffer.
// provenance: wine-informed dlls/gdi32/opengl.c (pixel-format calls forwarded to opengl32)

#![allow(non_snake_case, unused_variables)]

use crate::Context;

// gdi32's pixel-format calls are opengl32's (Wine: dlls/gdi32/opengl.c loads opengl32 and calls
// its wgl* functions): opengl32/pixelformat.rs.

// Wine: dlls/gdi32/opengl.c ChoosePixelFormat (wglChoosePixelFormat)
// provenance: wine-informed dlls/gdi32/opengl.c ChoosePixelFormat
#[win32_derive::dllexport(nolock)]
pub fn ChoosePixelFormat(ctx: &mut Context, hdc: u32, ppfd: u32) -> i32 {
    crate::opengl32::pixelformat::choose(ctx, hdc, ppfd)
}

// Wine: dlls/gdi32/opengl.c SetPixelFormat (wglSetPixelFormat)
// provenance: wine-informed dlls/gdi32/opengl.c SetPixelFormat
#[win32_derive::dllexport(nolock)]
pub fn SetPixelFormat(_ctx: &mut Context, hdc: u32, format: i32, ppfd: u32) -> bool {
    crate::opengl32::pixelformat::set(hdc, format)
}

// Wine: dlls/gdi32/opengl.c GetPixelFormat (wglGetPixelFormat)
// provenance: wine-informed dlls/gdi32/opengl.c GetPixelFormat
#[win32_derive::dllexport(nolock)]
pub fn GetPixelFormat(_ctx: &mut Context, hdc: u32) -> i32 {
    crate::opengl32::pixelformat::get(hdc)
}

// Wine: dlls/gdi32/opengl.c DescribePixelFormat (wglDescribePixelFormat)
// provenance: wine-informed dlls/gdi32/opengl.c DescribePixelFormat
#[win32_derive::dllexport(nolock)]
pub fn DescribePixelFormat(ctx: &mut Context, hdc: u32, format: i32, size: u32, ppfd: u32) -> i32 {
    crate::opengl32::pixelformat::describe(ctx, hdc, format, size, ppfd)
}

// Wine: dlls/gdi32/opengl.c SwapBuffers (it forwards to opengl32's wglSwapBuffers); the
// cold-code report is ours, once per frame.
// provenance: wine-informed dlls/gdi32/opengl.c SwapBuffers
#[win32_derive::dllexport(nolock)]
pub fn SwapBuffers(ctx: &mut Context, hdc: u32) -> bool {
    crate::interp::cold_report();
    crate::opengl32::wglSwapBuffers(ctx, hdc)
}

/// Gamma ramps (3 x 256 u16): report identity, ignore changes.
#[win32_derive::dllexport(nolock)]
pub fn GetDeviceGammaRamp(ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    for c in 0..3u32 {
        for i in 0..256u32 {
            ctx.memory
                .write::<u16>(ramp + 2 * (c * 256 + i), (i * 257) as u16);
        }
    }
    true
}

#[win32_derive::dllexport(nolock)]
pub fn SetDeviceGammaRamp(_ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    true
}
