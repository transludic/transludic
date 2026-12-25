//! Lighting state on the GL 1.x front (GL 1.1 spec 2.13, tables 6.9 and 6.10): glLight*,
//! glLightModel*, glMaterial*, glColorMaterial and their queries. The state is kept and read
//! back exactly; drawing doesn't light (glEnable(GL_LIGHTING) is a registered gap, front.rs
//! set_cap). Mesa: main/light.c (_mesa_Lightfv, _mesa_LightModelfv, _mesa_GetLightfv,
//! _mesa_GetMaterialfv, _mesa_ColorMaterial) and vbo/vbo_exec_api.c (vbo_Materialfv).
// provenance: other-MIT src/mesa/main/light.c (the functions marked below; the rest from the GL 1.1 spec 2.13, tables 6.9/6.10)

use super::front;
use super::list;
use crate::Context;

pub const GL_LIGHT0: u32 = 0x4000;
pub const MAX_LIGHTS: u32 = 8;
const GL_AMBIENT: u32 = 0x1200;
const GL_DIFFUSE: u32 = 0x1201;
const GL_SPECULAR: u32 = 0x1202;
const GL_POSITION: u32 = 0x1203;
const GL_SPOT_DIRECTION: u32 = 0x1204;
const GL_SPOT_EXPONENT: u32 = 0x1205;
const GL_SPOT_CUTOFF: u32 = 0x1206;
const GL_CONSTANT_ATTENUATION: u32 = 0x1207;
const GL_LINEAR_ATTENUATION: u32 = 0x1208;
const GL_QUADRATIC_ATTENUATION: u32 = 0x1209;
const GL_EMISSION: u32 = 0x1600;
const GL_SHININESS: u32 = 0x1601;
const GL_AMBIENT_AND_DIFFUSE: u32 = 0x1602;
const GL_COLOR_INDEXES: u32 = 0x1603;
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_FRONT_AND_BACK: u32 = 0x0408;
pub const GL_LIGHT_MODEL_LOCAL_VIEWER: u32 = 0x0b51;
pub const GL_LIGHT_MODEL_TWO_SIDE: u32 = 0x0b52;
pub const GL_LIGHT_MODEL_AMBIENT: u32 = 0x0b53;
pub const GL_LIGHT_MODEL_COLOR_CONTROL: u32 = 0x81f8;
const GL_SINGLE_COLOR: u32 = 0x81f9;
const GL_SEPARATE_SPECULAR_COLOR: u32 = 0x81fa;
pub const GL_COLOR_MATERIAL_FACE: u32 = 0x0b55;
pub const GL_COLOR_MATERIAL_PARAMETER: u32 = 0x0b56;
pub const GL_COLOR_MATERIAL: u32 = 0x0b57;
/// Mesa's MAX_SPOT_EXPONENT and MAX_SHININESS.
const MAX_EXPONENT: f32 = 128.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    ambient: [f32; 4],
    diffuse: [f32; 4],
    specular: [f32; 4],
    /// In eye coordinates (transformed by the modelview matrix when specified).
    position: [f32; 4],
    spot_direction: [f32; 3],
    spot_exponent: f32,
    spot_cutoff: f32,
    attenuation: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    ambient: [f32; 4],
    diffuse: [f32; 4],
    specular: [f32; 4],
    emission: [f32; 4],
    shininess: f32,
    indexes: [f32; 3],
}

impl Default for Material {
    /// Table 6.10.
    fn default() -> Self {
        Material {
            ambient: [0.2, 0.2, 0.2, 1.],
            diffuse: [0.8, 0.8, 0.8, 1.],
            specular: [0., 0., 0., 1.],
            emission: [0., 0., 0., 1.],
            shininess: 0.,
            indexes: [0., 1., 1.],
        }
    }
}

/// The lighting state (one context's).
#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    lights: [Light; MAX_LIGHTS as usize],
    model_ambient: [f32; 4],
    local_viewer: bool,
    two_side: bool,
    color_control: u32,
    /// Front and back.
    material: [Material; 2],
    /// glColorMaterial's face and mode.
    color_material: (u32, u32),
}

impl Default for Lighting {
    /// Table 6.9: light 0's diffuse and specular are white, every other light's black.
    fn default() -> Self {
        let light = |white: bool| Light {
            ambient: [0., 0., 0., 1.],
            diffuse: if white { [1.; 4] } else { [0., 0., 0., 1.] },
            specular: if white { [1.; 4] } else { [0., 0., 0., 1.] },
            position: [0., 0., 1., 0.],
            spot_direction: [0., 0., -1.],
            spot_exponent: 0.,
            spot_cutoff: 180.,
            attenuation: [1., 0., 0.],
        };
        Lighting {
            lights: std::array::from_fn(|i| light(i == 0)),
            model_ambient: [0.2, 0.2, 0.2, 1.],
            local_viewer: false,
            two_side: false,
            color_control: GL_SINGLE_COLOR,
            material: [Material::default(); 2],
            color_material: (GL_FRONT_AND_BACK, GL_AMBIENT_AND_DIFFUSE),
        }
    }
}

/// Table 2.6, GLint: (2c + 1) / (2^32 - 1) (Mesa: main/macros.h INT_TO_FLOAT).
// provenance: other-MIT src/mesa/main/macros.h INT_TO_FLOAT
fn int_to_float(c: i32) -> f32 {
    ((2. * c as f64 + 1.) / 4294967294.) as f32
}

/// 6.1.2: a color component as an integer (Mesa: main/macros.h FLOAT_TO_INT).
// provenance: other-MIT src/mesa/main/macros.h FLOAT_TO_INT
fn float_to_int(x: f32) -> i32 {
    (2147483647.0 * x as f64) as i32
}

/// The light's index, or GL_INVALID_ENUM.
fn light_index(light: u32) -> Option<usize> {
    let i = light.wrapping_sub(GL_LIGHT0);
    if i < MAX_LIGHTS {
        Some(i as usize)
    } else {
        list::error(list::GL_INVALID_ENUM);
        None
    }
}

/// The number of values a glLight pname takes, None for another.
fn light_count(pname: u32) -> Option<u32> {
    match pname {
        GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR | GL_POSITION => Some(4),
        GL_SPOT_DIRECTION => Some(3),
        GL_SPOT_EXPONENT..=GL_QUADRATIC_ATTENUATION => Some(1),
        _ => None,
    }
}

/// Mesa _mesa_Lightfv: the checks and the transformation into eye coordinates.
// provenance: other-MIT src/mesa/main/light.c _mesa_Lightfv
fn light(light: u32, pname: u32, p: [f32; 4]) {
    let Some(i) = light_index(light) else {
        return;
    };
    let [x, y, z, _] = p;
    let invalid = || list::error(list::GL_INVALID_VALUE);
    match pname {
        GL_SPOT_EXPONENT if !(0. ..=MAX_EXPONENT).contains(&x) => return invalid(),
        GL_SPOT_CUTOFF if !(0. ..=90.).contains(&x) && x != 180. => return invalid(),
        GL_CONSTANT_ATTENUATION..=GL_QUADRATIC_ATTENUATION if x < 0. => return invalid(),
        _ if light_count(pname).is_none() => return list::error(list::GL_INVALID_ENUM),
        _ => {}
    }
    // 2.13.2: the position by the modelview matrix, the direction by its upper left 3x3.
    let m = front::modelview();
    // Column-major: column c is m[4c..4c + 4].
    let mul = |v: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|r| {
            m.chunks_exact(4)
                .zip(v)
                .map(|(col, x)| col.get(r).copied().unwrap_or(0.) * x)
                .sum()
        })
    };
    front::lighting(|l| {
        let Some(s) = l.lights.get_mut(i) else {
            return;
        };
        match pname {
            GL_AMBIENT => s.ambient = p,
            GL_DIFFUSE => s.diffuse = p,
            GL_SPECULAR => s.specular = p,
            GL_POSITION => s.position = mul(p),
            GL_SPOT_DIRECTION => {
                let [a, b, c, _] = mul([x, y, z, 0.]);
                s.spot_direction = [a, b, c];
            }
            GL_SPOT_EXPONENT => s.spot_exponent = x,
            GL_SPOT_CUTOFF => s.spot_cutoff = x,
            GL_CONSTANT_ATTENUATION => s.attenuation[0] = x,
            GL_LINEAR_ATTENUATION => s.attenuation[1] = x,
            _ => s.attenuation[2] = x,
        }
    });
}

/// Mesa _mesa_LightModelfv.
// provenance: other-MIT src/mesa/main/light.c _mesa_LightModelfv
fn light_model(pname: u32, p: [f32; 4]) {
    let [x, ..] = p;
    match pname {
        GL_LIGHT_MODEL_AMBIENT => front::lighting(|l| l.model_ambient = p),
        GL_LIGHT_MODEL_LOCAL_VIEWER => front::lighting(|l| l.local_viewer = x != 0.),
        GL_LIGHT_MODEL_TWO_SIDE => front::lighting(|l| l.two_side = x != 0.),
        GL_LIGHT_MODEL_COLOR_CONTROL => {
            let mode = if x == GL_SINGLE_COLOR as f32 {
                GL_SINGLE_COLOR
            } else if x == GL_SEPARATE_SPECULAR_COLOR as f32 {
                GL_SEPARATE_SPECULAR_COLOR
            } else {
                return list::error(list::GL_INVALID_ENUM);
            };
            front::lighting(|l| l.color_control = mode)
        }
        _ => list::error(list::GL_INVALID_ENUM),
    }
}

fn light_model_count(pname: u32) -> u32 {
    if pname == GL_LIGHT_MODEL_AMBIENT {
        4
    } else {
        1
    }
}

/// The faces a glMaterial or glColorMaterial face names, or GL_INVALID_ENUM.
fn faces(face: u32) -> Option<&'static [usize]> {
    match face {
        GL_FRONT => Some(&[0]),
        GL_BACK => Some(&[1]),
        GL_FRONT_AND_BACK => Some(&[0, 1]),
        _ => {
            list::error(list::GL_INVALID_ENUM);
            None
        }
    }
}

fn material_count(pname: u32) -> Option<u32> {
    match pname {
        GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR | GL_EMISSION | GL_AMBIENT_AND_DIFFUSE => Some(4),
        GL_SHININESS => Some(1),
        GL_COLOR_INDEXES => Some(3),
        _ => None,
    }
}

/// Mesa vbo_Materialfv: allowed between glBegin and glEnd.
// provenance: other-MIT src/mesa/vbo/vbo_exec_api.c vbo_Materialfv
fn material(face: u32, pname: u32, p: [f32; 4]) {
    let Some(fs) = faces(face) else {
        return;
    };
    let [x, y, z, _] = p;
    match pname {
        GL_SHININESS if !(0. ..=MAX_EXPONENT).contains(&x) => {
            return list::error(list::GL_INVALID_VALUE);
        }
        _ if material_count(pname).is_none() => return list::error(list::GL_INVALID_ENUM),
        _ => {}
    }
    front::lighting(|l| {
        for &f in fs {
            let Some(m) = l.material.get_mut(f) else {
                continue;
            };
            match pname {
                GL_AMBIENT => m.ambient = p,
                GL_DIFFUSE => m.diffuse = p,
                GL_SPECULAR => m.specular = p,
                GL_EMISSION => m.emission = p,
                GL_AMBIENT_AND_DIFFUSE => (m.ambient, m.diffuse) = (p, p),
                GL_SHININESS => m.shininess = x,
                _ => m.indexes = [x, y, z],
            }
        }
    });
}

/// GL 1.1 spec 2.13.3: with GL_COLOR_MATERIAL on, the material parameters glColorMaterial
/// names track the current color. They are copied in when tracking stops or changes, and
/// read through `material_value` while it is on (so they always equal the current color).
pub fn commit_color_material() {
    if !front::is_enabled(GL_COLOR_MATERIAL) {
        return;
    }
    let c = front::current_color();
    let (face, mode) = front::lighting(|l| l.color_material);
    let Some(fs) = faces(face) else {
        return;
    };
    front::lighting(|l| {
        for &f in fs {
            if let Some(m) = l.material.get_mut(f) {
                set_tracked(m, mode, c);
            }
        }
    });
}

fn set_tracked(m: &mut Material, mode: u32, c: [f32; 4]) {
    match mode {
        GL_AMBIENT => m.ambient = c,
        GL_DIFFUSE => m.diffuse = c,
        GL_SPECULAR => m.specular = c,
        GL_EMISSION => m.emission = c,
        _ => (m.ambient, m.diffuse) = (c, c),
    }
}

/// Mesa _mesa_ColorMaterial.
// provenance: other-MIT src/mesa/main/light.c _mesa_ColorMaterial
fn color_material(face: u32, mode: u32) {
    if faces(face).is_none() {
        return;
    }
    if !matches!(
        mode,
        GL_EMISSION | GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR | GL_AMBIENT_AND_DIFFUSE
    ) {
        return list::error(list::GL_INVALID_ENUM);
    }
    commit_color_material();
    front::lighting(|l| l.color_material = (face, mode));
}

/// What a lighting pname of glGet* returns, None for another.
pub(crate) fn query(pname: u32) -> Option<Vec<f64>> {
    let l = front::lighting(|l| Some(l.clone()))?;
    let v = |x: &[f32]| x.iter().map(|&x| f64::from(x)).collect();
    let b = |x: bool| vec![if x { 1. } else { 0. }];
    Some(match pname {
        GL_LIGHT_MODEL_AMBIENT => v(&l.model_ambient),
        GL_LIGHT_MODEL_LOCAL_VIEWER => b(l.local_viewer),
        GL_LIGHT_MODEL_TWO_SIDE => b(l.two_side),
        GL_LIGHT_MODEL_COLOR_CONTROL => vec![f64::from(l.color_control)],
        GL_COLOR_MATERIAL_FACE => vec![f64::from(l.color_material.0)],
        GL_COLOR_MATERIAL_PARAMETER => vec![f64::from(l.color_material.1)],
        0x0d31 => vec![f64::from(MAX_LIGHTS)], // GL_MAX_LIGHTS
        _ => return None,
    })
}

/// glGetLight*'s values for a light and pname, None after recording the error.
// provenance: other-MIT src/mesa/main/light.c _mesa_GetLightfv
fn light_value(light: u32, pname: u32) -> Option<Vec<f32>> {
    if !list::outside_begin_end() {
        return None;
    }
    let i = light_index(light)?;
    let Some(s) = front::lighting(|l| l.lights.get(i).copied()) else {
        return None;
    };
    Some(match pname {
        GL_AMBIENT => s.ambient.to_vec(),
        GL_DIFFUSE => s.diffuse.to_vec(),
        GL_SPECULAR => s.specular.to_vec(),
        GL_POSITION => s.position.to_vec(),
        GL_SPOT_DIRECTION => s.spot_direction.to_vec(),
        GL_SPOT_EXPONENT => vec![s.spot_exponent],
        GL_SPOT_CUTOFF => vec![s.spot_cutoff],
        GL_CONSTANT_ATTENUATION..=GL_QUADRATIC_ATTENUATION => {
            let [c, l, q] = s.attenuation;
            vec![match pname {
                GL_CONSTANT_ATTENUATION => c,
                GL_LINEAR_ATTENUATION => l,
                _ => q,
            }]
        }
        _ => {
            list::error(list::GL_INVALID_ENUM);
            return None;
        }
    })
}

/// glGetMaterial*'s values: GL_FRONT or GL_BACK only (Mesa _mesa_GetMaterialfv).
// provenance: other-MIT src/mesa/main/light.c _mesa_GetMaterialfv
fn material_value(face: u32, pname: u32) -> Option<Vec<f32>> {
    if !list::outside_begin_end() {
        return None;
    }
    let f = match face {
        GL_FRONT => 0,
        GL_BACK => 1,
        _ => {
            list::error(list::GL_INVALID_ENUM);
            return None;
        }
    };
    let (mut m, (cface, cmode)) =
        front::lighting(|l| l.material.get(f).copied().map(|m| (m, l.color_material)))?;
    if front::is_enabled(GL_COLOR_MATERIAL) && (cface == GL_FRONT_AND_BACK || cface == face) {
        set_tracked(&mut m, cmode, front::current_color());
    }
    Some(match pname {
        GL_AMBIENT => m.ambient.to_vec(),
        GL_DIFFUSE => m.diffuse.to_vec(),
        GL_SPECULAR => m.specular.to_vec(),
        GL_EMISSION => m.emission.to_vec(),
        GL_SHININESS => vec![m.shininess],
        GL_COLOR_INDEXES => m.indexes.to_vec(),
        _ => {
            list::error(list::GL_INVALID_ENUM);
            return None;
        }
    })
}

/// Read `n` values of type T at `p`, as floats, into a 4-array (the rest 0).
fn read<T>(ctx: &Context, p: u32, n: u32, f: impl Fn(T) -> f32) -> [f32; 4]
where
    T: zerocopy::FromBytes + zerocopy::Immutable + zerocopy::KnownLayout + Copy,
{
    let size = std::mem::size_of::<T>() as u32;
    let mut out = [0f32; 4];
    for (i, o) in (0..n).zip(out.iter_mut()) {
        *o = f(ctx.memory.read::<T>(p.wrapping_add(i.wrapping_mul(size))));
    }
    out
}

fn write_f(ctx: &mut Context, p: u32, v: &[f32]) {
    for (i, &x) in (0u32..).zip(v) {
        ctx.memory
            .write::<f32>(p.wrapping_add(i.wrapping_mul(4)), x);
    }
}

fn write_i(ctx: &mut Context, p: u32, v: &[i32]) {
    for (i, &x) in (0u32..).zip(v) {
        ctx.memory
            .write::<i32>(p.wrapping_add(i.wrapping_mul(4)), x);
    }
}

/// Compiled with the values read now (GL 1.1 spec 5.4); run outside glBegin/glEnd.
fn light_cmd(l: u32, pname: u32, p: [f32; 4]) {
    if list::save(move |_| light_cmd(l, pname, p)) || !list::outside_begin_end() {
        return;
    }
    light(l, pname, p);
}

fn light_model_cmd(pname: u32, p: [f32; 4]) {
    if list::save(move |_| light_model_cmd(pname, p)) || !list::outside_begin_end() {
        return;
    }
    light_model(pname, p);
}

/// glMaterial may come between glBegin and glEnd (2.6.3).
fn material_cmd(face: u32, pname: u32, p: [f32; 4]) {
    if list::save(move |_| material_cmd(face, pname, p)) {
        return;
    }
    material(face, pname, p);
}

/// The compatibility front has no lighting state: registered.
fn compat_gap() {
    crate::faked::faked!(
        "opengl32",
        "fixed-function lighting state (glLight*, glLightModel*, glMaterial*, glColorMaterial) ignored on the compatibility front"
    );
}

// Mesa: mesa/main/light.c _mesa_Lightf (the value first, the rest 0)
#[win32_derive::dllexport(nolock)]
pub fn glLightf(_ctx: &mut Context, light: u32, pname: u32, param: f32) {
    if crate::gl::active() {
        return compat_gap();
    }
    light_cmd(light, pname, [param, 0., 0., 0.]);
}

// Mesa: mesa/main/light.c _mesa_Lighti, _mesa_Lightiv (an integer as is)
#[win32_derive::dllexport(nolock)]
pub fn glLighti(_ctx: &mut Context, light: u32, pname: u32, param: i32) {
    if crate::gl::active() {
        return compat_gap();
    }
    light_cmd(light, pname, [param as f32, 0., 0., 0.]);
}

// Mesa: mesa/main/light.c _mesa_Lightfv
#[win32_derive::dllexport(nolock)]
pub fn glLightfv(ctx: &mut Context, light: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let n = light_count(pname).unwrap_or(1);
    light_cmd(light, pname, read::<f32>(ctx, params, n, |x| x));
}

// Mesa: mesa/main/light.c _mesa_Lightiv (colors by INT_TO_FLOAT, the rest as is)
#[win32_derive::dllexport(nolock)]
pub fn glLightiv(ctx: &mut Context, light: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let n = light_count(pname).unwrap_or(1);
    let color = matches!(pname, GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR);
    let p = read::<i32>(ctx, params, n, |x| {
        if color { int_to_float(x) } else { x as f32 }
    });
    light_cmd(light, pname, p);
}

// Mesa: mesa/main/light.c _mesa_LightModelf
#[win32_derive::dllexport(nolock)]
pub fn glLightModelf(_ctx: &mut Context, pname: u32, param: f32) {
    if crate::gl::active() {
        return compat_gap();
    }
    light_model_cmd(pname, [param, 0., 0., 0.]);
}

// Mesa: mesa/main/light.c _mesa_LightModeli
#[win32_derive::dllexport(nolock)]
pub fn glLightModeli(_ctx: &mut Context, pname: u32, param: i32) {
    if crate::gl::active() {
        return compat_gap();
    }
    light_model_cmd(pname, [param as f32, 0., 0., 0.]);
}

// Mesa: mesa/main/light.c _mesa_LightModelfv
#[win32_derive::dllexport(nolock)]
pub fn glLightModelfv(ctx: &mut Context, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    light_model_cmd(
        pname,
        read::<f32>(ctx, params, light_model_count(pname), |x| x),
    );
}

// Mesa: mesa/main/light.c _mesa_LightModeliv (the ambient color by INT_TO_FLOAT)
#[win32_derive::dllexport(nolock)]
pub fn glLightModeliv(ctx: &mut Context, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let color = pname == GL_LIGHT_MODEL_AMBIENT;
    let p = read::<i32>(ctx, params, light_model_count(pname), |x| {
        if color { int_to_float(x) } else { x as f32 }
    });
    light_model_cmd(pname, p);
}

// Mesa: mesa/vbo/vbo_exec_api.c vbo_Materialfv (through _mesa_Materialf)
#[win32_derive::dllexport(nolock)]
pub fn glMaterialf(_ctx: &mut Context, face: u32, pname: u32, param: f32) {
    if crate::gl::active() {
        return compat_gap();
    }
    material_cmd(face, pname, [param, 0., 0., 0.]);
}

// Mesa: mesa/vbo/vbo_exec_api.c vbo_Materialfv (through _mesa_Materiali)
#[win32_derive::dllexport(nolock)]
pub fn glMateriali(_ctx: &mut Context, face: u32, pname: u32, param: i32) {
    if crate::gl::active() {
        return compat_gap();
    }
    material_cmd(face, pname, [param as f32, 0., 0., 0.]);
}

// Mesa: mesa/vbo/vbo_exec_api.c vbo_Materialfv
#[win32_derive::dllexport(nolock)]
pub fn glMaterialfv(ctx: &mut Context, face: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let n = material_count(pname).unwrap_or(1);
    material_cmd(face, pname, read::<f32>(ctx, params, n, |x| x));
}

// Mesa: mesa/main/light.c _mesa_Materialiv (colors by INT_TO_FLOAT, the rest as is)
#[win32_derive::dllexport(nolock)]
pub fn glMaterialiv(ctx: &mut Context, face: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let n = material_count(pname).unwrap_or(1);
    let color = matches!(
        pname,
        GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR | GL_EMISSION | GL_AMBIENT_AND_DIFFUSE
    );
    let p = read::<i32>(ctx, params, n, |x| {
        if color { int_to_float(x) } else { x as f32 }
    });
    material_cmd(face, pname, p);
}

// Mesa: mesa/main/light.c _mesa_ColorMaterial
#[win32_derive::dllexport(nolock)]
pub fn glColorMaterial(_ctx: &mut Context, face: u32, mode: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    if list::save(move |c| glColorMaterial(c, face, mode)) || !list::outside_begin_end() {
        return;
    }
    color_material(face, mode);
}

// Mesa: mesa/main/light.c _mesa_GetLightfv
#[win32_derive::dllexport(nolock)]
pub fn glGetLightfv(ctx: &mut Context, light: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    if let Some(v) = light_value(light, pname) {
        write_f(ctx, params, &v);
    }
}

// Mesa: mesa/main/light.c _mesa_GetLightiv (colors by FLOAT_TO_INT, the rest truncated)
#[win32_derive::dllexport(nolock)]
pub fn glGetLightiv(ctx: &mut Context, light: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let color = matches!(pname, GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR);
    if let Some(v) = light_value(light, pname) {
        let v: Vec<i32> = v
            .iter()
            .map(|&x| if color { float_to_int(x) } else { x as i32 })
            .collect();
        write_i(ctx, params, &v);
    }
}

// Mesa: mesa/main/light.c _mesa_GetMaterialfv
#[win32_derive::dllexport(nolock)]
pub fn glGetMaterialfv(ctx: &mut Context, face: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    if let Some(v) = material_value(face, pname) {
        write_f(ctx, params, &v);
    }
}

// Mesa: mesa/main/light.c _mesa_GetMaterialiv (colors by FLOAT_TO_INT, the rest rounded)
#[win32_derive::dllexport(nolock)]
pub fn glGetMaterialiv(ctx: &mut Context, face: u32, pname: u32, params: u32) {
    if crate::gl::active() {
        return compat_gap();
    }
    let color = matches!(pname, GL_AMBIENT | GL_DIFFUSE | GL_SPECULAR | GL_EMISSION);
    if let Some(v) = material_value(face, pname) {
        let v: Vec<i32> = v
            .iter()
            .map(|&x| {
                if color {
                    float_to_int(x)
                } else {
                    x.round() as i32
                }
            })
            .collect();
        write_i(ctx, params, &v);
    }
}
