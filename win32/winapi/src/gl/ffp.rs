//! OpenGL 1.x fixed-function vertex and fragment stages as WGSL, per state key: what a GL
//! compatibility front end draws with when no ARB program is enabled (or for the stage that
//! has none). The interface and conventions are the ARB programs' (d3d9/wgsl.rs in GL mode:
//! VOUT_GL, `gl_pos`, group 0 blocks, group 1 textures as `T<n>`/`S<n>` at 2n/2n+1), so any
//! vertex half links with any fragment half.
//!
//! Vertex stage: the position by the MVP's rows exactly as an ARB_position_invariant program
//! computes it; the color from the color array or the current color; per texture unit, its
//! coordinates from the unit's array (or current value) or its texgen (object linear, eye
//! linear, sphere map, reflection map, normal map), times the texture matrix. Lighting isn't
//! modelled; fog and clip-plane eye positions are emitted only when enabled in the key.
//!
//! Fragment stage: specialised per active texture unit's environment (MODULATE, REPLACE,
//! DECAL, BLEND, ADD, or ARB_texture_env_combine's functions, operands, sources and scales,
//! DOT3 ARB and EXT included), optional clip planes, optional fog, then the alpha test.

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
    /// Whether fixed-function fog is enabled (passes eye.z in o.fog).
    pub fog: bool,
    /// Whether any user clip plane is enabled.
    pub clip: bool,
    /// Whether glShadeModel(GL_FLAT) is active (marks c0 @interpolate(flat)).
    pub flat: bool,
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

/// The VOut struct: VOUT_GL for plain shaders, with `@interpolate(flat)` on `c0` when flat
/// shading is active and `@location(14) eye: vec4f` appended when user clip planes are enabled
/// so secondary color `c1` is never repurposed.
fn vout(clip: bool, flat: bool) -> String {
    let mut s = crate::d3d9::wgsl::VOUT_GL.to_string();
    if flat {
        s = s.replace(
            "@location(0) c0: vec4f,",
            "@location(0) @interpolate(flat) c0: vec4f,",
        );
    }
    if clip {
        s.truncate(s.len().saturating_sub("};\n".len()));
        s.push_str("    @location(14) eye: vec4f,\n};\n");
    }
    s
}

/// The fixed-function vertex stage. Inputs: location 0 position, 3 color, 2 normal, 8 + n
/// texcoord n (the ARB programs' aliasing).
pub fn vertex(k: &VsKey) -> String {
    let mut s = String::new();
    s.push_str(crate::d3d9::wgsl::BINDINGS);
    s.push_str(&vout(k.clip, k.flat));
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
    // Eye-space position and normal, only when texgen, fog, or clip planes need them.
    let needs = |m: &[u8]| {
        (0..UNITS).any(|u| k.units & (1 << u) != 0 && k.texgen[u].iter().any(|g| m.contains(g)))
    };
    let need_eye = k.fog || k.clip || needs(&[TG_EYE, TG_SPHERE, TG_REFLECTION, TG_NORMAL]);
    if need_eye {
        let _ = writeln!(
            s,
            "    let eye = vec4f(dot(v0, D[cb + {0}u]), dot(v0, D[cb + {1}u]), dot(v0, D[cb + {2}u]), dot(v0, D[cb + {3}u]));",
            VB_MODELVIEW,
            VB_MODELVIEW + 1,
            VB_MODELVIEW + 2,
            VB_MODELVIEW + 3
        );
    }
    s.push_str("    o.c1 = vec4f(0.0);\n");
    if k.clip {
        s.push_str("    o.eye = eye;\n");
    }
    // Signed eye-space z interpolated across primitives; abs(vin.fog) per fragment avoids
    // over-fogging primitives straddling the eye plane (GL 1.1 spec 3.9, Mesa #15407).
    if k.fog {
        s.push_str("    o.fog = eye.z;\n");
    } else {
        s.push_str("    o.fog = 0.0;\n");
    }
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
/// GL_DOT3_RGB / GL_DOT3_RGB_ARB (0x86AE): applies GL_RGB_SCALE (Mesa main/ff_fragment_shader.c:643).
pub const C_DOT3_RGB: u8 = 6;
/// GL_DOT3_RGBA / GL_DOT3_RGBA_ARB (0x86AF): applies GL_RGB_SCALE to RGB and GL_ALPHA_SCALE to A.
pub const C_DOT3_RGBA: u8 = 7;
/// GL_DOT3_RGB_EXT (0x8740): skips GL_RGB_SCALE (Mesa main/ff_fragment_shader.c:643).
pub const C_DOT3_RGB_EXT: u8 = 8;
/// GL_DOT3_RGBA_EXT (0x8741): skips both GL_RGB_SCALE and GL_ALPHA_SCALE.
pub const C_DOT3_RGBA_EXT: u8 = 9;

/// Combine sources: 0 texture, 1 constant, 2 primary color, 3 previous, 4 + n texture n.
pub const S_TEXTURE: u8 = 0;
pub const S_CONSTANT: u8 = 1;
pub const S_PRIMARY: u8 = 2;
pub const S_PREVIOUS: u8 = 3;

/// One texture unit's specialised stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Unit {
    /// 0 off, 1 2D, 2 cube, 3 3D.
    pub target: u8,
    pub mode: u8,
    /// The texture's base format gives color / alpha (GL's texture function tables).
    pub has_rgb: bool,
    pub has_alpha: bool,
    /// An INTENSITY texture (I in every channel): GL_BLEND and GL_ADD treat its alpha as a
    /// color, not as a factor (GL 1.3 spec table 3.23 and ARB_texture_env_add's table).
    pub intensity: bool,
    /// Texture base internal format swizzle for GPU-copied textures (glCopyTexImage2D):
    /// 0 RGBA (no swizzle), 1 RGB, 2 ALPHA, 3 LUMINANCE, 4 LUMINANCE_ALPHA, 5 INTENSITY.
    pub base: u8,
    /// Combine: function, (source, operand) x 3, scale (0 1x, 1 2x, 2 4x); rgb then alpha.
    /// Operands: 0 SRC_COLOR, 1 ONE_MINUS_SRC_COLOR, 2 SRC_ALPHA, 3 ONE_MINUS_SRC_ALPHA.
    pub rgb: (u8, [(u8, u8); 3], u8),
    pub alpha: (u8, [(u8, u8); 3], u8),
}

/// The fragment stage's key: specialised to the enabled state so draws pay only for what is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PsKey {
    pub units: [Unit; UNITS],
    /// The alpha test as d3d9's FragCommon has it (D3DCMPFUNC, 0 none).
    pub alpha_func: u8,
    /// Fixed-function fog mode: 0 off, 1 GL_LINEAR, 2 GL_EXP, 3 GL_EXP2.
    pub fog: u8,
    /// Whether any user clip plane is enabled.
    pub clip: bool,
    /// Whether glShadeModel(GL_FLAT) is active (matches VsKey::flat).
    pub flat: bool,
}

/// The pixel block: d3d9's PS_HEADER rows (row 0 x: alpha reference 0..255, y: clip plane
/// enable mask; row 1: fog color; row 2: fog mode/end/inv_range/density), then each unit's
/// environment color (`PB_ENV + u`), and only when `PsKey::clip` is set, eye-space user clip
/// planes 0..5 (`PB_CLIP_PLANES + i`).
pub const PB_ENV: u32 = crate::d3d9::wgsl::PS_HEADER;
pub const PB_SIZE: u32 = PB_ENV + UNITS as u32;
pub const PB_CLIP_PLANES: u32 = PB_SIZE;
pub const PB_SIZE_CLIP: u32 = PB_CLIP_PLANES + 6;

fn operand(src: &str, op: u8, alpha: bool) -> String {
    match (alpha, op) {
        (false, 0) => format!("{src}.rgb"),
        (false, 1) => format!("(vec3f(1.0) - {src}.rgb)"),
        (false, 2) => format!("vec3f({src}.a)"),
        (false, _) => format!("vec3f(1.0 - {src}.a)"),
        (true, 0 | 2) => format!("{src}.a"),
        (true, _) => format!("(1.0 - {src}.a)"),
    }
}

fn combine(f: u8, a: &[String; 3], alpha: bool) -> String {
    let one = if alpha { "1.0" } else { "vec3f(1.0)" };
    let half = if alpha { "0.5" } else { "vec3f(0.5)" };
    match f {
        C_REPLACE => a[0].clone(),
        C_MODULATE => format!("{} * {}", a[0], a[1]),
        C_ADD => format!("{} + {}", a[0], a[1]),
        C_ADD_SIGNED => format!("{} + {} - {half}", a[0], a[1]),
        C_INTERPOLATE => format!("{} * {} + {} * ({one} - {})", a[0], a[2], a[1], a[2]),
        C_SUBTRACT => format!("{} - {}", a[0], a[1]),
        C_DOT3_RGB | C_DOT3_RGBA | C_DOT3_RGB_EXT | C_DOT3_RGBA_EXT => {
            let d = format!("4.0 * dot({} - vec3f(0.5), {} - vec3f(0.5))", a[0], a[1]);
            if alpha { d } else { format!("vec3f({d})") }
        }
        _ => a[0].clone(),
    }
}

/// The fixed-function fragment stage (specialised per state key).
pub fn fragment(k: &PsKey) -> String {
    let mut s = String::from("diagnostic(off, derivative_uniformity);\n");
    s.push_str(crate::d3d9::wgsl::BINDINGS);
    s.push_str(&vout(k.clip, k.flat));
    for (n, u) in k.units.iter().enumerate() {
        let t = match u.target {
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
    s.push_str(
        "@fragment\nfn main(vin: VOut) -> @location(0) vec4f {\n    let pb = HD[vin.did].y;\n",
    );
    if k.clip {
        // User clip planes (GL 1.1 spec 2.11): eye-space position in vin.eye, mask in D[pb].y.
        let _ = writeln!(
            s,
            "    let cm = u32(D[pb].y);\n    for (var ci = 0u; ci < 6u; ci = ci + 1u) {{\n        if ((cm & (1u << ci)) != 0u && dot(vin.eye, D[pb + {PB_CLIP_PLANES}u + ci]) < 0.0) {{ discard; }}\n    }}"
        );
    }
    s.push_str("    let prim = vin.c0;\n    var prev = vin.c0;\n");
    let tc = [
        "vin.t0", "vin.t1", "vin.t2", "vin.t3", "vin.t4", "vin.t5", "vin.t6", "vin.t7",
    ];
    // Samples first (uniform control flow), base-format swizzled when needed so crossbar
    // sources (GL_TEXTURE0..GL_TEXTURE7) see each unit's effective base internal format.
    for (n, u) in k.units.iter().enumerate() {
        let e = match u.target {
            1 => format!("textureSample(T{n}, S{n}, {0}.xy / {0}.w)", tc[n]),
            2 => format!("textureSample(T{n}, S{n}, {}.xyz)", tc[n]),
            3 => format!("textureSample(T{n}, S{n}, {0}.xyz / {0}.w)", tc[n]),
            _ => continue,
        };
        match u.base {
            1 => {
                let _ = writeln!(
                    s,
                    "    let raw{n} = {e};\n    let tex{n} = vec4f(raw{n}.rgb, 1.0);"
                );
            }
            2 => {
                let _ = writeln!(
                    s,
                    "    let raw{n} = {e};\n    let tex{n} = vec4f(0.0, 0.0, 0.0, raw{n}.a);"
                );
            }
            3 => {
                let _ = writeln!(
                    s,
                    "    let raw{n} = {e};\n    let tex{n} = vec4f(raw{n}.rrr, 1.0);"
                );
            }
            4 => {
                let _ = writeln!(
                    s,
                    "    let raw{n} = {e};\n    let tex{n} = vec4f(raw{n}.rrr, raw{n}.a);"
                );
            }
            5 => {
                let _ = writeln!(
                    s,
                    "    let raw{n} = {e};\n    let tex{n} = vec4f(raw{n}.r);"
                );
            }
            _ => {
                let _ = writeln!(s, "    let tex{n} = {e};");
            }
        }
    }
    for (n, u) in k.units.iter().enumerate() {
        if u.target == 0 {
            continue;
        }
        let t = format!("tex{n}");
        let env = format!("D[pb + {}u]", PB_ENV.saturating_add(n as u32));
        let (c, a) = match u.mode {
            ENV_REPLACE => (
                if u.has_rgb {
                    format!("{t}.rgb")
                } else {
                    "prev.rgb".into()
                },
                if u.has_alpha {
                    format!("{t}.a")
                } else {
                    "prev.a".into()
                },
            ),
            ENV_DECAL => (
                if u.has_alpha {
                    format!("mix(prev.rgb, {t}.rgb, {t}.a)")
                } else {
                    format!("{t}.rgb")
                },
                "prev.a".into(),
            ),
            ENV_BLEND => (
                if u.has_rgb {
                    format!("mix(prev.rgb, {env}.rgb, {t}.rgb)")
                } else {
                    "prev.rgb".into()
                },
                // GL 1.3 spec table 3.23, GL_BLEND: Av = Af * At for ALPHA, LUMINANCE_ALPHA
                // and RGBA; Av = Af * (1 - It) + Ac * It for INTENSITY.
                if u.intensity {
                    format!("mix(prev.a, {env}.a, {t}.a)")
                } else if u.has_alpha {
                    format!("prev.a * {t}.a")
                } else {
                    "prev.a".into()
                },
            ),
            ENV_ADD => (
                if u.has_rgb {
                    format!("prev.rgb + {t}.rgb")
                } else {
                    "prev.rgb".into()
                },
                // ARB_texture_env_add (GL 1.3 table 3.23), GL_ADD: Av = Af * At, but Af + It
                // for INTENSITY.
                if u.intensity {
                    format!("prev.a + {t}.a")
                } else if u.has_alpha {
                    format!("prev.a * {t}.a")
                } else {
                    "prev.a".into()
                },
            ),
            ENV_COMBINE => {
                let src = |x: u8| -> String {
                    match x {
                        S_TEXTURE => t.clone(),
                        S_CONSTANT => env.clone(),
                        S_PRIMARY => "prim".into(),
                        S_PREVIOUS => "prev".into(),
                        n => {
                            let idx = (n.saturating_sub(4) as usize).min(UNITS - 1);
                            if k.units.get(idx).is_some_and(|u| u.target != 0) {
                                format!("tex{idx}")
                            } else {
                                "vec4f(0.0, 0.0, 0.0, 1.0)".into()
                            }
                        }
                    }
                };
                let (fr, ar, sr) = u.rgb;
                let (fa, aa, sa) = u.alpha;
                let argr: [String; 3] =
                    std::array::from_fn(|i| operand(&src(ar[i].0), ar[i].1, false));
                let arga: [String; 3] =
                    std::array::from_fn(|i| operand(&src(aa[i].0), aa[i].1, true));
                let scale = |s: u8| match s {
                    1 => " * 2.0",
                    2 => " * 4.0",
                    _ => "",
                };
                // Mesa: main/ff_fragment_shader.c:643 — ARB/core DOT3 applies GL_RGB_SCALE
                // (and GL_ALPHA_SCALE for DOT3_RGBA); only EXT DOT3 skips scaling.
                let c = if matches!(fr, C_DOT3_RGB_EXT | C_DOT3_RGBA_EXT) {
                    format!("({})", combine(fr, &argr, false))
                } else {
                    format!("({}){}", combine(fr, &argr, false), scale(sr))
                };
                let a = match fr {
                    C_DOT3_RGBA => format!("({}){}", combine(fr, &argr, true), scale(sa)),
                    C_DOT3_RGBA_EXT => format!("({})", combine(fr, &argr, true)),
                    _ => format!("({}){}", combine(fa, &arga, true), scale(sa)),
                };
                (c, a)
            }
            // MODULATE
            _ => (
                if u.has_rgb {
                    format!("prev.rgb * {t}.rgb")
                } else {
                    "prev.rgb".into()
                },
                if u.has_alpha {
                    format!("prev.a * {t}.a")
                } else {
                    "prev.a".into()
                },
            ),
        };
        let _ = writeln!(s, "    prev = saturate(vec4f({c}, {a}));");
    }
    s.push_str("    var c = prev;\n");
    if k.fog != 0 {
        // Fixed-function fog (GL 1.1 spec 3.9): blends RGB (not alpha) before alpha test using
        // |z_eye| = abs(vin.fog). D[pb + 1u] = fog color; D[pb + 2u] = (mode, end, inv_range, density).
        let f = match k.fog {
            1 => "(D[pb + 2u].y - abs(vin.fog)) * D[pb + 2u].z",
            2 => "exp(-D[pb + 2u].w * abs(vin.fog))",
            _ => "exp(-(D[pb + 2u].w * abs(vin.fog)) * (D[pb + 2u].w * abs(vin.fog)))",
        };
        let _ = writeln!(
            s,
            "    c = vec4f(mix(D[pb + 1u].rgb, c.rgb, saturate({f})), c.a);"
        );
    }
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
        pk.units[0] = Unit {
            target: 1,
            mode: ENV_MODULATE,
            has_rgb: true,
            has_alpha: true,
            ..Default::default()
        };
        pk.units[1] = Unit {
            target: 2,
            mode: ENV_COMBINE,
            has_rgb: true,
            has_alpha: true,
            rgb: (C_INTERPOLATE, [(0, 0), (3, 1), (2, 2)], 1),
            alpha: (C_MODULATE, [(0, 2), (2, 3), (0, 0)], 0),
            ..Default::default()
        };
        pk.units[2] = Unit {
            target: 1,
            mode: ENV_COMBINE,
            has_rgb: true,
            has_alpha: false,
            rgb: (C_DOT3_RGBA, [(3, 0), (0, 0), (0, 0)], 1),
            alpha: (C_REPLACE, [(3, 2), (0, 0), (0, 0)], 2),
            ..Default::default()
        };
        let f = fragment(&pk);
        crate::gl::arb::tests::validate(&f).unwrap_or_else(|e| panic!("{e}\n{f}"));
    }

    #[test]
    fn plain_modulate_has_no_switches_clip_or_fog() {
        let mut pk = PsKey::default();
        pk.units[0] = Unit {
            target: 1,
            mode: ENV_MODULATE,
            has_rgb: true,
            has_alpha: true,
            ..Default::default()
        };
        let f = fragment(&pk);
        crate::gl::arb::tests::validate(&f).unwrap_or_else(|e| panic!("{e}\n{f}"));
        assert!(
            f.contains("prev = saturate(vec4f(prev.rgb * tex0.rgb, prev.a * tex0.a));"),
            "{f}"
        );
        assert!(!f.contains("switch"), "{f}");
        assert!(!f.contains("discard"), "{f}");
        assert!(!f.contains("vin.fog"), "{f}");
        assert!(!f.contains("vin.eye"), "{f}");
        assert!(!f.contains("vin.c1"), "{f}");
    }

    #[test]
    fn intensity_blend_and_add_alpha() {
        let unit = |mode, intensity| {
            let mut pk = PsKey::default();
            pk.units[0] = Unit {
                target: 1,
                mode,
                has_rgb: true,
                has_alpha: true,
                intensity,
                ..Default::default()
            };
            let f = fragment(&pk);
            crate::gl::arb::tests::validate(&f).unwrap_or_else(|e| panic!("{e}\n{f}"));
            f.lines()
                .find(|l| l.contains("prev = saturate"))
                .unwrap_or_default()
                .to_string()
        };
        let env = format!("D[pb + {}u]", PB_ENV);
        let blend_i = unit(ENV_BLEND, true);
        assert!(
            blend_i.contains(&format!("mix(prev.a, {env}.a, tex0.a)")),
            "{blend_i}"
        );
        let blend_rgba = unit(ENV_BLEND, false);
        assert!(blend_rgba.contains(", prev.a * tex0.a)"), "{blend_rgba}");
        let add_i = unit(ENV_ADD, true);
        assert!(add_i.contains(", prev.a + tex0.a)"), "{add_i}");
        let add_rgba = unit(ENV_ADD, false);
        assert!(add_rgba.contains(", prev.a * tex0.a)"), "{add_rgba}");
        assert!(unit(ENV_REPLACE, true).contains(", tex0.a)"));
        assert!(unit(ENV_MODULATE, true).contains(", prev.a * tex0.a)"));
    }
}

#[cfg(test)]
#[path = "tests_ffp_combine_uniform.rs"]
mod tests_ffp_combine_uniform;
