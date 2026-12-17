// SPDX-License-Identifier: Apache-2.0
// provenance: clean
// Issue 1945: written from Microsoft d3dx9_34's observed output (deusex-web
// tools/wineprobe/d3dx9_disasm.ms-d3dx9_34.txt) and the D3D9 bytecode format (opcode, register
// type and usage numbers are ABI facts).

//! D3DXDisassembleShader: the text Microsoft's d3dx9 writes for a vs_1_1, vs_2_0, vs_2_x,
//! vs_3_0, ps_2_0, ps_2_x or ps_3_0 shader, byte for byte as d3dx9_34 (Crysis's) writes it:
//! the constant table header of a compiled shader, the instructions (blocks indented two spaces
//! a level) and "approximately N instruction slots used", which Crysis's renderer parses for its
//! shader instruction counts.
//!
//! Wine forwards it to d3dcompiler's D3DDisassemble (vkd3d-shader's d3d_asm.c), whose text
//! differs from Microsoft's (no slot count, other spacing); Microsoft's is followed here, as the
//! project's oracle rule says. Not done (faked!): colorcode's HTML (plain text instead); ps_1_x,
//! other versions and non-shader version tokens (refused, E_NOTIMPL, before the shader is walked);
//! register types outside D3DSHADER_PARAM_REGISTER_TYPE (E_NOTIMPL); a constant table whose
//! declarations outgrow HEADER_BUDGET (D3DXERR_INVALIDDATA). Constant and member names are
//! written as their bytes (Latin-1 passes through, issue 2124); a NaN constant as Microsoft's
//! msvcrt prints it, and breakp's operand as d3dx9_34 decodes it (issue 1945's unprobed forms,
//! probed in issues 2129/2130).

use super::image::D3DXERR_INVALIDDATA;
use super::shader::{CTAB, D3DSIO_COMMENT, D3DSIO_END, word};
use super::*;
use crate::faked::faked;
use std::fmt::Write as _;

/// The most tokens read from a shader (a runaway walk stops here).
const MAX_TOKENS: u32 = 1 << 20;

/// The most bytes of constant table header text written: a struct whose members point back at
/// its own type info (or a wide acyclic nest) would otherwise declare members^9 lines, and a
/// member count is any u16. Counted in output bytes (Text).
const HEADER_BUDGET: usize = 1 << 20;

/// Header text and its length in output bytes: its chars, each written back as one Latin-1 byte
/// (cstr_at, latin1_bytes), where String::len counts a byte past 0x7f twice (issue 2124).
#[derive(Default)]
struct Text {
    s: String,
    bytes: usize,
}

impl std::fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.s.push_str(s);
        self.bytes = self.bytes.saturating_add(s.chars().count());
        Ok(())
    }
}

/// The tokens of the shader at `addr`, its version token first, up to and including the END
/// token; None if guest memory ends first. The walk goes instruction by instruction (comment
/// bodies and operands skipped by their length), so a data word equal to END (a def or defi
/// operand, a comment's bytes) doesn't end it.
fn tokens(ctx: &Context, addr: u32) -> Option<Vec<u32>> {
    let read = |i: u32| word(ctx, addr.wrapping_add(i.wrapping_mul(4)));
    let version = read(0)?;
    let major = (version >> 8) & 0xff;
    let mut out = vec![version];
    let mut i = 1u32;
    while i < MAX_TOKENS {
        let t = read(i)?;
        out.push(t);
        if t == D3DSIO_END {
            return Some(out);
        }
        let op = t & 0xffff;
        let len = if op == D3DSIO_COMMENT {
            (t >> 16) & 0x7fff
        } else if major >= 2 {
            (t >> 24) & 0xf
        } else {
            v1_operands(op)
        };
        for k in 1..=len {
            out.push(read(i.wrapping_add(k))?);
        }
        i = i.saturating_add(1).saturating_add(len);
    }
    None
}

/// A vs_1_x instruction's operand count (its token has no length field).
fn v1_operands(op: u32) -> u32 {
    match op {
        OP_DCL => 2,
        OP_DEF => 5,
        _ => opcode(op).map_or(0, |(_, dst, n)| u32::from(dst).saturating_add(n as u32)),
    }
}

// ---- operands ----

/// A register's type, from the bits split across a parameter token.
fn reg_type(t: u32) -> u32 {
    ((t >> 28) & 7) | ((t >> 8) & 0x18)
}

fn reg_num(t: u32) -> u32 {
    t & 0x7ff
}

const RT_TEMP: u32 = 0;
const RT_ADDR_TEXTURE: u32 = 3;
const RT_RASTOUT: u32 = 4;
const RT_TEXCRDOUT: u32 = 6;
const RT_SAMPLER: u32 = 10;
const RT_LOOP: u32 = 15;
const RT_MISC: u32 = 17;
const RT_LABEL: u32 = 18;
const RT_PREDICATE: u32 = 19;

/// Component `i` (0-3) of x, y, z, w.
fn comp(i: u32) -> char {
    match i & 3 {
        0 => 'x',
        1 => 'y',
        2 => 'z',
        _ => 'w',
    }
}

#[derive(Clone, Copy)]
struct Shader {
    pixel: bool,
    major: u32,
    minor: u32,
}

/// The register's name: "r0", "c20", "oPos", "vFace"...; None for a type
/// D3DSHADER_PARAM_REGISTER_TYPE doesn't have.
fn reg_name(s: Shader, t: u32) -> Option<String> {
    let n = reg_num(t);
    Some(match reg_type(t) {
        RT_TEMP => format!("r{n}"),
        1 => format!("v{n}"),
        2 => format!("c{n}"),
        RT_ADDR_TEXTURE if s.pixel => format!("t{n}"),
        RT_ADDR_TEXTURE => format!("a{n}"),
        RT_RASTOUT => match n {
            0 => "oPos".into(),
            1 => "oFog".into(),
            _ => "oPts".into(),
        },
        5 => format!("oD{n}"),
        RT_TEXCRDOUT if s.major >= 3 => format!("o{n}"),
        RT_TEXCRDOUT => format!("oT{n}"),
        7 => format!("i{n}"),
        8 => format!("oC{n}"),
        9 => "oDepth".into(),
        RT_SAMPLER => format!("s{n}"),
        11 => format!("c{}", n.wrapping_add(2048)),
        12 => format!("c{}", n.wrapping_add(4096)),
        13 => format!("c{}", n.wrapping_add(6144)),
        14 => format!("b{n}"),
        RT_LOOP => "aL".into(),
        16 => format!("half{n}"),
        RT_MISC if n == 0 => "vPos".into(),
        RT_MISC => "vFace".into(),
        RT_LABEL => format!("l{n}"),
        RT_PREDICATE => format!("p{n}"),
        _ => return None,
    })
}

/// ".x" for a replicated component, ".wzyx" for any other order, nothing for .xyzw.
fn swizzle(t: u32) -> String {
    let sw = (t >> 16) & 0xff;
    if sw == 0xe4 {
        return String::new();
    }
    let all: Vec<char> = (0..4u32).map(|i| comp(sw >> i.wrapping_mul(2))).collect();
    if all.windows(2).all(|p| p.first() == p.last()) {
        format!(".{}", comp(sw))
    } else {
        format!(".{}", all.iter().collect::<String>())
    }
}

/// ".xy" for a partial write mask, nothing for all four.
fn write_mask(t: u32) -> String {
    let m = (t >> 16) & 0xf;
    if m == 0xf {
        return String::new();
    }
    let mut s = String::from(".");
    for i in 0..4 {
        if m & (1 << i) != 0 {
            s.push(comp(i));
        }
    }
    s
}

/// The suffix a destination's shift scale (bits 24-27) adds to the opcode, as d3dx9_34 writes
/// breakp's (issue 2130): 1-3 "_x2"/"_x4"/"_x8", 13-15 "_d8"/"_d4"/"_d2", nothing for 4-12.
fn shift(t: u32) -> &'static str {
    match (t >> 24) & 0xf {
        1 => "_x2",
        2 => "_x4",
        3 => "_x8",
        13 => "_d8",
        14 => "_d4",
        15 => "_d2",
        _ => "",
    }
}

/// The suffix the destination's result modifiers add to the opcode ("_sat", "_pp"...).
fn result_mods(t: u32) -> String {
    let m = (t >> 20) & 0xf;
    let mut s = String::new();
    for (bit, name) in [(1, "_sat"), (2, "_pp"), (4, "_centroid")] {
        if m & bit != 0 {
            s.push_str(name);
        }
    }
    s
}

/// The token stream of one instruction's operands.
struct Operands<'a> {
    t: &'a [u32],
    pos: usize,
    s: Shader,
    /// A register of a type reg_name doesn't know was read.
    bad: bool,
}

impl Operands<'_> {
    fn reg(&mut self, t: u32) -> String {
        reg_name(self.s, t).unwrap_or_else(|| {
            self.bad = true;
            String::new()
        })
    }

    fn next(&mut self) -> u32 {
        let t = self.t.get(self.pos).copied().unwrap_or(0);
        self.pos = self.pos.saturating_add(1);
        t
    }

    /// "[a0.x]" or "[aL]" for a relatively addressed operand, reading v2+'s address token.
    fn relative(&mut self, t: u32) -> String {
        if t & 0x2000 == 0 {
            return String::new();
        }
        if self.s.major < 2 {
            // vs_1_1: always a0.x, no token.
            return "[a0.x]".into();
        }
        let a = self.next();
        if reg_type(a) == RT_LOOP {
            return "[aL]".into();
        }
        format!("[{}.{}]", self.reg(a), comp(a >> 16))
    }

    fn dst(&mut self) -> (String, u32) {
        let t = self.next();
        let rel = self.relative(t);
        (format!("{}{rel}{}", self.reg(t), write_mask(t)), t)
    }

    fn src(&mut self) -> String {
        let t = self.next();
        let rel = self.relative(t);
        let r = format!("{}{rel}", self.reg(t));
        let sw = swizzle(t);
        let (pre, post) = match (t >> 24) & 0xf {
            1 => ("-", ""),
            2 => ("", "_bias"),
            3 => ("-", "_bias"),
            4 => ("", "_bx2"),
            5 => ("-", "_bx2"),
            6 => ("1 - ", ""),
            7 => ("", "_x2"),
            8 => ("-", "_x2"),
            9 => ("", "_dz"),
            10 => ("", "_dw"),
            11 => ("", "_abs"),
            12 => ("-", "_abs"),
            13 => ("!", ""),
            _ => ("", ""),
        };
        format!("{pre}{r}{post}{sw}")
    }
}

// ---- opcodes ----

const OP_CALL: u32 = 25;
const OP_CALLNZ: u32 = 26;
const OP_LOOP: u32 = 27;
const OP_RET: u32 = 28;
const OP_ENDLOOP: u32 = 29;
const OP_LABEL: u32 = 30;
const OP_DCL: u32 = 31;
const OP_SINCOS: u32 = 37;
const OP_REP: u32 = 38;
const OP_ENDREP: u32 = 39;
const OP_IF: u32 = 40;
const OP_IFC: u32 = 41;
const OP_ELSE: u32 = 42;
const OP_ENDIF: u32 = 43;
const OP_BREAKC: u32 = 45;
const OP_DEFB: u32 = 47;
const OP_DEFI: u32 = 48;
const OP_TEXKILL: u32 = 65;
const OP_TEX: u32 = 66;
const OP_DEF: u32 = 81;
const OP_TEXLDD: u32 = 93;
const OP_SETP: u32 = 94;
const OP_TEXLDL: u32 = 95;
const OP_BREAKP: u32 = 96;

/// (name, has a destination, source count) of the opcodes of vs/ps 1.1 to 3.0 this
/// disassembler writes (D3DSHADER_INSTRUCTION_OPCODE_TYPE).
fn opcode(op: u32) -> Option<(&'static str, bool, usize)> {
    Some(match op {
        0 => ("nop", false, 0),
        1 => ("mov", true, 1),
        2 => ("add", true, 2),
        3 => ("sub", true, 2),
        4 => ("mad", true, 3),
        5 => ("mul", true, 2),
        6 => ("rcp", true, 1),
        7 => ("rsq", true, 1),
        8 => ("dp3", true, 2),
        9 => ("dp4", true, 2),
        10 => ("min", true, 2),
        11 => ("max", true, 2),
        12 => ("slt", true, 2),
        13 => ("sge", true, 2),
        14 => ("exp", true, 1),
        15 => ("log", true, 1),
        16 => ("lit", true, 1),
        17 => ("dst", true, 2),
        18 => ("lrp", true, 3),
        19 => ("frc", true, 1),
        20 => ("m4x4", true, 2),
        21 => ("m4x3", true, 2),
        22 => ("m3x4", true, 2),
        23 => ("m3x3", true, 2),
        24 => ("m3x2", true, 2),
        OP_CALL => ("call", false, 1),
        OP_CALLNZ => ("callnz", false, 2),
        OP_LOOP => ("loop", false, 2),
        OP_RET => ("ret", false, 0),
        OP_ENDLOOP => ("endloop", false, 0),
        OP_LABEL => ("label", false, 1),
        // Written by instruction() itself.
        OP_DCL => ("dcl", true, 0),
        OP_DEF => ("def", true, 0),
        OP_DEFI => ("defi", true, 0),
        OP_DEFB => ("defb", true, 0),
        32 => ("pow", true, 2),
        33 => ("crs", true, 2),
        34 => ("sgn", true, 3),
        35 => ("abs", true, 1),
        36 => ("nrm", true, 1),
        // vs/ps 2.x: two more sources (the constants); 3.0: one.
        OP_SINCOS => ("sincos", true, 1),
        OP_REP => ("rep", false, 1),
        OP_ENDREP => ("endrep", false, 0),
        OP_IF => ("if", false, 1),
        OP_IFC => ("if", false, 2),
        OP_ELSE => ("else", false, 0),
        OP_ENDIF => ("endif", false, 0),
        44 => ("break", false, 0),
        OP_BREAKC => ("break", false, 2),
        46 => ("mova", true, 1),
        OP_TEXKILL => ("texkill", true, 0),
        OP_TEX => ("texld", true, 2),
        78 => ("expp", true, 1),
        79 => ("logp", true, 1),
        88 => ("cmp", true, 3),
        90 => ("dp2add", true, 3),
        91 => ("dsx", true, 1),
        92 => ("dsy", true, 1),
        OP_TEXLDD => ("texldd", true, 4),
        OP_SETP => ("setp", true, 2),
        OP_TEXLDL => ("texldl", true, 2),
        OP_BREAKP => ("break", false, 1),
        _ => return None,
    })
}

/// The comparison suffix of ifc, breakc and setp ("_gt"...).
fn comparison(t: u32) -> &'static str {
    match (t >> 16) & 7 {
        1 => "_gt",
        2 => "_eq",
        3 => "_ge",
        4 => "_lt",
        5 => "_ne",
        6 => "_le",
        _ => "",
    }
}

/// D3DDECLUSAGE names.
fn usage(u: u32) -> &'static str {
    match u {
        0 => "position",
        1 => "blendweight",
        2 => "blendindices",
        3 => "normal",
        4 => "psize",
        5 => "texcoord",
        6 => "tangent",
        7 => "binormal",
        8 => "tessfactor",
        9 => "positiont",
        10 => "color",
        11 => "fog",
        12 => "depth",
        13 => "sample",
        _ => "unknown",
    }
}

/// Instruction slots: (texture, arithmetic) of one instruction, as Microsoft's count has them
/// (measured per instruction and version against d3dx9_34: the probe's slot table).
fn slots(s: Shader, op: u32, predicated: bool) -> (u32, u32) {
    let arith: u32 = match op {
        OP_DCL | OP_DEF | OP_DEFI | OP_DEFB | OP_LABEL => return (0, 0),
        OP_TEX => return (1, 0),
        OP_TEXLDL => return (2, 0),
        OP_TEXLDD => return (1, 2),
        14 | 15 if s.major < 2 => 10,
        19 if s.major < 2 => 3,
        20 | 22 => 4,
        21 | 23 | 34 | 32 | 36 => 3,
        24 | 33 | 90 | 91 | 92 | OP_CALL => 2,
        OP_SINCOS => 8,
        OP_REP | OP_LOOP | OP_IF | OP_IFC | OP_CALLNZ | OP_BREAKC | OP_BREAKP => 3,
        OP_ENDREP | OP_ENDLOOP => 2,
        _ => 1,
    };
    (0, arith.saturating_add(u32::from(predicated)))
}

// ---- floats ----

/// `v` as MSVC's printf "%.9g" writes a float (three-digit exponents: "-2.52398507e-007").
/// A NaN as Microsoft's msvcrt writes the double it widens to (issue 2129, probed with d3dx9_34
/// and msvcrt 6.10 both native): "1.#QNAN" with the sign clear, "-1.#IND" for the default NaN
/// 0xffc00000 alone, "-1.#QNAN" for any other negative one (Wine's msvcrt writes every negative
/// NaN "-1.#IND"; Microsoft's is followed).
fn fmt_float(v: f32) -> String {
    if v.is_nan() {
        let bits = v.to_bits();
        return if bits & 0x8000_0000 == 0 {
            "1.#QNAN"
        } else if bits & 0x003f_ffff == 0 {
            "-1.#IND"
        } else {
            "-1.#QNAN"
        }
        .into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-1.#INF" } else { "1.#INF" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let e = format!("{:.8e}", f64::from(v));
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if !(-4..9).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:03}", strip(mantissa), exp.unsigned_abs())
    } else {
        let decimals = usize::try_from(8i32.saturating_sub(exp)).unwrap_or(0);
        strip(&format!("{:.*}", decimals, f64::from(v)))
    }
}

// ---- the constant table header ----

fn rd32(b: &[u8], off: u32) -> u32 {
    let o = off as usize;
    b.get(o..o.saturating_add(4))
        .and_then(|w| <[u8; 4]>::try_from(w).ok())
        .map_or(0, u32::from_le_bytes)
}

fn rd16(b: &[u8], off: u32) -> u32 {
    let o = off as usize;
    b.get(o..o.saturating_add(2))
        .and_then(|w| <[u8; 2]>::try_from(w).ok())
        .map_or(0, |w| u32::from(u16::from_le_bytes(w)))
}

/// The NUL-terminated string at `off` of the table, one char per byte (Latin-1: each char is
/// U+0000-U+00FF, and D3DXDisassembleShader writes it back as that byte, so names pass through
/// as d3dx9_34 writes them and widths in chars are widths in bytes, issue 2124). If no NUL ends
/// it, the rest of the table; empty if `off` is past the end.
fn cstr_at(b: &[u8], off: u32) -> String {
    let rest = b.get(off as usize..).unwrap_or_default();
    let end = rest.iter().position(|c| *c == 0).unwrap_or(rest.len());
    rest.get(..end)
        .unwrap_or_default()
        .iter()
        .map(|c| char::from(*c))
        .collect()
}

/// The text as the bytes D3DXDisassembleShader returns: each char (all U+0000-U+00FF, see
/// cstr_at) as its byte.
fn latin1_bytes(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(c).unwrap_or(b'?'))
        .collect()
}

/// Whether declare() writes the type at `ti`, `depth` levels down, as a struct.
fn is_struct(b: &[u8], ti: u32, depth: u32) -> bool {
    rd16(b, ti) == 5 && depth <= 8
}

/// A D3DXSHADER_TYPEINFO's type name ("float4x4", "row_major float4x3", "sampler2D"...).
fn type_name(b: &[u8], ti: u32) -> String {
    let (class, ty, rows, cols) = (
        rd16(b, ti),
        rd16(b, ti.wrapping_add(2)),
        rd16(b, ti.wrapping_add(4)),
        rd16(b, ti.wrapping_add(6)),
    );
    let base = match ty {
        0 => "void",
        1 => "bool",
        2 => "int",
        3 => "float",
        4 => "string",
        5 => "texture",
        6 => "texture1D",
        7 => "texture2D",
        8 => "texture3D",
        9 => "textureCUBE",
        10 => "sampler",
        11 => "sampler1D",
        12 => "sampler2D",
        13 => "sampler3D",
        14 => "samplerCUBE",
        _ => "unknown",
    };
    match class {
        1 => format!("{base}{cols}"),
        2 => format!("row_major {base}{rows}x{cols}"),
        3 => format!("{base}{rows}x{cols}"),
        _ => base.to_string(),
    }
}

/// One parameter's declaration lines, at `indent` (struct members nest); Err once the header
/// passes HEADER_BUDGET output bytes. The "//" + indent line that sets a struct off from its
/// neighbours is the caller's (separate()).
fn declare(
    out: &mut Text,
    b: &[u8],
    name: &str,
    ti: u32,
    indent: usize,
    depth: u32,
) -> Result<(), ()> {
    if out.bytes > HEADER_BUDGET {
        return Err(());
    }
    let elements = rd16(b, ti.wrapping_add(8));
    let array = if elements > 1 {
        format!("[{elements}]")
    } else {
        String::new()
    };
    let pad = " ".repeat(indent);
    if !is_struct(b, ti, depth) {
        let _ = writeln!(out, "//{pad}{} {name}{array};", type_name(b, ti));
        return Ok(());
    }
    let members = rd16(b, ti.wrapping_add(10));
    let info = rd32(b, ti.wrapping_add(12));
    let _ = writeln!(out, "//{pad}struct");
    let _ = writeln!(out, "//{pad}{{");
    // Every member (d3dx9_34 writes all 300 of a 300-member struct, issue 2124): HEADER_BUDGET
    // bounds the text.
    let inner = indent.saturating_add(4);
    let mut prev = None;
    for m in 0..members {
        let mi = info.wrapping_add(m.wrapping_mul(8));
        let mname = cstr_at(b, rd32(b, mi));
        let mti = rd32(b, mi.wrapping_add(4));
        let this = is_struct(b, mti, depth.saturating_add(1));
        separate(out, &mut prev, this, inner);
        declare(out, b, &mname, mti, inner, depth.saturating_add(1))?;
    }
    let _ = writeln!(out, "//");
    let _ = writeln!(out, "//{pad}}} {name}{array};");
    Ok(())
}

/// The "//" + `indent` line d3dx9_34 writes between two neighbouring declarations of a list when
/// either is a struct; none before the first (`prev` None) or after the last (issue 2128).
fn separate(out: &mut Text, prev: &mut Option<bool>, this: bool, indent: usize) {
    if prev.is_some_and(|p| p || this) {
        let _ = writeln!(out, "//{}", " ".repeat(indent));
    }
    *prev = Some(this);
}

/// A constant table too big to declare (HEADER_BUDGET): D3DXERR_INVALIDDATA, with faked! (the
/// budget is this disassembler's, not Microsoft's).
fn header_too_big() -> u32 {
    faked!(
        "d3dx9",
        "D3DXDisassembleShader: a constant table header over HEADER_BUDGET (self-referential or huge struct types, or names) refused (D3DXERR_INVALIDDATA)"
    );
    D3DXERR_INVALIDDATA
}

/// The "// Generated by ..." block Microsoft writes from a CTAB comment's bytes;
/// D3DXERR_INVALIDDATA (faked!) if it would pass HEADER_BUDGET.
fn ctab_header(b: &[u8]) -> Result<String, u32> {
    let mut out = Text::default();
    let _ = writeln!(out, "//");
    let _ = writeln!(out, "// Generated by {}", cstr_at(b, rd32(b, 4)));
    // Every constant (d3dx9_34 writes all 4100 of a 4100-constant table, issue 2124):
    // HEADER_BUDGET bounds the text.
    let count = rd32(b, 12);
    let info = rd32(b, 16);
    if count == 0 {
        return Ok(out.s);
    }
    // (name, type info, register set, index, count) in the table's order. Every name is
    // written at least twice (Parameters and Registers), with a declaration and a register row
    // of at least DECL_ROW_MIN output bytes more (a name's output bytes are its chars), so a
    // table past HEADER_BUDGET is refused here,
    // before collecting it all: with no NUL in the table, every name could be the whole
    // ~131 KB body (issue 2121), and a count of 0xffffffff costs at most the budget's worth.
    const DECL_ROW_MIN: usize = 32;
    let mut consts: Vec<(String, u32, u32, u32, u32)> = Vec::new();
    let mut total = out.bytes;
    for i in 0..count {
        let ci = info.wrapping_add(i.wrapping_mul(20));
        let name = cstr_at(b, rd32(b, ci));
        total = total
            .saturating_add(name.chars().count())
            .saturating_add(DECL_ROW_MIN);
        if total > HEADER_BUDGET {
            return Err(header_too_big());
        }
        consts.push((
            name,
            rd32(b, ci.wrapping_add(12)),
            rd16(b, ci.wrapping_add(4)),
            rd16(b, ci.wrapping_add(6)),
            rd16(b, ci.wrapping_add(8)),
        ));
    }
    let _ = writeln!(out, "//\n// Parameters:\n//");
    let mut prev = None;
    for (name, ti, ..) in &consts {
        separate(&mut out, &mut prev, is_struct(b, *ti, 0), 3);
        declare(&mut out, b, name, *ti, 3, 0).map_err(|()| header_too_big())?;
    }
    let _ = writeln!(out, "//\n//\n// Registers:\n//");
    // The Name column's width in chars, which are bytes (cstr_at): "{:<width$}" pads in the
    // same unit (issue 2124).
    let width = consts
        .iter()
        .map(|c| c.0.chars().count())
        .max()
        .unwrap_or(0)
        .max(12);
    // The registers table's exact output bytes, checked before any of it is written: the two
    // heading lines ("//   " + width + " Reg   Size\n", width + 17 each), a row per constant
    // ("//   " name " " reg " " count "\n": width + 17 while reg fits 5 and count 4, wider
    // for c65535 or a count of 65535), and the "//\n\n" after.
    let digits = |v: u32| {
        usize::try_from(v.checked_ilog10().unwrap_or(0)).map_or(1, |d| d.saturating_add(1))
    };
    let row = |c: &(String, u32, u32, u32, u32)| {
        width
            .saturating_add(digits(c.3).saturating_add(1).max(5))
            .saturating_add(digits(c.4).max(4))
            .saturating_add(8)
    };
    let table = consts
        .iter()
        .fold(0usize, |sum, c| sum.saturating_add(row(c)))
        .saturating_add(width.saturating_add(17).saturating_mul(2))
        .saturating_add(4);
    if out.bytes.saturating_add(table) > HEADER_BUDGET {
        return Err(header_too_big());
    }
    let _ = writeln!(out, "//   {:<width$} Reg   Size", "Name");
    let _ = writeln!(out, "//   {} ----- ----", "-".repeat(width));
    let mut regs: Vec<&(String, u32, u32, u32, u32)> = consts.iter().collect();
    regs.sort_by_key(|c| (c.2, c.3));
    for (name, _, set, index, n) in regs {
        let prefix = match set {
            0 => 'b',
            1 => 'i',
            2 => 'c',
            _ => 's',
        };
        let reg = format!("{prefix}{index}");
        let _ = writeln!(out, "//   {name:<width$} {reg:<5} {n:>4}");
    }
    let _ = writeln!(out, "//\n");
    Ok(out.s)
}

// ---- the text ----

/// The shader version token `version` names, if it is one this disassembler writes (vs_1_0 to
/// vs_3_0, ps_2_0 to ps_3_0); otherwise E_NOTIMPL with faked!. Checked before the shader is
/// walked: tokens() sizes a v1 instruction by vs_1_x's operand counts, which aren't ps_1_x's
/// (ps_1_1 "tex t0" has one operand, not three), so a walk would read past its END.
fn shader_version(version: u32) -> Result<Shader, u32> {
    let (major, minor) = ((version >> 8) & 0xff, version & 0xff);
    let supported = match version >> 16 {
        0xfffe => matches!((major, minor), (1, 0) | (1, 1) | (2, 0) | (2, 1) | (3, 0)),
        0xffff => matches!((major, minor), (2, 0) | (2, 1) | (3, 0)),
        _ => false,
    };
    if !supported {
        faked!(
            "d3dx9",
            "D3DXDisassembleShader: only vs_1_0-3_0 and ps_2_0-3_0 are disassembled (ps_1_x, other versions and non-shader version tokens: E_NOTIMPL)"
        );
        return Err(E_NOTIMPL);
    }
    Ok(Shader {
        pixel: version >> 16 == 0xffff,
        major,
        minor,
    })
}

/// The shader's text as Microsoft's D3DXDisassembleShader writes it (colorcode off), or an
/// HRESULT.
fn disassemble(t: &[u32]) -> Result<String, u32> {
    let version = t.first().copied().ok_or(D3DXERR_INVALIDDATA)?;
    let s = shader_version(version)?;
    let pixel = s.pixel;
    let mut header = String::new();
    let mut body = String::new();
    let minor = if s.minor == 1 && s.major == 2 {
        "x".to_string()
    } else {
        s.minor.to_string()
    };
    let _ = writeln!(
        body,
        "    {}s_{}_{minor}",
        if pixel { 'p' } else { 'v' },
        s.major
    );
    let (mut tex, mut arith, mut depth) = (0u32, 0u32, 0usize);
    let mut i = 1usize;
    while let Some(&tok) = t.get(i) {
        if tok == D3DSIO_END {
            break;
        }
        let op = tok & 0xffff;
        if op == D3DSIO_COMMENT {
            let len = ((tok >> 16) & 0x7fff) as usize;
            let start = i.saturating_add(1);
            let words = t
                .get(start..start.saturating_add(len))
                .ok_or(D3DXERR_INVALIDDATA)?;
            if words.first() == Some(&CTAB) && header.is_empty() {
                let bytes: Vec<u8> = words.iter().skip(1).flat_map(|w| w.to_le_bytes()).collect();
                header = ctab_header(&bytes)?;
            }
            i = start.saturating_add(len);
            continue;
        }
        let Some((name, has_dst, _)) = opcode(op) else {
            faked!(
                "d3dx9",
                "D3DXDisassembleShader: an opcode outside vs/ps 2.0-3.0 (E_NOTIMPL)"
            );
            return Err(E_NOTIMPL);
        };
        // The operand count: v2+ says it; vs_1_1 by the opcode.
        let len = if s.major >= 2 {
            ((tok >> 24) & 0xf) as usize
        } else {
            v1_operands(op) as usize
        };
        let start = i.saturating_add(1);
        let ops = t
            .get(start..start.saturating_add(len))
            .ok_or(D3DXERR_INVALIDDATA)?;
        i = start.saturating_add(len);
        let predicated = tok & 0x1000_0000 != 0;
        let (te, ar) = slots(s, op, predicated);
        tex = tex.saturating_add(te);
        arith = arith.saturating_add(ar);
        if matches!(op, OP_ENDIF | OP_ENDREP | OP_ENDLOOP | OP_ELSE) {
            depth = depth.saturating_sub(1);
        }
        let line = instruction(s, op, tok, name, has_dst, ops)?;
        let _ = writeln!(body, "    {}{line}", "  ".repeat(depth));
        if matches!(op, OP_IF | OP_IFC | OP_REP | OP_LOOP | OP_ELSE) {
            depth = depth.saturating_add(1);
        }
    }
    let total = tex.saturating_add(arith);
    let plural = if total == 1 { "" } else { "s" };
    let split = if tex > 0 {
        format!(" ({tex} texture, {arith} arithmetic)")
    } else {
        String::new()
    };
    Ok(format!(
        "{header}{body}\n// approximately {total} instruction slot{plural} used{split}\n"
    ))
}

/// One instruction's line, without its indentation; E_NOTIMPL (faked!) for an operand of a
/// register type D3DSHADER_PARAM_REGISTER_TYPE doesn't have.
fn instruction(
    s: Shader,
    op: u32,
    tok: u32,
    name: &str,
    has_dst: bool,
    ops: &[u32],
) -> Result<String, u32> {
    let mut o = Operands {
        t: ops,
        pos: 0,
        s,
        bad: false,
    };
    let line = match op {
        OP_DCL => {
            let u = o.next();
            let (dst, dt) = o.dst();
            let mods = result_mods(dt);
            let kind = match reg_type(dt) {
                RT_SAMPLER => match (u >> 27) & 0xf {
                    1 => "_1d",
                    2 => "_2d",
                    3 => "_cube",
                    4 => "_volume",
                    _ => "",
                }
                .to_string(),
                // ps_2_x inputs, and vPos/vFace: no usage.
                _ if s.pixel && s.major < 3 => String::new(),
                RT_MISC => String::new(),
                _ => {
                    let index = (u >> 16) & 0xf;
                    let n = if index == 0 {
                        String::new()
                    } else {
                        index.to_string()
                    };
                    format!("_{}{n}", usage(u & 0x1f))
                }
            };
            format!("dcl{kind}{mods} {dst}")
        }
        OP_DEF => {
            let (dst, _) = o.dst();
            let v: Vec<String> = (0..4)
                .map(|_| fmt_float(f32::from_bits(o.next())))
                .collect();
            format!("def {dst}, {}", v.join(", "))
        }
        OP_DEFI => {
            let (dst, _) = o.dst();
            let v: Vec<String> = (0..4).map(|_| (o.next() as i32).to_string()).collect();
            format!("defi {dst}, {}", v.join(", "))
        }
        OP_DEFB => {
            let (dst, _) = o.dst();
            let b = if o.next() != 0 { "true" } else { "false" };
            format!("defb {dst}, {b}")
        }
        OP_BREAKP => {
            // d3dx9_34 decodes breakp's predicate operand as a destination (issue 2130): the
            // shift (bits 24-27, where a source token has its modifier: "!" is 13, "_d8"), then
            // the result modifiers (bits 20-23) on "break", and the write mask (bits 16-19, a
            // swizzle's low half: x as "p0.", w as "p0"). Probed under all 16 modifiers and
            // swizzles xxxx, xzww, zzzz, wwww.
            // Bit 13 (relative addressing) wasn't probed: dst() would read an address token
            // past this one-operand instruction.
            if ops.first().is_some_and(|t| t & 0x2000 != 0) {
                faked!(
                    "d3dx9",
                    "D3DXDisassembleShader: a breakp operand with relative addressing (unprobed) refused (E_NOTIMPL)"
                );
                return Err(E_NOTIMPL);
            }
            let (dst, dt) = o.dst();
            format!("break{}{} {dst}", shift(dt), result_mods(dt))
        }
        _ => {
            let mut opname = name.to_string();
            if matches!(op, OP_IFC | OP_BREAKC | OP_SETP) {
                opname.push_str(comparison(tok));
            }
            if op == OP_TEX {
                opname.push_str(match (tok >> 16) & 3 {
                    1 => "p",
                    2 => "b",
                    _ => "",
                });
            }
            let mut args = Vec::new();
            let mut pred = String::new();
            if has_dst {
                let (dst, dt) = o.dst();
                opname.push_str(&result_mods(dt));
                args.push(dst);
            }
            if tok & 0x1000_0000 != 0 {
                pred = format!("({}) ", o.src());
            }
            while o.pos < ops.len() {
                args.push(o.src());
            }
            if args.is_empty() {
                format!("{pred}{opname}")
            } else {
                format!("{pred}{opname} {}", args.join(", "))
            }
        }
    };
    if o.bad {
        faked!(
            "d3dx9",
            "D3DXDisassembleShader: a register type outside D3DSHADER_PARAM_REGISTER_TYPE (E_NOTIMPL)"
        );
        return Err(E_NOTIMPL);
    }
    Ok(line)
}

/// HRESULT D3DXDisassembleShader(shader, colorcode, comments, disassembly). Microsoft's d3dx9_34
/// (the oracle, tools/wineprobe/d3dx9_disasm.c): D3DERR_INVALIDCALL for a NULL shader; the text
/// above, NUL-terminated (size strlen + 1), in a new ID3DXBuffer; `comments` changes nothing.
/// Wine: dlls/d3dx9_36/shader.c D3DXDisassembleShader forwards to D3DDisassemble (vkd3d), whose
/// text differs: Microsoft's is followed.
#[win32_derive::dllexport]
pub fn D3DXDisassembleShader(
    ctx: &mut Context,
    pShader: u32,
    EnableColorCode: u32,
    _pComments: u32,
    ppDisassembly: u32,
) -> u32 {
    note("D3DXDisassembleShader");
    if pShader == 0 || ppDisassembly == 0 {
        return D3DERR_INVALIDCALL;
    }
    if EnableColorCode != 0 {
        faked!(
            "d3dx9",
            "D3DXDisassembleShader: colorcode's HTML not written (plain text instead)"
        );
    }
    // The version first: tokens() can only walk the versions disassemble() writes.
    let Some(version) = word(ctx, pShader) else {
        return D3DXERR_INVALIDDATA;
    };
    if let Err(hr) = shader_version(version) {
        return hr;
    }
    let Some(t) = tokens(ctx, pShader) else {
        return D3DXERR_INVALIDDATA;
    };
    let text = match disassemble(&t) {
        Ok(text) => text,
        Err(hr) => return hr,
    };
    let mut bytes = latin1_bytes(&text);
    bytes.push(0);
    match new_buffer(ctx, &bytes) {
        Ok(buf) => {
            ctx.memory.write::<u32>(ppDisassembly, buf);
            S_OK
        }
        Err(hr) => hr,
    }
}
