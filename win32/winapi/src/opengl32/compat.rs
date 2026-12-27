//! opengl32 entry points the GL 1.1 front end (UE1) never needed and id Tech 4 imports:
//! the compatibility front end's (gl/exports.rs) where it has them, else reported no-ops.
//! Generated from the GL headers' prototypes (stdcall: the argument sizes must be exact).
// provenance-file: other-MIT Khronos GL headers (prototypes; factual) (MIT)

#![allow(non_snake_case, unused_variables)]

use super::list;
use crate::Context;

/// Mesa: main/accum.c _mesa_Accum (GL 1.1 spec 4.2.4).
#[win32_derive::dllexport(nolock)]
pub fn glAccum(_ctx: &mut Context, a0: u32, a1: f32) {
    if list::save(move |c| glAccum(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if !matches!(a0, 0x0100..=0x0104) {
        return list::error(list::GL_INVALID_ENUM);
    }
    // Neither front end creates an accumulation buffer (GL 1.1 spec 4.2.4: INVALID_OPERATION).
    crate::faked::faked!(
        "opengl32",
        "glAccum: no accumulation buffer (GL_INVALID_OPERATION)"
    );
    list::error(list::GL_INVALID_OPERATION);
}

/// Mesa: main/drawpix.c _mesa_CopyPixels (GL 1.1 spec 4.3.3).
#[win32_derive::dllexport(nolock)]
pub fn glCopyPixels(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    if list::save(move |c| glCopyPixels(c, a0, a1, a2, a3, a4)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if !matches!(a4, 0x1800..=0x1802) {
        return list::error(list::GL_INVALID_ENUM);
    }
    if (a2 as i32) < 0 || (a3 as i32) < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    crate::faked::faked!("opengl32", "glCopyPixels: not rendered");
}

/// Mesa: main/teximage.c _mesa_CopyTexImage1D (GL 1.1 spec 3.8.2).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport(nolock)]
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
    if list::save(move |c| glCopyTexImage1D(c, a0, a1, a2, a3, a4, a5, a6)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if a0 != 0x0DE0 {
        return list::error(list::GL_INVALID_ENUM);
    }
    if (a1 as i32) < 0 || (a5 as i32) < 0 || !(0..=1).contains(&(a6 as i32)) {
        return list::error(list::GL_INVALID_VALUE);
    }
    crate::faked::faked!(
        "opengl32",
        "glCopyTexImage1D: no 1D textures, nothing copied"
    );
}

/// Mesa: main/teximage.c _mesa_CopyTexImage2D: the compat front (gl/), or the GL 1.x front (front.rs).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport(nolock)]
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
    if list::save(move |c| glCopyTexImage2D(c, a0, a1, a2, a3, a4, a5, a6, a7)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        return crate::gl::exports::glCopyTexImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7);
    }
    if crate::opengl32_core::active() {
        // Known gap: the core front has no copy from the framebuffer; registered, never silent.
        crate::faked::faked!(
            "opengl32",
            "glCopyTexImage2D on the core front: nothing copied"
        );
        return;
    }
    let i = |a: u32| a as i32;
    super::front::copy_tex_image_2d(a0, i(a1), i(a2), i(a3), i(a4), i(a5), i(a6), i(a7));
}

/// Mesa: main/teximage.c _mesa_CopyTexSubImage1D (GL 1.1 spec 3.8.2).
#[win32_derive::dllexport(nolock)]
pub fn glCopyTexSubImage1D(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) {
    if list::save(move |c| glCopyTexSubImage1D(c, a0, a1, a2, a3, a4, a5)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if a0 != 0x0DE0 {
        return list::error(list::GL_INVALID_ENUM);
    }
    if (a1 as i32) < 0 || (a5 as i32) < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    crate::faked::faked!(
        "opengl32",
        "glCopyTexSubImage1D: no 1D textures, nothing copied"
    );
}

/// Mesa: main/teximage.c _mesa_CopyTexSubImage2D: the compat front (gl/), or the GL 1.x front (front.rs).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport(nolock)]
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
    if list::save(move |c| glCopyTexSubImage2D(c, a0, a1, a2, a3, a4, a5, a6, a7)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        return crate::gl::exports::glCopyTexSubImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7);
    }
    if crate::opengl32_core::active() {
        // Known gap: the core front has no copy from the framebuffer; registered, never silent.
        crate::faked::faked!(
            "opengl32",
            "glCopyTexSubImage2D on the core front: nothing copied"
        );
        return;
    }
    let i = |a: u32| a as i32;
    super::front::copy_tex_sub_image_2d(a0, i(a1), i(a2), i(a3), i(a4), i(a5), i(a6), i(a7));
}

/// Mesa: main/varray.c _mesa_EdgeFlagPointer (GL 1.1 spec 2.8, 5.4: client state, not compiled).
#[win32_derive::dllexport(nolock)]
pub fn glEdgeFlagPointer(_ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if (a0 as i32) < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    crate::faked::faked!("opengl32", "glEdgeFlagPointer: edge flag arrays ignored");
}

/// Mesa: main/get.c _mesa_GetPointerv (GL 1.1 spec 6.1.11, 5.4: not compiled into display lists).
#[win32_derive::dllexport(nolock)]
pub fn glGetPointerv(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if !matches!(a0, 0x808E..=0x8093 | 0x0DF0 | 0x0DF3) {
        return list::error(list::GL_INVALID_ENUM);
    }
    let ptr: u32 = if crate::gl::active() {
        crate::gl::with(|f| match a0 {
            0x808E => f.st.vertex.ptr,
            0x808F => f.st.normal_array.ptr,
            0x8090 => f.st.color_array.ptr,
            0x8092 => f.st.texcoord.get(f.st.client_active).map_or(0, |a| a.ptr),
            _ => {
                // K29: valid GL 1.1 names (INDEX/EDGE_FLAG/SELECTION/FEEDBACK) not stored on compat.
                crate::faked::faked!(
                    "opengl32",
                    "glGetPointerv index/edge-flag/selection/feedback pointer on compat: returns NULL"
                );
                0
            }
        })
        .unwrap_or(0)
    } else {
        crate::faked::faked!(
            "opengl32",
            "glGetPointerv on GL 1.x front: returns NULL pointer"
        );
        0
    };
    if a1 != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, a1, &ptr.to_le_bytes());
    }
}

/// Mesa: main/texgetimage.c _mesa_GetTexImage (GL 1.1 spec 6.1.4, 5.4: not compiled).
#[win32_derive::dllexport(nolock)]
pub fn glGetTexImage(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glGetTexImage(ctx, a0, a1, a2, a3, a4);
        return;
    }
    crate::faked::faked!("opengl32", "glGetTexImage on GL 1.x front: nothing written");
}

/// Mesa: main/texparam.c _mesa_GetTexParameterfv (GL 1.1/1.5 spec 6.1.3, 5.4: not compiled).
#[win32_derive::dllexport(nolock)]
pub fn glGetTexParameterfv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        // K15: GL 1.5 compat front accepts GL 1.2-1.5 enums and writes the stored values.
        crate::gl::exports::glGetTexParameterfv(ctx, a0, a1, a2);
        return;
    }
    // GL 1.x front stays strictly GL 1.1.
    if !matches!(a0, 0x0DE0 | 0x0DE1) {
        return list::error(list::GL_INVALID_ENUM);
    }
    if !matches!(a1, 0x1004 | 0x2800..=0x2803 | 0x8066 | 0x8067) {
        return list::error(list::GL_INVALID_ENUM);
    }
    crate::faked::faked!(
        "opengl32",
        "glGetTexParameterfv on GL 1.x front: nothing written, the caller reads its own buffer"
    );
}

/// Mesa: main/teximage.c _mesa_TexSubImage1D (GL 1.1 spec 3.8.2).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport(nolock)]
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
    if list::save(move |c| glTexSubImage1D(c, a0, a1, a2, a3, a4, a5, a6)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if a0 != 0x0DE0 {
        return list::error(list::GL_INVALID_ENUM);
    }
    if (a1 as i32) < 0 || (a3 as i32) < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    crate::faked::faked!(
        "opengl32",
        "glTexSubImage1D: no 1D textures, nothing uploaded"
    );
}

#[cfg(test)]
#[path = "tests_compat_coverage.rs"]
mod tests_compat_coverage;
