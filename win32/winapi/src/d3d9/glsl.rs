//! Direct3D 9 shader bytecode (shader.rs) to GLSL ES 3.00, the WebGL2 shading language.
//! Semantics follow wined3d's glsl_shader.c (read, not linked; LGPL).
//!
//! Done: vs_1_1 and ps_1_1 to ps_1_4, which is what Hitman: Blood Money creates with
//! CreateVertexShader/CreatePixelShader. The structure is the one shader models 2 and 3 need
//! (dcl'd samplers, texld variants, flow control are parsed and partly translated), but those
//! paths are untested.
//!
//! The interface between stages is fixed, so any vertex half links with any pixel half
//! (translated or fixed-function, ffp.rs): vertex shaders write `d3d_c0`, `d3d_c1` (colors),
//! `d3d_t0`..`d3d_t7` (texture coordinates) and `d3d_fog`, and leave positions in Direct3D's
//! clip space for `POSITION_FIXUP` to map to GL's.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::shader::{self, Dst, Ins, Shader, Src, Stage, op, reg, srcmod};
use std::fmt::Write;

/// The varyings every vertex half writes and every pixel half reads.
pub const VARYINGS_OUT: &str = "out vec4 d3d_c0;
out vec4 d3d_c1;
out vec4 d3d_t0;
out vec4 d3d_t1;
out vec4 d3d_t2;
out vec4 d3d_t3;
out vec4 d3d_t4;
out vec4 d3d_t5;
out vec4 d3d_t6;
out vec4 d3d_t7;
out float d3d_fog;
";

pub const VARYINGS_IN: &str = "in vec4 d3d_c0;
in vec4 d3d_c1;
in vec4 d3d_t0;
in vec4 d3d_t1;
in vec4 d3d_t2;
in vec4 d3d_t3;
in vec4 d3d_t4;
in vec4 d3d_t5;
in vec4 d3d_t6;
in vec4 d3d_t7;
in float d3d_fog;
";

/// `src` (a vertex or fragment stage holding VARYINGS_OUT or VARYINGS_IN) with the colour
/// varyings `flat`: Direct3D's D3DSHADE_FLAT shades a primitive with one vertex's colours, and
/// GLSL ES 3.00 wants the same qualifier on both stages.
// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader
// (flat_shading: the colour varyings declared `flat`)
pub fn flat_varyings(src: &str) -> String {
    src.replacen(
        "out vec4 d3d_c0;\nout vec4 d3d_c1;\n",
        "flat out vec4 d3d_c0;\nflat out vec4 d3d_c1;\n",
        1,
    )
    .replacen(
        "in vec4 d3d_c0;\nin vec4 d3d_c1;\n",
        "flat in vec4 d3d_c0;\nflat in vec4 d3d_c1;\n",
        1,
    )
}

/// D3DCAPS9.MaxPrimitiveCount as this device reports it (and Windows' HAL devices commonly do).
pub const MAX_PRIMITIVE_COUNT: u32 = 0x00ff_ffff;

/// Whether `flat_order` reorders the D3DPRIMITIVETYPE `prim` (lines and triangles).
pub fn flat_prim(prim: u32) -> bool {
    matches!(prim, 2..=6)
}

/// The order to draw a primitive's vertices in for D3DSHADE_FLAT under GL's last-vertex
/// convention: the D3DPRIMITIVETYPE `prim` over `n` vertices, as positions into them, and the
/// GL mode (TRIANGLES or LINES) to draw that list with. Each triangle is rotated, keeping its
/// winding, so that the vertex Direct3D shades it with comes last: a list's first vertex, a
/// strip triangle i's vertex i, a fan triangle i's vertex i + 1 (Direct3D's first vertex of
/// the triangle; GL's ARB_provoking_vertex first-vertex convention, which wined3d selects).
/// None for points (one vertex each; `flat_prim`), or when the list can't be allocated (`n` is
/// the program's: the caller has checked it against guest memory, and this doesn't abort).
// provenance: wine-informed ddraw tests test_shademode (expected colours per primitive type)
pub fn flat_order(prim: u32, n: usize) -> Option<(u32, Vec<usize>)> {
    // Positions stay below n (a draw's vertex count), so the wrapping operations never wrap.
    let at = |i: usize, k: usize, d: usize| i.wrapping_mul(k).wrapping_add(d);
    let tris = n.saturating_sub(2);
    let (len, mode) = match prim {
        2 => (n & !1, 0x0001),
        3 => (n.saturating_sub(1).saturating_mul(2), 0x0001),
        4 => (n.saturating_sub(n.checked_rem(3).unwrap_or(0)), 0x0004),
        5 | 6 => (tris.saturating_mul(3), 0x0004),
        _ => return None,
    };
    let mut order: Vec<usize> = Vec::new();
    order.try_reserve_exact(len).ok()?;
    match prim {
        2 => order.extend((0..n >> 1).flat_map(|i| [at(i, 2, 1), at(i, 2, 0)])),
        3 => order.extend((0..n.saturating_sub(1)).flat_map(|i| [at(i, 1, 1), i])),
        4 => order.extend(
            (0..n.checked_div(3).unwrap_or(0))
                .flat_map(|i| [at(i, 3, 1), at(i, 3, 2), at(i, 3, 0)]),
        ),
        // GL draws strip triangle i as (i, i+1, i+2), odd ones as (i+1, i, i+2).
        5 => order.extend((0..tris).flat_map(|i| {
            if i & 1 == 0 {
                [at(i, 1, 1), at(i, 1, 2), i]
            } else {
                [at(i, 1, 2), at(i, 1, 1), i]
            }
        })),
        _ => order.extend((0..tris).flat_map(|i| [at(i, 1, 2), 0, at(i, 1, 1)])),
    }
    Some((mode, order))
}

/// Direct3D clip space to GL's, given `p` (a vec4) in Direct3D's:
/// - y is flipped: frames are drawn upside down in GL terms, so that row 0 of every render
///   target is its top row as in Direct3D, and textures sample with Direct3D's coordinates
///   (the backend swaps the front face to match);
/// - pixel centers are at whole coordinates in Direct3D and at half ones in GL: half a pixel
///   right and down (`u_posfix` = (1 / viewport width, 1 / viewport height));
/// - z goes from [0, w] to [-w, w].
pub const POSITION_FIXUP: &str = "uniform vec4 u_posfix;
vec4 d3d_fixup(vec4 p) {
    return vec4(p.x + p.w * u_posfix.x, -p.y + p.w * u_posfix.y, 2.0 * p.z - p.w, p.w);
}
";

/// Fragment state outside the shader that Direct3D 9 still applies to shader output: alpha test
/// and fog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FragCommon {
    /// D3DCMPFUNC of the alpha test, 0 for none (off, or ALWAYS).
    pub alpha_func: u8,
    /// Fog: 0 none; 1-3 per pixel (table) linear, exp, exp2 on depth; 4 the vertex's fog
    /// factor (`d3d_fog`).
    pub fog: u8,
    /// D3DSHADE_FLAT: the colour varyings aren't interpolated (`flat_varyings`). The GL
    /// backend then also reorders each primitive's vertices (`flat_order`), since GL takes a
    /// flat value from the last vertex and Direct3D from the first.
    pub flat: bool,
}

/// The fragment shader's uniforms for `FragCommon`, and its tail: `c` is the color.
pub const FRAG_COMMON_UNIFORMS: &str = "uniform float u_alpharef;
uniform vec4 u_fogcolor;
uniform vec4 u_fogparam;
";

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_fog_code (7662-7690), shader_glsl_generate_alpha_test (7692-7718) (borderline: see plans/PROVENANCE_INVENTORY.md)
pub fn frag_epilogue(out: &mut String, f: FragCommon, c: &str) {
    if f.fog != 0 {
        let factor = match f.fog {
            // Table fog on the vertex stage's fog coordinate (clip z or w: glsl::fog_coord), as
            // wined3d's ffp_varying_fogcoord, not the window depth. When start == end, pixels in
            // front of start stay unfogged (Wine: dlls/d3d9/tests/visual.c fog_special_test).
            1 => "(u_fogparam.x == u_fogparam.y ? (d3d_fog < u_fogparam.x ? 1.0 : 0.0) : (u_fogparam.y - d3d_fog) * u_fogparam.w)".to_string(),
            2 => "exp(-u_fogparam.z * d3d_fog)".to_string(),
            3 => "exp(-(u_fogparam.z * d3d_fog) * (u_fogparam.z * d3d_fog))".to_string(),
            _ => "d3d_fog".to_string(),
        };
        let _ = writeln!(
            out,
            "    {c}.rgb = mix(u_fogcolor.rgb, {c}.rgb, clamp({factor}, 0.0, 1.0));"
        );
    }
    if f.alpha_func != 0 {
        // Direct3D compares the alpha as 8 bits with its 0-255 reference.
        let cmp = match f.alpha_func {
            1 => "false",
            2 => "a < u_alpharef",
            3 => "a == u_alpharef",
            4 => "a <= u_alpharef",
            5 => "a > u_alpharef",
            6 => "a != u_alpharef",
            7 => "a >= u_alpharef",
            _ => "true",
        };
        let _ = writeln!(
            out,
            "    {{ float a = floor(clamp({c}.a, 0.0, 1.0) * 255.0 + 0.5); if (!({cmp})) discard; }}"
        );
    }
}

const HELPERS: &str = "const float FLT_MAX = 3.402823466e38;
float d3d_rcp(float x) { return x == 0.0 ? FLT_MAX : 1.0 / x; }
float d3d_rsq(float x) { return x == 0.0 ? FLT_MAX : inversesqrt(abs(x)); }
float d3d_log(float x) { return x == 0.0 ? -FLT_MAX : log2(abs(x)); }
vec4 d3d_lit(vec4 s) {
    float p = s.x > 0.0 ? pow(max(s.y, 0.0), clamp(s.w, -127.9961, 127.9961)) : 0.0;
    return vec4(1.0, max(s.x, 0.0), p, 1.0);
}
";

/// User clip planes: the vec4 interpolators the distances of the enabled planes (bit per plane,
/// `D3DRS_CLIPPLANEENABLE`) take, planes 0-3 in `d3d_cd0`, 4-5 in `d3d_cd1`.
pub fn clip_vec4s(mask: u8) -> u8 {
    if mask & 0x30 != 0 {
        2
    } else if mask & 0x0f != 0 {
        1
    } else {
        0
    }
}

/// Vertex-stage clip distance output declarations for `n` (`clip_vec4s`) vec4 interpolators.
pub fn clip_varyings_out(n: u8) -> String {
    let mut s = String::new();
    for k in 0..n.min(2) {
        let _ = writeln!(s, "out vec4 d3d_cd{k};");
    }
    s
}

/// Fragment-stage clip distance input declarations for `n` (`clip_vec4s`) vec4 interpolators.
pub fn clip_varyings_in(n: u8) -> String {
    let mut s = String::new();
    for k in 0..n.min(2) {
        let _ = writeln!(s, "in vec4 d3d_cd{k};");
    }
    s
}

// Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue /
// shader_glsl_generate_ffp_vertex_shader (gl_ClipDistance[i] = dot(pos, clip_planes[i])).
/// Vertex-stage clip distance writes (`d3d_cd<k>`) from `pos` against `u_clip_planes[0..6]`.
/// Disabled planes write `1.0` (never clipped).
pub fn clip_distances(mask: u8, pos: &str) -> String {
    let mut s = String::new();
    for k in 0..clip_vec4s(mask) {
        let mut parts = Vec::with_capacity(4);
        for c in 0..4u8 {
            let n = k.saturating_mul(4).saturating_add(c);
            if n < 6 && mask & (1 << n) != 0 {
                parts.push(format!("dot(u_clip_planes[{n}], {pos})"));
            } else {
                parts.push("1.0".to_string());
            }
        }
        let _ = writeln!(s, "    d3d_cd{k} = vec4({});", parts.join(", "));
    }
    s
}

/// Fragment-stage user clip test: discard any fragment with a negative interpolated distance
/// (GLSL ES 3.00 / WebGL2 portable alternative to `gl_ClipDistance`).
pub fn clip_discard(n: u8) -> String {
    let mut s = String::new();
    for k in 0..n.min(2) {
        let _ = writeln!(s, "    if (any(lessThan(d3d_cd{k}, vec4(0.0)))) discard;");
    }
    s
}

/// What the draw's state adds to a vertex shader's translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VsKey {
    /// Input registers fed from D3DCOLOR elements (bytes B, G, R, A): swizzled to RGBA.
    pub color_inputs: u16,
    /// Table fog's coordinate from a shader before 3.0 (`fog_coord`): 0 none (`d3d_fog` is
    /// the vertex fog factor), 1 oPos.z (orthogonal projection), 2 oPos.w.
    pub fog_src: u8,
    /// User clip planes enabled (bit per plane 0..6, `D3DRS_CLIPPLANEENABLE`).
    pub clip: u8,
    /// GL backend: draw primitive is `D3DPT_POINTLIST` (gate point-size calculation and
    /// `u_pointsize` uniform so triangle draws pay no point-size overhead).
    pub draws_points: bool,
}

/// Table fog's coordinate source for a projection matrix (row-major _11.._44): 1, the clip z,
/// when it's orthogonal (_14, _24, _34 0 and _44 1), else 2, the clip w. d3d9 visual.c test_fog
/// expects w (or 1 / rhw) under a perspective projection and z (the "NVidia" values, vertex
/// output z) under an orthogonal one, for fixed-function, shader and XYZRHW draws alike.
// provenance: wine-informed dlls/wined3d/stateblock.c (ortho_fog, line 4023), dlls/wined3d/shader.c find_vs_compile_args (VS_FOG_Z, VS_FOG_W)
pub fn fog_coord(proj: &[f32; 16]) -> u8 {
    if proj[3] == 0.0 && proj[7] == 0.0 && proj[11] == 0.0 && proj[15] == 1.0 {
        1
    } else {
        2
    }
}

/// What the draw's state adds to a pixel shader's translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PsKey {
    /// Per sampler: 0 2D, 1 cube, 2 volume (shader model 1 takes it from the bound texture).
    pub tex_types: [u8; 16],
    /// Shader model 1: samplers whose stage has D3DTTFF_PROJECTED.
    pub projected: u16,
    /// Per sampler: how the shader completes its texture's channels (format::Fixup::code; 0
    /// none): one- and two-channel float formats, and L8/A8/A8L8 stored as R8/RG8.
    pub fixups: [u8; 16],
    pub common: FragCommon,
    /// Shader model 3 (WebGPU, wgsl.rs): the semantics the vertex shader passes in the extra
    /// interpolators (`wgsl::sm3_links`), for a ps_3_0 to find its inputs by.
    pub links: [u16; 3],
    /// User clip planes: the clip distance interpolators the vertex stage passes
    /// (`clip_vec4s`), whose negative components the pixel stage discards.
    pub clip: u8,
    /// Shader model 2+: samplers whose bound texture is 2D / a volume. A sampler declared as
    /// the other of the two samples the bound texture's type (wined3d find_ps_compile_args:
    /// Star Wars: The Old Republic samples a 2D texture through a volume sampler).
    pub bound_2d: u16,
    pub bound_3d: u16,
    /// D3DRS_POINTSPRITEENABLE on a point-list draw: texture coordinate inputs read
    /// `vec4(gl_PointCoord.x, 1.0 - gl_PointCoord.y, 0.0, 0.0)`.
    pub point_sprite: bool,
}

/// GLSL expression for a D3D9 point sprite coordinate (Y flipped to match `d3d_fixup`,
/// z = 0, w = 0 per Wine's `glsl_shader.c` `shader_glsl_generate_pshader`).
const POINT_COORD_GLSL: &str = "vec4(gl_PointCoord.x, 1.0 - gl_PointCoord.y, 0.0, 0.0)";

/// A shader model 2+ sampler's type (0 2D, 1 cube, 2 volume) from its dcl's D3DSAMPLER_TEXTURE_TYPE,
/// or the bound texture's where a 2D and volume texture and sampler are mismatched.
// provenance: wine-informed dlls/wined3d/shader.c find_ps_compile_args (the mismatched-sampler rule)
pub fn dcl_sampler_type(texture_type: u32, n: u32, key: &PsKey) -> u8 {
    let bit = 1u16 << (n & 15);
    match texture_type {
        3 => 1,
        4 if key.bound_2d & bit != 0 => 0,
        4 => 2,
        _ if key.bound_3d & bit != 0 => 2,
        _ => 0,
    }
}

pub struct Translated {
    pub glsl: String,
    /// Vertex shaders: the dcl'd inputs (register, D3DDECLUSAGE, usage index); the attribute
    /// of input register N is named `vs_in<N>`, bound at location N.
    pub inputs: Vec<(u8, u8, u8)>,
    /// The constant array's size (`vc` or `pc`): uniforms up to it are uploaded.
    pub consts: usize,
    /// Samplers used (bit per sampler `s<N>`).
    pub samplers: u16,
    /// Inline `def cN` constants (register, raw IEEE-754 bits), overlaid on the uniform array
    /// when relative addressing (`c[a0 + N]` / `c[aL + N]`) reads it.
    pub defs: Vec<(u16, [u32; 4])>,
}

fn mask_str(mask: u8) -> String {
    if mask == 0xf || mask == 0 {
        return String::new();
    }
    let mut s = String::from(".");
    for (i, c) in "xyzw".chars().enumerate() {
        if mask & (1 << i) != 0 {
            s.push(c);
        }
    }
    s
}

fn swz_str(sw: [u8; 4]) -> String {
    if sw == [0, 1, 2, 3] {
        return String::new();
    }
    let c = ['x', 'y', 'z', 'w'];
    let mut s = String::from(".");
    for k in sw {
        s.push(c[k as usize]);
    }
    s
}

struct Gen<'a> {
    sh: &'a Shader,
    stage: Stage,
    ver: u16,
    vs_key: VsKey,
    ps_key: PsKey,
    out: String,
    /// Constants with def values (by register), used instead of the uniform when addressed
    /// directly.
    defs: Vec<(u16, [u32; 4])>,
    defis: Vec<(u16, [u32; 4])>,
    defbs: Vec<(u16, u32)>,
    rel_consts: bool,
    max_const: usize,
    samplers: u16,
    /// texm3x2/texm3x3: the rows' dot products so far (pad instructions).
    texm_row: usize,
    texm_regs: [u16; 3],
    /// Monotonic counter for unique loop/rep/aL-save variable names.
    counter: usize,
    /// Stack of open `loop` variable ids for save/restore of `aL` across nested loops.
    loop_ids: Vec<usize>,
    warnings: Vec<String>,
    indent: usize,
}

impl Gen<'_> {
    fn int_const(&self, n: u16) -> String {
        if self.defis.iter().any(|d| d.0 == n) {
            format!("vi_d{n}")
        } else {
            format!("{}[{n}]", self.int_bool().0)
        }
    }
    fn ps1(&self) -> bool {
        self.stage == Stage::Pixel && self.ver < 0x0200
    }

    fn const_name(&mut self, r: &shader::Reg) -> String {
        let arr = if self.stage == Stage::Vertex {
            "vc"
        } else {
            "pc"
        };
        match r.rel {
            Some(rel) => {
                self.rel_consts = true;
                let addr = if rel.ty == reg::LOOP {
                    "aL".to_string()
                } else {
                    format!("a0.{}", ['x', 'y', 'z', 'w'][rel.comp as usize])
                };
                let n = self.const_count_max();
                format!("{arr}[clamp({addr} + {}, 0, {})]", r.num, n - 1)
            }
            None => {
                if self.defs.iter().any(|d| d.0 == r.num) {
                    format!("{arr}_d{}", r.num)
                } else {
                    self.max_const = self.max_const.max(r.num as usize + 1);
                    format!("{arr}[{}]", r.num)
                }
            }
        }
    }

    /// Constant registers the stage has (the caps the device reports).
    fn const_count_max(&self) -> usize {
        match (self.stage, self.ver) {
            (Stage::Vertex, _) => 256,
            (Stage::Pixel, v) if v < 0x0200 => 8,
            (Stage::Pixel, v) if v < 0x0300 => 32,
            _ => 224,
        }
    }

    /// A register read as a vec4.
    fn reg_name(&mut self, r: &shader::Reg) -> String {
        let n = r.num;
        match r.ty {
            reg::TEMP => format!("r{n}"),
            reg::INPUT => format!("v{n}"),
            reg::CONST | reg::CONST2 | reg::CONST3 | reg::CONST4 => {
                let base = match r.ty {
                    reg::CONST2 => 2048,
                    reg::CONST3 => 4096,
                    reg::CONST4 => 6144,
                    _ => 0,
                };
                let r = shader::Reg {
                    num: r.num + base,
                    ..*r
                };
                self.const_name(&r)
            }
            reg::ADDR if self.stage == Stage::Vertex => "vec4(a0)".to_string(),
            reg::TEXTURE => {
                if self.ps1() {
                    format!("t{n}")
                } else if self.ps_key.point_sprite {
                    POINT_COORD_GLSL.to_string()
                } else {
                    format!("d3d_t{n}")
                }
            }
            reg::CONSTINT => {
                if self.defis.iter().any(|d| d.0 == n) {
                    format!("vec4(vi_d{n})")
                } else {
                    format!("vec4({}[{n}])", self.int_bool().0)
                }
            }
            reg::CONSTBOOL => format!("vec4(float({}[{n}]))", self.int_bool().1),
            reg::LOOP => "vec4(float(aL))".to_string(),
            reg::MISCTYPE => {
                if n == 0 {
                    "vec4(floor(gl_FragCoord.xy), 0.0, 0.0)".to_string()
                } else {
                    "vec4(gl_FrontFacing ? 1.0 : -1.0)".to_string()
                }
            }
            reg::PREDICATE => "vec4(p0)".to_string(),
            reg::COLOROUT => format!("oC{n}"),
            reg::ATTROUT => format!("oD{n}"),
            reg::TEXCRDOUT => format!("oT{n}"),
            reg::RASTOUT => ["oPos", "oFog", "oPts"][n.min(2) as usize].to_string(),
            _ => {
                self.warnings.push(format!("register type {} read", r.ty));
                "vec4(0.0)".to_string()
            }
        }
    }

    /// A source operand as a vec4 expression (swizzle, then modifier).
    fn src(&mut self, s: &Src) -> String {
        let base = self.reg_name(&s.reg);
        let v = format!("{base}{}", swz_str(s.swizzle));
        match s.modifier {
            srcmod::NONE | srcmod::DZ | srcmod::DW => v,
            srcmod::NEG => format!("(-{v})"),
            srcmod::BIAS => format!("({v} - 0.5)"),
            srcmod::BIASNEG => format!("(-({v} - 0.5))"),
            srcmod::SIGN => format!("({v} * 2.0 - 1.0)"),
            srcmod::SIGNNEG => format!("(-({v} * 2.0 - 1.0))"),
            srcmod::COMP => format!("(1.0 - {v})"),
            srcmod::X2 => format!("({v} * 2.0)"),
            srcmod::X2NEG => format!("(-({v} * 2.0))"),
            srcmod::ABS => format!("abs({v})"),
            srcmod::ABSNEG => format!("(-abs({v}))"),
            srcmod::NOT => format!("(1.0 - {v})"),
            m => {
                self.warnings.push(format!("source modifier {m}"));
                v
            }
        }
    }

    /// Source `k` of `i` with its register number offset by `add` (matrix rows).
    fn src_row(&mut self, i: &Ins, k: usize, add: u16) -> String {
        let mut s = i.src[k];
        s.reg.num += add;
        self.src(&s)
    }

    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// The variable a destination writes.
    fn dst_name(&mut self, d: &Dst) -> Option<String> {
        let n = d.reg.num;
        Some(match d.reg.ty {
            reg::TEMP => format!("r{n}"),
            reg::ADDR if self.stage == Stage::Vertex => "a0".to_string(),
            reg::TEXTURE if self.stage == Stage::Pixel => format!("t{n}"),
            reg::RASTOUT => ["oPos", "oFog", "oPts"][n.min(2) as usize].to_string(),
            reg::ATTROUT => format!("oD{n}"),
            reg::TEXCRDOUT => format!("oT{n}"),
            reg::COLOROUT => format!("oC{n}"),
            reg::DEPTHOUT => "oDepth".to_string(),
            reg::PREDICATE => "p0".to_string(),
            t => {
                self.warnings.push(format!("register type {t} written"));
                return None;
            }
        })
    }

    /// `dst.mask = modifiers(e).mask;` as a statement.
    fn assign(&mut self, d: &Dst, e: &str) -> Option<String> {
        let name = self.dst_name(d)?;
        let mut e = e.to_string();
        if d.shift != 0 {
            let k = match d.shift {
                1 => "2.0",
                2 => "4.0",
                3 => "8.0",
                -1 => "0.5",
                -2 => "0.25",
                -3 => "0.125",
                _ => "1.0",
            };
            e = format!("({e}) * {k}");
        }
        if d.sat {
            e = format!("clamp({e}, 0.0, 1.0)");
        }
        let m = mask_str(d.mask);
        if name == "a0" {
            // vs_1_1's mov to a0 floors; mova (2.0) rounds.
            return Some(format!("a0{m} = ivec4(floor({e})){m};"));
        }
        if name == "p0" {
            return Some(format!("p0{m} = bvec4({e}){m};"));
        }
        if name == "oDepth" {
            return Some(format!("oDepth = ({e}).x;"));
        }
        Some(format!("{name}{m} = ({e}){m};"))
    }

    /// Sample sampler `n` at `coord` (a vec4 expression), per the texture type, projection
    /// and fixups.
    fn sample(&mut self, n: u16, coord: &str, project: bool, bias: Option<String>) -> String {
        self.samplers |= 1 << n;
        let ty = self.ps_key.tex_types[n as usize & 15];
        let s = format!("s{n}");
        let e = match (ty, project, bias) {
            (0, true, _) => format!(
                "texture({s}, (({coord}).w != 0.0 ? ({coord}).xy / ({coord}).w : vec2(0.0)))"
            ),
            (0, false, Some(b)) => format!("texture({s}, ({coord}).xy, {b})"),
            (0, false, None) => format!("texture({s}, ({coord}).xy)"),
            (1, _, Some(b)) => format!("texture({s}, ({coord}).xyz, {b})"),
            (1, _, None) => format!("texture({s}, ({coord}).xyz)"),
            (_, true, _) => format!(
                "texture({s}, (({coord}).w != 0.0 ? ({coord}).xyz / ({coord}).w : vec3(0.0)))"
            ),
            (_, false, Some(b)) => format!("texture({s}, ({coord}).xyz, {b})"),
            (_, false, None) => format!("texture({s}, ({coord}).xyz)"),
        };
        super::format::fixup_glsl(self.ps_key.fixups[n as usize & 15], &e)
    }

    /// The vec4 expression of an arithmetic instruction (None: not arithmetic).
    fn arith(&mut self, i: &Ins) -> Option<String> {
        let ns = i.src.len();
        let mut a = Vec::with_capacity(ns);
        for k in 0..ns {
            a.push(self.src(&i.src[k]));
        }
        let s = |k: usize| a[k].clone();
        Some(match i.op {
            op::MOV | op::MOVA => {
                if i.op == op::MOVA {
                    let d = i.dst.unwrap();
                    let m = mask_str(d.mask);
                    return Some(format!("@a0{m} = ivec4(round({})){m};", s(0)));
                }
                s(0)
            }
            op::ADD => format!("{} + {}", s(0), s(1)),
            op::SUB => format!("{} - {}", s(0), s(1)),
            op::MUL => format!("{} * {}", s(0), s(1)),
            op::MAD => format!("{} * {} + {}", s(0), s(1), s(2)),
            op::RCP => format!("vec4(d3d_rcp(({}).w))", s(0)),
            op::RSQ => format!("vec4(d3d_rsq(({}).w))", s(0)),
            op::DP3 => format!("vec4(dot(({}).xyz, ({}).xyz))", s(0), s(1)),
            op::DP4 => format!("vec4(dot({}, {}))", s(0), s(1)),
            op::MIN => format!("min({}, {})", s(0), s(1)),
            op::MAX => format!("max({}, {})", s(0), s(1)),
            op::SLT => format!("vec4(lessThan({}, {}))", s(0), s(1)),
            op::SGE => format!("vec4(greaterThanEqual({}, {}))", s(0), s(1)),
            op::EXP => format!("vec4(exp2(({}).w))", s(0)),
            op::EXPP if self.ver < 0x0200 => {
                let x = format!("({}).w", s(0));
                format!("vec4(exp2(floor({x})), fract({x}), exp2({x}), 1.0)")
            }
            op::EXPP => format!("vec4(exp2(({}).w))", s(0)),
            op::LOG | op::LOGP => format!("vec4(d3d_log(({}).w))", s(0)),
            op::LIT => format!("d3d_lit({})", s(0)),
            op::DST => format!("vec4(1.0, ({0}).y * ({1}).y, ({0}).z, ({1}).w)", s(0), s(1)),
            op::LRP => format!("mix({}, {}, {})", s(2), s(1), s(0)),
            op::FRC => format!("fract({})", s(0)),
            op::M4X4 | op::M4X3 | op::M3X4 | op::M3X3 | op::M3X2 => {
                let (rows, dp3) = match i.op {
                    op::M4X4 => (4, false),
                    op::M4X3 => (3, false),
                    op::M3X4 => (4, true),
                    op::M3X3 => (3, true),
                    _ => (2, true),
                };
                let mut parts = Vec::new();
                for r in 0..4 {
                    if r < rows {
                        let m = self.src_row(i, 1, r as u16);
                        parts.push(if dp3 {
                            format!("dot(({}).xyz, ({m}).xyz)", s(0))
                        } else {
                            format!("dot({}, {m})", s(0))
                        });
                    } else {
                        parts.push("0.0".to_string());
                    }
                }
                format!("vec4({})", parts.join(", "))
            }
            op::POW => format!("vec4(pow(abs(({}).w), ({}).w))", s(0), s(1)),
            op::CRS => format!("vec4(cross(({}).xyz, ({}).xyz), 0.0)", s(0), s(1)),
            op::SGN => format!("sign({})", s(0)),
            op::ABS => format!("abs({})", s(0)),
            op::NRM => format!("({0}) * d3d_rsq(dot(({0}).xyz, ({0}).xyz))", s(0)),
            op::SINCOS => {
                let x = format!("({}).w", s(0));
                format!("vec4(cos({x}), sin({x}), 0.0, 0.0)")
            }
            op::DP2ADD => format!("vec4(dot(({}).xy, ({}).xy) + ({}).x)", s(0), s(1), s(2)),
            op::CMP => format!("mix({}, {}, step(0.0, {}))", s(2), s(1), s(0)),
            op::CND if self.ver < 0x0104 => {
                format!("(({}).w > 0.5 ? {} : {})", s(0), s(1), s(2))
            }
            op::CND => format!(
                "mix({}, {}, vec4(greaterThan({}, vec4(0.5))))",
                s(2),
                s(1),
                s(0)
            ),
            op::DSX => format!("dFdx({})", s(0)),
            // d3d_fixup flips y, so GL's window y runs down the target as Direct3D's does: dFdy
            // is dsy as it is (visual.c test_dsy: red increasing downwards reads back as red).
            op::DSY => format!("dFdy({})", s(0)),
            op::SETP => {
                let c = cmp_op(i.control);
                let d = i.dst.unwrap();
                let m = mask_str(d.mask);
                let f = match c {
                    ">" => "greaterThan",
                    "==" => "equal",
                    ">=" => "greaterThanEqual",
                    "<" => "lessThan",
                    "!=" => "notEqual",
                    _ => "lessThanEqual",
                };
                return Some(format!("@p0{m} = {f}({}, {}){m};", s(0), s(1)));
            }
            _ => return None,
        })
    }

    /// Pixel shader texture instructions: statements (None: not one).
    fn tex(&mut self, i: &Ins) -> Option<Vec<String>> {
        let d = i.dst?;
        let dn = d.reg.num;
        let ps = self.ps_key.point_sprite;
        let tc = |n: u16| {
            if ps {
                POINT_COORD_GLSL.to_string()
            } else {
                format!("d3d_t{n}")
            }
        };
        let mut out = Vec::new();
        match i.op {
            op::TEX if self.ver < 0x0104 => {
                let proj = self.ps_key.projected & (1 << dn) != 0;
                let e = self.sample(dn, &tc(dn), proj, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEX if self.ver < 0x0200 => {
                // ps_1_4 texld rN, tM|rM (dz/dw: projective).
                let s = i.src[0];
                let coord = if s.reg.ty == reg::TEXTURE {
                    tc(s.reg.num)
                } else {
                    self.reg_name(&s.reg)
                };
                let proj = s.modifier == srcmod::DZ || s.modifier == srcmod::DW;
                let coord = if s.modifier == srcmod::DZ {
                    format!("({coord}).xyzz")
                } else {
                    coord
                };
                let proj = proj || self.ps_key.projected & (1 << dn) != 0;
                let e = self.sample(dn, &coord, proj, None);
                out.push(self.assign(&d, &e)?);
            }
            op::TEX => {
                // texld / texldp (control 1) / texldb (control 2).
                let coord = self.src(&i.src[0]);
                let sn = i.src[1].reg.num;
                let e = match i.control {
                    1 => self.sample(sn, &coord, true, None),
                    2 => {
                        let b = format!("({coord}).w");
                        self.sample(sn, &coord, false, Some(b))
                    }
                    _ => self.sample(sn, &coord, false, None),
                };
                let e = format!("{e}{}", swz_str(i.src[1].swizzle));
                out.push(self.assign(&d, &e)?);
            }
            op::TEXLDL => {
                let coord = self.src(&i.src[0]);
                let sn = i.src[1].reg.num;
                self.samplers |= 1 << sn;
                let ty = self.ps_key.tex_types[sn as usize & 15];
                let c = if ty == 0 { "xy" } else { "xyz" };
                let e = format!("textureLod(s{sn}, ({coord}).{c}, ({coord}).w)");
                // The texture's channel fixup, as for texld (pixel shaders: a vertex shader's
                // key has none, and Direct3D 9 hardware fetches only float formats there).
                let e = super::format::fixup_glsl(self.ps_key.fixups[sn as usize & 15], &e);
                out.push(self.assign(&d, &e)?);
            }
            op::TEXCOORD if self.ver < 0x0104 => {
                out.push(format!(
                    "t{dn} = vec4(clamp({}.xyz, 0.0, 1.0), 1.0);",
                    tc(dn)
                ));
            }
            op::TEXCOORD => {
                let s = i.src[0];
                let mut e = tc(s.reg.num);
                if s.modifier == srcmod::DZ {
                    e = format!("vec4(({e}).xy / ({e}).z, 1.0, 1.0)");
                } else if s.modifier == srcmod::DW {
                    e = format!("vec4(({e}).xy / ({e}).w, 1.0, 1.0)");
                }
                out.push(self.assign(&d, &e)?);
            }
            op::TEXKILL => {
                let v = if d.reg.ty == reg::TEXTURE && self.ver < 0x0200 {
                    tc(dn)
                } else {
                    self.reg_name(&d.reg)
                };
                let c = if self.ver < 0x0200 {
                    "xyz".to_string()
                } else {
                    mask_str(d.mask).trim_start_matches('.').to_string()
                };
                let c = if c.is_empty() { "xyzw".into() } else { c };
                out.push(if c.len() == 1 {
                    format!("if (({v}).{c} < 0.0) discard;")
                } else {
                    format!(
                        "if (any(lessThan(({v}).{c}, vec{}(0.0)))) discard;",
                        c.len()
                    )
                });
            }
            op::TEXBEM | op::TEXBEML => {
                // Wine: dlls/wined3d/glsl_shader.c shader_glsl_texbem:
                // With projected textures, divide only the static texture coordinate by .w,
                // not the bump displacement.
                let s = self.src(&i.src[0]);
                let proj = self.ps_key.projected & (1 << (dn & 15)) != 0;
                let t = tc(dn);
                let base = if proj {
                    format!("(({t}).w != 0.0 ? ({t}).xyz / ({t}).w : vec3(0.0))")
                } else {
                    format!("({t}).xyz")
                };
                let coord = format!(
                    "vec4({base} + vec3(mat2(u_bumpenv[{dn}].xy, u_bumpenv[{dn}].zw) * ({s}).xy, 0.0), 1.0)"
                );
                let e = self.sample(dn, &coord, false, None);
                out.push(format!("t{dn} = {e};"));
                if i.op == op::TEXBEML {
                    out.push(format!(
                        "t{dn}.rgb *= clamp(({s}).z * u_bumplum[{dn}].x + u_bumplum[{dn}].y, 0.0, 1.0);"
                    ));
                }
            }
            op::TEXREG2AR | op::TEXREG2GB | op::TEXREG2RGB => {
                let s = self.src(&i.src[0]);
                let c = match i.op {
                    op::TEXREG2AR => format!("vec4(({s}).wx, 0.0, 1.0)"),
                    op::TEXREG2GB => format!("vec4(({s}).yz, 0.0, 1.0)"),
                    _ => format!("vec4(({s}).xyz, 1.0)"),
                };
                let e = self.sample(dn, &c, false, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEXM3X2PAD | op::TEXM3X3PAD => {
                let s = self.src(&i.src[0]);
                let row = self.texm_row.min(2);
                let c = ['x', 'y', 'z'][row];
                out.push(format!("texm.{c} = dot({}.xyz, ({s}).xyz);", tc(dn)));
                self.texm_regs[row] = dn;
                self.texm_row += 1;
            }
            // provenance-begin: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_texm3x2depth (6608-6623), shader_glsl_texkill (6897-6924) (borderline: see plans/PROVENANCE_INVENTORY.md)
            op::TEXM3X2TEX | op::TEXM3X2DEPTH => {
                let s = self.src(&i.src[0]);
                out.push(format!("texm.y = dot({}.xyz, ({s}).xyz);", tc(dn)));
                self.texm_row = 0;
                if i.op == op::TEXM3X2DEPTH {
                    out.push(
                        "gl_FragDepth = texm.y == 0.0 ? 1.0 : clamp(texm.x / texm.y, 0.0, 1.0);"
                            .into(),
                    );
                } else {
                    let e = self.sample(dn, "vec4(texm.xy, 0.0, 1.0)", false, None);
                    out.push(format!("t{dn} = {e};"));
                }
            }
            op::TEXM3X3TEX | op::TEXM3X3 | op::TEXM3X3SPEC | op::TEXM3X3VSPEC => {
                let s = self.src(&i.src[0]);
                out.push(format!("texm.z = dot({}.xyz, ({s}).xyz);", tc(dn)));
                let rows = self.texm_regs;
                self.texm_row = 0;
                match i.op {
                    op::TEXM3X3 => out.push(format!("t{dn} = vec4(texm, 1.0);")),
                    op::TEXM3X3TEX => {
                        let e = self.sample(dn, "vec4(texm, 1.0)", false, None);
                        out.push(format!("t{dn} = {e};"));
                    }
                    _ => {
                        let eye = if i.op == op::TEXM3X3SPEC {
                            format!("({}).xyz", self.src(&i.src[1]))
                        } else {
                            format!("vec3({}.w, {}.w, {}.w)", tc(rows[0]), tc(rows[1]), tc(dn))
                        };
                        out.push(format!(
                            "{{ vec3 e = {eye}; texm = 2.0 * texm * dot(texm, e) / dot(texm, texm) - e; }}"
                        ));
                        let e = self.sample(dn, "vec4(texm, 1.0)", false, None);
                        out.push(format!("t{dn} = {e};"));
                    }
                }
            }
            op::TEXDP3TEX => {
                let s = self.src(&i.src[0]);
                let c = format!("vec4(dot({}.xyz, ({s}).xyz), 0.0, 0.0, 1.0)", tc(dn));
                let e = self.sample(dn, &c, false, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEXDP3 => {
                let s = self.src(&i.src[0]);
                out.push(format!("t{dn} = vec4(dot({}.xyz, ({s}).xyz));", tc(dn)));
            }
            op::TEXDEPTH => {
                out.push(format!(
                    "gl_FragDepth = r{dn}.y == 0.0 ? 1.0 : clamp(r{dn}.x / r{dn}.y, 0.0, 1.0);"
                ));
            }
            // provenance-end
            _ => return None,
        }
        Some(out)
    }

    /// The integer and boolean constant arrays' uniform names: the stage's own, since GL links
    /// a uniform both stages declare as one (issue 1055; Wine: dlls/wined3d/glsl_shader.c
    /// names them per stage, vs_i/ps_i and vs_b/ps_b).
    fn int_bool(&self) -> (&'static str, &'static str) {
        if self.stage == Stage::Pixel {
            ("pi", "pb")
        } else {
            ("vi", "vb")
        }
    }

    /// Flow control (shader model 2 and 3): statements, and the indent change.
    fn flow(&mut self, i: &Ins) -> Option<(String, i32, i32)> {
        let src = |g: &mut Self, k: usize| g.src(&i.src[k]);
        Some(match i.op {
            op::IF => {
                let n = i.src[0].reg.num;
                (format!("if ({}[{n}]) {{", self.int_bool().1), 0, 1)
            }
            op::IFC => {
                let (a, b) = (src(self, 0), src(self, 1));
                (
                    format!("if (({a}).x {} ({b}).x) {{", cmp_op(i.control)),
                    0,
                    1,
                )
            }
            op::ELSE => ("} else {".into(), -1, 1),
            op::ENDIF | op::ENDREP => ("}".into(), -1, 0),
            op::ENDLOOP => {
                // Restore enclosing loop's aL (Wine: dlls/d3d9/tests/visual.c nested_loop_test).
                let id = self.loop_ids.pop().unwrap_or(0);
                (format!("}} aL = aL_prev{id}; }}"), -1, 0)
            }
            op::REP => {
                let c = self.int_const(i.src[0].reg.num);
                self.counter = self.counter.saturating_add(1);
                let k = self.counter;
                (
                    format!("for (int rep{k} = 0; rep{k} < {c}.x; rep{k}++) {{"),
                    0,
                    1,
                )
            }
            op::LOOP => {
                let c = self.int_const(i.src[1].reg.num);
                self.counter = self.counter.saturating_add(1);
                let k = self.counter;
                self.loop_ids.push(k);
                (
                    format!(
                        "{{ int aL_prev{k} = aL; aL = {c}.y; for (int lp{k} = 0; lp{k} < {c}.x; lp{k}++, aL += {c}.z) {{"
                    ),
                    0,
                    1,
                )
            }
            op::BREAK => ("break;".into(), 0, 0),
            op::BREAKC => {
                let (a, b) = (src(self, 0), src(self, 1));
                (
                    format!("if (({a}).x {} ({b}).x) break;", cmp_op(i.control)),
                    0,
                    0,
                )
            }
            op::BREAKP => {
                let p = &i.src[0];
                let c = ['x', 'y', 'z', 'w'][p.swizzle[0] as usize];
                let not = if p.modifier == srcmod::NOT { "!" } else { "" };
                (format!("if ({not}p0.{c}) break;"), 0, 0)
            }
            _ => return None,
        })
    }

    fn run(&mut self) {
        let body_start = self.out.len();
        let ins = &self.sh.ins;
        let mut k = 0;
        while k < ins.len() {
            let i = &ins[k];
            match i.op {
                op::NOP | op::DCL | op::DEF | op::DEFI | op::DEFB | op::PHASE => {
                    k += 1;
                    continue;
                }
                op::CALL | op::CALLNZ | op::LABEL | op::RET => {
                    self.warnings.push(format!("subroutines (opcode {})", i.op));
                    k += 1;
                    continue;
                }
                _ => {}
            }
            if let Some((s, pre, post)) = self.flow(i) {
                self.indent = (self.indent as i32 + pre).max(1) as usize;
                self.line(&s);
                self.indent = (self.indent as i32 + post).max(1) as usize;
                k += 1;
                continue;
            }
            if self.stage == Stage::Pixel
                && let Some(lines) = self.tex(i)
            {
                for l in lines {
                    self.line(&l);
                }
                k += 1;
                continue;
            }
            if i.predicate.is_some() {
                self.warnings.push("predicated instruction".into());
            }
            // A co-issued pair reads its sources before either writes.
            let pair = ins.get(k + 1).filter(|n| n.coissue).cloned();
            match (self.arith(i), i.dst) {
                (Some(e), Some(d)) => {
                    if let Some(e2) = pair.as_ref().and_then(|n| self.arith(n)) {
                        let d2 = pair.as_ref().unwrap().dst.unwrap();
                        self.line(&format!("{{ vec4 ci0 = {e}; vec4 ci1 = {e2};"));
                        if let Some(s) = self.assign(&d, "ci0") {
                            self.line(&s);
                        }
                        if let Some(s) = self.assign(&d2, "ci1") {
                            self.line(&s);
                        }
                        self.line("}");
                        k += 2;
                        continue;
                    }
                    if let Some(raw) = e.strip_prefix('@') {
                        self.line(raw);
                    } else if let Some(s) = self.assign(&d, &e) {
                        self.line(&s);
                    }
                }
                _ => self
                    .warnings
                    .push(format!("opcode {} not translated", i.op)),
            }
            k += 1;
        }
        let _ = body_start;
    }
}

fn cmp_op(c: u8) -> &'static str {
    match c {
        1 => ">",
        2 => "==",
        3 => ">=",
        4 => "<",
        5 => "!=",
        _ => "<=",
    }
}

fn bits4(v: [u32; 4]) -> String {
    format!(
        "uintBitsToFloat(uvec4({:#x}u, {:#x}u, {:#x}u, {:#x}u))",
        v[0], v[1], v[2], v[3]
    )
}

fn new_gen(sh: &Shader, vs_key: VsKey, ps_key: PsKey) -> Gen<'_> {
    let mut g = Gen {
        sh,
        stage: sh.version.stage,
        ver: sh.version.num(),
        vs_key,
        ps_key,
        out: String::new(),
        defs: Vec::new(),
        defis: Vec::new(),
        defbs: Vec::new(),
        rel_consts: false,
        max_const: 0,
        samplers: 0,
        texm_row: 0,
        texm_regs: [0; 3],
        counter: 0,
        loop_ids: Vec::new(),
        warnings: Vec::new(),
        indent: 1,
    };
    for i in &sh.ins {
        let Some(d) = i.dst else { continue };
        match i.op {
            op::DEF => {
                // Direct3D 9 ps_1_1..ps_1_4 clamp inline `def` constants once at shader build
                // time; uniform constants are clamped once on upload (Wine:
                // dlls/wined3d/glsl_shader.c shader_glsl_load_constantsF,
                // dlls/d3d9/tests/visual.c constant_clamp_ps_test).
                let vals = if g.ps1() {
                    i.values
                        .map(|b| f32::from_bits(b).max(-1.0).min(1.0).to_bits())
                } else {
                    i.values
                };
                g.defs.push((d.reg.num, vals));
            }
            op::DEFI => g.defis.push((d.reg.num, i.values)),
            op::DEFB => g.defbs.push((d.reg.num, i.values[0])),
            _ => {}
        }
    }
    if ps_key.tex_types == [0; 16] {
        // Shader model 2+: sampler types from the dcls.
        for i in &sh.ins {
            if let (op::DCL, Some(d), Some(dc)) = (i.op, i.dst, i.decl)
                && d.reg.ty == reg::SAMPLER
            {
                g.ps_key.tex_types[d.reg.num as usize & 15] =
                    dcl_sampler_type(dc.texture_type as u32, d.reg.num as u32, &ps_key);
            }
        }
    }
    g
}

/// Declarations every translated stage shares: registers as globals (so subroutines could
/// use them), constants, defs.
fn globals(g: &Gen, arr: &str, consts: usize) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "uniform vec4 {arr}[{consts}];");
    let (vi, vb) = g.int_bool();
    let _ = writeln!(s, "uniform ivec4 {vi}[16];\nuniform bool {vb}[16];");
    for (n, _) in &g.defs {
        let _ = writeln!(s, "vec4 {arr}_d{n};");
    }
    for (n, v) in &g.defis {
        let _ = writeln!(
            s,
            "const ivec4 vi_d{n} = ivec4({}, {}, {}, {});",
            v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32
        );
    }
    // vs_3_0 and ps_3_0 both have 32 temporaries, r0-r31 (Wine: dlls/wined3d keeps them in a
    // 32-bit reg_maps->temporary mask).
    let temps = 32;
    let used: std::collections::BTreeSet<u16> =
        g.sh.ins
            .iter()
            .flat_map(|i| {
                i.dst
                    .iter()
                    .map(|d| d.reg)
                    .chain(i.src.iter().map(|s| s.reg))
                    .collect::<Vec<_>>()
            })
            .filter(|r| r.ty == reg::TEMP)
            .map(|r| r.num.min(temps - 1))
            .collect();
    for n in used {
        let _ = writeln!(s, "vec4 r{n} = vec4(0.0);");
    }
    s.push_str(
        "ivec4 a0 = ivec4(0);\nint aL = 0;\nbvec4 p0 = bvec4(false);\nvec3 texm = vec3(0.0);\n",
    );
    s
}

fn def_inits(g: &Gen, arr: &str) -> String {
    let mut s = String::new();
    for (n, v) in &g.defs {
        let _ = writeln!(s, "    {arr}_d{n} = {};", bits4(*v));
    }
    s
}

/// Shader model 3 I/O: the varying a (usage, index) semantic travels in, between the stages
/// (the fixed set the fixed-function stages share; see VARYINGS_OUT).
fn sm3_varying(usage: u8, index: u8) -> Option<String> {
    match (usage, index) {
        (shader::usage::COLOR, 0 | 1) => Some(format!("d3d_c{index}")),
        (shader::usage::TEXCOORD, 0..=7) => Some(format!("d3d_t{index}")),
        (shader::usage::FOG, 0) => Some("vec4(d3d_fog)".to_string()),
        _ => None,
    }
}

/// The dcl'd registers of a type: (register, usage, usage index).
fn dcls(sh: &Shader, ty: u8) -> Vec<(u8, u8, u8)> {
    let mut v = Vec::new();
    for i in &sh.ins {
        if let (op::DCL, Some(d), Some(dc)) = (i.op, i.dst, i.decl)
            && d.reg.ty == ty
        {
            v.push((d.reg.num as u8, dc.usage, dc.index));
        }
    }
    v
}

/// Translate a vertex shader.
pub fn vertex(sh: &Shader, key: VsKey) -> Result<Translated, String> {
    let mut g = new_gen(sh, key, PsKey::default());
    // Body first: it finds which constants are used.
    g.run();
    let body = std::mem::take(&mut g.out);
    let consts = if g.rel_consts {
        256
    } else {
        g.max_const.max(1)
    };
    let mut inputs = Vec::new();
    for i in &sh.ins {
        if let (op::DCL, Some(d), Some(dc)) = (i.op, i.dst, i.decl)
            && d.reg.ty == reg::INPUT
        {
            inputs.push((d.reg.num as u8, dc.usage, dc.index));
        }
    }
    let mut s = String::from("#version 300 es\nprecision highp float;\nprecision highp int;\n");
    s.push_str(HELPERS);
    s.push_str(POSITION_FIXUP);
    if key.draws_points {
        s.push_str("uniform vec4 u_pointsize;\n");
    }
    if key.clip != 0 {
        s.push_str("uniform vec4 u_clip_planes[6];\n");
    }
    let links = super::wgsl::sm3_links(sh);
    s.push_str(VARYINGS_OUT);
    for (k, &c) in links.iter().enumerate() {
        if c != 0 {
            let _ = writeln!(s, "out vec4 d3d_g{k};");
        }
    }
    if key.clip != 0 {
        s.push_str(&clip_varyings_out(clip_vec4s(key.clip)));
    }
    for &(n, _, _) in &inputs {
        let _ = writeln!(s, "in vec4 vs_in{n};");
    }
    s.push_str(&globals(&g, "vc", consts));
    for &(n, _, _) in &inputs {
        let _ = writeln!(s, "vec4 v{n};");
    }
    if sh.version.major >= 3 {
        for n in 0..12 {
            let _ = writeln!(s, "vec4 oT{n} = vec4(0.0);");
        }
    } else {
        for n in 0..8 {
            let _ = writeln!(s, "vec4 oT{n} = vec4(0.0, 0.0, 0.0, 1.0);");
        }
    }
    s.push_str(
        "vec4 oPos = vec4(0.0, 0.0, 0.0, 1.0);\nvec4 oFog = vec4(0.0);\nvec4 oPts = vec4(1.0);\nvec4 oD0 = vec4(1.0);\nvec4 oD1 = vec4(0.0);\n",
    );
    s.push_str("void main() {\n");
    s.push_str(&def_inits(&g, "vc"));
    for &(n, _, _) in &inputs {
        let sw = if key.color_inputs & (1 << n) != 0 {
            ".zyxw"
        } else {
            ""
        };
        let _ = writeln!(s, "    v{n} = vs_in{n}{sw};");
    }
    s.push_str(&body);
    if sh.version.major >= 3 {
        // Outputs by their dcl semantics (o# registers are oT# here).
        s.push_str("    d3d_c0 = vec4(1.0);\n    d3d_c1 = vec4(0.0);\n");
        for n in 0..8 {
            let _ = writeln!(s, "    d3d_t{n} = vec4(0.0, 0.0, 0.0, 1.0);");
        }
        s.push_str("    d3d_fog = 0.0;\n");
        for (k, &c) in links.iter().enumerate() {
            if c != 0 {
                let _ = writeln!(s, "    d3d_g{k} = vec4(0.0);");
            }
        }
        let mut psize_reg: Option<u8> = None;
        for (r, u, i) in dcls(sh, reg::TEXCRDOUT) {
            match (u, i) {
                (shader::usage::POSITION, 0) => {
                    let _ = writeln!(s, "    oPos = oT{r};");
                }
                (shader::usage::FOG, 0) => {
                    let _ = writeln!(s, "    d3d_fog = oT{r}.x;");
                }
                (shader::usage::PSIZE, 0) => {
                    psize_reg = Some(r);
                }
                (shader::usage::PSIZE, _) => {}
                _ => {
                    // Wine: dlls/wined3d/glsl_shader.c shader_glsl_setup_sm3_rasterizer_input
                    let v = sm3_varying(u, i).or_else(|| {
                        links
                            .iter()
                            .position(|&c| c == super::wgsl::link_code(u, i))
                            .map(|k| format!("d3d_g{k}"))
                    });
                    match v {
                        Some(v) => {
                            let _ = writeln!(s, "    {v} = oT{r};");
                        }
                        None => g.warnings.push(format!(
                            "vs_3_0 output o{r}: usage {u} index {i} has no varying"
                        )),
                    }
                }
            }
        }
        if key.clip != 0 {
            s.push_str(&clip_distances(key.clip, "oPos"));
        }
        s.push_str("    gl_Position = d3d_fixup(oPos);\n");
        // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue (point size only for
        // D3DPT_POINTLIST).
        if key.draws_points {
            match psize_reg {
                Some(r) => {
                    let _ = writeln!(
                        s,
                        "    gl_PointSize = min(max(oT{r}.x, u_pointsize.y), u_pointsize.z);"
                    );
                }
                None => {
                    s.push_str(
                        "    gl_PointSize = min(max(u_pointsize.x, u_pointsize.y), u_pointsize.z);\n",
                    );
                }
            }
            s.push_str("    if (gl_PointSize <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);\n");
        }
        s.push_str("}\n");
    } else {
        if key.clip != 0 {
            s.push_str(&clip_distances(key.clip, "oPos"));
        }
        s.push_str("    gl_Position = d3d_fixup(oPos);\n");
        s.push_str("    d3d_c0 = clamp(oD0, 0.0, 1.0);\n    d3d_c1 = clamp(oD1, 0.0, 1.0);\n");
        for n in 0..8 {
            let _ = writeln!(s, "    d3d_t{n} = oT{n};");
        }
        // provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue (8149-8156)
        // A shader before 3.0 that doesn't write oFog gives the specular alpha as the vertex
        // fog factor (0 if it writes no oD1 either, as oD1 starts at 0): d3d9 visual.c test_fog
        // (vs_no_fog_code, FOGTABLEMODE NONE) expects 1 - 0.04 from `mov oD1, c0.w`.
        let writes_fog = sh.ins.iter().any(|i| {
            i.dst
                .is_some_and(|d| d.reg.ty == reg::RASTOUT && d.reg.num == 1)
        });
        let writes_psize = sh.ins.iter().any(|i| {
            i.dst
                .is_some_and(|d| d.reg.ty == reg::RASTOUT && d.reg.num == 2)
        });
        if key.fog_src == 1 {
            s.push_str("    d3d_fog = oPos.z;\n");
        } else if key.fog_src == 2 {
            s.push_str("    d3d_fog = oPos.w;\n");
        } else if writes_fog {
            s.push_str("    d3d_fog = oFog.x;\n");
        } else {
            s.push_str("    d3d_fog = d3d_c1.w;\n");
        }
        if key.draws_points {
            if writes_psize {
                s.push_str("    gl_PointSize = min(max(oPts.x, u_pointsize.y), u_pointsize.z);\n");
            } else {
                s.push_str(
                    "    gl_PointSize = min(max(u_pointsize.x, u_pointsize.y), u_pointsize.z);\n",
                );
            }
            s.push_str("    if (gl_PointSize <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);\n");
        }
        s.push_str("}\n");
    }
    for w in &g.warnings {
        log::warn!("d3d9 vs translation: {w}");
    }
    Ok(Translated {
        glsl: s,
        inputs,
        consts,
        samplers: 0,
        defs: g.defs,
    })
}

/// Translate a pixel shader.
pub fn pixel(sh: &Shader, key: PsKey) -> Result<Translated, String> {
    let mut g = new_gen(sh, VsKey::default(), key);
    g.run();
    let body = std::mem::take(&mut g.out);
    let consts = if g.rel_consts {
        g.const_count_max()
    } else {
        g.max_const.max(1)
    };
    let mut s = String::from("#version 300 es\nprecision highp float;\nprecision highp int;\n");
    s.push_str(HELPERS);
    let sm3 = sh.version.major >= 3;
    s.push_str(VARYINGS_IN);
    if sm3 {
        for (k, &c) in key.links.iter().enumerate() {
            if c != 0 {
                let _ = writeln!(s, "in vec4 d3d_g{k};");
            }
        }
    }
    if key.clip != 0 {
        s.push_str(&clip_varyings_in(key.clip));
    }
    s.push_str(FRAG_COMMON_UNIFORMS);
    s.push_str("uniform vec4 u_bumpenv[8];\nuniform vec2 u_bumplum[8];\n");
    for n in 0..16 {
        if g.samplers & (1 << n) != 0 {
            let t = match g.ps_key.tex_types[n] {
                1 => "samplerCube",
                2 => "sampler3D",
                _ => "sampler2D",
            };
            let _ = writeln!(s, "uniform highp {t} s{n};");
        }
    }
    s.push_str("out vec4 o_color;\n");
    s.push_str(&globals(&g, "pc", consts));
    let inputs = if sm3 { 10 } else { 2 };
    for n in 0..inputs {
        let _ = writeln!(s, "vec4 v{n} = vec4(0.0);");
    }
    for n in 0..8 {
        let _ = writeln!(s, "vec4 t{n} = vec4(0.0);");
    }
    s.push_str("vec4 oC0 = vec4(0.0);\nfloat oDepth = 0.0;\n");
    if sm3 {
        // Inputs by their dcl semantics.
        s.push_str("void main() {\n");
        if key.clip != 0 {
            s.push_str(&clip_discard(key.clip));
        }
        for (r, u, i) in dcls(sh, reg::INPUT) {
            if key.point_sprite && u == shader::usage::TEXCOORD {
                let _ = writeln!(s, "    v{r} = {POINT_COORD_GLSL};");
                continue;
            }
            let v = sm3_varying(u, i).or_else(|| {
                key.links
                    .iter()
                    .position(|&c| c == super::wgsl::link_code(u, i))
                    .map(|k| format!("d3d_g{k}"))
            });
            match v {
                Some(v) => {
                    let _ = writeln!(s, "    v{r} = {v};");
                }
                None => g.warnings.push(format!(
                    "ps_3_0 input v{r}: usage {u} index {i} has no varying"
                )),
            }
        }
    } else {
        s.push_str("void main() {\n");
        if key.clip != 0 {
            s.push_str(&clip_discard(key.clip));
        }
        s.push_str("    v0 = d3d_c0;\n    v1 = d3d_c1;\n");
    }
    s.push_str(&def_inits(&g, "pc"));
    if sh.version.num() >= 0x0200 {
        // ps_2_0+: t# are read straight from the varyings (reg_name), v# too.
    }
    s.push_str(&body);
    let result = if sh.version.major >= 2 { "oC0" } else { "r0" };
    let _ = writeln!(s, "    vec4 c = {result};");
    frag_epilogue(&mut s, key.common, "c");
    s.push_str("    o_color = c;\n");
    if sh
        .ins
        .iter()
        .any(|i| i.dst.is_some_and(|d| d.reg.ty == reg::DEPTHOUT))
    {
        s.push_str("    gl_FragDepth = oDepth;\n");
    }
    s.push_str("}\n");
    for w in &g.warnings {
        log::warn!("d3d9 ps translation: {w}");
    }
    let samplers = g.samplers;
    Ok(Translated {
        glsl: s,
        inputs: Vec::new(),
        consts,
        samplers,
        defs: g.defs,
    })
}

#[cfg(test)]
pub(super) mod tests {
    /// D3DSHADE_FLAT orders: each triangle a rotation of GL's (winding kept) ending with the
    /// vertex Direct3D shades it with (ddraw tests test_shademode: strip triangle 1 takes
    /// vertex 1; list triangles their first index).
    #[test]
    fn flat_order_puts_the_shading_vertex_last() {
        assert_eq!(flat_order(4, 6), Some((4, vec![1, 2, 0, 4, 5, 3])));
        assert_eq!(flat_order(5, 5), Some((4, vec![1, 2, 0, 3, 2, 1, 3, 4, 2])));
        assert_eq!(flat_order(6, 4), Some((4, vec![2, 0, 1, 3, 0, 2])));
        assert_eq!(flat_order(2, 4), Some((1, vec![1, 0, 3, 2])));
        assert_eq!(flat_order(3, 3), Some((1, vec![1, 0, 2, 1])));
        assert_eq!(flat_order(1, 3), None);
        assert_eq!(flat_order(5, 1), Some((4, vec![])));
        let vs = "out vec4 d3d_c0;\nout vec4 d3d_c1;\nout vec4 d3d_t0;\n";
        let fs = "in vec4 d3d_c0;\nin vec4 d3d_c1;\nin vec4 d3d_t0;\n";
        assert_eq!(
            flat_varyings(vs),
            "flat out vec4 d3d_c0;\nflat out vec4 d3d_c1;\nout vec4 d3d_t0;\n"
        );
        assert_eq!(
            flat_varyings(fs),
            "flat in vec4 d3d_c0;\nflat in vec4 d3d_c1;\nin vec4 d3d_t0;\n"
        );
    }
    use super::super::shader::{asm::*, parse, usage};
    use super::*;

    /// Wine's visual.c test_dsy (ps_3_0 `dsy r0, v0`): d3d_fixup flips y, so dsy is dFdy as it
    /// is (a colour rising down the target reads back rising, 0x00ff007f there).
    #[test]
    fn dsy_is_not_negated() {
        let ps = [
            0xffff0300u32,
            0x0200001f,
            0x8000000a,
            0x900f0000,
            0x05000051,
            0xa00f0000,
            0x43700000,
            0x3f000000,
            0x00000000,
            0x00000000,
            0x0200005c,
            0x800f0000,
            0x90e40000,
            0x03000005,
            0x800f0000,
            0x80e40000,
            0xa0000000,
            0x03000002,
            0x800f0800,
            0x80e40000,
            0xa0550000,
            0x0000ffff,
        ];
        let g = pixel(&parse(&ps).unwrap(), PsKey::default()).unwrap().glsl;
        assert!(g.contains("dFdy("), "{g}");
        assert!(!g.contains("-dFdy("), "{g}");
    }

    /// Wine's visual.c test_mismatched_sample_types (wined3d find_ps_compile_args): a volume
    /// sampler with a 2D texture bound samples it as 2D, a 2D sampler with a volume texture as
    /// a volume; cube samplers and matching ones keep their dcl.
    #[test]
    fn mismatched_sampler_takes_the_bound_type() {
        let key = |b2: u16, b3: u16| PsKey {
            bound_2d: b2,
            bound_3d: b3,
            ..Default::default()
        };
        // D3DSTT_2D 2, CUBE 3, VOLUME 4.
        assert_eq!(dcl_sampler_type(4, 0, &key(1, 0)), 0);
        assert_eq!(dcl_sampler_type(4, 0, &key(0, 0)), 2);
        assert_eq!(dcl_sampler_type(4, 1, &key(1, 0)), 2);
        assert_eq!(dcl_sampler_type(2, 3, &key(0, 8)), 2);
        assert_eq!(dcl_sampler_type(2, 3, &key(8, 0)), 0);
        assert_eq!(dcl_sampler_type(3, 0, &key(1, 1)), 1);
        // ps_3_0: dcl_volume s0; texld r0, v0, s0 with a 2D texture bound: a sampler2D.
        let ps = [
            0xffff0300u32,
            0x0200001f,
            0x80000005,
            0x900f0000,
            0x0200001f,
            0xa0000000,
            0xa00f0800,
            0x03000042,
            0x800f0800,
            0x90e40000,
            0xa0e40800,
            0x0000ffff,
        ];
        let sh = parse(&ps).unwrap();
        let g = pixel(&sh, key(1, 0)).unwrap().glsl;
        assert!(g.contains("uniform highp sampler2D s0;"), "{g}");
        let g = pixel(&sh, PsKey::default()).unwrap().glsl;
        assert!(g.contains("uniform highp sampler3D s0;"), "{g}");
    }

    pub(crate) fn vs11() -> Vec<u32> {
        vec![
            vs(1, 1),
            ins(op::DCL),
            dcl(usage::POSITION as u32, 0),
            dst(reg::INPUT, 0, 0xf),
            ins(op::DCL),
            dcl(usage::COLOR as u32, 0),
            dst(reg::INPUT, 1, 0xf),
            ins(op::DCL),
            dcl(usage::TEXCOORD as u32, 0),
            dst(reg::INPUT, 2, 0xf),
            ins(op::M4X4),
            dst(reg::RASTOUT, 0, 0xf),
            src(reg::INPUT, 0, "xyzw", 0),
            src(reg::CONST, 0, "xyzw", 0),
            ins(op::MOV),
            dst(reg::ADDR, 0, 0x1),
            src(reg::CONST, 4, "x", 0),
            ins(op::MUL),
            dst(reg::ATTROUT, 0, 0xf),
            src(reg::INPUT, 1, "xyzw", 0),
            src(reg::CONST, 5, "xyzw", 0) | 1 << 13,
            ins(op::RCP),
            dst(reg::TEMP, 0, 0x1),
            src(reg::CONST, 4, "y", 0),
            ins(op::MAD),
            dst(reg::TEXCRDOUT, 0, 0x3),
            src(reg::INPUT, 2, "xyzw", 0),
            src(reg::TEMP, 0, "x", 0),
            src(reg::CONST, 6, "xyzw", srcmod::NEG),
            END,
        ]
    }

    #[test]
    fn vs_1_1_translation() {
        let sh = parse(&vs11()).unwrap();
        let t = vertex(
            &sh,
            VsKey {
                color_inputs: 2,
                ..Default::default()
            },
        )
        .unwrap();
        let g = &t.glsl;
        assert!(g.contains("v1 = vs_in1.zyxw;"), "{g}");
        assert!(
            g.contains(
                "oPos = (vec4(dot(v0, vc[0]), dot(v0, vc[1]), dot(v0, vc[2]), dot(v0, vc[3])));"
            ),
            "{g}"
        );
        assert!(g.contains("a0.x = ivec4(floor(vc[4].xxxx)).x;"), "{g}");
        assert!(g.contains("vc[clamp(a0.x + 5, 0, 255)]"), "{g}");
        assert!(
            g.contains("r0.x = (vec4(d3d_rcp((vc[4].yyyy).w))).x;"),
            "{g}"
        );
        assert!(g.contains("oT0.xy = (v2 * r0.xxxx + (-vc[6])).xy;"), "{g}");
        assert_eq!(t.inputs, vec![(0, 0, 0), (1, 10, 0), (2, 5, 0)]);
        assert_eq!(t.consts, 256); // relative addressing
    }

    pub(crate) fn ps11() -> Vec<u32> {
        vec![
            ps(1, 1),
            ins(op::DEF),
            dst(reg::CONST, 7, 0xf),
            0x3f00_0000,
            0x3f00_0000,
            0x3f00_0000,
            0x3f80_0000,
            ins(op::TEX),
            dst(reg::TEXTURE, 0, 0xf),
            ins(op::TEX),
            dst(reg::TEXTURE, 1, 0xf),
            ins(op::MUL),
            dst_mod(reg::TEMP, 0, 0x7, 0, 1),
            src(reg::TEXTURE, 0, "xyzw", 0),
            src(reg::INPUT, 0, "xyzw", srcmod::SIGN),
            ins(op::MOV) | 1 << 30,
            dst_mod(reg::TEMP, 0, 0x8, 1, 0),
            src(reg::TEXTURE, 1, "w", srcmod::COMP),
            ins(op::LRP),
            dst(reg::TEMP, 1, 0xf),
            src(reg::CONST, 7, "xyzw", 0),
            src(reg::TEMP, 0, "xyzw", 0),
            src(reg::CONST, 2, "xyzw", 0),
            ins(op::CND),
            dst(reg::TEMP, 0, 0xf),
            src(reg::TEMP, 0, "w", 0),
            src(reg::TEMP, 1, "xyzw", 0),
            src(reg::CONST, 1, "xyzw", srcmod::BIAS),
            END,
        ]
    }

    #[test]
    fn ps_1_1_translation() {
        let sh = parse(&ps11()).unwrap();
        let mut key = PsKey::default();
        key.tex_types[1] = 1;
        key.fixups[0] = 1;
        key.common.alpha_func = 5;
        let t = pixel(&sh, key).unwrap();
        let g = &t.glsl;
        assert!(
            g.contains("t0 = vec4((texture(s0, (d3d_t0).xy)).r, 1.0, 1.0, 1.0);"),
            "{g}"
        );
        assert!(g.contains("t1 = texture(s1, (d3d_t1).xyz);"), "{g}");
        assert!(g.contains("uniform highp samplerCube s1;"), "{g}");
        // The co-issued pair.
        assert!(
            g.contains("{ vec4 ci0 = t0 * (v0 * 2.0 - 1.0); vec4 ci1 = (1.0 - t1.wwww);"),
            "{g}"
        );
        assert!(g.contains("r0.xyz = ((ci0) * 2.0).xyz;"), "{g}");
        assert!(g.contains("r0.w = (clamp(ci1, 0.0, 1.0)).w;"), "{g}");
        assert!(g.contains("r1 = (mix(pc[2], r0, pc_d7));"), "{g}");
        assert!(
            g.contains("pc_d7 = uintBitsToFloat(uvec4(0x3f000000u"),
            "{g}"
        );
        assert!(
            g.contains("((r0.wwww).w > 0.5 ? r1 : (pc[1] - 0.5))"),
            "{g}"
        );
        assert!(g.contains("if (!(a > u_alpharef)) discard;"), "{g}");
        assert_eq!(t.samplers, 3);
        assert_eq!(t.consts, 3);
    }

    #[test]
    fn ps_1_4_phases() {
        let t = [
            ps(1, 4),
            ins(op::TEXCOORD),
            dst(reg::TEMP, 0, 0x7),
            src(reg::TEXTURE, 0, "xyzw", 0),
            ins(op::TEX),
            dst(reg::TEMP, 1, 0xf),
            src(reg::TEXTURE, 1, "xyzw", srcmod::DW),
            ins(op::PHASE),
            ins(op::TEX),
            dst(reg::TEMP, 2, 0xf),
            src(reg::TEMP, 0, "xyzw", 0),
            ins(op::CND),
            dst(reg::TEMP, 0, 0xf),
            src(reg::TEMP, 1, "xyzw", 0),
            src(reg::TEMP, 2, "xyzw", 0),
            src(reg::CONST, 0, "xyzw", 0),
            END,
        ];
        let sh = parse(&t).unwrap();
        let g = pixel(&sh, PsKey::default()).unwrap().glsl;
        assert!(g.contains("r0.xyz = (d3d_t0).xyz;"), "{g}");
        assert!(
            g.contains(
                "r1 = (texture(s1, ((d3d_t1).w != 0.0 ? (d3d_t1).xy / (d3d_t1).w : vec2(0.0))));"
            ),
            "{g}"
        );
        assert!(g.contains("r2 = (texture(s2, (r0).xy));"), "{g}");
        assert!(g.contains("vec4(greaterThan(r1, vec4(0.5)))"), "{g}");
    }
}
