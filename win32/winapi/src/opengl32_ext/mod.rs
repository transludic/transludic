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
    "glBindBufferARB",
    "glBindProgramARB",
    "glBlendColorEXT",
    "glBlendEquationEXT",
    "glBlendFuncSeparateEXT",
    "glBufferDataARB",
    "glBufferSubDataARB",
    "glCompressedTexImage2DARB",
    "glDeleteBuffersARB",
    "glDeleteProgramsARB",
    "glDepthBoundsEXT",
    "glDisableVertexAttribArrayARB",
    "glDrawRangeElementsEXT",
    "glEnableVertexAttribArrayARB",
    "glGenBuffersARB",
    "glGenProgramsARB",
    "glGetBufferParameterivARB",
    "glGetBufferSubDataARB",
    "glGetCompressedTexImageARB",
    "glGetProgramivARB",
    "glIsBufferARB",
    "glIsProgramARB",
    "glMapBufferARB",
    "glMultiTexCoord3fARB",
    "glMultiTexCoord3fvARB",
    "glMultiTexCoord4fARB",
    "glMultiTexCoord4fvARB",
    "glProgramEnvParameter4fARB",
    "glProgramEnvParameter4fvARB",
    "glProgramLocalParameter4fARB",
    "glProgramLocalParameter4fvARB",
    "glProgramStringARB",
    "glTexImage3DEXT",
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
