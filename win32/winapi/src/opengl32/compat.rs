//! opengl32 entry points the GL 1.1 front end (UE1) never needed and id Tech 4 imports:
//! the compatibility front end's (gl/exports.rs) where it has them, else reported no-ops.
//! Generated from the GL headers' prototypes (stdcall: the argument sizes must be exact).
// provenance-file: other-MIT Khronos GL headers (prototypes; factual) (MIT)

#![allow(non_snake_case, unused_variables)]

use crate::Context;

#[win32_derive::dllexport]
pub fn glAccum(_ctx: &mut Context, a0: u32, a1: f32) {
    crate::unimplemented_call!("opengl32!glAccum", 0u32, a0 as u32, a1.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glCopyPixels(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::unimplemented_call!(
        "opengl32!glCopyPixels",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32,
        a4 as u32
    );
}

#[win32_derive::dllexport]
pub fn glCopyTexImage1D(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) {
    crate::unimplemented_call!(
        "opengl32!glCopyTexImage1D",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32,
        a4 as u32,
        a5 as u32,
        a6 as u32
    );
}

/// Mesa: main/teximage.c _mesa_CopyTexImage2D: the compat front (gl/), or the GL 1.x front (front.rs).
#[win32_derive::dllexport]
pub fn glCopyTexImage2D(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) {
    if crate::gl::active() {
        return crate::gl::exports::glCopyTexImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7);
    }
    if crate::opengl32_core::active() {
        // Known gap: the core front has no copy from the framebuffer; registered, never silent.
        crate::faked::faked!("opengl32", "glCopyTexImage2D on the core front: nothing copied");
        return;
    }
    let i = |a: u32| a as i32;
    super::front::copy_tex_image_2d(a0, i(a1), i(a2), i(a3), i(a4), i(a5), i(a6), i(a7));
}

#[win32_derive::dllexport]
pub fn glCopyTexSubImage1D(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) {
    crate::unimplemented_call!(
        "opengl32!glCopyTexSubImage1D",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32,
        a4 as u32,
        a5 as u32
    );
}

/// Mesa: main/teximage.c _mesa_CopyTexSubImage2D: the compat front (gl/), or the GL 1.x front (front.rs).
#[win32_derive::dllexport]
pub fn glCopyTexSubImage2D(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) {
    if crate::gl::active() {
        return crate::gl::exports::glCopyTexSubImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7);
    }
    if crate::opengl32_core::active() {
        // Known gap: the core front has no copy from the framebuffer; registered, never silent.
        crate::faked::faked!("opengl32", "glCopyTexSubImage2D on the core front: nothing copied");
        return;
    }
    let i = |a: u32| a as i32;
    super::front::copy_tex_sub_image_2d(a0, i(a1), i(a2), i(a3), i(a4), i(a5), i(a6), i(a7));
}

#[win32_derive::dllexport]
pub fn glEdgeFlagPointer(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glEdgeFlagPointer", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetPointerv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetPointerv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetTexImage(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glGetTexImage(ctx, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn glGetTexParameterfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexParameterfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glPixelZoom(_ctx: &mut Context, a0: f32, a1: f32) {
    crate::unimplemented_call!(
        "opengl32!glPixelZoom",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32
    );
}

// Unimplemented (reported when called; a whole stub, so NULL from wglGetProcAddress); the
// reference to implement it from is Mesa: mesa/main/teximage.c _mesa_TexSubImage1D
#[win32_derive::dllexport]
pub fn glTexSubImage1D(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) {
    crate::unimplemented_call!(
        "opengl32!glTexSubImage1D",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32,
        a4 as u32,
        a5 as u32,
        a6 as u32
    );
}
