//! The OpenGL extension entry points wglGetProcAddress hands out with the compatibility
//! front end current (gl/): ARB_multitexture, ARB_vertex_buffer_object, ARB_vertex_program
//! and ARB_fragment_program, texture compression, EXT_stencil_two_side, the WGL extension
//! strings and swap control. Programs opt in with `dynamic opengl32_ext` in their layout.
//! Generated from the GL headers' prototypes; the bodies are gl/exports.rs.
// provenance-file: other-MIT Khronos GL headers (prototypes; factual) (MIT)

#![allow(non_snake_case, unused_variables)]

use crate::Context;
use crate::opengl32::list;
use std::sync::Arc;

/// Every name, for lib.rs DYNAMIC_EXPORTS.
pub const EXPORTS: &[&str] = &[
    "glActiveStencilFaceEXT",
    "glActiveTexture",
    "glBindBuffer",
    "glBindBufferARB",
    "glBindProgramARB",
    "glBlendColor",
    "glBlendColorEXT",
    "glBlendEquation",
    "glBlendEquationEXT",
    "glBlendFuncSeparate",
    "glBlendFuncSeparateEXT",
    "glBufferData",
    "glBufferDataARB",
    "glBufferSubData",
    "glBufferSubDataARB",
    "glClientActiveTexture",
    "glCompressedTexImage2D",
    "glCompressedTexImage2DARB",
    "glDeleteBuffers",
    "glDeleteBuffersARB",
    "glDeleteProgramsARB",
    "glDepthBoundsEXT",
    "glDisableVertexAttribArrayARB",
    "glDrawRangeElements",
    "glDrawRangeElementsEXT",
    "glEnableVertexAttribArrayARB",
    "glGenBuffers",
    "glGenBuffersARB",
    "glGenProgramsARB",
    "glGetBufferParameteriv",
    "glGetBufferParameterivARB",
    "glGetBufferPointerv",
    "glGetBufferPointervARB",
    "glGetBufferSubData",
    "glGetBufferSubDataARB",
    "glGetCompressedTexImage",
    "glGetCompressedTexImageARB",
    "glGetProgramivARB",
    "glIsBuffer",
    "glIsBufferARB",
    "glIsProgramARB",
    "glMapBuffer",
    "glMapBufferARB",
    "glMultiDrawArrays",
    "glMultiDrawArraysEXT",
    "glMultiDrawElements",
    "glMultiDrawElementsEXT",
    "glMultiTexCoord1d",
    "glMultiTexCoord1dv",
    "glMultiTexCoord1f",
    "glMultiTexCoord1fv",
    "glMultiTexCoord1i",
    "glMultiTexCoord1iv",
    "glMultiTexCoord1s",
    "glMultiTexCoord1sv",
    "glMultiTexCoord2d",
    "glMultiTexCoord2dv",
    "glMultiTexCoord2f",
    "glMultiTexCoord2fv",
    "glMultiTexCoord2i",
    "glMultiTexCoord2iv",
    "glMultiTexCoord2s",
    "glMultiTexCoord2sv",
    "glMultiTexCoord3d",
    "glMultiTexCoord3dv",
    "glMultiTexCoord3f",
    "glMultiTexCoord3fARB",
    "glMultiTexCoord3fv",
    "glMultiTexCoord3fvARB",
    "glMultiTexCoord3i",
    "glMultiTexCoord3iv",
    "glMultiTexCoord3s",
    "glMultiTexCoord3sv",
    "glMultiTexCoord4d",
    "glMultiTexCoord4dv",
    "glMultiTexCoord4f",
    "glMultiTexCoord4fARB",
    "glMultiTexCoord4fv",
    "glMultiTexCoord4fvARB",
    "glMultiTexCoord4i",
    "glMultiTexCoord4iv",
    "glMultiTexCoord4s",
    "glMultiTexCoord4sv",
    "glProgramEnvParameter4fARB",
    "glProgramEnvParameter4fvARB",
    "glProgramLocalParameter4fARB",
    "glProgramLocalParameter4fvARB",
    "glProgramStringARB",
    "glTexImage3D",
    "glTexImage3DEXT",
    "glTexSubImage3D",
    "glTexSubImage3DEXT",
    "glUnmapBuffer",
    "glUnmapBufferARB",
    "glVertexAttrib4fARB",
    "glVertexAttrib4fvARB",
    "glVertexAttribPointerARB",
    "wglGetExtensionsStringARB",
    "wglGetExtensionsStringEXT",
    "wglGetSwapIntervalEXT",
    "wglSwapIntervalEXT",
];

// ---- Compiled into display lists, forbidden inside glBegin/glEnd (Mesa: main/dlist.c).

/// Mesa: main/stencil.c _mesa_ActiveStencilFaceEXT.
#[win32_derive::dllexport]
pub fn glActiveStencilFaceEXT(ctx: &mut Context, a0: u32) {
    if list::save(move |c| glActiveStencilFaceEXT(c, a0)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glActiveStencilFaceEXT(ctx, a0)
}

/// Mesa: main/arbprogram.c _mesa_BindProgramARB.
#[win32_derive::dllexport]
pub fn glBindProgramARB(ctx: &mut Context, a0: u32, a1: u32) {
    if list::save(move |c| glBindProgramARB(c, a0, a1)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBindProgramARB(ctx, a0, a1)
}

/// Mesa: main/blend.c _mesa_BlendColor.
#[win32_derive::dllexport]
pub fn glBlendColorEXT(ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    if list::save(move |c| glBlendColorEXT(c, a0, a1, a2, a3)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBlendColorEXT(ctx, a0, a1, a2, a3)
}

/// Mesa: main/blend.c _mesa_BlendEquation.
#[win32_derive::dllexport]
pub fn glBlendEquationEXT(ctx: &mut Context, a0: u32) {
    if list::save(move |c| glBlendEquationEXT(c, a0)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBlendEquationEXT(ctx, a0)
}

/// Mesa: main/blend.c _mesa_BlendFuncSeparate.
#[win32_derive::dllexport]
pub fn glBlendFuncSeparateEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if list::save(move |c| glBlendFuncSeparateEXT(c, a0, a1, a2, a3)) || !list::outside_begin_end()
    {
        return;
    }
    crate::gl::exports::glBlendFuncSeparateEXT(ctx, a0, a1, a2, a3)
}

/// Mesa: main/teximage.c _mesa_CompressedTexImage2D (dlist snapshot: main/dlist.c).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glCompressedTexImage2DARB(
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
    let is_proxy = a0 == 0x8064 || a0 == 0x851B; // PROXY_TEXTURE_2D / PROXY_TEXTURE_CUBE_MAP
    if !is_proxy && list::compiling() {
        let data: Option<Arc<[u8]>> = if a3 > 0 && a4 > 0 {
            crate::guest::user_bytes(&ctx.memory, a7, a6 as usize).map(Arc::from)
        } else {
            None
        };
        let saved = data.clone();
        if list::save(move |_| {
            if list::outside_begin_end() {
                crate::gl::exports::compressed_tex_image_bytes(
                    a0,
                    a1,
                    a2,
                    a3,
                    a4,
                    saved.as_deref(),
                );
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::compressed_tex_image_bytes(a0, a1, a2, a3, a4, data.as_deref());
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glCompressedTexImage2DARB(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
}

/// Mesa: main/depth.c _mesa_DepthBoundsEXT.
#[win32_derive::dllexport]
pub fn glDepthBoundsEXT(ctx: &mut Context, a0: f64, a1: f64) {
    if list::save(move |c| glDepthBoundsEXT(c, a0, a1)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glDepthBoundsEXT(ctx, a0, a1)
}

/// Mesa: main/draw.c _mesa_DrawRangeElements (dlist snapshot: main/dlist.c).
#[win32_derive::dllexport]
pub fn glDrawRangeElementsEXT(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) {
    if list::compiling() {
        let snap = Arc::new(crate::gl::exports::snapshot_list_range_elements(
            ctx, a0, a1, a2, a3, a4, a5,
        ));
        let saved = snap.clone();
        if list::save(move |c| {
            if list::outside_begin_end() {
                crate::gl::exports::draw_saved_list(c, a0, &saved);
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::draw_saved_list(ctx, a0, &snap);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glDrawRangeElementsEXT(ctx, a0, a1, a2, a3, a4, a5)
}

/// Mesa: main/arbprogram.c _mesa_ProgramEnvParameter4fARB.
#[win32_derive::dllexport]
pub fn glProgramEnvParameter4fARB(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: f32,
    a3: f32,
    a4: f32,
    a5: f32,
) {
    if list::save(move |c| glProgramEnvParameter4fARB(c, a0, a1, a2, a3, a4, a5))
        || !list::outside_begin_end()
    {
        return;
    }
    crate::gl::exports::glProgramEnvParameter4fARB(ctx, a0, a1, a2, a3, a4, a5)
}

/// Mesa: main/arbprogram.c _mesa_ProgramEnvParameter4fvARB.
#[win32_derive::dllexport]
pub fn glProgramEnvParameter4fvARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    let x = ctx.memory.read::<f32>(a2);
    let y = ctx.memory.read::<f32>(a2.wrapping_add(4));
    let z = ctx.memory.read::<f32>(a2.wrapping_add(8));
    let w = ctx.memory.read::<f32>(a2.wrapping_add(12));
    glProgramEnvParameter4fARB(ctx, a0, a1, x, y, z, w)
}

/// Mesa: main/arbprogram.c _mesa_ProgramLocalParameter4fARB.
#[win32_derive::dllexport]
pub fn glProgramLocalParameter4fARB(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: f32,
    a3: f32,
    a4: f32,
    a5: f32,
) {
    if list::save(move |c| glProgramLocalParameter4fARB(c, a0, a1, a2, a3, a4, a5))
        || !list::outside_begin_end()
    {
        return;
    }
    crate::gl::exports::glProgramLocalParameter4fARB(ctx, a0, a1, a2, a3, a4, a5)
}

/// Mesa: main/arbprogram.c _mesa_ProgramLocalParameter4fvARB.
#[win32_derive::dllexport]
pub fn glProgramLocalParameter4fvARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    let x = ctx.memory.read::<f32>(a2);
    let y = ctx.memory.read::<f32>(a2.wrapping_add(4));
    let z = ctx.memory.read::<f32>(a2.wrapping_add(8));
    let w = ctx.memory.read::<f32>(a2.wrapping_add(12));
    glProgramLocalParameter4fARB(ctx, a0, a1, x, y, z, w)
}

/// Mesa: main/arbprogram.c _mesa_ProgramStringARB (dlist snapshot: main/dlist.c).
#[win32_derive::dllexport]
pub fn glProgramStringARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if list::compiling() {
        let text: Option<Arc<str>> = crate::guest::user_bytes(&ctx.memory, a3, a2 as usize)
            .map(|b| Arc::from(String::from_utf8_lossy(b).into_owned()));
        let saved = text.clone();
        if list::save(move |_| {
            if list::outside_begin_end()
                && let Some(s) = saved.as_deref()
            {
                crate::gl::exports::program_string_str(a0, s);
            }
        }) {
            return;
        }
        if list::outside_begin_end()
            && let Some(s) = text.as_deref()
        {
            crate::gl::exports::program_string_str(a0, s);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glProgramStringARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/teximage.c _mesa_TexImage3D (dlist snapshot: main/dlist.c).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glTexImage3DEXT(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
    a9: u32,
) {
    let is_proxy = a0 == 0x8070; // GL_PROXY_TEXTURE_3D
    if !is_proxy && list::compiling() {
        let data: Option<Arc<[u8]>> =
            crate::gl::exports::snapshot_tex_rgba(ctx, a3, a4, a5, a7, a8, a9).map(Arc::from);
        let saved = data.clone();
        if list::save(move |_| {
            if list::outside_begin_end() {
                crate::gl::exports::tex_image_rgba(a0, a1, a2, a3, a4, a5, saved.as_deref());
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::tex_image_rgba(a0, a1, a2, a3, a4, a5, data.as_deref());
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glTexImage3DEXT(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9)
}

/// Mesa: main/teximage.c _mesa_TexSubImage3D (OpenGL 1.2).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glTexSubImage3D(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
    a9: u32,
    a10: u32,
) {
    if list::compiling() {
        let data: Option<Arc<[u8]>> =
            crate::gl::exports::snapshot_tex_rgba(ctx, a5, a6, a7, a8, a9, a10).map(Arc::from);
        let saved = data.clone();
        if list::save(move |_| {
            if list::outside_begin_end() {
                crate::gl::exports::tex_sub_image_3d_rgba(
                    a0,
                    a1,
                    a2,
                    a3,
                    a4,
                    a5,
                    a6,
                    a7,
                    saved.as_deref(),
                );
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::tex_sub_image_3d_rgba(
                a0,
                a1,
                a2,
                a3,
                a4,
                a5,
                a6,
                a7,
                data.as_deref(),
            );
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glTexSubImage3D(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10)
}

/// Mesa: main/teximage.c _mesa_TexSubImage3D (EXT_texture3D).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glTexSubImage3DEXT(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
    a9: u32,
    a10: u32,
) {
    glTexSubImage3D(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10)
}

// ---- Never compiled into display lists, forbidden inside glBegin/glEnd (GL 1.5 spec 5.4,
//      ARB_vertex_buffer_object, ARB_vertex_program; Mesa main/dlist.c).

/// Mesa: main/bufferobj.c _mesa_BindBuffer (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glBindBufferARB(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBindBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_BufferData (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glBufferDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBufferDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_BufferSubData (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glBufferSubDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_DeleteBuffers (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glDeleteBuffersARB(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glDeleteBuffersARB(ctx, a0, a1)
}

/// Mesa: main/arbprogram.c _mesa_DeleteProgramsARB (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glDeleteProgramsARB(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glDeleteProgramsARB(ctx, a0, a1)
}

/// Mesa: main/varray.c _mesa_DisableVertexAttribArray (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glDisableVertexAttribArrayARB(ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glDisableVertexAttribArrayARB(ctx, a0)
}

/// Mesa: main/varray.c _mesa_EnableVertexAttribArray (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glEnableVertexAttribArrayARB(ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glEnableVertexAttribArrayARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_GenBuffers (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGenBuffersARB(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGenBuffersARB(ctx, a0, a1)
}

/// Mesa: main/arbprogram.c _mesa_GenProgramsARB (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGenProgramsARB(ctx: &mut Context, a0: u32, a1: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGenProgramsARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferParameteriv (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGetBufferParameterivARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGetBufferParameterivARB(ctx, a0, a1, a2)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferSubData (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGetBufferSubDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGetBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/texgetimage.c _mesa_GetCompressedTexImage (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGetCompressedTexImageARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGetCompressedTexImageARB(ctx, a0, a1, a2)
}

/// Mesa: main/arbprogram.c _mesa_GetProgramivARB (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glGetProgramivARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGetProgramivARB(ctx, a0, a1, a2)
}

/// Mesa: main/bufferobj.c _mesa_IsBuffer (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glIsBufferARB(ctx: &mut Context, a0: u32) -> u32 {
    if !list::outside_begin_end() {
        return 0;
    }
    crate::gl::exports::glIsBufferARB(ctx, a0)
}

/// Mesa: main/arbprogram.c _mesa_IsProgramARB (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glIsProgramARB(ctx: &mut Context, a0: u32) -> u32 {
    if !list::outside_begin_end() {
        return 0;
    }
    crate::gl::exports::glIsProgramARB(ctx, a0)
}

/// GL_ARB_vertex_buffer_object (never compiled into display lists, as every query).
// Wine: include/wine/wgl.h glGetBufferPointervARB
#[win32_derive::dllexport]
pub fn glGetBufferPointervARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glGetBufferPointervARB(ctx, a0, a1, a2)
}

/// Mesa: main/bufferobj.c _mesa_MapBuffer (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glMapBufferARB(ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    if !list::outside_begin_end() {
        return 0;
    }
    crate::gl::exports::glMapBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_UnmapBuffer (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glUnmapBufferARB(ctx: &mut Context, a0: u32) -> u32 {
    if !list::outside_begin_end() {
        return 0;
    }
    crate::gl::exports::glUnmapBufferARB(ctx, a0)
}

/// Mesa: main/varray.c _mesa_VertexAttribPointer (never compiled into display lists).
#[win32_derive::dllexport]
pub fn glVertexAttribPointerARB(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glVertexAttribPointerARB(ctx, a0, a1, a2, a3, a4, a5)
}

// ---- Vertex attribute commands: compiled into display lists AND allowed inside glBegin/glEnd.

/// Mesa: main/vtxfmt.c MultiTexCoord3fARB.
#[win32_derive::dllexport]
pub fn glMultiTexCoord3fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32) {
    if list::save(move |c| glMultiTexCoord3fARB(c, a0, a1, a2, a3)) {
        return;
    }
    crate::gl::exports::glMultiTexCoord3fARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3fvARB.
#[win32_derive::dllexport]
pub fn glMultiTexCoord3fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f32>(a1);
    let t = ctx.memory.read::<f32>(a1.wrapping_add(4));
    let r = ctx.memory.read::<f32>(a1.wrapping_add(8));
    glMultiTexCoord3fARB(ctx, a0, s, t, r)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4fARB.
#[win32_derive::dllexport]
pub fn glMultiTexCoord4fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    if list::save(move |c| glMultiTexCoord4fARB(c, a0, a1, a2, a3, a4)) {
        return;
    }
    crate::gl::exports::glMultiTexCoord4fARB(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4fvARB.
#[win32_derive::dllexport]
pub fn glMultiTexCoord4fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f32>(a1);
    let t = ctx.memory.read::<f32>(a1.wrapping_add(4));
    let r = ctx.memory.read::<f32>(a1.wrapping_add(8));
    let q = ctx.memory.read::<f32>(a1.wrapping_add(12));
    glMultiTexCoord4fARB(ctx, a0, s, t, r, q)
}

/// Mesa: main/vtxfmt.c VertexAttrib4fARB.
#[win32_derive::dllexport]
pub fn glVertexAttrib4fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    if list::save(move |c| glVertexAttrib4fARB(c, a0, a1, a2, a3, a4)) {
        return;
    }
    crate::gl::exports::glVertexAttrib4fARB(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c VertexAttrib4fvARB.
#[win32_derive::dllexport]
pub fn glVertexAttrib4fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    let x = ctx.memory.read::<f32>(a1);
    let y = ctx.memory.read::<f32>(a1.wrapping_add(4));
    let z = ctx.memory.read::<f32>(a1.wrapping_add(8));
    let w = ctx.memory.read::<f32>(a1.wrapping_add(12));
    glVertexAttrib4fARB(ctx, a0, x, y, z, w)
}

// ---- WGL entry points (not GL commands).

/// Wine: dlls/opengl32/wgl.c wglGetExtensionsStringARB.
#[win32_derive::dllexport]
pub fn wglGetExtensionsStringARB(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::wglGetExtensionsStringARB(ctx, a0)
}

/// Wine: dlls/opengl32/wgl.c wglGetExtensionsStringEXT.
#[win32_derive::dllexport]
pub fn wglGetExtensionsStringEXT(ctx: &mut Context) -> u32 {
    crate::gl::exports::wglGetExtensionsStringEXT(ctx)
}

/// Wine: dlls/opengl32/wgl.c wglGetSwapIntervalEXT.
#[win32_derive::dllexport]
pub fn wglGetSwapIntervalEXT(ctx: &mut Context) -> u32 {
    crate::gl::exports::wglGetSwapIntervalEXT(ctx)
}

/// Wine: dlls/opengl32/wgl.c wglSwapIntervalEXT.
#[win32_derive::dllexport]
pub fn wglSwapIntervalEXT(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::wglSwapIntervalEXT(ctx, a0)
}

// ---- Un-suffixed OpenGL 1.2-1.5 core entry points (OpenGL 1.2-1.5 spec).

/// Mesa: main/texstate.c _mesa_ActiveTexture (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glActiveTexture(ctx: &mut Context, a0: u32) {
    if list::save(move |c| glActiveTexture(c, a0)) || !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glActiveTextureARB(ctx, a0)
}

/// Mesa: main/texstate.c _mesa_ClientActiveTexture (OpenGL 1.3: client state, never compiled).
#[win32_derive::dllexport]
pub fn glClientActiveTexture(ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    crate::gl::exports::glClientActiveTextureARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_BindBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBindBuffer(ctx: &mut Context, a0: u32, a1: u32) {
    glBindBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_GenBuffers (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGenBuffers(ctx: &mut Context, a0: u32, a1: u32) {
    glGenBuffersARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_DeleteBuffers (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glDeleteBuffers(ctx: &mut Context, a0: u32, a1: u32) {
    glDeleteBuffersARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_IsBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glIsBuffer(ctx: &mut Context, a0: u32) -> u32 {
    glIsBufferARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_BufferData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBufferData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glBufferDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_BufferSubData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBufferSubData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferSubData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGetBufferSubData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glGetBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// OpenGL 1.5's name.
// Wine: include/wine/wgl.h glGetBufferPointervARB
#[win32_derive::dllexport]
pub fn glGetBufferPointerv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    glGetBufferPointervARB(ctx, a0, a1, a2)
}

/// Mesa: main/bufferobj.c _mesa_MapBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glMapBuffer(ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    glMapBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_UnmapBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glUnmapBuffer(ctx: &mut Context, a0: u32) -> u32 {
    glUnmapBufferARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferParameteriv (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGetBufferParameteriv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    glGetBufferParameterivARB(ctx, a0, a1, a2)
}

/// Mesa: main/blend.c _mesa_BlendColor (OpenGL 1.2/1.4).
#[win32_derive::dllexport]
pub fn glBlendColor(ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    glBlendColorEXT(ctx, a0, a1, a2, a3)
}

/// Mesa: main/blend.c _mesa_BlendEquation (OpenGL 1.2/1.4).
#[win32_derive::dllexport]
pub fn glBlendEquation(ctx: &mut Context, a0: u32) {
    glBlendEquationEXT(ctx, a0)
}

/// Mesa: main/blend.c _mesa_BlendFuncSeparate (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glBlendFuncSeparate(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glBlendFuncSeparateEXT(ctx, a0, a1, a2, a3)
}

/// Mesa: main/teximage.c _mesa_TexImage3D (OpenGL 1.2).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glTexImage3D(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
    a9: u32,
) {
    glTexImage3DEXT(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9)
}

/// Mesa: main/teximage.c _mesa_CompressedTexImage2D (OpenGL 1.3).
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn glCompressedTexImage2D(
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
    glCompressedTexImage2DARB(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
}

/// Mesa: main/texgetimage.c _mesa_GetCompressedTexImage (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glGetCompressedTexImage(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    glGetCompressedTexImageARB(ctx, a0, a1, a2)
}

/// Mesa: main/draw.c _mesa_DrawRangeElements (OpenGL 1.2).
#[win32_derive::dllexport]
pub fn glDrawRangeElements(
    ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) {
    glDrawRangeElementsEXT(ctx, a0, a1, a2, a3, a4, a5)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1f(ctx: &mut Context, a0: u32, a1: f32) {
    if list::save(move |c| glMultiTexCoord1f(c, a0, a1)) {
        return;
    }
    crate::gl::exports::glMultiTexCoord1fARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1fv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f32>(a1);
    glMultiTexCoord1f(ctx, a0, s)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1d(ctx: &mut Context, a0: u32, a1: f64) {
    glMultiTexCoord1f(ctx, a0, a1 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1dv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f64>(a1);
    glMultiTexCoord1f(ctx, a0, s as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1i(ctx: &mut Context, a0: u32, a1: u32) {
    glMultiTexCoord1f(ctx, a0, a1 as i32 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1iv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i32>(a1);
    glMultiTexCoord1f(ctx, a0, s as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1s(ctx: &mut Context, a0: u32, a1: u32) {
    glMultiTexCoord1f(ctx, a0, a1 as i16 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1sv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i16>(a1);
    glMultiTexCoord1f(ctx, a0, s as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2f(ctx: &mut Context, a0: u32, a1: f32, a2: f32) {
    if list::save(move |c| glMultiTexCoord2f(c, a0, a1, a2)) {
        return;
    }
    crate::gl::exports::glMultiTexCoord2fARB(ctx, a0, a1, a2)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2fv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f32>(a1);
    let t = ctx.memory.read::<f32>(a1.wrapping_add(4));
    glMultiTexCoord2f(ctx, a0, s, t)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2d(ctx: &mut Context, a0: u32, a1: f64, a2: f64) {
    glMultiTexCoord2f(ctx, a0, a1 as f32, a2 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2dv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f64>(a1);
    let t = ctx.memory.read::<f64>(a1.wrapping_add(8));
    glMultiTexCoord2f(ctx, a0, s as f32, t as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2i(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    glMultiTexCoord2f(ctx, a0, a1 as i32 as f32, a2 as i32 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2iv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i32>(a1);
    let t = ctx.memory.read::<i32>(a1.wrapping_add(4));
    glMultiTexCoord2f(ctx, a0, s as f32, t as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2s(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    glMultiTexCoord2f(ctx, a0, a1 as i16 as f32, a2 as i16 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2sv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i16>(a1);
    let t = ctx.memory.read::<i16>(a1.wrapping_add(2));
    glMultiTexCoord2f(ctx, a0, s as f32, t as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3f(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32) {
    glMultiTexCoord3fARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3fv(ctx: &mut Context, a0: u32, a1: u32) {
    glMultiTexCoord3fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3d(ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: f64) {
    glMultiTexCoord3fARB(ctx, a0, a1 as f32, a2 as f32, a3 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3dv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f64>(a1);
    let t = ctx.memory.read::<f64>(a1.wrapping_add(8));
    let r = ctx.memory.read::<f64>(a1.wrapping_add(16));
    glMultiTexCoord3fARB(ctx, a0, s as f32, t as f32, r as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3i(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glMultiTexCoord3fARB(
        ctx,
        a0,
        a1 as i32 as f32,
        a2 as i32 as f32,
        a3 as i32 as f32,
    )
}

/// Mesa: main/vtxfmt.c MultiTexCoord3iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3iv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i32>(a1);
    let t = ctx.memory.read::<i32>(a1.wrapping_add(4));
    let r = ctx.memory.read::<i32>(a1.wrapping_add(8));
    glMultiTexCoord3fARB(ctx, a0, s as f32, t as f32, r as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3s(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glMultiTexCoord3fARB(
        ctx,
        a0,
        a1 as i16 as f32,
        a2 as i16 as f32,
        a3 as i16 as f32,
    )
}

/// Mesa: main/vtxfmt.c MultiTexCoord3sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3sv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i16>(a1);
    let t = ctx.memory.read::<i16>(a1.wrapping_add(2));
    let r = ctx.memory.read::<i16>(a1.wrapping_add(4));
    glMultiTexCoord3fARB(ctx, a0, s as f32, t as f32, r as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4f(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    glMultiTexCoord4fARB(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4fv(ctx: &mut Context, a0: u32, a1: u32) {
    glMultiTexCoord4fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4d(ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: f64, a4: f64) {
    glMultiTexCoord4fARB(ctx, a0, a1 as f32, a2 as f32, a3 as f32, a4 as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4dv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f64>(a1);
    let t = ctx.memory.read::<f64>(a1.wrapping_add(8));
    let r = ctx.memory.read::<f64>(a1.wrapping_add(16));
    let q = ctx.memory.read::<f64>(a1.wrapping_add(24));
    glMultiTexCoord4fARB(ctx, a0, s as f32, t as f32, r as f32, q as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4i(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    glMultiTexCoord4fARB(
        ctx,
        a0,
        a1 as i32 as f32,
        a2 as i32 as f32,
        a3 as i32 as f32,
        a4 as i32 as f32,
    )
}

/// Mesa: main/vtxfmt.c MultiTexCoord4iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4iv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i32>(a1);
    let t = ctx.memory.read::<i32>(a1.wrapping_add(4));
    let r = ctx.memory.read::<i32>(a1.wrapping_add(8));
    let q = ctx.memory.read::<i32>(a1.wrapping_add(12));
    glMultiTexCoord4fARB(ctx, a0, s as f32, t as f32, r as f32, q as f32)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4s(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    glMultiTexCoord4fARB(
        ctx,
        a0,
        a1 as i16 as f32,
        a2 as i16 as f32,
        a3 as i16 as f32,
        a4 as i16 as f32,
    )
}

/// Mesa: main/vtxfmt.c MultiTexCoord4sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4sv(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<i16>(a1);
    let t = ctx.memory.read::<i16>(a1.wrapping_add(2));
    let r = ctx.memory.read::<i16>(a1.wrapping_add(4));
    let q = ctx.memory.read::<i16>(a1.wrapping_add(6));
    glMultiTexCoord4fARB(ctx, a0, s as f32, t as f32, r as f32, q as f32)
}

/// Mesa: main/draw.c _mesa_MultiDrawArrays (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glMultiDrawArrays(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if list::compiling() {
        let snap = Arc::new(crate::gl::exports::snapshot_list_multi_arrays(
            ctx, a0, a1, a2, a3,
        ));
        let saved = snap.clone();
        if list::save(move |c| {
            if list::outside_begin_end() {
                crate::gl::exports::draw_saved_multi_list(c, a0, &saved);
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::draw_saved_multi_list(ctx, a0, &snap);
        }
        return;
    }
    crate::gl::exports::glMultiDrawArrays(ctx, a0, a1, a2, a3)
}

/// Mesa: main/draw.c _mesa_MultiDrawArrays (EXT_multi_draw_arrays).
#[win32_derive::dllexport]
pub fn glMultiDrawArraysEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    glMultiDrawArrays(ctx, a0, a1, a2, a3)
}

/// Mesa: main/draw.c _mesa_MultiDrawElements (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glMultiDrawElements(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    if list::compiling() {
        let snap = Arc::new(crate::gl::exports::snapshot_list_multi_elements(
            ctx, a0, a1, a2, a3, a4,
        ));
        let saved = snap.clone();
        if list::save(move |c| {
            if list::outside_begin_end() {
                crate::gl::exports::draw_saved_multi_list(c, a0, &saved);
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            crate::gl::exports::draw_saved_multi_list(ctx, a0, &snap);
        }
        return;
    }
    crate::gl::exports::glMultiDrawElements(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/draw.c _mesa_MultiDrawElements (EXT_multi_draw_arrays).
#[win32_derive::dllexport]
pub fn glMultiDrawElementsEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    glMultiDrawElements(ctx, a0, a1, a2, a3, a4)
}

#[cfg(test)]
mod tests_buffer_pointer;
#[cfg(test)]
mod tests_buffer_pointer_freed;
#[cfg(test)]
mod tests_buffer_pointer_replaced;
#[cfg(all(test, feature = "x64"))]
mod tests_buffer_pointer_x64;
#[cfg(test)]
mod tests_gl12_15_aliases;
#[cfg(test)]
mod tests_multidraw;
