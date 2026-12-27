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

/// Whether `hdc` is a DC of the display: the screen's or a window's (a memory or metafile DC has
/// no display adapter behind it). Not one: ERROR_INVALID_PARAMETER.
fn display_dc(hdc: u32) -> bool {
    let display = super::lock()
        .dcs
        .get(super::HDC::from_raw(hdc))
        .is_some_and(|dc| dc.meta.is_none() && (dc.display || dc.hwnd != 0));
    if !display {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
    }
    display
}

/// The ramp the screen has now, whoever set it (user32/gamma.rs).
/// https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-getdevicegammaramp
// Wine: dlls/gdi32/tests/dc.c test_gamma, test_device_caps (a printer DC refused)
// provenance: clean (Microsoft: GetDeviceGammaRamp)
#[win32_derive::dllexport(nolock)]
pub fn GetDeviceGammaRamp(ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    if !display_dc(hdc) {
        return false;
    }
    let written =
        crate::user32::gamma::write(&mut ctx.memory, ramp, &crate::user32::gamma::current());
    if !written {
        crate::guest::bad_pointer("GetDeviceGammaRamp", ramp);
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
    }
    written
}

/// The screen's ramp from now on, for programs in a window too (user32/gamma.rs). A ramp that would make
/// the screen unreadable is refused: FALSE, the one before kept, as Windows did when these games
/// shipped (today's "fails silently (that is, it returns TRUE, but it doesn't set your ramp)").
/// https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setdevicegammaramp
// Wine: dlls/gdi32/tests/dc.c test_gamma
// provenance: clean (Microsoft: SetDeviceGammaRamp)
#[win32_derive::dllexport(nolock)]
pub fn SetDeviceGammaRamp(ctx: &mut Context, hdc: u32, ramp: u32) -> bool {
    if !display_dc(hdc) {
        return false;
    }
    let Some(new) = crate::user32::gamma::read(&ctx.memory, ramp) else {
        crate::guest::bad_pointer("SetDeviceGammaRamp", ramp);
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    let readable = crate::user32::gamma::readable(&new);
    if readable {
        crate::user32::gamma::set_desktop(new);
    } else {
        log::warn!(
            "SetDeviceGammaRamp: a ramp too far from the identity is refused, as on Windows"
        );
    }
    readable
}
