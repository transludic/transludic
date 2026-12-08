//! opengl32.dll: OpenGL 1.1 for OpenGlDrv, which loads it with LoadLibrary and looks every
//! entry point up by name (see EXPORTS). The context, strings and queries are here; drawing
//! is in front.rs (GL 1.x state) and render.rs (GLES3/WebGL2, which in the browser the page
//! runs, see remote.rs). Entry points OpenGlDrv
//! resolves but never calls are no-ops; names nothing provides are stubs that stop.

#![allow(non_snake_case, non_upper_case_globals, unused_variables)]

use crate::Context;
use std::sync::Mutex;

mod compat;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod egl;
mod front;
#[cfg(all(test, not(target_family = "wasm")))]
mod glcov_tests;
mod imm;
pub(crate) mod list;
pub(crate) mod pack;
#[cfg(target_family = "wasm")]
pub(crate) mod remote;
pub(crate) mod render;
pub use compat::*;
pub use front::*;
pub use imm::*;
use render::Renderer;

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

static STATE: Mutex<State> = Mutex::new(State {
    next_texture: 1,
    strings: [0; 4],
    dc: 0,
});

const GL_VENDOR: u32 = 0x1f00;
const GL_MAX_TEXTURE_SIZE: u32 = 0x0d33;
const GL_MAX_TEXTURE_UNITS_ARB: u32 = 0x84e2;

/// GL_VENDOR, GL_RENDERER, GL_VERSION, GL_EXTENSIONS. No extensions: single texture units,
/// no paletted textures, plain RGBA uploads.
#[win32_derive::dllexport]
pub fn glGetString(ctx: &mut Context, name: u32) -> u32 {
    if crate::gl::active() {
        // compat:
        return crate::gl::exports::glGetString(ctx, name as _);
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::get_string(ctx, name);
    }

    if !list::outside_begin_end() {
        return 0;
    }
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
        let addr = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, text.len() as u32);
        for (k, &b) in text.iter().enumerate() {
            ctx.memory.write::<u8>(addr + k as u32, b);
        }
        s.strings[i] = addr;
    }
    s.strings[i]
}

// Mesa: main/get.c _mesa_GetIntegerv (masks, stencil, front face, line width, hints as set)
#[win32_derive::dllexport]
pub fn glGetIntegerv(ctx: &mut Context, pname: u32, params: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGetIntegerv(ctx, pname as _, params as _);
        return;
    }
    if crate::opengl32_core::active() {
        let v = crate::opengl32_core::shared::get_integers(pname).unwrap_or(vec![0]);
        for (i, x) in v.iter().enumerate() {
            ctx.memory.write::<i32>(params + 4 * i as u32, *x);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if let Some(v) = front::get(pname) {
        // GL 1.1 spec 6.1.2: colors and normals map [-1, 1] onto the integer range (Mesa:
        // main/macros.h FLOAT_TO_INT), other floats round.
        let norm = front::get_is_normalized(pname);
        for (i, x) in v.iter().enumerate() {
            let a = params.wrapping_add((i as u32).wrapping_mul(4));
            let n = if norm {
                (x * 2147483647.0) as i32
            } else {
                x.round() as i32
            };
            ctx.memory.write::<i32>(a, n);
        }
        return;
    }
    let v = match pname {
        GL_MAX_TEXTURE_SIZE => 2048,
        GL_MAX_TEXTURE_UNITS_ARB => 1,
        0x0d05 => front::alignment(true) as i32, // GL_PACK_ALIGNMENT
        0x0cf5 => front::alignment(false) as i32, // GL_UNPACK_ALIGNMENT
        _ => {
            log::warn!("glGetIntegerv({pname:#x}): 0");
            0
        }
    };
    ctx.memory.write::<i32>(params, v);
}

/// Queries the driver makes: matrices read back as identity, anything else as zeros.
fn get_values(
    ctx: &mut Context,
    pname: u32,
    params: u32,
    size: u32,
    write: fn(&mut Context, u32, f64),
) {
    const GL_MODELVIEW_MATRIX: u32 = 0x0ba6;
    const GL_PROJECTION_MATRIX: u32 = 0x0ba7;
    const GL_TEXTURE_MATRIX: u32 = 0x0ba8;
    if let Some(v) = front::get(pname) {
        for (i, x) in v.into_iter().enumerate() {
            write(ctx, params.wrapping_add((i as u32).wrapping_mul(size)), x);
        }
        return;
    }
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
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGetFloatv(ctx, pname as _, params as _);
        return;
    }
    if crate::opengl32_core::active() {
        let v = crate::opengl32_core::shared::get(pname).unwrap_or(vec![0.]);
        for (i, x) in v.iter().enumerate() {
            ctx.memory.write::<f32>(params + 4 * i as u32, *x as f32);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    get_values(ctx, pname, params, 4, |ctx, a, v| {
        ctx.memory.write::<f32>(a, v as f32)
    });
}

#[win32_derive::dllexport]
pub fn glGetDoublev(ctx: &mut Context, pname: u32, params: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGetDoublev(ctx, pname as _, params as _);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    get_values(ctx, pname, params, 8, |ctx, a, v| {
        ctx.memory.write::<f64>(a, v)
    });
}

// Mesa: main/get.c _mesa_GetBooleanv (any nonzero value is GL_TRUE)
#[win32_derive::dllexport]
pub fn glGetBooleanv(ctx: &mut Context, pname: u32, params: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGetBooleanv(ctx, pname as _, params as _);
        return;
    }
    if crate::opengl32_core::active() {
        let v = crate::opengl32_core::shared::get(pname).unwrap_or(vec![0.]);
        for (i, x) in v.iter().enumerate() {
            ctx.memory.write::<u8>(params + i as u32, (*x != 0.) as u8);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    get_values(ctx, pname, params, 1, |ctx, a, v| {
        ctx.memory.write::<u8>(a, (v != 0.) as u8)
    });
}

#[win32_derive::dllexport]
pub fn glGenTextures(ctx: &mut Context, n: i32, textures: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGenTextures(ctx, n as _, textures as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::gen_textures(ctx, n, textures);
    }

    if !list::outside_begin_end() {
        return;
    }
    let mut s = STATE.lock().unwrap();
    for i in 0..n.max(0) as u32 {
        ctx.memory.write::<u32>(textures + 4 * i, s.next_texture);
        s.next_texture += 1;
    }
}

#[win32_derive::dllexport]
pub fn glGetError(_ctx: &mut Context) -> u32 {
    if crate::gl::active() {
        // compat:
        return crate::gl::exports::glGetError(_ctx);
    }
    if crate::opengl32_core::active() {
        return 0;
    }
    // The GL 1.x front's error flag (list.rs; GL 1.1 spec 2.5).
    list::get_error()
}

// Mesa: main/enable.c _mesa_IsEnabled
#[win32_derive::dllexport]
pub fn glIsEnabled(_ctx: &mut Context, cap: u32) -> u32 {
    if crate::gl::active() {
        // compat:
        return crate::gl::exports::glIsEnabled(_ctx, cap as _);
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::is_enabled(cap);
    }

    if !list::outside_begin_end() {
        return 0;
    }
    front::is_enabled(cap) as u32
}

#[win32_derive::dllexport]
pub fn glIsTexture(_ctx: &mut Context, texture: u32) -> u32 {
    if crate::gl::active() {
        // compat:
        return crate::gl::exports::glIsTexture(_ctx, texture as _);
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::is_texture(texture) as u32;
    }

    if !list::outside_begin_end() {
        return 0;
    }
    front::is_texture(texture) as u32
}

// ---- wgl: one context, always current.
const HGLRC: u32 = 0x6c_0001;

#[win32_derive::dllexport]
pub fn wglCreateContext(_ctx: &mut Context, hdc: u32) -> u32 {
    // The compatibility front end on the WebGPU layer (crate::gl), for programs that opted in.
    if crate::gl::wanted() {
        let Some((w, h)) = crate::user32::host_window_size() else {
            return 0;
        };
        crate::gl::create(w, h);
        return HGLRC;
    }
    let made = GL.with_borrow_mut(|g| {
        if g.is_none() {
            match create_renderer() {
                Ok(r) => *g = Some(Gl::new(r)),
                Err(e) => log::error!("OpenGL: {e}"),
            }
        }
        g.is_some()
    });
    if made { HGLRC } else { 0 }
}

fn create_renderer() -> Result<Renderer, String> {
    let (w, h) = crate::user32::host_window_size().ok_or("no window")?;
    #[cfg(not(target_family = "wasm"))]
    let gl = egl::create()?;
    #[cfg(target_family = "wasm")]
    let gl = remote::Gl::new();
    let r = Renderer::new(gl, w, h)?;
    // Natively the GLES device (Mesa's driver or llvmpipe); in the browser the page's WebGL.
    #[cfg(not(target_family = "wasm"))]
    let device = unsafe { glow::HasContext::get_parameter_string(&r.gl, glow::RENDERER) };
    #[cfg(target_family = "wasm")]
    let device = "the page's WebGL2";
    log::info!("OpenGL: {w}x{h} renderer ready on {device}");
    Ok(r)
}

#[win32_derive::dllexport]
pub fn wglDeleteContext(_ctx: &mut Context, hglrc: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn wglMakeCurrent(_ctx: &mut Context, hdc: u32, hglrc: u32) -> bool {
    crate::opengl32_core::make_current(hglrc);
    crate::gl::make_current(hglrc == HGLRC);
    STATE.lock().unwrap().dc = if hglrc == 0 { 0 } else { hdc };
    true
}

#[win32_derive::dllexport]
pub fn wglGetCurrentContext(_ctx: &mut Context) -> u32 {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::HGLRC_CORE;
    }
    HGLRC
}

#[win32_derive::dllexport]
pub fn wglGetCurrentDC(_ctx: &mut Context) -> u32 {
    STATE.lock().unwrap().dc
}

/// Whether `h` is one of the context handles wglCreateContext (HGLRC) or
/// wglCreateContextAttribsARB (opengl32_core's) hands out.
fn is_context(h: u32) -> bool {
    h == HGLRC || h == crate::opengl32_core::HGLRC_CORE
}

/// Every context is the one context (wglCreateContext returns the same handle), so its lists
/// are already shared. Wine: dlls/opengl32/wgl.c wglShareLists (FALSE, ERROR_INVALID_HANDLE
/// for a handle that isn't a context).
#[win32_derive::dllexport]
pub fn wglShareLists(_ctx: &mut Context, a: u32, b: u32) -> bool {
    if !is_context(a) || !is_context(b) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    crate::faked::faked!(
        "opengl32",
        "one GL context: wglShareLists shares nothing (every HGLRC is the same context)"
    );
    true
}

/// wglCopyContext: with one context, source and destination are the same state, so there is
/// nothing to copy. Wine: dlls/opengl32/wgl.c wglCopyContext (FALSE, ERROR_INVALID_HANDLE for
/// a handle that isn't a context; otherwise the mask's attribute groups are copied).
#[win32_derive::dllexport]
pub fn wglCopyContext(_ctx: &mut Context, src: u32, dst: u32, mask: u32) -> bool {
    // Wine refuses the current context as the destination; with one context (made current by
    // wglMakeCurrent with a DC), every destination is it.
    let current = STATE.lock().unwrap_or_else(|e| e.into_inner()).dc != 0;
    if (current && dst == wglGetCurrentContext(_ctx)) || !is_context(src) || !is_context(dst) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if mask == 0 {
        return true;
    }
    crate::faked::faked!(
        "opengl32",
        "one GL context: wglCopyContext copies nothing (every HGLRC is the same context)"
    );
    true
}

/// Layer planes (overlay/underlay) as Wine has them: layer 0 is the main plane, so its context
/// is wglCreateContext's; any other layer has no handler (NULL, logged as Wine's FIXME is).
/// Wine: dlls/opengl32/wgl.c wglCreateLayerContext.
#[win32_derive::dllexport]
pub fn wglCreateLayerContext(ctx: &mut Context, hdc: u32, layer: i32) -> u32 {
    if layer == 0 {
        return wglCreateContext(ctx, hdc);
    }
    log::warn!("wglCreateLayerContext: no handler for layer {layer} (as Wine)");
    0
}

/// No layer planes: FALSE, as Wine. Wine: dlls/opengl32/wgl.c wglDescribeLayerPlane.
#[win32_derive::dllexport]
pub fn wglDescribeLayerPlane(
    _ctx: &mut Context,
    hdc: u32,
    format: i32,
    layer: i32,
    bytes: u32,
    plpd: u32,
) -> bool {
    log::warn!(
        "wglDescribeLayerPlane({hdc:#x}, {format}, {layer}, {bytes}, {plpd:#x}): no layer planes (FALSE, as Wine)"
    );
    false
}

/// No layer palettes: 0 entries, as Wine. Wine: dlls/opengl32/wgl.c wglGetLayerPaletteEntries.
#[win32_derive::dllexport]
pub fn wglGetLayerPaletteEntries(
    _ctx: &mut Context,
    hdc: u32,
    layer: i32,
    start: i32,
    count: i32,
    colors: u32,
) -> i32 {
    log::warn!(
        "wglGetLayerPaletteEntries({hdc:#x}, {layer}, {start}, {count}, {colors:#x}): no layer palettes (0, as Wine)"
    );
    0
}

/// No layer palettes: FALSE, as Wine. Wine: dlls/opengl32/wgl.c wglRealizeLayerPalette.
#[win32_derive::dllexport]
pub fn wglRealizeLayerPalette(_ctx: &mut Context, hdc: u32, layer: i32, realize: bool) -> bool {
    log::warn!(
        "wglRealizeLayerPalette({hdc:#x}, {layer}, {realize}): no layer palettes (FALSE, as Wine)"
    );
    false
}

/// No layer palettes: 0 entries set, as Wine. Wine: dlls/opengl32/wgl.c wglSetLayerPaletteEntries.
#[win32_derive::dllexport]
pub fn wglSetLayerPaletteEntries(
    _ctx: &mut Context,
    hdc: u32,
    layer: i32,
    start: i32,
    count: i32,
    colors: u32,
) -> i32 {
    log::warn!(
        "wglSetLayerPaletteEntries({hdc:#x}, {layer}, {start}, {count}, {colors:#x}): no layer palettes (0, as Wine)"
    );
    0
}

const WGL_SWAP_MAIN_PLANE: u32 = 1;

/// The main plane swaps as SwapBuffers does; other planes don't exist and are ignored (TRUE),
/// as Wine. Wine: dlls/opengl32/wgl.c wglSwapLayerBuffers (wglSwapBuffers for the main plane,
/// a WARN for the rest).
#[win32_derive::dllexport]
pub fn wglSwapLayerBuffers(ctx: &mut Context, hdc: u32, planes: u32) -> bool {
    if planes & WGL_SWAP_MAIN_PLANE != 0 && !crate::gdi32::SwapBuffers(ctx, hdc) {
        return false;
    }
    let rest = planes & !WGL_SWAP_MAIN_PLANE;
    if rest != 0 {
        log::warn!("wglSwapLayerBuffers: layers {rest:#x} unhandled (as Wine)");
    }
    true
}

/// Font display lists. Wine builds them from GetGlyphOutline (bitmaps through glBitmap, outlines
/// through GLU tessellation); winapi has neither display lists (glNewList) nor drawn bitmaps, so
/// it refuses: FALSE, the failure Wine returns, and a faked-registry entry because it does less.
/// Wine: dlls/opengl32/wgl.c wglUseFontBitmaps_common, wglUseFontOutlines_common.
#[win32_derive::dllexport]
pub fn wglUseFontBitmapsA(
    _ctx: &mut Context,
    hdc: u32,
    first: u32,
    count: u32,
    list_base: u32,
) -> bool {
    let _ = (hdc, first, count, list_base);
    crate::faked::faked!(
        "opengl32",
        "wglUseFontBitmapsA refused (FALSE): no display lists or glBitmap drawing"
    );
    false
}

/// See wglUseFontBitmapsA. Wine: dlls/opengl32/wgl.c wglUseFontOutlinesA.
#[win32_derive::dllexport]
pub fn wglUseFontOutlinesA(
    _ctx: &mut Context,
    hdc: u32,
    first: u32,
    count: u32,
    list_base: u32,
    deviation: f32,
    extrusion: f32,
    format: i32,
    lpgmf: u32,
) -> bool {
    let _ = (
        hdc, first, count, list_base, deviation, extrusion, format, lpgmf,
    );
    crate::faked::faked!(
        "opengl32",
        "wglUseFontOutlinesA refused (FALSE): no display lists or GLU tessellation"
    );
    false
}

/// An undocumented export; Wine's returns 0 and does nothing. Wine: dlls/opengl32/wgl.c glDebugEntry.
#[win32_derive::dllexport]
pub fn glDebugEntry(_ctx: &mut Context, _unknown1: i32, _unknown2: i32) -> i32 {
    0
}

/// Extension entry points: the core profile's (opengl32_core, when the program's layout has
/// them); OpenGlDrv's GL 1.x path advertises no extensions.
#[win32_derive::dllexport]
pub fn wglGetProcAddress(ctx: &mut Context, name: u32) -> u32 {
    if name < 0x1000 {
        return 0;
    }
    let name = ctx.memory.read_str(name);
    if crate::gl::active() {
        let addr = crate::kernel32::lookup_export("opengl32_ext", &name)
            .or_else(|| crate::kernel32::lookup_export("opengl32", &name))
            .unwrap_or(0);
        if addr == 0 {
            log::debug!("wglGetProcAddress({name}): not provided");
        }
        return addr;
    }
    let addr = crate::opengl32_core::get_proc_address(&name);
    if addr == 0 {
        log::trace!("wglGetProcAddress({name}): not provided");
    }
    addr
}

#[win32_derive::dllexport]
pub fn glTexImage1D(
    _ctx: &mut Context,
    a0: u32,
    a1: i32,
    a2: i32,
    a3: i32,
    a4: i32,
    a5: u32,
    a6: u32,
    a7: u32,
) {
    if list::save(move |c| glTexImage1D(c, a0, a1, a2, a3, a4, a5, a6, a7)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // No 1D textures on either front end: registered, never silent.
    crate::faked::faked!("opengl32", "glTexImage1D: no 1D textures, nothing uploaded");
}

#[win32_derive::dllexport]
pub fn glTexParameteriv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexParameteriv(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glTexParameteriv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glTexParameteriv/fv ignored on the GL 1.x front"
    );
}

#[win32_derive::dllexport]
pub fn glTexParameterfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexParameterfv(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glTexParameterfv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glTexParameteriv/fv ignored on the GL 1.x front"
    );
}

#[win32_derive::dllexport]
pub fn glTexEnvi(_ctx: &mut Context, a0: u32, a1: u32, a2: i32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexEnvi(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if list::save(move |c| glTexEnvi(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture environment (glTexEnv*) ignored on the GL 1.x front: every texture modulates (GL 1.1 spec 3.8.5)"
    );
}

#[win32_derive::dllexport]
pub fn glTexEnvf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexEnvf(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if list::save(move |c| glTexEnvf(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture environment (glTexEnv*) ignored on the GL 1.x front: every texture modulates (GL 1.1 spec 3.8.5)"
    );
}

#[win32_derive::dllexport]
pub fn glTexEnviv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexEnviv(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glTexEnviv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture environment (glTexEnv*) ignored on the GL 1.x front: every texture modulates (GL 1.1 spec 3.8.5)"
    );
}

#[win32_derive::dllexport]
pub fn glTexEnvfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexEnvfv(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glTexEnvfv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture environment (glTexEnv*) ignored on the GL 1.x front: every texture modulates (GL 1.1 spec 3.8.5)"
    );
}

#[win32_derive::dllexport]
pub fn glTexGeni(_ctx: &mut Context, a0: u32, a1: u32, a2: i32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexGeni(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if list::save(move |c| glTexGeni(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture coordinate generation (glTexGen*) ignored on the GL 1.x front (GL 1.1 spec 2.10.4)"
    );
}

#[win32_derive::dllexport]
pub fn glTexGenf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexGenf(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if list::save(move |c| glTexGenf(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture coordinate generation (glTexGen*) ignored on the GL 1.x front (GL 1.1 spec 2.10.4)"
    );
}

#[win32_derive::dllexport]
pub fn glTexGenfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTexGenfv(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glTexGenfv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture coordinate generation (glTexGen*) ignored on the GL 1.x front (GL 1.1 spec 2.10.4)"
    );
}

// Mesa: main/stencil.c _mesa_ClearStencil
#[win32_derive::dllexport]
pub fn glClearStencil(_ctx: &mut Context, a0: i32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glClearStencil(_ctx, a0 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::clear_stencil(a0);
    }

    if list::save(move |c| glClearStencil(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::clear_stencil(a0);
}

#[win32_derive::dllexport]
pub fn glLoadMatrixd(ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glLoadMatrixd(ctx, a0 as _);
        return;
    }
    let v: [f32; 16] = std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(a0.wrapping_add((i as u32).wrapping_mul(8))) as f32
    });
    front::matrix_cmd(v, true);
}

#[win32_derive::dllexport]
pub fn glMultMatrixd(ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glMultMatrixd(ctx, a0 as _);
        return;
    }
    let v: [f32; 16] = std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(a0.wrapping_add((i as u32).wrapping_mul(8))) as f32
    });
    front::matrix_cmd(v, false);
}

#[win32_derive::dllexport]
pub fn glTranslated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glTranslated(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    front::matrix_cmd(front::translation(a0 as f32, a1 as f32, a2 as f32), false);
}

#[win32_derive::dllexport]
pub fn glScalef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glScalef(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    front::matrix_cmd(front::scaling(a0, a1, a2), false);
}

#[win32_derive::dllexport]
pub fn glScaled(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glScaled(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    front::matrix_cmd(front::scaling(a0 as f32, a1 as f32, a2 as f32), false);
}

#[win32_derive::dllexport]
pub fn glRotatef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glRotatef(_ctx, a0 as _, a1 as _, a2 as _, a3 as _);
        return;
    }
    let m = front::rotation(a0 as f64, a1 as f64, a2 as f64, a3 as f64);
    front::matrix_cmd(m.unwrap_or(front::IDENTITY), false);
}

#[win32_derive::dllexport]
pub fn glRotated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glRotated(_ctx, a0 as _, a1 as _, a2 as _, a3 as _);
        return;
    }
    let m = front::rotation(a0, a1, a2, a3);
    front::matrix_cmd(m.unwrap_or(front::IDENTITY), false);
}

// Mesa: main/blend.c _mesa_ColorMask
#[win32_derive::dllexport]
pub fn glColorMask(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glColorMask(_ctx, a0 as _, a1 as _, a2 as _, a3 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::color_mask([a0 != 0, a1 != 0, a2 != 0, a3 != 0]);
    }

    if list::save(move |c| glColorMask(c, a0, a1, a2, a3)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::color_mask([a0 != 0, a1 != 0, a2 != 0, a3 != 0]);
}

#[win32_derive::dllexport]
pub fn glShadeModel(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glShadeModel(_ctx, a0 as _);
        return;
    }
    if list::save(move |c| glShadeModel(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::shade_model(a0);
}

// Mesa: main/polygon.c _mesa_FrontFace
#[win32_derive::dllexport]
pub fn glFrontFace(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glFrontFace(_ctx, a0 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::front_face(a0);
    }

    if list::save(move |c| glFrontFace(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::front_face(a0);
}

// Mesa: main/hint.c _mesa_Hint (stores the mode; drawing ignores it)
#[win32_derive::dllexport]
pub fn glHint(_ctx: &mut Context, a0: u32, a1: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glHint(_ctx, a0 as _, a1 as _);
        return;
    }
    if list::save(move |c| glHint(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: hints don't change drawing (GL 1.5 5.6 lets an implementation ignore
    // them); the mode is kept for glGet.
    front::hint(a0, a1);
}

#[win32_derive::dllexport]
pub fn glPixelStorei(_ctx: &mut Context, pname: u32, value: i32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glPixelStorei(_ctx, pname as _, value as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::pixel_store(pname, value);
    }

    if !list::outside_begin_end() {
        return;
    }
    front::pixel_store(pname, value);
}

#[win32_derive::dllexport]
pub fn glPixelStoref(_ctx: &mut Context, a0: u32, a1: f32) {
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glPixelStoref: pixel-store state ignored (glPixelStorei is honoured)"
    );
}

#[win32_derive::dllexport]
pub fn glReadPixels(
    ctx: &mut Context,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glReadPixels(
            ctx,
            x as _,
            y as _,
            width as _,
            height as _,
            format as _,
            ty as _,
            pixels as _,
        );
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::read_pixels(
            ctx, x, y, width, height, format, ty, pixels,
        );
    }

    if !list::outside_begin_end() {
        return;
    }
    front::read_pixels(ctx, x, y, width, height, format, ty, pixels);
}

#[win32_derive::dllexport]
pub fn glFlush(_ctx: &mut Context) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glFlush(_ctx);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: nothing to do; draws reach GLES when made (Mesa: main/context.c _mesa_Flush only flushes the driver).
}

#[win32_derive::dllexport]
pub fn glFinish(_ctx: &mut Context) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glFinish(_ctx);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: nothing to do; every readback flushes first (Mesa: main/context.c _mesa_Finish waits for the driver).
}

/// glFog's work on the GL 1.x front, compiled into a display list with its values (GL 1.1 spec
/// 5.4: pointer arguments are read when the command is compiled).
fn fog_cmd(pname: u32, v: Vec<f32>) {
    let saved = v.clone();
    if list::save(move |_| fog_cmd(pname, saved.clone())) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::fog(pname, &v);
}

/// Fog on the GL 1.x front (front.rs fog); the compatibility front has none yet.
/// Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport]
pub fn glFogf(_ctx: &mut Context, a0: u32, a1: f32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "gl",
            "fog (glFog*): ignored on the compatibility front, nothing is fogged (GL 1.1 spec 3.9)"
        );
        return;
    }
    fog_cmd(a0, vec![a1]);
}

/// Fog on the GL 1.x front (front.rs fog); the compatibility front has none yet.
/// Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport]
pub fn glFogi(_ctx: &mut Context, a0: u32, a1: i32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "gl",
            "fog (glFog*): ignored on the compatibility front, nothing is fogged (GL 1.1 spec 3.9)"
        );
        return;
    }
    fog_cmd(a0, vec![a1 as f32]);
}

/// Fog on the GL 1.x front (front.rs fog); the compatibility front has none yet.
/// Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport]
pub fn glFogfv(ctx: &mut Context, a0: u32, a1: u32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "gl",
            "fog (glFog*): ignored on the compatibility front, nothing is fogged (GL 1.1 spec 3.9)"
        );
        return;
    }
    let n: u32 = if a0 == 0x0b66 { 4 } else { 1 };
    let v: Vec<f32> = (0..n)
        .map(|i| ctx.memory.read::<f32>(a1.wrapping_add(i.wrapping_mul(4))))
        .collect();
    fog_cmd(a0, v);
}

/// Fog on the GL 1.x front (front.rs fog); the compatibility front has none yet.
/// Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport]
pub fn glFogiv(ctx: &mut Context, a0: u32, a1: u32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "gl",
            "fog (glFog*): ignored on the compatibility front, nothing is fogged (GL 1.1 spec 3.9)"
        );
        return;
    }
    // Colours as integers map [-2^31, 2^31 - 1] to [-1, 1] (GL 1.1 spec 2.13, table 2.6).
    let n: u32 = if a0 == 0x0b66 { 4 } else { 1 };
    let v: Vec<f32> = (0..n)
        .map(|i| {
            let x = ctx.memory.read::<i32>(a1.wrapping_add(i.wrapping_mul(4)));
            if a0 == 0x0b66 {
                x as f32 / i32::MAX as f32
            } else {
                x as f32
            }
        })
        .collect();
    fog_cmd(a0, v);
}

// Mesa: main/lines.c _mesa_LineWidth (width <= 0: GL_INVALID_VALUE, unchanged)
#[win32_derive::dllexport]
pub fn glLineWidth(_ctx: &mut Context, a0: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glLineWidth(_ctx, a0 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::line_width(a0);
    }

    if list::save(move |c| glLineWidth(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::line_width(a0);
}

#[win32_derive::dllexport]
pub fn glPointSize(_ctx: &mut Context, a0: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glPointSize(_ctx, a0 as _);
        return;
    }
    if list::save(move |c| glPointSize(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!("opengl32", "glPointSize ignored on the GL 1.x front");
}

#[win32_derive::dllexport]
pub fn glPolygonMode(_ctx: &mut Context, a0: u32, a1: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glPolygonMode(_ctx, a0 as _, a1 as _);
        return;
    }
    if list::save(move |c| glPolygonMode(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glPolygonMode ignored on the GL 1.x front: lines and points draw filled"
    );
}

#[win32_derive::dllexport]
pub fn glNormalPointer(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glNormalPointer(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!("opengl32", "glNormalPointer ignored on the GL 1.x front");
}

#[win32_derive::dllexport]
pub fn glPushAttrib(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glPushAttrib(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "attribute stack (glPushAttrib/glPopAttrib): state is not saved or restored (GL 1.1 spec 6.1.12)"
    );
}

#[win32_derive::dllexport]
pub fn glPopAttrib(_ctx: &mut Context) {
    if list::save(move |c| glPopAttrib(c)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "attribute stack (glPushAttrib/glPopAttrib): state is not saved or restored (GL 1.1 spec 6.1.12)"
    );
}

#[win32_derive::dllexport]
pub fn glPushClientAttrib(_ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "client attribute stack (glPushClientAttrib/glPopClientAttrib): arrays and pixel store not saved or restored"
    );
}

#[win32_derive::dllexport]
pub fn glPopClientAttrib(_ctx: &mut Context) {
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "client attribute stack (glPushClientAttrib/glPopClientAttrib): arrays and pixel store not saved or restored"
    );
}

// Mesa: main/stencil.c _mesa_StencilFunc (both faces)
#[win32_derive::dllexport]
pub fn glStencilFunc(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glStencilFunc(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_func(a0, a1, a2);
    }

    if list::save(move |c| glStencilFunc(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::stencil_func(a0, a1, a2);
}

// Mesa: main/stencil.c _mesa_StencilOp (both faces)
#[win32_derive::dllexport]
pub fn glStencilOp(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glStencilOp(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_op(a0, a1, a2);
    }

    if list::save(move |c| glStencilOp(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::stencil_op(a0, a1, a2);
}

// Mesa: main/stencil.c _mesa_StencilMask (both faces)
#[win32_derive::dllexport]
pub fn glStencilMask(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glStencilMask(_ctx, a0 as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_mask(a0);
    }

    if list::save(move |c| glStencilMask(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    front::stencil_mask(a0);
}

#[win32_derive::dllexport]
pub fn glLightModeli(_ctx: &mut Context, a0: u32, a1: i32) {
    if list::save(move |c| glLightModeli(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glLightModelfv(_ctx: &mut Context, a0: u32, a1: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glLightModelfv(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glLightf(_ctx: &mut Context, a0: u32, a1: u32, a2: f32) {
    if list::save(move |c| glLightf(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glLightfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glLightfv(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glMaterialfv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    // Compiled with its pointer: the values aren't read (a registered gap).
    if list::save(move |c| glMaterialfv(c, a0, a1, a2)) {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glColorMaterial(_ctx: &mut Context, a0: u32, a1: u32) {
    if list::save(move |c| glColorMaterial(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting (glLight*, glLightModel*, glMaterial*, glColorMaterial): ignored, vertices keep their glColor (GL 1.1 spec 2.13)"
    );
}

#[win32_derive::dllexport]
pub fn glGetTexLevelParameteriv(_ctx: &mut Context, a0: u32, a1: i32, a2: u32, a3: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glGetTexLevelParameteriv(_ctx, a0 as _, a1 as _, a2 as _, a3 as _);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glGetTexLevelParameteriv on the GL 1.x front: nothing written, the caller reads its own buffer"
    );
}

#[win32_derive::dllexport]
pub fn glGetTexParameteriv(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glGetTexParameteriv: nothing written, the caller reads its own buffer"
    );
}

#[win32_derive::dllexport]
pub fn glReadBuffer(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glReadBuffer(_ctx, a0 as _);
        return;
    }
    if list::save(move |c| glReadBuffer(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glReadBuffer/glDrawBuffer ignored on the GL 1.x front: always the back buffer"
    );
}

#[win32_derive::dllexport]
pub fn glDrawBuffer(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glDrawBuffer(_ctx, a0 as _);
        return;
    }
    if list::save(move |c| glDrawBuffer(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glReadBuffer/glDrawBuffer ignored on the GL 1.x front: always the back buffer"
    );
}

#[win32_derive::dllexport]
pub fn glClipPlane(_ctx: &mut Context, a0: u32, a1: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glClipPlane(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "user clip planes (glClipPlane): ignored, nothing is clipped (GL 1.1 spec 2.11)"
    );
}

#[win32_derive::dllexport]
pub fn glLockArraysEXT(_ctx: &mut Context, a0: i32, a1: i32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glLockArraysEXT(_ctx, a0 as _, a1 as _);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: nothing to do; locking is a hint, arrays are read at draw time (Mesa: main/varray.c _mesa_LockArraysEXT only records the range).
}

#[win32_derive::dllexport]
pub fn glUnlockArraysEXT(_ctx: &mut Context) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glUnlockArraysEXT(_ctx);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: nothing to do; locking is a hint (Mesa: main/varray.c _mesa_UnlockArraysEXT).
}

#[win32_derive::dllexport]
pub fn glActiveTextureARB(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glActiveTextureARB(_ctx, a0 as _);
        return;
    }
    if list::save(move |c| glActiveTextureARB(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

#[win32_derive::dllexport]
pub fn glClientActiveTextureARB(_ctx: &mut Context, a0: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glClientActiveTextureARB(_ctx, a0 as _);
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord2fARB(_ctx: &mut Context, a0: u32, a1: f32, a2: f32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glMultiTexCoord2fARB(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    if list::save(move |c| glMultiTexCoord2fARB(c, a0, a1, a2)) {
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

#[win32_derive::dllexport]
pub fn glMultiTexCoord2fvARB(_ctx: &mut Context, a0: u32, a1: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glMultiTexCoord2fvARB(_ctx, a0 as _, a1 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

#[win32_derive::dllexport]
pub fn glColorTableEXT(_ctx: &mut Context, a0: u32, a1: u32, a2: i32, a3: u32, a4: u32, a5: u32) {
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "paletted textures (glColorTableEXT): the palette is ignored"
    );
}

#[win32_derive::dllexport]
pub fn glPrioritizeTextures(_ctx: &mut Context, a0: i32, a1: u32, a2: u32) {
    if crate::gl::active() {
        // compat:
        crate::gl::exports::glPrioritizeTextures(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glPrioritizeTextures(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // GL 1.x front: nothing to do; priorities are a hint (Mesa: main/texobj.c _mesa_PrioritizeTextures only stores them).
}

#[win32_derive::dllexport]
pub fn glRasterPos2i(_ctx: &mut Context, a0: i32, a1: i32) {
    if list::save(move |c| glRasterPos2i(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "raster position and pixel drawing (glRasterPos*, glDrawPixels): nothing is drawn (GL 1.1 spec 2.12, 3.6)"
    );
}

#[win32_derive::dllexport]
pub fn glRasterPos2f(_ctx: &mut Context, a0: f32, a1: f32) {
    if list::save(move |c| glRasterPos2f(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "raster position and pixel drawing (glRasterPos*, glDrawPixels): nothing is drawn (GL 1.1 spec 2.12, 3.6)"
    );
}

#[win32_derive::dllexport]
pub fn glBitmap(_ctx: &mut Context, a0: i32, a1: i32, a2: f32, a3: f32, a4: f32, a5: f32, a6: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glBitmap(c, a0, a1, a2, a3, a4, a5, a6)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap, as glDrawPixels: no raster position, so the bitmap is neither drawn nor
    // advances it (GL 1.1 spec 3.7 "Bitmaps"). Registered, never silent.
    let _ = (a0, a1, a2, a3, a4, a5, a6);
    crate::faked::faked!(
        "opengl32",
        "glBitmap: nothing is drawn and the raster position doesn't move (GL 1.1 spec 3.7)"
    );
}

#[win32_derive::dllexport]
pub fn glDrawPixels(_ctx: &mut Context, a0: i32, a1: i32, a2: u32, a3: u32, a4: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glDrawPixels(c, a0, a1, a2, a3, a4)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "raster position and pixel drawing (glRasterPos*, glDrawPixels): nothing is drawn (GL 1.1 spec 2.12, 3.6)"
    );
}

#[win32_derive::dllexport]
pub fn glLogicOp(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glLogicOp(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!("opengl32", "glLogicOp: logic ops ignored (GLES has none)");
}

#[win32_derive::dllexport]
pub fn glLineStipple(_ctx: &mut Context, a0: i32, a1: u32) {
    if list::save(move |c| glLineStipple(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!("opengl32", "glLineStipple: lines drawn solid");
}

/// Layer planes, font lists and glDebugEntry as Wine has them (dlls/opengl32/wgl.c; Wine's
/// opengl32 tests don't cover them, so these are the checks).
#[cfg(test)]
mod wgl_tests {
    use super::*;

    #[test]
    fn layer_planes_refused_as_wine() {
        let mut ctx = crate::test_util::context();
        // Layer 0 is wglCreateContext's (not made here: it needs a renderer); others are NULL.
        assert_eq!(wglCreateLayerContext(&mut ctx, 0x1234, 1), 0);
        assert_eq!(wglCreateLayerContext(&mut ctx, 0x1234, -1), 0);
        assert!(!wglDescribeLayerPlane(&mut ctx, 0x1234, 1, 1, 32, 0x2000));
        assert_eq!(
            wglGetLayerPaletteEntries(&mut ctx, 0x1234, 1, 0, 16, 0x2000),
            0
        );
        assert_eq!(
            wglSetLayerPaletteEntries(&mut ctx, 0x1234, 1, 0, 16, 0x2000),
            0
        );
        assert!(!wglRealizeLayerPalette(&mut ctx, 0x1234, 1, true));
        // Only overlay planes (WGL_SWAP_OVERLAY1 = 2): ignored, TRUE, nothing swapped.
        assert!(wglSwapLayerBuffers(&mut ctx, 0x1234, 2));
        assert!(wglSwapLayerBuffers(&mut ctx, 0x1234, 0));
    }

    #[test]
    fn font_lists_refused_and_registered() {
        let mut ctx = crate::test_util::context();
        assert!(!wglUseFontBitmapsA(&mut ctx, 0x1234, 0, 256, 1000));
        assert!(!wglUseFontOutlinesA(
            &mut ctx, 0x1234, 0, 256, 1000, 0.0, 0.1, 1, 0
        ));
        let snap = crate::faked::snapshot();
        for f in ["wglUseFontBitmapsA", "wglUseFontOutlinesA"] {
            assert!(
                snap.iter().any(|(_k, area, what, n)| *area == "opengl32"
                    && what.starts_with(f)
                    && *n > 0),
                "{f} not in the faked registry"
            );
        }
    }

    #[test]
    fn gl_debug_entry_is_zero() {
        let mut ctx = crate::test_util::context();
        assert_eq!(glDebugEntry(&mut ctx, 1, 2), 0);
    }

    #[test]
    fn gl_bitmap_is_registered() {
        let mut ctx = crate::test_util::context();
        glBitmap(&mut ctx, 8, 8, 0.0, 0.0, 8.0, 0.0, 0x2000);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_k, area, what, n)| *area == "opengl32"
                    && what.starts_with("glBitmap")
                    && *n > 0)
        );
    }
}
