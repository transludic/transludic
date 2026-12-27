//! opengl32.dll: OpenGL 1.1 for OpenGlDrv, which loads it with LoadLibrary and looks every
//! entry point up by name (see EXPORTS). The context, strings and queries are here; drawing
//! is in front.rs (GL 1.x state) and render.rs (GLES3/WebGL2, which in the browser the page
//! runs, see remote.rs). Entry points OpenGlDrv
//! resolves but never calls are no-ops; names nothing provides are stubs that stop.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, non_upper_case_globals, unused_variables)]

use crate::Context;
use std::sync::Mutex;

mod compat;
pub(crate) mod contexts;
#[cfg(all(test, not(target_family = "wasm")))]
mod copytex_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod core_switch_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod drawbuffer_core_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod drawbuffer_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod drawpixels_tests;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod egl;
mod front;
#[cfg(all(test, not(target_family = "wasm")))]
mod glcov_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod glu_mipmap_tests;
mod imm;
#[cfg(all(test, not(target_family = "wasm")))]
mod index_tests;
mod legacy;
mod lighting;
pub(crate) mod list;
pub(crate) mod pack;
#[cfg(all(test, not(target_family = "wasm")))]
mod pixel_at_tests;
pub(crate) mod pixelformat;
#[cfg(target_family = "wasm")]
pub(crate) mod remote;
pub(crate) mod render;
#[cfg(all(test, not(target_family = "wasm")))]
mod switch_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests_canvas_frames;
#[cfg(test)]
mod tests_clip_planes;
#[cfg(test)]
mod tests_initial_viewport;
#[cfg(test)]
mod tests_no_context;
#[cfg(test)]
mod tests_opengl_review;
#[cfg(test)]
mod tests_wgl_busy;
#[cfg(test)]
mod tests_wgl_get_proc;
mod texenv;
#[cfg(all(test, not(target_family = "wasm")))]
mod texfloat_tests;
pub(crate) mod unpack;
#[cfg(all(test, not(target_family = "wasm")))]
mod zsread_tests;
pub use compat::*;
pub use front::*;
pub use imm::*;
pub use legacy::*;
pub use lighting::*;
pub use pixelformat::*;
use render::Renderer;
pub use texenv::*;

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
}

static STATE: Mutex<State> = Mutex::new(State {
    next_texture: 1,
    strings: [0; 4],
});

struct StateGuard {
    guard: std::sync::MutexGuard<'static, State>,
    _audit: crate::gil::lock_audit::Guard,
}

impl std::ops::Deref for StateGuard {
    type Target = State;
    fn deref(&self) -> &State {
        &self.guard
    }
}

impl std::ops::DerefMut for StateGuard {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.guard
    }
}

fn state() -> StateGuard {
    let audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "opengl32::STATE");
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    StateGuard {
        guard,
        _audit: audit,
    }
}

const GL_VENDOR: u32 = 0x1f00;
const GL_MAX_TEXTURE_SIZE: u32 = 0x0d33;
const GL_MAX_TEXTURE_UNITS_ARB: u32 = 0x84e2;

/// Whether this thread has a current OpenGL context (Wine: dlls/opengl32/wgl.c;
/// tests/opengl.c:3151, 4618, 6168, 6182-6184).
// provenance: wine-informed dlls/opengl32/wgl.c
fn has_current_context() -> bool {
    if crate::opengl32_core::active() || crate::gl::active() {
        return true;
    }
    if contexts::any() {
        return contexts::current() != 0;
    }
    // Unit tests install GL directly without calling wglCreateContext.
    GL.with_borrow(|g| g.is_some())
}

/// GL_VENDOR, GL_RENDERER, GL_VERSION, GL_EXTENSIONS. No extensions: single texture units,
/// no paletted textures, plain RGBA uploads.
// Mesa: mesa/main/getstring.c _mesa_GetString
// Wine: dlls/opengl32/wgl.c (NULL with no current context)
#[win32_derive::dllexport(nolock)]
pub fn glGetString(ctx: &mut Context, name: u32) -> u32 {
    if !has_current_context() {
        return 0;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::get_string(ctx, name);
    }
    if !list::outside_begin_end() {
        return 0;
    }
    if crate::gl::active() {
        return crate::gl::exports::glGetString(ctx, name as _);
    }
    let i = name.wrapping_sub(GL_VENDOR) as usize;
    let text: &[u8] = match i {
        0 => b"Theseus\0",
        1 => b"WebGL2 fixed-function emulation\0",
        2 => b"1.1.0\0",
        3 => b"\0",
        _ => return 0,
    };
    let mut s = state();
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
#[win32_derive::dllexport(nolock)]
pub fn glGetIntegerv(ctx: &mut Context, pname: u32, params: u32) {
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
    if crate::gl::active() {
        crate::gl::exports::glGetIntegerv(ctx, pname as _, params as _);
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

// Mesa: mesa/main/get.c _mesa_GetFloatv
#[win32_derive::dllexport(nolock)]
pub fn glGetFloatv(ctx: &mut Context, pname: u32, params: u32) {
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
    if crate::gl::active() {
        crate::gl::exports::glGetFloatv(ctx, pname as _, params as _);
        return;
    }
    get_values(ctx, pname, params, 4, |ctx, a, v| {
        ctx.memory.write::<f32>(a, v as f32)
    });
}

// Mesa: mesa/main/get.c _mesa_GetDoublev
#[win32_derive::dllexport(nolock)]
pub fn glGetDoublev(ctx: &mut Context, pname: u32, params: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glGetDoublev(ctx, pname as _, params as _);
        return;
    }
    get_values(ctx, pname, params, 8, |ctx, a, v| {
        ctx.memory.write::<f64>(a, v)
    });
}

// Mesa: main/get.c _mesa_GetBooleanv (any nonzero value is GL_TRUE)
#[win32_derive::dllexport(nolock)]
pub fn glGetBooleanv(ctx: &mut Context, pname: u32, params: u32) {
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
    if crate::gl::active() {
        crate::gl::exports::glGetBooleanv(ctx, pname as _, params as _);
        return;
    }
    get_values(ctx, pname, params, 1, |ctx, a, v| {
        ctx.memory.write::<u8>(a, (v != 0.) as u8)
    });
}

// Mesa: mesa/main/texobj.c _mesa_GenTextures
#[win32_derive::dllexport(nolock)]
pub fn glGenTextures(ctx: &mut Context, n: i32, textures: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::gen_textures(ctx, n, textures);
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glGenTextures(ctx, n as _, textures as _);
        return;
    }
    let count = n.max(0) as u32;
    let first = contexts::texture_names(count).unwrap_or_else(|| {
        let mut s = state();
        let first = s.next_texture;
        s.next_texture = first.wrapping_add(count);
        first
    });
    for i in 0..count {
        ctx.memory.write::<u32>(
            textures.wrapping_add(i.wrapping_mul(4)),
            first.wrapping_add(i),
        );
    }
}

// Mesa: mesa/main/errors.c _mesa_GetError
// Wine: dlls/opengl32/wgl.c (GL_INVALID_OPERATION with no current context)
#[win32_derive::dllexport(nolock)]
pub fn glGetError(_ctx: &mut Context) -> u32 {
    if !has_current_context() {
        return list::GL_INVALID_OPERATION;
    }
    if crate::opengl32_core::active() {
        return 0;
    }
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return 0;
        }
        return crate::gl::exports::glGetError(_ctx);
    }
    // The GL 1.x front's error flag (list.rs; GL 1.1 spec 2.5).
    list::get_error()
}

// Mesa: main/enable.c _mesa_IsEnabled
#[win32_derive::dllexport(nolock)]
pub fn glIsEnabled(_ctx: &mut Context, cap: u32) -> u32 {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::is_enabled(cap);
    }
    if !list::outside_begin_end() {
        return 0;
    }
    if crate::gl::active() {
        return crate::gl::exports::glIsEnabled(_ctx, cap as _);
    }
    front::is_enabled(cap) as u32
}

// Mesa: mesa/main/texobj.c _mesa_IsTexture
#[win32_derive::dllexport(nolock)]
pub fn glIsTexture(_ctx: &mut Context, texture: u32) -> u32 {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::is_texture(texture) as u32;
    }
    if !list::outside_begin_end() {
        return 0;
    }
    if crate::gl::active() {
        return crate::gl::exports::glIsTexture(_ctx, texture as _);
    }
    front::is_texture(texture) as u32
}

// ---- wgl: one context, always current.
const HGLRC: u32 = 0x6c_0001;

// Wine: dlls/opengl32/wgl.c wglCreateContext (win32u/opengl.c create_context)
// provenance: wine-informed dlls/opengl32/wgl.c wglCreateContext
#[win32_derive::dllexport(nolock)]
pub fn wglCreateContext(ctx: &mut Context, hdc: u32) -> u32 {
    create_context(ctx, Some(hdc))
}

/// wglCreateContext; `hdc` None for SDL_GL_CreateContext, whose window has no Win32 DC to
/// check (sdl2.rs).
// provenance: wine-informed dlls/win32u/opengl.c create_context
pub(crate) fn create_context(_ctx: &mut Context, hdc: Option<u32>) -> u32 {
    // The compatibility front end on the WebGPU layer (crate::gl), for programs that opted in.
    // (Once the GL 1.x front exists, the program uses it.)
    if !gl1() && crate::gl::wanted() {
        let Some((w, h)) = crate::user32::host_window_size() else {
            return 0;
        };
        crate::gl::create(w, h);
        return HGLRC;
    }
    if let Some(hdc) = hdc {
        if !dc_usable(hdc) {
            crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
            return 0;
        }
        // Wine: win32u/opengl.c create_context: a DC without a pixel format.
        if pixelformat::get(hdc) == 0 {
            crate::kernel32::set_last_error(2000); // ERROR_INVALID_PIXEL_FORMAT
            return 0;
        }
    }
    // Each context its own state and share group (contexts.rs; Wine: wgl.c
    // wglCreateContextAttribsARB, alloc_client_context).
    if !ensure_front() {
        return 0;
    }
    contexts::create()
}

// A worker may have no host window of its own (and SDL must stay on its thread).
static FRONT_SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

fn ensure_front() -> bool {
    GL.with_borrow_mut(|g| {
        if g.is_none() {
            match create_renderer() {
                Ok(r) => *g = Some(Gl::new(r)),
                Err(e) => log::error!("OpenGL: {e}"),
            }
        }
        if let Some(g) = g {
            let _ = FRONT_SIZE.set((g.r.width, g.r.height));
            #[cfg(not(target_family = "wasm"))]
            egl::note_front();
            true
        } else {
            false
        }
    })
}

fn create_renderer() -> Result<Renderer, String> {
    let (w, h) = FRONT_SIZE
        .get()
        .copied()
        .or_else(crate::user32::host_window_size)
        .ok_or("no window")?;
    #[cfg(not(target_family = "wasm"))]
    let gl = egl::create_front()?;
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

// provenance: wine-informed dlls/opengl32/wgl.c wglDeleteContext
#[win32_derive::dllexport(nolock)]
pub fn wglDeleteContext(ctx: &mut Context, hglrc: u32) -> bool {
    // Wine: wgl.c wglDeleteContext: a context current on another thread is ERROR_BUSY (170);
    // ERROR_INVALID_HANDLE for a handle that isn't a context; the current context is released first.
    if hglrc != 0 && contexts::owner_conflict(hglrc, ctx.thread_id) {
        crate::kernel32::set_last_error(170); // ERROR_BUSY
        return false;
    }
    if !gl1() && hglrc == HGLRC {
        // The compatibility front's contexts (gl/) share this one handle: once none is live
        // it isn't a context, and the next wglCreateContext is a new one.
        if !crate::gl::delete_context() {
            crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
            return false;
        }
        if crate::gl::active() {
            if crate::gl::live() {
                // (Wine releases a deleted context that's current; with one handle for every
                // compat context we can't tell whether the current one was deleted.)
                crate::faked::faked!(
                    "gl",
                    "wglDeleteContext of a compat context while another is live: the current one stays current"
                );
            } else {
                crate::gl::make_current_on(false, ctx.thread_id);
                contexts::DC.set(0);
            }
        }
        return true;
    }
    if !gl1() || hglrc == crate::opengl32_core::HGLRC_CORE {
        return true;
    }
    if contexts::busy(hglrc) {
        crate::kernel32::set_last_error(170); // ERROR_BUSY
        return false;
    }
    if !contexts::delete(hglrc) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if contexts::current() == 0 {
        contexts::DC.set(0);
    }
    true
}

// provenance: wine-informed dlls/opengl32/wgl.c wglMakeCurrent
#[win32_derive::dllexport(nolock)]
pub fn wglMakeCurrent(ctx: &mut Context, hdc: u32, hglrc: u32) -> bool {
    // Wine: wgl.c wglMakeCurrent / wglMakeContextCurrentARB: a context current on another thread
    // is ERROR_BUSY (170); NULL, NULL with none current and a handle that isn't a context are
    // ERROR_INVALID_HANDLE, a DC without a pixel format ERROR_INVALID_PIXEL_FORMAT
    // (win32u/opengl.c); a refused call leaves the current context current
    // (tests/opengl.c:4589-4600), so it's validated before anything is switched.
    if hglrc != 0 && contexts::owner_conflict(hglrc, ctx.thread_id) {
        crate::kernel32::set_last_error(170); // ERROR_BUSY
        return false;
    }
    if gl1() && hglrc != crate::opengl32_core::HGLRC_CORE {
        if hglrc == 0 {
            let was_current = crate::opengl32_core::active() || contexts::current() != 0;
            if !was_current && hdc == 0 {
                crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
                return false;
            }
        } else {
            if !dc_usable(hdc) || !contexts::is_context(hglrc) {
                crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
                return false;
            }
            if contexts::busy(hglrc) {
                crate::kernel32::set_last_error(170); // ERROR_BUSY
                return false;
            }
            if pixelformat::get(hdc) == 0 {
                crate::kernel32::set_last_error(2000); // ERROR_INVALID_PIXEL_FORMAT
                return false;
            }
        }
    } else if hglrc == HGLRC && !crate::gl::live() {
        // The compat handle once every compat context is deleted.
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if gl1() {
        if hglrc == 0 || hglrc == crate::opengl32_core::HGLRC_CORE {
            // Save GL 1.x before a core context installs its bindings on this renderer.
            contexts::release();
        } else {
            if !ensure_front() {
                return false;
            }
            if !contexts::make_current_on(hglrc, ctx.thread_id) {
                crate::kernel32::set_last_error(170); // ERROR_BUSY
                return false;
            }
            front::reclaim_from_core();
            // GL 1.1 spec 2.10.1 / 4.1.2 (Wine: dlls/win32u/opengl.c): on a context's first
            // wglMakeCurrent to a window DC, initial viewport and scissor match the window's
            // client rectangle (Wine tests/opengl.c:4327, 4503).
            if let Some(hwnd) = pixelformat::dc_window(hdc)
                && hwnd != 0
            {
                let r = crate::user32::client_rect_of(crate::user32::HWND::from_raw(hwnd));
                let w = r.right.saturating_sub(r.left).max(0);
                let h = r.bottom.saturating_sub(r.top).max(0);
                front::init_viewport_scissor(w, h);
            }
        }
    }
    // Takes the shared GLES context from the GL 1.x front (front::lend_to_core) if it had it.
    crate::opengl32_core::make_current(hglrc);
    // The compatibility front's one handle; GL 1.x front handles count from the same number.
    crate::gl::make_current_on(!gl1() && hglrc == HGLRC, ctx.thread_id);
    contexts::DC.set(if hglrc == 0 { 0 } else { hdc });
    true
}

/// The first GL 1.x context selects this front process-wide, including on a thread
/// making an existing context current for the first time.
fn gl1() -> bool {
    GL.with_borrow(|g| g.is_some()) || contexts::any()
}

/// Whether a DC can take a context: one of gdi32's DCs whose window (if any) still exists
/// (Wine: win32u's wglMakeContextCurrentARB and create_context fail otherwise,
/// ERROR_INVALID_HANDLE).
// provenance: wine-informed dlls/win32u/opengl.c create_context
fn dc_usable(hdc: u32) -> bool {
    pixelformat::dc_window(hdc).is_some()
}

// provenance: wine-informed dlls/opengl32/wgl.c wglGetCurrentContext
#[win32_derive::dllexport(nolock)]
pub fn wglGetCurrentContext(_ctx: &mut Context) -> u32 {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::HGLRC_CORE;
    }
    if !gl1() {
        return HGLRC;
    }
    // Wine: wgl.c wglGetCurrentContext, the thread's current context or NULL.
    contexts::current()
}

// Wine: dlls/opengl32/wgl.c wglGetCurrentDC (the calling thread’s DC or zero)
#[win32_derive::dllexport(nolock)]
pub fn wglGetCurrentDC(_ctx: &mut Context) -> u32 {
    contexts::DC.get()
}

/// Whether `h` is one of the context handles wglCreateContext (HGLRC) or
/// wglCreateContextAttribsARB (opengl32_core's) hands out.
fn is_context(h: u32) -> bool {
    h == crate::opengl32_core::HGLRC_CORE
        || if !gl1() {
            h == HGLRC
        } else {
            contexts::is_context(h)
        }
}

/// The destination context takes the source's share group (display lists and textures;
/// contexts.rs). Wine: dlls/opengl32/wgl.c wglShareLists (FALSE, ERROR_INVALID_HANDLE for a
/// handle that isn't a context, FALSE for a destination whose objects were modified).
// provenance: wine-informed dlls/opengl32/wgl.c wglShareLists
#[win32_derive::dllexport(nolock)]
pub fn wglShareLists(_ctx: &mut Context, a: u32, b: u32) -> bool {
    if !is_context(a) || !is_context(b) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if !gl1() || a == crate::opengl32_core::HGLRC_CORE || b == crate::opengl32_core::HGLRC_CORE {
        crate::faked::faked!(
            "opengl32",
            "one GL context on the compatibility/core fronts: wglShareLists shares nothing"
        );
        return true;
    }
    // Wine: wgl.c wglShareLists (the destination takes the source's lists unless its own
    // were modified).
    contexts::share(a, b)
}

/// wglCopyContext: with one context, source and destination are the same state, so there is
/// nothing to copy. Wine: dlls/opengl32/wgl.c wglCopyContext (FALSE, ERROR_INVALID_HANDLE for
/// a handle that isn't a context; otherwise the mask's attribute groups are copied).
// provenance: wine-informed dlls/opengl32/wgl.c wglCopyContext
#[win32_derive::dllexport(nolock)]
pub fn wglCopyContext(_ctx: &mut Context, src: u32, dst: u32, mask: u32) -> bool {
    // Wine: wgl.c wglCopyContext: the current context as the destination is
    // ERROR_INVALID_HANDLE; a handle that isn't a context fails.
    if dst != 0 && dst == wglGetCurrentContext(_ctx) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if !gl1() {
        if !is_context(src) || !is_context(dst) {
            crate::kernel32::set_last_error(6);
            return false;
        }
        if mask != 0 {
            crate::faked::faked!(
                "opengl32",
                "one GL context on the compatibility/core fronts: wglCopyContext copies nothing"
            );
        }
        return true;
    }
    if !ensure_front() || !contexts::copy(src, dst, mask) {
        crate::kernel32::set_last_error(6);
        return false;
    }
    true
}

/// Layer planes (overlay/underlay) as Wine has them: layer 0 is the main plane, so its context
/// is wglCreateContext's; any other layer has no handler (NULL, logged as Wine's FIXME is).
/// Wine: dlls/opengl32/wgl.c wglCreateLayerContext.
#[win32_derive::dllexport(nolock)]
pub fn wglCreateLayerContext(ctx: &mut Context, hdc: u32, layer: i32) -> u32 {
    if layer == 0 {
        return wglCreateContext(ctx, hdc);
    }
    log::warn!("wglCreateLayerContext: no handler for layer {layer} (as Wine)");
    0
}

/// No layer planes: FALSE, as Wine. Wine: dlls/opengl32/wgl.c wglDescribeLayerPlane.
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
pub fn wglRealizeLayerPalette(_ctx: &mut Context, hdc: u32, layer: i32, realize: bool) -> bool {
    log::warn!(
        "wglRealizeLayerPalette({hdc:#x}, {layer}, {realize}): no layer palettes (FALSE, as Wine)"
    );
    false
}

/// No layer palettes: 0 entries set, as Wine. Wine: dlls/opengl32/wgl.c wglSetLayerPaletteEntries.
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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
/// through GLU tessellation); winapi lacks drawn glBitmap and GLU tessellation, so it refuses:
/// FALSE, the failure Wine returns, and a faked-registry entry because it does less.
/// Wine: dlls/opengl32/wgl.c wglUseFontBitmaps_common, wglUseFontOutlines_common.
#[win32_derive::dllexport(nolock)]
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
        "wglUseFontBitmapsA refused (FALSE): no GetGlyphOutline or glBitmap drawing"
    );
    false
}

/// See wglUseFontBitmapsA. Wine: dlls/opengl32/wgl.c wglUseFontOutlinesA.
#[win32_derive::dllexport(nolock)]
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
        "wglUseFontOutlinesA refused (FALSE): no GetGlyphOutline or GLU tessellation"
    );
    false
}

/// An undocumented export; Wine's returns 0 and does nothing. Wine: dlls/opengl32/wgl.c glDebugEntry.
#[win32_derive::dllexport(nolock)]
pub fn glDebugEntry(_ctx: &mut Context, _unknown1: i32, _unknown2: i32) -> i32 {
    0
}

/// Extension entry points: the core profile's (opengl32_core, when the program's layout has
/// them); OpenGlDrv's GL 1.x path advertises no extensions.
// provenance: wine-informed dlls/opengl32/wgl.c wglGetProcAddress
#[win32_derive::dllexport(nolock)]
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
    // Wine: wgl.c wglGetProcAddress returns an entry point only when the current context
    // supports it (its GL version and extension strings): the GL 1.x front's contexts are GL
    // 1.1 with no GL extensions, so GL functions are NULL (1.1's own are opengl32 exports, never
    // returned here); its WGL extensions (opengl32_core's WGL_EXTENSIONS, how a program reaches
    // wglCreateContextAttribsARB) are given. A core context gets its GL 4.6 entry points.
    // Wine: wgl.c wglGetProcAddress: NULL with no context current, and NULL on a memory DC
    // (Windows' generic bitmap renderer has no WGL extensions; tests/opengl.c:2679, 2681).
    if !crate::opengl32_core::active() && contexts::current() == 0 {
        log::trace!("wglGetProcAddress({name}): no context current");
        return 0;
    }
    let cur_dc = contexts::DC.get();
    if !crate::opengl32_core::active() && pixelformat::dc_window(cur_dc) == Some(0) {
        log::trace!("wglGetProcAddress({name}): memory DC has no extensions");
        return 0;
    }
    if !crate::opengl32_core::active() && !name.starts_with("wgl") {
        log::trace!("wglGetProcAddress({name}): not in a GL 1.1 context");
        return 0;
    }
    let addr = crate::opengl32_core::get_proc_address(&name);
    if addr == 0 {
        log::trace!("wglGetProcAddress({name}): not provided");
    }
    addr
}

#[win32_derive::dllexport(nolock)]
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
    // The checks of 3.8.1 (Mesa: main/teximage.c texture_error_check): a target other than
    // GL_TEXTURE_1D or GL_PROXY_TEXTURE_1D is GL_INVALID_ENUM; a negative level, a border
    // other than 0 or 1, a width that isn't 2^n + 2 * border GL_INVALID_VALUE.
    let (target, level, width, border) = (a0, a1, a3, a4);
    if target != 0x0de0 && target != 0x8063 {
        return list::error(list::GL_INVALID_ENUM);
    }
    // (The border is checked before it's doubled.)
    let inner = width.wrapping_sub(border.wrapping_mul(2));
    if level < 0 || !(0..=1).contains(&border) || inner < 0 || (inner as u32).count_ones() > 1 {
        return list::error(list::GL_INVALID_VALUE);
    }
    // No 1D textures on either front end: registered, never silent.
    crate::faked::faked!("opengl32", "glTexImage1D: no 1D textures, nothing uploaded");
}

/// GL_TEXTURE_BORDER_COLOR copied by value at call/compile time (GL 1.1 spec 5.4).
fn tex_border_cmd(target: u32, color: [f32; 4]) {
    if list::save(move |_| tex_border_cmd(target, color)) || !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::tex_parameter_border(target, color);
        return;
    }
    crate::faked::faked!(
        "opengl32",
        "glTexParameteriv/fv GL_TEXTURE_BORDER_COLOR ignored on the GL 1.x front"
    );
}

// Mesa: main/texparam.c _mesa_TexParameteriv
#[win32_derive::dllexport(nolock)]
pub fn glTexParameteriv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    // GL_TEXTURE_BORDER_COLOR has four values; copy them at compile/call time (GL 1.1 spec 5.4).
    // Signed ints map [-2^31, 2^31 - 1] to [-1, 1] (GL 1.1 table 2.6).
    if a1 == 0x1004 {
        let color: [f32; 4] = std::array::from_fn(|i| {
            ctx.memory
                .read::<i32>(a2.wrapping_add((i as u32).wrapping_mul(4))) as f32
                / i32::MAX as f32
        });
        tex_border_cmd(a0, color);
        return;
    }
    let v = ctx.memory.read::<i32>(a2);
    glTexParameteri(ctx, a0, a1, v);
}

// Mesa: main/texparam.c _mesa_TexParameterfv
#[win32_derive::dllexport(nolock)]
pub fn glTexParameterfv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    // Copy parameter values at compile/call time (GL 1.1 spec 5.4; Mesa main/dlist.c).
    if a1 == 0x1004 {
        let color: [f32; 4] = std::array::from_fn(|i| {
            ctx.memory
                .read::<f32>(a2.wrapping_add((i as u32).wrapping_mul(4)))
        });
        tex_border_cmd(a0, color);
        return;
    }
    let v = ctx.memory.read::<f32>(a2);
    glTexParameterf(ctx, a0, a1, v);
}

// Mesa: main/stencil.c _mesa_ClearStencil
#[win32_derive::dllexport(nolock)]
pub fn glClearStencil(_ctx: &mut Context, a0: i32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::clear_stencil(a0);
    }
    if list::save(move |c| glClearStencil(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glClearStencil(_ctx, a0 as _);
        return;
    }
    front::clear_stencil(a0);
}

// Mesa: mesa/main/matrix.c _mesa_LoadMatrixd
#[win32_derive::dllexport(nolock)]
pub fn glLoadMatrixd(ctx: &mut Context, a0: u32) {
    let v: [f32; 16] = std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(a0.wrapping_add((i as u32).wrapping_mul(8))) as f32
    });
    front::matrix_cmd(v, true);
}

// Mesa: mesa/main/matrix.c _mesa_MultMatrixd
#[win32_derive::dllexport(nolock)]
pub fn glMultMatrixd(ctx: &mut Context, a0: u32) {
    let v: [f32; 16] = std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(a0.wrapping_add((i as u32).wrapping_mul(8))) as f32
    });
    front::matrix_cmd(v, false);
}

// Mesa: mesa/main/matrix.c _mesa_Translated
#[win32_derive::dllexport(nolock)]
pub fn glTranslated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    front::matrix_cmd(front::translation(a0 as f32, a1 as f32, a2 as f32), false);
}

// Mesa: mesa/main/matrix.c _mesa_Scalef
#[win32_derive::dllexport(nolock)]
pub fn glScalef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32) {
    front::matrix_cmd(front::scaling(a0, a1, a2), false);
}

// Mesa: mesa/main/matrix.c _mesa_Scaled
#[win32_derive::dllexport(nolock)]
pub fn glScaled(_ctx: &mut Context, a0: f64, a1: f64, a2: f64) {
    front::matrix_cmd(front::scaling(a0 as f32, a1 as f32, a2 as f32), false);
}

// Mesa: mesa/main/matrix.c _mesa_Rotatef
#[win32_derive::dllexport(nolock)]
pub fn glRotatef(_ctx: &mut Context, a0: f32, a1: f32, a2: f32, a3: f32) {
    let m = front::rotation(a0 as f64, a1 as f64, a2 as f64, a3 as f64);
    front::matrix_cmd(m.unwrap_or(front::IDENTITY), false);
}

// Mesa: mesa/main/matrix.c _mesa_Rotated
#[win32_derive::dllexport(nolock)]
pub fn glRotated(_ctx: &mut Context, a0: f64, a1: f64, a2: f64, a3: f64) {
    let m = front::rotation(a0, a1, a2, a3);
    front::matrix_cmd(m.unwrap_or(front::IDENTITY), false);
}

// Mesa: main/blend.c _mesa_ColorMask
#[win32_derive::dllexport(nolock)]
pub fn glColorMask(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::color_mask([a0 != 0, a1 != 0, a2 != 0, a3 != 0]);
    }
    if list::save(move |c| glColorMask(c, a0, a1, a2, a3)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glColorMask(_ctx, a0 as _, a1 as _, a2 as _, a3 as _);
        return;
    }
    front::color_mask([a0 != 0, a1 != 0, a2 != 0, a3 != 0]);
}

// Mesa: mesa/main/light.c _mesa_ShadeModel
#[win32_derive::dllexport(nolock)]
pub fn glShadeModel(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glShadeModel(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glShadeModel(_ctx, a0 as _);
        return;
    }
    front::shade_model(a0);
}

// Mesa: main/polygon.c _mesa_FrontFace
#[win32_derive::dllexport(nolock)]
pub fn glFrontFace(_ctx: &mut Context, a0: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::front_face(a0);
    }
    if list::save(move |c| glFrontFace(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glFrontFace(_ctx, a0 as _);
        return;
    }
    front::front_face(a0);
}

// Mesa: main/hint.c _mesa_Hint (stores the mode; drawing ignores it)
#[win32_derive::dllexport(nolock)]
pub fn glHint(_ctx: &mut Context, a0: u32, a1: u32) {
    if list::save(move |c| glHint(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glHint(_ctx, a0 as _, a1 as _);
        return;
    }
    // GL 1.x front: hints don't change drawing (GL 1.5 5.6 lets an implementation ignore
    // them); the mode is kept for glGet.
    front::hint(a0, a1);
}

// Mesa: mesa/main/pixelstore.c _mesa_PixelStorei
#[win32_derive::dllexport(nolock)]
pub fn glPixelStorei(_ctx: &mut Context, pname: u32, value: i32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::pixel_store(pname, value);
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPixelStorei(_ctx, pname as _, value as _);
        return;
    }
    front::pixel_store(pname, value);
}

#[win32_derive::dllexport(nolock)]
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

// Mesa: mesa/main/readpix.c _mesa_ReadPixels
#[win32_derive::dllexport(nolock)]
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
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::read_pixels(
            ctx, x, y, width, height, format, ty, pixels,
        );
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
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
    front::read_pixels(ctx, x, y, width, height, format, ty, pixels);
}

// Mesa: main/context.c _mesa_Flush
#[win32_derive::dllexport(nolock)]
pub fn glFlush(_ctx: &mut Context) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glFlush(_ctx);
        return;
    }
    // GL 1.x front: nothing to do; draws reach GLES when made (Mesa: main/context.c _mesa_Flush only flushes the driver).
}

// Mesa: main/context.c _mesa_Finish
#[win32_derive::dllexport(nolock)]
pub fn glFinish(_ctx: &mut Context) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glFinish(_ctx);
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
    if crate::gl::active() {
        crate::gl::exports::fog_values(pname, &v);
        return;
    }
    front::fog(pname, &v);
}

/// Fog on both the GL 1.x front (`front::fog`) and the compatibility front (`gl::exports::fog_values`).
/// Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport(nolock)]
pub fn glFogf(_ctx: &mut Context, a0: u32, a1: f32) {
    fog_cmd(a0, vec![a1]);
}

/// Fog on both fronts. Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport(nolock)]
pub fn glFogi(_ctx: &mut Context, a0: u32, a1: i32) {
    fog_cmd(a0, vec![a1 as f32]);
}

/// Fog on both fronts. Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport(nolock)]
pub fn glFogfv(ctx: &mut Context, a0: u32, a1: u32) {
    let n: u32 = if a0 == 0x0b66 { 4 } else { 1 };
    let v: Vec<f32> = (0..n)
        .map(|i| ctx.memory.read::<f32>(a1.wrapping_add(i.wrapping_mul(4))))
        .collect();
    fog_cmd(a0, v);
}

/// Fog on both fronts. Mesa: main/fog.c _mesa_Fogfv.
#[win32_derive::dllexport(nolock)]
pub fn glFogiv(ctx: &mut Context, a0: u32, a1: u32) {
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
#[win32_derive::dllexport(nolock)]
pub fn glLineWidth(_ctx: &mut Context, a0: f32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::line_width(a0);
    }
    if list::save(move |c| glLineWidth(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glLineWidth(_ctx, a0 as _);
        return;
    }
    front::line_width(a0);
}

// Mesa: main/points.c _mesa_PointSize
#[win32_derive::dllexport(nolock)]
pub fn glPointSize(_ctx: &mut Context, a0: f32) {
    if list::save(move |c| glPointSize(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPointSize(_ctx, a0 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!("opengl32", "glPointSize ignored on the GL 1.x front");
}

// Mesa: main/polygon.c _mesa_PolygonMode
#[win32_derive::dllexport(nolock)]
pub fn glPolygonMode(_ctx: &mut Context, a0: u32, a1: u32) {
    if list::save(move |c| glPolygonMode(c, a0, a1)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPolygonMode(_ctx, a0 as _, a1 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glPolygonMode ignored on the GL 1.x front: lines and points draw filled"
    );
}

// Mesa: main/varray.c _mesa_NormalPointer
#[win32_derive::dllexport(nolock)]
pub fn glNormalPointer(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glNormalPointer(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!("opengl32", "glNormalPointer ignored on the GL 1.x front");
}

// Mesa: main/attrib.c _mesa_PushAttrib
#[win32_derive::dllexport(nolock)]
pub fn glPushAttrib(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glPushAttrib(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPushAttrib(_ctx, a0);
        return;
    }
    front::push_attrib(a0);
}

// Mesa: main/attrib.c _mesa_PopAttrib
#[win32_derive::dllexport(nolock)]
pub fn glPopAttrib(_ctx: &mut Context) {
    if list::save(move |c| glPopAttrib(c)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPopAttrib(_ctx);
        return;
    }
    front::pop_attrib();
}

/// Mesa: main/attrib.c _mesa_PushClientAttrib (never compiled into display lists).
#[win32_derive::dllexport(nolock)]
pub fn glPushClientAttrib(_ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPushClientAttrib(_ctx, a0);
        return;
    }
    front::push_client_attrib(a0);
}

/// Mesa: main/attrib.c _mesa_PopClientAttrib (never compiled into display lists).
#[win32_derive::dllexport(nolock)]
pub fn glPopClientAttrib(_ctx: &mut Context) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPopClientAttrib(_ctx);
        return;
    }
    front::pop_client_attrib();
}

// Mesa: main/stencil.c _mesa_StencilFunc (both faces)
#[win32_derive::dllexport(nolock)]
pub fn glStencilFunc(_ctx: &mut Context, a0: u32, a1: i32, a2: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_func(a0, a1, a2);
    }
    if list::save(move |c| glStencilFunc(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glStencilFunc(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    front::stencil_func(a0, a1, a2);
}

// Mesa: main/stencil.c _mesa_StencilOp (both faces)
#[win32_derive::dllexport(nolock)]
pub fn glStencilOp(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_op(a0, a1, a2);
    }
    if list::save(move |c| glStencilOp(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glStencilOp(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    front::stencil_op(a0, a1, a2);
}

// Mesa: main/stencil.c _mesa_StencilMask (both faces)
#[win32_derive::dllexport(nolock)]
pub fn glStencilMask(_ctx: &mut Context, a0: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::stencil_mask(a0);
    }
    if list::save(move |c| glStencilMask(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glStencilMask(_ctx, a0 as _);
        return;
    }
    front::stencil_mask(a0);
}

// Mesa: main/texparam.c _mesa_GetTexParameteriv
#[win32_derive::dllexport(nolock)]
pub fn glGetTexParameteriv(ctx: &mut Context, a0: u32, a1: u32, a2: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glGetTexParameteriv(ctx, a0, a1, a2);
        return;
    }
    // GL 1.x front: validate GL 1.1 target/pname (GL 1.1 spec 6.1.3).
    if !matches!(a0, 0x0DE0 | 0x0DE1) {
        return list::error(list::GL_INVALID_ENUM);
    }
    if !matches!(a1, 0x1004 | 0x2800..=0x2803 | 0x8066 | 0x8067) {
        return list::error(list::GL_INVALID_ENUM);
    }
    // Known gap: no GL 1.x implementation yet; registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "glGetTexParameteriv on GL 1.x front: nothing written, the caller reads its own buffer"
    );
}

// Mesa: main/buffers.c _mesa_ReadBuffer (front.rs read_buffer)
#[win32_derive::dllexport(nolock)]
pub fn glReadBuffer(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glReadBuffer(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glReadBuffer(_ctx, a0 as _);
        return;
    }
    front::read_buffer(a0);
}

// Mesa: main/buffers.c _mesa_DrawBuffer (front.rs draw_buffer)
#[win32_derive::dllexport(nolock)]
pub fn glDrawBuffer(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glDrawBuffer(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDrawBuffer(_ctx, a0 as _);
        return;
    }
    front::draw_buffer(a0);
}

// Mesa: main/varray.c _mesa_LockArraysEXT
#[win32_derive::dllexport(nolock)]
pub fn glLockArraysEXT(_ctx: &mut Context, a0: i32, a1: i32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glLockArraysEXT(_ctx, a0 as _, a1 as _);
        return;
    }
    // GL 1.x front: nothing to do; locking is a hint, arrays are read at draw time (Mesa: main/varray.c _mesa_LockArraysEXT only records the range).
}

// Mesa: main/varray.c _mesa_UnlockArraysEXT
#[win32_derive::dllexport(nolock)]
pub fn glUnlockArraysEXT(_ctx: &mut Context) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glUnlockArraysEXT(_ctx);
        return;
    }
    // GL 1.x front: nothing to do; locking is a hint (Mesa: main/varray.c _mesa_UnlockArraysEXT).
}

// Mesa: main/texstate.c _mesa_ActiveTexture
#[win32_derive::dllexport(nolock)]
pub fn glActiveTextureARB(_ctx: &mut Context, a0: u32) {
    if list::save(move |c| glActiveTextureARB(c, a0)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glActiveTextureARB(_ctx, a0 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

// Mesa: main/texstate.c _mesa_ClientActiveTexture
#[win32_derive::dllexport(nolock)]
pub fn glClientActiveTextureARB(_ctx: &mut Context, a0: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glClientActiveTextureARB(_ctx, a0 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

// Mesa: main/vtxfmt.c MultiTexCoord2fARB
#[win32_derive::dllexport(nolock)]
pub fn glMultiTexCoord2fARB(_ctx: &mut Context, a0: u32, a1: f32, a2: f32) {
    if list::save(move |c| glMultiTexCoord2fARB(c, a0, a1, a2)) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glMultiTexCoord2fARB(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "multitexture (glActiveTextureARB, glClientActiveTextureARB, glMultiTexCoord2f[v]ARB) ignored on the GL 1.x front: unit 0 only"
    );
}

// Mesa: main/vtxfmt.c MultiTexCoord2fvARB
#[win32_derive::dllexport(nolock)]
pub fn glMultiTexCoord2fvARB(ctx: &mut Context, a0: u32, a1: u32) {
    let s = ctx.memory.read::<f32>(a1);
    let t = ctx.memory.read::<f32>(a1.wrapping_add(4));
    glMultiTexCoord2fARB(ctx, a0, s, t);
}

#[win32_derive::dllexport(nolock)]
pub fn glColorTableEXT(_ctx: &mut Context, a0: u32, a1: u32, a2: i32, a3: u32, a4: u32, a5: u32) {
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "paletted textures (glColorTableEXT): the palette is ignored"
    );
}

// Mesa: main/texobj.c _mesa_PrioritizeTextures
#[win32_derive::dllexport(nolock)]
pub fn glPrioritizeTextures(_ctx: &mut Context, a0: i32, a1: u32, a2: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glPrioritizeTextures(c, a0, a1, a2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPrioritizeTextures(_ctx, a0 as _, a1 as _, a2 as _);
        return;
    }
    // A negative n is GL_INVALID_VALUE (Mesa: main/texobj.c _mesa_PrioritizeTextures).
    if a0 < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    // GL 1.x front: nothing to do; priorities are a hint (Mesa: main/texobj.c _mesa_PrioritizeTextures only stores them).
}

#[win32_derive::dllexport(nolock)]
pub fn glBitmap(_ctx: &mut Context, a0: i32, a1: i32, a2: f32, a3: f32, a4: f32, a5: f32, a6: u32) {
    // Compiled with its pointer: the GL 1.x front doesn't read the values (a registered gap).
    if list::save(move |c| glBitmap(c, a0, a1, a2, a3, a4, a5, a6)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    // Known gap: the bitmap is neither drawn nor advances the raster position (GL 1.1 spec
    // 3.7 "Bitmaps"). Registered, never silent.
    let _ = (a0, a1, a2, a3, a4, a5, a6);
    crate::faked::faked!(
        "opengl32",
        "glBitmap: nothing is drawn and the raster position doesn't move (GL 1.1 spec 3.7)"
    );
}

/// glDrawPixels (GL 1.1 spec 3.6.4) on the GL 1.x front: the program's rectangle unpacked
/// (unpack.rs) and drawn at the raster position (front::draw_pixels). Errors in Mesa's order
/// (main/drawpix.c _mesa_DrawPixels): a negative size GL_INVALID_VALUE, then the format/type
/// check (unpack::check). A list copies the pixels when compiled (GL 1.1 spec 5.4) and checks
/// them when run, as Mesa's save_DrawPixels does (main/dlist.c).
// Mesa: mesa/main/drawpix.c _mesa_DrawPixels
#[win32_derive::dllexport(nolock)]
pub fn glDrawPixels(ctx: &mut Context, width: i32, height: i32, format: u32, ty: u32, pixels: u32) {
    if crate::opengl32_core::active() {
        if list::save(move |c| glDrawPixels(c, width, height, format, ty, pixels))
            || !list::outside_begin_end()
        {
            return;
        }
        crate::faked::faked!(
            "opengl32",
            "glDrawPixels on the core front: nothing is drawn (GL 1.1 spec 3.6.4)"
        );
        return;
    }
    let image = draw_pixels_image(ctx, width, height, format, ty, pixels);
    if list::compiling() {
        let image: Option<std::sync::Arc<[u8]>> = image.map(|b| b.into());
        let saved = image.clone();
        if list::save(move |_| draw_pixels_run(width, height, format, ty, saved.as_deref())) {
            return;
        }
        return draw_pixels_run(width, height, format, ty, image.as_deref());
    }
    draw_pixels_run(width, height, format, ty, image.as_deref());
}

/// The current front's glPixelStorei unpack state: the alignment and the rest.
pub(crate) fn unpack_state() -> (u32, unpack::Store) {
    if crate::opengl32_core::active() {
        crate::opengl32_core::shared::unpack_store()
    } else if crate::gl::active() {
        crate::gl::exports::unpack_store()
    } else {
        front::unpack_store()
    }
}

/// GL_MAX_TEXTURE_SIZE of the current front.
pub(crate) fn max_texture_size() -> u32 {
    if crate::opengl32_core::active() {
        crate::opengl32_core::shared::get_integers(GL_MAX_TEXTURE_SIZE)
            .and_then(|v| u32::try_from(*v.first()?).ok())
            .unwrap_or(front::MAX_TEXTURE_SIZE as u32)
    } else if crate::gl::active() {
        4096
    } else {
        front::MAX_TEXTURE_SIZE as u32
    }
}

/// glDrawPixels' rectangle as RGBA8, read with the current unpack state; None when there is
/// nothing to draw (an error, a format the front doesn't draw, or memory past the end).
fn draw_pixels_image(
    ctx: &Context,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) -> Option<Vec<u8>> {
    if width <= 0 || height <= 0 || unpack::check(format, ty).is_some() {
        return None;
    }
    if !unpack::supported(format, ty) {
        return None;
    }
    // A NULL pointer with no unpack buffer (the front has none) draws nothing, without an
    // error (Mesa: main/drawpix.c _mesa_DrawPixels).
    if pixels == 0 {
        return None;
    }
    let max_tex = if crate::gl::active() {
        4096
    } else {
        front::MAX_TEXTURE_SIZE
    };
    if width > max_tex || height > max_tex {
        // Known gap: the rectangle is drawn as one texture, at most GL_MAX_TEXTURE_SIZE
        // on a side; Mesa draws any size in tiles (st_cb_drawpixels.c).
        crate::faked::faked!(
            "opengl32",
            "glDrawPixels wider or taller than GL_MAX_TEXTURE_SIZE: nothing is drawn"
        );
        return None;
    }
    let (align, store) = if crate::gl::active() {
        crate::gl::exports::unpack_store()
    } else {
        front::unpack_store()
    };
    let (w, h) = (width as u32, height as u32);
    let Some((_, _, total)) = unpack::layout(w, h, format, ty, align, &store) else {
        list::error(list::GL_INVALID_VALUE);
        return None;
    };
    let Some(data) = crate::guest::bytes(&ctx.memory, pixels, total) else {
        crate::guest::bad_pointer("glDrawPixels", pixels);
        return None;
    };
    unpack::unpack(data, w, h, format, ty, align, &store)
}

/// glDrawPixels run (now or from a list): the errors, then the drawing.
fn draw_pixels_run(width: i32, height: i32, format: u32, ty: u32, image: Option<&[u8]>) {
    if !list::outside_begin_end() {
        return;
    }
    if width < 0 || height < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    if let Some(e) = unpack::check(format, ty) {
        return list::error(e);
    }
    if !unpack::supported(format, ty) {
        // Known gap: colour index, stencil and depth rectangles (registered, never silent).
        crate::faked::faked!(
            "opengl32",
            "glDrawPixels of GL_COLOR_INDEX, GL_STENCIL_INDEX or GL_DEPTH_COMPONENT: nothing is drawn"
        );
        return;
    }
    if let Some(rgba) = image {
        if crate::gl::active() {
            crate::gl::exports::draw_pixels(width, height, rgba);
        } else {
            front::draw_pixels(width, height, rgba);
        }
    }
}

#[win32_derive::dllexport(nolock)]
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

#[cfg(all(test, not(target_family = "wasm")))]
mod gil_context_tests;

#[cfg(all(test, not(target_family = "wasm")))]
mod gil_present_tests;

#[cfg(test)]
mod nolock_gl_tests;
#[cfg(test)]
mod tests_compat_dlist;
