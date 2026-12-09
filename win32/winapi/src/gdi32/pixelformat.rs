//! Pixel formats and SwapBuffers, which OpenGlDrv looks up by name: one double-buffered
//! 32-bit RGBA format with a 24-bit depth buffer.

#![allow(non_snake_case, unused_variables)]

use crate::Context;

// PIXELFORMATDESCRIPTOR fields (40 bytes).
const PFD_SIZE: u16 = 40;
const PFD_FLAGS: u32 = 0x1 | 0x4 | 0x20; // DOUBLEBUFFER | DRAW_TO_WINDOW | SUPPORT_OPENGL

#[win32_derive::dllexport]
pub fn ChoosePixelFormat(_ctx: &mut Context, hdc: u32, ppfd: u32) -> i32 {
    1
}

#[win32_derive::dllexport]
pub fn SetPixelFormat(_ctx: &mut Context, hdc: u32, format: i32, ppfd: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetPixelFormat(_ctx: &mut Context, hdc: u32) -> i32 {
    1
}

/// Fills in the one format; returns the number of formats.
#[win32_derive::dllexport]
pub fn DescribePixelFormat(ctx: &mut Context, hdc: u32, format: i32, size: u32, ppfd: u32) -> i32 {
    if ppfd != 0 && size >= PFD_SIZE as u32 {
        for i in 0..PFD_SIZE as u32 {
            ctx.memory.write::<u8>(ppfd + i, 0);
        }
        ctx.memory.write::<u16>(ppfd, PFD_SIZE);
        ctx.memory.write::<u16>(ppfd + 2, 1); // nVersion
        ctx.memory.write::<u32>(ppfd + 4, PFD_FLAGS);
        ctx.memory.write::<u8>(ppfd + 9, 32); // cColorBits (iPixelType 0 = RGBA)
        ctx.memory.write::<u8>(ppfd + 10, 8); // cRedBits, then shifts and the other channels
        ctx.memory.write::<u8>(ppfd + 11, 16);
        ctx.memory.write::<u8>(ppfd + 12, 8);
        ctx.memory.write::<u8>(ppfd + 13, 8);
        ctx.memory.write::<u8>(ppfd + 14, 8);
        ctx.memory.write::<u8>(ppfd + 16, 8); // cAlphaBits
        ctx.memory.write::<u8>(ppfd + 17, 24);
        ctx.memory.write::<u8>(ppfd + 23, 24); // cDepthBits
        ctx.memory.write::<u8>(ppfd + 24, 8); // cStencilBits
    }
    1
}

// Wine: dlls/gdi32/opengl.c SwapBuffers (it forwards to opengl32's wglSwapBuffers, as
// swap_buffers does); the cold-code report is ours, once per frame.
// provenance: wine-informed dlls/gdi32/opengl.c SwapBuffers
#[win32_derive::dllexport]
pub fn SwapBuffers(ctx: &mut Context, hdc: u32) -> bool {
    crate::interp::cold_report();
    if crate::gl::active() {
        crate::gl::exports::swap_buffers(ctx);
        return true;
    }
    crate::opengl32::swap_buffers(ctx);
    true
}

/// Gamma ramps (3 x 256 u16): report identity, ignore changes.
#[win32_derive::dllexport]
pub fn GetDeviceGammaRamp(ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    for c in 0..3u32 {
        for i in 0..256u32 {
            ctx.memory
                .write::<u16>(ramp + 2 * (c * 256 + i), (i * 257) as u16);
        }
    }
    true
}

#[win32_derive::dllexport]
pub fn SetDeviceGammaRamp(_ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    true
}
