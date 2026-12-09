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
pub fn glAreTexturesResident(ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::gl::exports::glAreTexturesResident(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glCallList(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glCallList", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glCallLists(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glCallLists",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glClearAccum(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    crate::unimplemented_call!(
        "opengl32!glClearAccum",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glClearIndex(_ctx: &mut Context, a0: f32) {
    crate::unimplemented_call!("opengl32!glClearIndex", 0u32, a0.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glColor3b(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glColor3b", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3bv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3bv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    crate::unimplemented_call!("opengl32!glColor3d", 0u32);
}

#[win32_derive::dllexport]
pub fn glColor3dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glColor3i", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glColor3s", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3ui(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glColor3ui", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3uiv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3uiv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3us(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glColor3us", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glColor3usv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor3usv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4b(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glColor4b",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glColor4bv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4bv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    crate::unimplemented_call!("opengl32!glColor4d", 0u32);
}

#[win32_derive::dllexport]
pub fn glColor4dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glColor4i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glColor4iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glColor4s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glColor4sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4ui(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glColor4ui",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glColor4uiv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4uiv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glColor4us(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glColor4us",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glColor4usv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glColor4usv", 0u32, a0 as u32);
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
    crate::gl::exports::glCopyTexImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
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
    crate::gl::exports::glCopyTexSubImage2D(ctx, a0, a1, a2, a3, a4, a5, a6, a7)
}

#[win32_derive::dllexport]
pub fn glDeleteLists(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glDeleteLists", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glEdgeFlag(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEdgeFlag", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEdgeFlagPointer(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glEdgeFlagPointer", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glEdgeFlagv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEdgeFlagv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEndList(_ctx: &mut Context) {
    crate::unimplemented_call!("opengl32!glEndList", 0u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord1d(_ctx: &mut Context, a0: f64) {
    crate::unimplemented_call!("opengl32!glEvalCoord1d", 0u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord1dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEvalCoord1dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord1f(_ctx: &mut Context, a0: f32) {
    crate::unimplemented_call!("opengl32!glEvalCoord1f", 0u32, a0.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord1fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEvalCoord1fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord2d(_ctx: &mut Context, a0: f64, a1: f64) {
    crate::unimplemented_call!("opengl32!glEvalCoord2d", 0u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord2dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEvalCoord2dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEvalCoord2f(_ctx: &mut Context, a0: f32, a1: f32) {
    crate::unimplemented_call!(
        "opengl32!glEvalCoord2f",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glEvalCoord2fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEvalCoord2fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEvalMesh1(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glEvalMesh1",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glEvalMesh2(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::unimplemented_call!(
        "opengl32!glEvalMesh2",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32,
        a4 as u32
    );
}

#[win32_derive::dllexport]
pub fn glEvalPoint1(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glEvalPoint1", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glEvalPoint2(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glEvalPoint2", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glFeedbackBuffer(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glFeedbackBuffer",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGenLists(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("opengl32!glGenLists", 0u32, a0 as u32)
}

#[win32_derive::dllexport]
pub fn glGetClipPlane(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetClipPlane", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetLightfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetLightfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetLightiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetLightiv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetMapdv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glGetMapdv", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glGetMapfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glGetMapfv", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glGetMapiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glGetMapiv", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glGetMaterialfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetMaterialfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetMaterialiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetMaterialiv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetPixelMapfv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetPixelMapfv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetPixelMapuiv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetPixelMapuiv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetPixelMapusv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetPixelMapusv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetPointerv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glGetPointerv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glGetPolygonStipple(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glGetPolygonStipple", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glGetTexEnvfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexEnvfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetTexEnviv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexEnviv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetTexGendv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexGendv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetTexGenfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexGenfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetTexGeniv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexGeniv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glGetTexImage(ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) {
    crate::gl::exports::glGetTexImage(ctx, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn glGetTexLevelParameterfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glGetTexLevelParameterfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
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
pub fn glIndexMask(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexMask", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexPointer(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glIndexPointer",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glIndexd(_ctx: &mut Context, a0: f64) {
    crate::unimplemented_call!("opengl32!glIndexd", 0u32);
}

#[win32_derive::dllexport]
pub fn glIndexdv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexdv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexf(_ctx: &mut Context, a0: f32) {
    crate::unimplemented_call!("opengl32!glIndexf", 0u32, a0.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glIndexfv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexfv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexi(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexi", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexiv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexiv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexs(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexs", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexsv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexsv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexub(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexub", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glIndexubv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glIndexubv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glInitNames(_ctx: &mut Context) {
    crate::unimplemented_call!("opengl32!glInitNames", 0u32);
}

#[win32_derive::dllexport]
pub fn glInterleavedArrays(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glInterleavedArrays",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glIsList(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("opengl32!glIsList", 0u32, a0 as u32)
}

#[win32_derive::dllexport]
pub fn glLightModelf(_ctx: &mut Context, a0: u32, a1: f32) {
    crate::unimplemented_call!(
        "opengl32!glLightModelf",
        0u32,
        a0 as u32,
        a1.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glLightModeliv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glLightModeliv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glLighti(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glLighti", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glLightiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glLightiv", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glListBase(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glListBase", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glLoadName(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glLoadName", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glMap1d(_ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: u32, a4: u32, a5: u32) {
    crate::unimplemented_call!(
        "opengl32!glMap1d",
        0u32,
        a0 as u32,
        a3 as u32,
        a4 as u32,
        a5 as u32
    );
}

#[win32_derive::dllexport]
pub fn glMap1f(_ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: u32, a4: u32, a5: u32) {
    crate::unimplemented_call!(
        "opengl32!glMap1f",
        0u32,
        a0 as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3 as u32,
        a4 as u32,
        a5 as u32
    );
}

#[win32_derive::dllexport]
pub fn glMap2d(
    _ctx: &mut Context,
    a0: u32,
    a1: f64,
    a2: f64,
    a3: u32,
    a4: u32,
    a5: f64,
    a6: f64,
    a7: u32,
    a8: u32,
    a9: u32,
) {
    crate::unimplemented_call!(
        "opengl32!glMap2d",
        0u32,
        a0 as u32,
        a3 as u32,
        a4 as u32,
        a7 as u32,
        a8 as u32,
        a9 as u32
    );
}

#[win32_derive::dllexport]
pub fn glMap2f(
    _ctx: &mut Context,
    a0: u32,
    a1: f32,
    a2: f32,
    a3: u32,
    a4: u32,
    a5: f32,
    a6: f32,
    a7: u32,
    a8: u32,
    a9: u32,
) {
    crate::unimplemented_call!(
        "opengl32!glMap2f",
        0u32,
        a0 as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3 as u32,
        a4 as u32,
        a5.to_bits() as u32,
        a6.to_bits() as u32,
        a7 as u32,
        a8 as u32,
        a9 as u32
    );
}

#[win32_derive::dllexport]
pub fn glMapGrid1d(_ctx: &mut Context, a0: u32, a1: f64, a2: f64) {
    crate::unimplemented_call!("opengl32!glMapGrid1d", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glMapGrid1f(_ctx: &mut Context, a0: u32, a1: f32, a2: f32) {
    crate::unimplemented_call!(
        "opengl32!glMapGrid1f",
        0u32,
        a0 as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glMapGrid2d(_ctx: &mut Context, a0: u32, a1: f64, a2: f64, a3: u32, a4: f64, a5: f64) {
    crate::unimplemented_call!("opengl32!glMapGrid2d", 0u32, a0 as u32, a3 as u32);
}

#[win32_derive::dllexport]
pub fn glMapGrid2f(_ctx: &mut Context, a0: u32, a1: f32, a2: f32, a3: u32, a4: f32, a5: f32) {
    crate::unimplemented_call!(
        "opengl32!glMapGrid2f",
        0u32,
        a0 as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3 as u32,
        a4.to_bits() as u32,
        a5.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glMaterialf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {
    crate::unimplemented_call!(
        "opengl32!glMaterialf",
        0u32,
        a0 as u32,
        a1 as u32,
        a2.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glMateriali(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glMateriali",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glMaterialiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glMaterialiv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glNewList(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glNewList", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3b(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glNormal3b", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3bv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glNormal3bv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    crate::unimplemented_call!("opengl32!glNormal3d", 0u32);
}

#[win32_derive::dllexport]
pub fn glNormal3dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glNormal3dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glNormal3i", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glNormal3iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glNormal3s", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glNormal3sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glNormal3sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glPassThrough(_ctx: &mut Context, a0: f32) {
    crate::unimplemented_call!("opengl32!glPassThrough", 0u32, a0.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glPixelMapfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glPixelMapfv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glPixelMapuiv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glPixelMapuiv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glPixelMapusv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glPixelMapusv",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glPixelTransferf(_ctx: &mut Context, a0: u32, a1: f32) {
    crate::unimplemented_call!(
        "opengl32!glPixelTransferf",
        0u32,
        a0 as u32,
        a1.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glPixelTransferi(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glPixelTransferi", 0u32, a0 as u32, a1 as u32);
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

#[win32_derive::dllexport]
pub fn glPolygonStipple(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glPolygonStipple", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glPopName(_ctx: &mut Context) {
    crate::unimplemented_call!("opengl32!glPopName", 0u32);
}

#[win32_derive::dllexport]
pub fn glPushName(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glPushName", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2d(_ctx: &mut Context, a0: f64, a1: f64) {
    crate::unimplemented_call!("opengl32!glRasterPos2d", 0u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos2dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos2fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos2iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2s(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos2s", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos2sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos2sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos3d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    crate::unimplemented_call!("opengl32!glRasterPos3d", 0u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos3dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos3dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos3f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos3f",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos3fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos3fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos3i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos3i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos3iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos3iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos3s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos3s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos3sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos3sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos4d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    crate::unimplemented_call!("opengl32!glRasterPos4d", 0u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos4dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos4dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos4f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos4f",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos4fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos4fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos4i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos4i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos4iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos4iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRasterPos4s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glRasterPos4s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos4sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glRasterPos4sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glRectd(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    crate::unimplemented_call!("opengl32!glRectd", 0u32);
}

#[win32_derive::dllexport]
pub fn glRectdv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glRectdv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glRectf(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    crate::unimplemented_call!(
        "opengl32!glRectf",
        0u32,
        a0.to_bits() as u32,
        a1.to_bits() as u32,
        a2.to_bits() as u32,
        a3.to_bits() as u32
    );
}

#[win32_derive::dllexport]
pub fn glRectfv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glRectfv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glRecti(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glRecti",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRectiv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glRectiv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glRects(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glRects",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glRectsv(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glRectsv", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glRenderMode(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("opengl32!glRenderMode", 0u32, a0 as u32)
}

#[win32_derive::dllexport]
pub fn glSelectBuffer(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glSelectBuffer", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1d(_ctx: &mut Context, a0: f64) {
    crate::unimplemented_call!("opengl32!glTexCoord1d", 0u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1f(_ctx: &mut Context, a0: f32) {
    crate::unimplemented_call!("opengl32!glTexCoord1f", 0u32, a0.to_bits() as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1i(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1i", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1s(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1s", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord1sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord1sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2d(_ctx: &mut Context, a0: f64, a1: f64) {
    crate::unimplemented_call!("opengl32!glTexCoord2d", 0u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord2dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2i(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord2i", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord2iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2s(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord2s", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord2sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord2sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord3d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    crate::unimplemented_call!("opengl32!glTexCoord3d", 0u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord3dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord3dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord3fv(ctx: &mut Context, a0: u32) {
    crate::gl::exports::glTexCoord3fv(ctx, a0)
}

#[win32_derive::dllexport]
pub fn glTexCoord3i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glTexCoord3i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glTexCoord3iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord3iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord3s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!(
        "opengl32!glTexCoord3s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32
    );
}

#[win32_derive::dllexport]
pub fn glTexCoord3sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord3sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord4d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    crate::unimplemented_call!("opengl32!glTexCoord4d", 0u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord4dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord4dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord4fv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord4fv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord4i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glTexCoord4i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glTexCoord4iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord4iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexCoord4s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glTexCoord4s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glTexCoord4sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glTexCoord4sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glTexGend(_ctx: &mut Context, a0: u32, a1: u32, a2: f64) {
    crate::unimplemented_call!("opengl32!glTexGend", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glTexGendv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glTexGendv", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glTexGeniv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::gl::exports::glTexGeniv(ctx, a0, a1, a2)
}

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

#[win32_derive::dllexport]
pub fn glVertex2d(_ctx: &mut Context, a0: f64, a1: f64) {
    crate::unimplemented_call!("opengl32!glVertex2d", 0u32);
}

#[win32_derive::dllexport]
pub fn glVertex2dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex2dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex2i(ctx: &mut Context, a0: u32, a1: u32) {
    crate::gl::exports::glVertex2i(ctx, a0, a1)
}

#[win32_derive::dllexport]
pub fn glVertex2iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex2iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex2s(_ctx: &mut Context, a0: u32, a1: u32) {
    crate::unimplemented_call!("opengl32!glVertex2s", 0u32, a0 as u32, a1 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex2sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex2sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex3d(ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    crate::gl::exports::glVertex3d(ctx, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn glVertex3dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex3dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex3i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glVertex3i", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex3iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex3iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex3s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    crate::unimplemented_call!("opengl32!glVertex3s", 0u32, a0 as u32, a1 as u32, a2 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex3sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex3sv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex4d(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    crate::unimplemented_call!("opengl32!glVertex4d", 0u32);
}

#[win32_derive::dllexport]
pub fn glVertex4dv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex4dv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex4i(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glVertex4i",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glVertex4iv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex4iv", 0u32, a0 as u32);
}

#[win32_derive::dllexport]
pub fn glVertex4s(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    crate::unimplemented_call!(
        "opengl32!glVertex4s",
        0u32,
        a0 as u32,
        a1 as u32,
        a2 as u32,
        a3 as u32
    );
}

#[win32_derive::dllexport]
pub fn glVertex4sv(_ctx: &mut Context, a0: u32) {
    crate::unimplemented_call!("opengl32!glVertex4sv", 0u32, a0 as u32);
}
