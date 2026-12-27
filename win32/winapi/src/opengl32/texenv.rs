//! The texture environment on the GL 1.x front (GL 1.1 spec 3.8.5 and table 3.11, queried as
//! in 6.1.3): GL_TEXTURE_ENV_MODE and GL_TEXTURE_ENV_COLOR, which the renderer's fragment
//! shader applies (render.rs). The modes are GL 1.1's (GL_MODULATE, GL_DECAL, GL_BLEND,
//! GL_REPLACE) and GL_ADD, which Mesa accepts unconditionally (GL 1.3 table 3.23).
//! Mesa: main/texenv.c _mesa_texenvfv_indexed, set_env_mode, set_env_color,
//! _mesa_gettexenvfv_indexed, _mesa_gettexenviv_indexed.
//!
//! Also glGetTexLevelParameter*, the texture images' state (6.1.3, table 6.15; front.rs
//! tex_level_parameter).
// provenance: other-MIT src/mesa/main/texenv.c (the functions marked below; the rest from the GL 1.1 spec 3.8.5, table 3.11)

use super::front;
use super::list;
use crate::Context;

pub const GL_TEXTURE_ENV: u32 = 0x2300;
pub const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
pub const GL_TEXTURE_ENV_COLOR: u32 = 0x2201;
pub const GL_MODULATE: u32 = 0x2100;
pub const GL_DECAL: u32 = 0x2101;
pub const GL_BLEND: u32 = 0x0be2;
pub const GL_REPLACE: u32 = 0x1e01;
pub const GL_ADD: u32 = 0x0104;
/// EXT_texture's GL_REPLACE_EXT, which Mesa takes as GL_REPLACE (set_env_mode).
const GL_REPLACE_EXT: u32 = 0x8062;
/// ARB_texture_env_combine's mode: not advertised here (GL_EXTENSIONS is empty).
const GL_COMBINE: u32 = 0x8570;

/// The texture environment (table 6.13's texture group: GL_MODULATE, color (0, 0, 0, 0)).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TexEnv {
    pub mode: u32,
    /// Clamped to [0, 1] when specified (3.8.5; Mesa set_env_color).
    pub color: [f32; 4],
}

impl Default for TexEnv {
    fn default() -> Self {
        TexEnv {
            mode: GL_MODULATE,
            color: [0.; 4],
        }
    }
}

impl TexEnv {
    /// The mode as the renderer's shader numbers it (render.rs FRAGMENT).
    pub fn shader_mode(&self) -> i32 {
        match self.mode {
            GL_REPLACE => 2,
            GL_DECAL => 3,
            GL_BLEND => 4,
            GL_ADD => 5,
            _ => 1, // GL_MODULATE
        }
    }
}

/// Table 2.6, GLint: (2c + 1) / (2^32 - 2) (Mesa: main/macros.h INT_TO_FLOAT, as glTexEnviv
/// converts GL_TEXTURE_ENV_COLOR).
// provenance: other-MIT src/mesa/main/macros.h INT_TO_FLOAT
fn int_to_float(c: i32) -> f32 {
    ((2. * c as f64 + 1.) / 4294967294.) as f32
}

/// 6.1.2: a color component returned as an integer (Mesa: main/macros.h FLOAT_TO_INT).
// provenance: other-MIT src/mesa/main/macros.h FLOAT_TO_INT
fn float_to_int(x: f32) -> i32 {
    (2147483647.0 * x as f64) as i32
}

/// glTexEnvfv's work, with the values as Mesa passes them on (a scalar form's value first,
/// the rest 0).
// provenance: other-MIT src/mesa/main/texenv.c _mesa_texenvfv_indexed set_env_mode set_env_color
fn set(target: u32, pname: u32, p: [f32; 4]) {
    if target != GL_TEXTURE_ENV {
        // GL_TEXTURE_FILTER_CONTROL_EXT (EXT_texture_lod_bias) and GL_POINT_SPRITE are
        // extensions' targets, not advertised here: GL 1.1's error (3.8.5, 2.5).
        return list::error(list::GL_INVALID_ENUM);
    }
    let [first, ..] = p;
    match pname {
        GL_TEXTURE_ENV_MODE => {
            // Mesa: (GLenum) (GLint) param[0].
            let mode = match first as i32 as u32 {
                m @ (GL_MODULATE | GL_DECAL | GL_BLEND | GL_REPLACE | GL_ADD) => m,
                GL_REPLACE_EXT => GL_REPLACE,
                GL_COMBINE => {
                    // Mesa takes it; this front has no combiners and doesn't advertise
                    // ARB_texture_env_combine, so it is GL 1.1's GL_INVALID_ENUM.
                    crate::faked::faked!(
                        "opengl32",
                        "GL_COMBINE texture environment on the GL 1.x front: GL_INVALID_ENUM (no ARB_texture_env_combine)"
                    );
                    return list::error(list::GL_INVALID_ENUM);
                }
                _ => return list::error(list::GL_INVALID_ENUM),
            };
            front::set_tex_env(|e| e.mode = mode);
        }
        GL_TEXTURE_ENV_COLOR => {
            let color = p.map(|c| c.max(0.).min(1.));
            front::set_tex_env(|e| e.color = color);
        }
        _ => list::error(list::GL_INVALID_ENUM),
    }
}

/// Run now or compile into the open display list (with the values read at compile time,
/// 5.4).
fn command(target: u32, pname: u32, p: [f32; 4]) {
    if list::save(move |_| command(target, pname, p)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::tex_env_values(target, pname, p);
        return;
    }
    set(target, pname, p);
}

/// The number of values a pname takes (one but for GL_TEXTURE_ENV_COLOR), so a pointer form
/// reads no more than the caller passed.
fn count(pname: u32) -> u32 {
    if pname == GL_TEXTURE_ENV_COLOR { 4 } else { 1 }
}

// Mesa: mesa/main/texenv.c _mesa_TexEnvf
#[win32_derive::dllexport(nolock)]
pub fn glTexEnvf(_ctx: &mut Context, target: u32, pname: u32, param: f32) {
    command(target, pname, [param, 0., 0., 0.]);
}

// Mesa: mesa/main/texenv.c _mesa_TexEnvi
#[win32_derive::dllexport(nolock)]
pub fn glTexEnvi(_ctx: &mut Context, target: u32, pname: u32, param: i32) {
    // Mesa _mesa_TexEnvi: (GLfloat) param.
    command(target, pname, [param as f32, 0., 0., 0.]);
}

// Mesa: mesa/main/texenv.c _mesa_TexEnvfv
#[win32_derive::dllexport(nolock)]
pub fn glTexEnvfv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    let mut p = [0f32; 4];
    for (i, v) in (0..count(pname)).zip(p.iter_mut()) {
        *v = ctx
            .memory
            .read::<f32>(params.wrapping_add(i.wrapping_mul(4)));
    }
    command(target, pname, p);
}

// Mesa: mesa/main/texenv.c _mesa_TexEnviv
#[win32_derive::dllexport(nolock)]
pub fn glTexEnviv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    // Mesa _mesa_TexEnviv: the color by INT_TO_FLOAT, anything else (GLfloat) param[0].
    let mut p = [0f32; 4];
    for (i, v) in (0..count(pname)).zip(p.iter_mut()) {
        let c = ctx
            .memory
            .read::<i32>(params.wrapping_add(i.wrapping_mul(4)));
        *v = if pname == GL_TEXTURE_ENV_COLOR {
            int_to_float(c)
        } else {
            c as f32
        };
    }
    command(target, pname, p);
}

/// What glGetTexEnv* returns: Err(()) after recording GL_INVALID_ENUM.
enum Value {
    Mode(u32),
    Color([f32; 4]),
}

// provenance: other-MIT src/mesa/main/texenv.c _mesa_GetTexEnvfv
fn get(target: u32, pname: u32) -> Option<Value> {
    if !list::outside_begin_end() {
        return None;
    }
    let env = front::tex_env();
    match (target, pname) {
        (GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE) => Some(Value::Mode(env.mode)),
        (GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR) => Some(Value::Color(env.color)),
        _ => {
            list::error(list::GL_INVALID_ENUM);
            None
        }
    }
}

// Mesa: mesa/main/texenv.c _mesa_GetTexEnvfv
#[win32_derive::dllexport(nolock)]
pub fn glGetTexEnvfv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return;
        }
        match crate::gl::exports::get_tex_env(target, pname) {
            Some((true, c)) => {
                for (i, x) in (0u32..).zip(c) {
                    ctx.memory
                        .write::<f32>(params.wrapping_add(i.wrapping_mul(4)), x);
                }
            }
            Some((false, v)) => ctx.memory.write::<f32>(params, v[0]),
            None => list::error(list::GL_INVALID_ENUM),
        }
        return;
    }
    match get(target, pname) {
        Some(Value::Mode(m)) => ctx.memory.write::<f32>(params, m as f32),
        Some(Value::Color(c)) => {
            for (i, x) in (0u32..).zip(c) {
                ctx.memory
                    .write::<f32>(params.wrapping_add(i.wrapping_mul(4)), x);
            }
        }
        None => {}
    }
}

// Mesa: mesa/main/texenv.c _mesa_GetTexEnviv
#[win32_derive::dllexport(nolock)]
pub fn glGetTexEnviv(ctx: &mut Context, target: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return;
        }
        match crate::gl::exports::get_tex_env(target, pname) {
            Some((true, c)) => {
                for (i, x) in (0u32..).zip(c) {
                    ctx.memory
                        .write::<i32>(params.wrapping_add(i.wrapping_mul(4)), float_to_int(x));
                }
            }
            Some((false, v)) => ctx.memory.write::<i32>(params, v[0] as i32),
            None => list::error(list::GL_INVALID_ENUM),
        }
        return;
    }
    match get(target, pname) {
        Some(Value::Mode(m)) => ctx.memory.write::<i32>(params, m as i32),
        Some(Value::Color(c)) => {
            for (i, x) in (0u32..).zip(c) {
                ctx.memory
                    .write::<i32>(params.wrapping_add(i.wrapping_mul(4)), float_to_int(x));
            }
        }
        None => {}
    }
}

// Mesa: mesa/main/texparam.c _mesa_GetTexLevelParameteriv
#[win32_derive::dllexport(nolock)]
pub fn glGetTexLevelParameteriv(
    ctx: &mut Context,
    target: u32,
    level: i32,
    pname: u32,
    params: u32,
) {
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glGetTexLevelParameteriv(
            ctx,
            target as _,
            level as _,
            pname as _,
            params as _,
        );
        return;
    }
    if let Some(v) = front::tex_level_parameter(target, level, pname) {
        ctx.memory.write::<i32>(params, v);
    }
}

// Mesa: mesa/main/texparam.c _mesa_GetTexLevelParameterfv
#[win32_derive::dllexport(nolock)]
pub fn glGetTexLevelParameterfv(
    ctx: &mut Context,
    target: u32,
    level: i32,
    pname: u32,
    params: u32,
) {
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return;
        }
        // Mesa: main/texparam.c get_tex_level_parameter: a negative or out-of-range level
        // sets GL_INVALID_VALUE and writes nothing.
        let Some(v) = crate::gl::with(|f| {
            if level < 0 || f.bad_level(target, level as u32) {
                f.set_error(list::GL_INVALID_VALUE);
                None
            } else {
                Some(f.level_parameter(target, level as u32, pname))
            }
        })
        .flatten() else {
            return;
        };
        ctx.memory.write::<f32>(params, v as f32);
        return;
    }
    if let Some(v) = front::tex_level_parameter(target, level, pname) {
        ctx.memory.write::<f32>(params, v as f32);
    }
}
