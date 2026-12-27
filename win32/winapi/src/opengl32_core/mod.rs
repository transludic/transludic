//! OpenGL 4.6 core profile, on the same GLES 3.0 / WebGL2 backend as opengl32's GL 1.x front.
//!
//! A pseudo-DLL: these entry points are found only through wglGetProcAddress (as on Windows,
//! where opengl32.dll exports GL 1.1 and the driver the rest). A program layout opts in with the
//! line `dynamic opengl32_core`, so the builtin numbering of programs that don't (Deus Ex, Unreal
//! Tournament) is unchanged. GL 1.1 names a core-profile program also calls (glClear,
//! glDrawElements, glGetIntegerv...) stay opengl32's exports, which hand over to this front while
//! a core-profile context is current (`active`).
//!
//! The state and its mapping onto GLES are in state.rs; shader translation in glsl.rs.

#![allow(non_snake_case, unused_variables)]

mod glsl;
mod state;
mod texels;

use crate::Context;
use crate::opengl32::render::Renderer;
#[cfg(not(target_family = "wasm"))]
use glow::HasContext;
use state::*;
use std::cell::{Cell, RefCell};

/// Every name wglGetProcAddress returns (and the WGL extensions).
pub const EXPORTS: &[&str] = &[
    "wglChoosePixelFormatARB",
    "wglCreateContextAttribsARB",
    "wglGetExtensionsStringARB",
    "wglGetExtensionsStringEXT",
    "wglGetPixelFormatAttribivARB",
    "wglGetSwapIntervalEXT",
    "wglSwapIntervalEXT",
    "glActiveTexture",
    "glAttachShader",
    "glBindAttribLocation",
    "glBindBuffer",
    "glBindBufferBase",
    "glBindBufferRange",
    "glBindFragDataLocation",
    "glBindFramebuffer",
    "glBindRenderbuffer",
    "glBindSampler",
    "glBindTextureUnit",
    "glBindVertexArray",
    "glBindVertexBuffer",
    "glBlendColor",
    "glBlendEquation",
    "glBlendEquationSeparate",
    "glBlendFuncSeparate",
    "glBlitFramebuffer",
    "glBlitNamedFramebuffer",
    "glBufferData",
    "glBufferStorage",
    "glBufferSubData",
    "glCheckFramebufferStatus",
    "glCheckNamedFramebufferStatus",
    "glClearBufferfi",
    "glClearBufferfv",
    "glClearBufferiv",
    "glClearBufferuiv",
    "glClearDepthf",
    "glClearNamedFramebufferfi",
    "glClearNamedFramebufferfv",
    "glClearNamedFramebufferiv",
    "glClearNamedFramebufferuiv",
    "glCompileShader",
    "glCopyBufferSubData",
    "glCopyNamedBufferSubData",
    "glCreateBuffers",
    "glCreateFramebuffers",
    "glCreateProgram",
    "glCreateRenderbuffers",
    "glCreateSamplers",
    "glCreateShader",
    "glCreateTextures",
    "glCreateVertexArrays",
    "glDebugMessageCallback",
    "glDebugMessageControl",
    "glDebugMessageInsert",
    "glDeleteBuffers",
    "glDeleteFramebuffers",
    "glDeleteProgram",
    "glDeleteRenderbuffers",
    "glDeleteSamplers",
    "glDeleteShader",
    "glDeleteVertexArrays",
    "glDetachShader",
    "glDisableVertexArrayAttrib",
    "glDisableVertexAttribArray",
    "glDrawArraysInstanced",
    "glDrawBuffers",
    "glDrawElementsInstanced",
    "glDrawRangeElements",
    "glEnableVertexArrayAttrib",
    "glEnableVertexAttribArray",
    "glFlushMappedBufferRange",
    "glFlushMappedNamedBufferRange",
    "glFramebufferRenderbuffer",
    "glFramebufferTexture2D",
    "glGenBuffers",
    "glGenFramebuffers",
    "glGenRenderbuffers",
    "glGenSamplers",
    "glGenVertexArrays",
    "glGenerateMipmap",
    "glGenerateTextureMipmap",
    "glGetActiveUniformBlockiv",
    "glGetAttribLocation",
    "glGetBufferPointerv",
    "glGetDebugMessageLog",
    "glGetProgramInfoLog",
    "glGetProgramiv",
    "glGetShaderInfoLog",
    "glGetShaderiv",
    "glGetStringi",
    "glGetUniformBlockIndex",
    "glGetUniformLocation",
    "glIsBuffer",
    "glIsProgram",
    "glIsShader",
    "glIsVertexArray",
    "glLinkProgram",
    "glMapBuffer",
    "glMapBufferRange",
    "glMapNamedBuffer",
    "glMapNamedBufferRange",
    "glNamedBufferData",
    "glNamedBufferStorage",
    "glNamedBufferSubData",
    "glNamedFramebufferDrawBuffers",
    "glNamedFramebufferRenderbuffer",
    "glNamedFramebufferTexture",
    "glNamedRenderbufferStorage",
    "glNamedRenderbufferStorageMultisample",
    "glObjectLabel",
    "glObjectPtrLabel",
    "glPopDebugGroup",
    "glProgramUniform1f",
    "glProgramUniform1fv",
    "glProgramUniform1i",
    "glProgramUniform1iv",
    "glProgramUniform1ui",
    "glProgramUniform1uiv",
    "glProgramUniform2f",
    "glProgramUniform2fv",
    "glProgramUniform2i",
    "glProgramUniform2iv",
    "glProgramUniform2ui",
    "glProgramUniform2uiv",
    "glProgramUniform3f",
    "glProgramUniform3fv",
    "glProgramUniform3i",
    "glProgramUniform3iv",
    "glProgramUniform3ui",
    "glProgramUniform3uiv",
    "glProgramUniform4f",
    "glProgramUniform4fv",
    "glProgramUniform4i",
    "glProgramUniform4iv",
    "glProgramUniform4ui",
    "glProgramUniform4uiv",
    "glProgramUniformMatrix2fv",
    "glProgramUniformMatrix3fv",
    "glProgramUniformMatrix4fv",
    "glPushDebugGroup",
    "glReadBuffer",
    "glRenderbufferStorage",
    "glRenderbufferStorageMultisample",
    "glSamplerParameterf",
    "glSamplerParameteri",
    "glShaderSource",
    "glStencilFuncSeparate",
    "glStencilMaskSeparate",
    "glStencilOpSeparate",
    "glTexStorage2D",
    "glTexStorage3D",
    "glTexSubImage3D",
    "glTextureParameterf",
    "glTextureParameteri",
    "glTextureStorage2D",
    "glTextureStorage3D",
    "glTextureSubImage2D",
    "glTextureSubImage3D",
    "glUniform1f",
    "glUniform1fv",
    "glUniform1i",
    "glUniform1iv",
    "glUniform1ui",
    "glUniform1uiv",
    "glUniform2f",
    "glUniform2fv",
    "glUniform2i",
    "glUniform2iv",
    "glUniform2ui",
    "glUniform2uiv",
    "glUniform3f",
    "glUniform3fv",
    "glUniform3i",
    "glUniform3iv",
    "glUniform3ui",
    "glUniform3uiv",
    "glUniform4f",
    "glUniform4fv",
    "glUniform4i",
    "glUniform4iv",
    "glUniform4ui",
    "glUniform4uiv",
    "glUniformBlockBinding",
    "glUniformMatrix2fv",
    "glUniformMatrix3fv",
    "glUniformMatrix4fv",
    "glUnmapBuffer",
    "glUnmapNamedBuffer",
    "glUseProgram",
    "glValidateProgram",
    "glVertexArrayAttribBinding",
    "glVertexArrayAttribFormat",
    "glVertexArrayAttribIFormat",
    "glVertexArrayBindingDivisor",
    "glVertexArrayElementBuffer",
    "glVertexArrayVertexBuffer",
    "glVertexAttribBinding",
    "glVertexAttribDivisor",
    "glVertexAttribFormat",
    "glVertexAttribIFormat",
    "glVertexAttribIPointer",
    "glVertexAttribPointer",
    "glVertexBindingDivisor",
];

thread_local! {
    static CORE: RefCell<Option<Core>> = const { RefCell::new(None) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// Whether a core-profile context is current: opengl32's shared GL 1.1 entry points hand over.
pub fn active() -> bool {
    ACTIVE.get()
}

/// Whether a texture of the internal format `ifmt` gets its levels here (state::no_format says it
/// when not).
pub(crate) fn has_format(ifmt: u32) -> bool {
    state::es_format(state::sized(ifmt)).is_some()
}

/// Run `f` on the core state and the renderer.
fn with<R: Default>(f: impl FnOnce(&mut Core, &mut Renderer) -> R) -> R {
    crate::opengl32::GL.with_borrow_mut(|g| {
        let Some(g) = g.as_mut() else {
            return R::default();
        };
        CORE.with_borrow_mut(|c| match c.as_mut() {
            Some(c) => f(c, &mut g.r),
            None => R::default(),
        })
    })
}

fn read_u32s(ctx: &Context, ptr: u32, n: i32) -> Vec<u32> {
    if ptr == 0 {
        return Vec::new();
    }
    (0..n.max(0) as u32)
        .map(|i| ctx.memory.read::<u32>(ptr + 4 * i))
        .collect()
}

fn write_u32s(ctx: &mut Context, ptr: u32, v: &[u32]) {
    if ptr == 0 {
        return;
    }
    for (i, &x) in v.iter().enumerate() {
        ctx.memory.write::<u32>(ptr + 4 * i as u32, x);
    }
}

/// glGen*/glCreate*: `n` names from `make`, written to `out`.
fn make_names(
    ctx: &mut Context,
    n: i32,
    out: u32,
    mut make: impl FnMut(&mut Core, &mut Renderer) -> u32,
) {
    let names: Vec<u32> = with(|c, r| (0..n.max(0)).map(|_| make(c, r)).collect());
    write_u32s(ctx, out, &names);
}

/// glDelete*: each of `n` names at `ptr`.
fn delete(ctx: &Context, n: i32, ptr: u32, mut f: impl FnMut(&mut Core, &mut Renderer, u32)) {
    let names = read_u32s(ctx, ptr, n);
    with(|c, r| names.iter().for_each(|&x| f(c, r, x)));
}

/// A string written into a buffer of `size` bytes (with its terminator), and its length.
fn write_str(ctx: &mut Context, s: &str, size: i32, length: u32, out: u32) {
    let n = s.len().min((size.max(1) - 1) as usize);
    // Mesa (Wine's opengl32 forwards to it) copies into the client's buffer, which faults past
    // the guest memory: here nothing is written (guest::bad_pointer).
    if out != 0 && size > 0 {
        let text = s.as_bytes().get(..n).unwrap_or_default();
        if out < crate::guest::NULL_PAGE_END
            || !crate::guest::write_cstr(&mut ctx.memory, out, text)
        {
            crate::guest::bad_pointer("glGet*InfoLog/Source", out);
            return;
        }
    }
    if length != 0 {
        ctx.memory.write::<i32>(length, n as i32);
    }
}

/// A string kept in guest memory for the program, once per key.
fn guest_string(ctx: &mut Context, key: (u32, u32), text: &str) -> u32 {
    if let Some(a) = with(|c, _| c.strings.get(&key).copied()) {
        return a;
    }
    let addr = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, text.len() as u32 + 1);
    // (The heap's block is guest memory: one outside it is a heap bug; NULL then.)
    if !crate::guest::write_cstr(&mut ctx.memory, addr, text.as_bytes()) {
        log::error!("opengl32: string block {addr:#x} isn't guest memory");
        return 0;
    }
    with(|c, _| c.strings.insert(key, addr));
    addr
}

// ---- WGL.

/// The core-profile context's handle (opengl32's legacy one is 0x6c_0001).
pub const HGLRC_CORE: u32 = 0x6c_0002;

const WGL_EXTENSIONS: &str = "WGL_ARB_extensions_string WGL_EXT_extensions_string \
    WGL_ARB_pixel_format WGL_ARB_create_context WGL_ARB_create_context_profile \
    WGL_EXT_swap_control";

/// wglMakeCurrent (opengl32): the core front is current with its context.
/// Made current after the GL 1.x front had the shared GLES context, the front's pending draws
/// go first and this context's state is set again (render.rs `lend`, state.rs `retake`; issue
/// 1327). SDL calls this directly too, but SDL_GL_MakeCurrent of a GL 1.x context reclaims
/// nothing (issue 1362), so there only the first switch to the core is covered.
pub fn make_current(hglrc: u32) {
    let core = hglrc == HGLRC_CORE && CORE.with_borrow(|c| c.is_some());
    if core && !ACTIVE.get() && crate::opengl32::lend_to_core() {
        with(|c, r| c.retake(r));
    }
    ACTIVE.set(core);
}

// Wine: dlls/opengl32/wgl.c wglCreateContextAttribsARB (win32u/opengl.c create_context: the
// DC is checked as wglCreateContext's)
// provenance: wine-informed dlls/opengl32/wgl.c wglCreateContextAttribsARB
#[win32_derive::dllexport]
pub fn wglCreateContextAttribsARB(ctx: &mut Context, hdc: u32, share: u32, attribs: u32) -> u32 {
    let (mut major, mut minor, mut profile, mut flags) = (1, 0, 1, 0);
    if attribs != 0 {
        let mut p = attribs;
        loop {
            let k = ctx.memory.read::<u32>(p);
            if k == 0 {
                break;
            }
            let v = ctx.memory.read::<u32>(p + 4);
            match k {
                0x2091 => major = v,
                0x2092 => minor = v,
                0x9126 => profile = v,
                0x2094 => flags = v,
                _ => {}
            }
            p += 8;
        }
    }
    log::info!("wglCreateContextAttribsARB: {major}.{minor} profile {profile:#x} flags {flags:#x}");
    create_context(ctx, Some(hdc), major, minor)
}

/// A context of this GL version (wglCreateContextAttribsARB, and SDL_GL_CreateContext in sdl2.rs
/// with SDL_GL_CONTEXT_MAJOR_VERSION 3 or more): below 3.0 opengl32's GL 1.x context, else the
/// core profile on the same renderer (one canvas, one handle space; a legacy context made
/// first, as SDL's WGL code does to find the extensions, is reused). Compatibility-profile
/// requests get the core profile too. `hdc` is None for SDL's (its window has no Win32 DC).
pub fn create_context(ctx: &mut Context, hdc: Option<u32>, major: u32, minor: u32) -> u32 {
    // (Refused before the legacy context is made, so a refusal leaves nothing counted.)
    if (major, minor) > (4, 6) {
        log::warn!("OpenGL {major}.{minor}: only 4.6 is offered");
        return 0;
    }
    let legacy = crate::opengl32::create_context(ctx, hdc);
    if major < 3 || legacy == 0 {
        return legacy;
    }
    let made = crate::opengl32::GL.with_borrow(|g| {
        let Some(g) = g.as_ref() else {
            return false;
        };
        CORE.with_borrow_mut(|c| {
            if c.is_none() {
                *c = Some(Core::new(&g.r));
            }
        });
        true
    });
    if !made {
        // The compatibility front made the context (gl::wanted): it has no core profile.
        crate::faked::faked!(
            "opengl32",
            "a 3.0-4.6 context requested with the compat front: the compat context is returned"
        );
        return legacy;
    }
    HGLRC_CORE
}

/// SDL_GL_ExtensionSupported with a core-profile context current.
pub fn has_extension(name: &str) -> bool {
    shared::EXTENSIONS.contains(&name)
}

#[win32_derive::dllexport]
pub fn wglGetExtensionsStringARB(ctx: &mut Context, hdc: u32) -> u32 {
    wgl_extensions(ctx)
}

#[win32_derive::dllexport]
pub fn wglGetExtensionsStringEXT(ctx: &mut Context) -> u32 {
    wgl_extensions(ctx)
}

fn wgl_extensions(ctx: &mut Context) -> u32 {
    thread_local! {
        static ADDR: Cell<u32> = const { Cell::new(0) };
    }
    if ADDR.get() == 0 {
        let s = WGL_EXTENSIONS;
        let a = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, s.len() as u32 + 1);
        // (The heap's block is guest memory: one outside it is a heap bug; NULL then.)
        if !crate::guest::write_cstr(&mut ctx.memory, a, s.as_bytes()) {
            log::error!("opengl32: extensions block {a:#x} isn't guest memory");
            return 0;
        }
        ADDR.set(a);
    }
    ADDR.get()
}

/// Query one `WGL_ARB_pixel_format` attribute for a `pixelformat::FormatInfo`.
/// Wine: dlls/opengl32/wgl.c wglGetPixelFormatAttribivARB.
fn pixel_format_attrib(info: &crate::opengl32::pixelformat::FormatInfo, attr: u32) -> Option<i32> {
    const PFD_DOUBLEBUFFER: u32 = 0x1;
    const PFD_STEREO: u32 = 0x2;
    const PFD_DRAW_TO_WINDOW: u32 = 0x4;
    const PFD_DRAW_TO_BITMAP: u32 = 0x8;
    const PFD_SUPPORT_GDI: u32 = 0x10;
    const PFD_SUPPORT_OPENGL: u32 = 0x20;
    Some(match attr {
        0x2000 => crate::opengl32::pixelformat::format_count() as i32, // WGL_NUMBER_PIXEL_FORMATS_ARB
        0x2001 => i32::from(info.flags & PFD_DRAW_TO_WINDOW != 0),     // WGL_DRAW_TO_WINDOW_ARB
        0x2002 => i32::from(info.flags & PFD_DRAW_TO_BITMAP != 0),     // WGL_DRAW_TO_BITMAP_ARB
        0x2003 => 0x2027,     // WGL_ACCELERATION_ARB: WGL_FULL_ACCELERATION_ARB
        0x2004..=0x2006 => 0, // NEED_PALETTE, NEED_SYSTEM_PALETTE, SWAP_LAYER_BUFFERS
        0x2007 => 0x2028,     // WGL_SWAP_METHOD_ARB: WGL_SWAP_EXCHANGE_ARB
        0x2008..=0x200e => 0, // OVERLAYS, UNDERLAYS, TRANSPARENT, SHARE_*
        0x200f => i32::from(info.flags & PFD_SUPPORT_GDI != 0), // WGL_SUPPORT_GDI_ARB
        0x2010 => i32::from(info.flags & PFD_SUPPORT_OPENGL != 0), // WGL_SUPPORT_OPENGL_ARB
        0x2011 => i32::from(info.flags & PFD_DOUBLEBUFFER != 0), // WGL_DOUBLE_BUFFER_ARB
        0x2012 => i32::from(info.flags & PFD_STEREO != 0), // WGL_STEREO_ARB
        0x2013 => 0x202b,     // WGL_PIXEL_TYPE_ARB: WGL_TYPE_RGBA_ARB
        0x2014 => i32::from(info.color), // WGL_COLOR_BITS_ARB
        0x2015 => 8,          // WGL_RED_BITS_ARB
        0x2016 => 16,         // WGL_RED_SHIFT_ARB
        0x2017 => 8,          // WGL_GREEN_BITS_ARB
        0x2018 => 8,          // WGL_GREEN_SHIFT_ARB
        0x2019 => 8,          // WGL_BLUE_BITS_ARB
        0x201a => 0,          // WGL_BLUE_SHIFT_ARB
        0x201b => i32::from(info.alpha), // WGL_ALPHA_BITS_ARB
        0x201c => 24,         // WGL_ALPHA_SHIFT_ARB
        0x201d..=0x2021 => 0, // WGL_ACCUM_*_BITS_ARB
        0x2022 => i32::from(info.depth), // WGL_DEPTH_BITS_ARB
        0x2023 => i32::from(info.stencil), // WGL_STENCIL_BITS_ARB
        0x2024 => 0,          // WGL_AUX_BUFFERS_ARB
        0x202d => 0,          // WGL_DRAW_TO_PBUFFER_ARB (no pbuffers)
        0x202e..=0x2030 => 0, // WGL_MAX_PBUFFER_PIXELS/WIDTH/HEIGHT_ARB
        0x2037..=0x203b => 0, // WGL_TRANSPARENT_RED/GREEN/BLUE/ALPHA/INDEX_VALUE_ARB
        0x2041 | 0x2042 => 0, // WGL_SAMPLE_BUFFERS_ARB, WGL_SAMPLES_ARB
        0x2070 | 0x2071 => 0, // WGL_BIND_TO_TEXTURE_RGB/RGBA_ARB
        0x20a0 | 0x20a1 => 0, // WGL_BIND_TO_TEXTURE_RECTANGLE_RGB/RGBA_NV
        0x20a9 => 0,          // WGL_FRAMEBUFFER_SRGB_CAPABLE_ARB
        0x20b0 => 0,          // WGL_FLOAT_COMPONENTS_NV
        _ => return None,
    })
}

/// Match one pixel format against a list of `WGL_ARB_pixel_format` `(attr, val)` requirements.
/// Spec: WGL_ARB_pixel_format; Wine: dlls/opengl32/wgl.c wglChoosePixelFormatARB.
fn pixel_format_matches(
    info: &crate::opengl32::pixelformat::FormatInfo,
    reqs: &[(u32, i32)],
) -> bool {
    const WGL_SWAP_EXCHANGE_ARB: i32 = 0x2028;
    const WGL_SWAP_UNDEFINED_ARB: i32 = 0x202a;
    for &(k, v) in reqs {
        let Some(actual) = pixel_format_attrib(info, k) else {
            return false;
        };
        let ok = match k {
            // Exact boolean attributes.
            0x2001
            | 0x2002
            | 0x2004..=0x2006
            | 0x200a
            | 0x200f..=0x2012
            | 0x202d
            | 0x2070
            | 0x2071
            | 0x20a0
            | 0x20a1
            | 0x20a9
            | 0x20b0 => (v != 0) == (actual != 0),
            // Swap method: EXCHANGE also satisfies UNDEFINED; COPY (0x2029) does not match.
            0x2007 => v == WGL_SWAP_EXCHANGE_ARB || v == WGL_SWAP_UNDEFINED_ARB,
            // Exact enum attributes (acceleration, pixel type).
            0x2003 | 0x2013 => v == actual,
            // Minimum-bit / count attributes.
            0x2008
            | 0x2009
            | 0x2014
            | 0x2015
            | 0x2017
            | 0x2019
            | 0x201b
            | 0x201d..=0x2024
            | 0x202e..=0x2030
            | 0x2041
            | 0x2042 => actual >= v,
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Filter `opengl32::pixelformat::FORMATS` by the requested `WGL_ARB_pixel_format` attributes,
/// ordered by ascending depth/stencil per WGL_ARB_pixel_format (Wine: tests/opengl.c:4997, 5021, 5042).
// Wine: dlls/opengl32/wgl.c wglChoosePixelFormatARB
// provenance: wine-informed dlls/opengl32/wgl.c wglChoosePixelFormatARB
#[win32_derive::dllexport]
pub fn wglChoosePixelFormatARB(
    ctx: &mut Context,
    hdc: u32,
    iattribs: u32,
    fattribs: u32,
    max: u32,
    formats: u32,
    count: u32,
) -> bool {
    if count == 0 {
        return false;
    }
    let mut reqs: Vec<(u32, i32)> = Vec::new();
    if iattribs != 0 {
        for i in 0..256u32 {
            let p = iattribs.wrapping_add(i.wrapping_mul(8));
            let k = ctx.memory.read::<u32>(p);
            if k == 0 {
                break;
            }
            let v = ctx.memory.read::<i32>(p.wrapping_add(4));
            reqs.push((k, v));
        }
    }
    if fattribs != 0 {
        for i in 0..256u32 {
            let p = fattribs.wrapping_add(i.wrapping_mul(8));
            let k = ctx.memory.read::<f32>(p);
            if k == 0.0 || !k.is_finite() {
                break;
            }
            let v = ctx.memory.read::<f32>(p.wrapping_add(4));
            reqs.push((k as u32, v as i32));
        }
    }
    // Wine: dlls/opengl32/wgl.c:2106-2112: unknown attributes return FALSE and leave the
    // last error unchanged (0xC007000D belongs to wglGetPixelFormatAttribivARB; Y11).
    if let Some(sample) = crate::opengl32::pixelformat::format_info(1)
        && reqs
            .iter()
            .any(|&(k, _)| pixel_format_attrib(&sample, k).is_none())
    {
        return false;
    }
    let total = crate::opengl32::pixelformat::format_count();
    let mut matched: Vec<crate::opengl32::pixelformat::FormatInfo> = (1..=total)
        .filter_map(|i| crate::opengl32::pixelformat::format_info(i as i32))
        .filter(|info| pixel_format_matches(info, &reqs))
        .collect();
    // WGL_ARB_pixel_format ordering: smaller depth/stencil first (Wine tests/opengl.c:4997).
    matched.sort_by_key(|f| (f.depth, f.stencil, f.index));
    let out_len = if formats != 0 {
        matched.len().min(max as usize)
    } else {
        matched.len()
    };
    if formats != 0 {
        for (i, f) in matched.iter().take(out_len).enumerate() {
            let dst = formats.wrapping_add((i as u32).wrapping_mul(4));
            ctx.memory.write::<i32>(dst, f.index);
        }
    }
    ctx.memory.write::<u32>(count, out_len as u32);
    true
}

// Wine: dlls/opengl32/wgl.c wglGetPixelFormatAttribivARB
// provenance: wine-informed dlls/opengl32/wgl.c wglGetPixelFormatAttribivARB
#[win32_derive::dllexport]
pub fn wglGetPixelFormatAttribivARB(
    ctx: &mut Context,
    hdc: u32,
    format: i32,
    layer: i32,
    n: u32,
    attribs: u32,
    values: u32,
) -> bool {
    if n > 0 && (attribs == 0 || values == 0) {
        return false;
    }
    const ERROR_INVALID_DATA: u32 = 0xC007_000D; // Wine: dlls/opengl32/wgl.c:2179
    let info = crate::opengl32::pixelformat::format_info(format);
    for i in 0..n {
        let attr = ctx
            .memory
            .read::<u32>(attribs.wrapping_add(i.wrapping_mul(4)));
        let v = if attr == 0x2000 {
            crate::opengl32::pixelformat::format_count() as i32
        } else {
            let Some(ref info) = info else {
                crate::kernel32::set_last_error(ERROR_INVALID_DATA);
                return false;
            };
            let Some(val) = pixel_format_attrib(info, attr) else {
                crate::kernel32::set_last_error(ERROR_INVALID_DATA);
                return false;
            };
            val
        };
        ctx.memory
            .write::<i32>(values.wrapping_add(i.wrapping_mul(4)), v);
    }
    true
}

// Wine: dlls/win32u/opengl.c win32u_wglSwapIntervalEXT;
// dlls/win32u/window.c (win->swap_interval starts at 1; negative intervals are stored as-is).
#[win32_derive::dllexport]
pub fn wglSwapIntervalEXT(_ctx: &mut Context, interval: i32) -> bool {
    // On the web frames are paced by the page; natively SwapBuffers paces to the display's
    // refresh rate (when known) or THESEUS_MAX_FPS via pace::before_present: kept for the query.
    crate::pace::set_wgl_swap_interval(interval);
    true
}

// Wine: dlls/win32u/opengl.c win32u_wglGetSwapIntervalEXT.
#[win32_derive::dllexport]
pub fn wglGetSwapIntervalEXT(_ctx: &mut Context) -> i32 {
    crate::pace::wgl_swap_interval()
}

/// wglGetProcAddress (opengl32): this module's entry points, which `dynamic opengl32_core`
/// in a program's layout gives addresses.
pub fn get_proc_address(name: &str) -> u32 {
    crate::kernel32::lookup_export("opengl32_core", name).unwrap_or(0)
}

/// SwapBuffers with a core-profile context: the frame is in framebuffer 0.
pub fn before_present(ctx: &Context) {
    if active() {
        with(|c, r| c.before_present(ctx, r));
    }
}

pub fn after_present() {
    if active() {
        with(|c, _| c.after_present());
    }
}

// ---- Shared GL 1.1 names (opengl32's exports call these while `active`).

pub mod shared {
    use super::*;

    pub fn clear(ctx: &Context, mask: u32) {
        with(|c, r| {
            c.sync_fb(r);
            let mut mask = mask;
            if mask & 0x4000 != 0 && c.integer_color(c.draw_fb) {
                // WebGL refuses clear() on integer color buffers (GL leaves it undefined).
                warn_once("glClear of an integer color buffer: skipped".into());
                mask &= !0x4000;
            }
            if mask != 0 {
                unsafe { r.gl.clear(mask) };
            }
        });
    }

    pub fn clear_color(r_: f32, g: f32, b: f32, a: f32) {
        with(|c, r| {
            c.clear_color = [r_, g, b, a];
            unsafe { r.gl.clear_color(r_, g, b, a) }
        });
    }

    pub fn clear_depth(d: f64) {
        with(|c, r| {
            c.clear_depth = d as f32;
            unsafe { r.gl.clear_depth_f32(d as f32) }
        });
    }

    pub fn clear_stencil(s: i32) {
        with(|c, r| {
            c.clear_stencil = s;
            unsafe { r.gl.clear_stencil(s) }
        });
    }

    /// Capabilities GLES has (the rest are kept for glIsEnabled only).
    pub(crate) const GLES_CAPS: [u32; 10] = [
        0x0be2, 0x0b44, 0x0b71, 0x0bd0, 0x8037, 0x809e, 0x80a0, 0x0c11, 0x0b90, 0x8c89,
    ];

    pub fn set_cap(cap: u32, on: bool) {
        with(|c, r| {
            if on {
                c.caps.insert(cap);
            } else {
                c.caps.remove(&cap);
            }
            if GLES_CAPS.contains(&cap) {
                r.set_cap(cap, on);
            } else {
                match cap {
                    // Debug output, seamless cube maps (always on in GLES), point size from the
                    // shader (always in GLES), multisampling: nothing to do.
                    0x92e0 | 0x8242 | 0x884f | 0x8642 | 0x809d | 0x0b20 | 0x0b41 => {}
                    _ if on => warn_once(format!("capability {cap:#x} isn't in WebGL2")),
                    _ => {}
                }
            }
        });
    }

    pub fn is_enabled(cap: u32) -> u32 {
        with(|c, _| c.caps.contains(&cap) as u32)
    }

    pub fn blend_func(s: u32, d: u32) {
        blend_func_separate(s, d, s, d);
    }

    pub fn blend_func_separate(s: u32, d: u32, sa: u32, da: u32) {
        with(|c, r| {
            c.blend[..4].copy_from_slice(&[s, d, sa, da]);
            unsafe { r.gl.blend_func_separate(s, d, sa, da) }
        });
    }

    pub fn depth_func(f: u32) {
        with(|c, r| {
            c.depth_func = f;
            unsafe { r.gl.depth_func(f) }
        });
    }

    pub fn depth_mask(m: bool) {
        with(|c, r| {
            c.depth_mask = m;
            unsafe { r.gl.depth_mask(m) }
        });
    }

    pub fn color_mask(m: [bool; 4]) {
        with(|c, r| {
            c.color_mask = m;
            unsafe { r.gl.color_mask(m[0], m[1], m[2], m[3]) }
        });
    }

    pub fn cull_face(m: u32) {
        with(|c, r| {
            c.cull_face = m;
            unsafe { r.gl.cull_face(m) }
        });
    }

    pub fn front_face(m: u32) {
        with(|c, r| {
            c.front_face = m;
            unsafe { r.gl.front_face(m) }
        });
    }

    pub fn polygon_offset(f: f32, u: f32) {
        with(|c, r| {
            c.polygon_offset = [f, u];
            unsafe { r.gl.polygon_offset(f, u) }
        });
    }

    pub fn depth_range(n: f64, f: f64) {
        with(|c, r| c.set_depth_range(&r.gl, n, f));
    }

    pub fn stencil_func(f: u32, re: i32, m: u32) {
        stencil_func_separate(0x408, f, re, m);
    }

    pub fn stencil_op(a: u32, b: u32, d: u32) {
        stencil_op_separate(0x408, a, b, d);
    }

    pub fn stencil_mask(m: u32) {
        stencil_mask_separate(0x408, m);
    }

    pub fn stencil_func_separate(face: u32, f: u32, re: i32, m: u32) {
        with(|c, r| {
            for st in c.stencil_faces(face) {
                (st.func, st.reference, st.value_mask) = (f, re, m);
            }
            unsafe { r.gl.stencil_func_separate(face, f, re, m) }
        });
    }

    pub fn stencil_op_separate(face: u32, a: u32, b: u32, d: u32) {
        with(|c, r| {
            for st in c.stencil_faces(face) {
                st.ops = [a, b, d];
            }
            unsafe { r.gl.stencil_op_separate(face, a, b, d) }
        });
    }

    pub fn stencil_mask_separate(face: u32, m: u32) {
        with(|c, r| {
            for st in c.stencil_faces(face) {
                st.write_mask = m;
            }
            unsafe { r.gl.stencil_mask_separate(face, m) }
        });
    }

    pub fn line_width(w: f32) {
        with(|c, r| {
            c.line_width = w;
            unsafe { r.gl.line_width(w) }
        });
    }

    pub fn viewport(x: i32, y: i32, w: i32, h: i32) {
        with(|c, r| {
            c.viewport = [x, y, w, h];
            c.emit_viewport(r);
        });
    }

    pub fn scissor(x: i32, y: i32, w: i32, h: i32) {
        with(|c, r| {
            c.scissor = [x, y, w, h];
            c.emit_viewport(r);
        });
    }

    pub fn pixel_store(pname: u32, v: i32) {
        with(|c, _| match pname {
            0x0cf5 => c.unpack[0] = v, // UNPACK_ALIGNMENT
            0x0cf2 => c.unpack[1] = v, // UNPACK_ROW_LENGTH
            0x0cf3 => c.unpack[2] = v, // UNPACK_SKIP_ROWS
            0x0cf4 => c.unpack[3] = v, // UNPACK_SKIP_PIXELS
            0x806e => c.unpack[4] = v, // UNPACK_IMAGE_HEIGHT
            0x806d => c.unpack[5] = v, // UNPACK_SKIP_IMAGES
            0x0d05 => c.pack_alignment = v,
            _ => warn_once(format!("glPixelStorei({pname:#x}, {v})")),
        });
    }

    /// `pixel_store`'s unpack state for two dimensions, the alignment first. (The core front has
    /// no GL_UNPACK_SWAP_BYTES.)
    pub fn unpack_store() -> (u32, crate::opengl32::unpack::Store) {
        let [align, row_length, skip_rows, skip_pixels, ..] =
            with(|c, _| c.unpack).map(|v| v.max(0) as u32);
        let store = crate::opengl32::unpack::Store {
            swap_bytes: false,
            row_length,
            skip_rows,
            skip_pixels,
        };
        (align.max(1), store)
    }

    pub fn draw_arrays(ctx: &Context, mode: u32, first: i32, count: i32, instances: i32) {
        with(|c, r| {
            if c.prepare(ctx, r) {
                unsafe {
                    if instances == 1 {
                        r.gl.draw_arrays(mode, first, count);
                    } else {
                        r.gl.draw_arrays_instanced(mode, first, count, instances);
                    }
                }
            }
        });
    }

    pub fn draw_elements(
        ctx: &Context,
        mode: u32,
        count: i32,
        ty: u32,
        offset: u32,
        instances: i32,
    ) {
        with(|c, r| {
            if c.vaos.get(&c.vao).is_none_or(|v| v.element == 0) {
                // Core profile has no client-side indices.
                warn_once("glDrawElements without an element buffer".into());
                return;
            }
            if c.prepare(ctx, r) {
                unsafe {
                    if instances == 1 {
                        r.gl.draw_elements(mode, count, ty, offset as i32);
                    } else {
                        r.gl.draw_elements_instanced(mode, count, ty, offset as i32, instances);
                    }
                }
            }
        });
    }

    pub fn gen_textures(ctx: &mut Context, n: i32, out: u32) {
        make_names(ctx, n, out, |c, r| c.new_texture(&r.gl, 0));
    }

    pub fn delete_textures(ctx: &Context, n: i32, ptr: u32) {
        delete(ctx, n, ptr, |c, r, t| c.delete_texture(&r.gl, t));
    }

    /// glIsTexture: a name of the texture table.
    pub fn is_texture(name: u32) -> bool {
        with(|c, _| c.textures.contains_key(&name))
    }

    pub fn bind_texture(target: u32, name: u32) {
        with(|c, r| {
            let unit = c.active_unit;
            c.bind_texture(&r.gl, unit, Some(target), name)
        });
    }

    /// The texture a non-DSA call edits: the one bound to `target` on the active unit.
    fn bound_texture(c: &Core, target: u32) -> u32 {
        let t = if (0x8515..=0x851a).contains(&target) {
            TEXTURE_CUBE_MAP
        } else {
            target
        };
        c.unit_tex.get(&(c.active_unit, t)).copied().unwrap_or(0)
    }

    pub fn tex_image_2d(
        ctx: &Context,
        target: u32,
        level: i32,
        ifmt: u32,
        w: i32,
        h: i32,
        format: u32,
        ty: u32,
        pixels: u32,
    ) {
        with(|c, r| {
            let name = bound_texture(c, target);
            let ifmt = state::sized(ifmt);
            let data = c.read_pixels_in(ctx, w, h, 1, format, ty, ifmt, pixels);
            let pbo = c.bound.get(&PIXEL_UNPACK_BUFFER).copied().unwrap_or(0);
            if data.is_none() && (pixels != 0 || pbo != 0) && w > 0 && h > 0 {
                warn_once(format!(
                    "texture upload {format:#x}/{ty:#x} into {ifmt:#x} can't be converted: \
                     the texture is left empty"
                ));
            }
            c.materialize(&r.gl, name, None);
            let Some(tex_target) = c.edit_texture(&r.gl, name) else {
                return;
            };
            let Some((f, t, _, _)) = state::es_format(ifmt) else {
                return state::no_format(ifmt);
            };
            if level == 0 {
                state::note_texture_size(w, h);
            }
            let face = if tex_target == TEXTURE_CUBE_MAP {
                target
            } else {
                tex_target
            };
            unsafe {
                r.gl.tex_image_2d(
                    face,
                    level,
                    ifmt as i32,
                    w,
                    h,
                    0,
                    f,
                    t,
                    glow::PixelUnpackData::Slice(data.as_deref()),
                )
            };
            if let Some(tx) = c.textures.get_mut(&name) {
                tx.ifmt = ifmt;
                if level == 0 {
                    tx.size = (w, h, 1);
                    tx.store = (w, h);
                }
            }
        });
    }

    pub fn tex_sub_image(
        ctx: &Context,
        name: Option<u32>,
        target: u32,
        level: i32,
        (x, y, z): (i32, i32, i32),
        (w, h, d): (i32, i32, i32),
        format: u32,
        ty: u32,
        pixels: u32,
    ) {
        with(|c, r| {
            let name = name.unwrap_or_else(|| bound_texture(c, target));
            let Some(ifmt) = c.textures.get(&name).map(|t| t.ifmt) else {
                return warn_once(format!("texture upload to unknown texture {name}"));
            };
            let Some((f, t, es_bpp, _)) = state::es_format(ifmt) else {
                return;
            };
            // An image the host keeps smaller than the program was told (host_texture.rs),
            // uploaded whole to a texture whose storage still waits (or that was stored at
            // the image's size before): the texture is stored at the image's size, and the
            // image's rows go up as they are.
            let token = crate::host_texture::get(pixels).filter(|_| c.client_pixels());
            let reduced = token.as_ref().and_then(|img| {
                let (sw, sh) = img.stored?;
                let tx = c.textures.get(&name)?;
                let whole = level == 0
                    && d <= 1
                    && (x, y) == (0, 0)
                    && (w, h) == (tx.size.0, tx.size.1)
                    && (w, h) == (img.width as i32, img.height as i32);
                let fits = tx.deferred.is_some()
                    || tx.store == (sw as i32, sh as i32) && tx.store != (w, h);
                let (bpp, stride) = c.plain_rows(sw as i32, format, ty)?;
                (whole && fits && bpp == img.bpp).then_some((sw as i32, sh as i32, stride))
            });
            // Anything else makes the storage the program asked for.
            c.materialize(&r.gl, name, reduced.map(|(sw, sh, _)| (sw, sh)));
            if let (Some(img), Some((sw, sh, stride))) = (&token, reduced) {
                let Some(tex_target) = c.edit_texture(&r.gl, name) else {
                    return;
                };
                let Some(mut source) = (img.open)() else {
                    return warn_once(format!("host texture {:?}: can't open it", img.name));
                };
                let start = host::host().time_ns();
                let per = (((2 << 20) / stride.max(1)) as i32).clamp(1, 256).min(sh);
                let mut buf = vec![0u8; per as usize * stride];
                let _resident = crate::host_texture::resident(2 * buf.len());
                let mut y0 = 0;
                while y0 < sh {
                    let rows = per.min(sh - y0);
                    let len = (rows as usize - 1) * stride + sw as usize * img.bpp;
                    let data = source
                        .next_rows(&mut buf[..len], stride)
                        .then(|| c.unpack_from(&buf[..len], sw, rows, 1, format, ty, ifmt))
                        .flatten();
                    let Some(data) = data else {
                        return warn_once(format!(
                            "host texture {:?}: {sw}x{sh} failed at row {y0}",
                            img.name
                        ));
                    };
                    let px = glow::PixelUnpackData::Slice(Some(&data));
                    unsafe {
                        r.gl.tex_sub_image_2d(tex_target, 0, 0, y0, sw, rows, f, t, px)
                    };
                    y0 += rows;
                }
                log::info!(
                    "host texture {:?}: {w}x{h} for the program, {sw}x{sh} uploaded in strips of {} KB, {} ms",
                    img.name,
                    buf.len() >> 10,
                    (host::host().time_ns() - start) / 1_000_000
                );
                return;
            }
            // An upload to a texture stored reduced: resampled to the texels it covers.
            if let Some((sx, sy, sw, sh)) = c.store_rect(name, level, (x, y, w, h)) {
                let resample = |data: &[u8], rows: i32, to: i32| {
                    crate::host_texture::resample(
                        data,
                        (w as usize, rows as usize),
                        (sw as usize, to as usize),
                        es_bpp as usize,
                    )
                };
                // A strip at a time, like a big image below, when the rows are plain client
                // memory and `su` of them make `du` whole stored rows, for a small `su`.
                let gcd = {
                    let (mut a, mut b) = (h, sh);
                    while b != 0 {
                        (a, b) = (b, a % b);
                    }
                    a.max(1)
                };
                let (su, du) = (h / gcd, sh / gcd);
                let strips = (c.client_pixels()
                    && pixels != 0
                    && crate::host_texture::get(pixels).is_none())
                .then(|| c.plain_rows(w, format, ty))
                .flatten()
                .filter(|&(_, stride)| su as usize * stride <= 4 << 20);
                let Some((bpp, stride)) = strips else {
                    let Some(data) = c.read_pixels_in(ctx, w, h, 1, format, ty, ifmt, pixels)
                    else {
                        return;
                    };
                    let Some(tex_target) = c.edit_texture(&r.gl, name) else {
                        return;
                    };
                    let data = resample(&data, h, sh);
                    let px = glow::PixelUnpackData::Slice(Some(&data));
                    unsafe {
                        r.gl.tex_sub_image_2d(tex_target, level, sx, sy, sw, sh, f, t, px)
                    };
                    return;
                };
                let Some(tex_target) = c.edit_texture(&r.gl, name) else {
                    return;
                };
                let per = (((2 << 20) / (su as usize * stride).max(1)) as i32).max(1);
                let mut unit = 0;
                while unit < gcd {
                    let units = per.min(gcd - unit);
                    let (rows, to) = (units * su, units * du);
                    let at = u64::from(pixels).saturating_add(
                        (unit as u64)
                            .saturating_mul(su as u64)
                            .saturating_mul(stride as u64),
                    );
                    let len = (rows as usize - 1) * stride + w as usize * bpp;
                    // Rows past guest memory, or past 4 GB (Windows: an access violation in
                    // the driver): nothing more uploaded, reported (issue 0860).
                    let strip = u32::try_from(at)
                        .ok()
                        .and_then(|at| crate::guest::user_bytes(&ctx.memory, at, len));
                    let Some(strip) = strip else {
                        // (The strip's address: the first row not in guest memory.)
                        let at = u32::try_from(at).unwrap_or(u32::MAX);
                        return crate::guest::bad_pointer("glTexImage2D", at);
                    };
                    let Some(data) = c.unpack_from(strip, w, rows, 1, format, ty, ifmt) else {
                        return warn_once(format!(
                            "texture upload at {pixels:#x}: {w}x{h} failed at row {}",
                            unit * su
                        ));
                    };
                    let data = resample(&data, rows, to);
                    let px = glow::PixelUnpackData::Slice(Some(&data));
                    unsafe {
                        r.gl.tex_sub_image_2d(
                            tex_target,
                            level,
                            sx,
                            sy + unit * du,
                            sw,
                            to,
                            f,
                            t,
                            px,
                        )
                    };
                    unit += units;
                }
                return;
            }
            // A big image goes up a strip of rows at a time, so no second copy of all of it is
            // made on the way (on the web each upload is also copied into the command buffer,
            // and wasm memory never shrinks). A token for an image kept on the host
            // (host_texture.rs) has its rows pulled from its source the same way, so that one
            // is never resident whole anywhere.
            if c.client_pixels()
                && d <= 1
                && let Some((bpp, stride)) = c.plain_rows(w, format, ty)
            {
                /// Strips are about this many bytes; images from this size up go in strips.
                const STRIP_BYTES: usize = 2 << 20;
                let token = crate::host_texture::get(pixels);
                // (One stored smaller that got here is read whole and enlarged, below.)
                let img = token.clone().filter(|img| {
                    img.stored.is_none()
                        && (img.width as i32, img.height as i32, img.bpp) == (w, h, bpp)
                });
                let big = token.is_none() && pixels != 0 && h as usize * stride >= 2 * STRIP_BYTES;
                if (img.is_some() || big)
                    && let Some(tex_target) = c.edit_texture(&r.gl, name)
                    && tex_target == TEXTURE_2D
                {
                    let per = ((STRIP_BYTES / stride.max(1)) as i32).clamp(1, 256).min(h);
                    let mut source = match &img {
                        Some(img) => match (img.open)() {
                            Some(rows) => Some(rows),
                            None => {
                                return warn_once(format!(
                                    "host texture {:?}: can't open it",
                                    img.name
                                ));
                            }
                        },
                        None => None,
                    };
                    let start = host::host().time_ns();
                    let mut buf = vec![
                        0u8;
                        if img.is_some() {
                            per as usize * stride
                        } else {
                            0
                        }
                    ];
                    // The strip, and unpack_from's copy of it.
                    let _resident = crate::host_texture::resident(2 * per as usize * stride);
                    let mut y0 = 0;
                    while y0 < h {
                        let rows = per.min(h - y0);
                        let len = (rows as usize - 1) * stride + w as usize * bpp;
                        let data = match &mut source {
                            Some(source) => source
                                .next_rows(&mut buf[..len], stride)
                                .then(|| c.unpack_from(&buf[..len], w, rows, 1, format, ty, ifmt))
                                .flatten(),
                            None => {
                                let at = u64::from(pixels)
                                    .saturating_add((y0 as u64).saturating_mul(stride as u64));
                                // (Issue 0860: rows past guest memory or 4 GB are reported,
                                // not read.)
                                match u32::try_from(at)
                                    .ok()
                                    .and_then(|at| crate::guest::user_bytes(&ctx.memory, at, len))
                                {
                                    Some(strip) => {
                                        c.unpack_from(strip, w, rows, 1, format, ty, ifmt)
                                    }
                                    // Reported once, at the strip's address.
                                    None => {
                                        let at = u32::try_from(at).unwrap_or(u32::MAX);
                                        return crate::guest::bad_pointer("glTexSubImage2D", at);
                                    }
                                }
                            }
                        };
                        let Some(data) = data else {
                            return warn_once(format!(
                                "texture upload at {pixels:#x}: {w}x{h} failed at row {y0}"
                            ));
                        };
                        let px = glow::PixelUnpackData::Slice(Some(&data));
                        unsafe {
                            r.gl.tex_sub_image_2d(tex_target, level, x, y + y0, w, rows, f, t, px)
                        };
                        y0 += rows;
                    }
                    if let Some(img) = &img {
                        log::info!(
                            "host texture {:?}: {w}x{h} uploaded in strips of {} KB, {} ms",
                            img.name,
                            (per as usize * stride) >> 10,
                            (host::host().time_ns() - start) / 1_000_000
                        );
                    }
                    return;
                }
            }
            let Some(data) = c.read_pixels_in(ctx, w, h, d, format, ty, ifmt, pixels) else {
                return warn_once(format!(
                    "texture update {format:#x}/{ty:#x} into {ifmt:#x} can't be converted: skipped"
                ));
            };
            let Some(tex_target) = c.edit_texture(&r.gl, name) else {
                return;
            };
            let px = glow::PixelUnpackData::Slice(Some(&data));
            unsafe {
                if tex_target == TEXTURE_3D || tex_target == TEXTURE_2D_ARRAY {
                    r.gl.tex_sub_image_3d(tex_target, level, x, y, z, w, h, d, f, t, px);
                } else {
                    let face = if tex_target == TEXTURE_CUBE_MAP {
                        target
                    } else {
                        tex_target
                    };
                    r.gl.tex_sub_image_2d(face, level, x, y, w, h, f, t, px);
                }
            }
        });
    }

    pub fn tex_parameter(name: Option<u32>, target: u32, pname: u32, v: TexParam) {
        with(|c, r| {
            let name = name.unwrap_or_else(|| bound_texture(c, target));
            let Some(target) = c.edit_texture(&r.gl, name) else {
                return;
            };
            if let Some((pname, v)) = map_tex_param(pname, v) {
                unsafe {
                    match v {
                        TexParam::I(v) => r.gl.tex_parameter_i32(target, pname, v),
                        TexParam::F(v) => r.gl.tex_parameter_f32(target, pname, v),
                    }
                }
            }
        });
    }

    #[derive(Clone, Copy)]
    pub enum TexParam {
        I(i32),
        F(f32),
    }

    /// Texture and sampler parameters as GLES has them (None: not in GLES).
    pub fn map_tex_param(pname: u32, v: TexParam) -> Option<(u32, TexParam)> {
        const CLAMP_TO_EDGE: i32 = 0x812f;
        match pname {
            // Wrap modes: CLAMP_TO_BORDER (no border colors in GLES) and GL 1.x's CLAMP clamp
            // to the edge.
            0x2802 | 0x2803 | 0x8072 => {
                let v = match v {
                    TexParam::I(i) => i,
                    TexParam::F(f) => f as i32,
                };
                let v = match v {
                    0x812d | 0x2900 => {
                        warn_once(format!("wrap mode {v:#x}: CLAMP_TO_EDGE"));
                        CLAMP_TO_EDGE
                    }
                    0x8742 => {
                        warn_once("MIRROR_CLAMP_TO_EDGE: CLAMP_TO_EDGE".into());
                        CLAMP_TO_EDGE
                    }
                    v => v,
                };
                Some((pname, TexParam::I(v)))
            }
            0x2800 | 0x2801 | 0x813a | 0x813b | 0x813c | 0x813d | 0x884c | 0x884d => {
                Some((pname, v))
            }
            0x84fe => None, // TEXTURE_MAX_ANISOTROPY: not without the extension
            _ => {
                warn_once(format!("texture parameter {pname:#x} isn't in WebGL2"));
                None
            }
        }
    }

    pub fn read_pixels(
        ctx: &mut Context,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        format: u32,
        ty: u32,
        out: u32,
    ) {
        if format != 0x1908 || ty != UNSIGNED_BYTE || w <= 0 || h <= 0 {
            return warn_once(format!("glReadPixels {format:#x}/{ty:#x}"));
        }
        if let Some(buf) = with(|c, r| c.read_pixels(r, x, y, w, h, out)) {
            // Mesa writes into the client's memory, which faults past the guest memory: here
            // nothing is written (guest::bad_pointer).
            if !crate::guest::write_user(&mut ctx.memory, out, &buf) {
                crate::guest::bad_pointer("glReadPixels", out);
            }
        }
    }

    // ---- Queries.

    pub(super) const EXTENSIONS: &[&str] = &[
        "GL_ARB_direct_state_access",
        "GL_ARB_buffer_storage",
        "GL_ARB_texture_storage",
        "GL_ARB_vertex_attrib_binding",
        "GL_ARB_explicit_attrib_location",
        "GL_ARB_explicit_uniform_location",
        "GL_ARB_shading_language_420pack",
        "GL_ARB_uniform_buffer_object",
        "GL_ARB_sampler_objects",
        "GL_ARB_framebuffer_object",
        "GL_ARB_vertex_array_object",
        "GL_ARB_map_buffer_range",
        "GL_ARB_instanced_arrays",
        "GL_ARB_texture_rg",
        "GL_KHR_debug",
    ];

    pub fn get_string(ctx: &mut Context, name: u32) -> u32 {
        let s = match name {
            0x1f00 => "Theseus",
            0x1f01 => "WebGL2 (OpenGL 4.6 core profile emulation)",
            0x1f02 => "4.6.0 Theseus",
            0x8b8c => "4.60",
            _ => return 0, // GL_EXTENSIONS isn't in the core profile: glGetStringi
        };
        guest_string(ctx, (name, u32::MAX), s)
    }

    pub fn get_stringi(ctx: &mut Context, name: u32, i: u32) -> u32 {
        match (name, EXTENSIONS.get(i as usize)) {
            (0x1f03, Some(e)) => guest_string(ctx, (name, i), e),
            _ => 0,
        }
    }

    /// glGetIntegerv: `get`'s values as integers. Colors, the depth range and the depth clear
    /// value map [-1, 1] onto the whole integer range (GL 4.6, 2.2.2 and the state tables);
    /// other floats are rounded to the nearest integer.
    pub fn get_integers(pname: u32) -> Option<Vec<i32>> {
        Some(
            get(pname)?
                .into_iter()
                .map(|v| to_integer(pname, v))
                .collect(),
        )
    }

    pub fn to_integer(pname: u32, v: f64) -> i32 {
        match pname {
            // COLOR_CLEAR_VALUE, BLEND_COLOR, DEPTH_RANGE, DEPTH_CLEAR_VALUE
            0x0c22 | 0x8005 | 0x0b70 | 0x0b73 => {
                (v.clamp(-1., 1.) * i32::MAX as f64).round() as i32
            }
            _ => v.round() as i32,
        }
    }

    /// glGetIntegerv and friends: the values (as f64), or None for an unknown name.
    pub fn get(pname: u32) -> Option<Vec<f64>> {
        with(|c, _| {
            let tex = |t: u32| c.unit_tex.get(&(c.active_unit, t)).copied().unwrap_or(0);
            Some(match pname {
                0x821b => vec![4.],                           // MAJOR_VERSION
                0x821c => vec![6.],                           // MINOR_VERSION
                0x821d => vec![EXTENSIONS.len() as f64],      // NUM_EXTENSIONS
                0x9126 => vec![1.],                           // CONTEXT_PROFILE_MASK: core
                0x821e => vec![0.],                           // CONTEXT_FLAGS
                0x0d33 | 0x851c | 0x84e8 => vec![8192.],      // MAX_TEXTURE/CUBE/RENDERBUFFER_SIZE
                0x8073 => vec![2048.],                        // MAX_3D_TEXTURE_SIZE
                0x88ff => vec![256.],                         // MAX_ARRAY_TEXTURE_LAYERS
                0x8872 | 0x8b4c => vec![16.],                 // MAX_(VERTEX_)TEXTURE_IMAGE_UNITS
                0x8b4d => vec![31.],                          // MAX_COMBINED_TEXTURE_IMAGE_UNITS
                0x8869 | 0x82da => vec![16.],                 // MAX_VERTEX_ATTRIBS, _BINDINGS
                0x82d9 => vec![2047.],                        // MAX_VERTEX_ATTRIB_RELATIVE_OFFSET
                0x82e5 => vec![255.],                         // MAX_VERTEX_ATTRIB_STRIDE (WebGL)
                0x8a2f | 0x8a2e => vec![24.], // MAX_UNIFORM_BUFFER_BINDINGS, COMBINED
                0x8a2b | 0x8a2d => vec![12.], // MAX_VERTEX/FRAGMENT_UNIFORM_BLOCKS
                0x8a30 => vec![16384.],       // MAX_UNIFORM_BLOCK_SIZE
                0x8a34 => vec![256.],         // UNIFORM_BUFFER_OFFSET_ALIGNMENT
                0x8824 | 0x8cdf => vec![4.],  // MAX_DRAW_BUFFERS, COLOR_ATTACHMENTS
                0x8d57 => vec![4.],           // MAX_SAMPLES
                0x8b4a => vec![1024.],        // MAX_VERTEX_UNIFORM_COMPONENTS
                0x8b49 => vec![896.],         // MAX_FRAGMENT_UNIFORM_COMPONENTS
                0x8dfb => vec![256.],         // MAX_VERTEX_UNIFORM_VECTORS
                0x8dfd => vec![224.],         // MAX_FRAGMENT_UNIFORM_VECTORS
                0x8b4b => vec![60.],          // MAX_VARYING_COMPONENTS
                0x8dfc => vec![15.],          // MAX_VARYING_VECTORS
                0x80e8 | 0x80e9 => vec![(1u32 << 20) as f64], // MAX_ELEMENTS_VERTICES/INDICES
                0x0d3a => vec![8192., 8192.], // MAX_VIEWPORT_DIMS
                0x9143 => vec![1024.],        // MAX_DEBUG_MESSAGE_LENGTH
                0x9144 => vec![0.],           // DEBUG_LOGGED_MESSAGES
                0x82e8 => vec![256.],         // MAX_LABEL_LENGTH
                0x84ff => vec![1.],           // MAX_TEXTURE_MAX_ANISOTROPY
                0x0ba2 => c.viewport.map(|v| v as f64).to_vec(),
                0x0c10 => c.scissor.map(|v| v as f64).to_vec(),
                0x8b8d => vec![c.program as f64], // CURRENT_PROGRAM
                0x85b5 => vec![c.vao as f64],     // VERTEX_ARRAY_BINDING
                0x8894 => vec![*c.bound.get(&ARRAY_BUFFER).unwrap_or(&0) as f64],
                0x8895 => vec![c.vaos.get(&c.vao).map_or(0, |v| v.element) as f64],
                0x8a28 => vec![*c.bound.get(&UNIFORM_BUFFER).unwrap_or(&0) as f64],
                0x88ef => vec![*c.bound.get(&PIXEL_UNPACK_BUFFER).unwrap_or(&0) as f64],
                0x88ed => vec![*c.bound.get(&PIXEL_PACK_BUFFER).unwrap_or(&0) as f64],
                0x8069 => vec![tex(TEXTURE_2D) as f64],
                0x806a => vec![tex(TEXTURE_3D) as f64],
                0x8c1d => vec![tex(TEXTURE_2D_ARRAY) as f64],
                0x8514 => vec![tex(TEXTURE_CUBE_MAP) as f64],
                0x84e0 => vec![(TEXTURE0 + c.active_unit) as f64], // ACTIVE_TEXTURE
                0x8919 => vec![*c.unit_sampler.get(&c.active_unit).unwrap_or(&0) as f64],
                0x8ca6 => vec![c.draw_fb as f64], // (DRAW_)FRAMEBUFFER_BINDING
                0x8caa => vec![c.read_fb as f64], // READ_FRAMEBUFFER_BINDING
                0x8ca7 => vec![c.rb as f64],      // RENDERBUFFER_BINDING
                0x80c9 => vec![c.blend[0] as f64], // BLEND_SRC_RGB
                0x80c8 => vec![c.blend[1] as f64], // BLEND_DST_RGB
                0x80cb => vec![c.blend[2] as f64], // BLEND_SRC_ALPHA
                0x80ca => vec![c.blend[3] as f64], // BLEND_DST_ALPHA
                0x8009 => vec![c.blend[4] as f64], // BLEND_EQUATION_RGB
                0x883d => vec![c.blend[5] as f64], // BLEND_EQUATION_ALPHA
                0x0b40 => vec![0x1b02 as f64, 0x1b02 as f64], // POLYGON_MODE: FILL
                0x0cf5 => vec![c.unpack[0] as f64],
                0x0cf2 => vec![c.unpack[1] as f64],
                0x0d05 => vec![c.pack_alignment as f64],
                0x0b74 => vec![c.depth_func as f64],
                0x0b72 => vec![c.depth_mask as u32 as f64], // DEPTH_WRITEMASK
                0x0c23 => c.color_mask.map(|m| m as u32 as f64).to_vec(),
                0x0b45 => vec![c.cull_face as f64],
                0x0b46 => vec![c.front_face as f64],
                0x0c22 => c.clear_color.map(|v| v as f64).to_vec(),
                0x0b73 => vec![c.clear_depth as f64],
                0x0b70 => c.depth_range.map(|v| v as f64).to_vec(), // DEPTH_RANGE
                0x0b21 => vec![1.],                                 // LINE_WIDTH
                0x846e => vec![1., 1.],                             // ALIASED_LINE_WIDTH_RANGE
                0x0bd0 | 0x0be2 | 0x0b44 | 0x0b71 | 0x8037 | 0x0c11 | 0x0b90 | 0x92e0 | 0x8242
                | 0x884f | 0x8db9 | 0x8f9d | 0x809d => {
                    vec![c.caps.contains(&pname) as u32 as f64]
                }
                _ => return None,
            })
        })
        .or_else(|| {
            warn_once(format!("glGet({pname:#x}): 0"));
            None
        })
    }
}

// ---- Entry points (DSA and modern GL), in the order of the GL spec's chapters.

// Buffers.

#[win32_derive::dllexport]
pub fn glCreateBuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, _| c.new_buffer());
}

#[win32_derive::dllexport]
pub fn glGenBuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, _| c.new_buffer());
}

// Wine: include/wine/wgl.h glDeleteBuffers
#[win32_derive::dllexport]
pub fn glDeleteBuffers(ctx: &mut Context, n: i32, ptr: u32) {
    let mut copies = Vec::new();
    delete(ctx, n, ptr, |c, r, b| {
        copies.push(c.delete_buffer(&r.gl, b))
    });
    // Freed after the GL state is given back.
    for p in copies.into_iter().filter(|&p| p != 0) {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, p);
    }
}

#[win32_derive::dllexport]
pub fn glIsBuffer(_ctx: &mut Context, name: u32) -> bool {
    with(|c, _| c.buffers.contains_key(&name))
}

#[win32_derive::dllexport]
pub fn glBindBuffer(_ctx: &mut Context, target: u32, name: u32) {
    with(|c, _| {
        if target == ELEMENT_ARRAY_BUFFER {
            if let Some(v) = c.vao_mut(u32::MAX) {
                v.element = name;
            }
        }
        if name != 0 && !c.buffers.contains_key(&name) {
            // Names from glGenBuffers exist; GL also takes any unused name.
            c.buffers.insert(name, Default::default());
        }
        c.bound.insert(target, name);
    });
}

#[win32_derive::dllexport]
pub fn glBindBufferBase(_ctx: &mut Context, target: u32, index: u32, name: u32) {
    with(|c, r| c.bind_buffer_indexed(&r.gl, target, index, name, None));
}

#[win32_derive::dllexport]
pub fn glBindBufferRange(
    _ctx: &mut Context,
    target: u32,
    index: u32,
    name: u32,
    offset: i32,
    size: i32,
) {
    with(|c, r| c.bind_buffer_indexed(&r.gl, target, index, name, Some((offset, size))));
}

fn bound_buffer(target: u32) -> u32 {
    with(|c, _| {
        if target == ELEMENT_ARRAY_BUFFER {
            c.vaos.get(&c.vao).map_or(0, |v| v.element)
        } else {
            c.bound.get(&target).copied().unwrap_or(0)
        }
    })
}

fn buffer_data(ctx: &Context, name: u32, size: i32, data: u32, usage: u32) {
    // Mesa (Wine's opengl32 forwards to it) copies `size` bytes of the client's data, which
    // faults past the guest memory: here the buffer is left as it was (guest::bad_pointer).
    let bytes = if data == 0 {
        vec![0; size.max(0) as usize]
    } else {
        match crate::guest::user_bytes(&ctx.memory, data, size.max(0) as usize) {
            Some(b) => b.to_vec(),
            None => {
                crate::guest::bad_pointer("glBufferData", data);
                return;
            }
        }
    };
    with(|c, r| c.buffer_data(&r.gl, name, bytes, usage));
}

#[win32_derive::dllexport]
pub fn glBufferData(ctx: &mut Context, target: u32, size: i32, data: u32, usage: u32) {
    buffer_data(ctx, bound_buffer(target), size, data, usage);
}

#[win32_derive::dllexport]
pub fn glBufferStorage(ctx: &mut Context, target: u32, size: i32, data: u32, flags: u32) {
    buffer_data(ctx, bound_buffer(target), size, data, flags);
}

#[win32_derive::dllexport]
pub fn glNamedBufferData(ctx: &mut Context, name: u32, size: i32, data: u32, usage: u32) {
    buffer_data(ctx, name, size, data, usage);
}

#[win32_derive::dllexport]
pub fn glNamedBufferStorage(ctx: &mut Context, name: u32, size: i32, data: u32, flags: u32) {
    buffer_data(ctx, name, size, data, flags);
}

fn buffer_sub_data(ctx: &Context, name: u32, offset: i32, size: i32, data: u32) {
    if data == 0 || size <= 0 {
        return;
    }
    // (As buffer_data: client data past the guest memory, nothing written.)
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, data, size as usize) else {
        crate::guest::bad_pointer("glBufferSubData", data);
        return;
    };
    with(|c, r| c.buffer_sub_data(&r.gl, name, offset as usize, bytes));
}

#[win32_derive::dllexport]
pub fn glBufferSubData(ctx: &mut Context, target: u32, offset: i32, size: i32, data: u32) {
    buffer_sub_data(ctx, bound_buffer(target), offset, size, data);
}

#[win32_derive::dllexport]
pub fn glNamedBufferSubData(ctx: &mut Context, name: u32, offset: i32, size: i32, data: u32) {
    buffer_sub_data(ctx, name, offset, size, data);
}

#[win32_derive::dllexport]
pub fn glCopyBufferSubData(_ctx: &mut Context, rt: u32, wt: u32, ro: i32, wo: i32, size: i32) {
    let (src, dst) = (bound_buffer(rt), bound_buffer(wt));
    with(|c, r| c.copy_buffer(&r.gl, src, dst, ro as usize, wo as usize, size as usize));
}

#[win32_derive::dllexport]
pub fn glCopyNamedBufferSubData(
    _ctx: &mut Context,
    src: u32,
    dst: u32,
    ro: i32,
    wo: i32,
    size: i32,
) {
    with(|c, r| c.copy_buffer(&r.gl, src, dst, ro as usize, wo as usize, size as usize));
}

fn map(ctx: &mut Context, name: u32, offset: i32, len: i32, access: u32) -> u32 {
    let len = if len < 0 {
        with(|c, _| c.buffers.get(&name).map_or(0, |b| b.data.len() as i32)) - offset
    } else {
        len
    };
    crate::opengl32::GL.with_borrow_mut(|g| {
        let Some(_g) = g.as_mut() else { return 0 };
        CORE.with_borrow_mut(|c| {
            c.as_mut()
                .map_or(0, |c| c.map(ctx, name, offset as u32, len as u32, access))
        })
    })
}

/// glMapBuffer's access (READ_ONLY, WRITE_ONLY, READ_WRITE) as glMapBufferRange's bits.
fn access_bits(access: u32) -> u32 {
    match access {
        0x88b8 => 1,
        0x88b9 => 2,
        _ => 3,
    }
}

#[win32_derive::dllexport]
pub fn glMapBufferRange(ctx: &mut Context, target: u32, offset: i32, len: i32, access: u32) -> u32 {
    map(ctx, bound_buffer(target), offset, len, access)
}

#[win32_derive::dllexport]
pub fn glMapNamedBufferRange(
    ctx: &mut Context,
    name: u32,
    offset: i32,
    len: i32,
    access: u32,
) -> u32 {
    map(ctx, name, offset, len, access)
}

#[win32_derive::dllexport]
pub fn glMapBuffer(ctx: &mut Context, target: u32, access: u32) -> u32 {
    map(ctx, bound_buffer(target), 0, -1, access_bits(access))
}

#[win32_derive::dllexport]
pub fn glMapNamedBuffer(ctx: &mut Context, name: u32, access: u32) -> u32 {
    map(ctx, name, 0, -1, access_bits(access))
}

/// BUFFER_MAP_POINTER of the buffer bound to `target`. The core profile records no GL error
/// (glGetError gives 0): a refused query only writes nothing.
#[win32_derive::dllexport]
pub fn glGetBufferPointerv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let name = bound_buffer(target);
    let pointer = if pname == 0x88bd {
        with(|c, _| c.map_pointer(name))
    } else {
        None
    };
    match pointer {
        Some(p) => crate::gl::exports::write_map_pointer(ctx, "glGetBufferPointerv", params, p),
        None => crate::faked::faked!(
            "opengl32_core",
            "glGetBufferPointerv: a refused query records no GL error"
        ),
    }
}

#[win32_derive::dllexport]
pub fn glUnmapBuffer(ctx: &mut Context, target: u32) -> bool {
    let name = bound_buffer(target);
    with(|c, r| c.unmap(ctx, &r.gl, name))
}

#[win32_derive::dllexport]
pub fn glUnmapNamedBuffer(ctx: &mut Context, name: u32) -> bool {
    with(|c, r| c.unmap(ctx, &r.gl, name))
}

#[win32_derive::dllexport]
pub fn glFlushMappedBufferRange(ctx: &mut Context, target: u32, offset: i32, len: i32) {
    let name = bound_buffer(target);
    with(|c, r| c.flush_mapped(ctx, &r.gl, name, offset as u32, len as u32));
}

#[win32_derive::dllexport]
pub fn glFlushMappedNamedBufferRange(ctx: &mut Context, name: u32, offset: i32, len: i32) {
    with(|c, r| c.flush_mapped(ctx, &r.gl, name, offset as u32, len as u32));
}

// Vertex arrays.

#[win32_derive::dllexport]
pub fn glCreateVertexArrays(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_vao(&r.gl));
}

#[win32_derive::dllexport]
pub fn glGenVertexArrays(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_vao(&r.gl));
}

#[win32_derive::dllexport]
pub fn glDeleteVertexArrays(ctx: &mut Context, n: i32, ptr: u32) {
    delete(ctx, n, ptr, |c, r, v| c.delete_vao(&r.gl, v));
}

#[win32_derive::dllexport]
pub fn glIsVertexArray(_ctx: &mut Context, name: u32) -> bool {
    with(|c, _| name != 0 && c.vaos.contains_key(&name))
}

#[win32_derive::dllexport]
pub fn glBindVertexArray(_ctx: &mut Context, name: u32) {
    with(|c, _| c.bind_vao(name));
}

/// Change a vertex array (`vao` u32::MAX: the bound one).
fn vao(vao: u32, f: impl FnOnce(&mut Vao)) {
    with(|c, _| match c.vao_mut(vao) {
        Some(v) => f(v),
        None => warn_once(format!("unknown vertex array {vao}")),
    });
}

fn attrib(v: &mut Vao, i: u32) -> Option<&mut Attrib> {
    v.attribs.get_mut(i as usize)
}

#[win32_derive::dllexport]
pub fn glEnableVertexAttribArray(_ctx: &mut Context, i: u32) {
    vao(u32::MAX, |v| attrib(v, i).map_or((), |a| a.enabled = true));
}

#[win32_derive::dllexport]
pub fn glDisableVertexAttribArray(_ctx: &mut Context, i: u32) {
    vao(u32::MAX, |v| attrib(v, i).map_or((), |a| a.enabled = false));
}

#[win32_derive::dllexport]
pub fn glEnableVertexArrayAttrib(_ctx: &mut Context, name: u32, i: u32) {
    vao(name, |v| attrib(v, i).map_or((), |a| a.enabled = true));
}

#[win32_derive::dllexport]
pub fn glDisableVertexArrayAttrib(_ctx: &mut Context, name: u32, i: u32) {
    vao(name, |v| attrib(v, i).map_or((), |a| a.enabled = false));
}

/// Bytes of one attribute (for a stride of 0: tightly packed).
fn attrib_bytes(size: i32, ty: u32) -> i32 {
    let s = match ty {
        0x1400 | 0x1401 => 1,
        0x1402 | 0x1403 | 0x140b => 2,
        0x8368 | 0x8d9f => return 4, // packed 2_10_10_10
        _ => 4,
    };
    s * size
}

fn attrib_pointer(i: u32, size: i32, ty: u32, norm: bool, integer: bool, stride: i32, ptr: u32) {
    let buffer = with(|c, _| c.bound.get(&ARRAY_BUFFER).copied().unwrap_or(0));
    if buffer == 0 {
        warn_once(
            "vertex attributes from client memory (no buffer): not in the core profile".into(),
        );
    }
    vao(u32::MAX, |v| {
        if i as usize >= MAX_ATTRIBS {
            return;
        }
        let enabled = v.attribs[i as usize].enabled;
        v.attribs[i as usize] = Attrib {
            enabled,
            size,
            ty,
            normalized: norm,
            integer,
            offset: 0,
            binding: i,
        };
        let stride = if stride == 0 {
            attrib_bytes(size, ty)
        } else {
            stride
        };
        let divisor = v.bindings[i as usize].divisor;
        v.bindings[i as usize] = Binding {
            buffer,
            offset: ptr,
            stride,
            divisor,
        };
    });
}

#[win32_derive::dllexport]
pub fn glVertexAttribPointer(
    _ctx: &mut Context,
    i: u32,
    size: i32,
    ty: u32,
    norm: bool,
    stride: i32,
    ptr: u32,
) {
    attrib_pointer(i, size, ty, norm, false, stride, ptr);
}

#[win32_derive::dllexport]
pub fn glVertexAttribIPointer(
    _ctx: &mut Context,
    i: u32,
    size: i32,
    ty: u32,
    stride: i32,
    ptr: u32,
) {
    attrib_pointer(i, size, ty, false, true, stride, ptr);
}

#[win32_derive::dllexport]
pub fn glVertexAttribDivisor(_ctx: &mut Context, i: u32, divisor: u32) {
    // In GL 4.3's terms: binding i's divisor, and attribute i on binding i.
    vao(u32::MAX, |v| {
        if (i as usize) < MAX_ATTRIBS {
            v.attribs[i as usize].binding = i;
            v.bindings[i as usize].divisor = divisor;
        }
    });
}

fn attrib_format(name: u32, i: u32, size: i32, ty: u32, norm: bool, integer: bool, offset: u32) {
    vao(name, |v| {
        if let Some(a) = attrib(v, i) {
            (a.size, a.ty, a.normalized, a.integer, a.offset) = (size, ty, norm, integer, offset);
        }
    });
}

#[win32_derive::dllexport]
pub fn glVertexArrayAttribFormat(
    _ctx: &mut Context,
    name: u32,
    i: u32,
    size: i32,
    ty: u32,
    norm: bool,
    offset: u32,
) {
    attrib_format(name, i, size, ty, norm, false, offset);
}

#[win32_derive::dllexport]
pub fn glVertexArrayAttribIFormat(
    _ctx: &mut Context,
    name: u32,
    i: u32,
    size: i32,
    ty: u32,
    offset: u32,
) {
    attrib_format(name, i, size, ty, false, true, offset);
}

#[win32_derive::dllexport]
pub fn glVertexAttribFormat(
    _ctx: &mut Context,
    i: u32,
    size: i32,
    ty: u32,
    norm: bool,
    offset: u32,
) {
    attrib_format(u32::MAX, i, size, ty, norm, false, offset);
}

#[win32_derive::dllexport]
pub fn glVertexAttribIFormat(_ctx: &mut Context, i: u32, size: i32, ty: u32, offset: u32) {
    attrib_format(u32::MAX, i, size, ty, false, true, offset);
}

#[win32_derive::dllexport]
pub fn glVertexArrayAttribBinding(_ctx: &mut Context, name: u32, i: u32, binding: u32) {
    vao(name, |v| attrib(v, i).map_or((), |a| a.binding = binding));
}

#[win32_derive::dllexport]
pub fn glVertexAttribBinding(_ctx: &mut Context, i: u32, binding: u32) {
    vao(u32::MAX, |v| {
        attrib(v, i).map_or((), |a| a.binding = binding)
    });
}

fn vertex_buffer(name: u32, binding: u32, buffer: u32, offset: i32, stride: i32) {
    if stride == 0 {
        warn_once("vertex buffer stride 0 (every vertex the same): WebGL packs it".into());
    }
    vao(name, |v| {
        if let Some(b) = v.bindings.get_mut(binding as usize) {
            (b.buffer, b.offset, b.stride) = (buffer, offset as u32, stride);
        }
    });
}

#[win32_derive::dllexport]
pub fn glVertexArrayVertexBuffer(
    _ctx: &mut Context,
    name: u32,
    binding: u32,
    buffer: u32,
    offset: i32,
    stride: i32,
) {
    vertex_buffer(name, binding, buffer, offset, stride);
}

#[win32_derive::dllexport]
pub fn glBindVertexBuffer(_ctx: &mut Context, binding: u32, buffer: u32, offset: i32, stride: i32) {
    vertex_buffer(u32::MAX, binding, buffer, offset, stride);
}

#[win32_derive::dllexport]
pub fn glVertexArrayBindingDivisor(_ctx: &mut Context, name: u32, binding: u32, divisor: u32) {
    vao(name, |v| {
        if let Some(b) = v.bindings.get_mut(binding as usize) {
            b.divisor = divisor;
        }
    });
}

#[win32_derive::dllexport]
pub fn glVertexBindingDivisor(_ctx: &mut Context, binding: u32, divisor: u32) {
    vao(u32::MAX, |v| {
        if let Some(b) = v.bindings.get_mut(binding as usize) {
            b.divisor = divisor;
        }
    });
}

#[win32_derive::dllexport]
pub fn glVertexArrayElementBuffer(_ctx: &mut Context, name: u32, buffer: u32) {
    vao(name, |v| v.element = buffer);
}

// Drawing.

#[win32_derive::dllexport]
pub fn glDrawArraysInstanced(ctx: &mut Context, mode: u32, first: i32, count: i32, n: i32) {
    shared::draw_arrays(ctx, mode, first, count, n);
}

#[win32_derive::dllexport]
pub fn glDrawElementsInstanced(
    ctx: &mut Context,
    mode: u32,
    count: i32,
    ty: u32,
    offset: u32,
    n: i32,
) {
    shared::draw_elements(ctx, mode, count, ty, offset, n);
}

#[win32_derive::dllexport]
pub fn glDrawRangeElements(
    ctx: &mut Context,
    mode: u32,
    start: u32,
    end: u32,
    count: i32,
    ty: u32,
    offset: u32,
) {
    shared::draw_elements(ctx, mode, count, ty, offset, 1);
}

// Textures.

#[win32_derive::dllexport]
pub fn glCreateTextures(ctx: &mut Context, target: u32, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_texture(&r.gl, target));
}

#[win32_derive::dllexport]
pub fn glActiveTexture(_ctx: &mut Context, unit: u32) {
    with(|c, _| c.active_unit = unit.wrapping_sub(TEXTURE0));
}

#[win32_derive::dllexport]
pub fn glBindTextureUnit(_ctx: &mut Context, unit: u32, name: u32) {
    with(|c, r| c.bind_texture(&r.gl, unit, None, name));
}

#[win32_derive::dllexport]
pub fn glTexStorage2D(_ctx: &mut Context, target: u32, levels: i32, ifmt: u32, w: i32, h: i32) {
    with(|c, r| {
        let name = c
            .unit_tex
            .get(&(c.active_unit, target))
            .copied()
            .unwrap_or(0);
        c.tex_storage(&r.gl, name, levels, ifmt, w, h, 1)
    });
}

#[win32_derive::dllexport]
pub fn glTexStorage3D(
    _ctx: &mut Context,
    target: u32,
    levels: i32,
    ifmt: u32,
    w: i32,
    h: i32,
    d: i32,
) {
    with(|c, r| {
        let name = c
            .unit_tex
            .get(&(c.active_unit, target))
            .copied()
            .unwrap_or(0);
        c.tex_storage(&r.gl, name, levels, ifmt, w, h, d)
    });
}

#[win32_derive::dllexport]
pub fn glTextureStorage2D(_ctx: &mut Context, name: u32, levels: i32, ifmt: u32, w: i32, h: i32) {
    with(|c, r| c.tex_storage(&r.gl, name, levels, ifmt, w, h, 1));
}

#[win32_derive::dllexport]
pub fn glTextureStorage3D(
    _ctx: &mut Context,
    name: u32,
    levels: i32,
    ifmt: u32,
    w: i32,
    h: i32,
    d: i32,
) {
    with(|c, r| c.tex_storage(&r.gl, name, levels, ifmt, w, h, d));
}

#[win32_derive::dllexport]
pub fn glTextureSubImage2D(
    ctx: &mut Context,
    name: u32,
    level: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    shared::tex_sub_image(
        ctx,
        Some(name),
        0,
        level,
        (x, y, 0),
        (w, h, 1),
        format,
        ty,
        pixels,
    );
}

#[win32_derive::dllexport]
pub fn glTextureSubImage3D(
    ctx: &mut Context,
    name: u32,
    level: i32,
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    h: i32,
    d: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    shared::tex_sub_image(
        ctx,
        Some(name),
        0,
        level,
        (x, y, z),
        (w, h, d),
        format,
        ty,
        pixels,
    );
}

#[win32_derive::dllexport]
pub fn glTexSubImage3D(
    ctx: &mut Context,
    target: u32,
    level: i32,
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    h: i32,
    d: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    shared::tex_sub_image(
        ctx,
        None,
        target,
        level,
        (x, y, z),
        (w, h, d),
        format,
        ty,
        pixels,
    );
}

#[win32_derive::dllexport]
pub fn glTextureParameteri(_ctx: &mut Context, name: u32, pname: u32, v: i32) {
    shared::tex_parameter(Some(name), 0, pname, shared::TexParam::I(v));
}

#[win32_derive::dllexport]
pub fn glTextureParameterf(_ctx: &mut Context, name: u32, pname: u32, v: f32) {
    shared::tex_parameter(Some(name), 0, pname, shared::TexParam::F(v));
}

#[win32_derive::dllexport]
pub fn glGenerateMipmap(_ctx: &mut Context, target: u32) {
    with(|c, r| {
        let name = c
            .unit_tex
            .get(&(c.active_unit, target))
            .copied()
            .unwrap_or(0);
        c.materialize(&r.gl, name, None);
        if let Some(t) = c.edit_texture(&r.gl, name) {
            unsafe { r.gl.generate_mipmap(t) };
        }
    });
}

#[win32_derive::dllexport]
pub fn glGenerateTextureMipmap(_ctx: &mut Context, name: u32) {
    with(|c, r| {
        c.materialize(&r.gl, name, None);
        if let Some(t) = c.edit_texture(&r.gl, name) {
            unsafe { r.gl.generate_mipmap(t) };
        }
    });
}

// Samplers.

#[win32_derive::dllexport]
pub fn glGenSamplers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_sampler(&r.gl));
}

#[win32_derive::dllexport]
pub fn glCreateSamplers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_sampler(&r.gl));
}

#[win32_derive::dllexport]
pub fn glDeleteSamplers(ctx: &mut Context, n: i32, ptr: u32) {
    delete(ctx, n, ptr, |c, r, s| c.delete_sampler(&r.gl, s));
}

#[win32_derive::dllexport]
pub fn glBindSampler(_ctx: &mut Context, unit: u32, name: u32) {
    with(|c, r| {
        c.unit_sampler.insert(unit, name);
        unsafe { r.gl.bind_sampler(unit, c.sampler(name)) };
    });
}

fn sampler_param(name: u32, pname: u32, v: shared::TexParam) {
    with(|c, r| {
        let Some(s) = c.sampler(name) else { return };
        if let Some((pname, v)) = shared::map_tex_param(pname, v) {
            unsafe {
                match v {
                    shared::TexParam::I(v) => r.gl.sampler_parameter_i32(s, pname, v),
                    shared::TexParam::F(v) => r.gl.sampler_parameter_f32(s, pname, v),
                }
            }
        }
    });
}

#[win32_derive::dllexport]
pub fn glSamplerParameteri(_ctx: &mut Context, name: u32, pname: u32, v: i32) {
    sampler_param(name, pname, shared::TexParam::I(v));
}

#[win32_derive::dllexport]
pub fn glSamplerParameterf(_ctx: &mut Context, name: u32, pname: u32, v: f32) {
    sampler_param(name, pname, shared::TexParam::F(v));
}

// Framebuffers.

#[win32_derive::dllexport]
pub fn glGenFramebuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_fb(&r.gl));
}

#[win32_derive::dllexport]
pub fn glCreateFramebuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_fb(&r.gl));
}

#[win32_derive::dllexport]
pub fn glDeleteFramebuffers(ctx: &mut Context, n: i32, ptr: u32) {
    delete(ctx, n, ptr, |c, r, f| c.delete_fb(&r.gl, f));
}

#[win32_derive::dllexport]
pub fn glBindFramebuffer(_ctx: &mut Context, target: u32, name: u32) {
    with(|c, _| {
        if target != READ_FRAMEBUFFER {
            c.draw_fb = name;
        }
        if target != DRAW_FRAMEBUFFER {
            c.read_fb = name;
        }
    });
}

#[win32_derive::dllexport]
pub fn glNamedFramebufferTexture(
    _ctx: &mut Context,
    fb: u32,
    attachment: u32,
    tex: u32,
    level: i32,
) {
    with(|c, r| c.fb_texture(r, fb, attachment, tex, level, None));
}

#[win32_derive::dllexport]
pub fn glFramebufferTexture2D(
    _ctx: &mut Context,
    target: u32,
    attachment: u32,
    textarget: u32,
    tex: u32,
    level: i32,
) {
    with(|c, r| {
        let fb = if target == READ_FRAMEBUFFER {
            c.read_fb
        } else {
            c.draw_fb
        };
        c.fb_texture(r, fb, attachment, tex, level, Some(textarget))
    });
}

#[win32_derive::dllexport]
pub fn glNamedFramebufferRenderbuffer(
    _ctx: &mut Context,
    fb: u32,
    attachment: u32,
    rbt: u32,
    rb: u32,
) {
    with(|c, r| c.fb_renderbuffer(r, fb, attachment, rb));
}

#[win32_derive::dllexport]
pub fn glFramebufferRenderbuffer(
    _ctx: &mut Context,
    target: u32,
    attachment: u32,
    rbt: u32,
    rb: u32,
) {
    with(|c, r| {
        let fb = if target == READ_FRAMEBUFFER {
            c.read_fb
        } else {
            c.draw_fb
        };
        c.fb_renderbuffer(r, fb, attachment, rb)
    });
}

#[win32_derive::dllexport]
pub fn glCheckFramebufferStatus(_ctx: &mut Context, target: u32) -> u32 {
    with(|c, r| {
        let fb = if target == READ_FRAMEBUFFER {
            c.read_fb
        } else {
            c.draw_fb
        };
        fb_status(c, r, fb)
    })
}

#[win32_derive::dllexport]
pub fn glCheckNamedFramebufferStatus(_ctx: &mut Context, fb: u32, target: u32) -> u32 {
    with(|c, r| fb_status(c, r, fb))
}

/// A framebuffer's status as the attachments make it (Core::fb_status). Natively the driver's
/// answer is compared, so a disagreement on completeness shows in the log (Mesa gives other
/// reasons for some incomplete ones).
fn fb_status(c: &mut Core, r: &Renderer, fb: u32) -> u32 {
    let status = c.fb_status(fb);
    #[cfg(not(target_family = "wasm"))]
    if fb != 0 && c.edit_fb(r, fb) {
        let driver = unsafe { r.gl.check_framebuffer_status(DRAW_FRAMEBUFFER) };
        if (driver == FRAMEBUFFER_COMPLETE) != (status == FRAMEBUFFER_COMPLETE) {
            warn_once(format!(
                "framebuffer {fb}: status {status:#x}, the driver's {driver:#x}"
            ));
        }
    }
    status
}

fn draw_buffers(ctx: &Context, fb: Option<u32>, n: i32, ptr: u32) {
    let bufs = read_u32s(ctx, ptr, n);
    with(|c, r| {
        let fb = fb.unwrap_or(c.draw_fb);
        // Framebuffer 0's back buffer is the renderer's framebuffer's first attachment.
        let bufs: Vec<u32> = bufs
            .iter()
            .map(|&b| if fb == 0 && b != 0 { 0x0405 } else { b })
            .collect();
        if fb == 0 {
            return; // BACK: as it is
        }
        if c.edit_fb(r, fb) {
            unsafe { r.gl.draw_buffers(&bufs) };
        }
    });
}

#[win32_derive::dllexport]
pub fn glDrawBuffers(ctx: &mut Context, n: i32, ptr: u32) {
    draw_buffers(ctx, None, n, ptr);
}

#[win32_derive::dllexport]
pub fn glNamedFramebufferDrawBuffers(ctx: &mut Context, fb: u32, n: i32, ptr: u32) {
    draw_buffers(ctx, Some(fb), n, ptr);
}

#[win32_derive::dllexport]
pub fn glReadBuffer(_ctx: &mut Context, src: u32) {
    with(|c, r| {
        c.sync_fb(r);
        let src = if c.read_fb == 0 && src != 0 {
            0x0405
        } else {
            src
        };
        if c.read_fb != 0 {
            unsafe { r.gl.read_buffer(src) };
        }
    });
}

fn clear_buffer(ctx: &Context, fb: Option<u32>, buffer: u32, draw: i32, kind: u32, ptr: u32) {
    let n = if buffer == COLOR { 4 } else { 1 };
    let v = read_u32s(ctx, ptr, n);
    with(|c, r| {
        let fb = fb.unwrap_or(c.draw_fb);
        if fb == c.draw_fb {
            c.sync_fb(r);
        } else if !c.edit_fb(r, fb) {
            return;
        }
        unsafe {
            match kind {
                0 => {
                    let f: Vec<f32> = v.iter().map(|&x| f32::from_bits(x)).collect();
                    r.gl.clear_buffer_f32_slice(buffer, draw as u32, &f)
                }
                1 => {
                    let i: Vec<i32> = v.iter().map(|&x| x as i32).collect();
                    r.gl.clear_buffer_i32_slice(buffer, draw as u32, &i)
                }
                _ => r.gl.clear_buffer_u32_slice(buffer, draw as u32, &v),
            }
        }
    });
}

#[win32_derive::dllexport]
pub fn glClearBufferfv(ctx: &mut Context, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, None, buffer, draw, 0, v);
}

#[win32_derive::dllexport]
pub fn glClearBufferiv(ctx: &mut Context, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, None, buffer, draw, 1, v);
}

#[win32_derive::dllexport]
pub fn glClearBufferuiv(ctx: &mut Context, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, None, buffer, draw, 2, v);
}

#[win32_derive::dllexport]
pub fn glClearNamedFramebufferfv(ctx: &mut Context, fb: u32, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, Some(fb), buffer, draw, 0, v);
}

#[win32_derive::dllexport]
pub fn glClearNamedFramebufferiv(ctx: &mut Context, fb: u32, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, Some(fb), buffer, draw, 1, v);
}

#[win32_derive::dllexport]
pub fn glClearNamedFramebufferuiv(ctx: &mut Context, fb: u32, buffer: u32, draw: i32, v: u32) {
    clear_buffer(ctx, Some(fb), buffer, draw, 2, v);
}

fn clear_fi(fb: Option<u32>, buffer: u32, draw: i32, depth: f32, stencil: i32) {
    with(|c, r| {
        let fb = fb.unwrap_or(c.draw_fb);
        if fb == c.draw_fb {
            c.sync_fb(r);
        } else if !c.edit_fb(r, fb) {
            return;
        }
        unsafe {
            r.gl.clear_buffer_depth_stencil(buffer, draw as u32, depth, stencil)
        };
    });
}

#[win32_derive::dllexport]
pub fn glClearBufferfi(_ctx: &mut Context, buffer: u32, draw: i32, depth: f32, stencil: i32) {
    clear_fi(None, buffer, draw, depth, stencil);
}

#[win32_derive::dllexport]
pub fn glClearNamedFramebufferfi(
    _ctx: &mut Context,
    fb: u32,
    buffer: u32,
    draw: i32,
    depth: f32,
    stencil: i32,
) {
    clear_fi(Some(fb), buffer, draw, depth, stencil);
}

#[win32_derive::dllexport]
pub fn glClearDepthf(_ctx: &mut Context, d: f32) {
    shared::clear_depth(d as f64);
}

fn blit(read: Option<u32>, draw: Option<u32>, s: [i32; 4], d: [i32; 4], mask: u32, filter: u32) {
    with(|c, r| {
        let (saved_r, saved_d) = (c.read_fb, c.draw_fb);
        c.read_fb = read.unwrap_or(c.read_fb);
        c.draw_fb = draw.unwrap_or(c.draw_fb);
        c.sync_fb(r);
        let k = r.scale() as i32;
        let ks = if c.read_fb == 0 { k } else { 1 };
        let kd = if c.draw_fb == 0 { k } else { 1 };
        unsafe {
            r.gl.blit_framebuffer(
                s[0] * ks,
                s[1] * ks,
                s[2] * ks,
                s[3] * ks,
                d[0] * kd,
                d[1] * kd,
                d[2] * kd,
                d[3] * kd,
                mask,
                filter,
            )
        };
        (c.read_fb, c.draw_fb) = (saved_r, saved_d);
    });
}

#[win32_derive::dllexport]
pub fn glBlitFramebuffer(
    _ctx: &mut Context,
    sx0: i32,
    sy0: i32,
    sx1: i32,
    sy1: i32,
    dx0: i32,
    dy0: i32,
    dx1: i32,
    dy1: i32,
    mask: u32,
    filter: u32,
) {
    blit(
        None,
        None,
        [sx0, sy0, sx1, sy1],
        [dx0, dy0, dx1, dy1],
        mask,
        filter,
    );
}

#[win32_derive::dllexport]
pub fn glBlitNamedFramebuffer(
    _ctx: &mut Context,
    read: u32,
    draw: u32,
    sx0: i32,
    sy0: i32,
    sx1: i32,
    sy1: i32,
    dx0: i32,
    dy0: i32,
    dx1: i32,
    dy1: i32,
    mask: u32,
    filter: u32,
) {
    let (s, d) = ([sx0, sy0, sx1, sy1], [dx0, dy0, dx1, dy1]);
    blit(Some(read), Some(draw), s, d, mask, filter);
}

// Renderbuffers.

#[win32_derive::dllexport]
pub fn glGenRenderbuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_rb(&r.gl));
}

#[win32_derive::dllexport]
pub fn glCreateRenderbuffers(ctx: &mut Context, n: i32, out: u32) {
    make_names(ctx, n, out, |c, r| c.new_rb(&r.gl));
}

#[win32_derive::dllexport]
pub fn glDeleteRenderbuffers(ctx: &mut Context, n: i32, ptr: u32) {
    delete(ctx, n, ptr, |c, r, b| c.delete_rb(&r.gl, b));
}

#[win32_derive::dllexport]
pub fn glBindRenderbuffer(_ctx: &mut Context, target: u32, name: u32) {
    with(|c, _| c.rb = name);
}

#[win32_derive::dllexport]
pub fn glRenderbufferStorage(_ctx: &mut Context, target: u32, ifmt: u32, w: i32, h: i32) {
    with(|c, r| {
        let rb = c.rb;
        c.rb_storage(&r.gl, rb, 0, ifmt, w, h)
    });
}

#[win32_derive::dllexport]
pub fn glRenderbufferStorageMultisample(
    _ctx: &mut Context,
    target: u32,
    samples: i32,
    ifmt: u32,
    w: i32,
    h: i32,
) {
    with(|c, r| {
        let rb = c.rb;
        c.rb_storage(&r.gl, rb, samples, ifmt, w, h)
    });
}

#[win32_derive::dllexport]
pub fn glNamedRenderbufferStorage(_ctx: &mut Context, rb: u32, ifmt: u32, w: i32, h: i32) {
    with(|c, r| c.rb_storage(&r.gl, rb, 0, ifmt, w, h));
}

#[win32_derive::dllexport]
pub fn glNamedRenderbufferStorageMultisample(
    _ctx: &mut Context,
    rb: u32,
    samples: i32,
    ifmt: u32,
    w: i32,
    h: i32,
) {
    with(|c, r| c.rb_storage(&r.gl, rb, samples, ifmt, w, h));
}

// Shaders and programs.

#[win32_derive::dllexport]
pub fn glCreateShader(_ctx: &mut Context, kind: u32) -> u32 {
    with(|c, _| c.new_shader(kind))
}

// Mesa: src/mesa/main/shaderapi.c _mesa_ShaderSource (opengl32's glShaderSource goes to the
// driver)
#[win32_derive::dllexport]
pub fn glShaderSource(ctx: &mut Context, shader: u32, count: i32, strings: u32, lengths: u32) {
    let mut src = String::new();
    for i in 0..count.max(0) as u32 {
        let p = ctx.memory.read::<u32>(strings + 4 * i);
        let len = if lengths != 0 {
            ctx.memory.read::<i32>(lengths + 4 * i)
        } else {
            -1
        };
        if len < 0 {
            src.push_str(&ctx.memory.read_str(p));
        } else {
            // Mesa copies `len` bytes of each string, which faults past the guest memory: here
            // the shader keeps its source (guest::bad_pointer).
            let Some(text) = crate::guest::user_bytes(&ctx.memory, p, len as usize) else {
                crate::guest::bad_pointer("glShaderSource", p);
                return;
            };
            src.push_str(&String::from_utf8_lossy(text));
        }
    }
    with(|c, _| {
        if let Some(s) = c.shaders.get_mut(&shader) {
            s.source = src;
        }
    });
}

#[win32_derive::dllexport]
pub fn glCompileShader(_ctx: &mut Context, shader: u32) {
    with(|c, r| c.compile(&r.gl, shader));
}

#[win32_derive::dllexport]
pub fn glDeleteShader(_ctx: &mut Context, shader: u32) {
    with(|c, r| c.delete_shader(&r.gl, shader));
}

#[win32_derive::dllexport]
pub fn glIsShader(_ctx: &mut Context, shader: u32) -> bool {
    with(|c, _| c.shaders.contains_key(&shader))
}

#[win32_derive::dllexport]
pub fn glGetShaderiv(ctx: &mut Context, shader: u32, pname: u32, out: u32) {
    let v = with(|c, _| {
        let s = c.shaders.get(&shader)?;
        Some(match pname {
            0x8b4f => s.kind as i32,           // SHADER_TYPE
            0x8b80 => s.delete_pending as i32, // DELETE_STATUS
            0x8b81 => s.ok as i32,             // COMPILE_STATUS
            0x8b84 => {
                if s.log.is_empty() {
                    0
                } else {
                    s.log.len() as i32 + 1
                }
            }
            0x8b88 => s.source.len() as i32 + 1, // SHADER_SOURCE_LENGTH
            _ => 0,
        })
    });
    if let Some(v) = v {
        ctx.memory.write::<i32>(out, v);
    }
}

#[win32_derive::dllexport]
pub fn glGetShaderInfoLog(ctx: &mut Context, shader: u32, size: i32, length: u32, out: u32) {
    let log = with(|c, _| {
        c.shaders
            .get(&shader)
            .map(|s| s.log.clone())
            .unwrap_or_default()
    });
    write_str(ctx, &log, size, length, out);
}

#[win32_derive::dllexport]
pub fn glCreateProgram(_ctx: &mut Context) -> u32 {
    with(|c, r| c.new_program(&r.gl))
}

#[win32_derive::dllexport]
pub fn glAttachShader(_ctx: &mut Context, prog: u32, shader: u32) {
    with(|c, r| c.attach(&r.gl, prog, shader, true));
}

#[win32_derive::dllexport]
pub fn glDetachShader(_ctx: &mut Context, prog: u32, shader: u32) {
    with(|c, r| c.attach(&r.gl, prog, shader, false));
}

#[win32_derive::dllexport]
pub fn glBindAttribLocation(ctx: &mut Context, prog: u32, index: u32, name: u32) {
    let name = ctx.memory.read_str(name);
    with(|c, _| c.bind_attrib(prog, index, name));
}

#[win32_derive::dllexport]
pub fn glBindFragDataLocation(ctx: &mut Context, prog: u32, index: u32, name: u32) {
    let name = ctx.memory.read_str(name);
    with(|c, _| c.bind_frag_data(prog, index, name));
}

#[win32_derive::dllexport]
pub fn glLinkProgram(_ctx: &mut Context, prog: u32) {
    with(|c, r| c.link(&r.gl, prog));
}

#[win32_derive::dllexport]
pub fn glValidateProgram(_ctx: &mut Context, prog: u32) {}

#[win32_derive::dllexport]
pub fn glIsProgram(_ctx: &mut Context, prog: u32) -> bool {
    with(|c, _| c.programs.contains_key(&prog))
}

#[win32_derive::dllexport]
pub fn glUseProgram(_ctx: &mut Context, prog: u32) {
    with(|c, _| c.program = prog);
}

#[win32_derive::dllexport]
pub fn glDeleteProgram(_ctx: &mut Context, prog: u32) {
    with(|c, r| c.delete_program(&r.gl, prog));
}

#[win32_derive::dllexport]
pub fn glGetProgramiv(ctx: &mut Context, prog: u32, pname: u32, out: u32) {
    let v = with(|c, _| {
        let p = c.programs.get(&prog)?;
        Some(match pname {
            0x8b80 => 0,               // DELETE_STATUS
            0x8b82 => p.linked as i32, // LINK_STATUS
            0x8b83 => p.linked as i32, // VALIDATE_STATUS
            0x8b84 => {
                if p.log.is_empty() {
                    0
                } else {
                    p.log.len() as i32 + 1
                }
            }
            0x8b85 => p.shaders.len() as i32, // ATTACHED_SHADERS
            0x8b86 => p.uniform_types.len() as i32, // ACTIVE_UNIFORMS
            0x8b87 => p
                .uniform_types
                .iter()
                .map(|u| u.0.len() as i32 + 4)
                .max()
                .unwrap_or(0),
            0x8b89 => p.attribs.len() as i32, // ACTIVE_ATTRIBUTES
            0x8b8a => p
                .attribs
                .keys()
                .map(|k| k.len() as i32 + 1)
                .max()
                .unwrap_or(0),
            0x8a36 => p.blocks.len() as i32, // ACTIVE_UNIFORM_BLOCKS
            0x8a35 => p
                .blocks
                .iter()
                .map(|b| b.0.len() as i32 + 1)
                .max()
                .unwrap_or(0),
            _ => {
                warn_once(format!("glGetProgramiv({pname:#x})"));
                0
            }
        })
    });
    if let Some(v) = v {
        ctx.memory.write::<i32>(out, v);
    }
}

#[win32_derive::dllexport]
pub fn glGetProgramInfoLog(ctx: &mut Context, prog: u32, size: i32, length: u32, out: u32) {
    let log = with(|c, _| {
        c.programs
            .get(&prog)
            .map(|p| p.log.clone())
            .unwrap_or_default()
    });
    write_str(ctx, &log, size, length, out);
}

#[win32_derive::dllexport]
pub fn glGetUniformLocation(ctx: &mut Context, prog: u32, name: u32) -> i32 {
    let name = ctx.memory.read_str(name);
    with(|c, _| {
        let p = c.programs.get(&prog)?;
        if let Some(&(l, _)) = p.uniforms.get(&name) {
            return Some(l);
        }
        // "name[i]" of an array not listed element by element.
        let (base, i) = name.strip_suffix(']')?.rsplit_once('[')?;
        let i: i32 = i.parse().ok()?;
        let &(l, _) = p.uniforms.get(base)?;
        let n = p.uniform_types.iter().find(|u| u.0 == base)?.2 as i32;
        (i < n).then_some(l + i)
    })
    .unwrap_or(-1)
}

#[win32_derive::dllexport]
pub fn glGetAttribLocation(ctx: &mut Context, prog: u32, name: u32) -> i32 {
    let name = ctx.memory.read_str(name);
    with(|c, _| {
        c.programs
            .get(&prog)
            .and_then(|p| p.attribs.get(&name))
            .map(|&l| l as i32)
    })
    .unwrap_or(-1)
}

#[win32_derive::dllexport]
pub fn glGetUniformBlockIndex(ctx: &mut Context, prog: u32, name: u32) -> u32 {
    let name = ctx.memory.read_str(name);
    with(|c, _| {
        c.programs
            .get(&prog)
            .and_then(|p| p.blocks.iter().position(|b| b.0 == name))
            .map(|i| i as u32)
    })
    .unwrap_or(u32::MAX) // INVALID_INDEX
}

/// UNIFORM_BLOCK_BINDING and UNIFORM_BLOCK_DATA_SIZE (std140, as the translation forces).
#[win32_derive::dllexport]
pub fn glGetActiveUniformBlockiv(ctx: &mut Context, prog: u32, index: u32, pname: u32, out: u32) {
    let v = with(|c, _| {
        let b = c.programs.get(&prog)?.blocks.get(index as usize)?;
        Some(match pname {
            0x8a3f => b.1 as i32,           // UNIFORM_BLOCK_BINDING
            0x8a40 => b.2 as i32,           // UNIFORM_BLOCK_DATA_SIZE
            0x8a41 => b.0.len() as i32 + 1, // UNIFORM_BLOCK_NAME_LENGTH
            _ => {
                warn_once(format!("glGetActiveUniformBlockiv({pname:#x})"));
                0
            }
        })
    });
    if let Some(v) = v {
        ctx.memory.write::<i32>(out, v);
    }
}

#[win32_derive::dllexport]
pub fn glUniformBlockBinding(_ctx: &mut Context, prog: u32, index: u32, binding: u32) {
    with(|c, r| c.block_binding(&r.gl, prog, index, binding));
}

// Uniforms: kinds as state.rs numbers them.

fn set_uniform(prog: u32, loc: i32, kind: u32, transpose: bool, words: &[u32]) {
    with(|c, r| c.uniform(&r.gl, prog, loc, kind, transpose, words));
}

/// Words per element of a uniform kind.
fn kind_words(kind: u32) -> i32 {
    match kind {
        0..=11 => (kind % 4 + 1) as i32,
        12 => 4,
        13 => 9,
        _ => 16,
    }
}

fn uniform_v(ctx: &Context, prog: u32, loc: i32, kind: u32, count: i32, transpose: bool, ptr: u32) {
    let w = read_u32s(ctx, ptr, count.max(0) * kind_words(kind));
    set_uniform(prog, loc, kind, transpose, &w);
}

trait Word {
    fn w(self) -> u32;
}
impl Word for f32 {
    fn w(self) -> u32 {
        self.to_bits()
    }
}
impl Word for i32 {
    fn w(self) -> u32 {
        self as u32
    }
}
impl Word for u32 {
    fn w(self) -> u32 {
        self
    }
}
fn word(x: impl Word) -> u32 {
    x.w()
}

#[win32_derive::dllexport]
pub fn glUniform1f(_ctx: &mut Context, loc: i32, x: f32) {
    set_uniform(0, loc, 0, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1f(_ctx: &mut Context, prog: u32, loc: i32, x: f32) {
    set_uniform(prog, loc, 0, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glUniform1fv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 0, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1fv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 0, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform2f(_ctx: &mut Context, loc: i32, x: f32, y: f32) {
    set_uniform(0, loc, 1, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2f(_ctx: &mut Context, prog: u32, loc: i32, x: f32, y: f32) {
    set_uniform(prog, loc, 1, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glUniform2fv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 1, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2fv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 1, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform3f(_ctx: &mut Context, loc: i32, x: f32, y: f32, z: f32) {
    set_uniform(0, loc, 2, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3f(_ctx: &mut Context, prog: u32, loc: i32, x: f32, y: f32, z: f32) {
    set_uniform(prog, loc, 2, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glUniform3fv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 2, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3fv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 2, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform4f(_ctx: &mut Context, loc: i32, x: f32, y: f32, z: f32, w: f32) {
    set_uniform(0, loc, 3, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4f(_ctx: &mut Context, prog: u32, loc: i32, x: f32, y: f32, z: f32, w: f32) {
    set_uniform(prog, loc, 3, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glUniform4fv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 3, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4fv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 3, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform1i(_ctx: &mut Context, loc: i32, x: i32) {
    set_uniform(0, loc, 4, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1i(_ctx: &mut Context, prog: u32, loc: i32, x: i32) {
    set_uniform(prog, loc, 4, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glUniform1iv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 4, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1iv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 4, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform2i(_ctx: &mut Context, loc: i32, x: i32, y: i32) {
    set_uniform(0, loc, 5, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2i(_ctx: &mut Context, prog: u32, loc: i32, x: i32, y: i32) {
    set_uniform(prog, loc, 5, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glUniform2iv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 5, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2iv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 5, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform3i(_ctx: &mut Context, loc: i32, x: i32, y: i32, z: i32) {
    set_uniform(0, loc, 6, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3i(_ctx: &mut Context, prog: u32, loc: i32, x: i32, y: i32, z: i32) {
    set_uniform(prog, loc, 6, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glUniform3iv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 6, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3iv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 6, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform4i(_ctx: &mut Context, loc: i32, x: i32, y: i32, z: i32, w: i32) {
    set_uniform(0, loc, 7, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4i(_ctx: &mut Context, prog: u32, loc: i32, x: i32, y: i32, z: i32, w: i32) {
    set_uniform(prog, loc, 7, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glUniform4iv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 7, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4iv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 7, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform1ui(_ctx: &mut Context, loc: i32, x: u32) {
    set_uniform(0, loc, 8, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1ui(_ctx: &mut Context, prog: u32, loc: i32, x: u32) {
    set_uniform(prog, loc, 8, false, &[word(x)]);
}

#[win32_derive::dllexport]
pub fn glUniform1uiv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 8, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform1uiv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 8, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform2ui(_ctx: &mut Context, loc: i32, x: u32, y: u32) {
    set_uniform(0, loc, 9, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2ui(_ctx: &mut Context, prog: u32, loc: i32, x: u32, y: u32) {
    set_uniform(prog, loc, 9, false, &[word(x), word(y)]);
}

#[win32_derive::dllexport]
pub fn glUniform2uiv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 9, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform2uiv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 9, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform3ui(_ctx: &mut Context, loc: i32, x: u32, y: u32, z: u32) {
    set_uniform(0, loc, 10, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3ui(_ctx: &mut Context, prog: u32, loc: i32, x: u32, y: u32, z: u32) {
    set_uniform(prog, loc, 10, false, &[word(x), word(y), word(z)]);
}

#[win32_derive::dllexport]
pub fn glUniform3uiv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 10, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform3uiv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 10, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniform4ui(_ctx: &mut Context, loc: i32, x: u32, y: u32, z: u32, w: u32) {
    set_uniform(0, loc, 11, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4ui(
    _ctx: &mut Context,
    prog: u32,
    loc: i32,
    x: u32,
    y: u32,
    z: u32,
    w: u32,
) {
    set_uniform(prog, loc, 11, false, &[word(x), word(y), word(z), word(w)]);
}

#[win32_derive::dllexport]
pub fn glUniform4uiv(ctx: &mut Context, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, 0, loc, 11, count, false, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniform4uiv(ctx: &mut Context, prog: u32, loc: i32, count: i32, v: u32) {
    uniform_v(ctx, prog, loc, 11, count, false, v);
}

#[win32_derive::dllexport]
pub fn glUniformMatrix2fv(ctx: &mut Context, loc: i32, count: i32, transpose: bool, v: u32) {
    uniform_v(ctx, 0, loc, 12, count, transpose, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniformMatrix2fv(
    ctx: &mut Context,
    prog: u32,
    loc: i32,
    count: i32,
    transpose: bool,
    v: u32,
) {
    uniform_v(ctx, prog, loc, 12, count, transpose, v);
}

#[win32_derive::dllexport]
pub fn glUniformMatrix3fv(ctx: &mut Context, loc: i32, count: i32, transpose: bool, v: u32) {
    uniform_v(ctx, 0, loc, 13, count, transpose, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniformMatrix3fv(
    ctx: &mut Context,
    prog: u32,
    loc: i32,
    count: i32,
    transpose: bool,
    v: u32,
) {
    uniform_v(ctx, prog, loc, 13, count, transpose, v);
}

#[win32_derive::dllexport]
pub fn glUniformMatrix4fv(ctx: &mut Context, loc: i32, count: i32, transpose: bool, v: u32) {
    uniform_v(ctx, 0, loc, 14, count, transpose, v);
}

#[win32_derive::dllexport]
pub fn glProgramUniformMatrix4fv(
    ctx: &mut Context,
    prog: u32,
    loc: i32,
    count: i32,
    transpose: bool,
    v: u32,
) {
    uniform_v(ctx, prog, loc, 14, count, transpose, v);
}

// Blending and stencil (the GL 1.x ones are opengl32's).

#[win32_derive::dllexport]
pub fn glBlendEquation(_ctx: &mut Context, mode: u32) {
    glBlendEquationSeparate(_ctx, mode, mode);
}

#[win32_derive::dllexport]
pub fn glBlendEquationSeparate(_ctx: &mut Context, rgb: u32, alpha: u32) {
    with(|c, r| {
        c.blend[4] = rgb;
        c.blend[5] = alpha;
        unsafe { r.gl.blend_equation_separate(rgb, alpha) }
    });
}

#[win32_derive::dllexport]
pub fn glBlendFuncSeparate(_ctx: &mut Context, s: u32, d: u32, sa: u32, da: u32) {
    shared::blend_func_separate(s, d, sa, da);
}

// Mesa: src/mesa/main/blend.c _mesa_BlendColor (the colour is context state)
#[win32_derive::dllexport]
pub fn glBlendColor(_ctx: &mut Context, r_: f32, g: f32, b: f32, a: f32) {
    with(|c, r| {
        c.blend_color = [r_, g, b, a];
        unsafe { r.gl.blend_color(r_, g, b, a) }
    });
}

// Mesa: src/mesa/main/stencil.c _mesa_StencilFuncSeparate (per-face context state)
#[win32_derive::dllexport]
pub fn glStencilFuncSeparate(_ctx: &mut Context, face: u32, f: u32, re: i32, m: u32) {
    shared::stencil_func_separate(face, f, re, m);
}

// Mesa: src/mesa/main/stencil.c _mesa_StencilOpSeparate (per-face context state)
#[win32_derive::dllexport]
pub fn glStencilOpSeparate(_ctx: &mut Context, face: u32, a: u32, b: u32, d: u32) {
    shared::stencil_op_separate(face, a, b, d);
}

// Mesa: src/mesa/main/stencil.c _mesa_StencilMaskSeparate (per-face context state)
#[win32_derive::dllexport]
pub fn glStencilMaskSeparate(_ctx: &mut Context, face: u32, m: u32) {
    shared::stencil_mask_separate(face, m);
}

#[win32_derive::dllexport]
pub fn glGetStringi(ctx: &mut Context, name: u32, i: u32) -> u32 {
    shared::get_stringi(ctx, name, i)
}

// Debug output (KHR_debug): accepted, nothing is reported through it (failures are logged).

#[win32_derive::dllexport]
pub fn glDebugMessageCallback(_ctx: &mut Context, callback: u32, user: u32) {}

#[win32_derive::dllexport]
pub fn glDebugMessageControl(
    _ctx: &mut Context,
    source: u32,
    ty: u32,
    severity: u32,
    count: i32,
    ids: u32,
    enabled: bool,
) {
}

#[win32_derive::dllexport]
pub fn glDebugMessageInsert(
    ctx: &mut Context,
    source: u32,
    ty: u32,
    id: u32,
    severity: u32,
    length: i32,
    buf: u32,
) {
    if buf != 0 {
        log::info!("GL debug message: {}", ctx.memory.read_str(buf));
    }
}

#[win32_derive::dllexport]
pub fn glGetDebugMessageLog(
    _ctx: &mut Context,
    count: u32,
    size: i32,
    sources: u32,
    types: u32,
    ids: u32,
    severities: u32,
    lengths: u32,
    log: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn glObjectLabel(_ctx: &mut Context, identifier: u32, name: u32, length: i32, label: u32) {}

#[win32_derive::dllexport]
pub fn glObjectPtrLabel(_ctx: &mut Context, ptr: u32, length: i32, label: u32) {}

#[win32_derive::dllexport]
pub fn glPushDebugGroup(_ctx: &mut Context, source: u32, id: u32, length: i32, message: u32) {}

#[win32_derive::dllexport]
pub fn glPopDebugGroup(_ctx: &mut Context) {}

#[cfg(test)]
mod tests_choose_pixel_format;
#[cfg(test)]
mod tests_mipmap_formats;
