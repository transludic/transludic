//! The compatibility front end's entry points, as GL declares them: GLfloat and GLclampf as
//! f32, GLdouble and GLclampd as f64, everything else (enums, integers, booleans, pointers) as
//! u32. opengl32's exports call these while the front end is the context (super::active), and
//! opengl32_ext's (the extensions wglGetProcAddress hands out) always; both are generated from
//! the GL headers' prototypes (opengl32/compat.rs, opengl32_ext/mod.rs).

#![allow(non_snake_case)]

use super::draw::{ImmVertex, SavedListDraw};
use super::state::*;
use super::{Front, e, with};
use runtime::Context;

fn f4(ctx: &Context, p: u32) -> [f32; 4] {
    std::array::from_fn(|i| ctx.memory.read::<f32>(p + 4 * i as u32))
}

fn m16f(ctx: &Context, p: u32) -> M4 {
    std::array::from_fn(|i| ctx.memory.read::<f32>(p + 4 * i as u32))
}

fn m16d(ctx: &Context, p: u32) -> M4 {
    std::array::from_fn(|i| ctx.memory.read::<f64>(p + 8 * i as u32) as f32)
}

fn put_i32s(ctx: &mut Context, p: u32, v: &[i32]) {
    for (i, x) in v.iter().enumerate() {
        ctx.memory.write::<i32>(p + 4 * i as u32, *x);
    }
}

fn w(f: impl FnOnce(&mut Front)) {
    with(f);
}

// ---- Strings.

const EXTENSIONS: &str = "GL_ARB_multitexture GL_ARB_texture_env_combine GL_EXT_texture_env_combine \
GL_ARB_texture_env_add GL_EXT_texture_env_add GL_ARB_texture_env_dot3 GL_EXT_texture_env_dot3 \
GL_ARB_texture_cube_map GL_EXT_texture_cube_map GL_ARB_texture_compression \
GL_EXT_texture_compression_s3tc GL_ARB_texture_non_power_of_two GL_ARB_vertex_buffer_object \
GL_ARB_vertex_program GL_ARB_fragment_program GL_EXT_stencil_two_side GL_EXT_stencil_wrap \
GL_EXT_texture_filter_anisotropic GL_EXT_texture_edge_clamp GL_SGIS_texture_edge_clamp \
GL_EXT_bgra GL_EXT_blend_color GL_EXT_blend_minmax GL_EXT_blend_subtract \
GL_EXT_blend_func_separate GL_EXT_draw_range_elements GL_EXT_compiled_vertex_array \
GL_ARB_texture_border_clamp GL_ARB_texture_mirrored_repeat GL_EXT_texture_lod_bias";

/// A string the guest keeps: allocated once per text.
fn guest_str(ctx: &mut Context, s: &str) -> u32 {
    static STRS: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());
    let mut v = STRS.lock().unwrap();
    if let Some(e) = v.iter().find(|e| e.0 == s) {
        return e.1;
    }
    let p = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, s.len() as u32 + 1);
    // (The heap's block is guest memory: one outside it is a heap bug; NULL then.)
    if !crate::guest::write_cstr(&mut ctx.memory, p, s.as_bytes()) {
        log::error!("gl: string block {p:#x} isn't guest memory");
        return 0;
    }
    v.push((s.to_string(), p));
    p
}

pub fn glGetString(ctx: &mut Context, name: u32) -> u32 {
    let s = match name {
        0x1F00 => "Theseus".to_string(),
        0x1F01 => "WebGPU (OpenGL compatibility)".to_string(),
        0x1F02 => "1.5.0 Theseus".to_string(),
        0x1F03 => EXTENSIONS.to_string(),
        0x8874 => with(|f| f.prog_error.1.clone()).unwrap_or_default(), // PROGRAM_ERROR_STRING
        _ => return 0,
    };
    guest_str(ctx, &s)
}

pub fn wglGetExtensionsStringARB(ctx: &mut Context, _hdc: u32) -> u32 {
    guest_str(
        ctx,
        "WGL_ARB_extensions_string WGL_EXT_extensions_string WGL_EXT_swap_control",
    )
}

pub fn wglGetExtensionsStringEXT(ctx: &mut Context) -> u32 {
    wglGetExtensionsStringARB(ctx, 0)
}

// Wine: dlls/win32u/opengl.c win32u_wglSwapIntervalEXT;
// dlls/win32u/window.c (win->swap_interval starts at 1; negative intervals are stored as-is).
pub fn wglSwapIntervalEXT(_ctx: &mut Context, interval: u32) -> u32 {
    crate::pace::set_wgl_swap_interval(interval as i32);
    1
}

// Wine: dlls/win32u/opengl.c win32u_wglGetSwapIntervalEXT.
pub fn wglGetSwapIntervalEXT(_ctx: &mut Context) -> u32 {
    crate::pace::wgl_swap_interval() as u32
}

// ---- Queries.

pub fn glGetError(_ctx: &mut Context) -> u32 {
    with(|f| std::mem::take(&mut f.error)).unwrap_or(0)
}

/// Values of a glGet* query, as floats (None: not known).
fn get(f: &Front, pname: u32) -> Option<Vec<f32>> {
    let st = &f.st;
    let b = |x: bool| x as i32 as f32;
    Some(match pname {
        0x0D33 | 0x851C => vec![4096.0], // MAX_TEXTURE_SIZE, MAX_CUBE_MAP_TEXTURE_SIZE
        0x8073 => vec![256.0],           // MAX_3D_TEXTURE_SIZE
        0x84E2 | 0x8871 => vec![8.0],    // MAX_TEXTURE_UNITS, MAX_TEXTURE_COORDS
        0x8872 => vec![16.0],            // MAX_TEXTURE_IMAGE_UNITS
        0x8869 => vec![16.0],            // MAX_VERTEX_ATTRIBS
        0x84FF => vec![16.0],            // MAX_TEXTURE_MAX_ANISOTROPY
        0x84FD => vec![16.0],            // MAX_TEXTURE_LOD_BIAS
        0x80E8 | 0x80E9 => vec![65536.0], // MAX_ELEMENTS_VERTICES/INDICES
        0x0D32 => vec![6.0],             // MAX_CLIP_PLANES
        0x0D35 => vec![super::attrib::MAX_ATTRIB_STACK_DEPTH as f32], // MAX_ATTRIB_STACK_DEPTH
        0x0D36 => vec![MAX_MODELVIEW_STACK_DEPTH as f32], // MAX_MODELVIEW_STACK_DEPTH
        0x0D38 => vec![MAX_PROJECTION_STACK_DEPTH as f32], // MAX_PROJECTION_STACK_DEPTH
        0x0D39 => vec![MAX_TEXTURE_STACK_DEPTH as f32], // MAX_TEXTURE_STACK_DEPTH
        0x0D3B => vec![super::attrib::MAX_CLIENT_ATTRIB_STACK_DEPTH as f32], // MAX_CLIENT_ATTRIB_STACK_DEPTH
        0x0D52..=0x0D55 => vec![8.0],                                        // RED..ALPHA_BITS
        0x0D56 => vec![24.0],                                                // DEPTH_BITS
        0x0D57 => vec![8.0],                                                 // STENCIL_BITS
        0x0D50 => vec![8.0],                                                 // SUBPIXEL_BITS
        0x86A2 => vec![4.0], // NUM_COMPRESSED_TEXTURE_FORMATS
        0x86A3 => vec![
            e::DXT1_RGB as f32,
            e::DXT1_RGBA as f32,
            e::DXT3 as f32,
            e::DXT5 as f32,
        ],
        0x0BA2 => st.viewport.iter().map(|&v| v as f32).collect(),
        0x0C10 => st.scissor.iter().map(|&v| v as f32).collect(),
        0x0BA3 => vec![st.modelview.len() as f32], // MODELVIEW_STACK_DEPTH
        0x0BA4 => vec![st.projection.len() as f32], // PROJECTION_STACK_DEPTH
        0x0BA5 => vec![st.units.get(st.active).map_or(1, |u| u.matrix.len()) as f32], // TEXTURE_STACK_DEPTH
        0x0BB0 => vec![st.attrib_stack.len() as f32], // ATTRIB_STACK_DEPTH
        0x0BB1 => vec![st.client_attrib_stack.len() as f32], // CLIENT_ATTRIB_STACK_DEPTH
        0x0BA6 => st.mv().to_vec(),
        0x0BA7 => st.proj().to_vec(),
        0x0BA8 => st.units[st.active].matrix.last().unwrap().to_vec(),
        0x0BA0 => vec![st.matrix_mode as f32],
        0x84E0 => vec![(0x84C0 + st.active as u32) as f32],
        0x84E1 => vec![(0x84C0 + st.client_active as u32) as f32],
        0x8069 => vec![st.units[st.active].bound[0] as f32],
        0x8514 => vec![st.units[st.active].bound[1] as f32],
        0x806A => vec![st.units[st.active].bound[2] as f32],
        0x8894 => vec![st.array_buffer as f32],
        0x8895 => vec![st.element_buffer as f32],
        0x0CF5 => vec![st.unpack[0] as f32],
        0x0D05 => vec![st.pack_alignment as f32],
        0x864B => vec![f.prog_error.0 as f32], // PROGRAM_ERROR_POSITION
        0x0B70 => st.depth_range.to_vec(),
        0x0B72 => vec![b(st.depth_mask)],
        0x0B74 => vec![st.depth_func as f32],
        0x0C22 => st.clear_color.to_vec(),
        0x0C23 => st.color_mask.iter().map(|&m| b(m)).collect(),
        0x0B00 => st.color.to_vec(),           // CURRENT_COLOR
        0x0B04 => st.raster_color.to_vec(),    // CURRENT_RASTER_COLOR
        0x0B06 => st.raster_texcoord.to_vec(), // CURRENT_RASTER_TEXTURE_COORDS
        0x0B07 => st.raster_pos.to_vec(),      // CURRENT_RASTER_POSITION
        0x0B08 => vec![b(st.raster_valid)],    // CURRENT_RASTER_POSITION_VALID
        0x0B09 => vec![st.raster_distance],    // CURRENT_RASTER_DISTANCE
        0x0D16 => vec![st.pixel_zoom[0]],      // ZOOM_X
        0x0D17 => vec![st.pixel_zoom[1]],      // ZOOM_Y
        0x0B54 => vec![st.shade_model as f32], // SHADE_MODEL
        0x0B03 => st
            .units
            .get(st.active)
            .map_or_else(|| vec![0.0, 0.0, 0.0, 1.0], |u| u.texcoord.to_vec()), // CURRENT_TEXTURE_COORDS
        0x0B30..=0x0B33 => {
            return crate::opengl32::list::get(pname)
                .map(|v| v.into_iter().map(|x| x as f32).collect());
        }
        0x0BE2 => vec![b(st.blend)],
        0x0B71 => vec![b(st.depth_test)],
        0x0B44 => vec![b(st.cull)],
        0x0C11 => vec![b(st.scissor_test)],
        0x0B90 => vec![b(st.stencil_test)],
        0x0BC0 => vec![b(st.alpha_test)],
        0x0B60 => vec![b(st.fog)],
        0x0B62 => vec![st.fog_density],
        0x0B63 => vec![st.fog_start],
        0x0B64 => vec![st.fog_end],
        0x0B65 => vec![st.fog_mode as f32],
        0x0B66 => st.fog_color.to_vec(),
        c @ 0x3000..=0x3005 => vec![b(st.clip_mask & (1u8 << c.saturating_sub(0x3000)) != 0)],
        _ => return None,
    })
}

fn get_values(ctx: &mut Context, pname: u32, out: u32, kind: u8) {
    let v = with(|f| get(f, pname)).flatten();
    let v = match v {
        Some(v) => v,
        None => {
            with(|f| f.warn(format!("glGet({pname:#x}): 0")));
            vec![0.0]
        }
    };
    for (i, x) in v.iter().enumerate() {
        let i = i as u32;
        match kind {
            0 => ctx.memory.write::<i32>(out + 4 * i, *x as i64 as i32),
            1 => ctx.memory.write::<f32>(out + 4 * i, *x),
            2 => ctx.memory.write::<f64>(out + 8 * i, *x as f64),
            _ => ctx.memory.write::<u8>(out + i, (*x != 0.0) as u8),
        }
    }
}

pub fn glGetIntegerv(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 0)
}
pub fn glGetFloatv(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 1)
}
pub fn glGetDoublev(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 2)
}
pub fn glGetBooleanv(ctx: &mut Context, pname: u32, params: u32) {
    get_values(ctx, pname, params, 3)
}

pub fn glIsEnabled(_ctx: &mut Context, cap: u32) -> u32 {
    with(|f| is_cap(f, cap)).unwrap_or(false) as u32
}

/// glIsEnabled: the enables set_cap keeps, and the client arrays.
fn is_cap(f: &mut Front, cap: u32) -> bool {
    let st = &mut f.st;
    let u = st.active;
    match cap {
        0x0BE2 => st.blend,
        0x0B71 => st.depth_test,
        0x0B44 => st.cull,
        0x0BC0 => st.alpha_test,
        0x0B60 => st.fog,
        0x0C11 => st.scissor_test,
        0x0B90 => st.stencil_test,
        0x8910 => st.stencil_two_side,
        0x8037 => st.offset_fill,
        0x8620 => st.vertex_program,
        0x8804 => st.fragment_program,
        0x8890 => st.depth_bounds_test,
        e::TEXTURE_2D => st.units[u].enabled[0],
        e::TEXTURE_CUBE_MAP => st.units[u].enabled[1],
        e::TEXTURE_3D => st.units[u].enabled[2],
        0x0C60..=0x0C63 => st.units[u].texgen[(cap - 0x0C60) as usize].enabled,
        0x3000..=0x3005 => st.clip_mask & (1u8 << cap.saturating_sub(0x3000)) != 0,
        0x8074..=0x8078 => client_array(st, cap).is_some_and(|a| a.enabled),
        _ => st.other_caps.contains(&cap),
    }
}

// ---- Enables.

fn set_cap(f: &mut Front, cap: u32, on: bool) {
    let st = &mut f.st;
    let u = st.active;
    match cap {
        0x0BE2 => st.blend = on,
        0x0B71 => st.depth_test = on,
        0x0B44 => st.cull = on,
        0x0BC0 => st.alpha_test = on,
        0x0B60 => st.fog = on,
        0x0C11 => st.scissor_test = on,
        0x0B90 => st.stencil_test = on,
        0x8910 => st.stencil_two_side = on,
        0x8037 => st.offset_fill = on,
        0x8620 => st.vertex_program = on,
        0x8804 => st.fragment_program = on,
        0x8890 => st.depth_bounds_test = on,
        e::TEXTURE_2D => st.units[u].enabled[0] = on,
        e::TEXTURE_CUBE_MAP => st.units[u].enabled[1] = on,
        e::TEXTURE_3D => st.units[u].enabled[2] = on,
        0x0C60..=0x0C63 => st.units[u].texgen[(cap - 0x0C60) as usize].enabled = on,
        0x3000..=0x3005 => {
            let bit = 1u8 << cap.saturating_sub(0x3000);
            if on {
                st.clip_mask |= bit;
            } else {
                st.clip_mask &= !bit;
            }
        }
        // Lighting, dither, smoothing, normalize...: not modelled, but kept for glIsEnabled.
        _ => {
            if on {
                st.other_caps.insert(cap);
            } else {
                st.other_caps.remove(&cap);
            }
        }
    }
}

pub fn glEnable(_ctx: &mut Context, cap: u32) {
    w(|f| set_cap(f, cap, true))
}
pub fn glDisable(_ctx: &mut Context, cap: u32) {
    w(|f| set_cap(f, cap, false))
}

// ---- Attribute stacks (GL 1.5 spec 6.1.15; Mesa: main/attrib.c).

/// Mesa: main/attrib.c _mesa_PushAttrib (GL 1.5 spec 6.1.15).
pub fn glPushAttrib(_ctx: &mut Context, mask: u32) {
    let list_base = crate::opengl32::list::base();
    w(|f| f.push_attrib(mask, list_base));
}

/// Mesa: main/attrib.c _mesa_PopAttrib (GL 1.5 spec 6.1.15).
pub fn glPopAttrib(_ctx: &mut Context) {
    let restored_list_base = with(|f| f.pop_attrib()).flatten();
    if let Some(base) = restored_list_base {
        crate::opengl32::list::set_base(base);
    }
}

/// Mesa: main/attrib.c _mesa_PushClientAttrib (GL 1.5 spec 6.1.15).
pub fn glPushClientAttrib(_ctx: &mut Context, mask: u32) {
    w(|f| {
        if f.st.client_attrib_stack.len() >= super::attrib::MAX_CLIENT_ATTRIB_STACK_DEPTH {
            f.set_error(0x0503); // GL_STACK_OVERFLOW
            return;
        }
        let saved = super::attrib::SavedClientAttrib::capture(&f.st, mask);
        f.st.client_attrib_stack.push(saved);
    });
}

/// Mesa: main/attrib.c _mesa_PopClientAttrib (GL 1.5 spec 6.1.15).
pub fn glPopClientAttrib(_ctx: &mut Context) {
    w(|f| match f.st.client_attrib_stack.pop() {
        Some(saved) => saved.restore(&mut f.st),
        None => f.set_error(0x0504), // GL_STACK_UNDERFLOW
    });
}

fn client_array(st: &mut GlState, array: u32) -> Option<&mut Array> {
    let u = st.client_active;
    Some(match array {
        0x8074 => &mut st.vertex,
        0x8075 => &mut st.normal_array,
        0x8076 => &mut st.color_array,
        0x8078 => &mut st.texcoord[u],
        _ => return None,
    })
}

pub fn glEnableClientState(_ctx: &mut Context, array: u32) {
    w(|f| {
        if let Some(a) = client_array(&mut f.st, array) {
            a.enabled = true
        }
    })
}
pub fn glDisableClientState(_ctx: &mut Context, array: u32) {
    w(|f| {
        if let Some(a) = client_array(&mut f.st, array) {
            a.enabled = false
        }
    })
}

// ---- Fragment and raster state.

pub fn glBlendFunc(_ctx: &mut Context, sfactor: u32, dfactor: u32) {
    w(|f| {
        f.st.blend_src = [sfactor; 2];
        f.st.blend_dst = [dfactor; 2];
    })
}
pub fn glBlendFuncSeparateEXT(_ctx: &mut Context, sr: u32, dr: u32, sa: u32, da: u32) {
    w(|f| {
        f.st.blend_src = [sr, sa];
        f.st.blend_dst = [dr, da];
    })
}
pub fn glBlendEquationEXT(_ctx: &mut Context, mode: u32) {
    w(|f| f.st.blend_eq = [mode; 2])
}
pub fn glBlendColorEXT(_ctx: &mut Context, r: f32, g: f32, b: f32, a: f32) {
    w(|f| f.st.blend_color = [r, g, b, a])
}
pub fn glDepthFunc(_ctx: &mut Context, func: u32) {
    w(|f| f.st.depth_func = func)
}
pub fn glDepthMask(_ctx: &mut Context, flag: u32) {
    w(|f| f.st.depth_mask = flag & 0xff != 0)
}
pub fn glDepthRange(_ctx: &mut Context, n: f64, far: f64) {
    w(|f| f.st.depth_range = [n as f32, far as f32])
}
pub fn glColorMask(_ctx: &mut Context, r: u32, g: u32, b: u32, a: u32) {
    w(|f| f.st.color_mask = [r, g, b, a].map(|x| x & 0xff != 0))
}
pub fn glCullFace(_ctx: &mut Context, mode: u32) {
    w(|f| f.st.cull_face = mode)
}
pub fn glFrontFace(_ctx: &mut Context, mode: u32) {
    w(|f| f.st.front_face = mode)
}
// Mesa: main/blend.c _mesa_AlphaFunc: a func outside GL_NEVER..GL_ALWAYS is GL_INVALID_ENUM.
pub fn glAlphaFunc(_ctx: &mut Context, func: u32, r: f32) {
    w(|f| {
        if !(0x0200..=0x0207).contains(&func) {
            return f.set_error(0x0500);
        }
        f.st.alpha_func = func;
        f.st.alpha_ref = r;
    })
}
/// OpenGL 1.1 spec 3.9 / Mesa: main/fog.c _mesa_Fogfv.
pub fn fog_values(pname: u32, v: &[f32]) {
    const GL_FOG_INDEX: u32 = 0x0B61;
    const GL_FOG_DENSITY: u32 = 0x0B62;
    const GL_FOG_START: u32 = 0x0B63;
    const GL_FOG_END: u32 = 0x0B64;
    const GL_FOG_MODE: u32 = 0x0B65;
    const GL_FOG_COLOR: u32 = 0x0B66;
    const GL_FOG_COORD_SRC: u32 = 0x8450;
    const GL_FOG_COORD: u32 = 0x8451;
    const GL_FRAGMENT_DEPTH: u32 = 0x8452;
    let Some(&x) = v.first() else { return };
    w(|f| match pname {
        GL_FOG_MODE => match x as u32 {
            m @ (0x2601 | 0x0800 | 0x0801) => f.st.fog_mode = m,
            _ => f.set_error(0x0500), // GL_INVALID_ENUM
        },
        GL_FOG_DENSITY if x >= 0.0 => f.st.fog_density = x,
        GL_FOG_DENSITY => f.set_error(0x0501), // GL_INVALID_VALUE
        GL_FOG_START => f.st.fog_start = x,
        GL_FOG_END => f.st.fog_end = x,
        GL_FOG_COLOR => {
            if let [r, g, b, a, ..] = *v {
                f.st.fog_color = [r, g, b, a].map(|c| c.clamp(0.0, 1.0));
            }
        }
        GL_FOG_COORD_SRC => match x as u32 {
            GL_FRAGMENT_DEPTH => {}
            GL_FOG_COORD => crate::faked::faked!(
                "gl",
                "glFog GL_FOG_COORDINATE source ignored: fog from fragment depth"
            ),
            _ => f.set_error(0x0500), // GL_INVALID_ENUM (K31)
        },
        GL_FOG_INDEX => crate::faked::faked!("gl", "glFog GL_FOG_INDEX ignored: RGBA mode only"),
        _ => f.set_error(0x0500), // GL_INVALID_ENUM
    });
}
/// OpenGL 1.1 spec 2.11 / Mesa: main/clip.c _mesa_ClipPlane.
pub fn clip_plane(plane: u32, eq: [f64; 4]) {
    let i = plane.wrapping_sub(0x3000);
    if i >= 6 {
        return w(|f| f.set_error(0x0500)); // GL_INVALID_ENUM
    }
    w(|f| {
        let inv = inverse(f.st.mv()).map(|x| x as f64);
        let e: [f64; 4] = std::array::from_fn(|j| {
            (0..4)
                .map(|k| {
                    eq.get(k).copied().unwrap_or(0.0)
                        * inv
                            .get(j.wrapping_mul(4).wrapping_add(k))
                            .copied()
                            .unwrap_or(0.0)
                })
                .sum()
        });
        if let Some(slot) = f.st.clip_planes.get_mut(i as usize) {
            *slot = e;
        }
    });
}

/// OpenGL 1.1 spec 6.1.11 / Mesa: main/clip.c _mesa_GetClipPlane.
pub fn get_clip_plane(ctx: &mut Context, plane: u32, equation: u32) {
    let i = plane.wrapping_sub(0x3000);
    if i >= 6 {
        return w(|f| f.set_error(0x0500)); // GL_INVALID_ENUM
    }
    let e = with(|f| f.st.clip_planes.get(i as usize).copied())
        .flatten()
        .unwrap_or([0.0; 4]);
    for (k, x) in e.iter().enumerate() {
        ctx.memory
            .write::<f64>(equation.wrapping_add((k as u32).wrapping_mul(8)), *x);
    }
}

pub fn glPolygonOffset(_ctx: &mut Context, factor: f32, units: f32) {
    w(|f| f.st.offset = [factor, units])
}
pub fn glPolygonMode(_ctx: &mut Context, _face: u32, mode: u32) {
    if mode != 0x1B02 {
        crate::faked::faked!(
            "gl",
            "glPolygonMode non-GL_FILL mode ignored on compat: lines and points draw filled"
        );
    }
    w(|f| f.st.polygon_mode = mode)
}
pub fn glViewport(_ctx: &mut Context, x: u32, y: u32, width: u32, height: u32) {
    w(|f| f.st.viewport = [x as i32, y as i32, width as i32, height as i32])
}
pub fn glScissor(_ctx: &mut Context, x: u32, y: u32, width: u32, height: u32) {
    w(|f| f.st.scissor = [x as i32, y as i32, width as i32, height as i32])
}
pub fn glClearColor(_ctx: &mut Context, r: f32, g: f32, b: f32, a: f32) {
    w(|f| f.st.clear_color = [r, g, b, a])
}
pub fn glClearDepth(_ctx: &mut Context, d: f64) {
    w(|f| f.st.clear_depth = d as f32)
}
pub fn glClearStencil(_ctx: &mut Context, s: u32) {
    w(|f| f.st.clear_stencil = s as i32)
}
pub fn glClear(_ctx: &mut Context, mask: u32) {
    w(|f| f.clear(mask))
}

/// glStencil* change the active face's state (EXT_stencil_two_side's glActiveStencilFaceEXT;
/// the front face unless it was set to the back).
pub fn glStencilFunc(_ctx: &mut Context, func: u32, r: u32, mask: u32) {
    w(|f| {
        let s = &mut f.st.stencil[f.st.stencil_face];
        s.func = func;
        s.reference = r as i32;
        s.mask = mask;
    })
}
pub fn glStencilOp(_ctx: &mut Context, fail: u32, zfail: u32, zpass: u32) {
    w(|f| {
        let s = &mut f.st.stencil[f.st.stencil_face];
        s.fail = fail;
        s.zfail = zfail;
        s.zpass = zpass;
    })
}
pub fn glStencilMask(_ctx: &mut Context, mask: u32) {
    w(|f| f.st.stencil[f.st.stencil_face].write_mask = mask)
}
pub fn glActiveStencilFaceEXT(_ctx: &mut Context, face: u32) {
    w(|f| f.st.stencil_face = (face == 0x0405) as usize)
}

// ---- Matrices.

pub fn glMatrixMode(_ctx: &mut Context, mode: u32) {
    w(|f| f.st.matrix_mode = mode)
}
/// Apply a pre-read column-major matrix (used by opengl32::front::matrix_cmd for display lists).
/// Mesa: main/matrix.c _mesa_LoadMatrixf / _mesa_MultMatrixf.
pub fn matrix_cmd(m: M4, load: bool) {
    w(|f| {
        if load {
            *f.st.top() = m;
        } else {
            mult(f, &m);
        }
    })
}
pub fn glLoadIdentity(_ctx: &mut Context) {
    w(|f| *f.st.top() = IDENTITY)
}
pub fn glLoadMatrixf(ctx: &mut Context, m: u32) {
    let m = m16f(ctx, m);
    w(|f| *f.st.top() = m)
}
pub fn glLoadMatrixd(ctx: &mut Context, m: u32) {
    let m = m16d(ctx, m);
    w(|f| *f.st.top() = m)
}
fn mult(f: &mut Front, m: &M4) {
    let t = f.st.top();
    *t = mul(t, m);
}
pub fn glMultMatrixf(ctx: &mut Context, m: u32) {
    let m = m16f(ctx, m);
    w(|f| mult(f, &m))
}
pub fn glMultMatrixd(ctx: &mut Context, m: u32) {
    let m = m16d(ctx, m);
    w(|f| mult(f, &m))
}
/// OpenGL 1.1 spec 2.10.2 / Mesa: main/matrix.c _mesa_PushMatrix.
pub fn glPushMatrix(_ctx: &mut Context) {
    w(|f| {
        let max = f.st.max_stack_depth();
        let s = f.st.stack();
        if s.len() < max {
            if let Some(&t) = s.last() {
                s.push(t);
            }
        } else {
            f.set_error(0x0503); // GL_STACK_OVERFLOW
        }
    })
}
/// OpenGL 1.1 spec 2.10.2 / Mesa: main/matrix.c _mesa_PopMatrix.
pub fn glPopMatrix(_ctx: &mut Context) {
    w(|f| {
        let s = f.st.stack();
        if s.len() > 1 {
            s.pop();
        } else {
            f.set_error(0x0504); // GL_STACK_UNDERFLOW
        }
    })
}
pub fn glOrtho(_ctx: &mut Context, l: f64, r: f64, b: f64, t: f64, n: f64, fa: f64) {
    let (l, r, b, t, n, fa) = (l as f32, r as f32, b as f32, t as f32, n as f32, fa as f32);
    let mut m = IDENTITY;
    m[0] = 2.0 / (r - l);
    m[5] = 2.0 / (t - b);
    m[10] = -2.0 / (fa - n);
    m[12] = -(r + l) / (r - l);
    m[13] = -(t + b) / (t - b);
    m[14] = -(fa + n) / (fa - n);
    w(|f| mult(f, &m))
}
pub fn glFrustum(_ctx: &mut Context, l: f64, r: f64, b: f64, t: f64, n: f64, fa: f64) {
    let (l, r, b, t, n, fa) = (l as f32, r as f32, b as f32, t as f32, n as f32, fa as f32);
    let mut m = [0.0; 16];
    m[0] = 2.0 * n / (r - l);
    m[5] = 2.0 * n / (t - b);
    m[8] = (r + l) / (r - l);
    m[9] = (t + b) / (t - b);
    m[10] = -(fa + n) / (fa - n);
    m[11] = -1.0;
    m[14] = -2.0 * fa * n / (fa - n);
    w(|f| mult(f, &m))
}
pub fn glTranslatef(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    let mut m = IDENTITY;
    m[12] = x;
    m[13] = y;
    m[14] = z;
    w(|f| mult(f, &m))
}
pub fn glTranslated(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glTranslatef(ctx, x as f32, y as f32, z as f32)
}
pub fn glScalef(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    let mut m = IDENTITY;
    m[0] = x;
    m[5] = y;
    m[10] = z;
    w(|f| mult(f, &m))
}
pub fn glScaled(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glScalef(ctx, x as f32, y as f32, z as f32)
}
pub fn glRotatef(_ctx: &mut Context, angle: f32, x: f32, y: f32, z: f32) {
    let len = (x * x + y * y + z * z).sqrt();
    if len == 0.0 {
        return;
    }
    let (x, y, z) = (x / len, y / len, z / len);
    let (s, c) = angle.to_radians().sin_cos();
    let t = 1.0 - c;
    let m = [
        x * x * t + c,
        y * x * t + z * s,
        x * z * t - y * s,
        0.0,
        x * y * t - z * s,
        y * y * t + c,
        y * z * t + x * s,
        0.0,
        x * z * t + y * s,
        y * z * t - x * s,
        z * z * t + c,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    w(|f| mult(f, &m))
}
pub fn glRotated(ctx: &mut Context, a: f64, x: f64, y: f64, z: f64) {
    glRotatef(ctx, a as f32, x as f32, y as f32, z as f32)
}

// ---- Current values and immediate mode.

fn imm_vertex(f: &mut Front, p: [f32; 4]) {
    let st = &f.st;
    if let Some((_, v)) = f.imm.as_mut() {
        let mut x: ImmVertex = [0.0; 4 + 4 + 4 + 4 * UNITS];
        x[0..4].copy_from_slice(&p);
        x[4..8].copy_from_slice(&st.color);
        x[8..11].copy_from_slice(&st.normal);
        x[11] = 1.0;
        for u in 0..UNITS {
            x[12 + 4 * u..16 + 4 * u].copy_from_slice(&st.units[u].texcoord);
        }
        v.push(x);
    }
}

pub fn glBegin(_ctx: &mut Context, mode: u32) {
    w(|f| f.imm = Some((mode, Vec::new())))
}
pub fn glEnd(ctx: &mut Context) {
    w(|f| f.end_immediate(&ctx.memory))
}
pub fn glVertex2f(_ctx: &mut Context, x: f32, y: f32) {
    w(|f| imm_vertex(f, [x, y, 0.0, 1.0]))
}
pub fn glVertex3f(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    w(|f| imm_vertex(f, [x, y, z, 1.0]))
}
pub fn glVertex4f(_ctx: &mut Context, x: f32, y: f32, z: f32, ww: f32) {
    w(|f| imm_vertex(f, [x, y, z, ww]))
}
pub fn glVertex2fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| imm_vertex(f, [v[0], v[1], 0.0, 1.0]))
}
pub fn glVertex3fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| imm_vertex(f, [v[0], v[1], v[2], 1.0]))
}
pub fn glVertex4fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| imm_vertex(f, v))
}
pub fn glVertex2i(_ctx: &mut Context, x: u32, y: u32) {
    w(|f| imm_vertex(f, [x as i32 as f32, y as i32 as f32, 0.0, 1.0]))
}
pub fn glVertex3d(_ctx: &mut Context, x: f64, y: f64, z: f64) {
    w(|f| imm_vertex(f, [x as f32, y as f32, z as f32, 1.0]))
}
pub fn glColor3f(_ctx: &mut Context, r: f32, g: f32, b: f32) {
    w(|f| f.st.color = [r, g, b, 1.0])
}
pub fn glColor4f(_ctx: &mut Context, r: f32, g: f32, b: f32, a: f32) {
    w(|f| f.st.color = [r, g, b, a])
}
pub fn glColor3fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.color = [v[0], v[1], v[2], 1.0])
}
pub fn glColor4fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.color = v)
}
pub fn glColor3ub(_ctx: &mut Context, r: u32, g: u32, b: u32) {
    let c = |x: u32| (x & 0xff) as f32 / 255.0;
    w(|f| f.st.color = [c(r), c(g), c(b), 1.0])
}
pub fn glColor4ub(_ctx: &mut Context, r: u32, g: u32, b: u32, a: u32) {
    let c = |x: u32| (x & 0xff) as f32 / 255.0;
    w(|f| f.st.color = [c(r), c(g), c(b), c(a)])
}
pub fn glColor3ubv(ctx: &mut Context, v: u32) {
    let b: [u8; 3] = std::array::from_fn(|i| ctx.memory.read::<u8>(v + i as u32));
    w(|f| {
        f.st.color = [
            b[0] as f32 / 255.0,
            b[1] as f32 / 255.0,
            b[2] as f32 / 255.0,
            1.0,
        ]
    })
}
pub fn glColor4ubv(ctx: &mut Context, v: u32) {
    let b: [u8; 4] = std::array::from_fn(|i| ctx.memory.read::<u8>(v + i as u32));
    w(|f| f.st.color = b.map(|x| x as f32 / 255.0))
}
pub fn glNormal3f(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    w(|f| f.st.normal = [x, y, z])
}
pub fn glNormal3fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.normal = [v[0], v[1], v[2]])
}
pub fn glTexCoord2f(_ctx: &mut Context, s: f32, t: f32) {
    w(|f| f.st.units[0].texcoord = [s, t, 0.0, 1.0])
}
pub fn glTexCoord2fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.units[0].texcoord = [v[0], v[1], 0.0, 1.0])
}
pub fn glTexCoord3f(_ctx: &mut Context, s: f32, t: f32, r: f32) {
    w(|f| f.st.units[0].texcoord = [s, t, r, 1.0])
}
pub fn glTexCoord3fv(ctx: &mut Context, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.units[0].texcoord = [v[0], v[1], v[2], 1.0])
}
pub fn glTexCoord4f(_ctx: &mut Context, s: f32, t: f32, r: f32, q: f32) {
    w(|f| f.st.units[0].texcoord = [s, t, r, q])
}
fn unit_of(target: u32) -> usize {
    (target.wrapping_sub(0x84C0) as usize).min(UNITS - 1)
}
fn set_multi_texcoord(target: u32, tc: [f32; 4]) {
    w(|f| {
        if let Some(u) = f.st.units.get_mut(unit_of(target)) {
            u.texcoord = tc;
        }
    });
}
fn read_f32s<const N: usize>(ctx: &Context, p: u32) -> [f32; N] {
    std::array::from_fn(|i| {
        ctx.memory
            .read::<f32>(p.wrapping_add((i as u32).wrapping_mul(4)))
    })
}
fn read_f64s<const N: usize>(ctx: &Context, p: u32) -> [f32; N] {
    std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(p.wrapping_add((i as u32).wrapping_mul(8))) as f32
    })
}
fn read_i32s<const N: usize>(ctx: &Context, p: u32) -> [f32; N] {
    std::array::from_fn(|i| {
        ctx.memory
            .read::<i32>(p.wrapping_add((i as u32).wrapping_mul(4))) as f32
    })
}
fn read_i16s<const N: usize>(ctx: &Context, p: u32) -> [f32; N] {
    std::array::from_fn(|i| {
        ctx.memory
            .read::<i16>(p.wrapping_add((i as u32).wrapping_mul(2))) as f32
    })
}
/// Mesa: main/vtxfmt.c MultiTexCoord1fARB (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1fARB(_ctx: &mut Context, target: u32, s: f32) {
    set_multi_texcoord(target, [s, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1fvARB (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1fvARB(ctx: &mut Context, target: u32, v: u32) {
    let [s] = read_f32s::<1>(ctx, v);
    set_multi_texcoord(target, [s, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1d (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1d(_ctx: &mut Context, target: u32, s: f64) {
    set_multi_texcoord(target, [s as f32, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1dv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1dv(ctx: &mut Context, target: u32, v: u32) {
    let [s] = read_f64s::<1>(ctx, v);
    set_multi_texcoord(target, [s, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1i (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1i(_ctx: &mut Context, target: u32, s: u32) {
    set_multi_texcoord(target, [s as i32 as f32, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1iv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1iv(ctx: &mut Context, target: u32, v: u32) {
    let [s] = read_i32s::<1>(ctx, v);
    set_multi_texcoord(target, [s, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1s (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1s(_ctx: &mut Context, target: u32, s: u32) {
    set_multi_texcoord(target, [s as u16 as i16 as f32, 0.0, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord1sv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord1sv(ctx: &mut Context, target: u32, v: u32) {
    let [s] = read_i16s::<1>(ctx, v);
    set_multi_texcoord(target, [s, 0.0, 0.0, 1.0]);
}
pub fn glMultiTexCoord2fARB(_ctx: &mut Context, target: u32, s: f32, t: f32) {
    w(|f| f.st.units[unit_of(target)].texcoord = [s, t, 0.0, 1.0])
}
pub fn glMultiTexCoord2fvARB(ctx: &mut Context, target: u32, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.units[unit_of(target)].texcoord = [v[0], v[1], 0.0, 1.0])
}
/// Mesa: main/vtxfmt.c MultiTexCoord2d (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2d(_ctx: &mut Context, target: u32, s: f64, t: f64) {
    set_multi_texcoord(target, [s as f32, t as f32, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord2dv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2dv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t] = read_f64s::<2>(ctx, v);
    set_multi_texcoord(target, [s, t, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord2i (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2i(_ctx: &mut Context, target: u32, s: u32, t: u32) {
    set_multi_texcoord(target, [s as i32 as f32, t as i32 as f32, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord2iv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2iv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t] = read_i32s::<2>(ctx, v);
    set_multi_texcoord(target, [s, t, 0.0, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord2s (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2s(_ctx: &mut Context, target: u32, s: u32, t: u32) {
    set_multi_texcoord(
        target,
        [s as u16 as i16 as f32, t as u16 as i16 as f32, 0.0, 1.0],
    );
}
/// Mesa: main/vtxfmt.c MultiTexCoord2sv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord2sv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t] = read_i16s::<2>(ctx, v);
    set_multi_texcoord(target, [s, t, 0.0, 1.0]);
}
pub fn glMultiTexCoord3fARB(_ctx: &mut Context, target: u32, s: f32, t: f32, r: f32) {
    w(|f| f.st.units[unit_of(target)].texcoord = [s, t, r, 1.0])
}
pub fn glMultiTexCoord3fvARB(ctx: &mut Context, target: u32, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.units[unit_of(target)].texcoord = [v[0], v[1], v[2], 1.0])
}
/// Mesa: main/vtxfmt.c MultiTexCoord3d (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3d(_ctx: &mut Context, target: u32, s: f64, t: f64, r: f64) {
    set_multi_texcoord(target, [s as f32, t as f32, r as f32, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord3dv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3dv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t, r] = read_f64s::<3>(ctx, v);
    set_multi_texcoord(target, [s, t, r, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord3i (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3i(_ctx: &mut Context, target: u32, s: u32, t: u32, r: u32) {
    set_multi_texcoord(
        target,
        [s as i32 as f32, t as i32 as f32, r as i32 as f32, 1.0],
    );
}
/// Mesa: main/vtxfmt.c MultiTexCoord3iv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3iv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t, r] = read_i32s::<3>(ctx, v);
    set_multi_texcoord(target, [s, t, r, 1.0]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord3s (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3s(_ctx: &mut Context, target: u32, s: u32, t: u32, r: u32) {
    set_multi_texcoord(
        target,
        [
            s as u16 as i16 as f32,
            t as u16 as i16 as f32,
            r as u16 as i16 as f32,
            1.0,
        ],
    );
}
/// Mesa: main/vtxfmt.c MultiTexCoord3sv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord3sv(ctx: &mut Context, target: u32, v: u32) {
    let [s, t, r] = read_i16s::<3>(ctx, v);
    set_multi_texcoord(target, [s, t, r, 1.0]);
}
pub fn glMultiTexCoord4fARB(_ctx: &mut Context, target: u32, s: f32, t: f32, r: f32, q: f32) {
    w(|f| f.st.units[unit_of(target)].texcoord = [s, t, r, q])
}
pub fn glMultiTexCoord4fvARB(ctx: &mut Context, target: u32, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.units[unit_of(target)].texcoord = v)
}
/// Mesa: main/vtxfmt.c MultiTexCoord4d (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4d(_ctx: &mut Context, target: u32, s: f64, t: f64, r: f64, q: f64) {
    set_multi_texcoord(target, [s as f32, t as f32, r as f32, q as f32]);
}
/// Mesa: main/vtxfmt.c MultiTexCoord4dv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4dv(ctx: &mut Context, target: u32, v: u32) {
    let tc = read_f64s::<4>(ctx, v);
    set_multi_texcoord(target, tc);
}
/// Mesa: main/vtxfmt.c MultiTexCoord4i (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4i(_ctx: &mut Context, target: u32, s: u32, t: u32, r: u32, q: u32) {
    set_multi_texcoord(
        target,
        [
            s as i32 as f32,
            t as i32 as f32,
            r as i32 as f32,
            q as i32 as f32,
        ],
    );
}
/// Mesa: main/vtxfmt.c MultiTexCoord4iv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4iv(ctx: &mut Context, target: u32, v: u32) {
    let tc = read_i32s::<4>(ctx, v);
    set_multi_texcoord(target, tc);
}
/// Mesa: main/vtxfmt.c MultiTexCoord4s (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4s(_ctx: &mut Context, target: u32, s: u32, t: u32, r: u32, q: u32) {
    set_multi_texcoord(
        target,
        [
            s as u16 as i16 as f32,
            t as u16 as i16 as f32,
            r as u16 as i16 as f32,
            q as u16 as i16 as f32,
        ],
    );
}
/// Mesa: main/vtxfmt.c MultiTexCoord4sv (OpenGL 1.3 spec 2.7).
pub fn glMultiTexCoord4sv(ctx: &mut Context, target: u32, v: u32) {
    let tc = read_i16s::<4>(ctx, v);
    set_multi_texcoord(target, tc);
}
pub fn glVertexAttrib4fARB(_ctx: &mut Context, index: u32, x: f32, y: f32, z: f32, ww: f32) {
    w(|f| f.st.attribs[index as usize & 15] = [x, y, z, ww])
}
pub fn glVertexAttrib4fvARB(ctx: &mut Context, index: u32, v: u32) {
    let v = f4(ctx, v);
    w(|f| f.st.attribs[index as usize & 15] = v)
}

// ---- Arrays and drawing.

fn pointer(f: &mut Front, a: Array) -> Array {
    Array {
        buffer: f.st.array_buffer,
        ..a
    }
}

pub fn glVertexPointer(_ctx: &mut Context, size: u32, ty: u32, stride: u32, ptr: u32) {
    w(|f| {
        let en = f.st.vertex.enabled;
        f.st.vertex = pointer(
            f,
            Array {
                enabled: en,
                size,
                ty,
                normalized: false,
                stride,
                ptr,
                buffer: 0,
            },
        );
    })
}
pub fn glNormalPointer(_ctx: &mut Context, ty: u32, stride: u32, ptr: u32) {
    w(|f| {
        let en = f.st.normal_array.enabled;
        f.st.normal_array = pointer(
            f,
            Array {
                enabled: en,
                size: 3,
                ty,
                normalized: true,
                stride,
                ptr,
                buffer: 0,
            },
        );
    })
}
pub fn glColorPointer(_ctx: &mut Context, size: u32, ty: u32, stride: u32, ptr: u32) {
    w(|f| {
        let en = f.st.color_array.enabled;
        f.st.color_array = pointer(
            f,
            Array {
                enabled: en,
                size,
                ty,
                normalized: true,
                stride,
                ptr,
                buffer: 0,
            },
        );
    })
}
pub fn glTexCoordPointer(_ctx: &mut Context, size: u32, ty: u32, stride: u32, ptr: u32) {
    w(|f| {
        let u = f.st.client_active;
        let en = f.st.texcoord[u].enabled;
        f.st.texcoord[u] = pointer(
            f,
            Array {
                enabled: en,
                size,
                ty,
                normalized: false,
                stride,
                ptr,
                buffer: 0,
            },
        );
    })
}
pub fn glVertexAttribPointerARB(
    _ctx: &mut Context,
    index: u32,
    size: u32,
    ty: u32,
    normalized: u32,
    stride: u32,
    ptr: u32,
) {
    w(|f| {
        let i = index as usize & 15;
        let en = f.st.generic[i].enabled;
        f.st.generic[i] = pointer(
            f,
            Array {
                enabled: en,
                size,
                ty,
                normalized: normalized & 0xff != 0,
                stride,
                ptr,
                buffer: 0,
            },
        );
    })
}
pub fn glEnableVertexAttribArrayARB(_ctx: &mut Context, index: u32) {
    w(|f| f.st.generic[index as usize & 15].enabled = true)
}
pub fn glDisableVertexAttribArrayARB(_ctx: &mut Context, index: u32) {
    w(|f| f.st.generic[index as usize & 15].enabled = false)
}
pub fn glDrawArrays(ctx: &mut Context, mode: u32, first: u32, count: u32) {
    w(|f| f.draw_arrays(&ctx.memory, mode, first, count))
}

/// Snapshot enabled client arrays for `glDrawArrays` during display-list compilation
/// (GL 1.5 spec 5.4; Mesa: main/dlist.c save_DrawArrays). Validation errors are returned
/// as `Err(gl_error)` to be raised when the list executes.
pub fn snapshot_list_arrays(
    ctx: &Context,
    mode: u32,
    first: u32,
    count: u32,
) -> Result<SavedListDraw, u32> {
    if mode > e::POLYGON {
        return Err(0x0500); // GL_INVALID_ENUM
    }
    if (count as i32) < 0 || (first as i32) < 0 {
        return Err(0x0501); // GL_INVALID_VALUE
    }
    if count == 0 {
        return Ok(SavedListDraw::default());
    }
    if count > super::draw::MAX_DRAW_VERTICES {
        with(|f| f.warn(format!("display-list draw of {count} vertices skipped")));
        return Ok(SavedListDraw::default());
    }
    let idxs: Vec<u32> = (0..count).map(|i| first.wrapping_add(i)).collect();
    Ok(with(|f| f.snapshot_list_vertices(&ctx.memory, &idxs)).unwrap_or_default())
}

/// Snapshot enabled client arrays for `glDrawElements` during display-list compilation
/// (GL 1.5 spec 5.4; Mesa: main/dlist.c save_DrawElements).
pub fn snapshot_list_elements(
    ctx: &Context,
    mode: u32,
    count: u32,
    ty: u32,
    ptr: u32,
) -> Result<SavedListDraw, u32> {
    if mode > e::POLYGON || !matches!(ty, e::UNSIGNED_BYTE | e::UNSIGNED_SHORT | e::UNSIGNED_INT) {
        return Err(0x0500); // GL_INVALID_ENUM
    }
    if (count as i32) < 0 {
        return Err(0x0501); // GL_INVALID_VALUE
    }
    if count == 0 {
        return Ok(SavedListDraw::default());
    }
    if count > super::draw::MAX_DRAW_VERTICES {
        with(|f| f.warn(format!("display-list draw of {count} vertices skipped")));
        return Ok(SavedListDraw::default());
    }
    let size = match ty {
        e::UNSIGNED_BYTE => 1u32,
        e::UNSIGNED_SHORT => 2,
        _ => 4,
    };
    let Some(n) = count.checked_mul(size).map(|x| x as usize) else {
        return Ok(SavedListDraw::default());
    };
    Ok(with(|f| {
        let bytes: Vec<u8> = if f.st.element_buffer != 0 {
            match f.buffers.get(&f.st.element_buffer) {
                Some(b) => match (ptr as usize)
                    .checked_add(n)
                    .and_then(|end| b.data.get(ptr as usize..end))
                {
                    Some(s) => s.to_vec(),
                    None => return SavedListDraw::default(),
                },
                None => return SavedListDraw::default(),
            }
        } else {
            match crate::guest::user_bytes(&ctx.memory, ptr, n) {
                Some(b) => b.to_vec(),
                None => return SavedListDraw::default(),
            }
        };
        let idxs: Vec<u32> = match size {
            1 => bytes.iter().map(|&b| b as u32).collect(),
            2 => bytes
                .chunks_exact(2)
                .filter_map(|c| match c {
                    &[b0, b1] => Some(u16::from_le_bytes([b0, b1]) as u32),
                    _ => None,
                })
                .collect(),
            _ => bytes
                .chunks_exact(4)
                .filter_map(|c| match c {
                    &[b0, b1, b2, b3] => Some(u32::from_le_bytes([b0, b1, b2, b3])),
                    _ => None,
                })
                .collect(),
        };
        f.snapshot_list_vertices(&ctx.memory, &idxs)
    })
    .unwrap_or_default())
}

/// Snapshot enabled client arrays for `glDrawRangeElements` during display-list compilation
/// (Mesa: main/dlist.c save_DrawRangeElements).
pub fn snapshot_list_range_elements(
    ctx: &Context,
    mode: u32,
    start: u32,
    end: u32,
    count: u32,
    ty: u32,
    ptr: u32,
) -> Result<SavedListDraw, u32> {
    if end < start {
        return Err(0x0501); // GL_INVALID_VALUE
    }
    snapshot_list_elements(ctx, mode, count, ty, ptr)
}

/// Snapshot `glMultiDrawArrays` for display-list compilation (GL 1.5 spec 5.4; Mesa: main/dlist.c).
pub fn snapshot_list_multi_arrays(
    ctx: &Context,
    mode: u32,
    first: u32,
    count: u32,
    drawcount: u32,
) -> Result<Vec<SavedListDraw>, u32> {
    if mode > e::POLYGON {
        return Err(0x0500);
    }
    if (drawcount as i32) < 0 {
        return Err(0x0501);
    }
    if drawcount == 0 {
        return Ok(Vec::new());
    }
    let Some(bytes) = drawcount.checked_mul(4).map(|n| n as usize) else {
        return Ok(Vec::new());
    };
    let Some(firsts) = crate::guest::user_bytes(&ctx.memory, first, bytes).map(|b| b.to_vec())
    else {
        return Ok(Vec::new());
    };
    let Some(counts) = crate::guest::user_bytes(&ctx.memory, count, bytes).map(|b| b.to_vec())
    else {
        return Ok(Vec::new());
    };
    let mut pairs = Vec::with_capacity(drawcount as usize);
    for (f_b, c_b) in firsts.chunks_exact(4).zip(counts.chunks_exact(4)) {
        let (&[f0, f1, f2, f3], &[c0, c1, c2, c3]) = (f_b, c_b) else {
            continue;
        };
        let f = u32::from_le_bytes([f0, f1, f2, f3]);
        let c = u32::from_le_bytes([c0, c1, c2, c3]);
        if (f as i32) < 0 || (c as i32) < 0 {
            return Err(0x0501);
        }
        pairs.push((f, c));
    }
    let mut draws = Vec::with_capacity(pairs.len());
    for (f, c) in pairs {
        if c > 0 {
            draws.push(snapshot_list_arrays(ctx, mode, f, c)?);
        }
    }
    Ok(draws)
}

/// Snapshot `glMultiDrawElements` for display-list compilation (GL 1.5 spec 5.4; Mesa: main/dlist.c).
pub fn snapshot_list_multi_elements(
    ctx: &Context,
    mode: u32,
    count: u32,
    ty: u32,
    indices: u32,
    drawcount: u32,
) -> Result<Vec<SavedListDraw>, u32> {
    if mode > e::POLYGON || !matches!(ty, e::UNSIGNED_BYTE | e::UNSIGNED_SHORT | e::UNSIGNED_INT) {
        return Err(0x0500);
    }
    if (drawcount as i32) < 0 {
        return Err(0x0501);
    }
    if drawcount == 0 {
        return Ok(Vec::new());
    }
    let Some(bytes) = drawcount.checked_mul(4).map(|n| n as usize) else {
        return Ok(Vec::new());
    };
    let Some(counts) = crate::guest::user_bytes(&ctx.memory, count, bytes).map(|b| b.to_vec())
    else {
        return Ok(Vec::new());
    };
    let Some(ptrs) = crate::guest::user_bytes(&ctx.memory, indices, bytes).map(|b| b.to_vec())
    else {
        return Ok(Vec::new());
    };
    let mut pairs = Vec::with_capacity(drawcount as usize);
    for (c_b, p_b) in counts.chunks_exact(4).zip(ptrs.chunks_exact(4)) {
        let (&[c0, c1, c2, c3], &[p0, p1, p2, p3]) = (c_b, p_b) else {
            continue;
        };
        let c = u32::from_le_bytes([c0, c1, c2, c3]);
        let p = u32::from_le_bytes([p0, p1, p2, p3]);
        if (c as i32) < 0 {
            return Err(0x0501);
        }
        pairs.push((c, p));
    }
    let mut draws = Vec::with_capacity(pairs.len());
    for (c, p) in pairs {
        if c > 0 {
            draws.push(snapshot_list_elements(ctx, mode, c, ty, p)?);
        }
    }
    Ok(draws)
}

/// Replay a snapshotted enabled-array draw (or deferred validation error) from a display list
/// (Mesa: main/dlist.c execute_list).
pub fn draw_saved_list(ctx: &mut Context, mode: u32, saved: &Result<SavedListDraw, u32>) {
    match saved {
        Ok(s) => w(|f| f.draw_saved_list(&ctx.memory, mode, s)),
        Err(err) => w(|f| f.set_error(*err)),
    }
}

/// Replay a snapshotted multi-draw from a display list (Mesa: main/dlist.c execute_list).
pub fn draw_saved_multi_list(
    ctx: &mut Context,
    mode: u32,
    saved: &Result<Vec<SavedListDraw>, u32>,
) {
    match saved {
        Ok(list) => w(|f| {
            for s in list {
                f.draw_saved_list(&ctx.memory, mode, s);
            }
        }),
        Err(err) => w(|f| f.set_error(*err)),
    }
}

pub fn glDrawElements(ctx: &mut Context, mode: u32, count: u32, ty: u32, indices: u32) {
    w(|f| f.draw_elements(&ctx.memory, mode, count, ty, indices))
}
/// Mesa: main/draw.c _mesa_DrawRangeElements.
pub fn glDrawRangeElementsEXT(
    ctx: &mut Context,
    mode: u32,
    start: u32,
    end: u32,
    count: u32,
    ty: u32,
    indices: u32,
) {
    if end < start {
        return w(|f| f.set_error(0x0501)); // GL_INVALID_VALUE
    }
    glDrawElements(ctx, mode, count, ty, indices)
}
/// OpenGL 1.4 spec 2.8 / Mesa: main/draw.c _mesa_MultiDrawArrays.
/// Validates mode, drawcount, and every first/count element BEFORE drawing anything (K18, K24).
pub fn glMultiDrawArrays(ctx: &mut Context, mode: u32, first: u32, count: u32, drawcount: u32) {
    if !crate::opengl32::list::outside_begin_end() {
        return;
    }
    if mode > e::POLYGON {
        return w(|f| f.set_error(0x0500)); // GL_INVALID_ENUM
    }
    if (drawcount as i32) < 0 {
        return w(|f| f.set_error(0x0501)); // GL_INVALID_VALUE
    }
    if drawcount == 0 {
        return;
    }
    let Some(bytes) = drawcount.checked_mul(4).map(|n| n as usize) else {
        return crate::guest::bad_pointer("glMultiDrawArrays", first);
    };
    let Some(firsts) = crate::guest::user_bytes(&ctx.memory, first, bytes).map(|b| b.to_vec())
    else {
        return crate::guest::bad_pointer("glMultiDrawArrays", first);
    };
    let Some(counts) = crate::guest::user_bytes(&ctx.memory, count, bytes).map(|b| b.to_vec())
    else {
        return crate::guest::bad_pointer("glMultiDrawArrays", count);
    };
    let mut pairs = Vec::with_capacity(drawcount as usize);
    for (f_b, c_b) in firsts.chunks_exact(4).zip(counts.chunks_exact(4)) {
        let (&[f0, f1, f2, f3], &[c0, c1, c2, c3]) = (f_b, c_b) else {
            continue;
        };
        let f = u32::from_le_bytes([f0, f1, f2, f3]);
        let c = u32::from_le_bytes([c0, c1, c2, c3]);
        if (f as i32) < 0 || (c as i32) < 0 {
            return w(|fr| fr.set_error(0x0501)); // GL_INVALID_VALUE; draw nothing
        }
        pairs.push((f, c));
    }
    for (f, c) in pairs {
        if c > 0 {
            glDrawArrays(ctx, mode, f, c);
        }
    }
}
/// OpenGL 1.4 spec 2.8 / Mesa: main/draw.c _mesa_MultiDrawElements.
/// Validates mode, type, drawcount, and every count element BEFORE drawing anything (K18, K24).
pub fn glMultiDrawElements(
    ctx: &mut Context,
    mode: u32,
    count: u32,
    ty: u32,
    indices: u32,
    drawcount: u32,
) {
    if !crate::opengl32::list::outside_begin_end() {
        return;
    }
    if mode > e::POLYGON || !matches!(ty, e::UNSIGNED_BYTE | e::UNSIGNED_SHORT | e::UNSIGNED_INT) {
        return w(|f| f.set_error(0x0500)); // GL_INVALID_ENUM
    }
    if (drawcount as i32) < 0 {
        return w(|f| f.set_error(0x0501)); // GL_INVALID_VALUE
    }
    if drawcount == 0 {
        return;
    }
    let Some(bytes) = drawcount.checked_mul(4).map(|n| n as usize) else {
        return crate::guest::bad_pointer("glMultiDrawElements", count);
    };
    let Some(counts) = crate::guest::user_bytes(&ctx.memory, count, bytes).map(|b| b.to_vec())
    else {
        return crate::guest::bad_pointer("glMultiDrawElements", count);
    };
    let Some(ptrs) = crate::guest::user_bytes(&ctx.memory, indices, bytes).map(|b| b.to_vec())
    else {
        return crate::guest::bad_pointer("glMultiDrawElements", indices);
    };
    let mut pairs = Vec::with_capacity(drawcount as usize);
    for (c_b, p_b) in counts.chunks_exact(4).zip(ptrs.chunks_exact(4)) {
        let (&[c0, c1, c2, c3], &[p0, p1, p2, p3]) = (c_b, p_b) else {
            continue;
        };
        let c = u32::from_le_bytes([c0, c1, c2, c3]);
        let p = u32::from_le_bytes([p0, p1, p2, p3]);
        if (c as i32) < 0 {
            return w(|fr| fr.set_error(0x0501)); // GL_INVALID_VALUE; draw nothing
        }
        pairs.push((c, p));
    }
    for (c, p) in pairs {
        if c > 0 {
            glDrawElements(ctx, mode, c, ty, p);
        }
    }
}
// EXT_compiled_vertex_array: locking is a hint that the arrays won't change, letting a driver
// cache transformed vertices; drawing without that cache is conformant (its spec, "Overview").
// Mesa: src/mesa/main/varray.c _mesa_LockArraysEXT
pub fn glLockArraysEXT(_ctx: &mut Context, _first: u32, _count: u32) {}
// Mesa: src/mesa/main/varray.c _mesa_UnlockArraysEXT
pub fn glUnlockArraysEXT(_ctx: &mut Context) {}

// ---- Textures.

const GL_INVALID_ENUM: u32 = 0x0500;

/// The unit `texture` names (GL_TEXTURE0 + i), or None outside the units there are.
fn valid_unit(texture: u32) -> Option<usize> {
    let i = texture.wrapping_sub(0x84C0) as usize;
    (i < UNITS).then_some(i)
}
// A unit outside GL_TEXTURE0..GL_TEXTURE0 + units is GL_INVALID_ENUM and changes nothing (ARB_multitexture).
// Mesa: src/mesa/main/texstate.c active_texture
pub fn glActiveTextureARB(_ctx: &mut Context, texture: u32) {
    w(|f| match valid_unit(texture) {
        Some(i) => f.st.active = i,
        None => f.set_error(GL_INVALID_ENUM),
    })
}
// Mesa: src/mesa/main/texstate.c _mesa_ClientActiveTexture
pub fn glClientActiveTextureARB(_ctx: &mut Context, texture: u32) {
    w(|f| match valid_unit(texture) {
        Some(i) => f.st.client_active = i,
        None => f.set_error(GL_INVALID_ENUM),
    })
}
pub fn glGenTextures(ctx: &mut Context, n: u32, textures: u32) {
    // Mesa: main/texobj.c create_textures: n < 0 is GL_INVALID_VALUE.
    if (n as i32) < 0 {
        return w(|f| f.set_error(0x0501));
    }
    // Each name written as it's made (no host array of n names): an array past guest memory
    // stops at the first name that doesn't fit, reported.
    for i in 0..n {
        let Some(k) = with(|f| f.gen_name()) else {
            return;
        };
        let at = textures.wrapping_add(i.wrapping_mul(4));
        if !crate::guest::write_user(&mut ctx.memory, at, &k.to_le_bytes()) {
            return crate::guest::bad_pointer("glGenTextures", at);
        }
    }
}
pub fn glDeleteTextures(ctx: &mut Context, n: u32, textures: u32) {
    // Mesa: main/texobj.c _mesa_DeleteTextures: n < 0 is GL_INVALID_VALUE (K21).
    if (n as i32) < 0 {
        return w(|f| f.set_error(0x0501));
    }
    let mut names = Vec::new();
    for i in 0..n {
        let at = textures.wrapping_add(i.wrapping_mul(4));
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 4) else {
            return crate::guest::bad_pointer("glDeleteTextures", at);
        };
        if let &[b0, b1, b2, b3] = b {
            names.push(u32::from_le_bytes([b0, b1, b2, b3]));
        }
    }
    w(|f| {
        for k in names {
            f.delete_texture(k);
        }
    })
}
pub fn glIsTexture(_ctx: &mut Context, texture: u32) -> u32 {
    with(|f| f.textures.contains_key(&texture) as u32).unwrap_or(0)
}
pub fn glAreTexturesResident(ctx: &mut Context, n: u32, _textures: u32, residences: u32) -> u32 {
    // Mesa: main/texobj.c _mesa_AreTexturesResident: n < 0 is GL_INVALID_VALUE, returns 0 (K21).
    if (n as i32) < 0 {
        w(|f| f.set_error(0x0501));
        return 0;
    }
    for i in 0..n {
        let at = residences.wrapping_add(i);
        if !crate::guest::write_user(&mut ctx.memory, at, &[1u8]) {
            crate::guest::bad_pointer("glAreTexturesResident", at);
            return 0;
        }
    }
    1
}
/// Mesa: main/texobj.c _mesa_PrioritizeTextures.
pub fn glPrioritizeTextures(ctx: &mut Context, n: u32, textures: u32, priorities: u32) {
    if (n as i32) < 0 {
        return w(|f| f.set_error(0x0501)); // GL_INVALID_VALUE
    }
    if n == 0 {
        return;
    }
    let count = (n as usize).min(1024);
    let mut updates = Vec::with_capacity(count);
    for i in 0..count as u32 {
        let off = i.wrapping_mul(4);
        let Some(tb) = crate::guest::user_bytes(&ctx.memory, textures.wrapping_add(off), 4) else {
            break;
        };
        let Some(pb) = crate::guest::user_bytes(&ctx.memory, priorities.wrapping_add(off), 4)
        else {
            break;
        };
        let Ok(tb): Result<[u8; 4], _> = tb.try_into() else {
            break;
        };
        let Ok(pb): Result<[u8; 4], _> = pb.try_into() else {
            break;
        };
        let name = u32::from_le_bytes(tb);
        let prio = f32::from_le_bytes(pb).clamp(0.0, 1.0);
        if name != 0 {
            updates.push((name, prio));
        }
    }
    crate::faked::faked!(
        "gl",
        "glPrioritizeTextures: priorities stored for glGetTexParameter, residency hint ignored"
    );
    w(|f| {
        for (name, prio) in updates {
            if let Some(t) = f.textures.get_mut(&name) {
                t.priority = prio;
            }
        }
    });
}
pub fn glBindTexture(_ctx: &mut Context, target: u32, texture: u32) {
    w(|f| f.bind_texture(target, texture))
}
pub fn glTexParameterf(_ctx: &mut Context, target: u32, pname: u32, param: f32) {
    w(|f| f.tex_parameter(target, pname, param))
}
pub fn glTexParameteri(_ctx: &mut Context, target: u32, pname: u32, param: u32) {
    w(|f| f.tex_parameter(target, pname, param as i32 as f32))
}
/// Mesa: main/texparam.c _mesa_TexParameterfv.
pub fn glTexParameterfv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    if pname == 0x1004 {
        let c = f4(ctx, params);
        return w(|f| f.tex_border_color(target, c));
    }
    let v = ctx.memory.read::<f32>(params);
    w(|f| f.tex_parameter(target, pname, v))
}
/// Mesa: main/texparam.c _mesa_TexParameteriv.
pub fn glTexParameteriv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    if pname == 0x1004 {
        let c: [f32; 4] = std::array::from_fn(|i| {
            ctx.memory
                .read::<i32>(params.wrapping_add((i as u32).wrapping_mul(4))) as f32
                / i32::MAX as f32
        });
        return w(|f| f.tex_border_color(target, c));
    }
    let v = ctx.memory.read::<i32>(params);
    w(|f| f.tex_parameter(target, pname, v as f32))
}
/// Mesa: main/dlist.c save_TexParameterfv (border color snapshot replay).
pub fn tex_parameter_border(target: u32, color: [f32; 4]) {
    w(|f| f.tex_border_color(target, color));
}

/// Snapshot raw unpacked RGBA8 pixel bytes at display-list compile time respecting current
/// `GL_UNPACK_*` state (GL 1.5 spec 5.4; Mesa: main/dlist.c).
pub fn snapshot_tex_rgba(
    ctx: &Context,
    w: u32,
    h: u32,
    d: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) -> Option<Vec<u8>> {
    if pixels == 0 || w == 0 || h == 0 || d == 0 {
        return None;
    }
    let rows = h.checked_mul(d)?;
    with(|f| f.unpack_rgba_raw(&ctx.memory, pixels, w, rows, format, ty)).flatten()
}

/// Mesa: main/dlist.c save_TexImage2D / save_TexImage3D replay.
#[allow(clippy::too_many_arguments)]
pub fn tex_image_rgba(
    target: u32,
    level: u32,
    internal: u32,
    width: u32,
    height: u32,
    depth: u32,
    raw_rgba: Option<&[u8]>,
) {
    w(|f| {
        f.tex_image_rgba(
            target,
            level,
            internal,
            width,
            height,
            depth,
            raw_rgba.map(<[u8]>::to_vec),
        )
    });
}

/// Mesa: main/dlist.c save_TexSubImage2D replay.
#[allow(clippy::too_many_arguments)]
pub fn tex_sub_image_rgba(
    target: u32,
    level: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    raw_rgba: Option<&[u8]>,
) {
    w(|f| {
        f.tex_sub_image_rgba(
            target,
            level,
            x,
            y,
            width,
            height,
            raw_rgba.map(<[u8]>::to_vec),
        )
    });
}

/// Mesa: main/dlist.c save_TexSubImage3D replay.
#[allow(clippy::too_many_arguments)]
pub fn tex_sub_image_3d_rgba(
    target: u32,
    level: u32,
    x: u32,
    y: u32,
    z: u32,
    width: u32,
    height: u32,
    depth: u32,
    raw_rgba: Option<&[u8]>,
) {
    w(|f| {
        f.tex_sub_image_3d_rgba(
            target,
            level,
            x,
            y,
            z,
            width,
            height,
            depth,
            raw_rgba.map(<[u8]>::to_vec),
        )
    });
}

/// Mesa: main/dlist.c save_CompressedTexImage2DARB replay.
#[allow(clippy::too_many_arguments)]
pub fn compressed_tex_image_bytes(
    target: u32,
    level: u32,
    internal: u32,
    width: u32,
    height: u32,
    data: Option<&[u8]>,
) {
    w(|f| f.compressed_tex_image_bytes(target, level, internal, width, height, data));
}
#[allow(clippy::too_many_arguments)]
pub fn glTexImage2D(
    ctx: &mut Context,
    target: u32,
    level: u32,
    internal: u32,
    width: u32,
    height: u32,
    _border: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    w(|f| {
        f.tex_image(
            &ctx.memory,
            target,
            level,
            internal,
            width,
            height,
            1,
            format,
            ty,
            pixels,
        )
    })
}
#[allow(clippy::too_many_arguments)]
pub fn glTexImage3DEXT(
    ctx: &mut Context,
    target: u32,
    level: u32,
    internal: u32,
    width: u32,
    height: u32,
    depth: u32,
    _border: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    w(|f| {
        f.tex_image(
            &ctx.memory,
            target,
            level,
            internal,
            width,
            height,
            depth,
            format,
            ty,
            pixels,
        )
    })
}
#[allow(clippy::too_many_arguments)]
pub fn glTexSubImage2D(
    ctx: &mut Context,
    target: u32,
    level: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    w(|f| {
        f.tex_sub_image(
            &ctx.memory,
            target,
            level,
            x,
            y,
            width,
            height,
            format,
            ty,
            pixels,
        )
    })
}
/// Mesa: main/teximage.c _mesa_TexSubImage3D (OpenGL 1.2 spec 3.8.2).
#[allow(clippy::too_many_arguments)]
pub fn glTexSubImage3D(
    ctx: &mut Context,
    target: u32,
    level: u32,
    x: u32,
    y: u32,
    z: u32,
    width: u32,
    height: u32,
    depth: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    w(|f| {
        f.tex_sub_image_3d(
            &ctx.memory,
            target,
            level,
            x,
            y,
            z,
            width,
            height,
            depth,
            format,
            ty,
            pixels,
        )
    })
}
#[allow(clippy::too_many_arguments)]
pub fn glCompressedTexImage2DARB(
    ctx: &mut Context,
    target: u32,
    level: u32,
    internal: u32,
    width: u32,
    height: u32,
    _border: u32,
    size: u32,
    data: u32,
) {
    w(|f| {
        f.compressed_tex_image(
            &ctx.memory,
            target,
            level,
            internal,
            width,
            height,
            size,
            data,
        )
    })
}
#[allow(clippy::too_many_arguments)]
pub fn glCopyTexImage2D(
    _ctx: &mut Context,
    target: u32,
    level: u32,
    internal: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    _border: u32,
) {
    w(|f| {
        f.copy_tex(
            target,
            level,
            Some(internal),
            0,
            0,
            x as i32,
            y as i32,
            width,
            height,
        )
    })
}
#[allow(clippy::too_many_arguments)]
pub fn glCopyTexSubImage2D(
    _ctx: &mut Context,
    target: u32,
    level: u32,
    xoffset: u32,
    yoffset: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) {
    w(|f| {
        f.copy_tex(
            target, level, None, xoffset, yoffset, x as i32, y as i32, width, height,
        )
    })
}
/// Mesa: main/texparam.c _mesa_GetTexParameterfv.
pub fn glGetTexParameterfv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let Some(vals) = with(|f| f.get_tex_parameter(target, pname)).flatten() else {
        return;
    };
    if params == 0 {
        return;
    }
    for (i, &v) in vals.iter().enumerate() {
        let at = params.wrapping_add((i as u32).wrapping_mul(4));
        if !crate::guest::write_user(&mut ctx.memory, at, &v.to_le_bytes()) {
            return crate::guest::bad_pointer("glGetTexParameterfv", at);
        }
    }
}
/// Mesa: main/texparam.c _mesa_GetTexParameteriv.
pub fn glGetTexParameteriv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let Some(vals) = with(|f| f.get_tex_parameter(target, pname)).flatten() else {
        return;
    };
    if params == 0 {
        return;
    }
    for (i, &v) in vals.iter().enumerate() {
        let iv = if pname == 0x1004 {
            // GL_TEXTURE_BORDER_COLOR: [-1, 1] maps to [-2^31, 2^31 - 1] (GL 1.1 table 2.6).
            (v.clamp(-1.0, 1.0) * i32::MAX as f32).round() as i32
        } else {
            v.round() as i32
        };
        let at = params.wrapping_add((i as u32).wrapping_mul(4));
        if !crate::guest::write_user(&mut ctx.memory, at, &iv.to_le_bytes()) {
            return crate::guest::bad_pointer("glGetTexParameteriv", at);
        }
    }
}
pub fn glGetTexLevelParameteriv(
    ctx: &mut Context,
    target: u32,
    level: u32,
    pname: u32,
    params: u32,
) {
    // Mesa: main/texparam.c get_tex_level_parameter: a bad level is GL_INVALID_VALUE and
    // writes nothing.
    let Some(v) =
        with(|f| (!f.bad_level(target, level)).then(|| f.level_parameter(target, level, pname)))
            .flatten()
    else {
        return;
    };
    ctx.memory.write::<i32>(params, v);
}
pub fn glGetTexImage(
    _ctx: &mut Context,
    _target: u32,
    _level: u32,
    _format: u32,
    _ty: u32,
    _pixels: u32,
) {
    with(|f| f.warn("glGetTexImage: not supported".into()));
}
pub fn glGetCompressedTexImageARB(_ctx: &mut Context, _target: u32, _level: u32, _img: u32) {
    with(|f| f.warn("glGetCompressedTexImageARB: not supported".into()));
}
// Mesa: mesa/main/pixelstore.c _mesa_PixelStorei
pub fn glPixelStorei(_ctx: &mut Context, pname: u32, param: u32) {
    let v = param as i32;
    w(|f| match pname {
        0x0CF0 => f.st.unpack_swap_bytes = v != 0,
        0x0CF5 => f.st.unpack[0] = v,
        0x0CF2 => f.st.unpack[1] = v,
        0x0CF4 => f.st.unpack[2] = v,
        0x0CF3 => f.st.unpack[3] = v,
        0x0D05 => f.st.pack_alignment = v,
        _ => {}
    })
}

/// Unpack alignment and store parameters for glDrawPixels (GL 1.2.1 table 3.1).
/// Mesa: main/pixelstore.c.
pub fn unpack_store() -> (u32, crate::opengl32::unpack::Store) {
    with(|f| {
        let [align, row_len, skip_px, skip_rows] = f.st.unpack;
        (
            align.max(1) as u32,
            crate::opengl32::unpack::Store {
                swap_bytes: f.st.unpack_swap_bytes,
                row_length: row_len.max(0) as u32,
                skip_pixels: skip_px.max(0) as u32,
                skip_rows: skip_rows.max(0) as u32,
            },
        )
    })
    .unwrap_or((4, crate::opengl32::unpack::Store::default()))
}

/// OpenGL 1.1 spec 2.12 / Mesa: main/rastpos.c _mesa_RasterPos4f.
pub fn raster_pos(x: f32, y: f32, z: f32, w_coord: f32) {
    w(|f| {
        let transform = |m: &M4, v: [f32; 4]| -> [f32; 4] {
            let [
                m0,
                m1,
                m2,
                m3,
                m4,
                m5,
                m6,
                m7,
                m8,
                m9,
                m10,
                m11,
                m12,
                m13,
                m14,
                m15,
            ] = *m;
            [
                m0 * v[0] + m4 * v[1] + m8 * v[2] + m12 * v[3],
                m1 * v[0] + m5 * v[1] + m9 * v[2] + m13 * v[3],
                m2 * v[0] + m6 * v[1] + m10 * v[2] + m14 * v[3],
                m3 * v[0] + m7 * v[1] + m11 * v[2] + m15 * v[3],
            ]
        };
        let eye = transform(f.st.mv(), [x, y, z, w_coord]);
        let clip = transform(f.st.proj(), eye);
        let [cx, cy, cz, cw] = clip;
        let inside = cw > 0.0 && [cx, cy, cz].iter().all(|c| -cw <= *c && *c <= cw);
        let user_clipped = (0..6u8).any(|i| {
            (f.st.clip_mask & (1u8 << i)) != 0
                && f.st.clip_planes.get(i as usize).is_some_and(|p| {
                    f64::from(eye[0]) * p[0]
                        + f64::from(eye[1]) * p[1]
                        + f64::from(eye[2]) * p[2]
                        + f64::from(eye[3]) * p[3]
                        < 0.0
                })
        });
        if !inside || user_clipped {
            f.st.raster_valid = false;
            return;
        }
        let [vx, vy, vw, vh] = f.st.viewport;
        let [n, fr] = [
            f.st.depth_range[0].clamp(0.0, 1.0),
            f.st.depth_range[1].clamp(0.0, 1.0),
        ];
        let (xd, yd, zd) = (cx / cw, cy / cw, cz / cw);
        let (tmat, tcrd) =
            f.st.units
                .first()
                .map_or((&IDENTITY, [0.0, 0.0, 0.0, 1.0]), |u| {
                    (u.matrix.last().unwrap_or(&IDENTITY), u.texcoord)
                });
        let tc = transform(tmat, tcrd);
        f.st.raster_pos = [
            (xd + 1.0) * vw as f32 / 2.0 + vx as f32,
            (yd + 1.0) * vh as f32 / 2.0 + vy as f32,
            (fr - n) / 2.0 * zd + (n + fr) / 2.0,
            cw,
        ];
        f.st.raster_valid = true;
        f.st.raster_distance = (eye[0] * eye[0] + eye[1] * eye[1] + eye[2] * eye[2]).sqrt();
        f.st.raster_color = f.st.color;
        f.st.raster_texcoord = tc;
    });
}

/// OpenGL 1.1 spec 3.6.4 / Mesa: main/pixel.c _mesa_PixelZoom.
pub fn pixel_zoom(xfactor: f32, yfactor: f32) {
    w(|f| f.st.pixel_zoom = [xfactor, yfactor]);
}

/// OpenGL 1.1 spec 3.6.4 / Mesa: main/drawpix.c _mesa_DrawPixels.
pub fn draw_pixels(width: i32, height: i32, rgba: &[u8]) {
    w(|f| f.draw_pixels(width, height, rgba));
}

// ---- Texture environment and coordinate generation.

// The scalar forms pass (param, 0, 0, 0), as Mesa's (main/texenv.c _mesa_TexEnvf/i): a vector
// pname (GL_TEXTURE_ENV_COLOR) takes param and three zeros.
// Mesa: src/mesa/main/texenv.c _mesa_TexEnvf
pub fn glTexEnvf(_ctx: &mut Context, target: u32, pname: u32, param: f32) {
    w(|f| tex_env(f, target, pname, &[param, 0., 0., 0.]))
}
// Mesa: src/mesa/main/texenv.c _mesa_TexEnvi
pub fn glTexEnvi(_ctx: &mut Context, target: u32, pname: u32, param: u32) {
    w(|f| tex_env(f, target, pname, &[param as i32 as f32, 0., 0., 0.]))
}
pub fn glTexEnvfv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let v = f4(ctx, params);
    w(|f| tex_env(f, target, pname, &v))
}
pub fn glTexEnviv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let v: [f32; 4] = if pname == 0x2201 {
        std::array::from_fn(|i| ctx.memory.read::<i32>(params + 4 * i as u32) as f32 / 2147483647.0)
    } else {
        std::array::from_fn(|i| ctx.memory.read::<i32>(params + 4 * i as u32) as f32)
    };
    w(|f| tex_env(f, target, pname, &v))
}

/// Apply pre-read texenv values (used by opengl32/texenv.rs for display lists).
/// Mesa: main/texenv.c _mesa_TexEnvfv.
pub fn tex_env_values(target: u32, pname: u32, v: [f32; 4]) {
    w(|f| tex_env(f, target, pname, &v))
}

/// Read current unit's texenv mode/color/combine state for glGetTexEnvfv/iv.
/// Mesa: main/texenv.c _mesa_GetTexEnvfv.
pub fn get_tex_env(target: u32, pname: u32) -> Option<(bool, [f32; 4])> {
    if target != 0x2300 {
        return None;
    }
    with(|f| {
        let env = f.st.units.get(f.st.active)?.env;
        Some(match pname {
            0x2200 => (false, [env.mode as f32, 0.0, 0.0, 0.0]),
            0x2201 => (true, env.color),
            0x8571 => (false, [env.combine_rgb as f32, 0.0, 0.0, 0.0]),
            0x8572 => (false, [env.combine_alpha as f32, 0.0, 0.0, 0.0]),
            0x8580..=0x8582 => (
                false,
                [
                    env.src_rgb
                        .get(pname.saturating_sub(0x8580) as usize)
                        .copied()
                        .unwrap_or(0) as f32,
                    0.0,
                    0.0,
                    0.0,
                ],
            ),
            0x8588..=0x858A => (
                false,
                [
                    env.src_alpha
                        .get(pname.saturating_sub(0x8588) as usize)
                        .copied()
                        .unwrap_or(0) as f32,
                    0.0,
                    0.0,
                    0.0,
                ],
            ),
            0x8590..=0x8592 => (
                false,
                [
                    env.op_rgb
                        .get(pname.saturating_sub(0x8590) as usize)
                        .copied()
                        .unwrap_or(0) as f32,
                    0.0,
                    0.0,
                    0.0,
                ],
            ),
            0x8598..=0x859A => (
                false,
                [
                    env.op_alpha
                        .get(pname.saturating_sub(0x8598) as usize)
                        .copied()
                        .unwrap_or(0) as f32,
                    0.0,
                    0.0,
                    0.0,
                ],
            ),
            0x8573 => (false, [env.scale_rgb, 0.0, 0.0, 0.0]),
            0x0D1C => (false, [env.scale_alpha, 0.0, 0.0, 0.0]),
            _ => return None,
        })
    })
    .flatten()
}

fn tex_env(f: &mut Front, target: u32, pname: u32, v: &[f32; 4]) {
    let u = f.st.active;
    let env = &mut f.st.units[u].env;
    let [v0, v1, v2, v3] = *v;
    let i = v0 as u32;
    if target == 0x8500 {
        if pname == 0x8501 {
            env.lod_bias = v0;
        }
        return;
    }
    match pname {
        0x2200 => env.mode = i,
        0x2201 => env.color = [v0, v1, v2, v3],
        0x8571 => env.combine_rgb = i,
        0x8572 => env.combine_alpha = i,
        0x8580..=0x8582 => env.src_rgb[(pname - 0x8580) as usize] = i,
        0x8588..=0x858A => env.src_alpha[(pname - 0x8588) as usize] = i,
        0x8590..=0x8592 => env.op_rgb[(pname - 0x8590) as usize] = i,
        0x8598..=0x859A => env.op_alpha[(pname - 0x8598) as usize] = i,
        0x8573 => env.scale_rgb = v0,
        0x0D1C => env.scale_alpha = v0,
        _ => {}
    }
}

fn tex_gen(f: &mut Front, coord: u32, pname: u32, v: [f32; 4]) {
    let c = (coord.wrapping_sub(0x2000) as usize).min(3);
    let u = f.st.active;
    match pname {
        0x2500 => f.st.units[u].texgen[c].mode = v[0] as u32,
        0x2501 => f.st.units[u].texgen[c].object = v,
        0x2502 => {
            // Eye planes are kept multiplied by the inverse modelview at specification.
            let inv = inverse(f.st.mv());
            let e: [f32; 4] =
                std::array::from_fn(|j| (0..4).map(|i| v[i] * inv[j * 4 + i]).sum::<f32>());
            f.st.units[u].texgen[c].eye = e;
        }
        _ => {}
    }
}

pub fn glTexGeni(_ctx: &mut Context, coord: u32, pname: u32, param: u32) {
    w(|f| tex_gen(f, coord, pname, [param as f32, 0.0, 0.0, 0.0]))
}
pub fn glTexGenf(_ctx: &mut Context, coord: u32, pname: u32, param: f32) {
    w(|f| tex_gen(f, coord, pname, [param, 0.0, 0.0, 0.0]))
}
pub fn glTexGenfv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    let v = f4(ctx, params);
    w(|f| tex_gen(f, coord, pname, v))
}
pub fn glTexGeniv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    let v: [f32; 4] = std::array::from_fn(|i| ctx.memory.read::<i32>(params + 4 * i as u32) as f32);
    w(|f| tex_gen(f, coord, pname, v))
}

/// Apply pre-read texgen values (used by opengl32/legacy.rs for display lists).
/// Mesa: main/texgen.c _mesa_TexGenfv.
pub fn tex_gen_values(coord: u32, pname: u32, v: [f32; 4]) {
    w(|f| tex_gen(f, coord, pname, v))
}

// ---- Buffer objects.

pub fn glGenBuffersARB(ctx: &mut Context, n: u32, buffers: u32) {
    glGenTextures(ctx, n, buffers)
}
// Mesa: src/mesa/main/bufferobj.c _mesa_BindBuffer
pub fn glBindBufferARB(_ctx: &mut Context, target: u32, buffer: u32) {
    w(|f| f.bind_buffer(target, buffer))
}
pub fn glDeleteBuffersARB(ctx: &mut Context, n: u32, buffers: u32) {
    // Mesa: main/bufferobj.c _mesa_DeleteBuffers: n < 0 is GL_INVALID_VALUE (K21).
    if (n as i32) < 0 {
        return w(|f| f.set_error(0x0501));
    }
    let mut names = Vec::new();
    for i in 0..n {
        let at = buffers.wrapping_add(i.wrapping_mul(4));
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 4) else {
            return crate::guest::bad_pointer("glDeleteBuffersARB", at);
        };
        if let &[b0, b1, b2, b3] = b {
            names.push(u32::from_le_bytes([b0, b1, b2, b3]));
        }
    }
    w(|f| {
        for k in names {
            f.delete_buffer(ctx, k);
        }
    })
}
pub fn glIsBufferARB(_ctx: &mut Context, buffer: u32) -> u32 {
    with(|f| f.buffers.contains_key(&buffer) as u32).unwrap_or(0)
}
// Wine: include/wine/wgl.h glBufferDataARB
pub fn glBufferDataARB(ctx: &mut Context, target: u32, size: u32, data: u32, _usage: u32) {
    w(|f| f.buffer_data(ctx, target, size, data))
}
pub fn glBufferSubDataARB(ctx: &mut Context, target: u32, offset: u32, size: u32, data: u32) {
    w(|f| f.buffer_sub_data(&ctx.memory, target, offset, size, data))
}
pub fn glGetBufferSubDataARB(ctx: &mut Context, target: u32, offset: u32, size: u32, data: u32) {
    w(|f| f.get_buffer_sub_data(&mut ctx.memory, target, offset, size, data))
}
pub fn glMapBufferARB(ctx: &mut Context, target: u32, _access: u32) -> u32 {
    with(|f| f.map_buffer(ctx, target)).unwrap_or(0)
}
// Wine: include/wine/wgl.h glGetBufferPointervARB
pub fn glGetBufferPointervARB(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    if let Some(Some(pointer)) = with(|f| f.buffer_map_pointer(target, pname)) {
        write_map_pointer(ctx, "glGetBufferPointerv", params, pointer);
    }
}
/// Write a mapped buffer's pointer to the program's `void **params`: 8 bytes in a 64-bit one.
pub(crate) fn write_map_pointer(ctx: &mut Context, call: &str, params: u32, pointer: u32) {
    let bytes = u64::from(pointer).to_le_bytes();
    let wrote = if ctx.cpu.long_mode() {
        crate::guest::write_user(&mut ctx.memory, params, &bytes)
    } else {
        crate::guest::write_user(&mut ctx.memory, params, &pointer.to_le_bytes())
    };
    if !wrote {
        crate::guest::bad_pointer(call, params);
    }
}
pub fn glUnmapBufferARB(ctx: &mut Context, target: u32) -> u32 {
    with(|f| f.unmap_buffer(ctx, target) as u32).unwrap_or(0)
}
pub fn glGetBufferParameterivARB(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let v = with(|f| match pname {
        0x8764 => f.buffer_size(target) as i32, // BUFFER_SIZE
        0x8765 => 0x88E8,                       // BUFFER_USAGE: DYNAMIC_DRAW
        0x88BB => 0x88BA,                       // BUFFER_ACCESS: READ_WRITE
        _ => 0,
    })
    .unwrap_or(0);
    ctx.memory.write::<i32>(params, v);
}

// ---- Programs.

pub fn glGenProgramsARB(ctx: &mut Context, n: u32, programs: u32) {
    glGenTextures(ctx, n, programs)
}
/// Mesa: main/arbprogram.c _mesa_DeleteProgramsARB (n < 0 is GL_INVALID_VALUE).
pub fn glDeleteProgramsARB(ctx: &mut Context, n: u32, programs: u32) {
    if (n as i32) < 0 {
        return w(|f| f.set_error(0x0501));
    }
    let mut names = Vec::new();
    for i in 0..n {
        let at = programs.wrapping_add(i.wrapping_mul(4));
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 4) else {
            return crate::guest::bad_pointer("glDeleteProgramsARB", at);
        };
        if let &[b0, b1, b2, b3] = b {
            names.push(u32::from_le_bytes([b0, b1, b2, b3]));
        }
    }
    w(|f| {
        for k in names {
            f.delete_program(k);
        }
    })
}
pub fn glIsProgramARB(_ctx: &mut Context, program: u32) -> u32 {
    with(|f| f.is_program(program) as u32).unwrap_or(0)
}
// Mesa: src/mesa/main/arbprogram.c _mesa_BindProgramARB
pub fn glBindProgramARB(_ctx: &mut Context, target: u32, program: u32) {
    w(|f| {
        f.note_bound(program);
        if target == e::VERTEX_PROGRAM {
            f.st.vp = program;
        } else {
            f.st.fp = program;
        }
    })
}
/// Mesa: main/dlist.c save_ProgramStringARB replay.
pub fn program_string_str(target: u32, text: &str) {
    w(|f| f.program_string(target, text));
}
// Mesa: src/mesa/main/arbprogram.c _mesa_ProgramStringARB (opengl32's glProgramStringARB goes
// to the driver)
pub fn glProgramStringARB(ctx: &mut Context, target: u32, _format: u32, len: u32, string: u32) {
    // Mesa (Wine's opengl32 forwards to it) copies `len` bytes of the string, which faults past
    // the guest memory: here no program (guest::bad_pointer).
    let Some(text) = crate::guest::user_bytes(&ctx.memory, string, len as usize)
        .map(|b| String::from_utf8_lossy(b).into_owned())
    else {
        crate::guest::bad_pointer("glProgramStringARB", string);
        return;
    };
    w(|f| f.program_string(target, &text))
}
fn env_param(f: &mut Front, target: u32, index: u32, v: [f32; 4]) {
    let env = if target == e::VERTEX_PROGRAM {
        &mut f.st.vp_env
    } else {
        &mut f.st.fp_env
    };
    if let Some(p) = env.get_mut(index as usize) {
        *p = v;
    }
}
pub fn glProgramEnvParameter4fARB(
    _ctx: &mut Context,
    target: u32,
    index: u32,
    x: f32,
    y: f32,
    z: f32,
    ww: f32,
) {
    w(|f| env_param(f, target, index, [x, y, z, ww]))
}
pub fn glProgramEnvParameter4fvARB(ctx: &mut Context, target: u32, index: u32, params: u32) {
    let v = f4(ctx, params);
    w(|f| env_param(f, target, index, v))
}
pub fn glProgramLocalParameter4fARB(
    _ctx: &mut Context,
    target: u32,
    index: u32,
    x: f32,
    y: f32,
    z: f32,
    ww: f32,
) {
    w(|f| f.program_local(target, index, [x, y, z, ww]))
}
pub fn glProgramLocalParameter4fvARB(ctx: &mut Context, target: u32, index: u32, params: u32) {
    let v = f4(ctx, params);
    w(|f| f.program_local(target, index, v))
}
pub fn glGetProgramivARB(ctx: &mut Context, _target: u32, pname: u32, params: u32) {
    let v = match pname {
        0x88B6 => 1,             // PROGRAM_UNDER_NATIVE_LIMITS
        0x88B4 | 0x88B5 => 96,   // MAX_PROGRAM_LOCAL/ENV_PARAMETERS
        0x88A1 | 0x88A3 => 1024, // MAX_PROGRAM_(NATIVE_)INSTRUCTIONS
        0x88A5 | 0x88A7 => 32,   // MAX_PROGRAM_(NATIVE_)TEMPORARIES
        0x88A9 | 0x88AB => 96,   // MAX_PROGRAM_(NATIVE_)PARAMETERS
        0x88AD | 0x88AF => 16,   // MAX_PROGRAM_(NATIVE_)ATTRIBS
        0x880B..=0x8810 => 1024, // MAX_PROGRAM_*_INSTRUCTIONS (fragment)
        _ => 0,
    };
    put_i32s(ctx, params, &[v]);
}

// ---- Frame.

pub fn glFinish(_ctx: &mut Context) {}
pub fn glFlush(_ctx: &mut Context) {}
pub fn glDrawBuffer(_ctx: &mut Context, _mode: u32) {}
pub fn glReadBuffer(_ctx: &mut Context, _mode: u32) {}
pub fn glHint(_ctx: &mut Context, _target: u32, _mode: u32) {}
/// OpenGL 1.1 spec 2.13.7 / Mesa: main/light.c _mesa_ShadeModel.
pub fn glShadeModel(_ctx: &mut Context, mode: u32) {
    w(|f| match mode {
        0x1D00 | 0x1D01 => f.st.shade_model = mode,
        _ => f.set_error(0x0500), // GL_INVALID_ENUM
    })
}
pub fn glLineWidth(_ctx: &mut Context, _width: f32) {}
pub fn glPointSize(_ctx: &mut Context, size: f32) {
    // WebGPU rasterises points one pixel wide; GL's wide points (GL 1.1 spec 3.3) aren't drawn.
    // Size 1 is GL's default and what is drawn, so only other sizes are a fake.
    if size != 1.0 {
        crate::faked::faked!(kind: "flag", "opengl32", "glPointSize != 1 ignored: points are one pixel (WebGPU has no wide points)");
    }
}
pub fn glDepthBoundsEXT(_ctx: &mut Context, _zmin: f64, _zmax: f64) {}

/// glReadPixels: the frame read back as RGBA8 and packed as the program asks (every colour
/// format and component type of GL 1.1, opengl32/pack.rs); the program's memory for pixels
/// outside the framebuffer is left as it was (Mesa: main/image.c _mesa_clip_readpixels). Mesa: src/mesa/main/readpix.c _mesa_ReadnPixelsARB, pack.c _mesa_pack_rgba_span_float.
#[allow(clippy::too_many_arguments)]
pub fn glReadPixels(
    ctx: &mut Context,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if (width as i32) < 0 || (height as i32) < 0 {
        // GL 1.1 spec 4.3.2 (Mesa: main/readpix.c _mesa_ReadnPixelsARB).
        with(|f| f.set_error(0x0501)); // GL_INVALID_VALUE
        return;
    }
    const GL_STENCIL_INDEX: u32 = 0x1901;
    const GL_DEPTH_COMPONENT: u32 = 0x1902;
    let is_zs = matches!(format, GL_DEPTH_COMPONENT | GL_STENCIL_INDEX);
    if is_zs {
        if !crate::opengl32::pack::zs_supported(ty) {
            crate::faked::faked!(
                "gl",
                "glReadPixels of depth/stencil with GL_BITMAP or packed type: nothing written"
            );
            with(|f| f.warn(format!("glReadPixels of format {format:#x} type {ty:#x}")));
            return;
        }
    } else if !crate::opengl32::pack::supported(format, ty) {
        crate::faked::faked!(
            "gl",
            "glReadPixels of a colour-index format or a packed type: nothing written"
        );
        with(|f| f.warn(format!("glReadPixels of format {format:#x} type {ty:#x}")));
        return;
    }
    let Some(((bw, bh), align)) = with(|f| (f.size(), f.st.pack_alignment.max(1) as usize)) else {
        return;
    };
    // Only the part inside the framebuffer is read and written (opengl32::pack::clip, as
    // Mesa's _mesa_clip_readpixels): the program's size can't make this allocate more than
    // the framebuffer. GLint coordinates.
    let fb = (i64::from(bw), i64::from(bh));
    let rect = [x, y, width, height].map(|v| i64::from(v as i32));
    let [rx, ry, rw, rh] = rect;
    let Some(c) = crate::opengl32::pack::clip(rx, ry, rw, rh, fb) else {
        return;
    };
    let read_w = (c.x as u32).saturating_add(c.w as u32).min(bw);
    let read_h = (c.y as u32).saturating_add(c.h as u32).min(bh);
    let rw_stride = read_w as usize;
    let (cx, cy) = (c.x as usize, c.y as usize);
    let rows = if is_zs {
        let Some(px) = with(|f| {
            if format == GL_DEPTH_COMPONENT {
                f.read_depth_rect(read_w, read_h)
            } else {
                f.read_stencil_rect(read_w, read_h)
            }
        }) else {
            return;
        };
        let mut packed = Vec::new();
        for j in 0..c.h {
            let row_base = cy
                .saturating_add(j)
                .saturating_mul(rw_stride)
                .saturating_add(cx);
            for i in 0..c.w {
                let off = row_base.saturating_add(i).saturating_mul(4);
                let Some(&[r, g, b, _]) = px.get(off..off.saturating_add(4)) else {
                    continue;
                };
                if format == GL_DEPTH_COMPONENT {
                    let v = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                    let d = (v as f32 / 16_777_215.0).clamp(0.0, 1.0);
                    packed.extend_from_slice(&crate::opengl32::pack::depth_bytes(ty, d));
                } else {
                    packed.extend_from_slice(&crate::opengl32::pack::stencil_bytes(ty, r));
                }
            }
        }
        let Some(rows) = crate::opengl32::pack::place_single(&packed, c, width as usize, ty, align)
        else {
            return;
        };
        rows
    } else {
        let Some(px) = with(|f| f.read_back_rect(read_w, read_h)) else {
            return;
        };
        let Some(n) = c.w.checked_mul(c.h).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        let mut rgba = vec![0u8; n];
        let row = c.w.saturating_mul(4);
        for j in 0..c.h {
            let k = cy
                .saturating_add(j)
                .saturating_mul(rw_stride)
                .saturating_add(cx)
                .saturating_mul(4);
            let at = j.saturating_mul(row);
            let (Some(p), Some(d)) = (
                px.get(k..k.saturating_add(row)),
                rgba.get_mut(at..at.saturating_add(row)),
            ) else {
                continue;
            };
            for (o, b) in d.iter_mut().zip(p) {
                *o = *b;
            }
        }
        let Some(rows) = crate::opengl32::pack::place(&rgba, c, width as usize, format, ty, align)
        else {
            return;
        };
        rows
    };
    // A row past the program's memory: Windows faults in the driver; here the call stops
    // there (guest::bad_pointer).
    for (off, row) in rows {
        let at = pixels.checked_add(off);
        if !at.is_some_and(|at| crate::guest::write_bytes(&mut ctx.memory, at, &row)) {
            return crate::guest::bad_pointer("glReadPixels", at.unwrap_or(pixels));
        }
    }
}

/// SwapBuffers with the compatibility front end current.
// Wine: dlls/opengl32/wgl.c wglSwapBuffers, the export that calls this (opengl32/pixelformat.rs):
// the current context's back buffer is presented.
// provenance: wine-informed dlls/opengl32/wgl.c wglSwapBuffers
pub fn swap_buffers(ctx: &mut Context) {
    crate::idle::progress(crate::idle::Progress::Frame);
    // A frame is a point where other threads get their turn: id Tech 4's map-load wipe
    // presents frames until its async thread (a waitable timer's) has advanced the tic count,
    // and that thread can't run while this one holds the turn.
    crate::gil::yield_now();
    let presented = with(|f| f.swap()).is_some();
    if presented {
        crate::pace::before_present(ctx);
    }
    if crate::user32::shown_by_page() {
        // In the browser the page shows the frame: it counts as presented (user32
        // present_shown), as Direct3D 9's and opengl32's do (issue 2556). With no front end
        // nothing was presented, and nothing counts.
        if presented {
            crate::user32::present_shown();
        }
    } else {
        // Natively the player read the frame back at Present (webgpu/native.rs).
        #[cfg(not(target_family = "wasm"))]
        crate::webgpu::native::show(ctx);
    }
    let _ = ctx;
}

/// The front end is one global: the tests that use it run one at a time.
#[cfg(test)]
pub(crate) static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// ARB_multitexture's and EXT_compiled_vertex_array's entry points against their specs and Mesa.
#[cfg(test)]
mod multitexture_tests {
    use super::*;

    const GL_TEXTURE0: u32 = 0x84C0;

    use super::TEST_SERIAL as SERIAL;

    fn setup() -> (std::sync::MutexGuard<'static, ()>, Context) {
        let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = crate::test_util::context();
        super::fresh();
        // A clean slate: unit 0 active, no pending error.
        with(|f| {
            f.st.active = 0;
            f.st.client_active = 0;
            f.error = 0;
        });
        (guard, ctx)
    }

    #[test]
    fn active_texture_selects_and_rejects() {
        let (_g, mut ctx) = setup();
        glActiveTextureARB(&mut ctx, GL_TEXTURE0 + 2);
        assert_eq!(with(|f| f.st.active), Some(2));
        assert_eq!(glGetError(&mut ctx), 0);
        // One past the last unit: INVALID_ENUM, the active unit unchanged (Mesa active_texture).
        glActiveTextureARB(&mut ctx, GL_TEXTURE0 + UNITS as u32);
        assert_eq!(with(|f| f.st.active), Some(2));
        assert_eq!(glGetError(&mut ctx), GL_INVALID_ENUM);
        assert_eq!(glGetError(&mut ctx), 0, "glGetError clears the flag");
        glActiveTextureARB(&mut ctx, 0);
        assert_eq!(glGetError(&mut ctx), GL_INVALID_ENUM);
        // The range accepted is what GL_MAX_TEXTURE_UNITS_ARB reports.
        assert_eq!(with(|f| get(f, 0x84E2)).flatten(), Some(vec![UNITS as f32]));
    }

    #[test]
    fn client_active_texture_selects_and_rejects() {
        let (_g, mut ctx) = setup();
        glClientActiveTextureARB(&mut ctx, GL_TEXTURE0 + 1);
        assert_eq!(with(|f| f.st.client_active), Some(1));
        glClientActiveTextureARB(&mut ctx, GL_TEXTURE0 + 99);
        assert_eq!(with(|f| f.st.client_active), Some(1));
        assert_eq!(glGetError(&mut ctx), GL_INVALID_ENUM);
    }

    #[test]
    fn multitexcoord_sets_its_unit_only() {
        let (_g, mut ctx) = setup();
        let before = with(|f| f.st.units[0].texcoord).unwrap();
        // (s, t) with r = 0 and q = 1 (GL 1.3 spec 2.7), on the unit named, whichever is active.
        glMultiTexCoord2fARB(&mut ctx, GL_TEXTURE0 + 1, 0.25, 0.75);
        assert_eq!(
            with(|f| f.st.units[1].texcoord),
            Some([0.25, 0.75, 0.0, 1.0])
        );
        assert_eq!(with(|f| f.st.units[0].texcoord), Some(before));
        assert_eq!(glGetError(&mut ctx), 0);
    }

    #[test]
    fn lock_arrays_is_a_hint() {
        let (_g, mut ctx) = setup();
        glActiveTextureARB(&mut ctx, GL_TEXTURE0 + 1);
        glLockArraysEXT(&mut ctx, 0, 16);
        glUnlockArraysEXT(&mut ctx);
        // No error and no state change (EXT_compiled_vertex_array; Mesa main/varray.c).
        assert_eq!(glGetError(&mut ctx), 0);
        assert_eq!(with(|f| f.st.active), Some(1));
    }
}

/// A new compat context, the old ones deleted.
#[cfg(test)]
pub(crate) fn fresh() {
    super::drop_front();
    super::create(64, 64);
}

#[cfg(test)]
#[path = "exports_tests_retro.rs"]
mod tests_retro;

#[cfg(test)]
#[path = "tests_matrix_stack.rs"]
mod tests_matrix_stack;

#[cfg(test)]
#[path = "tests_fog.rs"]
mod tests_fog;

#[cfg(test)]
#[path = "tests_shade_model.rs"]
mod tests_shade_model;

#[cfg(test)]
#[path = "tests_draw_pixels.rs"]
mod tests_draw_pixels;

#[cfg(test)]
#[path = "tests_zs_read.rs"]
mod tests_zs_read;

#[cfg(test)]
#[path = "tests_clip_geom.rs"]
mod tests_clip_geom;

#[cfg(test)]
#[path = "tests_copytex_base.rs"]
mod tests_copytex_base;

#[cfg(test)]
#[path = "tests_attrib.rs"]
mod tests_attrib;
