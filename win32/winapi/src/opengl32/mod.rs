//! opengl32.dll: OpenGL 1.1 for OpenGlDrv, which loads it with LoadLibrary and looks every
//! entry point up by name (see EXPORTS). This first pass implements the context, the
//! queries and no-op drawing, to measure the engine without SoftDrv; the WebGL2 renderer
//! comes next. Names nothing implements are stubs that stop with the name.

#![allow(non_snake_case, non_upper_case_globals, unused_variables)]

use crate::Context;
use std::sync::Mutex;

/// Every name OpenGlDrv resolves; UE1 disables OpenGL if any of them is missing.
pub const EXPORTS: &[&str] = &[
    "glAccum",
    "glActiveTextureARB",
    "glAlphaFunc",
    "glAreTexturesResident",
    "glArrayElement",
    "glBegin",
    "glBindTexture",
    "glBitmap",
    "glBlendFunc",
    "glCallList",
    "glCallLists",
    "glClear",
    "glClearAccum",
    "glClearColor",
    "glClearDepth",
    "glClearIndex",
    "glClearStencil",
    "glClientActiveTextureARB",
    "glClipPlane",
    "glColor3b",
    "glColor3bv",
    "glColor3d",
    "glColor3dv",
    "glColor3f",
    "glColor3fv",
    "glColor3i",
    "glColor3iv",
    "glColor3s",
    "glColor3sv",
    "glColor3ub",
    "glColor3ubv",
    "glColor3ui",
    "glColor3uiv",
    "glColor3us",
    "glColor3usv",
    "glColor4b",
    "glColor4bv",
    "glColor4d",
    "glColor4dv",
    "glColor4f",
    "glColor4fv",
    "glColor4i",
    "glColor4iv",
    "glColor4s",
    "glColor4sv",
    "glColor4ub",
    "glColor4ubv",
    "glColor4ui",
    "glColor4uiv",
    "glColor4us",
    "glColor4usv",
    "glColorMask",
    "glColorMaterial",
    "glColorPointer",
    "glColorSubTableEXT",
    "glColorTableEXT",
    "glCompressedTexImage2DARB",
    "glCompressedTexSubImage2DARB",
    "glCopyPixels",
    "glCopyTexImage1D",
    "glCopyTexImage2D",
    "glCopyTexSubImage1D",
    "glCopyTexSubImage2D",
    "glCullFace",
    "glDeleteLists",
    "glDeleteTextures",
    "glDepthFunc",
    "glDepthMask",
    "glDepthRange",
    "glDisable",
    "glDisableClientState",
    "glDrawArrays",
    "glDrawBuffer",
    "glDrawElements",
    "glDrawPixels",
    "glEdgeFlag",
    "glEdgeFlagPointer",
    "glEdgeFlagv",
    "glEnable",
    "glEnableClientState",
    "glEnd",
    "glEndList",
    "glEvalCoord1d",
    "glEvalCoord1dv",
    "glEvalCoord1f",
    "glEvalCoord1fv",
    "glEvalCoord2d",
    "glEvalCoord2dv",
    "glEvalCoord2f",
    "glEvalCoord2fv",
    "glEvalMesh1",
    "glEvalMesh2",
    "glEvalPoint1",
    "glEvalPoint2",
    "glFeedbackBuffer",
    "glFinish",
    "glFlush",
    "glFogCoordPointerEXT",
    "glFogf",
    "glFogfv",
    "glFogi",
    "glFogiv",
    "glFrontFace",
    "glFrustum",
    "glGenLists",
    "glGenTextures",
    "glGetBooleanv",
    "glGetClipPlane",
    "glGetColorTableEXT",
    "glGetColorTableParameterfvEXT",
    "glGetColorTableParameterivEXT",
    "glGetDoublev",
    "glGetError",
    "glGetFloatv",
    "glGetIntegerv",
    "glGetLightfv",
    "glGetLightiv",
    "glGetMapdv",
    "glGetMapfv",
    "glGetMapiv",
    "glGetMaterialfv",
    "glGetMaterialiv",
    "glGetPixelMapfv",
    "glGetPixelMapuiv",
    "glGetPixelMapusv",
    "glGetPointerv",
    "glGetPolygonStipple",
    "glGetString",
    "glGetTexEnvfv",
    "glGetTexEnviv",
    "glGetTexGendv",
    "glGetTexGenfv",
    "glGetTexGeniv",
    "glGetTexImage",
    "glGetTexLevelParameterfv",
    "glGetTexLevelParameteriv",
    "glGetTexParameterfv",
    "glGetTexParameteriv",
    "glHint",
    "glIndexMask",
    "glIndexPointer",
    "glIndexd",
    "glIndexdv",
    "glIndexf",
    "glIndexfv",
    "glIndexi",
    "glIndexiv",
    "glIndexs",
    "glIndexsv",
    "glIndexub",
    "glIndexubv",
    "glInitNames",
    "glInterleavedArrays",
    "glIsEnabled",
    "glIsList",
    "glIsTexture",
    "glLightModelf",
    "glLightModelfv",
    "glLightModeli",
    "glLightModeliv",
    "glLightf",
    "glLightfv",
    "glLighti",
    "glLightiv",
    "glLineStipple",
    "glLineWidth",
    "glListBase",
    "glLoadIdentity",
    "glLoadMatrixd",
    "glLoadMatrixf",
    "glLoadName",
    "glLockArraysEXT",
    "glLogicOp",
    "glMap1d",
    "glMap1f",
    "glMap2d",
    "glMap2f",
    "glMapGrid1d",
    "glMapGrid1f",
    "glMapGrid2d",
    "glMapGrid2f",
    "glMaterialf",
    "glMaterialfv",
    "glMateriali",
    "glMaterialiv",
    "glMatrixMode",
    "glMultMatrixd",
    "glMultMatrixf",
    "glMultiTexCoord1fARB",
    "glMultiTexCoord1fvARB",
    "glMultiTexCoord2fARB",
    "glMultiTexCoord2fvARB",
    "glMultiTexCoord3fARB",
    "glMultiTexCoord3fvARB",
    "glMultiTexCoord4fARB",
    "glMultiTexCoord4fvARB",
    "glNewList",
    "glNormal3b",
    "glNormal3bv",
    "glNormal3d",
    "glNormal3dv",
    "glNormal3f",
    "glNormal3fv",
    "glNormal3i",
    "glNormal3iv",
    "glNormal3s",
    "glNormal3sv",
    "glNormalPointer",
    "glOrtho",
    "glPassThrough",
    "glPixelMapfv",
    "glPixelMapuiv",
    "glPixelMapusv",
    "glPixelStoref",
    "glPixelStorei",
    "glPixelTransferf",
    "glPixelTransferi",
    "glPixelZoom",
    "glPointSize",
    "glPolygonMode",
    "glPolygonOffset",
    "glPolygonStipple",
    "glPopAttrib",
    "glPopClientAttrib",
    "glPopMatrix",
    "glPopName",
    "glPrioritizeTextures",
    "glPushAttrib",
    "glPushClientAttrib",
    "glPushMatrix",
    "glPushName",
    "glRasterPos2d",
    "glRasterPos2dv",
    "glRasterPos2f",
    "glRasterPos2fv",
    "glRasterPos2i",
    "glRasterPos2iv",
    "glRasterPos2s",
    "glRasterPos2sv",
    "glRasterPos3d",
    "glRasterPos3dv",
    "glRasterPos3f",
    "glRasterPos3fv",
    "glRasterPos3i",
    "glRasterPos3iv",
    "glRasterPos3s",
    "glRasterPos3sv",
    "glRasterPos4d",
    "glRasterPos4dv",
    "glRasterPos4f",
    "glRasterPos4fv",
    "glRasterPos4i",
    "glRasterPos4iv",
    "glRasterPos4s",
    "glRasterPos4sv",
    "glReadBuffer",
    "glReadPixels",
    "glRectd",
    "glRectdv",
    "glRectf",
    "glRectfv",
    "glRecti",
    "glRectiv",
    "glRects",
    "glRectsv",
    "glRenderMode",
    "glRotated",
    "glRotatef",
    "glScaled",
    "glScalef",
    "glScissor",
    "glSecondaryColorPointerEXT",
    "glSelectBuffer",
    "glShadeModel",
    "glStencilFunc",
    "glStencilMask",
    "glStencilOp",
    "glTexCoord1d",
    "glTexCoord1dv",
    "glTexCoord1f",
    "glTexCoord1fv",
    "glTexCoord1i",
    "glTexCoord1iv",
    "glTexCoord1s",
    "glTexCoord1sv",
    "glTexCoord2d",
    "glTexCoord2dv",
    "glTexCoord2f",
    "glTexCoord2fv",
    "glTexCoord2i",
    "glTexCoord2iv",
    "glTexCoord2s",
    "glTexCoord2sv",
    "glTexCoord3d",
    "glTexCoord3dv",
    "glTexCoord3f",
    "glTexCoord3fv",
    "glTexCoord3i",
    "glTexCoord3iv",
    "glTexCoord3s",
    "glTexCoord3sv",
    "glTexCoord4d",
    "glTexCoord4dv",
    "glTexCoord4f",
    "glTexCoord4fv",
    "glTexCoord4i",
    "glTexCoord4iv",
    "glTexCoord4s",
    "glTexCoord4sv",
    "glTexCoordPointer",
    "glTexEnvf",
    "glTexEnvfv",
    "glTexEnvi",
    "glTexEnviv",
    "glTexGend",
    "glTexGendv",
    "glTexGenf",
    "glTexGenfv",
    "glTexGeni",
    "glTexGeniv",
    "glTexImage1D",
    "glTexImage2D",
    "glTexParameterf",
    "glTexParameterfv",
    "glTexParameteri",
    "glTexParameteriv",
    "glTexSubImage1D",
    "glTexSubImage2D",
    "glTranslated",
    "glTranslatef",
    "glUnlockArraysEXT",
    "glVertex2d",
    "glVertex2dv",
    "glVertex2f",
    "glVertex2fv",
    "glVertex2i",
    "glVertex2iv",
    "glVertex2s",
    "glVertex2sv",
    "glVertex3d",
    "glVertex3dv",
    "glVertex3f",
    "glVertex3fv",
    "glVertex3i",
    "glVertex3iv",
    "glVertex3s",
    "glVertex3sv",
    "glVertex4d",
    "glVertex4dv",
    "glVertex4f",
    "glVertex4fv",
    "glVertex4i",
    "glVertex4iv",
    "glVertex4s",
    "glVertex4sv",
    "glVertexPointer",
    "glViewport",
    "wglCopyContext",
    "wglCreateContext",
    "wglCreateLayerContext",
    "wglDeleteContext",
    "wglGetCurrentContext",
    "wglGetCurrentDC",
    "wglGetProcAddress",
    "wglMakeCurrent",
    "wglShareLists",
];

struct State {
    next_texture: u32,
    strings: [u32; 4],
    dc: u32,
}

static STATE: Mutex<State> = Mutex::new(State { next_texture: 1, strings: [0; 4], dc: 0 });

const GL_VENDOR: u32 = 0x1f00;
const GL_MAX_TEXTURE_SIZE: u32 = 0x0d33;
const GL_MAX_TEXTURE_UNITS_ARB: u32 = 0x84e2;

/// GL_VENDOR, GL_RENDERER, GL_VERSION, GL_EXTENSIONS. No extensions: single texture units,
/// no paletted textures, plain RGBA uploads.
#[win32_derive::dllexport]
pub fn glGetString(ctx: &mut Context, name: u32) -> u32 {
    let i = name.wrapping_sub(GL_VENDOR) as usize;
    let text: &[u8] = match i {
        0 => b"Theseus\0",
        1 => b"WebGL2 fixed-function emulation\0",
        2 => b"1.1.0\0",
        3 => b"\0",
        _ => return 0,
    };
    let mut s = STATE.lock().unwrap();
    if s.strings[i] == 0 {
        let addr = crate::kernel32::lock().process_heap.alloc(&mut ctx.memory, text.len() as u32);
        for (k, &b) in text.iter().enumerate() {
            ctx.memory.write::<u8>(addr + k as u32, b);
        }
        s.strings[i] = addr;
    }
    s.strings[i]
}

#[win32_derive::dllexport]
pub fn glGetIntegerv(ctx: &mut Context, pname: u32, params: u32) {
    let v = match pname {
        GL_MAX_TEXTURE_SIZE => 2048,
        GL_MAX_TEXTURE_UNITS_ARB => 1,
        _ => {
            log::warn!("glGetIntegerv({pname:#x}): 0");
            0
        }
    };
    ctx.memory.write::<i32>(params, v);
}

/// Queries the driver makes: matrices read back as identity, anything else as zeros.
fn get_values(ctx: &mut Context, pname: u32, params: u32, size: u32, write: fn(&mut Context, u32, f64)) {
    const GL_MODELVIEW_MATRIX: u32 = 0x0ba6;
    const GL_PROJECTION_MATRIX: u32 = 0x0ba7;
    const GL_TEXTURE_MATRIX: u32 = 0x0ba8;
    let n = match pname {
        GL_MODELVIEW_MATRIX | GL_PROJECTION_MATRIX | GL_TEXTURE_MATRIX => 16,
        _ => {
            log::warn!("glGet*v({pname:#x}): zeros");
            4
        }
    };
    for i in 0..n {
        let identity = n == 16 && i % 5 == 0;
        write(ctx, params + i * size, if identity { 1.0 } else { 0.0 });
    }
}

#[win32_derive::dllexport]
pub fn glGetFloatv(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 4, |ctx, a, v| ctx.memory.write::<f32>(a, v as f32));
}

#[win32_derive::dllexport]
pub fn glGetDoublev(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 8, |ctx, a, v| ctx.memory.write::<f64>(a, v));
}

#[win32_derive::dllexport]
pub fn glGetBooleanv(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 1, |ctx, a, v| ctx.memory.write::<u8>(a, v as u8));
}

#[win32_derive::dllexport]
pub fn glGenTextures(ctx: &mut Context, n: i32, textures: u32) {
    let mut s = STATE.lock().unwrap();
    for i in 0..n.max(0) as u32 {
        ctx.memory.write::<u32>(textures + 4 * i, s.next_texture);
        s.next_texture += 1;
    }
}

#[win32_derive::dllexport]
pub fn glGetError(_ctx: &mut Context) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn glIsEnabled(_ctx: &mut Context, cap: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn glIsTexture(_ctx: &mut Context, texture: u32) -> u32 {
    (texture != 0) as u32
}

// ---- wgl: one context, always current.
const HGLRC: u32 = 0x6c_0001;

#[win32_derive::dllexport]
pub fn wglCreateContext(_ctx: &mut Context, hdc: u32) -> u32 {
    HGLRC
}

#[win32_derive::dllexport]
pub fn wglDeleteContext(_ctx: &mut Context, hglrc: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn wglMakeCurrent(_ctx: &mut Context, hdc: u32, hglrc: u32) -> bool {
    STATE.lock().unwrap().dc = if hglrc == 0 { 0 } else { hdc };
    true
}

#[win32_derive::dllexport]
pub fn wglGetCurrentContext(_ctx: &mut Context) -> u32 {
    HGLRC
}

#[win32_derive::dllexport]
pub fn wglGetCurrentDC(_ctx: &mut Context) -> u32 {
    STATE.lock().unwrap().dc
}

#[win32_derive::dllexport]
pub fn wglShareLists(_ctx: &mut Context, a: u32, b: u32) -> bool {
    true
}

/// Extension entry points: none are advertised.
#[win32_derive::dllexport]
pub fn wglGetProcAddress(_ctx: &mut Context, name: u32) -> u32 {
    0
}

// ---- No-op drawing and state for the first pass.

#[win32_derive::dllexport]
pub fn glBegin(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glEnd(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glVertex2f(_ctx: &mut Context, a0: f32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glVertex3f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glVertex4f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {}

#[win32_derive::dllexport]
pub fn glVertex2fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glVertex3fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glVertex4fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glTexCoord2f(_ctx: &mut Context, a0: f32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glTexCoord2fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glTexCoord3f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glTexCoord4f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {}

#[win32_derive::dllexport]
pub fn glColor3f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glColor4f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {}

#[win32_derive::dllexport]
pub fn glColor3fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glColor4fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glColor3ub(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glColor4ub(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glColor3ubv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glColor4ubv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glNormal3f(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glNormal3fv(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glBindTexture(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glDeleteTextures(_ctx: &mut Context, a0: i32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glTexImage1D(_ctx: &mut Context, a0: u32, a1: i32, a2: i32, a3: i32, a4: i32, a5: u32, a6: u32, a7: u32) {}

#[win32_derive::dllexport]
pub fn glTexImage2D(_ctx: &mut Context, a0: u32, a1: i32, a2: i32, a3: i32, a4: i32, a5: i32, a6: u32, a7: u32, a8: u32) {}

#[win32_derive::dllexport]
pub fn glTexSubImage2D(_ctx: &mut Context, a0: u32, a1: i32, a2: i32, a3: i32, a4: i32, a5: i32, a6: u32, a7: u32, a8: u32) {}

#[win32_derive::dllexport]
pub fn glTexParameteri(_ctx: &mut Context, a0: u32, a1: u32, a2: i32) {}

#[win32_derive::dllexport]
pub fn glTexParameterf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glTexParameteriv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glTexParameterfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glTexEnvi(_ctx: &mut Context, a0: u32, a1: u32, a2: i32) {}

#[win32_derive::dllexport]
pub fn glTexEnvf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glTexEnviv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glTexEnvfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glTexGeni(_ctx: &mut Context, a0: u32, a1: u32, a2: i32) {}

#[win32_derive::dllexport]
pub fn glTexGenf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glTexGenfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glBlendFunc(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glEnable(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glDisable(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glDepthFunc(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glDepthMask(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glAlphaFunc(_ctx: &mut Context, a0: u32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glClear(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glClearColor(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {}

#[win32_derive::dllexport]
pub fn glClearDepth(_ctx: &mut Context, a0: f64) {}

#[win32_derive::dllexport]
pub fn glClearStencil(_ctx: &mut Context, a0: i32) {}

#[win32_derive::dllexport]
pub fn glViewport(_ctx: &mut Context, a0: i32, a1: i32, a2: i32, a3: i32) {}

#[win32_derive::dllexport]
pub fn glScissor(_ctx: &mut Context, a0: i32, a1: i32, a2: i32, a3: i32) {}

#[win32_derive::dllexport]
pub fn glMatrixMode(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glLoadIdentity(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glLoadMatrixf(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glLoadMatrixd(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glMultMatrixf(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glMultMatrixd(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glOrtho(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64, a4: f64, a5: f64) {}

#[win32_derive::dllexport]
pub fn glFrustum(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64, a4: f64, a5: f64) {}

#[win32_derive::dllexport]
pub fn glTranslatef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glTranslated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {}

#[win32_derive::dllexport]
pub fn glScalef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glScaled(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {}

#[win32_derive::dllexport]
pub fn glRotatef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {}

#[win32_derive::dllexport]
pub fn glRotated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {}

#[win32_derive::dllexport]
pub fn glPushMatrix(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glPopMatrix(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glPolygonOffset(_ctx: &mut Context, a0: f32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glColorMask(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glShadeModel(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glCullFace(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glFrontFace(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glHint(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glPixelStorei(_ctx: &mut Context, a0: u32, a1: i32) {}

#[win32_derive::dllexport]
pub fn glPixelStoref(_ctx: &mut Context, a0: u32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glReadPixels(_ctx: &mut Context, a0: i32, a1: i32, a2: i32, a3: i32, a4: u32, a5: u32, a6: u32) {}

#[win32_derive::dllexport]
pub fn glFlush(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glFinish(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glDepthRange(_ctx: &mut Context, a0: f64, a1: f64) {}

#[win32_derive::dllexport]
pub fn glFogf(_ctx: &mut Context, a0: u32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glFogi(_ctx: &mut Context, a0: u32, a1: i32) {}

#[win32_derive::dllexport]
pub fn glFogfv(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glFogiv(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glLineWidth(_ctx: &mut Context, a0: f32) {}

#[win32_derive::dllexport]
pub fn glPointSize(_ctx: &mut Context, a0: f32) {}

#[win32_derive::dllexport]
pub fn glPolygonMode(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glEnableClientState(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glDisableClientState(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glVertexPointer(_ctx: &mut Context, a0: i32, a1: u32, a2: i32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glColorPointer(_ctx: &mut Context, a0: i32, a1: u32, a2: i32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glTexCoordPointer(_ctx: &mut Context, a0: i32, a1: u32, a2: i32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glNormalPointer(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glDrawArrays(_ctx: &mut Context, a0: u32, a1: i32, a2: i32) {}

#[win32_derive::dllexport]
pub fn glDrawElements(_ctx: &mut Context, a0: u32, a1: i32, a2: u32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glArrayElement(_ctx: &mut Context, a0: i32) {}

#[win32_derive::dllexport]
pub fn glPushAttrib(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glPopAttrib(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glPushClientAttrib(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glPopClientAttrib(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glStencilFunc(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glStencilOp(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glStencilMask(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glLightModeli(_ctx: &mut Context, a0: u32, a1: i32) {}

#[win32_derive::dllexport]
pub fn glLightModelfv(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glLightf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glLightfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glMaterialfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glColorMaterial(_ctx: &mut Context, a0: u32, a1: u32) {}




#[win32_derive::dllexport]
pub fn glGetTexLevelParameteriv(_ctx: &mut Context, a0: u32, a1: i32, a2: u32, a3: u32) {}

#[win32_derive::dllexport]
pub fn glGetTexParameteriv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glReadBuffer(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glDrawBuffer(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glClipPlane(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glLockArraysEXT(_ctx: &mut Context, a0: i32, a1: i32) {}

#[win32_derive::dllexport]
pub fn glUnlockArraysEXT(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn glActiveTextureARB(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glClientActiveTextureARB(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glMultiTexCoord2fARB(_ctx: &mut Context, a0: u32, a1: f32, a2: f32) {}

#[win32_derive::dllexport]
pub fn glMultiTexCoord2fvARB(_ctx: &mut Context, a0: u32, a1: u32) {}

#[win32_derive::dllexport]
pub fn glColorTableEXT(_ctx: &mut Context, a0: u32, a1: u32, a2: i32, a3: u32, a4: u32, a5: u32) {}

#[win32_derive::dllexport]
pub fn glPrioritizeTextures(_ctx: &mut Context, a0: i32, a1: u32, a2: u32) {}

#[win32_derive::dllexport]
pub fn glRasterPos2i(_ctx: &mut Context, a0: i32, a1: i32) {}

#[win32_derive::dllexport]
pub fn glRasterPos2f(_ctx: &mut Context, a0: f32, a1: f32) {}

#[win32_derive::dllexport]
pub fn glBitmap(_ctx: &mut Context, a0: i32, a1: i32, a2: f32, a3: f32, a4: f32, a5: f32, a6: u32) {}

#[win32_derive::dllexport]
pub fn glDrawPixels(_ctx: &mut Context, a0: i32, a1: i32, a2: u32, a3: u32, a4: u32) {}

#[win32_derive::dllexport]
pub fn glLogicOp(_ctx: &mut Context, a0: u32) {}

#[win32_derive::dllexport]
pub fn glLineStipple(_ctx: &mut Context, a0: i32, a1: u32) {}
