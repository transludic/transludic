//! OpenGL 1.x fixed-function vertex and fragment stages as WGSL, per state key: what a GL
//! compatibility front end draws with when no ARB program is enabled (or for the stage that
//! has none). The interface and conventions are the ARB programs' (d3d9/wgsl.rs in GL mode:
//! VOUT_GL, `gl_pos`, group 0 blocks, group 1 textures as `T<n>`/`S<n>` at 2n/2n+1), so any
//! vertex half links with any fragment half.
//!
//! Vertex stage: the position by the MVP's rows exactly as an ARB_position_invariant program
//! computes it; the color from the color array or the current color; per texture unit, its
//! coordinates from the unit's array (or current value) or its texgen (object linear, eye
//! linear, sphere map, reflection map, normal map), times the texture matrix. Lighting and fog
//! aren't modelled (id Tech 4 uses neither).
//!
//! Fragment stage: the texture units in order, each with its environment (MODULATE, REPLACE,
//! DECAL, BLEND, ADD, or ARB_texture_env_combine's functions, operands, sources and scales,
//! DOT3 included), then the alpha test.

use std::fmt::Write;

/// Texgen modes (per coordinate).
pub const TG_OFF: u8 = 0;
pub const TG_OBJECT: u8 = 1;
pub const TG_EYE: u8 = 2;
pub const TG_SPHERE: u8 = 3;
pub const TG_REFLECTION: u8 = 4;
pub const TG_NORMAL: u8 = 5;

pub const UNITS: usize = 8;

/// The vertex stage's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VsKey {
    /// Arrays present: bit 0 position, 1 color, 2 normal, 8 + n texcoord n.
    pub arrays: u16,
    /// Units whose coordinates the fragment stage reads (bit per unit).
    pub units: u8,
    /// Per unit, per coordinate (s, t, r, q): TG_*.
    pub texgen: [[u8; 4]; UNITS],
    /// Units with a texture matrix that isn't the identity.
    pub tex_matrix: u8,
}

/// Where a vertex stage's values sit in its block (vec4s from its base).
pub struct VsLayout {
    pub size: u32,
}

/// The vertex block's rows: 0 gl_pos's pf, 1 current color, 2 current normal, 3..11 current
/// texcoords, 11..15 MVP rows, 15..19 modelview rows, 19..22 the normal matrix's rows, then per
/// unit 8 rows: the texture matrix's 4 and the texgen planes (s, t, r, q; object or eye as the
/// coordinate's mode says).
pub const VB_COLOR: u32 = 1;
pub const VB_NORMAL: u32 = 2;
pub const VB_TEXCOORD: u32 = 3;
pub const VB_MVP: u32 = 11;
pub const VB_MODELVIEW: u32 = 15;
pub const VB_NORMAL_MATRIX: u32 = 19;
pub const VB_UNITS: u32 = 22;
pub const VB_SIZE: u32 = VB_UNITS + 8 * UNITS as u32;

/// The fixed-function vertex stage. Inputs: location 0 position, 3 color, 2 normal, 8 + n
/// texcoord n (the ARB programs' aliasing).
pub fn vertex(k: &VsKey) -> String {
    let mut s = String::new();
    s.push_str(crate::d3d9::wgsl::BINDINGS);
    s.push_str(crate::d3d9::wgsl::VOUT_GL);
    s.push_str(crate::d3d9::wgsl::GL_POS);
    s.push_str(crate::d3d9::wgsl::DID);
    s.push_str(
        "@vertex\nfn main(@builtin(instance_index) iid: u32, @builtin(vertex_index) vid: u32",
    );
    let has = |b: u16| k.arrays & b != 0;
    s.push_str(", @location(0) vs_in0: vec4f");
    if has(2) {
        s.push_str(", @location(3) vs_in3: vec4f");
    }
    if has(4) {
        s.push_str(", @location(2) vs_in2: vec4f");
    }
    for u in 0..UNITS {
        if k.units & (1 << u) != 0 && has(1 << (8 + u)) {
            let _ = write!(s, ", @location({}) vs_in{}: vec4f", 8 + u, 8 + u);
        }
    }
    s.push_str(") -> VOut {\n    let did = d3d_did(iid, vid);\n    let vb = HD[did].x;\n");
    // Rows are read as `D[cb + n]` like a translated program's constants (cb = vb here), so the
    // position below is the same text as an ARB_position_invariant program's.
    s.push_str("    let cb = vb;\n    let v0 = vec4f(vs_in0);\n");
    s.push_str("    var oPos = vec4f(0.0, 0.0, 0.0, 1.0);\n");
    for (c, comp) in ['x', 'y', 'z', 'w'].iter().enumerate() {
        let _ = writeln!(
            s,
            "    {{ let w_ = vec4f(dot(v0, D[cb + {}u])); oPos.{comp} = w_.{comp}; }}",
            VB_MVP + c as u32
        );
    }
    s.push_str("    var o: VOut;\n    o.did = did;\n");
    if has(2) {
        s.push_str("    o.c0 = saturate(vs_in3);\n");
    } else {
        let _ = writeln!(s, "    o.c0 = saturate(D[cb + {VB_COLOR}u]);");
    }
    // Eye-space position for user clip planes (carried in c1, unused by GL FFP) and texgen.
    let _ = writeln!(
        s,
        "    let eye = vec4f(dot(v0, D[cb + {0}u]), dot(v0, D[cb + {1}u]), dot(v0, D[cb + {2}u]), dot(v0, D[cb + {3}u]));",
        VB_MODELVIEW,
        VB_MODELVIEW + 1,
        VB_MODELVIEW + 2,
        VB_MODELVIEW + 3
    );
    s.push_str("    o.c1 = eye;\n");
    // Signed eye-space z interpolated across primitives; abs(vin.fog) per fragment avoids
    // over-fogging primitives straddling the eye plane (GL 1.1 spec 3.9, Mesa #15407).
    s.push_str("    o.fog = eye.z;\n");
    // Eye-space normal, when a texgen needs it.
    let needs = |m: &[u8]| {
        (0..UNITS).any(|u| k.units & (1 << u) != 0 && k.texgen[u].iter().any(|g| m.contains(g)))
    };
    if needs(&[TG_SPHERE, TG_REFLECTION, TG_NORMAL]) {
        if has(4) {
            s.push_str("    let nobj = vs_in2.xyz;\n");
        } else {
            let _ = writeln!(s, "    let nobj = D[cb + {VB_NORMAL}u].xyz;");
        }
        let _ = writeln!(
            s,
            "    let neye = normalize(vec3f(dot(nobj, D[cb + {0}u].xyz), dot(nobj, D[cb + {1}u].xyz), dot(nobj, D[cb + {2}u].xyz)));",
            VB_NORMAL_MATRIX,
            VB_NORMAL_MATRIX + 1,
            VB_NORMAL_MATRIX + 2
        );
        s.push_str("    let ueye = normalize(eye.xyz);\n    let refl = ueye - 2.0 * neye * dot(neye, ueye);\n");
    }
    for u in 0..UNITS {
        if k.units & (1 << u) == 0 {
            let _ = writeln!(s, "    o.t{u} = vec4f(0.0, 0.0, 0.0, 1.0);");
            continue;
        }
        let base = VB_UNITS + 8 * u as u32;
        let src = if has(1 << (8 + u)) {
            format!("vec4f(vs_in{})", 8 + u)
        } else {
            format!("D[cb + {}u]", VB_TEXCOORD + u as u32)
        };
        let _ = writeln!(s, "    var tc{u} = {src};");
        for (c, comp) in ['x', 'y', 'z', 'w'].iter().enumerate() {
            let plane = base + 4 + c as u32;
            let e = match k.texgen[u][c] {
                TG_OBJECT => format!("dot(v0, D[cb + {plane}u])"),
                TG_EYE => format!("dot(eye, D[cb + {plane}u])"),
                TG_SPHERE => {
                    let m = "(2.0 * sqrt(refl.x * refl.x + refl.y * refl.y + (refl.z + 1.0) * (refl.z + 1.0)))";
                    match c {
                        0 => format!("refl.x / {m} + 0.5"),
                        1 => format!("refl.y / {m} + 0.5"),
                        _ => continue,
                    }
                }
                TG_REFLECTION => match c {
                    0..=2 => format!("refl[{c}]"),
                    _ => continue,
                },
                TG_NORMAL => match c {
                    0..=2 => format!("neye[{c}]"),
                    _ => continue,
                },
                _ => continue,
            };
            let _ = writeln!(s, "    tc{u}.{comp} = {e};");
        }
        if k.tex_matrix & (1 << u) != 0 {
            let _ = writeln!(
                s,
                "    tc{u} = vec4f(dot(tc{u}, D[cb + {0}u]), dot(tc{u}, D[cb + {1}u]), dot(tc{u}, D[cb + {2}u]), dot(tc{u}, D[cb + {3}u]));",
                base,
                base + 1,
                base + 2,
                base + 3
            );
        }
        let _ = writeln!(s, "    o.t{u} = tc{u};");
    }
    s.push_str("    o.pos = gl_pos(oPos, D[vb]);\n    return o;\n}\n");
    s
}

/// Texture environment modes (GL enums kept as small codes).
pub const ENV_MODULATE: u8 = 0;
pub const ENV_REPLACE: u8 = 1;
pub const ENV_DECAL: u8 = 2;
pub const ENV_BLEND: u8 = 3;
pub const ENV_ADD: u8 = 4;
pub const ENV_COMBINE: u8 = 5;

/// Combine functions.
pub const C_REPLACE: u8 = 0;
pub const C_MODULATE: u8 = 1;
pub const C_ADD: u8 = 2;
pub const C_ADD_SIGNED: u8 = 3;
pub const C_INTERPOLATE: u8 = 4;
pub const C_SUBTRACT: u8 = 5;
pub const C_DOT3_RGB: u8 = 6;
pub const C_DOT3_RGBA: u8 = 7;

/// Combine sources: 0 texture, 1 constant, 2 primary color, 3 previous, 4 + n texture n.
pub const S_TEXTURE: u8 = 0;
pub const S_CONSTANT: u8 = 1;
pub const S_PRIMARY: u8 = 2;
pub const S_PREVIOUS: u8 = 3;

/// One texture unit's runtime texenv/combine configuration (packed into the pixel uniform
/// block at `PB_UNIT_CFG + u` so changing glTexEnv state never recompiles WGSL or pipelines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UnitCfg {
    pub mode: u8,
    /// The texture's base format gives color / alpha (GL's texture function tables).
    pub has_rgb: bool,
    pub has_alpha: bool,
    /// An INTENSITY texture (I in every channel): GL_BLEND and GL_ADD treat its alpha as a
    /// color, not as a factor (GL 1.3 spec table 3.23 and ARB_texture_env_add's table).
    pub intensity: bool,
    /// Texture base internal format swizzle for GPU-copied textures (glCopyTexImage2D):
    /// 0 RGBA, 1 RGB, 2 ALPHA, 3 LUMINANCE, 4 LUMINANCE_ALPHA, 5 INTENSITY.
    pub base: u8,
    /// Combine: function, (source, operand) x 3, scale (0 1x, 1 2x, 2 4x); rgb then alpha.
    /// Operands: 0 SRC_COLOR, 1 ONE_MINUS_SRC_COLOR, 2 SRC_ALPHA, 3 ONE_MINUS_SRC_ALPHA.
    pub rgb: (u8, [(u8, u8); 3], u8),
    pub alpha: (u8, [(u8, u8); 3], u8),
}

/// The fragment stage's key: only texture target/dimension per unit and alpha test.
/// Per-unit texenv/combine parameters live in the pixel uniform block (`PB_UNIT_CFG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PsKey {
    /// Per unit: 0 off, 1 2D, 2 cube, 3 3D.
    pub targets: [u8; UNITS],
    /// The alpha test as d3d9's FragCommon has it (D3DCMPFUNC, 0 none).
    pub alpha_func: u8,
}

/// The pixel block: d3d9's PS_HEADER rows (row 0 x: alpha reference 0..255, y: clip plane
/// enable mask; row 1: fog color; row 2: fog mode/end/inv_range/density), then each unit's
/// environment color (`PB_ENV + u`), then each unit's packed texenv/combine config
/// (`PB_UNIT_CFG + u`), then eye-space user clip planes 0..5 (`PB_CLIP_PLANES + i`).
pub const PB_ENV: u32 = crate::d3d9::wgsl::PS_HEADER;
pub const PB_UNIT_CFG: u32 = PB_ENV + UNITS as u32;
pub const PB_CLIP_PLANES: u32 = PB_UNIT_CFG + UNITS as u32;
pub const PB_SIZE: u32 = PB_CLIP_PLANES + 6;

/// Pack a unit's texenv/combine parameters into 4 exact small-integer floats for `PB_UNIT_CFG`.
/// Every packed field fits well within 23-bit mantissa precision (< 2^18), avoiding bitcast or
/// subnormal issues across WebGPU backends.
pub fn pack_unit_cfg(u: &UnitCfg) -> [f32; 4] {
    let meta = u32::from(u.mode & 7)
        | (u32::from(u.has_rgb) << 3)
        | (u32::from(u.has_alpha) << 4)
        | (u32::from(u.intensity) << 5)
        | (u32::from(u.rgb.0 & 7) << 6)
        | (u32::from(u.alpha.0 & 7) << 9)
        | (u32::from(u.base & 7) << 12);
    let pack_args = |args: [(u8, u8); 3]| -> u32 {
        let mut out = 0u32;
        for (i, &(src, op)) in args.iter().enumerate() {
            let entry = u32::from(src & 15) | (u32::from(op & 3) << 4);
            out |= entry << i.saturating_mul(6);
        }
        out
    };
    let rgb_args = pack_args(u.rgb.1);
    let alpha_args = pack_args(u.alpha.1);
    let scales = u32::from(u.rgb.2 & 3) | (u32::from(u.alpha.2 & 3) << 2);
    [
        meta as f32,
        rgb_args as f32,
        alpha_args as f32,
        scales as f32,
    ]
}

const TEXENV_HELPERS: &str = "
fn gl_tex_src(code: u32, cur: vec4f, env: vec4f, prim: vec4f, prev: vec4f, texs: array<vec4f, 8>) -> vec4f {
    switch (code) {
        case 0u: { return cur; }
        case 1u: { return env; }
        case 2u: { return prim; }
        case 3u: { return prev; }
        case 4u: { return texs[0]; }
        case 5u: { return texs[1]; }
        case 6u: { return texs[2]; }
        case 7u: { return texs[3]; }
        case 8u: { return texs[4]; }
        case 9u: { return texs[5]; }
        case 10u: { return texs[6]; }
        default: { return texs[7]; }
    }
}
fn gl_op_rgb(s: vec4f, op: u32) -> vec3f {
    switch (op) {
        case 0u: { return s.rgb; }
        case 1u: { return vec3f(1.0) - s.rgb; }
        case 2u: { return vec3f(s.a); }
        default: { return vec3f(1.0 - s.a); }
    }
}
fn gl_op_a(s: vec4f, op: u32) -> f32 {
    if (op == 0u || op == 2u) { return s.a; }
    return 1.0 - s.a;
}
fn gl_comb_rgb(f: u32, a0: vec3f, a1: vec3f, a2: vec3f) -> vec3f {
    switch (f) {
        case 0u: { return a0; }
        case 1u: { return a0 * a1; }
        case 2u: { return a0 + a1; }
        case 3u: { return a0 + a1 - vec3f(0.5); }
        case 4u: { return a0 * a2 + a1 * (vec3f(1.0) - a2); }
        case 5u: { return a0 - a1; }
        case 6u, 7u: { return vec3f(4.0 * dot(a0 - vec3f(0.5), a1 - vec3f(0.5))); }
        default: { return a0; }
    }
}
fn gl_comb_a(f: u32, a0: f32, a1: f32, a2: f32) -> f32 {
    switch (f) {
        case 0u: { return a0; }
        case 1u: { return a0 * a1; }
        case 2u: { return a0 + a1; }
        case 3u: { return a0 + a1 - 0.5; }
        case 4u: { return a0 * a2 + a1 * (1.0 - a2); }
        case 5u: { return a0 - a1; }
        default: { return a0; }
    }
}
fn gl_swizzle_base(t_raw: vec4f, cfg: vec4f) -> vec4f {
    let base = (u32(cfg.x) >> 12u) & 7u;
    if (base == 1u) { return vec4f(t_raw.rgb, 1.0); }
    else if (base == 2u) { return vec4f(0.0, 0.0, 0.0, t_raw.a); }
    else if (base == 3u) { return vec4f(t_raw.rrr, 1.0); }
    else if (base == 4u) { return vec4f(t_raw.rrr, t_raw.a); }
    else if (base == 5u) { return vec4f(t_raw.r); }
    return t_raw;
}
fn gl_apply_unit(t: vec4f, env: vec4f, cfg: vec4f, prim: vec4f, prev: vec4f, texs: array<vec4f, 8>) -> vec4f {
    let um = u32(cfg.x);
    let mode = um & 7u;
    let has_rgb = (um & 8u) != 0u;
    let has_alpha = (um & 16u) != 0u;
    let intensity = (um & 32u) != 0u;
    var c = prev.rgb;
    var a = prev.a;
    switch (mode) {
        case 1u: {
            c = select(prev.rgb, t.rgb, has_rgb);
            a = select(prev.a, t.a, has_alpha);
        }
        case 2u: {
            c = select(t.rgb, mix(prev.rgb, t.rgb, t.a), has_alpha);
            a = prev.a;
        }
        case 3u: {
            c = select(prev.rgb, mix(prev.rgb, env.rgb, t.rgb), has_rgb);
            a = select(select(prev.a, prev.a * t.a, has_alpha), mix(prev.a, env.a, t.a), intensity);
        }
        case 4u: {
            c = select(prev.rgb, prev.rgb + t.rgb, has_rgb);
            a = select(select(prev.a, prev.a * t.a, has_alpha), prev.a + t.a, intensity);
        }
        case 5u: {
            let fr = (um >> 6u) & 7u;
            let fa = (um >> 9u) & 7u;
            let ra = u32(cfg.y);
            let aa = u32(cfg.z);
            let sc = u32(cfg.w);
            let r0 = gl_op_rgb(gl_tex_src(ra & 15u, t, env, prim, prev, texs), (ra >> 4u) & 3u);
            let r1 = gl_op_rgb(gl_tex_src((ra >> 6u) & 15u, t, env, prim, prev, texs), (ra >> 10u) & 3u);
            let r2 = gl_op_rgb(gl_tex_src((ra >> 12u) & 15u, t, env, prim, prev, texs), (ra >> 16u) & 3u);
            let a0 = gl_op_a(gl_tex_src(aa & 15u, t, env, prim, prev, texs), (aa >> 4u) & 3u);
            let a1 = gl_op_a(gl_tex_src((aa >> 6u) & 15u, t, env, prim, prev, texs), (aa >> 10u) & 3u);
            let a2 = gl_op_a(gl_tex_src((aa >> 12u) & 15u, t, env, prim, prev, texs), (aa >> 16u) & 3u);
            let sr = f32(1u << (sc & 3u));
            let sa = f32(1u << ((sc >> 2u) & 3u));
            if (fr == 6u || fr == 7u) {
                c = gl_comb_rgb(fr, r0, r1, r2);
            } else {
                c = gl_comb_rgb(fr, r0, r1, r2) * sr;
            }
            if (fr == 7u) {
                a = c.x;
            } else {
                a = gl_comb_a(fa, a0, a1, a2) * sa;
            }
        }
        default: {
            c = select(prev.rgb, prev.rgb * t.rgb, has_rgb);
            a = select(prev.a, prev.a * t.a, has_alpha);
        }
    }
    return saturate(vec4f(c, a));
}
";

/// The fixed-function fragment stage.
pub fn fragment(k: &PsKey) -> String {
    let mut s = String::from("diagnostic(off, derivative_uniformity);\n");
    s.push_str(crate::d3d9::wgsl::BINDINGS);
    s.push_str(crate::d3d9::wgsl::VOUT_GL);
    let any_tex = k.targets.iter().any(|&t| t != 0);
    for (n, &target) in k.targets.iter().enumerate() {
        let t = match target {
            1 => "texture_2d<f32>",
            2 => "texture_cube<f32>",
            3 => "texture_3d<f32>",
            _ => continue,
        };
        let _ = writeln!(
            s,
            "@group(1) @binding({}) var T{n}: {t};\n@group(1) @binding({}) var S{n}: sampler;",
            2 * n,
            2 * n + 1
        );
    }
    if any_tex {
        s.push_str(TEXENV_HELPERS);
    }
    s.push_str(
        "@fragment\nfn main(vin: VOut) -> @location(0) vec4f {\n    let pb = HD[vin.did].y;\n",
    );
    // User clip planes (GL 1.1 spec 2.11): eye-space position in vin.c1, mask in D[pb].y.
    let _ = writeln!(
        s,
        "    let cm = u32(D[pb].y);\n    if (cm != 0u) {{\n        for (var ci = 0u; ci < 6u; ci = ci + 1u) {{\n            if ((cm & (1u << ci)) != 0u && dot(vin.c1, D[pb + {PB_CLIP_PLANES}u + ci]) < 0.0) {{ discard; }}\n        }}\n    }}"
    );
    s.push_str("    let prim = vin.c0;\n    var prev = vin.c0;\n");
    if any_tex {
        let tc = [
            "vin.t0", "vin.t1", "vin.t2", "vin.t3", "vin.t4", "vin.t5", "vin.t6", "vin.t7",
        ];
        s.push_str("    var texs = array<vec4f, 8>(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.0, 1.0));\n");
        // Samples first (uniform control flow), base-format swizzled into texs[n] so crossbar
        // sources (GL_TEXTURE0..GL_TEXTURE7) see each unit's effective base internal format.
        for (n, &target) in k.targets.iter().enumerate() {
            let e = match target {
                1 => format!("textureSample(T{n}, S{n}, {0}.xy / {0}.w)", tc[n]),
                2 => format!("textureSample(T{n}, S{n}, {}.xyz)", tc[n]),
                3 => format!("textureSample(T{n}, S{n}, {0}.xyz / {0}.w)", tc[n]),
                _ => continue,
            };
            let _ = writeln!(
                s,
                "    texs[{n}] = gl_swizzle_base({e}, D[pb + {}u]);",
                PB_UNIT_CFG.saturating_add(n as u32)
            );
        }
        for (n, &target) in k.targets.iter().enumerate() {
            if target == 0 {
                continue;
            }
            let _ = writeln!(
                s,
                "    prev = gl_apply_unit(texs[{n}], D[pb + {}u], D[pb + {}u], prim, prev, texs);",
                PB_ENV.saturating_add(n as u32),
                PB_UNIT_CFG.saturating_add(n as u32)
            );
        }
    }
    s.push_str("    var c = prev;\n");
    // Fixed-function fog (GL 1.1 spec 3.9): blends RGB (not alpha) before alpha test using
    // |z_eye| = abs(vin.fog). D[pb + 1u] = fog color; D[pb + 2u] = (mode, end, inv_range, density).
    s.push_str(
        "    let fm = u32(D[pb + 2u].x);\n\
         if (fm != 0u) {\n\
             let fz = abs(vin.fog);\n\
             var ff = 1.0;\n\
             if (fm == 1u) {\n\
                 ff = (D[pb + 2u].y - fz) * D[pb + 2u].z;\n\
             } else if (fm == 2u) {\n\
                 ff = exp(-D[pb + 2u].w * fz);\n\
             } else {\n\
                 let fd = D[pb + 2u].w * fz;\n\
                 ff = exp(-(fd * fd));\n\
             }\n\
             c = vec4f(mix(D[pb + 1u].rgb, c.rgb, saturate(ff)), c.a);\n\
         }\n",
    );
    crate::d3d9::wgsl::frag_epilogue(
        &mut s,
        crate::d3d9::glsl::FragCommon {
            alpha_func: k.alpha_func,
            fog: 0,
            ..Default::default()
        },
        "c",
    );
    s.push_str("    return c;\n}\n");
    s
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn stages_validate() {
        let mut vk = VsKey {
            arrays: 1 | 2 | 1 << 8,
            units: 0b111,
            ..Default::default()
        };
        vk.texgen[1] = [TG_OBJECT, TG_OBJECT, TG_OFF, TG_OFF];
        vk.texgen[2] = [TG_REFLECTION, TG_REFLECTION, TG_REFLECTION, TG_OFF];
        vk.tex_matrix = 0b10;
        let v = vertex(&vk);
        crate::gl::arb::tests::validate(&v).unwrap_or_else(|e| panic!("{e}\n{v}"));
        let mut pk = PsKey {
            alpha_func: 5,
            ..Default::default()
        };
        pk.targets[0] = 1;
        pk.targets[1] = 2;
        pk.targets[2] = 3;
        let f = fragment(&pk);
        crate::gl::arb::tests::validate(&f).unwrap_or_else(|e| panic!("{e}\n{f}"));
    }

    #[test]
    fn intensity_blend_and_add_alpha() {
        // GL 1.3 spec table 3.23: pack_unit_cfg encodes the intensity bit and mode cleanly,
        // and the generated WGSL evaluates INTENSITY differently for BLEND/ADD vs RGBA.
        let mut pk = PsKey::default();
        pk.targets[0] = 1;
        let f = fragment(&pk);
        crate::gl::arb::tests::validate(&f).unwrap_or_else(|e| panic!("{e}\n{f}"));
        assert!(f.contains("mix(prev.a, env.a, t.a)"), "{f}");
        assert!(f.contains("prev.a + t.a"), "{f}");
        let packed_i = pack_unit_cfg(&UnitCfg {
            mode: ENV_BLEND,
            has_rgb: true,
            has_alpha: true,
            intensity: true,
            ..Default::default()
        });
        let packed_rgba = pack_unit_cfg(&UnitCfg {
            mode: ENV_BLEND,
            has_rgb: true,
            has_alpha: true,
            intensity: false,
            ..Default::default()
        });
        assert_ne!(packed_i[0], packed_rgba[0]);
        assert_eq!((packed_i[0] as u32) & 32, 32);
        assert_eq!((packed_rgba[0] as u32) & 32, 0);
    }
}

#[cfg(test)]
#[path = "tests_ffp_combine_uniform.rs"]
mod tests_ffp_combine_uniform;
