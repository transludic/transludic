// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The vertex lighting and texgen of ffp.rs (after wined3d's generator), in WGSL.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wined3d/glsl_shader.c:
//   Copyright 2006 Jason Green
//   Copyright 2006-2007 Henri Verbeet
//   Copyright 2007-2009, 2013 Stefan Dösinger for CodeWeavers
//   Copyright 2009-2011 Henri Verbeet for CodeWeavers
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).

//! Direct3D 9's fixed-function pipeline as generated WGSL, for the WebGPU backend: a port of
//! ffp.rs (same keys, same math), with the conventions of wgsl.rs (constants from the frame's
//! storage buffer at the draw's bases, textures in group 1, no y flip).

use super::ffp::{PsKey, VsKey, attr, ta, top};
use super::wgsl;
use std::fmt::Write;

/// The vertex block (vec4s from the draw's base), in order: the position fixup, world-view and
/// projection (4 each, Direct3D's rows as WGSL's columns, as GL uploads them), the normal matrix
/// (3, columns), screen mapping, material diffuse, ambient, specular, emissive, (power), the
/// ambient light, fog parameters, point size, the 8 texture matrices; then, with lighting, 8 each
/// of the lights' diffuse, specular, ambient, position, direction, attenuation and spot values.
pub mod vs {
    pub const POSFIX: u32 = 0;
    pub const WV: u32 = 1;
    pub const PROJ: u32 = 5;
    pub const NORMAL: u32 = 9;
    pub const SCREEN: u32 = 12;
    pub const MAT_DIFFUSE: u32 = 13;
    pub const MAT_AMBIENT: u32 = 14;
    pub const MAT_SPECULAR: u32 = 15;
    pub const MAT_EMISSIVE: u32 = 16;
    pub const MAT_POWER: u32 = 17;
    pub const AMBIENT: u32 = 18;
    pub const FOG: u32 = 19;
    pub const POINTSIZE: u32 = 20;
    pub const TEXMAT: u32 = 21;
    pub const UNLIT_SIZE: u32 = 53;
    pub const L_DIFFUSE: u32 = 53;
    pub const L_SPECULAR: u32 = 61;
    pub const L_AMBIENT: u32 = 69;
    pub const L_POS: u32 = 77;
    pub const L_DIR: u32 = 85;
    pub const L_ATT: u32 = 93;
    pub const L_SPOT: u32 = 101;
    pub const LIT_SIZE: u32 = 109;
    /// User clip planes (eye space), after the lights: a block with clip planes is this long.
    pub const CLIP: u32 = 109;
    pub const CLIP_SIZE: u32 = 115;
    /// Blended world-view matrices 1..=3 (D3DRS_VERTEXBLEND), 4 vec4s each.
    pub const WV_BLEND: u32 = 115;
    pub const BLEND_SIZE: u32 = 127;
}

/// The pixel block: wgsl.rs's header (alpha reference, fog color, fog parameters), the texture
/// factor, the stages' constants (8), bump matrices (8) and luminance (8).
pub mod ps {
    pub const TFACTOR: u32 = 3;
    pub const TSSCONST: u32 = 4;
    pub const BUMPENV: u32 = 12;
    pub const BUMPLUM: u32 = 20;
    /// The samplers' array layers (wgsl::layer).
    pub const LAYERS: u32 = 28;
    pub const SIZE: u32 = 32;
    /// The colour key's low and high bounds (PsKey::color_key; State::color_key), after the
    /// block: only a keyed shader's block is longer (SIZE_KEYED), the others keep SIZE.
    pub const COLORKEY: u32 = 32;
    pub const SIZE_KEYED: u32 = 34;
}

/// The size of a key's pixel constant block (vec4s).
pub fn ps_size(k: &PsKey) -> u32 {
    if k.color_key {
        ps::SIZE_KEYED
    } else {
        ps::SIZE
    }
}

/// The vertex attributes a draw provides, by fixed-function location (ffp::attr): which are
/// there and their WGSL kinds (wgsl::VsKey::kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Inputs {
    pub present: u16,
    pub kinds: [u8; 16],
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_mcs (lines 9001-9015) (LGPL-2.1-or-later)
fn mcs(src: u8, material: &str) -> String {
    match src {
        1 => "diffuse_in".to_string(),
        2 => "specular_in".to_string(),
        _ => material.to_string(),
    }
}

/// `D[vb + n]`.
fn c(n: u32) -> String {
    format!("D[vb + {n}u]")
}

fn mat4(n: u32) -> String {
    format!(
        "mat4x4f({}, {}, {}, {})",
        c(n),
        c(n + 1),
        c(n + 2),
        c(n + 3)
    )
}

// provenance: wine-port dlls/wined3d/glsl_shader.c [shader_glsl_ffp_vertex_lighting, via ffp.rs] (LGPL-2.1-or-later)
/// The fixed-function vertex shader for a key, and its block size.
pub fn vertex(k: &VsKey, inp: &Inputs) -> (String, u32) {
    let mut s = String::new();
    s.push_str(wgsl::BINDINGS);
    // No user clipping of pretransformed (XYZRHW) vertices.
    let clip = if k.rhw { 0 } else { k.clip };
    s.push_str(&wgsl::vout(0, wgsl::clip_vec4s(clip), false));
    s.push_str(wgsl::FIXUP);
    // provenance: wine-port dlls/wined3d/glsl_shader.c (lines 9268-9271) (LGPL-2.1-or-later)
    s.push_str("fn ffp_normalize(n: vec3f) -> vec3f { let l = dot(n, n); return select(n * inverseSqrt(l), n, l == 0.0); }\n");
    s.push_str(wgsl::DID);
    s.push_str(
        "@vertex\nfn main(@builtin(instance_index) iid: u32, @builtin(vertex_index) vid: u32",
    );
    let names = [
        (attr::POSITION, "a_pos"),
        (attr::BLENDWEIGHT, "a_blendweight"),
        (attr::NORMAL, "a_normal"),
        (attr::PSIZE, "a_psize"),
        (attr::DIFFUSE, "a_diffuse"),
        (attr::SPECULAR, "a_specular"),
    ];
    let decl = |s: &mut String, loc: u32, name: &str| {
        if inp.present & (1 << loc) != 0 {
            let _ = write!(
                s,
                ", @location({loc}) {name}_in: {}",
                wgsl::input_type(inp.kinds[loc as usize & 15])
            );
        }
    };
    for (loc, name) in names {
        decl(&mut s, loc, name);
    }
    for i in 0..8 {
        decl(&mut s, attr::TEXCOORD0 + i, &format!("a_tex{i}"));
    }
    s.push_str(") -> VOut {\n    let did = d3d_did(iid, vid);\n    let vb = HD[did].x;\n");
    let input = |s: &mut String, loc: u32, name: &str, default: &str| {
        if inp.present & (1 << loc) != 0 {
            let _ = writeln!(s, "    let {name} = vec4f({name}_in);");
        } else {
            let _ = writeln!(s, "    let {name} = {default};");
        }
    };
    input(&mut s, attr::POSITION, "a_pos", "vec4f(0.0, 0.0, 0.0, 1.0)");
    input(
        &mut s,
        attr::BLENDWEIGHT,
        "a_blendweight",
        "vec4f(0.0, 0.0, 0.0, 0.0)",
    );
    input(
        &mut s,
        attr::NORMAL,
        "a_normal",
        "vec4f(0.0, 0.0, 0.0, 1.0)",
    );
    input(&mut s, attr::PSIZE, "a_psize", "vec4f(1.0)");
    input(&mut s, attr::DIFFUSE, "a_diffuse", "vec4f(1.0)");
    input(&mut s, attr::SPECULAR, "a_specular", "vec4f(0.0)");
    for i in 0..8u32 {
        input(
            &mut s,
            attr::TEXCOORD0 + i,
            &format!("a_tex{i}"),
            "vec4f(0.0, 0.0, 0.0, 1.0)",
        );
    }
    s.push_str("    var o: VOut;\n    o.did = did;\n");
    let bgra = |bit: u8| if k.color_bgra & bit != 0 { ".zyxw" } else { "" };
    if k.diffuse {
        let _ = writeln!(s, "    let diffuse_in = a_diffuse{};", bgra(1));
    } else {
        s.push_str("    let diffuse_in = vec4f(1.0);\n");
    }
    if k.specular {
        let _ = writeln!(s, "    let specular_in = a_specular{};", bgra(2));
    } else {
        s.push_str("    let specular_in = vec4f(0.0);\n");
    }
    let pf = c(vs::POSFIX);
    if k.rhw {
        let sc = c(vs::SCREEN);
        let _ = writeln!(
            s,
            "    var ec_pos = vec4f(a_pos.xyz, 1.0);
    let d3d_ez = a_pos.z;
    let w = select(1.0 / a_pos.w, 1.0, a_pos.w == 0.0);
    let scr = {sc};
    var clip = vec4f((a_pos.x - scr.x) * scr.z - 1.0, (a_pos.y - scr.y) * scr.w + 1.0, a_pos.z, 1.0) * w;"
        );
        // Without a depth test, z is clamped into the depth range (ffp.rs VsKey::rhw_flat_z).
        if k.rhw_flat_z {
            s.push_str("    clip.z = max(min(clip.z, clip.w), 0.0);\n");
        }
        let _ = writeln!(s, "    o.pos = d3d_fixup(clip, {pf});");
    } else {
        if k.vertex_blends > 0 {
            // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (LGPL-2.1-or-later)
            let n = k.vertex_blends.min(3) as usize;
            let _ = writeln!(s, "    var bw = a_blendweight{};", bgra(4));
            let mut last = String::from("1.0");
            for i in 0..n {
                let _ = write!(last, " - bw[{i}]");
            }
            let _ = writeln!(s, "    bw[{n}] = {last};");
            s.push_str("    let pos4 = vec4f(a_pos.xyz, 1.0);\n");
            let _ = writeln!(s, "    var ec_pos = bw[0] * ({} * pos4);", mat4(vs::WV));
            for i in 1..=n {
                let _ = writeln!(
                    s,
                    "    ec_pos += bw[{i}] * ({} * pos4);",
                    mat4(vs::WV_BLEND.wrapping_add((i as u32).saturating_sub(1).wrapping_mul(4)),)
                );
            }
            let _ = writeln!(
                s,
                "    o.pos = d3d_fixup({} * ec_pos, {pf});",
                mat4(vs::PROJ)
            );
            // provenance-end
        } else {
            let _ = writeln!(
                s,
                "    var ec_pos = {} * vec4f(a_pos.xyz, 1.0);
    o.pos = d3d_fixup({} * ec_pos, {pf});",
                mat4(vs::WV),
                mat4(vs::PROJ)
            );
        }
        // User clip planes: world-space planes carried to eye space on the CPU (the inverse
        // transpose of the view), against the eye position, as wined3d's fixed function does.
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader
        // (gl_ClipDistance[i] = dot(ec_pos, clip_planes[i]))
        s.push_str(&wgsl::clip_distances(clip, "ec_pos", |n| c(vs::CLIP + n)));
        s.push_str("    let d3d_ez = ec_pos.z;\n    ec_pos = ec_pos / ec_pos.w;\n");
    }
    s.push_str("    var normal = vec3f(0.0);\n");
    if k.uses_normal() {
        if k.vertex_blends > 0 {
            // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (LGPL-2.1-or-later)
            let n = k.vertex_blends.min(3) as usize;
            let mat3_of = |at: u32| {
                format!(
                    "mat3x3f({}.xyz, {}.xyz, {}.xyz)",
                    c(at),
                    c(at.wrapping_add(1)),
                    c(at.wrapping_add(2))
                )
            };
            let _ = writeln!(
                s,
                "    normal = bw[0] * ({} * a_normal.xyz);",
                mat3_of(vs::WV)
            );
            for i in 1..=n {
                let _ = writeln!(
                    s,
                    "    normal += bw[{i}] * ({} * a_normal.xyz);",
                    mat3_of(
                        vs::WV_BLEND.wrapping_add((i as u32).saturating_sub(1).wrapping_mul(4)),
                    )
                );
            }
            // provenance-end
        } else {
            let _ = writeln!(
                s,
                "    normal = mat3x3f({}.xyz, {}.xyz, {}.xyz) * a_normal.xyz;",
                c(vs::NORMAL),
                c(vs::NORMAL + 1),
                c(vs::NORMAL + 2)
            );
        }
        if k.normalize {
            s.push_str("    normal = ffp_normalize(normal);\n");
        }
    }
    // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_vertex_lighting + _footer (lines 9017-9162) (LGPL-2.1-or-later)
    if k.lighting && !k.rhw {
        let (dm, sm, am, em) = (
            mcs(k.mcs[0], &c(vs::MAT_DIFFUSE)),
            mcs(k.mcs[1], &c(vs::MAT_SPECULAR)),
            mcs(k.mcs[2], &c(vs::MAT_AMBIENT)),
            mcs(k.mcs[3], &c(vs::MAT_EMISSIVE)),
        );
        let _ = writeln!(
            s,
            "    var ambient = {}.xyz;\n    var diffuse = vec3f(0.0);\n    var specular = vec4f(0.0);\n    var dir = vec3f(0.0);\n    var dst = vec3f(0.0);\n    var att = 0.0;\n    var t = 0.0;",
            c(vs::AMBIENT)
        );
        let power = format!("{}.x", c(vs::MAT_POWER));
        for (i, &ty) in k.lights.iter().enumerate() {
            if ty == 0 {
                break;
            }
            let i = i as u32;
            let (ld, ls, la, lp, lr, lt, lo) = (
                c(vs::L_DIFFUSE + i),
                c(vs::L_SPECULAR + i),
                c(vs::L_AMBIENT + i),
                c(vs::L_POS + i),
                c(vs::L_DIR + i),
                c(vs::L_ATT + i),
                c(vs::L_SPOT + i),
            );
            let footer = |s: &mut String| {
                let _ = writeln!(
                    s,
                    "        diffuse += saturate(dot(dir, normal)) * {ld}.xyz * att;"
                );
                if k.local_viewer {
                    s.push_str(
                        "        t = dot(normal, ffp_normalize(dir - ffp_normalize(ec_pos.xyz)));\n",
                    );
                } else {
                    s.push_str(
                        "        t = dot(normal, ffp_normalize(dir + vec3f(0.0, 0.0, -1.0)));\n",
                    );
                }
                if k.specular_enable {
                    let power0 = if k.legacy_lighting {
                        format!(" && {power} > 0.0")
                    } else {
                        String::new()
                    };
                    let _ = writeln!(
                        s,
                        "        if (dot(dir, normal) > 0.0 && t > 0.0{power0}) {{ specular += pow(t, {power}) * {ls} * att; }}"
                    );
                }
            };
            match ty {
                3 => {
                    let _ = writeln!(
                        s,
                        "    {{ ambient += {la}.xyz; att = 1.0; dir = ffp_normalize(-{lr}.xyz);"
                    );
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
                4 => {
                    // D3DLIGHT_PARALLELPOINT, as ffp.rs.
                    let _ = writeln!(
                        s,
                        "    {{ ambient += {la}.xyz; att = 1.0; dir = ffp_normalize({lp}.xyz);"
                    );
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
                _ => {
                    let _ = writeln!(
                        s,
                        "    dir = {lp}.xyz - ec_pos.xyz;
    dst.z = dot(dir, dir); dst.y = sqrt(dst.z); dst.x = 1.0;"
                    );
                    if k.legacy_lighting {
                        // As ffp.rs: Wine's legacy (ddraw before 7) attenuation.
                        let _ = writeln!(
                            s,
                            "    dst.y = ({lt}.x - dst.y) / {lt}.x; dst.z = dst.y * dst.y;
    if (dst.y > 0.0) {{
        dir = ffp_normalize(dir);
        att = dot(dst, {lt}.yzw);"
                        );
                    } else {
                        let _ = writeln!(
                            s,
                            "    if (dst.y <= {lt}.x) {{
        dir = ffp_normalize(dir);
        att = 1.0 / dot(dst, {lt}.yzw);"
                        );
                    }
                    if ty == 2 {
                        let _ = writeln!(
                            s,
                            "        t = dot(-dir, ffp_normalize({lr}.xyz));
        if (t <= {lo}.y) {{ att = 0.0; }}
        else if (t <= {lo}.x) {{ att *= pow((t - {lo}.y) / ({lo}.x - {lo}.y), {lo}.z); }}"
                        );
                    }
                    let _ = writeln!(s, "        ambient += {la}.xyz * att;");
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
            }
        }
        let _ = writeln!(
            s,
            "    let color0 = vec4f({am}.xyz * ambient + {dm}.xyz * diffuse + {em}.xyz, {dm}.w);"
        );
        if k.specular_enable {
            let _ = writeln!(s, "    let color1 = {sm} * specular;");
        } else {
            s.push_str("    let color1 = specular_in;\n");
        }
    } else {
        s.push_str("    let color0 = diffuse_in;\n    let color1 = specular_in;\n");
    }
    s.push_str("    o.c0 = saturate(color0);\n    o.c1 = saturate(color1);\n");
    // provenance: wine-port dlls/wined3d/glsl_shader.c texgen switch (lines 9367-9411) (LGPL-2.1-or-later)
    for i in 0..8 {
        let tg = k.texgen[i];
        // provenance-end
        let set = (tg & 15) as usize;
        let has_mat = !k.rhw && (k.texmat_mask & (1 << i) != 0);
        let dim = k.tex_dims.get(set).copied().unwrap_or(0);
        let coord = match tg >> 4 {
            1 => {
                if has_mat || k.rhw {
                    "vec4f(normal, 1.0)".to_string()
                } else {
                    "vec4f(normal, 0.0)".to_string()
                }
            }
            2 => {
                if has_mat || k.rhw {
                    "ec_pos".to_string()
                } else {
                    "vec4f(ec_pos.xyz, 0.0)".to_string()
                }
            }
            3 => {
                let w = if has_mat || k.rhw { "1.0" } else { "0.0" };
                format!("vec4f(reflect(ffp_normalize(ec_pos.xyz), normal), {w})")
            }
            4 => {
                // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader
                // (WINED3DTSS_TCI_SPHEREMAP uses r.z - 1.0 in D3D's left-handed eye space).
                let expr = if has_mat {
                    format!(
                        "{} * vec4f(r.xy / m + 0.5, 0.0, 1.0)",
                        mat4(vs::TEXMAT.wrapping_add((i as u32).wrapping_mul(4)))
                    )
                } else if k.rhw {
                    "vec4f(r.xy / m + 0.5, 0.0, 1.0)".to_string()
                } else {
                    "vec4f(r.xy / m + 0.5, 0.0, 0.0)".to_string()
                };
                let _ = writeln!(
                    s,
                    "    {{ let r = reflect(ffp_normalize(ec_pos.xyz), normal); let m = 2.0 * length(vec3f(r.xy, r.z - 1.0)); o.t{i} = {expr}; }}"
                );
                continue;
            }
            _ if set < k.tex_sets as usize && dim > 0 => {
                if has_mat || k.rhw || dim >= 4 {
                    format!("a_tex{set}")
                } else {
                    format!("vec4f(a_tex{set}.xyz, 0.0)")
                }
            }
            _ if k.rhw => "vec4f(0.0, 0.0, 0.0, 1.0)".to_string(),
            _ => "vec4f(0.0)".to_string(),
        };
        if has_mat {
            let _ = writeln!(
                s,
                "    o.t{i} = {} * {coord};",
                mat4(vs::TEXMAT.wrapping_add((i as u32).wrapping_mul(4)))
            );
        } else {
            let _ = writeln!(s, "    o.t{i} = {coord};");
        }
    }
    // provenance-begin: wine-informed dlls/wined3d/glsl_shader.c fog switch (lines 9413-9450) (borderline: see plans/PROVENANCE_INVENTORY.md)
    let fog = c(vs::FOG);
    let depth = if k.range_fog {
        "length(ec_pos.xyz)"
    } else {
        // The eye z before the divide by w (ffp.rs, d3d9 visual.c test_fog).
        "abs(d3d_ez)"
    };
    match k.fog {
        1 => {
            let _ = writeln!(s, "    o.fog = ({fog}.y - {depth}) * {fog}.w;");
        }
        2 => {
            let _ = writeln!(s, "    o.fog = exp(-{fog}.z * {depth});");
        }
        3 => {
            let _ = writeln!(
                s,
                "    {{ let f = {fog}.z * {depth}; o.fog = exp(-f * f); }}"
            );
        }
        4 => s.push_str("    o.fog = specular_in.w;\n"),
        5 => {
            let _ = writeln!(s, "    o.fog = {depth};");
        }
        _ => s.push_str("    o.fog = 1.0;\n"),
    }
    // provenance-end
    s.push_str("    return o;\n}\n");
    let size = if k.vertex_blends > 0 && !k.rhw {
        vs::BLEND_SIZE
    } else if clip != 0 {
        vs::CLIP_SIZE
    } else if k.lighting && !k.rhw {
        vs::LIT_SIZE
    } else {
        vs::UNLIT_SIZE
    };
    (s, size)
}

fn p(n: u32) -> String {
    format!("D[pb + {n}u]")
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_get_ffp_fragment_op_arg (lines 9464-9555) (LGPL-2.1-or-later)
fn arg(a: u8, stage: usize, out: &mut String, n: usize) -> String {
    let mut v = match a & ta::SELECTMASK {
        ta::DIFFUSE => "d3d_c0".to_string(),
        ta::CURRENT => "ret".to_string(),
        ta::TEXTURE => format!("tex{stage}"),
        ta::TFACTOR => p(ps::TFACTOR),
        ta::SPECULAR => "d3d_c1".to_string(),
        ta::TEMP => "temp_reg".to_string(),
        ta::CONSTANT => p(ps::TSSCONST + stage as u32),
        _ => "vec4f(0.0)".to_string(),
    };
    if a & ta::COMPLEMENT != 0 {
        let _ = writeln!(out, "    arg{n} = vec4f(1.0) - {v};");
        v = format!("arg{n}");
    }
    if a & ta::ALPHAREPLICATE != 0 {
        let _ = writeln!(out, "    arg{n} = vec4f({v}.w);");
        v = format!("arg{n}");
    }
    v
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_fragment_op (lines 9557-9701) (LGPL-2.1-or-later)
/// One stage's color (`mask` ".xyz") or alpha (".w") or both (""): writes `ret` or `temp_reg`.
fn op(out: &mut String, stage: usize, mask: &str, temp: bool, o: u8, args: [u8; 3]) {
    let d = if temp { "temp_reg" } else { "ret" };
    let a1 = arg(args[1], stage, out, 1);
    let a2 = arg(args[2], stage, out, 2);
    let a0 = arg(args[0], stage, out, 0);
    let m = mask;
    let tf = p(ps::TFACTOR);
    // A constant of the mask's width (WGSL doesn't widen scalars in clamp/select).
    let e = match o {
        top::DISABLE | top::BUMPENVMAP | top::BUMPENVMAPLUMINANCE => return,
        top::SELECTARG1 => format!("{a1}{m}"),
        top::SELECTARG2 => format!("{a2}{m}"),
        top::MODULATE => format!("{a1}{m} * {a2}{m}"),
        top::MODULATE2X => format!("saturate({a1}{m} * {a2}{m} * 2.0)"),
        top::MODULATE4X => format!("saturate({a1}{m} * {a2}{m} * 4.0)"),
        top::ADD => format!("saturate({a1}{m} + {a2}{m})"),
        top::ADDSIGNED => format!("saturate({a1}{m} + ({a2} - vec4f(0.5)){m})"),
        top::ADDSIGNED2X => format!("saturate(({a1}{m} + ({a2} - vec4f(0.5)){m}) * 2.0)"),
        top::SUBTRACT => format!("saturate({a1}{m} - {a2}{m})"),
        top::ADDSMOOTH => format!("saturate((vec4f(1.0) - {a1}){m} * {a2}{m} + {a1}{m})"),
        top::BLENDDIFFUSEALPHA => format!("mix({a2}{m}, {a1}{m}, d3d_c0.w)"),
        top::BLENDTEXTUREALPHA => format!("mix({a2}{m}, {a1}{m}, tex{stage}.w)"),
        top::BLENDFACTORALPHA => format!("mix({a2}{m}, {a1}{m}, {tf}.w)"),
        top::BLENDTEXTUREALPHAPM => {
            format!("saturate({a2}{m} * (1.0 - tex{stage}.w) + {a1}{m})")
        }
        top::BLENDCURRENTALPHA => format!("mix({a2}{m}, {a1}{m}, ret.w)"),
        top::PREMODULATE => format!("{a1}{m}"),
        top::MODULATEALPHA_ADDCOLOR => format!("saturate({a2}{m} * {a1}.w + {a1}{m})"),
        top::MODULATECOLOR_ADDALPHA => format!("saturate({a1}{m} * {a2}{m} + {a1}.w)"),
        top::MODULATEINVALPHA_ADDCOLOR => {
            format!("saturate({a2}{m} * (1.0 - {a1}.w) + {a1}{m})")
        }
        top::MODULATEINVCOLOR_ADDALPHA => {
            format!("saturate((vec4f(1.0) - {a1}){m} * {a2}{m} + {a1}.w)")
        }
        top::DOTPRODUCT3 => {
            let v = format!("vec4f(saturate(dot({a1}.xyz - 0.5, {a2}.xyz - 0.5) * 4.0))");
            format!("{v}{m}")
        }
        top::MULTIPLYADD => format!("saturate({a1}{m} * {a2}{m} + {a0}{m})"),
        top::LERP => format!("mix({a2}{m}, {a1}{m}, {a0}{m})"),
        _ => format!("{a1}{m}"),
    };
    match m {
        "" => {
            let _ = writeln!(out, "    {d} = {e};");
        }
        ".w" => {
            let _ = writeln!(out, "    {d}.w = {e};");
        }
        _ => {
            let _ = writeln!(out, "    {d} = vec4f({e}, {d}.w);");
        }
    }
}

/// The stages whose texture the fragment shader samples (bit per stage).
pub fn samplers(k: &PsKey) -> u16 {
    let n = (k.count as usize).min(8);
    let mut m = 0;
    for (i, st) in k.stages[..n].iter().enumerate() {
        if super::ffp::samples(k, i, st) {
            m |= 1 << i;
        }
    }
    m
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader (lines 9704-10069) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The fixed-function fragment shader for a key.
pub fn fragment(k: &PsKey) -> String {
    let mut s = String::from("diagnostic(off, derivative_uniformity);\n");
    s.push_str(wgsl::BINDINGS);
    s.push_str(&wgsl::vout(0, k.clip as usize, false));
    let n = (k.count as usize).min(8);
    let mut types = [0u8; 16];
    let mut fixups = [0u8; 16];
    for (i, st) in k.stages[..n].iter().enumerate() {
        types[i] = st.tex_type;
        fixups[i] = st.fixup;
    }
    wgsl::texture_decls(&mut s, samplers(k), &types, &fixups);
    s.push_str(
        "@fragment\nfn main(vin: VOut) -> @location(0) vec4f {\n    let pb = HD[vin.did].y;\n",
    );
    s.push_str(&wgsl::clip_discard(k.clip));
    s.push_str(wgsl::PS_INPUTS);
    s.push_str("    var ret = d3d_c0;\n    var temp_reg = vec4f(0.0);\n    var arg0 = vec4f(0.0);\n    var arg1 = vec4f(0.0);\n    var arg2 = vec4f(0.0);\n");
    for (i, st) in k.stages[..n].iter().enumerate() {
        if !super::ffp::samples(k, i, st) {
            let _ = writeln!(s, "    var tex{i} = vec4f(1.0);");
            continue;
        }
        let tc = format!("d3d_t{i}");
        let coord = if i > 0
            && matches!(
                k.stages[i - 1].cop,
                top::BUMPENVMAP | top::BUMPENVMAPLUMINANCE
            ) {
            let b = (i - 1) as u32;
            let m = p(ps::BUMPENV + b);
            if st.projected != 0 {
                format!("vec4f({tc}.xy + (mat2x2f({m}.xy, {m}.zw) * tex{b}.xy) * {tc}.w, {tc}.zw)")
            } else {
                format!("vec4f({tc}.xy + mat2x2f({m}.xy, {m}.zw) * tex{b}.xy, {tc}.zw)")
            }
        } else {
            tc
        };
        let (t, sm) = (format!("T{i}"), format!("S{i}"));
        let uv = match (st.tex_type, st.projected != 0) {
            (0, true) => {
                format!("select(vec2f(0.0), ({coord}).xy / ({coord}).w, ({coord}).w != 0.0)")
            }
            (0, false) => format!("({coord}).xy"),
            (1, _) => format!("({coord}).xyz"),
            (_, true) => {
                format!("select(vec3f(0.0), ({coord}).xyz / ({coord}).w, ({coord}).w != 0.0)")
            }
            (_, false) => format!("({coord}).xyz"),
        };
        let arr = if st.tex_type == 0 && st.fixup & wgsl::ARRAYED != 0 {
            format!(", {}", wgsl::layer(i as u16, ps::LAYERS))
        } else {
            String::new()
        };
        let lookup = wgsl::fixup(st.fixup, &format!("textureSample({t}, {sm}, {uv}{arr})"));
        let _ = writeln!(s, "    var tex{i} = {lookup};");
        if i > 0 && k.stages[i - 1].cop == top::BUMPENVMAPLUMINANCE {
            let b = (i - 1) as u32;
            let l = p(ps::BUMPLUM + b);
            let _ = writeln!(
                s,
                "    tex{i} = vec4f(tex{i}.rgb * saturate(tex{b}.z * {l}.x + {l}.y), tex{i}.a);"
            );
        }
    }
    if k.color_key && n > 0 {
        // Wine: shader_glsl_generate_colour_key_test (low and high carry the half-step slop).
        let (lo, hi) = (p(ps::COLORKEY), p(ps::COLORKEY + 1));
        let _ = writeln!(
            s,
            "    if (all(tex0 >= {lo}) && all(tex0 < {hi})) {{ discard; }}"
        );
    }
    for (i, st) in k.stages[..n].iter().enumerate() {
        if st.cop == top::DISABLE {
            break;
        }
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader:
        // bump-map stages skip both color and alpha ops.
        if matches!(st.cop, top::BUMPENVMAP | top::BUMPENVMAPLUMINANCE) {
            continue;
        }
        if st.cop == st.aop && st.carg == st.aarg && st.cop != top::DOTPRODUCT3 {
            op(&mut s, i, "", st.temp, st.cop, st.carg);
            continue;
        }
        op(&mut s, i, ".xyz", st.temp, st.cop, st.carg);
        if st.cop == top::DOTPRODUCT3 {
            let d = if st.temp { "temp_reg" } else { "ret" };
            let _ = writeln!(s, "    {d}.w = {d}.x;");
        } else {
            op(&mut s, i, ".w", st.temp, st.aop, st.aarg);
        }
    }
    if k.specular_add {
        s.push_str("    ret = vec4f(saturate(ret.xyz + d3d_c1.xyz), ret.w);\n");
    }
    wgsl::frag_epilogue(&mut s, k.common, "ret");
    s.push_str("    return ret;\n}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d3d9::ffp::Stage;

    fn save(name: &str, s: &str) {
        if let Ok(dir) = envvar::var("THESEUS_WGSL_OUT") {
            std::fs::write(format!("{dir}/{name}.wgsl"), s).unwrap();
        }
    }

    /// Fixed-function user clip planes: distances from the eye position against the block's
    /// eye-space planes, a longer block; the fragment stage discards. Pretransformed vertices
    /// aren't clipped.
    #[test]
    fn ffp_clip_planes() {
        let k = VsKey {
            clip: 0b11,
            ..Default::default()
        };
        let (v, size) = vertex(&k, &Inputs::default());
        crate::d3d9::wgsl::tests::validate(&v);
        assert_eq!(size, vs::CLIP_SIZE);
        assert!(
            v.contains(
                "o.cd0 = vec4f(dot(D[vb + 109u], ec_pos), dot(D[vb + 110u], ec_pos), 1.0, 1.0);"
            ),
            "{v}"
        );
        let rhw = VsKey { rhw: true, ..k };
        let (v, size) = vertex(&rhw, &Inputs::default());
        crate::d3d9::wgsl::tests::validate(&v);
        assert!(!v.contains("cd0"));
        assert_ne!(size, vs::CLIP_SIZE);
        let f = fragment(&PsKey {
            clip: 1,
            ..Default::default()
        });
        crate::d3d9::wgsl::tests::validate(&f);
        assert!(
            f.contains("if (any(vin.cd0 < vec4f(0.0))) { discard; }"),
            "{f}"
        );
    }

    #[test]
    fn ffp_variants() {
        let mut k = VsKey {
            diffuse: true,
            color_bgra: 1,
            tex_sets: 1,
            lighting: true,
            normal: true,
            specular_enable: true,
            fog: 1,
            ..Default::default()
        };
        k.lights[0] = 3;
        k.lights[1] = 2;
        k.tex_dims[0] = 2;
        let inp = Inputs {
            present: 1 << attr::POSITION
                | 1 << attr::NORMAL
                | 1 << attr::DIFFUSE
                | 1 << attr::TEXCOORD0,
            kinds: [0; 16],
        };
        let (v, size) = vertex(&k, &inp);
        save("ffp_vs_lit", &v);
        assert_eq!(size, vs::LIT_SIZE);
        let rhw = VsKey {
            rhw: true,
            diffuse: true,
            ..Default::default()
        };
        save("ffp_vs_rhw", &vertex(&rhw, &inp).0);
        let mut pk = PsKey {
            count: 2,
            specular_add: true,
            ..Default::default()
        };
        pk.stages[0] = Stage {
            cop: top::MODULATE,
            carg: [0, ta::TEXTURE, ta::DIFFUSE],
            aop: top::SELECTARG1,
            aarg: [0, ta::TEXTURE, 0],
            ..Default::default()
        };
        pk.stages[1] = Stage {
            cop: top::DOTPRODUCT3,
            carg: [0, ta::TEXTURE | ta::COMPLEMENT, ta::CURRENT],
            aop: top::LERP,
            aarg: [ta::TFACTOR, ta::CURRENT, ta::CONSTANT | ta::ALPHAREPLICATE],
            tex_type: 1,
            projected: 4,
            ..Default::default()
        };
        pk.common.fog = 4;
        pk.common.alpha_func = 7;
        let f = fragment(&pk);
        save("ffp_ps", &f);
        assert!(f.contains("var T1: texture_cube<f32>"), "{f}");
    }
}
