// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The vertex lighting, texgen GLSL, and compute_texture_matrix follow wined3d.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wined3d/glsl_shader.c:
//   Copyright 2006 Jason Green
//   Copyright 2006-2007 Henri Verbeet
//   Copyright 2007-2009, 2013 Stefan Dösinger for CodeWeavers
//   Copyright 2009-2011 Henri Verbeet for CodeWeavers
// Wine 12.0-rc1 dlls/wined3d/utils.c:
//   Copyright 2002-2004 Jason Edmeades
//   Copyright 2003-2004 Raphael Junqueira
//   Copyright 2004 Christian Costa
//   Copyright 2005 Oliver Stieber
//   Copyright 2006-2008 Henri Verbeet
//   Copyright 2007-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2009-2010 Henri Verbeet for CodeWeavers
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).

//! Direct3D 9's fixed-function pipeline as generated GLSL ES 3.00, one program per state
//! combination (`VsKey`, `PsKey`). The reference is wined3d's ffp GLSL generator
//! (glsl_shader.c, shader_glsl_generate_ffp_vertex_shader / fragment shader; read, not linked).
//!
//! Vertex attributes sit at fixed locations by declaration usage (`attr`), whether they come
//! from an FVF or a vertex declaration; the outputs are the shared varyings of glsl.rs.

use super::glsl::{self, FragCommon};
use std::fmt::Write;

/// Attribute locations of the fixed-function inputs.
pub mod attr {
    pub const POSITION: u32 = 0;
    pub const BLENDWEIGHT: u32 = 1;
    pub const BLENDINDICES: u32 = 2;
    pub const NORMAL: u32 = 3;
    pub const PSIZE: u32 = 4;
    pub const DIFFUSE: u32 = 5;
    pub const SPECULAR: u32 = 6;
    pub const TEXCOORD0: u32 = 7;
    pub const COUNT: u32 = 15;
}

/// D3DTEXTUREOP values.
pub mod top {
    pub const DISABLE: u8 = 1;
    pub const SELECTARG1: u8 = 2;
    pub const SELECTARG2: u8 = 3;
    pub const MODULATE: u8 = 4;
    pub const MODULATE2X: u8 = 5;
    pub const MODULATE4X: u8 = 6;
    pub const ADD: u8 = 7;
    pub const ADDSIGNED: u8 = 8;
    pub const ADDSIGNED2X: u8 = 9;
    pub const SUBTRACT: u8 = 10;
    pub const ADDSMOOTH: u8 = 11;
    pub const BLENDDIFFUSEALPHA: u8 = 12;
    pub const BLENDTEXTUREALPHA: u8 = 13;
    pub const BLENDFACTORALPHA: u8 = 14;
    pub const BLENDTEXTUREALPHAPM: u8 = 15;
    pub const BLENDCURRENTALPHA: u8 = 16;
    pub const PREMODULATE: u8 = 17;
    pub const MODULATEALPHA_ADDCOLOR: u8 = 18;
    pub const MODULATECOLOR_ADDALPHA: u8 = 19;
    pub const MODULATEINVALPHA_ADDCOLOR: u8 = 20;
    pub const MODULATEINVCOLOR_ADDALPHA: u8 = 21;
    pub const BUMPENVMAP: u8 = 22;
    pub const BUMPENVMAPLUMINANCE: u8 = 23;
    pub const DOTPRODUCT3: u8 = 24;
    pub const MULTIPLYADD: u8 = 25;
    pub const LERP: u8 = 26;
}

/// D3DTA_* argument selectors and modifiers.
pub mod ta {
    pub const DIFFUSE: u8 = 0;
    pub const CURRENT: u8 = 1;
    pub const TEXTURE: u8 = 2;
    pub const TFACTOR: u8 = 3;
    pub const SPECULAR: u8 = 4;
    pub const TEMP: u8 = 5;
    pub const CONSTANT: u8 = 6;
    pub const SELECTMASK: u8 = 0x0f;
    pub const COMPLEMENT: u8 = 0x10;
    pub const ALPHAREPLICATE: u8 = 0x20;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VsKey {
    /// XYZRHW positions: already in screen space (`u_screen` maps them).
    pub rhw: bool,
    /// XYZRHW positions drawn without a depth test (no depth buffer, or ZENABLE off): a z
    /// outside [0, 1] isn't clipped. Wine flattens z to 0 there and takes table fog from the
    /// vertex's z (ffp_varying_fogcoord = ec_pos.z); z is clamped into the depth range instead
    /// (WebGPU's table fog still reads the window depth), and the GL table fog reads the
    /// vertex's own z under an orthogonal projection, or w = 1 / rhw under a perspective one
    /// (fog_coord), so the fog of a z inside it is unchanged (d3d9 visual.c
    /// test_table_fog_zw, test_fog's transformed table fog).
    // provenance: wine-informed dlls/wined3d/glsl_shader.c get_projection_matrix
    // Wine: dlls/wined3d/glsl_shader.c get_projection_matrix (z_scale 0 when !zenable),
    // shader_glsl_generate_ffp_vertex_shader (WINED3D_FFP_VS_FOG_DEPTH, transformed)
    pub rhw_flat_z: bool,
    pub normal: bool,
    pub diffuse: bool,
    pub specular: bool,
    /// Bits: diffuse (1), specular (2), and blendweight (4) inputs are D3DCOLOR (B, G, R, A).
    pub color_bgra: u8,
    /// Texture coordinate sets in the vertex, and each one's component count (1-4).
    pub tex_sets: u8,
    pub tex_dims: [u8; 8],
    pub lighting: bool,
    /// Light types of the enabled lights, in order (D3DLIGHTTYPE: 1 point, 2 spot, 3
    /// directional, 4 DirectDraw's D3DLIGHT_PARALLELPOINT), 0 after the last.
    pub lights: [u8; 8],
    pub local_viewer: bool,
    /// DirectDraw before 7's lighting (Wine: WINED3D_LEGACY_FFP_LIGHTING, set by ddraw for
    /// every interface but IDirectDraw7): point and spot attenuation over (range - d) / range,
    /// not divided by, and no specular at power 0.
    pub legacy_lighting: bool,
    pub normalize: bool,
    pub specular_enable: bool,
    /// D3DMATERIALCOLORSOURCE of diffuse, specular, ambient, emissive (0 material, 1 color1,
    /// 2 color2), already resolved against COLORVERTEX and the vertex's colors.
    pub mcs: [u8; 4],
    /// Per stage: D3DTSS_TEXCOORDINDEX (generation mode << 16 folded to bits 4-7, set index in
    /// bits 0-3).
    pub texgen: [u8; 8],
    /// Stages needing a 4x4 texture matrix multiply (bit `i` set when `!rhw` and stage `i` has
    /// `D3DTSS_TEXTURETRANSFORMFLAGS` count 2..=4 or `D3DTTFF_PROJECTED`). Stages without their
    /// bit set copy/pad coordinates directly without matrix work.
    pub texmat_mask: u8,
    /// Vertex fog: 0 none, 1 linear, 2 exp, 3 exp2 (on eye depth), 4 the specular alpha (fog
    /// factor of pretransformed vertices, or FOGVERTEXMODE none), 5 the eye depth itself (for
    /// table fog, which the pixel side computes).
    pub fog: u8,
    /// Table fog (fog 5) coordinate: glsl::fog_coord (1 clip z, 2 clip w).
    pub fog_coord: u8,
    pub range_fog: bool,
    pub point_size: bool,
    /// GL backend: draw primitive is `D3DPT_POINTLIST` (gate point-size math and uniforms so
    /// triangle draws pay zero point-size overhead).
    pub draws_points: bool,
    /// D3DRS_VERTEXBLEND weight count (0 = disabled/0weights, 1..=3 = 1..=3 weights across
    /// WORLDMATRIX(0..=vertex_blends)).
    pub vertex_blends: u8,
    /// User clip planes enabled (bit per plane 0..6, `D3DRS_CLIPPLANEENABLE`).
    pub clip: u8,
}

impl VsKey {
    /// Whether this FFP vertex shader actually reads the transformed eye-space normal.
    pub fn uses_normal(&self) -> bool {
        self.normal
            && !self.rhw
            && (self.lighting || self.texgen.iter().any(|&t| matches!(t >> 4, 1 | 3 | 4)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Stage {
    pub cop: u8,
    pub carg: [u8; 3],
    pub aop: u8,
    pub aarg: [u8; 3],
    /// The result goes to the temp register instead of current.
    pub temp: bool,
    /// Texture type: 0 2D, 1 cube, 2 volume.
    pub tex_type: u8,
    /// D3DTTFF_PROJECTED: non-zero when projected (the vertex stage places the divisor in W).
    pub projected: u8,
    /// How the shader completes the texture's channels (format::Fixup::code).
    pub fixup: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PsKey {
    /// Stages up to the first disabled one.
    pub stages: [Stage; 8],
    pub count: u8,
    pub specular_add: bool,
    pub common: FragCommon,
    /// User clip planes: the clip distance interpolators to test (`glsl::clip_vec4s`).
    pub clip: u8,
    /// Direct3D-immediate-mode colour keying (D3DRENDERSTATE_COLORKEYENABLE with a stage-0
    /// texture that has a source colour key): stage 0's texel is discarded when it lies in the
    /// key's range (State::color_key). Wine: wined3d_ffp_get_fs_settings color_key_enabled,
    /// glsl_shader.c shader_glsl_generate_colour_key_test.
    pub color_key: bool,
    /// D3DRS_POINTSPRITEENABLE on a point-list draw: stage texture coordinates come from
    /// `gl_PointCoord` (with flipped Y matching `d3d_fixup`).
    pub point_sprite: bool,
}

// provenance: wine-port dlls/wined3d/utils.c get_texture_matrix (LGPL-2.1-or-later)
// Wine: dlls/wined3d/utils.c get_texture_matrix
/// Effective 4x4 row-major texture matrix for FFP stage `flags` (`D3DTSS_TEXTURETRANSFORMFLAGS`)
/// and input attribute component count `attrib_count` (0..=4; 3 for generated coordinates).
pub fn compute_texture_matrix(raw: &[f32; 16], flags: u32, attrib_count: u8) -> [f32; 16] {
    const D3DTTFF_PROJECTED: u32 = 0x100;
    let count = flags & !D3DTTFF_PROJECTED;
    let projected = flags & D3DTTFF_PROJECTED != 0;
    if !(2..=4).contains(&count) {
        let mut m = super::IDENTITY;
        if attrib_count < 4 {
            m[15] = 0.0;
        }
        if projected {
            match attrib_count {
                1 => m[3] = 1.0,
                2 => m[7] = 1.0,
                3 => m[11] = 1.0,
                _ => {}
            }
        }
        return m;
    }
    let mut m = *raw;
    // GL/WGPU pads attributes with < 4 components as (..., 0, 0, 1), whereas D3D FFP texture
    // transforms treat them as having 1.0 in the first unused component and 0.0 after.
    if attrib_count == 1 {
        m[12] = m[4];
        m[13] = m[5];
        m[14] = m[6];
        m[15] = m[7];
    } else if attrib_count == 2 {
        m[12] = m[8];
        m[13] = m[9];
        m[14] = m[10];
        m[15] = m[11];
    }
    if count < 4 {
        m[3] = 0.0;
        m[7] = 0.0;
        m[11] = 0.0;
        m[15] = 0.0;
    }
    if count < 3 {
        m[2] = 0.0;
        m[6] = 0.0;
        m[10] = 0.0;
        m[14] = 0.0;
    }
    // Projected sampling in the fragment stage always divides by W: copy the divisor column.
    if projected {
        if count == 2 {
            m[3] = m[1];
            m[7] = m[5];
            m[11] = m[9];
            m[15] = m[13];
        } else if count == 3 {
            m[3] = m[2];
            m[7] = m[6];
            m[11] = m[10];
            m[15] = m[14];
        }
    }
    m
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_mcs (lines 9001-9015) (LGPL-2.1-or-later)
fn mcs(src: u8, material: &str) -> String {
    match src {
        1 => "diffuse_in".to_string(),
        2 => "specular_in".to_string(),
        _ => material.to_string(),
    }
}

// provenance: wine-port dlls/wined3d/glsl_shader.c [shader_glsl_ffp_vertex_lighting, ffp_normalize] (LGPL-2.1-or-later)
/// The fixed-function vertex shader for a key.
pub fn vertex(k: &VsKey) -> String {
    let mut s = String::from("#version 300 es\nprecision highp float;\nprecision highp int;\n");
    s.push_str(glsl::POSITION_FIXUP);
    s.push_str(glsl::VARYINGS_OUT);
    if k.clip != 0 {
        s.push_str(&glsl::clip_varyings_out(glsl::clip_vec4s(k.clip)));
    }
    s.push_str(
        "in vec4 a_pos;\nin vec4 a_blendweight;\nin vec3 a_normal;\nin vec4 a_diffuse;\nin vec4 a_specular;\nin float a_psize;\n",
    );
    for i in 0..k.tex_sets.min(8) {
        let _ = writeln!(s, "in vec4 a_tex{i};");
    }
    if k.clip != 0 {
        s.push_str("uniform vec4 u_clip_planes[6];\n");
    }
    // provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (lines 9268-9271) (LGPL-2.1-or-later)
    s.push_str("uniform mat4 u_wv;\nuniform mat4 u_wv_blend[3];\nuniform mat4 u_proj;\n");
    if k.uses_normal() && k.vertex_blends == 0 {
        s.push_str("uniform mat3 u_normalmat;\n");
    }
    if !k.rhw && k.texmat_mask != 0 {
        for i in 0..8u8 {
            if k.texmat_mask & (1 << i) != 0 {
                let _ = writeln!(s, "uniform mat4 u_texmat{i};");
            }
        }
    }
    s.push_str(
        "uniform vec4 u_screen;
uniform vec4 u_mat_diffuse;\nuniform vec4 u_mat_ambient;\nuniform vec4 u_mat_specular;\nuniform vec4 u_mat_emissive;
uniform float u_mat_power;\nuniform vec4 u_ambient;
uniform vec4 u_light_diffuse[8];\nuniform vec4 u_light_specular[8];\nuniform vec4 u_light_ambient[8];
uniform vec4 u_light_pos[8];\nuniform vec4 u_light_dir[8];
uniform vec4 u_light_att[8];\nuniform vec4 u_light_spot[8];
uniform vec4 u_fogparam;
",
    );
    if k.draws_points {
        s.push_str("uniform vec4 u_pointsize;\nuniform vec4 u_pointscale;\n");
    }
    s.push_str(
        "vec3 ffp_normalize(vec3 n) { float l = dot(n, n); return l == 0.0 ? n : n * inversesqrt(l); }
void main() {
",
    );
    let bgra = |bit: u8| if k.color_bgra & bit != 0 { ".zyxw" } else { "" };
    if k.diffuse {
        let _ = writeln!(s, "    vec4 diffuse_in = a_diffuse{};", bgra(1));
    } else {
        s.push_str("    vec4 diffuse_in = vec4(1.0);\n");
    }
    if k.specular {
        let _ = writeln!(s, "    vec4 specular_in = a_specular{};", bgra(2));
    } else {
        s.push_str("    vec4 specular_in = vec4(0.0);\n");
    }
    if k.rhw {
        // Screen space (x, y in pixels, z in [0, 1], 1/w) to Direct3D clip space: u_screen is
        // (viewport x, y, 2 / width, -2 / height); w = 1 / rhw restores perspective-correct
        // interpolation.
        s.push_str(
            "    vec4 ec_pos = vec4(a_pos.xyz, 1.0);
    float d3d_ez = a_pos.z;
    float w = (a_pos.w == 0.0) ? 1.0 : 1.0 / a_pos.w;
    vec4 clip = vec4((a_pos.x - u_screen.x) * u_screen.z - 1.0, (a_pos.y - u_screen.y) * u_screen.w + 1.0, a_pos.z, 1.0) * w;
",
        );
        if k.rhw_flat_z {
            s.push_str("    clip.z = max(min(clip.z, clip.w), 0.0);\n");
        }
        s.push_str("    gl_Position = d3d_fixup(clip);\n");
        for idx in 0..glsl::clip_vec4s(k.clip) {
            let _ = writeln!(s, "    d3d_cd{idx} = vec4(1.0);");
        }
    } else if k.vertex_blends > 0 {
        // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (LGPL-2.1-or-later)
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (vertexblends).
        let n = k.vertex_blends.min(3) as usize;
        let _ = writeln!(s, "    vec4 bw = a_blendweight{};", bgra(4));
        let mut last = String::from("1.0");
        for i in 0..n {
            let _ = write!(last, " - bw[{i}]");
        }
        let _ = writeln!(s, "    bw[{n}] = {last};");
        s.push_str("    vec4 pos4 = vec4(a_pos.xyz, 1.0);\n");
        s.push_str("    vec4 ec_pos = bw[0] * (u_wv * pos4);\n");
        for i in 1..=n {
            let bi = i.saturating_sub(1);
            let _ = writeln!(s, "    ec_pos += bw[{i}] * (u_wv_blend[{bi}] * pos4);");
        }
        s.push_str(
            "    vec4 d3d_clip = u_proj * ec_pos;\n    gl_Position = d3d_fixup(d3d_clip);\n",
        );
        if k.clip != 0 {
            s.push_str(&glsl::clip_distances(k.clip, "ec_pos"));
        }
        s.push_str("    float d3d_ez = ec_pos.z;\n    ec_pos /= ec_pos.w;\n");
        // provenance-end
    } else {
        s.push_str(
            "    vec4 ec_pos = u_wv * vec4(a_pos.xyz, 1.0);
    vec4 d3d_clip = u_proj * ec_pos;
    gl_Position = d3d_fixup(d3d_clip);
",
        );
        if k.clip != 0 {
            s.push_str(&glsl::clip_distances(k.clip, "ec_pos"));
        }
        s.push_str("    float d3d_ez = ec_pos.z;\n    ec_pos /= ec_pos.w;\n");
    }
    s.push_str("    vec3 normal = vec3(0.0);\n");
    if k.uses_normal() {
        if k.vertex_blends > 0 {
            // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (LGPL-2.1-or-later)
            let n = k.vertex_blends.min(3) as usize;
            s.push_str("    normal = bw[0] * (mat3(u_wv) * a_normal);\n");
            for i in 1..=n {
                let bi = i.saturating_sub(1);
                let _ = writeln!(
                    s,
                    "    normal += bw[{i}] * (mat3(u_wv_blend[{bi}]) * a_normal);"
                );
            }
            // provenance-end
        } else {
            s.push_str("    normal = u_normalmat * a_normal;\n");
        }
        if k.normalize {
            s.push_str("    normal = ffp_normalize(normal);\n");
        }
    }
    // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_vertex_lighting + shader_glsl_ffp_vertex_lighting_footer (lines 9017-9162) and the clamp of the varyings (9351-9352) (LGPL-2.1-or-later)
    if k.lighting && !k.rhw {
        let (dm, sm, am, em) = (
            mcs(k.mcs[0], "u_mat_diffuse"),
            mcs(k.mcs[1], "u_mat_specular"),
            mcs(k.mcs[2], "u_mat_ambient"),
            mcs(k.mcs[3], "u_mat_emissive"),
        );
        s.push_str(
            "    vec3 ambient = u_ambient.xyz;\n    vec3 diffuse = vec3(0.0);\n    vec4 specular = vec4(0.0);\n    vec3 dir, dst;\n    float att, t;\n",
        );
        for (i, &ty) in k.lights.iter().enumerate() {
            if ty == 0 {
                break;
            }
            let footer = |s: &mut String| {
                let _ = writeln!(
                    s,
                    "        diffuse += clamp(dot(dir, normal), 0.0, 1.0) * u_light_diffuse[{i}].xyz * att;"
                );
                if k.local_viewer {
                    s.push_str(
                        "        t = dot(normal, ffp_normalize(dir - ffp_normalize(ec_pos.xyz)));\n",
                    );
                } else {
                    s.push_str(
                        "        t = dot(normal, ffp_normalize(dir + vec3(0.0, 0.0, -1.0)));\n",
                    );
                }
                if k.specular_enable {
                    let power0 = if k.legacy_lighting {
                        " && u_mat_power > 0.0"
                    } else {
                        ""
                    };
                    let _ = writeln!(
                        s,
                        "        if (dot(dir, normal) > 0.0 && t > 0.0{power0}) specular += pow(t, u_mat_power) * u_light_specular[{i}] * att;"
                    );
                }
            };
            match ty {
                3 => {
                    let _ = writeln!(
                        s,
                        "    {{ ambient += u_light_ambient[{i}].xyz; att = 1.0; dir = ffp_normalize(-u_light_dir[{i}].xyz);"
                    );
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
                4 => {
                    // D3DLIGHT_PARALLELPOINT (DirectDraw's; Wine: parallel_point_light_count):
                    // the direction to the light's position, unattenuated.
                    let _ = writeln!(
                        s,
                        "    {{ ambient += u_light_ambient[{i}].xyz; att = 1.0; dir = ffp_normalize(u_light_pos[{i}].xyz);"
                    );
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
                _ => {
                    let _ = writeln!(
                        s,
                        "    dir = u_light_pos[{i}].xyz - ec_pos.xyz;
    dst.z = dot(dir, dir); dst.y = sqrt(dst.z); dst.x = 1.0;"
                    );
                    if k.legacy_lighting {
                        // Wine: the range-relative distance, and no reciprocal (below).
                        let _ = writeln!(
                            s,
                            "    dst.y = (u_light_att[{i}].x - dst.y) / u_light_att[{i}].x; dst.z = dst.y * dst.y;
    if (dst.y > 0.0) {{
        dir = ffp_normalize(dir);
        att = dot(dst, u_light_att[{i}].yzw);"
                        );
                    } else {
                        let _ = writeln!(
                            s,
                            "    if (dst.y <= u_light_att[{i}].x) {{
        dir = ffp_normalize(dir);
        att = 1.0 / dot(dst, u_light_att[{i}].yzw);"
                        );
                    }
                    if ty == 2 {
                        // u_light_spot: cos(theta / 2), cos(phi / 2), falloff.
                        let _ = writeln!(
                            s,
                            "        t = dot(-dir, ffp_normalize(u_light_dir[{i}].xyz));
        if (t <= u_light_spot[{i}].y) att = 0.0;
        else if (t <= u_light_spot[{i}].x) att *= pow((t - u_light_spot[{i}].y) / (u_light_spot[{i}].x - u_light_spot[{i}].y), u_light_spot[{i}].z);"
                        );
                    }
                    let _ = writeln!(s, "        ambient += u_light_ambient[{i}].xyz * att;");
                    if k.normal {
                        footer(&mut s);
                    }
                    s.push_str("    }\n");
                }
            }
        }
        let _ = writeln!(
            s,
            "    vec4 color0 = vec4({am}.xyz * ambient + {dm}.xyz * diffuse + {em}.xyz, {dm}.w);"
        );
        if k.specular_enable {
            let _ = writeln!(s, "    vec4 color1 = {sm} * specular;");
        } else {
            s.push_str("    vec4 color1 = specular_in;\n");
        }
    } else {
        s.push_str("    vec4 color0 = diffuse_in;\n    vec4 color1 = specular_in;\n");
    }
    s.push_str("    d3d_c0 = clamp(color0, 0.0, 1.0);\n    d3d_c1 = clamp(color1, 0.0, 1.0);\n");
    // provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader texgen switch (lines 9367-9411) (LGPL-2.1-or-later)
    for i in 0..8 {
        let tg = k.texgen[i];
        // provenance-end
        let set = (tg & 15) as usize;
        let has_mat = !k.rhw && (k.texmat_mask & (1 << i) != 0);
        let dim = k.tex_dims.get(set).copied().unwrap_or(0);
        let coord = match tg >> 4 {
            1 => {
                if has_mat || k.rhw {
                    "vec4(normal, 1.0)".to_string()
                } else {
                    "vec4(normal, 0.0)".to_string()
                }
            }
            2 => {
                if has_mat || k.rhw {
                    "ec_pos".to_string()
                } else {
                    "vec4(ec_pos.xyz, 0.0)".to_string()
                }
            }
            3 => {
                let w = if has_mat || k.rhw { "1.0" } else { "0.0" };
                format!("vec4(reflect(ffp_normalize(ec_pos.xyz), normal), {w})")
            }
            4 => {
                // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader
                // (WINED3DTSS_TCI_SPHEREMAP uses r.z - 1.0 in D3D's left-handed eye space).
                let expr = if has_mat {
                    format!("u_texmat{i} * vec4(r.xy / m + 0.5, 0.0, 1.0)")
                } else if k.rhw {
                    "vec4(r.xy / m + 0.5, 0.0, 1.0)".to_string()
                } else {
                    "vec4(r.xy / m + 0.5, 0.0, 0.0)".to_string()
                };
                let _ = writeln!(
                    s,
                    "    {{ vec3 r = reflect(ffp_normalize(ec_pos.xyz), normal); float m = 2.0 * length(vec3(r.xy, r.z - 1.0)); d3d_t{i} = {expr}; }}"
                );
                continue;
            }
            _ if set < k.tex_sets as usize && dim > 0 => {
                if has_mat || k.rhw || dim >= 4 {
                    format!("a_tex{set}")
                } else {
                    format!("vec4(a_tex{set}.xyz, 0.0)")
                }
            }
            _ if k.rhw => "vec4(0.0, 0.0, 0.0, 1.0)".to_string(),
            _ => "vec4(0.0)".to_string(),
        };
        if has_mat {
            let _ = writeln!(s, "    d3d_t{i} = u_texmat{i} * {coord};");
        } else {
            let _ = writeln!(s, "    d3d_t{i} = {coord};");
        }
    }
    // provenance-begin: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader fog switch (lines 9413-9450) (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Fog. u_fogparam: start, end, density, 1 / (end - start).
    let depth = if k.range_fog {
        "length(ec_pos.xyz)"
    } else {
        // The eye z before the divide by w: d3d9 visual.c test_fog (FFP, vertex fog, a view
        // matrix with _44 = 2) expects 1 - exp(-0.6) at z 0.2 * 3, not z / w (Wine divides
        // first and marks it todo_wine).
        "abs(d3d_ez)"
    };
    match k.fog {
        1 => {
            let _ = writeln!(s, "    d3d_fog = (u_fogparam.y - {depth}) * u_fogparam.w;");
        }
        2 => {
            let _ = writeln!(s, "    d3d_fog = exp(-u_fogparam.z * {depth});");
        }
        3 => {
            let _ = writeln!(
                s,
                "    {{ float f = u_fogparam.z * {depth}; d3d_fog = exp(-f * f); }}"
            );
        }
        4 => s.push_str("    d3d_fog = specular_in.w;\n"),
        // Table fog's coordinate (glsl::fog_coord): an XYZRHW vertex's own z, or w = 1 / rhw.
        // That is Windows' (d3d9 visual.c test_fog). Under a perspective projection Wine 12.0-rc1
        // fogs fixed-function vertices by abs(ec_pos.z) and XYZRHW ones by ec_pos.z, their own z
        // (glsl_shader.c:9432, 9436), the todo_wine_if at visual.c:28755.
        5 => s.push_str(match (k.rhw, k.fog_coord) {
            (true, 1) => "    d3d_fog = a_pos.z;\n",
            (true, _) => "    d3d_fog = clip.w;\n",
            (false, 1) => "    d3d_fog = d3d_clip.z;\n",
            (false, _) => "    d3d_fog = d3d_clip.w;\n",
        }),
        _ => s.push_str("    d3d_fog = 1.0;\n"),
    }
    // provenance-end
    // provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (LGPL-2.1-or-later)
    // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (point size
    // attenuation and [POINTSIZE_MIN, POINTSIZE_MAX] clamp, only for D3DPT_POINTLIST).
    if k.draws_points {
        let ps_in = if k.point_size {
            "a_psize"
        } else {
            "u_pointsize.x"
        };
        if k.rhw {
            let _ = writeln!(
                s,
                "    gl_PointSize = min(max({ps_in}, u_pointsize.y), u_pointsize.z);"
            );
        } else {
            let _ = writeln!(
                s,
                "    {{ float d3d_pa = u_pointscale.x + u_pointscale.y * length(ec_pos.xyz) + u_pointscale.z * dot(ec_pos.xyz, ec_pos.xyz); float d3d_ps = d3d_pa > 0.0 ? ({ps_in}) / sqrt(d3d_pa) : ({ps_in}); gl_PointSize = min(max(d3d_ps, u_pointsize.y), u_pointsize.z); }}"
            );
        }
        s.push_str("    if (gl_PointSize <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);\n");
    }
    // provenance-end
    s.push_str("}\n");
    s
}

/// The fixed-function vertex shader's attribute names, by location.
pub const ATTRIB_NAMES: [(&str, u32); 14] = [
    ("a_pos", attr::POSITION),
    ("a_blendweight", attr::BLENDWEIGHT),
    ("a_normal", attr::NORMAL),
    ("a_psize", attr::PSIZE),
    ("a_diffuse", attr::DIFFUSE),
    ("a_specular", attr::SPECULAR),
    ("a_tex0", attr::TEXCOORD0),
    ("a_tex1", attr::TEXCOORD0 + 1),
    ("a_tex2", attr::TEXCOORD0 + 2),
    ("a_tex3", attr::TEXCOORD0 + 3),
    ("a_tex4", attr::TEXCOORD0 + 4),
    ("a_tex5", attr::TEXCOORD0 + 5),
    ("a_tex6", attr::TEXCOORD0 + 6),
    ("a_tex7", attr::TEXCOORD0 + 7),
];

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_get_ffp_fragment_op_arg (lines 9464-9555) (LGPL-2.1-or-later)
fn arg(a: u8, stage: usize, out: &mut String, n: usize) -> String {
    let mut v = match a & ta::SELECTMASK {
        ta::DIFFUSE => "d3d_c0".to_string(),
        ta::CURRENT => "ret".to_string(),
        ta::TEXTURE => format!("tex{stage}"),
        ta::TFACTOR => "u_tfactor".to_string(),
        ta::SPECULAR => "d3d_c1".to_string(),
        ta::TEMP => "temp_reg".to_string(),
        ta::CONSTANT => format!("u_tssconst[{stage}]"),
        _ => "vec4(0.0)".to_string(),
    };
    if a & ta::COMPLEMENT != 0 {
        let _ = writeln!(out, "    arg{n} = vec4(1.0) - {v};");
        v = format!("arg{n}");
    }
    if a & ta::ALPHAREPLICATE != 0 {
        let _ = writeln!(out, "    arg{n} = vec4({v}.w);");
        v = format!("arg{n}");
    }
    v
}

// provenance: wine-port dlls/wined3d/glsl_shader.c shader_glsl_ffp_fragment_op (lines 9557-9701) (LGPL-2.1-or-later)
fn op(out: &mut String, stage: usize, mask: &str, temp: bool, o: u8, args: [u8; 3]) {
    let d = if temp { "temp_reg" } else { "ret" };
    // args: [arg0, arg1, arg2] as D3D numbers them (ARG0 for MULTIPLYADD / LERP).
    let a1 = arg(args[1], stage, out, 1);
    let a2 = arg(args[2], stage, out, 2);
    let a0 = arg(args[0], stage, out, 0);
    let m = mask;
    let e = match o {
        top::DISABLE | top::BUMPENVMAP | top::BUMPENVMAPLUMINANCE => return,
        top::SELECTARG1 => format!("{a1}{m}"),
        top::SELECTARG2 => format!("{a2}{m}"),
        top::MODULATE => format!("{a1}{m} * {a2}{m}"),
        top::MODULATE2X => format!("clamp({a1}{m} * {a2}{m} * 2.0, 0.0, 1.0)"),
        top::MODULATE4X => format!("clamp({a1}{m} * {a2}{m} * 4.0, 0.0, 1.0)"),
        top::ADD => format!("clamp({a1}{m} + {a2}{m}, 0.0, 1.0)"),
        top::ADDSIGNED => format!("clamp({a1}{m} + ({a2} - vec4(0.5)){m}, 0.0, 1.0)"),
        top::ADDSIGNED2X => {
            format!("clamp(({a1}{m} + ({a2} - vec4(0.5)){m}) * 2.0, 0.0, 1.0)")
        }
        top::SUBTRACT => format!("clamp({a1}{m} - {a2}{m}, 0.0, 1.0)"),
        top::ADDSMOOTH => format!("clamp((vec4(1.0) - {a1}){m} * {a2}{m} + {a1}{m}, 0.0, 1.0)"),
        top::BLENDDIFFUSEALPHA => format!("mix({a2}{m}, {a1}{m}, d3d_c0.w)"),
        top::BLENDTEXTUREALPHA => format!("mix({a2}{m}, {a1}{m}, tex{stage}.w)"),
        top::BLENDFACTORALPHA => format!("mix({a2}{m}, {a1}{m}, u_tfactor.w)"),
        top::BLENDTEXTUREALPHAPM => {
            format!("clamp({a2}{m} * (1.0 - tex{stage}.w) + {a1}{m}, 0.0, 1.0)")
        }
        top::BLENDCURRENTALPHA => format!("mix({a2}{m}, {a1}{m}, ret.w)"),
        top::PREMODULATE => format!("{a1}{m}"),
        top::MODULATEALPHA_ADDCOLOR => format!("clamp({a2}{m} * {a1}.w + {a1}{m}, 0.0, 1.0)"),
        top::MODULATECOLOR_ADDALPHA => format!("clamp({a1}{m} * {a2}{m} + {a1}.w, 0.0, 1.0)"),
        top::MODULATEINVALPHA_ADDCOLOR => {
            format!("clamp({a2}{m} * (1.0 - {a1}.w) + {a1}{m}, 0.0, 1.0)")
        }
        top::MODULATEINVCOLOR_ADDALPHA => {
            format!("clamp((vec4(1.0) - {a1}){m} * {a2}{m} + {a1}.w, 0.0, 1.0)")
        }
        top::DOTPRODUCT3 => {
            format!("vec4(clamp(dot({a1}.xyz - 0.5, {a2}.xyz - 0.5) * 4.0, 0.0, 1.0)){m}")
        }
        top::MULTIPLYADD => format!("clamp({a1}{m} * {a2}{m} + {a0}{m}, 0.0, 1.0)"),
        top::LERP => format!("mix({a2}{m}, {a1}{m}, {a0}{m})"),
        _ => format!("{a1}{m}"),
    };
    let _ = writeln!(out, "    {d}{m} = {e};");
}

/// Stage `i` samples its texture: its ops read it, or (stage 0) the colour key tests it (Wine:
/// shader_glsl_generate_ffp_fragment_shader samples stage 0 for color_key_enabled).
pub(super) fn samples(k: &PsKey, i: usize, st: &Stage) -> bool {
    uses_texture(st) || (i == 0 && k.color_key)
}

fn uses_texture(st: &Stage) -> bool {
    let any = |args: [u8; 3]| args.iter().any(|&a| a & ta::SELECTMASK == ta::TEXTURE);
    any(st.carg)
        || any(st.aarg)
        || matches!(
            st.cop,
            top::BLENDTEXTUREALPHA
                | top::BLENDTEXTUREALPHAPM
                | top::BUMPENVMAP
                | top::BUMPENVMAPLUMINANCE
        )
        || matches!(st.aop, top::BLENDTEXTUREALPHA | top::BLENDTEXTUREALPHAPM)
}

// provenance-begin: wine-port dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader (lines 9704-10069) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The fixed-function fragment shader for a key. Samplers are `s<stage>`.
pub fn fragment(k: &PsKey) -> String {
    let mut s = String::from("#version 300 es\nprecision highp float;\nprecision highp int;\n");
    s.push_str(glsl::VARYINGS_IN);
    if k.clip != 0 {
        s.push_str(&glsl::clip_varyings_in(k.clip));
    }
    s.push_str(glsl::FRAG_COMMON_UNIFORMS);
    s.push_str("uniform vec4 u_tfactor;\nuniform vec4 u_tssconst[8];\nuniform vec4 u_bumpenv[8];\nuniform vec2 u_bumplum[8];\n");
    if k.color_key {
        s.push_str("uniform vec4 u_colorkey[2];\n");
    }
    let n = (k.count as usize).min(8);
    for (i, st) in k.stages[..n].iter().enumerate() {
        if samples(k, i, st) {
            let t = match st.tex_type {
                1 => "samplerCube",
                2 => "sampler3D",
                _ => "sampler2D",
            };
            let _ = writeln!(s, "uniform highp {t} s{i};");
        }
    }
    s.push_str("out vec4 o_color;\nvoid main() {\n");
    if k.clip != 0 {
        s.push_str(&glsl::clip_discard(k.clip));
    }
    s.push_str(
        "    vec4 ret = d3d_c0;\n    vec4 temp_reg = vec4(0.0);\n    vec4 arg0, arg1, arg2;\n",
    );
    for (i, st) in k.stages[..n].iter().enumerate() {
        if !samples(k, i, st) {
            let _ = writeln!(s, "    vec4 tex{i} = vec4(1.0);");
            continue;
        }
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader:
        // point sprites replace every stage's texture coordinate with point coords (z=0, w=0).
        // `d3d_fixup` flips Y, so D3D top (v=0) is GL bottom (gl_PointCoord.y=1).
        let tc = if k.point_sprite {
            "vec4(gl_PointCoord.x, 1.0 - gl_PointCoord.y, 0.0, 0.0)".to_string()
        } else {
            format!("d3d_t{i}")
        };
        // The stage before a bump-mapping stage perturbs this one's coordinates.
        let coord = if i > 0
            && matches!(
                k.stages[i - 1].cop,
                top::BUMPENVMAP | top::BUMPENVMAPLUMINANCE
            ) {
            let b = i - 1;
            if st.projected != 0 {
                format!(
                    "vec4({tc}.xy + (mat2(u_bumpenv[{b}].xy, u_bumpenv[{b}].zw) * tex{b}.xy) * {tc}.w, {tc}.zw)"
                )
            } else {
                format!(
                    "vec4({tc}.xy + mat2(u_bumpenv[{b}].xy, u_bumpenv[{b}].zw) * tex{b}.xy, {tc}.zw)"
                )
            }
        } else {
            tc
        };
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader:
        // projected sampling divides by W (cube textures are never projected).
        let lookup = match (st.tex_type, st.projected != 0) {
            (0, true) => format!(
                "texture(s{i}, (({coord}).w != 0.0 ? ({coord}).xy / ({coord}).w : vec2(0.0)))"
            ),
            (0, false) => format!("texture(s{i}, ({coord}).xy)"),
            (1, _) => format!("texture(s{i}, ({coord}).xyz)"),
            (_, true) => format!(
                "texture(s{i}, (({coord}).w != 0.0 ? ({coord}).xyz / ({coord}).w : vec3(0.0)))"
            ),
            (_, false) => format!("texture(s{i}, ({coord}).xyz)"),
        };
        let lookup = super::format::fixup_glsl(st.fixup, &lookup);
        let _ = writeln!(s, "    vec4 tex{i} = {lookup};");
        if i > 0 && k.stages[i - 1].cop == top::BUMPENVMAPLUMINANCE {
            let b = i - 1;
            let _ = writeln!(
                s,
                "    tex{i}.rgb *= clamp(tex{b}.z * u_bumplum[{b}].x + u_bumplum[{b}].y, 0.0, 1.0);"
            );
        }
    }
    if k.color_key && n > 0 {
        // Wine: shader_glsl_generate_colour_key_test (low and high carry the half-step slop).
        s.push_str(
            "    if (all(greaterThanEqual(tex0, u_colorkey[0])) && all(lessThan(tex0, u_colorkey[1])))\n        discard;\n",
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
            // Replicated to alpha too.
            let d = if st.temp { "temp_reg" } else { "ret" };
            let _ = writeln!(s, "    {d}.w = {d}.x;");
        } else {
            op(&mut s, i, ".w", st.temp, st.aop, st.aarg);
        }
    }
    if k.specular_add {
        s.push_str("    ret.xyz = clamp(ret.xyz + d3d_c1.xyz, 0.0, 1.0);\n");
    }
    glsl::frag_epilogue(&mut s, k.common, "ret");
    s.push_str("    o_color = ret;\n}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stage_zero() {
        let mut k = PsKey::default();
        k.count = 1;
        k.stages[0] = Stage {
            cop: top::MODULATE,
            carg: [ta::CURRENT, ta::TEXTURE, ta::DIFFUSE],
            aop: top::SELECTARG1,
            aarg: [ta::CURRENT, ta::TEXTURE, ta::DIFFUSE],
            ..Default::default()
        };
        let g = fragment(&k);
        assert!(g.contains("vec4 tex0 = texture(s0, (d3d_t0).xy);"), "{g}");
        assert!(g.contains("ret.xyz = tex0.xyz * d3d_c0.xyz;"), "{g}");
        assert!(g.contains("ret.w = tex0.w;"), "{g}");
    }

    #[test]
    fn rhw_vertex_with_colors() {
        let k = VsKey {
            rhw: true,
            diffuse: true,
            color_bgra: 1,
            tex_sets: 1,
            tex_dims: [2; 8],
            texgen: [0, 1, 2, 3, 4, 5, 6, 7],
            ..Default::default()
        };
        let g = vertex(&k);
        assert!(g.contains("vec4 diffuse_in = a_diffuse.zyxw;"), "{g}");
        assert!(g.contains("gl_Position = d3d_fixup(clip);"), "{g}");
        assert!(g.contains("d3d_t0 = a_tex0;"), "{g}");
        assert!(g.contains("d3d_t1 = vec4(0.0, 0.0, 0.0, 1.0);"), "{g}");
    }

    #[test]
    fn lit_vertex() {
        let mut k = VsKey {
            normal: true,
            lighting: true,
            specular_enable: true,
            ..Default::default()
        };
        k.lights[0] = 3;
        k.lights[1] = 2;
        let g = vertex(&k);
        assert!(
            g.contains("dir = ffp_normalize(-u_light_dir[0].xyz);"),
            "{g}"
        );
        assert!(g.contains("u_light_spot[1]"), "{g}");
        assert!(
            g.contains("vec4 color1 = u_mat_specular * specular;"),
            "{g}"
        );
    }
}
// provenance-end
