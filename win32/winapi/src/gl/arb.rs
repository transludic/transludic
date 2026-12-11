//! ARB_vertex_program / ARB_fragment_program assembly (`!!ARBvp1.0`, `!!ARBfp1.0`) parsed into
//! the Direct3D 9 shader IR (d3d9/shader.rs), so that it goes the d3d9 translators' way: the
//! WGSL emitter (d3d9/wgsl.rs, in its GL mode) writes it. The register models are the same
//! (temporaries, constants by index, attributes, swizzles and write masks, saturation); what
//! the mapping adds:
//!
//! - **Constants:** every program.env, program.local and state binding a program reads becomes
//!   a constant register, numbered densely in order of first use; `Program::consts` says what
//!   each holds, for the front end to fill the block. Literal PARAMs and inline literals become
//!   `def`s.
//! - **Attributes alias NVIDIA's way** (what id Tech 4 relies on): input register N is generic
//!   attribute N, and vertex.position is 0, vertex.weight 1, vertex.normal 2, vertex.color 3,
//!   vertex.color.secondary 4, vertex.fogcoord 5, vertex.texcoord[n] 8 + n.
//! - **Outputs** are shader model 2's: result.position oPos, result.color oD0 (secondary oD1),
//!   result.texcoord[n] oTn, result.fogcoord oFog; fragment.texcoord[n] reads tn,
//!   fragment.color v0 (secondary v1), fragment.position vPos; result.color oC0, result.depth
//!   oDepth.
//! - `OPTION ARB_position_invariant`: the position is the same four DP4s with the MVP's rows
//!   that the fixed-function vertex stage uses (gl/ffp.rs), so depth passes and lit passes
//!   match exactly.
//! - Scalar operands (RCP, RSQ, POW, EX2, LG2) are replicated (Direct3D reads .w); CMP's
//!   operands are swapped (ARB picks src1 when src0 < 0, Direct3D when src0 >= 0); DPH, FLR and
//!   SWZ-free forms expand into two instructions through a scratch temporary.

use crate::d3d9::shader::{
    self, Decl, Dst, Ins, Reg, Shader, Src, Stage, Version, op, reg, srcmod,
};
use std::collections::HashMap;

/// What a constant register of a program holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Const {
    Env(u16),
    Local(u16),
    /// A row of a state matrix (StateMatrix, row): rows of the matrix as GL defines them
    /// (`row[0]` is the first row, the one that makes the x of M * v).
    Matrix(StateMatrix, u8),
}

/// state.matrix.<which>[.inverse|.transpose|.invtrans].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StateMatrix {
    /// 0 modelview, 1 projection, 2 mvp, 3 + n texture[n], 16 + n program[n] (palette and
    /// program matrices: identity here).
    pub which: u8,
    /// 0 plain, 1 inverse, 2 transpose, 3 inverse transpose.
    pub modifier: u8,
}

pub const MODELVIEW: u8 = 0;
pub const PROJECTION: u8 = 1;
pub const MVP: u8 = 2;
pub const TEXTURE0: u8 = 3;

/// A parsed program.
#[derive(Debug, Clone)]
pub struct Program {
    pub shader: Shader,
    pub consts: Vec<Const>,
    /// Fragment programs: per texture unit used, its target (2 2D, 3 cube, 4 3D: Decl's types).
    pub textures: Vec<(u8, u8)>,
    /// Vertex programs: the input registers read (bit per register).
    pub inputs: u16,
    pub position_invariant: bool,
}

#[derive(Clone, Copy)]
enum Name {
    Temp(u16),
    /// A constant register (a binding or a def).
    Const(u16),
    /// A PARAM array: its first constant and length.
    Array(u16, u16),
    /// An ATTRIB, OUTPUT or ALIAS: the operand it stands for.
    Bound(Operand),
}

/// An operand's register before swizzle and negation.
#[derive(Clone, Copy, Debug)]
struct Operand {
    reg: Reg,
    /// Swizzle carried by an alias of a swizzled operand (rare): applied before the use's own.
    swizzle: [u8; 4],
}

struct Parser {
    stage: Stage,
    names: HashMap<String, Name>,
    temps: u16,
    consts: Vec<Const>,
    by_const: HashMap<Const, u16>,
    defs: Vec<(u16, [f32; 4])>,
    ins: Vec<Ins>,
    inputs: u16,
    textures: Vec<(u8, u8)>,
    position_invariant: bool,
    /// The first scratch temporary (after the declared ones), allocated at the end.
    scratch: Vec<u16>,
}

const DEF_BASE: u16 = 1000;

fn reg(ty: u8, num: u16) -> Reg {
    Reg { ty, num, rel: None }
}

fn ident(r: Reg) -> Operand {
    Operand {
        reg: r,
        swizzle: [0, 1, 2, 3],
    }
}

fn comp(c: char) -> Option<u8> {
    Some(match c {
        'x' | 'r' => 0,
        'y' | 'g' => 1,
        'z' | 'b' => 2,
        'w' | 'a' => 3,
        _ => return None,
    })
}

fn parse_f32s(s: &str) -> Result<Vec<f32>, String> {
    s.split(',')
        .map(|v| {
            v.trim()
                .parse::<f32>()
                .map_err(|_| format!("bad number {v:?}"))
        })
        .collect()
}

/// `{a, b, ...}` or a scalar as ARB fills them: a scalar is replicated, missing components of a
/// list are (0, 0, 0, 1)'s.
fn literal(s: &str) -> Result<[f32; 4], String> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let v = parse_f32s(inner)?;
        let mut out = [0.0, 0.0, 0.0, 1.0];
        for (i, x) in v.iter().take(4).enumerate() {
            out[i] = *x;
        }
        Ok(out)
    } else {
        let x = s.parse::<f32>().map_err(|_| format!("bad number {s:?}"))?;
        Ok([x; 4])
    }
}

/// Split on commas outside braces and brackets.
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// `name[index]` → (name, index).
fn indexed(s: &str) -> (&str, Option<u16>) {
    match s.find('[') {
        Some(i) => {
            let n = s[i + 1..].trim_end_matches(']').trim().parse().ok();
            (&s[..i], n)
        }
        None => (s, None),
    }
}

impl Parser {
    fn constant(&mut self, c: Const) -> u16 {
        if let Some(&k) = self.by_const.get(&c) {
            return k;
        }
        let k = self.consts.len() as u16;
        self.consts.push(c);
        self.by_const.insert(c, k);
        k
    }

    fn def(&mut self, v: [f32; 4]) -> u16 {
        if let Some(d) = self.defs.iter().find(|d| d.1 == v) {
            return d.0;
        }
        let n = DEF_BASE + self.defs.len() as u16;
        self.defs.push((n, v));
        n
    }

    fn scratch_temp(&mut self, k: usize) -> u16 {
        while self.scratch.len() <= k {
            self.scratch.push(0);
        }
        // Numbered after the declared temporaries once parsing ends (fix_scratch).
        0x4000 + k as u16
    }

    /// A state matrix binding's rows: (matrix, first row, row count).
    fn state_matrix(&self, s: &str) -> Result<(StateMatrix, u8, u8), String> {
        let rest = s
            .strip_prefix("state.matrix.")
            .ok_or_else(|| format!("unsupported state binding {s}"))?;
        // Split on the dots outside brackets: `row[0..3]` is one part (issue 0865).
        let mut parts: Vec<&str> = Vec::new();
        let (mut depth, mut start) = (0u32, 0usize);
        for (i, ch) in rest.char_indices() {
            match ch {
                '[' => depth = depth.saturating_add(1),
                ']' => depth = depth.saturating_sub(1),
                '.' if depth == 0 => {
                    parts.extend(rest.get(start..i));
                    start = i.saturating_add(1);
                }
                _ => {}
            }
        }
        parts.extend(rest.get(start..));
        let mut parts = parts.into_iter();
        let (base, idx) = indexed(parts.next().unwrap_or(""));
        let which = match base {
            "modelview" => MODELVIEW,
            "projection" => PROJECTION,
            "mvp" => MVP,
            "texture" => TEXTURE0 + idx.unwrap_or(0) as u8,
            "program" => 16 + idx.unwrap_or(0) as u8,
            "palette" => 16,
            _ => return Err(format!("unsupported matrix {s}")),
        };
        let mut modifier = 0;
        let (mut first, mut count) = (0u8, 4u8);
        for part in parts {
            let (p, i) = indexed(part);
            match p {
                "inverse" => modifier = 1,
                "transpose" => modifier = 2,
                "invtrans" => modifier = 3,
                // row[a..b] (rows a to b), read below.
                "row" if part.contains("..") => {}
                "row" => {
                    first = i.unwrap_or(0) as u8;
                    count = 1;
                }
                _ => return Err(format!("unsupported matrix part {p} in {s}")),
            }
        }
        // row[a..b]: indexed() didn't parse a range; read it here.
        if let Some(r) = s.find("row[") {
            let inner = &s[r + 4..s[r..].find(']').map_or(s.len(), |e| r + e)];
            if let Some((a, b)) = inner.split_once("..") {
                first = a.trim().parse().unwrap_or(0);
                let last = b.trim().parse::<u8>().unwrap_or(3);
                count = match last.checked_add(1).and_then(|n| n.checked_sub(first)) {
                    Some(n) if n > 0 && last < 4 => n,
                    _ => return Err(format!("bad row range in {s}")),
                };
            }
        }
        Ok((StateMatrix { which, modifier }, first, count))
    }

    /// A binding (the right side of PARAM/ATTRIB/OUTPUT, or an operand written inline) to its
    /// register; for state matrices with several rows, the first row (an array follows).
    fn binding(&mut self, s: &str, write: bool) -> Result<Operand, String> {
        let s = s.trim();
        if s.starts_with('{') || s.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let v = literal(s)?;
            return Ok(ident(reg(reg::CONST, self.def(v))));
        }
        if s.starts_with("program.") {
            let (b, i) = indexed(&s[8..]);
            let n = i.ok_or_else(|| format!("{s}: no index"))?;
            let c = match b {
                "env" => Const::Env(n),
                "local" => Const::Local(n),
                _ => return Err(format!("unsupported binding {s}")),
            };
            return Ok(ident(reg(reg::CONST, self.constant(c))));
        }
        if s.starts_with("state.") {
            let (m, first, _) = self.state_matrix(s)?;
            return Ok(ident(reg(
                reg::CONST,
                self.constant(Const::Matrix(m, first)),
            )));
        }
        let vs = self.stage == Stage::Vertex;
        if let Some(r) = s.strip_prefix("vertex.") {
            if !vs {
                return Err(format!("{s} in a fragment program"));
            }
            let (b, i) = indexed(r);
            let n = match b {
                "position" => 0,
                "weight" => 1,
                "normal" => 2,
                "color" | "color.primary" => 3,
                "color.secondary" => 4,
                "fogcoord" => 5,
                "texcoord" => 8 + i.unwrap_or(0),
                "attrib" => i.ok_or_else(|| format!("{s}: no index"))?,
                _ => return Err(format!("unsupported vertex binding {s}")),
            };
            let n = n.min(15);
            self.inputs |= 1 << n;
            return Ok(ident(reg(reg::INPUT, n)));
        }
        if let Some(r) = s.strip_prefix("fragment.") {
            let (b, i) = indexed(r);
            return Ok(ident(match b {
                "color" | "color.primary" => reg(reg::INPUT, 0),
                "color.secondary" => reg(reg::INPUT, 1),
                "texcoord" => reg(reg::TEXTURE, i.unwrap_or(0)),
                "position" => reg(reg::MISCTYPE, 0),
                _ => return Err(format!("unsupported fragment binding {s}")),
            }));
        }
        if let Some(r) = s.strip_prefix("result.") {
            if !write {
                return Err(format!("{s} read"));
            }
            let (b, i) = indexed(r);
            return Ok(ident(match (vs, b) {
                (true, "position") => reg(reg::RASTOUT, 0),
                (true, "fogcoord") => reg(reg::RASTOUT, 1),
                (true, "pointsize") => reg(reg::RASTOUT, 2),
                (true, "color" | "color.primary" | "color.front" | "color.front.primary") => {
                    reg(reg::ATTROUT, 0)
                }
                (true, "color.secondary" | "color.front.secondary") => reg(reg::ATTROUT, 1),
                (true, "texcoord") => reg(reg::TEXCRDOUT, i.unwrap_or(0)),
                (false, "color") => reg(reg::COLOROUT, 0),
                (false, "depth") => reg(reg::DEPTHOUT, 0),
                _ => return Err(format!("unsupported result binding {s}")),
            }));
        }
        Err(format!("unknown binding {s}"))
    }

    /// Where an operand's binding ends and its swizzle begins: bindings contain dots.
    fn split_swizzle(s: &str) -> (&str, Option<&str>) {
        // A trailing ".xyzw"-like group of 1-4 component letters after the last ']' or name.
        if let Some(dot) = s.rfind('.') {
            let tail = &s[dot + 1..];
            let all =
                !tail.is_empty() && tail.len() <= 4 && tail.chars().all(|c| comp(c).is_some());
            // "color.secondary" etc. have longer tails; "position" is not components.
            if all {
                return (&s[..dot], Some(tail));
            }
        }
        (s, None)
    }

    fn resolve(&mut self, base: &str, write: bool) -> Result<Operand, String> {
        let (name, idx) = indexed(base);
        if let Some(n) = self.names.get(name).copied() {
            return Ok(match (n, idx) {
                (Name::Temp(t), _) => ident(reg(reg::TEMP, t)),
                (Name::Const(c), _) => ident(reg(reg::CONST, c)),
                (Name::Array(c, len), Some(i)) => {
                    if i >= len {
                        return Err(format!("{base}: index past the array"));
                    }
                    ident(reg(reg::CONST, c + i))
                }
                (Name::Array(c, _), None) => ident(reg(reg::CONST, c)),
                (Name::Bound(o), _) => o,
            });
        }
        if base.starts_with("texture") {
            return Err(format!("texture unit {base} as an operand"));
        }
        self.binding(base, write)
    }

    fn src(&mut self, s: &str) -> Result<Src, String> {
        let s = s.trim();
        let (neg, body) = match s.strip_prefix('-') {
            Some(b) => (true, b.trim()),
            None => (false, s.strip_prefix('+').unwrap_or(s).trim()),
        };
        // Inline literals: a scalar or a {..} vector.
        if body.starts_with('{') || body.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            // A scalar may carry a swizzle ("22.0.x"); it selects from the replicated value.
            let body = if body.starts_with('{') {
                body
            } else {
                Self::split_swizzle(body).0
            };
            let v = literal(body)?;
            let r = reg(reg::CONST, self.def(v));
            return Ok(Src {
                reg: r,
                swizzle: [0, 1, 2, 3],
                modifier: if neg { srcmod::NEG } else { srcmod::NONE },
            });
        }
        let (base, sw) = Self::split_swizzle(body);
        let o = self.resolve(base, false)?;
        let mut swizzle = o.swizzle;
        if let Some(sw) = sw {
            let c: Vec<u8> = sw.chars().filter_map(comp).collect();
            let pick: [u8; 4] = if c.len() == 1 {
                [c[0]; 4]
            } else if c.len() == 4 {
                [c[0], c[1], c[2], c[3]]
            } else {
                return Err(format!("{s}: swizzle of {} components", c.len()));
            };
            swizzle = pick.map(|k| o.swizzle[k as usize]);
        }
        Ok(Src {
            reg: o.reg,
            swizzle,
            modifier: if neg { srcmod::NEG } else { srcmod::NONE },
        })
    }

    fn dst(&mut self, s: &str, sat: bool) -> Result<Dst, String> {
        let (base, mask) = Self::split_swizzle(s.trim());
        let o = self.resolve(base, true)?;
        let mask = match mask {
            Some(m) => m.chars().filter_map(comp).fold(0u8, |a, c| a | 1 << c),
            None => 0xf,
        };
        Ok(Dst {
            reg: o.reg,
            mask,
            sat,
            partial: false,
            centroid: false,
            shift: 0,
        })
    }

    fn push(&mut self, op: u16, dst: Dst, src: Vec<Src>) {
        self.ins.push(Ins {
            op,
            control: 0,
            coissue: false,
            predicate: None,
            dst: Some(dst),
            src,
            decl: None,
            values: [0; 4],
        });
    }

    fn statement(&mut self, st: &str) -> Result<bool, String> {
        let st = st.trim();
        if st.is_empty() {
            return Ok(true);
        }
        let (word, rest) = match st.find(|c: char| c.is_whitespace()) {
            Some(i) => (&st[..i], st[i..].trim()),
            None => (st, ""),
        };
        match word {
            "END" => return Ok(false),
            "OPTION" => {
                if rest == "ARB_position_invariant" {
                    self.position_invariant = true;
                }
            }
            "TEMP" | "ADDRESS" => {
                for n in rest.split(',') {
                    let n = n.trim();
                    if word == "ADDRESS" {
                        continue;
                    }
                    self.names.insert(n.to_string(), Name::Temp(self.temps));
                    self.temps += 1;
                }
            }
            "PARAM" => {
                let (lhs, rhs) = rest
                    .split_once('=')
                    .ok_or_else(|| format!("PARAM without '=': {st}"))?;
                let (name, size) = indexed(lhs.trim());
                let rhs = rhs.trim();
                let is_array = lhs.contains('[');
                if !is_array {
                    let o = self.binding(rhs, false)?;
                    let Reg { ty, num, .. } = o.reg;
                    if ty != reg::CONST {
                        return Err(format!("PARAM {name} bound to a non-constant"));
                    }
                    self.names.insert(name.to_string(), Name::Const(num));
                } else {
                    // { binding, ... }: each binding may be several rows (a whole matrix).
                    let inner = rhs
                        .strip_prefix('{')
                        .and_then(|x| x.strip_suffix('}'))
                        .unwrap_or(rhs);
                    let mut regs = Vec::new();
                    for item in split_args(inner) {
                        if item.starts_with("state.matrix") {
                            let (m, first, count) = self.state_matrix(&item)?;
                            for r in first..first + count {
                                regs.push(self.constant(Const::Matrix(m, r)));
                            }
                        } else if item.starts_with("program.") && item.contains("..") {
                            let (b, _) = indexed(&item[8..]);
                            let r = &item[item.find('[').unwrap() + 1..item.len() - 1];
                            let (a, z) = r.split_once("..").unwrap();
                            let (a, z): (u16, u16) =
                                (a.trim().parse().unwrap_or(0), z.trim().parse().unwrap_or(0));
                            for n in a..=z {
                                let c = if b == "env" {
                                    Const::Env(n)
                                } else {
                                    Const::Local(n)
                                };
                                regs.push(self.constant(c));
                            }
                        } else {
                            regs.push(self.binding(&item, false)?.reg.num);
                        }
                    }
                    let _ = size;
                    // Arrays must be consecutive registers: copy them if they aren't.
                    let consecutive = regs.windows(2).all(|w| w[1] == w[0] + 1);
                    if !consecutive || regs.iter().any(|&r| r >= DEF_BASE) {
                        return Err(format!(
                            "PARAM array {name} of non-consecutive bindings (not supported)"
                        ));
                    }
                    self.names.insert(
                        name.to_string(),
                        Name::Array(regs.first().copied().unwrap_or(0), regs.len() as u16),
                    );
                }
            }
            "ATTRIB" | "OUTPUT" => {
                let (lhs, rhs) = rest
                    .split_once('=')
                    .ok_or_else(|| format!("{word} without '=': {st}"))?;
                let o = self.binding(rhs.trim(), word == "OUTPUT")?;
                self.names.insert(lhs.trim().to_string(), Name::Bound(o));
            }
            "ALIAS" => {
                let (lhs, rhs) = rest
                    .split_once('=')
                    .ok_or_else(|| format!("ALIAS without '=': {st}"))?;
                let n = self
                    .names
                    .get(rhs.trim())
                    .copied()
                    .ok_or_else(|| format!("ALIAS of unknown {rhs}"))?;
                self.names.insert(lhs.trim().to_string(), n);
            }
            _ => self.instruction(word, rest)?,
        }
        Ok(true)
    }

    fn instruction(&mut self, word: &str, rest: &str) -> Result<(), String> {
        let (name, sat) = match word.strip_suffix("_SAT") {
            Some(n) => (n, true),
            None => (word, false),
        };
        let args = split_args(rest);
        let need = |n: usize| -> Result<(), String> {
            if args.len() < n {
                Err(format!("{word}: {} operands, {n} wanted", args.len()))
            } else {
                Ok(())
            }
        };
        let simple = |name: &str| -> Option<(u16, usize)> {
            Some(match name {
                "ABS" => (op::ABS, 1),
                "ADD" => (op::ADD, 2),
                "DP3" => (op::DP3, 2),
                "DP4" => (op::DP4, 2),
                "DST" => (op::DST, 2),
                "FRC" => (op::FRC, 1),
                "LIT" => (op::LIT, 1),
                "LRP" => (op::LRP, 3),
                "MAD" => (op::MAD, 3),
                "MAX" => (op::MAX, 2),
                "MIN" => (op::MIN, 2),
                "MOV" => (op::MOV, 1),
                "MUL" => (op::MUL, 2),
                "SGE" => (op::SGE, 2),
                "SLT" => (op::SLT, 2),
                "SUB" => (op::SUB, 2),
                "XPD" => (op::CRS, 2),
                _ => return None,
            })
        };
        let scalar = |name: &str| -> Option<(u16, usize)> {
            Some(match name {
                "RCP" => (op::RCP, 1),
                "RSQ" => (op::RSQ, 1),
                "EX2" => (op::EXP, 1),
                "LG2" => (op::LOG, 1),
                "POW" => (op::POW, 2),
                _ => return None,
            })
        };
        if let Some((o, n)) = simple(name) {
            need(n + 1)?;
            let d = self.dst(&args[0], sat)?;
            let s = (1..=n)
                .map(|k| self.src(&args[k]))
                .collect::<Result<Vec<_>, _>>()?;
            return self.emit(o, d, s);
        }
        if let Some((o, n)) = scalar(name) {
            need(n + 1)?;
            let d = self.dst(&args[0], sat)?;
            let mut s = (1..=n)
                .map(|k| self.src(&args[k]))
                .collect::<Result<Vec<_>, _>>()?;
            for x in &mut s {
                x.swizzle = [x.swizzle[0]; 4];
            }
            return self.emit(o, d, s);
        }
        match name {
            "CMP" => {
                need(4)?;
                let d = self.dst(&args[0], sat)?;
                let (a, b, c) = (
                    self.src(&args[1])?,
                    self.src(&args[2])?,
                    self.src(&args[3])?,
                );
                self.emit(op::CMP, d, vec![a, c, b])
            }
            "DPH" => {
                need(3)?;
                let d = self.dst(&args[0], sat)?;
                let (a, b) = (self.src(&args[1])?, self.src(&args[2])?);
                let t = self.scratch_temp(0);
                let td = Dst {
                    reg: reg(reg::TEMP, t),
                    mask: 1,
                    sat: false,
                    partial: false,
                    centroid: false,
                    shift: 0,
                };
                self.push(op::DP3, td, vec![a, b]);
                let tx = Src {
                    reg: reg(reg::TEMP, t),
                    swizzle: [0; 4],
                    modifier: srcmod::NONE,
                };
                let bw = Src {
                    swizzle: [b.swizzle[3]; 4],
                    ..b
                };
                self.emit(op::ADD, d, vec![tx, bw])
            }
            "FLR" => {
                need(2)?;
                let d = self.dst(&args[0], sat)?;
                let a = self.src(&args[1])?;
                let t = self.scratch_temp(0);
                let td = Dst {
                    reg: reg(reg::TEMP, t),
                    mask: 0xf,
                    sat: false,
                    partial: false,
                    centroid: false,
                    shift: 0,
                };
                self.push(op::FRC, td, vec![a]);
                let tf = Src {
                    reg: reg(reg::TEMP, t),
                    swizzle: [0, 1, 2, 3],
                    modifier: srcmod::NONE,
                };
                self.emit(op::SUB, d, vec![a, tf])
            }
            "KIL" => {
                need(1)?;
                let s = self.src(&args[0])?;
                // texkill reads a register's components as they are: copy a swizzled or
                // negated operand first.
                let r = if s.is_identity() && s.modifier == srcmod::NONE && s.reg.ty == reg::TEMP {
                    s.reg
                } else {
                    let t = self.scratch_temp(1);
                    let td = Dst {
                        reg: reg(reg::TEMP, t),
                        mask: 0xf,
                        sat: false,
                        partial: false,
                        centroid: false,
                        shift: 0,
                    };
                    self.push(op::MOV, td, vec![s]);
                    reg(reg::TEMP, t)
                };
                let d = Dst {
                    reg: r,
                    mask: 0xf,
                    sat: false,
                    partial: false,
                    centroid: false,
                    shift: 0,
                };
                self.ins.push(Ins {
                    op: op::TEXKILL,
                    control: 0,
                    coissue: false,
                    predicate: None,
                    dst: Some(d),
                    src: Vec::new(),
                    decl: None,
                    values: [0; 4],
                });
                Ok(())
            }
            "TEX" | "TXP" | "TXB" => {
                need(4)?;
                let d = self.dst(&args[0], sat)?;
                let coord = self.src(&args[1])?;
                let (t, unit) = indexed(args[2].trim());
                if t != "texture" {
                    return Err(format!("{word}: {} is not a texture unit", args[2]));
                }
                let unit = unit.unwrap_or(0).min(15);
                let ty = match args[3].trim() {
                    "CUBE" => 3,
                    "3D" => 4,
                    _ => 2,
                };
                if !self.textures.iter().any(|x| x.0 == unit as u8) {
                    self.textures.push((unit as u8, ty));
                }
                let samp = Src {
                    reg: reg(reg::SAMPLER, unit),
                    swizzle: [0, 1, 2, 3],
                    modifier: srcmod::NONE,
                };
                self.ins.push(Ins {
                    op: op::TEX,
                    control: match name {
                        "TXP" => 1,
                        "TXB" => 2,
                        _ => 0,
                    },
                    coissue: false,
                    predicate: None,
                    dst: Some(d),
                    src: vec![coord, samp],
                    decl: None,
                    values: [0; 4],
                });
                Ok(())
            }
            _ => Err(format!("unsupported instruction {word}")),
        }
    }

    /// Append an instruction; a write of result.depth goes to oDepth's x (the emitter writes x).
    fn emit(&mut self, o: u16, mut d: Dst, mut s: Vec<Src>) -> Result<(), String> {
        if d.reg.ty == reg::DEPTHOUT && d.mask & 4 != 0 {
            for x in &mut s {
                x.swizzle = [x.swizzle[2]; 4];
            }
            d.mask = 1;
        }
        self.push(o, d, s);
        Ok(())
    }

    /// Number the scratch temporaries after the declared ones.
    fn fix_scratch(&mut self) {
        let base = self.temps;
        let fix = |r: &mut Reg| {
            if r.ty == reg::TEMP && r.num >= 0x4000 {
                r.num = base + (r.num - 0x4000);
            }
        };
        for i in &mut self.ins {
            if let Some(d) = &mut i.dst {
                fix(&mut d.reg);
            }
            for s in &mut i.src {
                fix(&mut s.reg);
            }
        }
    }
}

/// Parse a program string (one `!!ARBvp1.0` or `!!ARBfp1.0` program, to its END).
pub fn parse(text: &str) -> Result<Program, String> {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\0');
    let (stage, body) = if let Some(b) = text.strip_prefix("!!ARBvp1.0") {
        (Stage::Vertex, b)
    } else if let Some(b) = text.strip_prefix("!!ARBfp1.0") {
        (Stage::Pixel, b)
    } else {
        return Err(format!(
            "not an ARB program: {:?}",
            &text[..text.len().min(20)]
        ));
    };
    // Comments run to the end of the line.
    let clean: String = body
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let mut p = Parser {
        stage,
        names: HashMap::new(),
        temps: 0,
        consts: Vec::new(),
        by_const: HashMap::new(),
        defs: Vec::new(),
        ins: Vec::new(),
        inputs: 0,
        textures: Vec::new(),
        position_invariant: false,
        scratch: Vec::new(),
    };
    let mut ended = false;
    for st in clean.split(';') {
        // "END" has no semicolon after it.
        let st = st.trim();
        let (st, end) = match st.strip_suffix("END") {
            Some(s) if s.is_empty() || s.ends_with(char::is_whitespace) => (s, true),
            _ => (st, false),
        };
        if !p.statement(st)? {
            ended = true;
            break;
        }
        if end {
            ended = true;
            break;
        }
    }
    if !ended {
        return Err("no END".into());
    }
    p.fix_scratch();
    let mut ins = Vec::new();
    // Declarations first: the defs, inputs and samplers.
    for &(n, v) in &p.defs {
        ins.push(Ins {
            op: op::DEF,
            control: 0,
            coissue: false,
            predicate: None,
            dst: Some(Dst {
                reg: reg(reg::CONST, n),
                mask: 0xf,
                sat: false,
                partial: false,
                centroid: false,
                shift: 0,
            }),
            src: Vec::new(),
            decl: None,
            values: v.map(f32::to_bits),
        });
    }
    let decl = |r: Reg, usage: u8, index: u8, texture_type: u8| Ins {
        op: op::DCL,
        control: 0,
        coissue: false,
        predicate: None,
        dst: Some(Dst {
            reg: r,
            mask: 0xf,
            sat: false,
            partial: false,
            centroid: false,
            shift: 0,
        }),
        src: Vec::new(),
        decl: Some(Decl {
            usage,
            index,
            texture_type,
        }),
        values: [0; 4],
    };
    let mut prologue = Vec::new();
    if stage == Stage::Vertex {
        if p.position_invariant {
            p.inputs |= 1;
            let rows: Vec<u16> = (0..4)
                .map(|r| {
                    p.constant(Const::Matrix(
                        StateMatrix {
                            which: MVP,
                            modifier: 0,
                        },
                        r,
                    ))
                })
                .collect();
            for (k, &c) in rows.iter().enumerate() {
                prologue.push(Ins {
                    op: op::DP4,
                    control: 0,
                    coissue: false,
                    predicate: None,
                    dst: Some(Dst {
                        reg: reg(reg::RASTOUT, 0),
                        mask: 1 << k,
                        sat: false,
                        partial: false,
                        centroid: false,
                        shift: 0,
                    }),
                    src: vec![
                        Src {
                            reg: reg(reg::INPUT, 0),
                            swizzle: [0, 1, 2, 3],
                            modifier: srcmod::NONE,
                        },
                        Src {
                            reg: reg(reg::CONST, c),
                            swizzle: [0, 1, 2, 3],
                            modifier: srcmod::NONE,
                        },
                    ],
                    decl: None,
                    values: [0; 4],
                });
            }
        }
        for n in 0..16u16 {
            if p.inputs & (1 << n) != 0 {
                let (u, i) = match n {
                    0 => (shader::usage::POSITION, 0),
                    1 => (shader::usage::BLENDWEIGHT, 0),
                    2 => (shader::usage::NORMAL, 0),
                    3 => (shader::usage::COLOR, 0),
                    4 => (shader::usage::COLOR, 1),
                    5 => (shader::usage::FOG, 0),
                    8..=15 => (shader::usage::TEXCOORD, (n - 8) as u8),
                    _ => (shader::usage::TEXCOORD, 8 + n as u8),
                };
                ins.push(decl(reg(reg::INPUT, n), u, i, 0));
            }
        }
    } else {
        for &(unit, ty) in &p.textures {
            ins.push(decl(reg(reg::SAMPLER, unit as u16), 0, 0, ty));
        }
    }
    ins.extend(prologue);
    ins.extend(p.ins);
    Ok(Program {
        shader: Shader {
            version: Version {
                stage,
                major: 2,
                minor: 0,
            },
            ins,
        },
        consts: p.consts,
        textures: p.textures,
        inputs: p.inputs,
        position_invariant: p.position_invariant,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const VP: &str = "!!ARBvp1.0 OPTION ARB_position_invariant ;
TEMP R0, R1;
PARAM d = { 0, 0.5, 0, 1 };
PARAM mv[4] = { state.matrix.modelview };
SUB R0, program.env[4], vertex.position;
DP3 result.texcoord[0].x, vertex.attrib[9], R0;
RSQ R1, R1.x;
DPH R1.y, R0, mv[1];
MOV result.texcoord[1], d;
MAD result.color, vertex.color, program.env[16].x, program.env[16].y;
END";

    #[test]
    fn vertex_program() {
        let p = parse(VP).unwrap();
        assert!(p.position_invariant);
        assert_eq!(p.inputs, 1 | 1 << 3 | 1 << 9);
        assert_eq!(
            p.consts[..2],
            [
                Const::Matrix(
                    StateMatrix {
                        which: MODELVIEW,
                        modifier: 0
                    },
                    0
                ),
                Const::Matrix(
                    StateMatrix {
                        which: MODELVIEW,
                        modifier: 0
                    },
                    1
                ),
            ]
        );
        assert!(p.consts.contains(&Const::Env(4)));
        // RSQ's operand is replicated.
        let rsq = p.shader.ins.iter().find(|i| i.op == op::RSQ).unwrap();
        assert_eq!(rsq.src[0].swizzle, [0; 4]);
    }

    /// ARB_vertex_program's `state.matrix.<name>.row[a..b]` binding is rows a to b (issue
    /// 0865: the range split on its dots and failed to parse); a reversed or out-of-range
    /// range is an error.
    #[test]
    fn state_matrix_row_range() {
        let vp = "!!ARBvp1.0
PARAM mvp[4] = { state.matrix.mvp.row[0..3] };
PARAM t[2] = { state.matrix.texture[1].transpose.row[1..2] };
DP4 result.position.x, vertex.position, mvp[0];
DP4 result.position.y, vertex.position, t[1];
END";
        let p = parse(vp).unwrap();
        let mvp = |r| {
            Const::Matrix(
                StateMatrix {
                    which: MVP,
                    modifier: 0,
                },
                r,
            )
        };
        assert!(p.consts.contains(&mvp(0)));
        let t = Const::Matrix(
            StateMatrix {
                which: TEXTURE0 + 1,
                modifier: 2,
            },
            2,
        );
        assert!(p.consts.contains(&t));
        let bad = "!!ARBvp1.0
PARAM m[2] = { state.matrix.mvp.row[3..1] };
MOV result.position, m[0];
END";
        assert!(parse(bad).is_err());
    }

    const FP: &str = "!!ARBfp1.0
OPTION ARB_precision_hint_fastest;
TEMP a, b;
PARAM s = 0.003;
TEX a, fragment.texcoord[0], texture[0], CUBE;
TXP b, fragment.texcoord[3], texture[3], 2D;
MAD_SAT a.xyz, a, s, -b;
CMP a, a, b, a;
KIL a.w;
MUL result.color.xyz, a, program.local[2];
MOV result.depth.z, fragment.position.z;
END
";

    #[test]
    fn fragment_program() {
        let p = parse(FP).unwrap();
        assert_eq!(p.textures, vec![(0, 3), (3, 2)]);
        assert_eq!(p.consts, vec![Const::Local(2)]);
        let mad = p.shader.ins.iter().find(|i| i.op == op::MAD).unwrap();
        assert!(mad.dst.unwrap().sat);
        assert_eq!(mad.dst.unwrap().mask, 7);
        assert_eq!(mad.src[2].modifier, srcmod::NEG);
        let txp = p
            .shader
            .ins
            .iter()
            .find(|i| i.op == op::TEX && i.control == 1);
        assert!(txp.is_some());
        let depth = p
            .shader
            .ins
            .iter()
            .find(|i| i.dst.is_some_and(|d| d.reg.ty == reg::DEPTHOUT))
            .unwrap();
        assert_eq!(depth.src[0].swizzle, [2; 4]);
        assert_eq!(depth.dst.unwrap().mask, 1);
    }

    /// THESEUS_GLPROGS=<dir of .vp/.vfp/.fp files>: every program through the parser and the
    /// WGSL emitter, validated with naga. Skipped without it (the files aren't in the tree).
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn corpus() {
        let Ok(dir) = envvar::var("THESEUS_GLPROGS") else {
            return;
        };
        let (mut n, mut bad) = (0, Vec::new());
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        names.sort();
        for path in names {
            let text = std::fs::read_to_string(&path).unwrap();
            // Files hold a vertex and a fragment program each, as the engine splits them.
            let mut at = 0;
            let starts: Vec<usize> = text.match_indices("!!ARB").map(|m| m.0).collect();
            for (k, &s) in starts.iter().enumerate() {
                let end = starts.get(k + 1).copied().unwrap_or(text.len());
                let prog = &text[s..end];
                at += 1;
                n += 1;
                let name = format!("{}#{at}", path.file_name().unwrap().to_string_lossy());
                match parse(prog) {
                    Err(e) => bad.push(format!("{name}: {e}")),
                    Ok(p) => {
                        let wgsl = match p.shader.version.stage {
                            Stage::Vertex => super::super::program_wgsl_vertex(&p),
                            Stage::Pixel => super::super::program_wgsl_fragment(&p, 0),
                        };
                        match wgsl {
                            Err(e) => bad.push(format!("{name}: {e}")),
                            Ok(w) => {
                                if let Err(e) = validate(&w) {
                                    bad.push(format!("{name}: {e}\n{w}"));
                                }
                            }
                        }
                    }
                }
            }
        }
        for b in &bad {
            eprintln!("{b}");
        }
        eprintln!("ARB corpus: {n} programs, {} failed", bad.len());
        assert!(bad.is_empty());
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn validate(w: &str) -> Result<(), String> {
        let m = naga::front::wgsl::parse_str(w).map_err(|e| e.emit_to_string(w))?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)
        .map_err(|e| e.emit_to_string(w))?;
        Ok(())
    }
}
