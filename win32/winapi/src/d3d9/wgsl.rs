//! Direct3D 9 shader bytecode (shader.rs) to WGSL, for the WebGPU backend (wgpu/). A port of
//! glsl.rs with the same structure and semantics (wined3d's glsl_shader.c is the reference for
//! both); what differs is WebGPU's:
//!
//! - **Orientation:** WebGPU's clip space and framebuffer are Direct3D's (y up in clip space, row 0
//!   at the top, z in [0, w]), so there is no y flip and no z remap; only Direct3D 9's half-pixel
//!   offset remains (`d3d_fixup`), and dsy isn't negated.
//! - **Constants** come from one storage buffer per frame, `D` (vec4s), at a base per draw: the draw's
//!   id arrives as the instance index (the backend draws with firstInstance = the draw's id, or a
//!   merged run's) and `HD[id]` holds the bases of its vertex and pixel blocks (in vec4s). The pixel
//!   stage gets the id from the vertex stage (flat). Blocks hold vec4s only (`Layout`).
//! - **Textures** are group 1: sampler N is `T<N>` (binding 2N) and `S<N>` (binding 2N + 1).
//! - WGSL has no swizzle assignment, no ternary, no implicit conversions: masked writes go
//!   component by component, `select` replaces `?:`.
//! - Texture sampling in non-uniform control flow (texld inside if/loop, or after texkill) is legal
//!   in Direct3D: `diagnostic(off, derivative_uniformity)`.
//!
//! The varyings are fixed (`VOUT`), so any vertex half links with any pixel half, translated or
//! fixed-function (ffp_wgsl.rs).

use super::glsl::{FragCommon, PsKey};
use super::shader::{self, Dst, Ins, Shader, Src, Stage, op, reg, srcmod};
use std::fmt::Write;

/// The bindings every stage shares: the frame's constant blocks and the per-draw block bases.
pub const BINDINGS: &str = "@group(0) @binding(0) var<storage, read> D: array<vec4f>;
@group(0) @binding(1) var<storage, read> HD: array<vec4u>;
";

/// The draw a vertex belongs to: the instance index is a draw's header (`HD[i]` = vertex block
/// base, pixel block base, 0) or a merged run's (0, 0, entries, first entry), whose entries are
/// (first vertex, draw) by first vertex: the vertex's draw is found by its index.
pub const DID: &str = "fn d3d_did(i: u32, v: u32) -> u32 {
    let h = HD[i];
    if (h.z == 0u) { return i; }
    var lo = h.w;
    var hi = h.w + h.z - 1u;
    while (lo < hi) {
        let mid = (lo + hi + 1u) / 2u;
        if (HD[mid].x <= v) { lo = mid; } else { hi = mid - 1u; }
    }
    return HD[lo].y;
}
";

/// The interface between the stages.
pub const VOUT: &str = "struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) c0: vec4f,
    @location(1) c1: vec4f,
    @location(2) t0: vec4f,
    @location(3) t1: vec4f,
    @location(4) t2: vec4f,
    @location(5) t3: vec4f,
    @location(6) t4: vec4f,
    @location(7) t5: vec4f,
    @location(8) t6: vec4f,
    @location(9) t7: vec4f,
    @location(10) fog: f32,
    @location(11) @interpolate(flat) did: u32,
};
";

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_setup_sm3_rasterizer_input
/// Shader model 3 links its stages by semantic (usage, index). The ones VOUT has a place for
/// (COLOR0-1, TEXCOORD0-7, FOG) go there; up to LINKS others a vs_3_0 writes (NORMAL,
/// TANGENT, TEXCOORD8-9, COLOR2...) go to extra interpolators `g0..` at locations 12 on, in
/// the order of its dcls, and the ps_3_0 drawn with it is told that order (PsKey::links).
/// Three keep the stages within WebGPU's 16 inter-stage locations, front_facing counted.
// Wine: dlls/wined3d/glsl_shader.c shader_glsl_setup_sm3_rasterizer_input
pub const LINKS: usize = 3;

/// A semantic as PsKey::links holds it (0: none).
fn link_code(usage: u8, index: u8) -> u16 {
    0x100 | ((usage as u16 & 0xf) << 4) | (index as u16 & 0xf)
}

/// Whether VOUT has a place for semantic (usage, index) (`sm3_varying`), or it isn't an
/// interpolator (the position, the point size).
fn fixed_semantic(usage: u8, index: u8) -> bool {
    matches!(
        (usage, index),
        (shader::usage::POSITION, 0)
            | (shader::usage::PSIZE, _)
            | (shader::usage::FOG, 0)
            | (shader::usage::COLOR, 0 | 1)
            | (shader::usage::TEXCOORD, 0..=7)
    )
}

/// The semantics a vs_3_0 passes in the extra interpolators, in order (0: none).
pub fn sm3_links(sh: &Shader) -> [u16; LINKS] {
    let mut links = [0; LINKS];
    if sh.version.stage != Stage::Vertex || sh.version.major < 3 {
        return links;
    }
    let extra = dcls(sh, reg::TEXCRDOUT)
        .into_iter()
        .filter(|&(_, u, i)| !fixed_semantic(u, i));
    for (k, (_, u, i)) in extra.take(LINKS).enumerate() {
        links[k] = link_code(u, i);
    }
    links
}

/// VOUT (VOUT_GL in GL mode) with `n` extra interpolators `g0..` (locations 12 up) and `clip`
/// clip distance ones `cd0..` (locations 14 down): each at a location of its own, whatever the
/// other stage's count of the other kind (a vs_3_0's links with a ps_2_0 or fixed-function
/// pixel stage). Together they fit LINKS (draw leaves the clip planes out past it).
pub fn vout(n: usize, clip: usize, gl: bool) -> String {
    let mut s = (if gl { VOUT_GL } else { VOUT }).to_string();
    if n + clip > 0 {
        s.truncate(s.len() - "};\n".len());
        for k in 0..n {
            let _ = writeln!(s, "    @location({}) g{k}: vec4f,", 12 + k);
        }
        for k in 0..clip {
            let _ = writeln!(s, "    @location({}) cd{k}: vec4f,", 14 - k);
        }
        s.push_str("};\n");
    }
    s
}

/// User clip planes: the vec4 interpolators the distances of the enabled planes (bit per plane,
/// D3DRS_CLIPPLANEENABLE) take, planes 0-3 in `cd0`, 4-5 in `cd1`.
pub fn clip_vec4s(mask: u8) -> usize {
    if mask & 0x30 != 0 {
        2
    } else if mask & 0x0f != 0 {
        1
    } else {
        0
    }
}

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue
/// The vertex stage's clip distance writes: `o.cd<k>` from `pos` (a vec4f) and the planes at
/// `plane(n)` (a vec4f expression); a disabled plane's distance is 1 (never clipped).
// Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue (gl_ClipDistance[i] =
// dot(gl_Position, clip_planes[i]))
pub fn clip_distances(mask: u8, pos: &str, plane: impl Fn(u32) -> String) -> String {
    let mut s = String::new();
    for k in 0..clip_vec4s(mask) {
        let d: Vec<String> = (0..4)
            .map(|c| {
                let n = 4 * k as u32 + c;
                if n < 6 && mask & (1 << n) != 0 {
                    format!("dot({}, {pos})", plane(n))
                } else {
                    "1.0".to_string()
                }
            })
            .collect();
        let _ = writeln!(s, "    o.cd{k} = vec4f({});", d.join(", "));
    }
    s
}

/// The pixel stage's user clip test: a fragment whose interpolated distance to an enabled plane
/// is negative is discarded (Direct3D clips the primitive there; WebGPU's clip_distances
/// feature isn't assumed).
pub fn clip_discard(clip: u8) -> String {
    let mut s = String::new();
    for k in 0..clip {
        let _ = writeln!(s, "    if (any(vin.cd{k} < vec4f(0.0))) {{ discard; }}");
    }
    s
}

/// Direct3D clip space to WebGPU's: the same, but for Direct3D 9's pixel centers at whole
/// coordinates (half ones in WebGPU): half a pixel right and down. `pf` = (1 / viewport width,
/// 1 / viewport height).
/// `pf` = (x scale, y scale, x offset, y offset): from Direct3D's viewport to the one set (which
/// WebGPU keeps inside the target), with half a pixel right and down (pixel centers are at whole
/// coordinates in Direct3D, at half ones in WebGPU).
pub const FIXUP: &str = "fn d3d_fixup(p: vec4f, pf: vec4f) -> vec4f {
    return vec4f(p.x * pf.x + p.w * pf.z, p.y * pf.y + p.w * pf.w, p.z, p.w);
}
";

/// The pixel stage's reading of its inputs: `d3d_c0`..., `fc` (the fragment position).
pub const PS_INPUTS: &str = "    let fc = vin.pos;
    let d3d_c0 = vin.c0;
    let d3d_c1 = vin.c1;
    let d3d_t0 = vin.t0;
    let d3d_t1 = vin.t1;
    let d3d_t2 = vin.t2;
    let d3d_t3 = vin.t3;
    let d3d_t4 = vin.t4;
    let d3d_t5 = vin.t5;
    let d3d_t6 = vin.t6;
    let d3d_t7 = vin.t7;
    let d3d_fog = vin.fog;
";

// provenance-begin: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_fog_code, shader_glsl_texm3x2depth (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The tail of every pixel stage: fog and the alpha test on the color `c` (a var). The block at
/// `pb` starts with (alpha reference, ...), the fog color and the fog parameters (start, end,
/// density, 1 / (end - start)).
pub fn frag_epilogue(out: &mut String, f: FragCommon, c: &str) {
    if f.fog != 0 {
        let factor = match f.fog {
            1 => "(D[pb + 2u].y - fc.z) * D[pb + 2u].w".to_string(),
            2 => "exp(-D[pb + 2u].z * fc.z)".to_string(),
            3 => "exp(-(D[pb + 2u].z * fc.z) * (D[pb + 2u].z * fc.z))".to_string(),
            _ => "d3d_fog".to_string(),
        };
        let _ = writeln!(
            out,
            "    {c} = vec4f(mix(D[pb + 1u].rgb, {c}.rgb, saturate({factor})), {c}.a);"
        );
    }
    if f.alpha_func != 0 {
        let cmp = match f.alpha_func {
            1 => "false",
            2 => "a < ar",
            3 => "a == ar",
            4 => "a <= ar",
            5 => "a > ar",
            6 => "a != ar",
            7 => "a >= ar",
            _ => "true",
        };
        let _ = writeln!(
            out,
            "    {{ let a = floor(saturate({c}.a) * 255.0 + 0.5); let ar = D[pb].x; if (!({cmp})) {{ discard; }} }}"
        );
    }
}

/// A sampled vec4 `e` completed per a fixup code: format.rs's codes, and 6 for formats without
/// alpha stored with a byte that isn't 255 (X8R8G8B8 as bgra8unorm).
pub fn fixup(code: u8, e: &str) -> String {
    match code & !ARRAYED {
        6 => format!("vec4f(({e}).rgb, 1.0)"),
        c => super::format::fixup_glsl(c, e),
    }
}

/// A sampler's fixup code with this bit: its texture is a layer of a 2D array
/// (THESEUS_D3D9_TEXARRAY), `texture_2d_array`, the layer in the pixel block (PS_LAYERS).
pub const ARRAYED: u8 = 0x80;

/// The pixel block's row of sampler N's array layer (four per row, as u32 bits).
pub const PS_LAYERS: u32 = 3;

/// The WGSL of sampler N's layer, its block's layers at row `row`.
pub fn layer(n: u16, row: u32) -> String {
    format!(
        "i32(bitcast<u32>(D[pb + {}u][{}]))",
        row + n as u32 / 4,
        n % 4
    )
}

/// vec4s the pixel block's fixed part takes (alpha reference, fog color, fog parameters, the
/// samplers' array layers).
pub const PS_HEADER: u32 = 7;

const HELPERS: &str = "const FLT_MAX: f32 = 3.402823466e38;
fn d3d_rcp(x: f32) -> f32 { return select(1.0 / x, FLT_MAX, x == 0.0); }
fn d3d_rsq(x: f32) -> f32 { return select(inverseSqrt(abs(x)), FLT_MAX, x == 0.0); }
fn d3d_log(x: f32) -> f32 { return select(log2(abs(x)), -FLT_MAX, x == 0.0); }
fn d3d_lit(s: vec4f) -> vec4f {
    let p = select(0.0, pow(max(s.y, 0.0), clamp(s.w, -127.9961, 127.9961)), s.x > 0.0);
    return vec4f(1.0, max(s.x, 0.0), p, 1.0);
}
";

/// What the draw's vertex layout adds to a vertex shader's translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VsKey {
    /// Input registers fed from D3DCOLOR elements (bytes B, G, R, A): swizzled to RGBA.
    pub color_inputs: u16,
    /// Input registers the vertex layout provides (the others read (0, 0, 0, 1)).
    pub present: u16,
    /// Per input register: 0 float, 1 unsigned integer (UBYTE4), 2 signed integer (SHORT2/4):
    /// what WebGPU hands the shader for its format.
    pub kinds: [u8; 16],
    /// Vertex texture samplers s0-s3 (D3DVERTEXTEXTURESAMPLER0-3): their textures' fixup codes
    /// (`fixup`).
    pub fixups: [u8; 4],
    /// User clip planes enabled (bit per plane, D3DRS_CLIPPLANEENABLE): their distances from
    /// oPos (clip space), the planes in the block's header after the position fixup.
    pub clip: u8,
}

/// The bind group slot of vertex texture sampler 0 (D3DVERTEXTEXTURESAMPLER0): vertex sampler N
/// is `T<16 + N>`, `S<16 + N>` in group 1, after the pixel stage's 16.
pub const VERTEX_SAMPLER_SLOT: u16 = 16;

/// Where a stage's values sit in its constant block, in vec4s from the block's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Layout {
    /// Bump-mapping matrices (8) then luminance (8, in .xy): pixel shaders using texbem(l).
    pub bump: Option<u32>,
    /// The float constants: `consts` of them from `c`.
    pub c: u32,
    pub consts: u32,
    /// Integer constants (16, as i32 bits) and the 16 boolean constants (bits of .x).
    pub ints: Option<u32>,
    pub bools: Option<u32>,
    /// The block's size.
    pub size: u32,
}

pub struct Translated {
    pub wgsl: String,
    /// Vertex shaders: the dcl'd inputs (register, D3DDECLUSAGE, usage index); input register N is
    /// at location N.
    pub inputs: Vec<(u8, u8, u8)>,
    pub layout: Layout,
    /// Samplers used (bit per sampler; vertex shaders: bit N is vertex sampler N, at slot
    /// VERTEX_SAMPLER_SLOT + N).
    pub samplers: u16,
    /// Pixel shaders: the colour outputs written (bit n: oCn, at @location(n)); bit 0 always.
    pub outputs: u8,
    /// vs_3_0: the semantics in the extra interpolators (`sm3_links`).
    pub links: [u16; LINKS],
}

/// The colour outputs (oC0-oC3) a pixel shader writes, bit per output; oC0 always (shader
/// model 1 writes r0, which goes to location 0).
pub fn color_outputs(sh: &Shader) -> u8 {
    if sh.version.stage != Stage::Pixel {
        return 0;
    }
    sh.ins
        .iter()
        .filter_map(|i| i.dst)
        .filter(|d| d.reg.ty == reg::COLOROUT)
        .fold(1, |m, d| m | 1 << (d.reg.num & 3))
}

const XYZW: [char; 4] = ['x', 'y', 'z', 'w'];

fn swz_str(sw: [u8; 4]) -> String {
    if sw == [0, 1, 2, 3] {
        return String::new();
    }
    let mut s = String::from(".");
    for k in sw {
        s.push(XYZW[k as usize]);
    }
    s
}

fn mask_comps(mask: u8) -> String {
    let mut s = String::new();
    for (i, c) in XYZW.iter().enumerate() {
        if mask & (1 << i) != 0 {
            s.push(*c);
        }
    }
    s
}

struct Gen<'a> {
    sh: &'a Shader,
    /// GL conventions (ARB programs, gl/arb.rs): fragment.position is the fragment's
    /// position as it is (no floor), and positions go through `gl_pos` (see `vertex_gl`).
    gl: bool,
    stage: Stage,
    ver: u16,
    ps_key: PsKey,
    /// The group 1 slot of the stage's sampler 0 (VERTEX_SAMPLER_SLOT in vertex shaders).
    slot_base: u16,
    /// The predicate of the instruction being translated (`(p0.swz) op`): its writes happen per
    /// component where the predicate's component is true.
    pred: Option<Src>,
    out: String,
    defs: Vec<(u16, [u32; 4])>,
    defis: Vec<(u16, [u32; 4])>,
    rel_consts: bool,
    max_const: usize,
    samplers: u16,
    uses_int: bool,
    uses_bool: bool,
    uses_bump: bool,
    writes_depth: bool,
    texm_row: usize,
    texm_regs: [u16; 3],
    /// Open loops: the integer constant each `loop` steps aL with.
    loops: Vec<String>,
    counter: usize,
    warnings: Vec<String>,
    indent: usize,
}

impl Gen<'_> {
    fn ps1(&self) -> bool {
        self.stage == Stage::Pixel && self.ver < 0x0200
    }

    /// Constant registers the stage has.
    fn const_count_max(&self) -> usize {
        match (self.stage, self.ver) {
            (Stage::Vertex, _) => 256,
            (Stage::Pixel, v) if v < 0x0200 => 8,
            (Stage::Pixel, v) if v < 0x0300 => 32,
            _ => 224,
        }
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
                    format!("a0.{}", XYZW[rel.comp as usize])
                };
                let n = self.const_count_max();
                format!(
                    "D[cb + u32(clamp({addr} + {}, 0, {}))]",
                    r.num,
                    n as i32 - 1
                )
            }
            None => {
                if self.defs.iter().any(|d| d.0 == r.num) {
                    format!("{arr}_d{}", r.num)
                } else {
                    self.max_const = self.max_const.max(r.num as usize + 1);
                    format!("D[cb + {}u]", r.num)
                }
            }
        }
    }

    /// Integer constant `n` as a vec4i.
    fn int_const(&mut self, n: u16) -> String {
        if self.defis.iter().any(|d| d.0 == n) {
            format!("vi_d{n}")
        } else {
            self.uses_int = true;
            format!("bitcast<vec4i>(D[ib + {n}u])")
        }
    }

    /// Boolean constant `n` as a bool.
    fn bool_const(&mut self, n: u16) -> String {
        self.uses_bool = true;
        format!("((bitcast<u32>(D[bb].x) & {}u) != 0u)", 1u32 << (n & 31))
    }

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
            reg::ADDR if self.stage == Stage::Vertex => "vec4f(a0)".to_string(),
            reg::TEXTURE => {
                if self.ps1() {
                    format!("t{n}")
                } else {
                    format!("d3d_t{n}")
                }
            }
            reg::CONSTINT => {
                let c = self.int_const(n);
                format!("vec4f({c})")
            }
            reg::CONSTBOOL => {
                let b = self.bool_const(n);
                format!("vec4f(select(0.0, 1.0, {b}))")
            }
            reg::LOOP => "vec4f(f32(aL))".to_string(),
            reg::MISCTYPE if n == 0 && self.gl => "fc".to_string(),
            reg::MISCTYPE => {
                if n == 0 {
                    "vec4f(floor(fc.xy), 0.0, 0.0)".to_string()
                } else {
                    "vec4f(select(-1.0, 1.0, ff))".to_string()
                }
            }
            reg::PREDICATE => "select(vec4f(0.0), vec4f(1.0), p0)".to_string(),
            reg::COLOROUT => format!("oC{n}"),
            reg::ATTROUT => format!("oD{n}"),
            reg::TEXCRDOUT => format!("oT{n}"),
            reg::RASTOUT => ["oPos", "oFog", "oPts"][n.min(2) as usize].to_string(),
            _ => {
                self.warnings.push(format!("register type {} read", r.ty));
                "vec4f(0.0)".to_string()
            }
        }
    }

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

    /// `name.mask = value.mask` with `value` of the variable's type; under a predicate, only
    /// the components whose predicate component is true.
    fn masked(&self, name: &str, mask: u8, value: &str) -> String {
        let mask = if mask == 0 { 0xf } else { mask };
        let Some(p) = self.pred else {
            if mask == 0xf {
                return format!("{name} = {value};");
            }
            let mut s = format!("{{ let w_ = {value};");
            for c in mask_comps(mask).chars() {
                let _ = write!(s, " {name}.{c} = w_.{c};");
            }
            s.push_str(" }");
            return s;
        };
        let mut s = format!("{{ let w_ = {value};");
        for (k, c) in XYZW.iter().enumerate() {
            if mask & (1 << k) != 0 {
                let _ = write!(s, " if ({}) {{ {name}.{c} = w_.{c}; }}", pred_cond(&p, k));
            }
        }
        s.push_str(" }");
        s
    }

    /// The statement writing vec4f expression `e` to `d`, with its modifiers.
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
            e = format!("saturate({e})");
        }
        Some(match name.as_str() {
            // vs_1_1's mov to a0 floors; mova (2.0) rounds (arith).
            "a0" => self.masked("a0", d.mask, &format!("vec4i(floor({e}))")),
            "p0" => self.masked("p0", d.mask, &format!("(({e}) != vec4f(0.0))")),
            "oDepth" => {
                self.writes_depth = true;
                match self.pred {
                    Some(p) => format!("if ({}) {{ oDepth = ({e}).x; }}", pred_cond(&p, 0)),
                    None => format!("oDepth = ({e}).x;"),
                }
            }
            _ => self.masked(&name, d.mask, &format!("({e})")),
        })
    }

    /// Sample sampler `n` at `coord` (a vec4f expression).
    fn sample(&mut self, n: u16, coord: &str, project: bool, bias: Option<String>) -> String {
        self.samplers |= 1 << n;
        let ty = self.ps_key.tex_types[n as usize & 15];
        let slot = n + self.slot_base;
        let (t, s) = (format!("T{slot}"), format!("S{slot}"));
        let uv = match (ty, project) {
            (0, true) => format!("(({coord}).xy / ({coord}).w)"),
            (0, false) => format!("({coord}).xy"),
            (_, true) => format!("(({coord}).xyz / ({coord}).w)"),
            (_, false) => format!("({coord}).xyz"),
        };
        let arr = if ty == 0 && self.ps_key.fixups[n as usize & 15] & ARRAYED != 0 {
            format!(", {}", layer(n, PS_LAYERS))
        } else {
            String::new()
        };
        let e = match bias {
            Some(b) => format!("textureSampleBias({t}, {s}, {uv}{arr}, {b})"),
            None => format!("textureSample({t}, {s}, {uv}{arr})"),
        };
        fixup(self.ps_key.fixups[n as usize & 15], &e)
    }

    fn arith(&mut self, i: &Ins) -> Option<String> {
        let ns = i.src.len();
        let mut a = Vec::with_capacity(ns);
        for k in 0..ns {
            a.push(self.src(&i.src[k]));
        }
        let s = |k: usize| a[k].clone();
        Some(match i.op {
            op::MOVA => {
                let d = i.dst.unwrap();
                return Some(format!(
                    "@{}",
                    self.masked("a0", d.mask, &format!("vec4i(round({}))", s(0)))
                ));
            }
            op::MOV => s(0),
            op::ADD => format!("{} + {}", s(0), s(1)),
            op::SUB => format!("{} - {}", s(0), s(1)),
            op::MUL => format!("{} * {}", s(0), s(1)),
            op::MAD => format!("{} * {} + {}", s(0), s(1), s(2)),
            op::RCP => format!("vec4f(d3d_rcp(({}).w))", s(0)),
            op::RSQ => format!("vec4f(d3d_rsq(({}).w))", s(0)),
            op::DP3 => format!("vec4f(dot(({}).xyz, ({}).xyz))", s(0), s(1)),
            op::DP4 => format!("vec4f(dot({}, {}))", s(0), s(1)),
            op::MIN => format!("min({}, {})", s(0), s(1)),
            op::MAX => format!("max({}, {})", s(0), s(1)),
            op::SLT => format!("select(vec4f(0.0), vec4f(1.0), {} < {})", s(0), s(1)),
            op::SGE => format!("select(vec4f(0.0), vec4f(1.0), {} >= {})", s(0), s(1)),
            op::EXP => format!("vec4f(exp2(({}).w))", s(0)),
            op::EXPP if self.ver < 0x0200 => {
                let x = format!("({}).w", s(0));
                format!("vec4f(exp2(floor({x})), fract({x}), exp2({x}), 1.0)")
            }
            op::EXPP => format!("vec4f(exp2(({}).w))", s(0)),
            op::LOG | op::LOGP => format!("vec4f(d3d_log(({}).w))", s(0)),
            op::LIT => format!("d3d_lit({})", s(0)),
            op::DST => format!(
                "vec4f(1.0, ({0}).y * ({1}).y, ({0}).z, ({1}).w)",
                s(0),
                s(1)
            ),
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
                format!("vec4f({})", parts.join(", "))
            }
            op::POW => format!("vec4f(pow(abs(({}).w), ({}).w))", s(0), s(1)),
            op::CRS => format!("vec4f(cross(({}).xyz, ({}).xyz), 0.0)", s(0), s(1)),
            op::SGN => format!("sign({})", s(0)),
            op::ABS => format!("abs({})", s(0)),
            op::NRM => format!("({0}) * d3d_rsq(dot(({0}).xyz, ({0}).xyz))", s(0)),
            op::SINCOS => {
                let x = format!("({}).w", s(0));
                format!("vec4f(cos({x}), sin({x}), 0.0, 0.0)")
            }
            op::DP2ADD => format!("vec4f(dot(({}).xy, ({}).xy) + ({}).x)", s(0), s(1), s(2)),
            op::CMP => format!("select({}, {}, {} >= vec4f(0.0))", s(2), s(1), s(0)),
            op::CND if self.ver < 0x0104 => {
                format!("select({}, {}, ({}).w > 0.5)", s(2), s(1), s(0))
            }
            op::CND => format!("select({}, {}, {} > vec4f(0.5))", s(2), s(1), s(0)),
            op::DSX => format!("dpdx({})", s(0)),
            // WebGPU's y runs down the framebuffer, as Direct3D's does: no sign change.
            op::DSY => format!("dpdy({})", s(0)),
            op::SETP => {
                let c = cmp_op(i.control);
                let d = i.dst.unwrap();
                return Some(format!(
                    "@{}",
                    self.masked("p0", d.mask, &format!("({} {c} {})", s(0), s(1)))
                ));
            }
            _ => return None,
        })
    }

    // provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_texldd
    fn tex(&mut self, i: &Ins) -> Option<Vec<String>> {
        let d = i.dst?;
        let dn = d.reg.num;
        let tc = |n: u16| format!("d3d_t{n}");
        let mut out = Vec::new();
        match i.op {
            op::TEX if self.ver < 0x0104 => {
                let proj = self.ps_key.projected & (1 << dn) != 0;
                let e = self.sample(dn, &tc(dn), proj, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEX if self.ver < 0x0200 => {
                let s = *i.src.first()?;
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
                let coord = self.src(i.src.first()?);
                let sn = i.src.get(1)?.reg.num;
                let e = match i.control {
                    1 => self.sample(sn, &coord, true, None),
                    2 => {
                        let b = format!("({coord}).w");
                        self.sample(sn, &coord, false, Some(b))
                    }
                    _ => self.sample(sn, &coord, false, None),
                };
                let e = format!("({e}){}", swz_str(i.src.get(1)?.swizzle));
                out.push(self.assign(&d, &e)?);
            }
            op::TEXLDL => {
                let coord = self.src(i.src.first()?);
                let sn = i.src.get(1)?.reg.num;
                self.samplers |= 1 << sn;
                let ty = self.ps_key.tex_types[sn as usize & 15];
                let c = if ty == 0 { "xy" } else { "xyz" };
                let arr = if ty == 0 && self.ps_key.fixups[sn as usize & 15] & ARRAYED != 0 {
                    format!(", {}", layer(sn, PS_LAYERS))
                } else {
                    String::new()
                };
                let slot = sn + self.slot_base;
                let e = format!(
                    "textureSampleLevel(T{slot}, S{slot}, ({coord}).{c}{arr}, ({coord}).w)"
                );
                let e = fixup(self.ps_key.fixups[sn as usize & 15], &e);
                // The sampler's swizzle applies to the result, as texld's.
                let e = format!("({e}){}", swz_str(i.src.get(1)?.swizzle));
                out.push(self.assign(&d, &e)?);
            }
            op::TEXLDD => {
                // texldd dst, coord, sampler, ddx, ddy: sampled with explicit gradients.
                // Wine: dlls/wined3d/glsl_shader.c shader_glsl_texldd
                let coord = self.src(i.src.first()?);
                // (A texldd without its two gradient operands isn't translated.)
                let (dx, dy) = (self.src(i.src.get(2)?), self.src(i.src.get(3)?));
                let sn = i.src.get(1)?.reg.num;
                self.samplers |= 1 << sn;
                let ty = self.ps_key.tex_types[sn as usize & 15];
                let c = if ty == 0 { "xy" } else { "xyz" };
                let arr = if ty == 0 && self.ps_key.fixups[sn as usize & 15] & ARRAYED != 0 {
                    format!(", {}", layer(sn, PS_LAYERS))
                } else {
                    String::new()
                };
                let slot = sn + self.slot_base;
                let e = format!(
                    "textureSampleGrad(T{slot}, S{slot}, ({coord}).{c}{arr}, ({dx}).{c}, ({dy}).{c})"
                );
                let e = fixup(self.ps_key.fixups[sn as usize & 15], &e);
                let e = format!("({e}){}", swz_str(i.src.get(1)?.swizzle));
                out.push(self.assign(&d, &e)?);
            }
            op::TEXCOORD if self.ver < 0x0104 => {
                out.push(format!("t{dn} = vec4f(saturate({}.xyz), 1.0);", tc(dn)));
            }
            op::TEXCOORD => {
                let s = *i.src.first()?;
                let mut e = tc(s.reg.num);
                if s.modifier == srcmod::DZ {
                    e = format!("vec4f(({e}).xy / ({e}).z, 1.0, 1.0)");
                } else if s.modifier == srcmod::DW {
                    e = format!("vec4f(({e}).xy / ({e}).w, 1.0, 1.0)");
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
                    mask_comps(d.mask)
                };
                let c = if c.is_empty() { "xyzw".into() } else { c };
                out.push(if c.len() == 1 {
                    format!("if (({v}).{c} < 0.0) {{ discard; }}")
                } else {
                    format!("if (any(({v}).{c} < vec{}f(0.0))) {{ discard; }}", c.len())
                });
            }
            op::TEXBEM | op::TEXBEML => {
                self.uses_bump = true;
                let s = self.src(i.src.first()?);
                let coord = format!(
                    "vec4f({}.xy + mat2x2f(D[kb + {dn}u].xy, D[kb + {dn}u].zw) * ({s}).xy, 0.0, 1.0)",
                    tc(dn)
                );
                let e = self.sample(dn, &coord, false, None);
                out.push(format!("t{dn} = {e};"));
                if i.op == op::TEXBEML {
                    out.push(format!(
                        "t{dn} = vec4f(t{dn}.rgb * saturate(({s}).z * D[kb + {}u].x + D[kb + {}u].y), t{dn}.a);",
                        dn + 8,
                        dn + 8
                    ));
                }
            }
            op::TEXREG2AR | op::TEXREG2GB | op::TEXREG2RGB => {
                let s = self.src(i.src.first()?);
                let c = match i.op {
                    op::TEXREG2AR => format!("vec4f(({s}).wx, 0.0, 1.0)"),
                    op::TEXREG2GB => format!("vec4f(({s}).yz, 0.0, 1.0)"),
                    _ => format!("vec4f(({s}).xyz, 1.0)"),
                };
                let e = self.sample(dn, &c, false, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEXM3X2PAD | op::TEXM3X3PAD => {
                let s = self.src(i.src.first()?);
                let row = self.texm_row.min(2);
                let c = XYZW[row];
                out.push(format!("texm.{c} = dot({}.xyz, ({s}).xyz);", tc(dn)));
                self.texm_regs[row] = dn;
                self.texm_row += 1;
            }
            op::TEXM3X2TEX | op::TEXM3X2DEPTH => {
                let s = self.src(i.src.first()?);
                out.push(format!("texm.y = dot({}.xyz, ({s}).xyz);", tc(dn)));
                self.texm_row = 0;
                if i.op == op::TEXM3X2DEPTH {
                    self.writes_depth = true;
                    out.push(
                        "oDepth = select(saturate(texm.x / texm.y), 1.0, texm.y == 0.0);".into(),
                    );
                } else {
                    let e = self.sample(dn, "vec4f(texm.xy, 0.0, 1.0)", false, None);
                    out.push(format!("t{dn} = {e};"));
                }
            }
            op::TEXM3X3TEX | op::TEXM3X3 | op::TEXM3X3SPEC | op::TEXM3X3VSPEC => {
                let s = self.src(i.src.first()?);
                out.push(format!("texm.z = dot({}.xyz, ({s}).xyz);", tc(dn)));
                let rows = self.texm_regs;
                self.texm_row = 0;
                match i.op {
                    op::TEXM3X3 => out.push(format!("t{dn} = vec4f(texm, 1.0);")),
                    op::TEXM3X3TEX => {
                        let e = self.sample(dn, "vec4f(texm, 1.0)", false, None);
                        out.push(format!("t{dn} = {e};"));
                    }
                    _ => {
                        let eye = if i.op == op::TEXM3X3SPEC {
                            format!("({}).xyz", self.src(i.src.get(1)?))
                        } else {
                            format!("vec3f({}.w, {}.w, {}.w)", tc(rows[0]), tc(rows[1]), tc(dn))
                        };
                        out.push(format!(
                            "{{ let e = {eye}; texm = 2.0 * texm * dot(texm, e) / dot(texm, texm) - e; }}"
                        ));
                        let e = self.sample(dn, "vec4f(texm, 1.0)", false, None);
                        out.push(format!("t{dn} = {e};"));
                    }
                }
            }
            op::TEXDP3TEX => {
                let s = self.src(i.src.first()?);
                let c = format!("vec4f(dot({}.xyz, ({s}).xyz), 0.0, 0.0, 1.0)", tc(dn));
                let e = self.sample(dn, &c, false, None);
                out.push(format!("t{dn} = {e};"));
            }
            op::TEXDP3 => {
                let s = self.src(i.src.first()?);
                out.push(format!("t{dn} = vec4f(dot({}.xyz, ({s}).xyz));", tc(dn)));
            }
            op::TEXDEPTH => {
                self.writes_depth = true;
                out.push(format!(
                    "oDepth = select(saturate(r{dn}.x / r{dn}.y), 1.0, r{dn}.y == 0.0);"
                ));
            }
            _ => return None,
        }
        Some(out)
    }

    // provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_if
    fn flow(&mut self, i: &Ins) -> Option<(String, i32, i32)> {
        Some(match i.op {
            op::IF => {
                // `if b#` or `if p0.c` (the predicate's first selected component, `!` negated).
                // Wine: dlls/wined3d/glsl_shader.c shader_glsl_if (shader_glsl_generate_condition)
                let s = i.src[0];
                let c = if s.reg.ty == reg::PREDICATE {
                    pred_cond(&s, 0)
                } else {
                    self.bool_const(s.reg.num)
                };
                (format!("if ({c}) {{"), 0, 1)
            }
            op::IFC => {
                let (a, b) = (self.src(&i.src[0]), self.src(&i.src[1]));
                (
                    format!("if (({a}).x {} ({b}).x) {{", cmp_op(i.control)),
                    0,
                    1,
                )
            }
            op::ELSE => ("} else {".into(), -1, 1),
            op::ENDIF | op::ENDREP => ("}".into(), -1, 0),
            op::ENDLOOP => {
                let step = self.loops.pop().unwrap_or_else(|| "vec4i(0)".into());
                // aL steps at the end of each pass (a break skips it, as a for's increment).
                self.line(&format!("    aL += ({step}).z;"));
                ("} }".into(), -1, 0)
            }
            op::REP => {
                let c = self.int_const(i.src[0].reg.num);
                self.counter += 1;
                let k = self.counter;
                (
                    format!("for (var rep{k}: i32 = 0; rep{k} < ({c}).x; rep{k}++) {{"),
                    0,
                    1,
                )
            }
            op::LOOP => {
                let c = self.int_const(i.src[1].reg.num);
                self.counter += 1;
                let k = self.counter;
                self.loops.push(c.clone());
                (
                    format!(
                        "{{ aL = ({c}).y; for (var lp{k}: i32 = 0; lp{k} < ({c}).x; lp{k}++) {{"
                    ),
                    0,
                    1,
                )
            }
            op::BREAK => ("break;".into(), 0, 0),
            op::BREAKC => {
                let (a, b) = (self.src(&i.src[0]), self.src(&i.src[1]));
                (
                    format!("if (({a}).x {} ({b}).x) {{ break; }}", cmp_op(i.control)),
                    0,
                    0,
                )
            }
            op::BREAKP => {
                let p = &i.src[0];
                let c = XYZW[p.swizzle[0] as usize];
                let not = if p.modifier == srcmod::NOT { "!" } else { "" };
                (format!("if ({not}p0.{c}) {{ break; }}"), 0, 0)
            }
            _ => return None,
        })
    }

    /// Translate the shader: its main program, the instructions up to its first `ret` or
    /// `label` (subroutines follow it).
    fn run(&mut self) {
        let ins = &self.sh.ins;
        let end = ins
            .iter()
            .position(|i| matches!(i.op, op::RET | op::LABEL))
            .unwrap_or(ins.len());
        self.run_range(0, end, 0);
    }

    /// Subroutine `l#n`'s instructions: from its `label` to its `ret` (or the next label).
    fn label_body(&self, n: u16) -> Option<(usize, usize)> {
        let ins = &self.sh.ins;
        let at = ins
            .iter()
            .position(|i| i.op == op::LABEL && i.src.first().is_some_and(|s| s.reg.num == n))?;
        let end = ins
            .get(at + 1..)
            .unwrap_or_default()
            .iter()
            .position(|i| matches!(i.op, op::RET | op::LABEL))
            .map_or(ins.len(), |e| at + 1 + e);
        Some((at + 1, end))
    }

    // provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_label
    /// A `call` or `callnz` of subroutine `l#n`: its body inlined here (Direct3D 9 nests calls
    /// at most 4 deep and has no recursion; the registers are the caller's, as in Direct3D).
    // Wine: dlls/wined3d/glsl_shader.c shader_glsl_label, shader_glsl_call, shader_glsl_callnz
    // (a GLSL function per label over global registers; inlining is the same program)
    fn call(&mut self, n: u16, depth: u32) {
        if depth >= 8 {
            self.warnings
                .push(format!("call l{n}: nested more than 8 deep, not made"));
            return;
        }
        match self.label_body(n) {
            Some((lo, hi)) => self.run_range(lo, hi, depth + 1),
            None => self.warnings.push(format!("call l{n}: no such label")),
        }
    }

    fn run_range(&mut self, lo: usize, hi: usize, depth: u32) {
        let ins = &self.sh.ins;
        let mut k = lo;
        while k < hi {
            let i = &ins[k];
            match i.op {
                op::NOP | op::DCL | op::DEF | op::DEFI | op::DEFB | op::PHASE => {
                    k += 1;
                    continue;
                }
                op::RET | op::LABEL => break,
                op::CALL => {
                    if let Some(l) = i.src.first() {
                        self.call(l.reg.num, depth);
                    }
                    k += 1;
                    continue;
                }
                op::CALLNZ => {
                    // callnz l#, b# (or p0.c, `!` negated).
                    if let (Some(l), Some(c)) = (i.src.first(), i.src.get(1)) {
                        let cond = if c.reg.ty == reg::PREDICATE {
                            pred_cond(c, 0)
                        } else {
                            self.bool_const(c.reg.num)
                        };
                        self.line(&format!("if ({cond}) {{"));
                        self.indent += 1;
                        self.call(l.reg.num, depth);
                        self.indent -= 1;
                        self.line("}");
                    }
                    k += 1;
                    continue;
                }
                _ => {}
            }
            // Predicated instructions write only where the predicate holds (`masked`). Wine
            // ignores predicates ("Predicates not implemented", dlls/wined3d/shader.c
            // shader_generate_code): this goes beyond it, to what Direct3D does.
            self.pred = i.predicate;
            if let Some((s, pre, post)) = self.flow(i) {
                if i.predicate.is_some() {
                    self.warnings.push(format!(
                        "predicated flow control (opcode {}) runs always",
                        i.op
                    ));
                }
                self.indent = (self.indent as i32 + pre).max(1) as usize;
                self.line(&s);
                self.indent = (self.indent as i32 + post).max(1) as usize;
                k += 1;
                continue;
            }
            // Vertex shaders sample with texldl only (vertex texture fetch, vs_3_0).
            if (self.stage == Stage::Pixel || i.op == op::TEXLDL)
                && let Some(lines) = self.tex(i)
            {
                for l in lines {
                    self.line(&l);
                }
                k += 1;
                continue;
            }
            let pair = ins.get(k + 1).filter(|n| n.coissue).cloned();
            match (self.arith(i), i.dst) {
                (Some(e), Some(d)) => {
                    if let Some((e2, d2)) =
                        pair.as_ref().and_then(|n| Some((self.arith(n)?, n.dst?)))
                    {
                        self.line(&format!("{{ let ci0 = {e}; let ci1 = {e2};"));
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
    }
}
// provenance-end

/// The condition of predicate source `p`'s component for destination component `k`:
/// `p0.<swizzle[k]>`, negated by the NOT modifier.
fn pred_cond(p: &Src, k: usize) -> String {
    let not = if p.modifier == srcmod::NOT { "!" } else { "" };
    format!("{not}p0.{}", XYZW[p.swizzle[k] as usize])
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
        "bitcast<vec4f>(vec4u({:#x}u, {:#x}u, {:#x}u, {:#x}u))",
        v[0], v[1], v[2], v[3]
    )
}

fn new_gen(sh: &Shader, ps_key: PsKey, gl: bool) -> Gen<'_> {
    let mut g = Gen {
        sh,
        gl,
        stage: sh.version.stage,
        ver: sh.version.num(),
        ps_key,
        slot_base: if sh.version.stage == Stage::Vertex {
            VERTEX_SAMPLER_SLOT
        } else {
            0
        },
        pred: None,
        out: String::new(),
        defs: Vec::new(),
        defis: Vec::new(),
        rel_consts: false,
        max_const: 0,
        samplers: 0,
        uses_int: false,
        uses_bool: false,
        uses_bump: false,
        writes_depth: false,
        texm_row: 0,
        texm_regs: [0; 3],
        loops: Vec::new(),
        counter: 0,
        warnings: Vec::new(),
        indent: 1,
    };
    for i in &sh.ins {
        let Some(d) = i.dst else { continue };
        match i.op {
            op::DEF => g.defs.push((d.reg.num, i.values)),
            op::DEFI => g.defis.push((d.reg.num, i.values)),
            _ => {}
        }
    }
    if ps_key.tex_types == [0; 16] {
        for i in &sh.ins {
            if let (op::DCL, Some(d), Some(dc)) = (i.op, i.dst, i.decl)
                && d.reg.ty == reg::SAMPLER
            {
                g.ps_key.tex_types[d.reg.num as usize & 15] = super::glsl::dcl_sampler_type(
                    dc.texture_type as u32,
                    d.reg.num as u32,
                    &ps_key,
                );
            }
        }
    }
    g
}

/// The registers every stage declares (function scope), and the defs.
fn locals(g: &Gen, arr: &str) -> String {
    let mut s = String::new();
    for (n, v) in &g.defs {
        let _ = writeln!(s, "    let {arr}_d{n} = {};", bits4(*v));
    }
    for (n, v) in &g.defis {
        let _ = writeln!(
            s,
            "    let vi_d{n} = vec4i({}, {}, {}, {});",
            v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32
        );
    }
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
            .map(|r| r.num.min(31))
            .collect();
    for n in used {
        let _ = writeln!(s, "    var r{n} = vec4f(0.0);");
    }
    s.push_str(
        "    var a0 = vec4i(0);\n    var aL: i32 = 0;\n    var p0 = vec4<bool>(false);\n    var texm = vec3f(0.0);\n",
    );
    s
}

/// The block layout once the body is known: `header` vec4s first, then bump (pixel shaders
/// using it), the float constants, integers and booleans.
fn layout(g: &Gen, header: u32) -> Layout {
    let consts = if g.rel_consts {
        g.const_count_max()
    } else {
        g.max_const.max(1)
    } as u32;
    let mut at = header;
    let bump = g.uses_bump.then(|| {
        at += 16;
        at - 16
    });
    let c = at;
    at += consts;
    let ints = g.uses_int.then(|| {
        at += 16;
        at - 16
    });
    let bools = g.uses_bool.then(|| {
        at += 1;
        at - 1
    });
    Layout {
        bump,
        c,
        consts,
        ints,
        bools,
        size: at,
    }
}

/// `let`s of the block offsets the body uses, from the stage's base `base`.
fn bases(l: &Layout, base: &str) -> String {
    let mut s = format!("    let cb = {base} + {}u;\n", l.c);
    if let Some(k) = l.bump {
        let _ = writeln!(s, "    let kb = {base} + {k}u;");
    }
    if let Some(i) = l.ints {
        let _ = writeln!(s, "    let ib = {base} + {i}u;");
    }
    if let Some(b) = l.bools {
        let _ = writeln!(s, "    let bb = {base} + {b}u;");
    }
    s
}

fn sm3_varying(usage: u8, index: u8) -> Option<String> {
    match (usage, index) {
        (shader::usage::COLOR, 0 | 1) => Some(format!("d3d_c{index}")),
        (shader::usage::TEXCOORD, 0..=7) => Some(format!("d3d_t{index}")),
        (shader::usage::FOG, 0) => Some("vec4f(d3d_fog)".to_string()),
        _ => None,
    }
}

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

/// The WGSL type of a vertex input of kind `k` (VsKey::kinds).
pub fn input_type(k: u8) -> &'static str {
    match k {
        1 => "vec4u",
        2 => "vec4i",
        _ => "vec4f",
    }
}

/// Translate a vertex shader.
pub fn vertex(sh: &Shader, key: VsKey) -> Result<Translated, String> {
    vertex_conv(sh, key, false)
}

/// The interface between the stages in GL mode: VOUT, the position invariant (passes drawn
/// with different programs over the same geometry must give the same depths: id Tech 4's
/// equal-depth multipass).
pub const VOUT_GL: &str = "struct VOut {
    @invariant @builtin(position) pos: vec4f,
    @location(0) c0: vec4f,
    @location(1) c1: vec4f,
    @location(2) t0: vec4f,
    @location(3) t1: vec4f,
    @location(4) t2: vec4f,
    @location(5) t3: vec4f,
    @location(6) t4: vec4f,
    @location(7) t5: vec4f,
    @location(8) t6: vec4f,
    @location(9) t7: vec4f,
    @location(10) fog: f32,
    @location(11) @interpolate(flat) did: u32,
};
";

/// GL clip space to WebGPU's: z from [-w, w] to [0, w]; `pf` = (x scale, y scale, x offset, y
/// offset) as `d3d_fixup`'s (the GL front end's y flip: (1, -1, 0, 0) draws GL's row 0 at the
/// target's row 0).
pub const GL_POS: &str = "fn gl_pos(p: vec4f, pf: vec4f) -> vec4f {
    return vec4f(p.x * pf.x + p.w * pf.z, p.y * pf.y + p.w * pf.w, (p.z + p.w) * 0.5, p.w);
}
";

/// Translate a vertex shader with GL's conventions (ARB vertex programs): VOUT_GL, `gl_pos`
/// instead of Direct3D's half-pixel fixup; the block's row 0 is gl_pos's `pf`.
pub fn vertex_gl(sh: &Shader, key: VsKey) -> Result<Translated, String> {
    vertex_conv(sh, key, true)
}

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_texldl
fn vertex_conv(sh: &Shader, key: VsKey, gl: bool) -> Result<Translated, String> {
    // Vertex texture fetch: the samplers' types from their dcls (new_gen), fixups from the key.
    // Wine: dlls/wined3d/glsl_shader.c shader_glsl_texldl (vertex samplers after the
    // fragment ones, WINED3D_VERTEX_SAMPLER_OFFSET)
    let mut ps_key = PsKey::default();
    ps_key.fixups[..4].copy_from_slice(&key.fixups);
    let mut g = new_gen(sh, ps_key, gl);
    g.run();
    let body = std::mem::take(&mut g.out);
    let inputs = dcls(sh, reg::INPUT);
    // GL mode: an input without an array reads its current value (glColor, glVertexAttrib...)
    // from the block's header, after gl_pos's row, in register order.
    let missing: Vec<u8> = if gl {
        inputs
            .iter()
            .map(|i| i.0)
            .filter(|&n| key.present & (1 << n) == 0)
            .collect()
    } else {
        Vec::new()
    };
    // The header: the position fixup, GL's missing inputs, then the user clip planes.
    let clip_row = 1 + missing.len() as u32;
    let clip_rows = if key.clip != 0 {
        super::MAX_CLIP_PLANES as u32
    } else {
        0
    };
    let l = layout(&g, clip_row + clip_rows);
    let links = sm3_links(sh);
    let mut s = String::new();
    s.push_str(BINDINGS);
    s.push_str(&vout(
        links.iter().filter(|&&c| c != 0).count(),
        clip_vec4s(key.clip),
        gl,
    ));
    s.push_str(HELPERS);
    s.push_str(if gl { GL_POS } else { FIXUP });
    s.push_str(DID);
    texture_decls_at(
        &mut s,
        g.samplers,
        &g.ps_key.tex_types,
        &g.ps_key.fixups,
        VERTEX_SAMPLER_SLOT as usize,
    );
    s.push_str(
        "@vertex\nfn main(@builtin(instance_index) iid: u32, @builtin(vertex_index) vid: u32",
    );
    for &(n, _, _) in &inputs {
        if key.present & (1 << n) != 0 {
            let _ = write!(
                s,
                ", @location({n}) vs_in{n}: {}",
                input_type(key.kinds[n as usize & 15])
            );
        }
    }
    s.push_str(") -> VOut {\n    let did = d3d_did(iid, vid);\n    let vb = HD[did].x;\n");
    s.push_str(&bases(&l, "vb"));
    for &(n, _, _) in &inputs {
        if key.present & (1 << n) == 0 {
            match missing.iter().position(|&m| m == n) {
                Some(k) => {
                    let _ = writeln!(s, "    var v{n} = D[vb + {}u];", 1 + k);
                }
                None => {
                    let _ = writeln!(s, "    var v{n} = vec4f(0.0, 0.0, 0.0, 1.0);");
                }
            }
            continue;
        }
        let sw = if key.color_inputs & (1 << n) != 0 {
            ".zyxw"
        } else {
            ""
        };
        let _ = writeln!(s, "    var v{n} = vec4f(vs_in{n}){sw};");
    }
    s.push_str(&locals(&g, "vc"));
    let sm3 = sh.version.major >= 3;
    for n in 0..if sm3 { 12 } else { 8 } {
        let w = if sm3 { "0.0" } else { "1.0" };
        let _ = writeln!(s, "    var oT{n} = vec4f(0.0, 0.0, 0.0, {w});");
    }
    s.push_str("    var oPos = vec4f(0.0, 0.0, 0.0, 1.0);\n    var oFog = vec4f(0.0);\n    var oPts = vec4f(1.0);\n    var oD0 = vec4f(1.0);\n    var oD1 = vec4f(0.0);\n");
    s.push_str(&body);
    s.push_str("    var o: VOut;\n    o.did = did;\n");
    if sm3 {
        s.push_str("    o.c0 = vec4f(1.0);\n    o.c1 = vec4f(0.0);\n");
        for n in 0..8 {
            let _ = writeln!(s, "    o.t{n} = vec4f(0.0, 0.0, 0.0, 1.0);");
        }
        s.push_str("    o.fog = 0.0;\n");
        for (r, u, i) in dcls(sh, reg::TEXCRDOUT) {
            match (u, i) {
                (shader::usage::POSITION, 0) => {
                    let _ = writeln!(s, "    oPos = oT{r};");
                }
                (shader::usage::FOG, 0) => {
                    let _ = writeln!(s, "    o.fog = oT{r}.x;");
                }
                (shader::usage::PSIZE, _) => {}
                (shader::usage::COLOR, 0 | 1) => {
                    let _ = writeln!(s, "    o.c{i} = oT{r};");
                }
                (shader::usage::TEXCOORD, 0..=7) => {
                    let _ = writeln!(s, "    o.t{i} = oT{r};");
                }
                _ => match links.iter().position(|&c| c == link_code(u, i)) {
                    Some(k) => {
                        let _ = writeln!(s, "    o.g{k} = oT{r};");
                    }
                    None => g.warnings.push(format!(
                        "vs_3_0 output o{r}: usage {u} index {i}: more than {LINKS} extra \
                         interpolators, dropped"
                    )),
                },
            }
        }
    } else {
        s.push_str("    o.c0 = saturate(oD0);\n    o.c1 = saturate(oD1);\n");
        for n in 0..8 {
            let _ = writeln!(s, "    o.t{n} = oT{n};");
        }
        // provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_vs_epilogue (8149-8156)
        // No oFog write: the specular alpha is the fog factor (glsl.rs vertex, same rule).
        let writes_fog = sh.ins.iter().any(|i| {
            i.dst
                .is_some_and(|d| d.reg.ty == reg::RASTOUT && d.reg.num == 1)
        });
        if writes_fog {
            s.push_str("    o.fog = oFog.x;\n");
        } else {
            s.push_str("    o.fog = o.c1.w;\n");
        }
    }
    s.push_str(&clip_distances(key.clip, "oPos", |n| {
        format!("D[vb + {}u]", clip_row + n)
    }));
    if gl {
        s.push_str("    o.pos = gl_pos(oPos, D[vb]);\n    return o;\n}\n");
    } else {
        s.push_str("    o.pos = d3d_fixup(oPos, D[vb]);\n    return o;\n}\n");
    }
    for w in &g.warnings {
        log::warn!("d3d9 vs translation (WGSL): {w}");
    }
    Ok(Translated {
        wgsl: s,
        inputs,
        layout: l,
        samplers: g.samplers,
        outputs: 0,
        links,
    })
}

/// The WGSL declarations of the textures in `samplers` with types `tex_types` (0 2D, 1 cube,
/// 2 volume).
pub fn texture_decls(s: &mut String, samplers: u16, tex_types: &[u8; 16], fixups: &[u8; 16]) {
    texture_decls_at(s, samplers, tex_types, fixups, 0);
}

/// texture_decls for samplers whose slot 0 is `base` (VERTEX_SAMPLER_SLOT for a vertex stage).
fn texture_decls_at(
    s: &mut String,
    samplers: u16,
    tex_types: &[u8; 16],
    fixups: &[u8; 16],
    base: usize,
) {
    for n in 0..16 {
        if samplers & (1 << n) != 0 {
            let t = match tex_types[n] {
                1 => "texture_cube<f32>",
                2 => "texture_3d<f32>",
                _ if fixups[n] & ARRAYED != 0 => "texture_2d_array<f32>",
                _ => "texture_2d<f32>",
            };
            let slot = base + n;
            let _ = writeln!(
                s,
                "@group(1) @binding({}) var T{slot}: {t};\n@group(1) @binding({}) var S{slot}: sampler;",
                2 * slot,
                2 * slot + 1
            );
        }
    }
}

/// Translate a pixel shader.
pub fn pixel(sh: &Shader, key: PsKey) -> Result<Translated, String> {
    pixel_conv(sh, key, false)
}

/// Translate a pixel shader with GL's conventions (ARB fragment programs): VOUT_GL, and
/// fragment.position (vPos) as the fragment's position.
pub fn pixel_gl(sh: &Shader, key: PsKey) -> Result<Translated, String> {
    pixel_conv(sh, key, true)
}

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_ps_epilogue
fn pixel_conv(sh: &Shader, key: PsKey, gl: bool) -> Result<Translated, String> {
    let mut g = new_gen(sh, key, gl);
    g.run();
    let body = std::mem::take(&mut g.out);
    let l = layout(&g, PS_HEADER);
    let mut s = String::from("diagnostic(off, derivative_uniformity);\n");
    s.push_str(BINDINGS);
    // The vertex shader's extra interpolators (shader model 3).
    let links = if sh.version.major >= 3 {
        key.links
    } else {
        [0; LINKS]
    };
    s.push_str(&vout(
        links.iter().filter(|&&c| c != 0).count(),
        key.clip as usize,
        gl,
    ));
    s.push_str(HELPERS);
    texture_decls(&mut s, g.samplers, &g.ps_key.tex_types, &g.ps_key.fixups);
    let depth = g.writes_depth;
    // Multiple render targets: oCn at @location(n), for the outputs written (the pipeline
    // masks the targets the shader leaves alone, as WebGPU requires).
    // Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ps_epilogue (color_out[i])
    let outputs = if sh.version.major >= 2 {
        color_outputs(sh)
    } else {
        1
    };
    let fstruct = depth || outputs != 1;
    if fstruct {
        s.push_str("struct FOut { @location(0) c: vec4f");
        for n in 1..4 {
            if outputs & (1 << n) != 0 {
                let _ = write!(s, ", @location({n}) c{n}: vec4f");
            }
        }
        if depth {
            s.push_str(", @builtin(frag_depth) d: f32");
        }
        s.push_str(" };\n");
    }
    s.push_str("@fragment\nfn main(vin: VOut, @builtin(front_facing) ff: bool) -> ");
    s.push_str(if fstruct {
        "FOut {\n"
    } else {
        "@location(0) vec4f {\n"
    });
    s.push_str("    let pb = HD[vin.did].y;\n");
    s.push_str(&clip_discard(key.clip));
    s.push_str(&bases(&l, "pb"));
    s.push_str(PS_INPUTS);
    s.push_str(&locals(&g, "pc"));
    let sm3 = sh.version.major >= 3;
    for n in 0..if sm3 { 10 } else { 2 } {
        let _ = writeln!(s, "    var v{n} = vec4f(0.0);");
    }
    for n in 0..8 {
        let _ = writeln!(s, "    var t{n} = vec4f(0.0);");
    }
    s.push_str("    var oC0 = vec4f(0.0);\n    var oC1 = vec4f(0.0);\n    var oC2 = vec4f(0.0);\n    var oC3 = vec4f(0.0);\n    var oDepth: f32 = 0.0;\n");
    if sm3 {
        for (r, u, i) in dcls(sh, reg::INPUT) {
            let v = sm3_varying(u, i).or_else(|| {
                links
                    .iter()
                    .position(|&c| c == link_code(u, i))
                    .map(|k| format!("vin.g{k}"))
            });
            match v {
                Some(v) => {
                    let _ = writeln!(s, "    v{r} = {v};");
                }
                // Not written by the vertex shader: undefined in Direct3D, 0 here.
                None => g.warnings.push(format!(
                    "ps_3_0 input v{r}: usage {u} index {i} not written by the vertex shader"
                )),
            }
        }
    } else {
        s.push_str("    v0 = d3d_c0;\n    v1 = d3d_c1;\n");
    }
    s.push_str(&body);
    let result = if sh.version.major >= 2 { "oC0" } else { "r0" };
    let _ = writeln!(s, "    var c = {result};");
    // Fog and the alpha test go by oC0 (the alpha test discards the pixel in every target).
    frag_epilogue(&mut s, key.common, "c");
    if fstruct {
        s.push_str("    var o: FOut;\n    o.c = c;\n");
        for n in 1..4 {
            if outputs & (1 << n) != 0 {
                let _ = writeln!(s, "    o.c{n} = oC{n};");
            }
        }
        if depth {
            s.push_str("    o.d = oDepth;\n");
        }
        s.push_str("    return o;\n}\n");
    } else {
        s.push_str("    return c;\n}\n");
    }
    for w in &g.warnings {
        log::warn!("d3d9 ps translation (WGSL): {w}");
    }
    Ok(Translated {
        wgsl: s,
        inputs: Vec::new(),
        layout: l,
        samplers: g.samplers,
        outputs,
        links: [0; LINKS],
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::glsl::tests::{ps11, vs11};
    use super::super::shader;
    use super::super::shader::parse;
    use super::*;

    /// THESEUS_WGSL_OUT=<dir>: write the translations for checking with a WGSL validator.
    fn save(name: &str, s: &str) {
        if let Ok(dir) = envvar::var("THESEUS_WGSL_OUT") {
            std::fs::write(format!("{dir}/{name}.wgsl"), s).unwrap();
        }
    }

    /// THESEUS_FX_DIR=<dir of compiled effects (.fxo)> [THESEUS_D3D9_DUMP_DIR=<vs-/ps-*.bin>]
    /// THESEUS_WGSL_OUT=<dir>: translate every shader in them (with a few state keys) for a
    /// WGSL validator. Does nothing without THESEUS_FX_DIR.
    #[test]
    fn corpus() {
        use crate::d3dx9_27::fx::{Effect, PT_PIXELSHADER, PT_VERTEXSHADER};
        let Ok(dir) = envvar::var("THESEUS_FX_DIR") else {
            return;
        };
        let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = e.path();
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(fx) = Effect::parse(&bytes) else {
                eprintln!("{}: not an effect", path.display());
                continue;
            };
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            for (k, o) in fx.objects.iter().enumerate() {
                let Some(p) = o.param else { continue };
                if o.data.len() >= 4 && matches!(fx.params[p].ty, PT_VERTEXSHADER | PT_PIXELSHADER)
                {
                    blobs.push((format!("{stem}-{k}"), o.data.clone()));
                }
            }
        }
        if let Ok(d) = envvar::var("THESEUS_D3D9_DUMP_DIR") {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let path = e.path();
                blobs.push((
                    path.file_stem().unwrap().to_string_lossy().to_string(),
                    std::fs::read(&path).unwrap(),
                ));
            }
        }
        let (mut n, mut failed) = (0, 0);
        for (name, blob) in &blobs {
            let Ok(sh) = parse(&shader::tokens(blob)) else {
                failed += 1;
                continue;
            };
            n += 1;
            match sh.version.stage {
                Stage::Vertex => {
                    let mut key = VsKey {
                        present: 0xffff,
                        color_inputs: 0,
                        kinds: [0; 16],
                        fixups: [0; 4],
                        clip: 0,
                    };
                    save(&format!("{name}-vs"), &vertex(&sh, key).unwrap().wgsl);
                    key.present = 1;
                    key.kinds[1] = 1;
                    key.color_inputs = 4;
                    save(&format!("{name}-vs2"), &vertex(&sh, key).unwrap().wgsl);
                }
                Stage::Pixel => {
                    let mut key = PsKey::default();
                    save(&format!("{name}-ps"), &pixel(&sh, key).unwrap().wgsl);
                    key.common.alpha_func = 5;
                    key.common.fog = 4;
                    key.fixups = [6; 16];
                    save(&format!("{name}-ps2"), &pixel(&sh, key).unwrap().wgsl);
                }
            }
        }
        eprintln!("corpus: {n} shaders translated, {failed} didn't parse");
    }

    /// Hand-assembled shader bytecode for the tests.
    #[allow(dead_code)]
    pub(crate) mod asm {
        /// A destination register token: type, number, write mask.
        pub fn dst(ty: u8, num: u32, mask: u32) -> u32 {
            let ty = ty as u32;
            0x8000_0000 | num | (ty & 7) << 28 | (ty >> 3) << 11 | mask << 16
        }
        /// A source register token: type, number, swizzle (0xe4 = xyzw), modifier.
        pub fn src_m(ty: u8, num: u32, swz: u32, m: u32) -> u32 {
            let ty = ty as u32;
            0x8000_0000 | num | (ty & 7) << 28 | (ty >> 3) << 11 | swz << 16 | m << 24
        }
        pub fn src(ty: u8, num: u32) -> u32 {
            src_m(ty, num, 0xe4, 0)
        }
        /// An instruction (shader model 2+: its length counted) with its operands.
        pub fn ins(op: u16, control: u32, ops: &[u32]) -> Vec<u32> {
            let mut v = vec![op as u32 | control << 16 | (ops.len() as u32) << 24];
            v.extend_from_slice(ops);
            v
        }
        /// The same, predicated by `pred` (a predicate source token), placed after the
        /// destination.
        pub fn pins(op: u16, pred: u32, ops: &[u32]) -> Vec<u32> {
            let mut v = vec![
                op as u32 | (ops.len() as u32 + 1) << 24 | 1 << 28,
                ops[0],
                pred,
            ];
            v.extend_from_slice(&ops[1..]);
            v
        }
        /// dcl of register `d` with usage and index (samplers: the texture type as usage).
        pub fn dcl(usage: u32, index: u32, d: u32) -> Vec<u32> {
            ins(31, 0, &[0x8000_0000 | usage | index << 16, d])
        }
        pub fn dcl_sampler(ty: u32, n: u32) -> Vec<u32> {
            ins(31, 0, &[0x8000_0000 | ty << 27, dst(10, n, 15)])
        }
        /// A whole shader: version token, instructions, end.
        pub fn shader(version: u32, body: &[Vec<u32>]) -> Vec<u32> {
            let mut v = vec![version];
            for i in body {
                v.extend_from_slice(i);
            }
            v.push(0xffff);
            v
        }
    }

    /// The WGSL as naga parses and validates it.
    pub(crate) fn validate(w: &str) {
        let m = naga::front::wgsl::parse_str(w)
            .unwrap_or_else(|e| panic!("{}\n{w}", e.emit_to_string(w)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)
        .unwrap_or_else(|e| panic!("{}\n{w}", e.emit_to_string(w)));
    }

    const PS3: u32 = 0xffff_0300;

    /// A pixel shader writing oC0, oC1 and oC3 returns them at locations 0, 1 and 3 (and
    /// leaves location 2 out, for the pipeline to mask).
    #[test]
    fn mrt_outputs() {
        use asm::*;
        let sh = shader(
            PS3,
            &[
                dcl(5, 0, dst(reg::INPUT, 0, 15)),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 0, 15), src(reg::INPUT, 0)]),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 1, 15), src(reg::INPUT, 0)]),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 3, 3), src(reg::INPUT, 0)]),
            ],
        );
        let sh = parse(&sh).unwrap();
        assert_eq!(color_outputs(&sh), 0b1011);
        let t = pixel(&sh, PsKey::default()).unwrap();
        validate(&t.wgsl);
        assert_eq!(t.outputs, 0b1011);
        let g = &t.wgsl;
        assert!(
            g.contains("@location(1) c1: vec4f, @location(3) c3: vec4f"),
            "{g}"
        );
        assert!(!g.contains("@location(2) c2"), "{g}");
        assert!(g.contains("o.c3 = oC3;"), "{g}");
        // One output: the plain return, as before.
        let one = parse(&shader(
            PS3,
            &[ins(
                op::MOV,
                0,
                &[dst(reg::COLOROUT, 0, 15), src(reg::CONST, 0)],
            )],
        ))
        .unwrap();
        let t = pixel(&one, PsKey::default()).unwrap();
        validate(&t.wgsl);
        assert_eq!(t.outputs, 1);
        assert!(t.wgsl.contains("-> @location(0) vec4f {"), "{}", t.wgsl);
    }

    const VS3: u32 = 0xfffe_0300;

    /// vs_3_0's texldl (vertex texture fetch) samples vertex sampler N as T<16 + N> in group 1
    /// at binding 2 (16 + N), with the texture's fixup.
    #[test]
    fn vertex_texldl() {
        use asm::*;
        let sh = parse(&shader(
            VS3,
            &[
                dcl(0, 0, dst(reg::INPUT, 0, 15)),
                dcl(0, 0, dst(reg::TEXCRDOUT, 0, 15)),
                dcl_sampler(2, 1),
                ins(
                    op::TEXLDL,
                    0,
                    &[
                        dst(reg::TEMP, 0, 15),
                        src(reg::INPUT, 0),
                        src(reg::SAMPLER, 1),
                    ],
                ),
                ins(
                    op::ADD,
                    0,
                    &[
                        dst(reg::TEXCRDOUT, 0, 15),
                        src(reg::INPUT, 0),
                        src(reg::TEMP, 0),
                    ],
                ),
            ],
        ))
        .unwrap();
        let key = VsKey {
            present: 1,
            fixups: [0, 1, 0, 0],
            ..Default::default()
        };
        let t = vertex(&sh, key).unwrap();
        validate(&t.wgsl);
        let g = &t.wgsl;
        assert_eq!(t.samplers, 0b10);
        assert!(
            g.contains("@group(1) @binding(34) var T17: texture_2d<f32>;"),
            "{g}"
        );
        assert!(
            g.contains("@group(1) @binding(35) var S17: sampler;"),
            "{g}"
        );
        assert!(
            g.contains("textureSampleLevel(T17, S17, (v0).xy, (v0).w)"),
            "{g}"
        );
        assert!(!g.contains("not translated"), "{g}");
    }

    /// The device's sampler numbers: pixel 0-15, D3DVERTEXTEXTURESAMPLER0-3 at 16-19 (also
    /// reachable as 16-19, as in wined3d), others (D3DDMAPSAMPLER) ignored.
    #[test]
    fn sampler_indices() {
        use super::super::sampler_index;
        assert_eq!(sampler_index(0), Some(0));
        assert_eq!(sampler_index(15), Some(15));
        assert_eq!(sampler_index(257), Some(16));
        assert_eq!(sampler_index(260), Some(19));
        assert_eq!(sampler_index(19), Some(19));
        assert_eq!(sampler_index(256), None);
        assert_eq!(sampler_index(20), None);
        assert_eq!(sampler_index(261), None);
    }

    /// `if p0.y` tests the predicate, not b0; `if b3` the boolean constant.
    #[test]
    fn if_predicate() {
        use asm::*;
        let sh = parse(&shader(
            PS3,
            &[
                ins(
                    op::SETP,
                    2, // ==
                    &[
                        dst(reg::PREDICATE, 0, 15),
                        src(reg::CONST, 0),
                        src(reg::CONST, 1),
                    ],
                ),
                ins(op::IF, 0, &[src_m(reg::PREDICATE, 0, 0x55, 13)]), // !p0.y
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 0, 15), src(reg::CONST, 2)]),
                ins(op::ENDIF, 0, &[]),
                ins(op::IF, 0, &[src(reg::CONSTBOOL, 3)]),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 0, 15), src(reg::CONST, 3)]),
                ins(op::ENDIF, 0, &[]),
            ],
        ))
        .unwrap();
        let t = pixel(&sh, PsKey::default()).unwrap();
        validate(&t.wgsl);
        let g = &t.wgsl;
        assert!(g.contains("if (!p0.y) {"), "{g}");
        assert!(g.contains("& 8u) != 0u)) {"), "{g}");
    }

    /// texldd samples with the given gradients (textureSampleGrad), cube maps in three
    /// dimensions; the sampler's swizzle applies to the result.
    #[test]
    fn texldd() {
        use asm::*;
        let sh = parse(&shader(
            PS3,
            &[
                dcl(5, 0, dst(reg::INPUT, 0, 15)),
                dcl_sampler(2, 0),
                dcl_sampler(3, 1),
                ins(
                    op::TEXLDD,
                    0,
                    &[
                        dst(reg::TEMP, 0, 15),
                        src(reg::INPUT, 0),
                        src(reg::SAMPLER, 0),
                        src(reg::CONST, 0),
                        src(reg::CONST, 1),
                    ],
                ),
                ins(
                    op::TEXLDD,
                    0,
                    &[
                        dst(reg::TEMP, 1, 15),
                        src(reg::INPUT, 0),
                        src_m(reg::SAMPLER, 1, 0x1b, 0), // .wzyx
                        src(reg::CONST, 0),
                        src(reg::CONST, 1),
                    ],
                ),
                ins(
                    op::ADD,
                    0,
                    &[
                        dst(reg::COLOROUT, 0, 15),
                        src(reg::TEMP, 0),
                        src(reg::TEMP, 1),
                    ],
                ),
            ],
        ))
        .unwrap();
        let t = pixel(&sh, PsKey::default()).unwrap();
        validate(&t.wgsl);
        let g = &t.wgsl;
        assert!(
            g.contains("textureSampleGrad(T0, S0, (v0).xy, (D[cb + 0u]).xy, (D[cb + 1u]).xy)"),
            "{g}"
        );
        assert!(
            g.contains("textureSampleGrad(T1, S1, (v0).xyz, (D[cb + 0u]).xyz"),
            "{g}"
        );
        assert!(g.contains(").wzyx);"), "{g}");
        assert!(!g.contains("not translated"), "{g}");
    }

    /// `(p0.x) mov r0.xy, c0` writes each component where the predicate's matching component
    /// holds; `(!p0.zyxw)` swizzles and negates per component.
    #[test]
    fn predicated_write() {
        use asm::*;
        let sh = parse(&shader(
            PS3,
            &[
                ins(
                    op::SETP,
                    4, // <
                    &[
                        dst(reg::PREDICATE, 0, 15),
                        src(reg::CONST, 0),
                        src(reg::CONST, 1),
                    ],
                ),
                pins(
                    op::MOV,
                    src_m(reg::PREDICATE, 0, 0x00, 0),
                    &[dst(reg::TEMP, 0, 3), src(reg::CONST, 2)],
                ),
                pins(
                    op::MOV,
                    src_m(reg::PREDICATE, 0, 0xc6, 13), // !p0.zyxw
                    &[dst(reg::TEMP, 0, 15), src(reg::CONST, 3)],
                ),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 0, 15), src(reg::TEMP, 0)]),
            ],
        ))
        .unwrap();
        let t = pixel(&sh, PsKey::default()).unwrap();
        validate(&t.wgsl);
        let g = &t.wgsl;
        assert!(
            g.contains("if (p0.x) { r0.x = w_.x; } if (p0.x) { r0.y = w_.y; } }"),
            "{g}"
        );
        assert!(g.contains("if (!p0.z) { r0.x = w_.x; } if (!p0.y) { r0.y = w_.y; } if (!p0.x) { r0.z = w_.z; } if (!p0.w) { r0.w = w_.w; }"), "{g}");
        // Unpredicated writes stay plain.
        assert!(g.contains("oC0 = (r0);"), "{g}");
    }

    /// call and callnz run their label's body there; the bodies after main's ret don't run
    /// as part of main.
    #[test]
    fn subroutines() {
        use asm::*;
        let label = |n| src(reg::LABEL, n);
        let sh = parse(&shader(
            PS3,
            &[
                ins(op::CALL, 0, &[label(0)]),
                ins(op::CALLNZ, 0, &[label(1), src(reg::CONSTBOOL, 2)]),
                ins(op::MOV, 0, &[dst(reg::COLOROUT, 0, 15), src(reg::TEMP, 0)]),
                ins(op::RET, 0, &[]),
                ins(op::LABEL, 0, &[label(0)]),
                ins(op::MOV, 0, &[dst(reg::TEMP, 0, 15), src(reg::CONST, 7)]),
                ins(op::RET, 0, &[]),
                ins(op::LABEL, 0, &[label(1)]),
                ins(
                    op::ADD,
                    0,
                    &[dst(reg::TEMP, 0, 15), src(reg::TEMP, 0), src(reg::CONST, 8)],
                ),
                ins(op::CALL, 0, &[label(0)]),
                ins(op::RET, 0, &[]),
            ],
        ))
        .unwrap();
        let t = pixel(&sh, PsKey::default()).unwrap();
        validate(&t.wgsl);
        let g = &t.wgsl;
        // l0 runs twice: called from main and from l1, never as main's tail.
        assert_eq!(g.matches("r0 = (D[cb + 7u]);").count(), 2, "{g}");
        assert!(g.contains("& 4u) != 0u)) {"), "{g}");
        let body = &g[g.find("& 4u) != 0u)) {").unwrap()..];
        assert!(
            body.find("r0 = (r0 + D[cb + 8u]);").unwrap() < body.find("oC0 = (r0);").unwrap(),
            "{g}"
        );
        // Main's output comes after the calls and before nothing else of the labels.
        let tail = &g[g.find("oC0 = (r0);").unwrap()..];
        assert!(!tail.contains("D[cb + 7u]"), "{g}");
        assert!(!g.contains("subroutines"), "{g}");
    }

    /// Shader model 3 links by semantic: a vs_3_0 writing NORMAL0 and TEXCOORD8 passes them
    /// in g0 and g1, and a ps_3_0 reading them (in other registers) finds them there; the two
    /// halves declare the same interface.
    #[test]
    fn sm3_semantic_links() {
        use asm::*;
        let vs = parse(&shader(
            VS3,
            &[
                dcl(0, 0, dst(reg::INPUT, 0, 15)),
                dcl(0, 0, dst(reg::TEXCRDOUT, 0, 15)),
                dcl(3, 0, dst(reg::TEXCRDOUT, 1, 15)), // NORMAL0
                dcl(5, 8, dst(reg::TEXCRDOUT, 2, 15)), // TEXCOORD8
                dcl(5, 0, dst(reg::TEXCRDOUT, 3, 15)), // TEXCOORD0
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 0, 15), src(reg::INPUT, 0)],
                ),
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 1, 15), src(reg::CONST, 1)],
                ),
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 2, 15), src(reg::CONST, 2)],
                ),
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 3, 15), src(reg::CONST, 3)],
                ),
            ],
        ))
        .unwrap();
        let vt = vertex(
            &vs,
            VsKey {
                present: 1,
                ..Default::default()
            },
        )
        .unwrap();
        validate(&vt.wgsl);
        assert_eq!(vt.links, [link_code(3, 0), link_code(5, 8), 0]);
        let g = &vt.wgsl;
        assert!(
            g.contains("@location(12) g0: vec4f,\n    @location(13) g1: vec4f,\n};"),
            "{g}"
        );
        assert!(
            g.contains("o.g0 = oT1;") && g.contains("o.g1 = oT2;") && g.contains("o.t0 = oT3;"),
            "{g}"
        );
        assert!(!g.contains("has no varying"), "{g}");

        let ps = parse(&shader(
            PS3,
            &[
                dcl(5, 8, dst(reg::INPUT, 0, 15)), // TEXCOORD8
                dcl(3, 0, dst(reg::INPUT, 4, 15)), // NORMAL0
                ins(
                    op::ADD,
                    0,
                    &[
                        dst(reg::COLOROUT, 0, 15),
                        src(reg::INPUT, 0),
                        src(reg::INPUT, 4),
                    ],
                ),
            ],
        ))
        .unwrap();
        let key = PsKey {
            links: vt.links,
            ..Default::default()
        };
        let pt = pixel(&ps, key).unwrap();
        validate(&pt.wgsl);
        let g = &pt.wgsl;
        assert!(
            g.contains("v0 = vin.g1;") && g.contains("v4 = vin.g0;"),
            "{g}"
        );
        // The same struct on both sides.
        let st = |w: &str| {
            w[w.find("struct VOut").unwrap()..]
                .split("};")
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(st(&vt.wgsl), st(&pt.wgsl));
        // No extra interpolators: VOUT as it was.
        let plain = pixel(&ps, PsKey::default()).unwrap();
        assert!(!plain.wgsl.contains("g0"), "{}", plain.wgsl);
    }

    /// User clip planes: the vertex stage writes the enabled planes' distances from oPos (the
    /// planes after the position fixup in its block, a disabled one 1.0), the pixel stage
    /// discards where one is negative; both declare the same interface.
    #[test]
    fn user_clip_planes() {
        use asm::*;
        let vs = parse(&shader(
            VS3,
            &[
                dcl(0, 0, dst(reg::INPUT, 0, 15)),
                dcl(0, 0, dst(reg::TEXCRDOUT, 0, 15)),
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 0, 15), src(reg::INPUT, 0)],
                ),
                ins(op::MOV, 0, &[dst(reg::TEXCRDOUT, 0, 1), src(reg::CONST, 0)]),
            ],
        ))
        .unwrap();
        let key = VsKey {
            present: 1,
            clip: 0b10_0001,
            ..Default::default()
        };
        let vt = vertex(&vs, key).unwrap();
        validate(&vt.wgsl);
        let g = &vt.wgsl;
        assert!(
            g.contains("o.cd0 = vec4f(dot(D[vb + 1u], oPos), 1.0, 1.0, 1.0);"),
            "{g}"
        );
        assert!(
            g.contains("o.cd1 = vec4f(1.0, dot(D[vb + 6u], oPos), 1.0, 1.0);"),
            "{g}"
        );
        // The constants come after the 6 plane rows.
        assert_eq!(vt.layout.c, 7);
        assert!(g.contains("let cb = vb + 7u;"), "{g}");
        let ps = parse(&shader(
            PS3,
            &[ins(
                op::MOV,
                0,
                &[dst(reg::COLOROUT, 0, 15), src(reg::CONST, 0)],
            )],
        ))
        .unwrap();
        let pt = pixel(
            &ps,
            PsKey {
                clip: 2,
                ..Default::default()
            },
        )
        .unwrap();
        validate(&pt.wgsl);
        assert!(
            pt.wgsl
                .contains("if (any(vin.cd1 < vec4f(0.0))) { discard; }"),
            "{}",
            pt.wgsl
        );
        let st = |w: &str| {
            w[w.find("struct VOut").unwrap()..]
                .split("};")
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(st(&vt.wgsl), st(&pt.wgsl));
        // Without planes: as before.
        let plain = vertex(
            &vs,
            VsKey {
                present: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!plain.wgsl.contains("cd0"));
        assert_eq!(plain.layout.c, 1);
    }

    /// A vs_3_0 with two links and a clip plane, drawn with a ps_2_0 (which reads no links):
    /// both put the clip distance at location 14, not after the links.
    #[test]
    fn clip_distance_location_fixed() {
        use asm::*;
        let vs = parse(&shader(
            VS3,
            &[
                dcl(0, 0, dst(reg::INPUT, 0, 15)),
                dcl(0, 0, dst(reg::TEXCRDOUT, 0, 15)),
                dcl(3, 0, dst(reg::TEXCRDOUT, 1, 15)),
                dcl(5, 9, dst(reg::TEXCRDOUT, 2, 15)),
                ins(
                    op::MOV,
                    0,
                    &[dst(reg::TEXCRDOUT, 0, 15), src(reg::INPUT, 0)],
                ),
            ],
        ))
        .unwrap();
        let vt = vertex(
            &vs,
            VsKey {
                present: 1,
                clip: 1,
                ..Default::default()
            },
        )
        .unwrap();
        validate(&vt.wgsl);
        assert!(
            vt.wgsl
                .contains("@location(13) g1: vec4f,\n    @location(14) cd0: vec4f,"),
            "{}",
            vt.wgsl
        );
        let ps = parse(&shader(
            0xffff_0200,
            &[ins(
                op::MOV,
                0,
                &[dst(reg::COLOROUT, 0, 15), src(reg::CONST, 0)],
            )],
        ))
        .unwrap();
        let pt = pixel(
            &ps,
            PsKey {
                clip: 1,
                ..Default::default()
            },
        )
        .unwrap();
        validate(&pt.wgsl);
        assert!(pt.wgsl.contains("@location(14) cd0: vec4f,"), "{}", pt.wgsl);
        let f = super::super::ffp_wgsl::fragment(&super::super::ffp::PsKey {
            clip: 1,
            ..Default::default()
        });
        assert!(f.contains("@location(14) cd0: vec4f,"), "{f}");
    }

    #[test]
    fn vs_1_1_wgsl() {
        let sh = parse(&vs11()).unwrap();
        let key = VsKey {
            color_inputs: 2,
            present: 7,
            ..Default::default()
        };
        let t = vertex(&sh, key).unwrap();
        save("vs11", &t.wgsl);
        let g = &t.wgsl;
        assert!(g.contains("var v1 = vec4f(vs_in1).zyxw;"), "{g}");
        assert!(g.contains("D[cb + u32(clamp(a0.x + 5, 0, 255))]"), "{g}");
        assert!(
            g.contains("{ let w_ = vec4i(floor(D[cb + 4u].xxxx)); a0.x = w_.x; }"),
            "{g}"
        );
        assert_eq!(t.layout.consts, 256);
        assert_eq!(t.layout.size, 257);
    }

    #[test]
    fn ps_1_1_wgsl() {
        let sh = parse(&ps11()).unwrap();
        let mut key = PsKey::default();
        key.tex_types[1] = 1;
        key.fixups[0] = 1;
        key.common.alpha_func = 5;
        let t = pixel(&sh, key).unwrap();
        save("ps11", &t.wgsl);
        let g = &t.wgsl;
        assert!(g.contains("var T1: texture_cube<f32>;"), "{g}");
        assert!(
            g.contains("t1 = textureSample(T1, S1, (d3d_t1).xyz);"),
            "{g}"
        );
        assert!(g.contains("if (!(a > ar)) { discard; }"), "{g}");
        assert_eq!(t.samplers, 3);
        assert_eq!(t.layout.c, PS_HEADER);
    }
}
