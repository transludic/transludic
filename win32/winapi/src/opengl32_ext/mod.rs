//! The OpenGL extension entry points wglGetProcAddress hands out with the compatibility
//! front end current (gl/): ARB_multitexture, ARB_vertex_buffer_object, ARB_vertex_program
//! and ARB_fragment_program, texture compression, EXT_stencil_two_side, the WGL extension
//! strings and swap control. Programs opt in with `dynamic opengl32_ext` in their layout.
//! Generated from the GL headers' prototypes; the bodies are gl/exports.rs.
// provenance-file: other-MIT Khronos GL headers (prototypes; factual) (MIT)

#![allow(non_snake_case, unused_variables)]

use crate::Context;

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

#[win32_derive::dllexport]
pub fn glActiveStencilFaceEXT(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glActiveStencilFaceEXT(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glBindBufferARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glBindBufferARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glBindProgramARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glBindProgramARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glBlendColorEXT(ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    crate::gl::exports::glBlendColorEXT(ctx, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn glBlendEquationEXT(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glBlendEquationEXT(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glBlendFuncSeparateEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBlendFuncSeparateEXT(ctx, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn glBufferDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBufferDataARB(ctx, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn glBufferSubDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBufferSubDataARB(ctx, a0, a1, a2, a3)
}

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
    crate::gl::exports::glCompressedTexImage2DARB(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
}

#[win32_derive::dllexport]
pub fn glDeleteBuffersARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glDeleteBuffersARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glDeleteProgramsARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glDeleteProgramsARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glDepthBoundsEXT(ctx: &mut Context, a0: f64, a1: f64) {
    crate::gl::exports::glDepthBoundsEXT(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glDisableVertexAttribArrayARB(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glDisableVertexAttribArrayARB(ctx, a0)
}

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
    crate::gl::exports::glDrawRangeElementsEXT(ctx, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn glEnableVertexAttribArrayARB(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glEnableVertexAttribArrayARB(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glGenBuffersARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glGenBuffersARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glGenProgramsARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glGenProgramsARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glGetBufferParameterivARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glGetBufferParameterivARB(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glGetBufferSubDataARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glGetBufferSubDataARB(ctx, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn glGetCompressedTexImageARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glGetCompressedTexImageARB(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glGetProgramivARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glGetProgramivARB(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glIsBufferARB(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::glIsBufferARB(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glIsProgramARB(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::glIsProgramARB(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glMapBufferARB(ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::gl::exports::glMapBufferARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord3fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32) {
    crate::gl::exports::glMultiTexCoord3fARB(ctx, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord3fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord3fvARB(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord4fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    crate::gl::exports::glMultiTexCoord4fARB(ctx, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord4fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord4fvARB(ctx, a0, a1)
}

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
    crate::gl::exports::glProgramEnvParameter4fARB(ctx, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn glProgramEnvParameter4fvARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glProgramEnvParameter4fvARB(ctx, a0, a1, a2)
}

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
    crate::gl::exports::glProgramLocalParameter4fARB(ctx, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn glProgramLocalParameter4fvARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glProgramLocalParameter4fvARB(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glProgramStringARB(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glProgramStringARB(ctx, a0, a1, a2, a3)
}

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
    crate::gl::exports::glTexImage3DEXT(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9)
}

#[win32_derive::dllexport]
pub fn glUnmapBufferARB(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::glUnmapBufferARB(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glVertexAttrib4fARB(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    crate::gl::exports::glVertexAttrib4fARB(ctx, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn glVertexAttrib4fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glVertexAttrib4fvARB(ctx, a0, a1)
}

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
    crate::gl::exports::glVertexAttribPointerARB(ctx, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn wglGetExtensionsStringARB(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::wglGetExtensionsStringARB(ctx, a0)
}

#[win32_derive::dllexport]
pub fn wglGetExtensionsStringEXT(ctx: &mut Context) -> u32 {
    crate::gl::exports::wglGetExtensionsStringEXT(ctx)
}

#[win32_derive::dllexport]
pub fn wglGetSwapIntervalEXT(ctx: &mut Context) -> u32 {
    crate::gl::exports::wglGetSwapIntervalEXT(ctx)
}

#[win32_derive::dllexport]
pub fn wglSwapIntervalEXT(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::wglSwapIntervalEXT(ctx, a0)
}

// ---- Un-suffixed OpenGL 1.2-1.5 core entry points (OpenGL 1.2-1.5 spec).

/// Mesa: main/texstate.c _mesa_ActiveTexture (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glActiveTexture(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glActiveTextureARB(ctx, a0)
}

/// Mesa: main/texstate.c _mesa_ClientActiveTexture (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glClientActiveTexture(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glClientActiveTextureARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_BindBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBindBuffer(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glBindBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_GenBuffers (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGenBuffers(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glGenBuffersARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_DeleteBuffers (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glDeleteBuffers(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glDeleteBuffersARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_IsBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glIsBuffer(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::glIsBufferARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_BufferData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBufferData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBufferDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_BufferSubData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glBufferSubData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferSubData (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGetBufferSubData(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glGetBufferSubDataARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/bufferobj.c _mesa_MapBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glMapBuffer(ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::gl::exports::glMapBufferARB(ctx, a0, a1)
}

/// Mesa: main/bufferobj.c _mesa_UnmapBuffer (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glUnmapBuffer(ctx: &mut Context, a0: u32) -> u32 {
    crate::gl::exports::glUnmapBufferARB(ctx, a0)
}

/// Mesa: main/bufferobj.c _mesa_GetBufferParameteriv (OpenGL 1.5).
#[win32_derive::dllexport]
pub fn glGetBufferParameteriv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glGetBufferParameterivARB(ctx, a0, a1, a2)
}

/// Mesa: main/blend.c _mesa_BlendColor (OpenGL 1.2/1.4).
#[win32_derive::dllexport]
pub fn glBlendColor(ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    crate::gl::exports::glBlendColorEXT(ctx, a0, a1, a2, a3)
}

/// Mesa: main/blend.c _mesa_BlendEquation (OpenGL 1.2/1.4).
#[win32_derive::dllexport]
pub fn glBlendEquation(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glBlendEquationEXT(ctx, a0)
}

/// Mesa: main/blend.c _mesa_BlendFuncSeparate (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glBlendFuncSeparate(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glBlendFuncSeparateEXT(ctx, a0, a1, a2, a3)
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
    crate::gl::exports::glTexSubImage3D(ctx, a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10)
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
    crate::gl::exports::glCompressedTexImage2DARB(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
}

/// Mesa: main/texgetimage.c _mesa_GetCompressedTexImage (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glGetCompressedTexImage(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glGetCompressedTexImageARB(ctx, a0, a1, a2)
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
    crate::gl::exports::glDrawRangeElementsEXT(ctx, a0, a1, a2, a3, a4, a5)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1f(ctx: &mut Context, a0: u32, a1: f32) {
    crate::gl::exports::glMultiTexCoord1fARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1fv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1d(ctx: &mut Context, a0: u32, a1: f64) {
    crate::gl::exports::glMultiTexCoord1d(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1dv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1dv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1i(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1i(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1iv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1iv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1s(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1s(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord1sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord1sv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord1sv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2f(ctx: &mut Context, a0: u32, a1: f32, a2: f32) {
    crate::gl::exports::glMultiTexCoord2fARB(ctx, a0, a1, a2)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2fv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord2fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2d(ctx: &mut Context, a0: u32, a1: f64, a2: f64) {
    crate::gl::exports::glMultiTexCoord2d(ctx, a0, a1, a2)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2dv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord2dv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2i(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glMultiTexCoord2i(ctx, a0, a1, a2)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2iv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord2iv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2s(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glMultiTexCoord2s(ctx, a0, a1, a2)
}

/// Mesa: main/vtxfmt.c MultiTexCoord2sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord2sv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord2sv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3f(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32) {
    crate::gl::exports::glMultiTexCoord3fARB(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3fv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord3fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3d(ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: f64) {
    crate::gl::exports::glMultiTexCoord3d(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3dv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord3dv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3i(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glMultiTexCoord3i(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3iv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord3iv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3s(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glMultiTexCoord3s(ctx, a0, a1, a2, a3)
}

/// Mesa: main/vtxfmt.c MultiTexCoord3sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord3sv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord3sv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4f (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4f(ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: f32, a4: f32) {
    crate::gl::exports::glMultiTexCoord4fARB(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4fv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4fv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord4fvARB(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4d (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4d(ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: f64, a4: f64) {
    crate::gl::exports::glMultiTexCoord4d(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4dv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4dv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord4dv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4i (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4i(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glMultiTexCoord4i(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4iv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4iv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord4iv(ctx, a0, a1)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4s (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4s(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glMultiTexCoord4s(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/vtxfmt.c MultiTexCoord4sv (OpenGL 1.3).
#[win32_derive::dllexport]
pub fn glMultiTexCoord4sv(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glMultiTexCoord4sv(ctx, a0, a1)
}

/// Mesa: main/draw.c _mesa_MultiDrawArrays (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glMultiDrawArrays(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glMultiDrawArrays(ctx, a0, a1, a2, a3)
}

/// Mesa: main/draw.c _mesa_MultiDrawArrays (EXT_multi_draw_arrays).
#[win32_derive::dllexport]
pub fn glMultiDrawArraysEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::gl::exports::glMultiDrawArrays(ctx, a0, a1, a2, a3)
}

/// Mesa: main/draw.c _mesa_MultiDrawElements (OpenGL 1.4).
#[win32_derive::dllexport]
pub fn glMultiDrawElements(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glMultiDrawElements(ctx, a0, a1, a2, a3, a4)
}

/// Mesa: main/draw.c _mesa_MultiDrawElements (EXT_multi_draw_arrays).
#[win32_derive::dllexport]
pub fn glMultiDrawElementsEXT(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glMultiDrawElements(ctx, a0, a1, a2, a3, a4)
}

#[cfg(test)]
mod tests_gl12_15_aliases;
#[cfg(test)]
mod tests_multidraw;
