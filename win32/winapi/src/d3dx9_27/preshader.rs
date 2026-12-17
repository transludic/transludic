// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/preshader.c dlls/d3dx9_36/shader.c (LGPL-2.1-or-later)
// A port of Wine's preshader and constant table parser. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/preshader.c:
//   Copyright 2016 Paul Gofman
// Wine 12.0-rc1 dlls/d3dx9_36/shader.c:
//   Copyright 2008 Luis Busquets
//   Copyright 2009 Matteo Bruni
//   Copyright 2011 Travis Athougies
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! D3DX effect parameter evaluation: shader constant tables (CTAB), the preshader (FXLC)
//! evaluator, and the uploads of parameters to shader constants. Ported from Wine's
//! dlls/d3dx9_36/preshader.c and the constant table parser in shader.c (LGPL; read and ported).

use super::fx::{
    Effect, Error, Op, PC_MATRIX_COLUMNS, PC_MATRIX_ROWS, PC_OBJECT, PC_SCALAR, PC_STRUCT,
    PC_VECTOR, PT_BOOL, PT_FLOAT, PT_INT, PT_PIXELSHADER, PT_VERTEXSHADER, PT_VOID, convert,
    is_sampler,
};

// D3DXREGISTER_SET.
const RS_BOOL: u32 = 0;
const RS_INT4: u32 = 1;
const RS_FLOAT4: u32 = 2;
const RS_SAMPLER: u32 = 3;
/// D3DXPC_FORCE_DWORD: marks preshader outputs in a shader's constant sets.
const PC_FORCE_DWORD: u32 = 0x7fff_ffff;

// Register tables.
const T_IMMED: usize = 0;
const T_CONST: usize = 1;
const T_INPUT: usize = 2;
const T_OCONST: usize = 3;
const T_OBCONST: usize = 4;
const T_OICONST: usize = 5;
const T_TEMP: usize = 6;
const T_COUNT: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Vt {
    Float,
    Double,
    Int,
    Bool,
}

fn table_type(t: usize) -> Vt {
    match t {
        T_IMMED => Vt::Double,
        T_OBCONST => Vt::Bool,
        T_OICONST => Vt::Int,
        _ => Vt::Float,
    }
}

fn param_vt(ty: u32) -> Option<Vt> {
    match ty {
        PT_FLOAT => Some(Vt::Float),
        PT_INT => Some(Vt::Int),
        PT_BOOL => Some(Vt::Bool),
        _ => None,
    }
}

/// Register index of a component offset (bool tables have one component per register).
fn reg_of(t: usize, offset: u32) -> u32 {
    if t == T_OBCONST { offset } else { offset >> 2 }
}

/// Component offset of a register.
fn off_of(t: usize, reg: u32) -> u32 {
    if t == T_OBCONST { reg } else { reg << 2 }
}

fn comps(t: usize) -> u32 {
    off_of(t, 1)
}

/// A constant of a shader's constant table (D3DXCONSTANT_DESC), with its elements or members.
#[derive(Clone, Debug, Default)]
pub struct ConstDesc {
    pub name: String,
    pub register_set: u32,
    pub register_index: u32,
    pub register_count: u32,
    pub class: u32,
    pub ty: u32,
    pub rows: u32,
    pub columns: u32,
    pub elements: u32,
    pub struct_members: u32,
    pub reserved: u16,
    pub members: Vec<ConstDesc>,
    /// Where in the CTAB its name and default value are (D3DXCONSTANT_DESC Name and
    /// DefaultValue point there), and D3DXCONSTANT_DESC Bytes: for ID3DXConstantTable.
    pub name_offset: u32,
    pub default_offset: Option<u32>,
    pub bytes: u32,
}

fn rd(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap()))
        .unwrap_or(0)
}

fn rd16(b: &[u8], off: usize) -> u16 {
    b.get(off..off + 2)
        .map(|x| u16::from_le_bytes(x.try_into().unwrap()))
        .unwrap_or(0)
}

fn str_at(b: &[u8], off: usize) -> String {
    super::fx::cstr(b.get(off..).unwrap_or(&[]))
}

/// Wine's find_bytecode_comment: a comment section of `fourcc` in `words` (after the version).
fn find_comment(words: &[u32], fourcc: u32) -> Option<&[u32]> {
    let mut i = 0;
    while words.len() - i > 2 && words[i] & 0xffff == 0xfffe {
        let size = (words[i] >> 16) as usize;
        if size == 0 || size + 1 > words.len() - i {
            break;
        }
        if words[i + 1] == fourcc {
            return Some(&words[i + 2..i + 1 + size]);
        }
        i += size + 1;
    }
    None
}

fn words_of(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn bytes_of(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// How much of a CTAB's type tree parse_ctab_type may walk: a struct member may point back at
/// its own type (or members nest 4096 wide, level after level), which Wine would recurse into
/// until its stack ran out. Past either bound the table is D3DXERR_INVALIDDATA instead.
struct Budget {
    nodes: u32,
    depth: u32,
    exceeded: bool,
}

const MAX_CTAB_NODES: u32 = 65536;
const MAX_CTAB_DEPTH: u32 = 64;

/// Wine's parse_ctab_constant_type (dlls/d3dx9_36/shader.c): `offset` is the default value's
/// offset in the CTAB, advanced past each leaf as Wine does.
#[allow(clippy::too_many_arguments)]
fn parse_ctab_type(
    budget: &mut Budget,
    ctab: &[u8],
    typeoff: usize,
    is_element: bool,
    index: u32,
    max_index: u32,
    name_offset: u32,
    regset: u32,
    offset: &mut Option<u32>,
) -> ConstDesc {
    let class = rd16(ctab, typeoff) as u32;
    let ty = rd16(ctab, typeoff.wrapping_add(2)) as u32;
    let rows = rd16(ctab, typeoff.wrapping_add(4)) as u32;
    let columns = rd16(ctab, typeoff.wrapping_add(6)) as u32;
    let elements = rd16(ctab, typeoff.wrapping_add(8)) as u32;
    let struct_members = rd16(ctab, typeoff.wrapping_add(10)) as u32;
    let member_info = rd(ctab, typeoff.wrapping_add(12)) as usize;
    budget.nodes = budget.nodes.saturating_add(1);
    if budget.nodes > MAX_CTAB_NODES || budget.depth > MAX_CTAB_DEPTH {
        budget.exceeded = true;
    }
    let mut c = ConstDesc {
        name: str_at(ctab, name_offset as usize),
        name_offset,
        default_offset: *offset,
        register_set: regset,
        register_index: index,
        class,
        ty,
        rows,
        columns,
        elements: if is_element { 1 } else { elements },
        struct_members,
        ..Default::default()
    };
    // Wine's WORD size: register counts wrap at 16 bits as Wine's do.
    let mut size: u16 = 0;
    let count = if elements > 1 && !is_element {
        elements
    } else if class == PC_STRUCT && struct_members != 0 {
        struct_members
    } else {
        0
    };
    if count != 0 && !budget.exceeded {
        budget.depth = budget.depth.saturating_add(1);
        for i in 0..count.min(4096) {
            if budget.exceeded {
                break;
            }
            // Wine's WORD index.
            let sub_index = index.wrapping_add(u32::from(size)) & 0xffff;
            let m = if class == PC_STRUCT && !(elements > 1 && !is_element) {
                let mi = member_info.wrapping_add(8usize.wrapping_mul(i as usize));
                parse_ctab_type(
                    budget,
                    ctab,
                    rd(ctab, mi.wrapping_add(4)) as usize,
                    false,
                    sub_index,
                    max_index,
                    rd(ctab, mi),
                    regset,
                    offset,
                )
            } else {
                parse_ctab_type(
                    budget,
                    ctab,
                    typeoff,
                    true,
                    sub_index,
                    max_index,
                    name_offset,
                    regset,
                    offset,
                )
            };
            size = size.wrapping_add(m.register_count as u16);
            c.members.push(m);
        }
        budget.depth = budget.depth.saturating_sub(1);
    } else {
        size = columns.wrapping_mul(rows) as u16;
        let mut offsetdiff = columns.wrapping_mul(rows);
        match regset {
            RS_FLOAT4 | RS_INT4 => match class {
                PC_VECTOR => {
                    size = 1;
                    offsetdiff = rows.wrapping_mul(4);
                }
                PC_SCALAR => offsetdiff = rows.wrapping_mul(4),
                PC_MATRIX_ROWS => {
                    offsetdiff = rows.wrapping_mul(4);
                    size = rows as u16;
                }
                PC_MATRIX_COLUMNS => {
                    offsetdiff = columns.wrapping_mul(4);
                    size = columns as u16;
                }
                _ => {}
            },
            RS_SAMPLER => size = 1,
            _ => {}
        }
        // Wine's WORD offsetdiff, in bytes.
        if let Some(o) = offset.as_mut() {
            *o = o.wrapping_add(u32::from(offsetdiff as u16).wrapping_mul(4));
        }
    }
    c.register_count = max_index.saturating_sub(index).min(u32::from(size));
    c.bytes = 4u32
        .wrapping_mul(c.elements)
        .wrapping_mul(rows)
        .wrapping_mul(columns);
    c
}

/// A shader's constant table (D3DXGetShaderConstantTable), or None without one.
pub fn parse_ctab(words: &[u32]) -> Option<Vec<ConstDesc>> {
    let data = find_comment(words.get(1..)?, u32::from_le_bytes(*b"CTAB"))?;
    let ctab = bytes_of(data);
    if rd(&ctab, 0) != 28 {
        return None;
    }
    parse_ctab_constants(&ctab)
}

/// The constants of a CTAB (its D3DXSHADER_CONSTANTTABLE header checked by the caller); None
/// when its type tree is past the Budget (D3DXERR_INVALIDDATA for the caller).
/// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderConstantTableEx (the constant loop).
pub fn parse_ctab_constants(ctab: &[u8]) -> Option<Vec<ConstDesc>> {
    let mut budget = Budget {
        nodes: 0,
        depth: 0,
        exceeded: false,
    };
    let constants = rd(ctab, 12);
    let info = rd(ctab, 16) as usize;
    let mut out = Vec::new();
    for i in 0..constants.min(4096) {
        let ci = info.wrapping_add(20usize.wrapping_mul(i as usize));
        let regset = rd16(ctab, ci.wrapping_add(4)) as u32;
        let regindex = rd16(ctab, ci.wrapping_add(6)) as u32;
        let regcount = rd16(ctab, ci.wrapping_add(8)) as u32;
        let reserved = rd16(ctab, ci.wrapping_add(10));
        let typeinfo = rd(ctab, ci.wrapping_add(12)) as usize;
        let mut offset = Some(rd(ctab, ci.wrapping_add(16))).filter(|o| *o != 0);
        let mut c = parse_ctab_type(
            &mut budget,
            ctab,
            typeinfo,
            false,
            regindex,
            // Wine's WORD max_index.
            regindex.wrapping_add(regcount) & 0xffff,
            rd(ctab, ci),
            regset,
            &mut offset,
        );
        if regset == RS_INT4 {
            c.register_count = regcount;
        }
        c.reserved = reserved;
        out.push(c);
        if budget.exceeded {
            // Wine would recurse until its stack ran out (a crash); refused instead.
            crate::faked::faked!(
                kind: "differs",
                "d3dx9",
                "a constant table's type tree past 65536 nodes or 64 levels (a self-referential struct): D3DXERR_INVALIDDATA where Wine's recursion overflows its stack"
            );
            return None;
        }
    }
    Some(out)
}

#[derive(Clone, Debug)]
pub struct ConstSet {
    pub register_index: u32,
    pub register_count: u32,
    pub table: usize,
    pub constant_class: u32,
    pub param: Option<usize>,
    pub element_count: u32,
    pub direct_copy: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ConstTab {
    /// The table's constants and the parameters they come from.
    pub inputs: Vec<(ConstDesc, Option<usize>)>,
    pub const_set: Vec<ConstSet>,
    pub update_version: u64,
    /// Preshader inputs (false) or shader constants (true): which tables register sets map to.
    pub shader: bool,
}

impl ConstTab {
    fn regset_table(&self, regset: u32) -> usize {
        match regset {
            RS_BOOL => T_OBCONST,
            RS_INT4 => T_OICONST,
            RS_FLOAT4 => {
                if self.shader {
                    T_OCONST
                } else {
                    T_CONST
                }
            }
            _ => T_COUNT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Reg {
    table: usize,
    offset: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Operand {
    reg: Reg,
    index: Option<Reg>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PresOp {
    Mov,
    Neg,
    Rcp,
    Frc,
    Exp,
    Log,
    Rsq,
    Sin,
    Cos,
    Asin,
    Acos,
    Atan,
    Min,
    Max,
    Lt,
    Ge,
    Add,
    Mul,
    Atan2,
    Div,
    Cmp,
    Dot,
    DotSwiz6,
    DotSwiz8,
}

/// (opcode, inputs, operates on all components at once, op).
const OPS: &[(u32, usize, bool, PresOp)] = &[
    (0x100, 1, false, PresOp::Mov),
    (0x101, 1, false, PresOp::Neg),
    (0x103, 1, false, PresOp::Rcp),
    (0x104, 1, false, PresOp::Frc),
    (0x105, 1, false, PresOp::Exp),
    (0x106, 1, false, PresOp::Log),
    (0x107, 1, false, PresOp::Rsq),
    (0x108, 1, false, PresOp::Sin),
    (0x109, 1, false, PresOp::Cos),
    (0x10a, 1, false, PresOp::Asin),
    (0x10b, 1, false, PresOp::Acos),
    (0x10c, 1, false, PresOp::Atan),
    (0x200, 2, false, PresOp::Min),
    (0x201, 2, false, PresOp::Max),
    (0x202, 2, false, PresOp::Lt),
    (0x203, 2, false, PresOp::Ge),
    (0x204, 2, false, PresOp::Add),
    (0x205, 2, false, PresOp::Mul),
    (0x206, 2, false, PresOp::Atan2),
    (0x208, 2, false, PresOp::Div),
    (0x300, 3, false, PresOp::Cmp),
    (0x500, 2, true, PresOp::Dot),
    (0x70e, 6, false, PresOp::DotSwiz6),
    (0x70e, 8, false, PresOp::DotSwiz8),
];

fn signed_nan(v: f64) -> f64 {
    if v.is_nan() {
        f64::from_bits(0xfff8_0000_0000_0000)
    } else {
        v
    }
}

fn exec_op(op: PresOp, a: &[f64], n: usize) -> f64 {
    let dot = |n: usize| (0..n).map(|i| a[i] * a[i + n]).sum::<f64>();
    match op {
        PresOp::Mov => a[0],
        PresOp::Neg => -a[0],
        PresOp::Rcp => 1.0 / a[0],
        PresOp::Frc => a[0] - a[0].floor(),
        PresOp::Exp => 2f64.powf(a[0]),
        PresOp::Log => {
            let v = a[0].abs();
            if v == 0.0 { 0.0 } else { v.log2() }
        }
        PresOp::Rsq => {
            let v = a[0].abs();
            if v == 0.0 {
                f64::INFINITY
            } else {
                1.0 / v.sqrt()
            }
        }
        PresOp::Sin => a[0].sin(),
        PresOp::Cos => a[0].cos(),
        PresOp::Asin => signed_nan(a[0].asin()),
        PresOp::Acos => signed_nan(a[0].acos()),
        PresOp::Atan => a[0].atan(),
        PresOp::Min => a[0].min(a[1]),
        PresOp::Max => a[0].max(a[1]),
        PresOp::Lt => (a[0] < a[1]) as u32 as f64,
        PresOp::Ge => (a[0] >= a[1]) as u32 as f64,
        PresOp::Add => a[0] + a[1],
        PresOp::Mul => a[0] * a[1],
        PresOp::Atan2 => a[0].atan2(a[1]),
        // Native d3dx: always 0 (the compiler emits rcp + mul instead).
        PresOp::Div => 0.0,
        PresOp::Cmp => {
            if a[0] >= 0.0 {
                a[1]
            } else {
                a[2]
            }
        }
        PresOp::Dot => dot(n),
        PresOp::DotSwiz6 => dot(3),
        PresOp::DotSwiz8 => dot(4),
    }
}

#[derive(Clone, Debug)]
struct Ins {
    op: usize,
    scalar: bool,
    components: u32,
    inputs: Vec<Operand>,
    output: Operand,
}

#[derive(Clone, Debug, Default)]
pub struct RegStore {
    sizes: [u32; T_COUNT],
    immed: Vec<f64>,
    /// The 32-bit tables (index T_IMMED unused), as raw dwords.
    tables: [Vec<u32>; T_COUNT],
}

impl RegStore {
    /// A table sized by the bytecode's register numbers: Wine's calloc of
    /// get_offset_reg(table, size) * component_size fails with E_OUTOFMEMORY, and so does this,
    /// past a 32-bit malloc's bound or when the host can't provide it (no panic).
    // Wine: dlls/d3dx9_36/preshader.c regstore_alloc_table
    fn alloc(&mut self, t: usize) -> Result<(), Error> {
        let n = off_of(t, self.sizes[t]);
        let size = if t == T_IMMED { 8u64 } else { 4 };
        let oom = || Error("out of memory for a preshader register table (E_OUTOFMEMORY)".into());
        if u64::from(n).saturating_mul(size) > super::pixel::MAX_ALLOC {
            return Err(oom());
        }
        let n = n as usize;
        if t == T_IMMED {
            let mut v = Vec::new();
            v.try_reserve_exact(n).map_err(|_| oom())?;
            v.resize(n, 0.0);
            self.immed = v;
        } else if let Some(slot) = self.tables.get_mut(t) {
            let mut v = Vec::new();
            v.try_reserve_exact(n).map_err(|_| oom())?;
            v.resize(n, 0);
            *slot = v;
        }
        Ok(())
    }

    fn get(&self, t: usize, off: u32) -> f64 {
        match table_type(t) {
            Vt::Double => self.immed.get(off as usize).copied().unwrap_or(0.0),
            Vt::Float => self.tables[t]
                .get(off as usize)
                .map(|&b| f32::from_bits(b) as f64)
                .unwrap_or(0.0),
            _ => f64::NAN,
        }
    }

    fn set(&mut self, t: usize, off: u32, v: f64) {
        let ty = table_type(t);
        if ty == Vt::Double {
            if let Some(x) = self.immed.get_mut(off as usize) {
                *x = v;
            }
            return;
        }
        let Some(x) = self.tables[t].get_mut(off as usize) else {
            return;
        };
        *x = match ty {
            Vt::Float => (v as f32).to_bits(),
            Vt::Int => (v.round_ties_even() as i32) as u32,
            Vt::Bool => (v != 0.0) as u32,
            Vt::Double => unreachable!(),
        };
    }

    /// Wine's regstore_set_data: dwords of type `from` into table `t` at component `off`.
    fn set_data(&mut self, t: usize, off: u32, data: &[u32], from: Vt) {
        let to = table_type(t);
        let dst = &mut self.tables[t];
        for (i, &v) in data.iter().enumerate() {
            let Some(d) = dst.get_mut(off as usize + i) else {
                break;
            };
            *d = if from == to {
                v
            } else {
                match (from, to) {
                    (Vt::Float, Vt::Int) => (f32::from_bits(v) as i32) as u32,
                    (Vt::Float, Vt::Bool) | (Vt::Int, Vt::Bool) => (v != 0) as u32,
                    (Vt::Int, Vt::Float) => (v as i32 as f32).to_bits(),
                    (Vt::Bool, Vt::Float) => ((v != 0) as u32 as f32).to_bits(),
                    (Vt::Bool, Vt::Int) => (v != 0) as u32,
                    _ => v,
                }
            };
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Preshader {
    regs: RegStore,
    ins: Vec<Ins>,
    pub inputs: ConstTab,
}

/// A parameter's evaluator: the expression computing it (state expressions, array selectors,
/// shader preshaders) and, for shaders, the constants it uploads from parameters.
#[derive(Clone, Debug, Default)]
pub struct ParamEval {
    pub param_type: u32,
    pub pres: Preshader,
    pub shader_inputs: ConstTab,
}

struct UploadInfo {
    transpose: bool,
    major: u32,
    minor: u32,
    major_stride: u32,
    major_count: u32,
    count: u32,
    minor_remainder: u32,
}

fn parse_reg(w: &[u32], i: &mut usize) -> Result<Reg, Error> {
    const TABLES: [usize; 8] = [
        T_COUNT, T_IMMED, T_CONST, T_INPUT, T_OCONST, T_OBCONST, T_OICONST, T_TEMP,
    ];
    let t = *w
        .get(*i)
        .ok_or_else(|| Error("preshader ends early".into()))? as usize;
    let table = *TABLES.get(t).unwrap_or(&T_COUNT);
    if table == T_COUNT {
        return Err(Error(format!("unsupported preshader register table {t}")));
    }
    let offset = *w
        .get(*i + 1)
        .ok_or_else(|| Error("preshader ends early".into()))?;
    *i += 2;
    Ok(Reg { table, offset })
}

fn parse_arg(w: &[u32], i: &mut usize) -> Result<Operand, Error> {
    let flag = *w
        .get(*i)
        .ok_or_else(|| Error("preshader ends early".into()))?;
    *i += 1;
    let index = match flag {
        0 => None,
        1 => Some(parse_reg(w, i)?),
        f => return Err(Error(format!("unknown relative addressing flag {f:#x}"))),
    };
    let mut reg = parse_reg(w, i)?;
    if reg.table == T_OBCONST {
        reg.offset /= 4;
    }
    Ok(Operand { reg, index })
}

impl Effect {
    /// Wine's get_constants_desc: the constant table of `code` (shader or preshader) matched to
    /// the effect's parameters, and the uploads it implies.
    fn constants_desc(
        &self,
        words: &[u32],
        shader: bool,
        pres: Option<&Preshader>,
    ) -> Result<ConstTab, Error> {
        let mut out = ConstTab {
            shader,
            ..Default::default()
        };
        let Some(descs) = parse_ctab(words) else {
            return Ok(out);
        };
        for desc in descs {
            let param = self.get_parameter_by_name(None, &desc.name);
            let Some(p) = param else {
                log::debug!(
                    "d3dx: constant {} isn't a parameter of the effect",
                    desc.name
                );
                out.inputs.push((desc, None));
                continue;
            };
            if desc.class == PC_OBJECT {
                if desc.register_set != RS_SAMPLER
                    || self.params[p].class != PC_OBJECT
                    || !is_sampler(self.params[p].ty)
                {
                    return Err(Error(format!("unexpected object constant {}", desc.name)));
                }
            }
            if self.params[p].top != Some(p) {
                return Err(Error(format!(
                    "constant {} isn't a top-level parameter",
                    desc.name
                )));
            }
            let is_object = self.params[p].class == PC_OBJECT;
            out.inputs.push((desc.clone(), Some(p)));
            if is_object {
                continue;
            }
            self.init_set_constants_param(&mut out, &desc, p)?;
        }
        if let Some(pres) = pres {
            for ins in &pres.ins {
                let r = ins.output.reg;
                if r.table == T_TEMP {
                    continue;
                }
                out.const_set.push(ConstSet {
                    register_index: reg_of(r.table, r.offset),
                    register_count: 1,
                    table: r.table,
                    constant_class: PC_FORCE_DWORD,
                    param: None,
                    element_count: 1,
                    direct_copy: false,
                });
            }
        }
        out.const_set.sort_by_key(|c| (c.table, c.register_index));
        let mut i = 0;
        while i + 1 < out.const_set.len() {
            let (a, b) = (&out.const_set[i], &out.const_set[i + 1]);
            if a.constant_class == PC_FORCE_DWORD
                && b.constant_class == PC_FORCE_DWORD
                && a.table == b.table
                && a.register_index + a.register_count >= b.register_index
            {
                let end = b.register_index + 1;
                out.const_set[i].register_count = end - out.const_set[i].register_index;
                out.const_set.remove(i + 1);
            } else {
                i += 1;
            }
        }
        Ok(out)
    }

    fn upload_info(&self, set: &ConstSet) -> UploadInfo {
        let p = &self.params[set.param.unwrap()];
        let transpose = (set.constant_class == PC_MATRIX_COLUMNS && p.class == PC_MATRIX_ROWS)
            || (p.class == PC_MATRIX_COLUMNS && set.constant_class == PC_MATRIX_ROWS);
        let (major, minor) = if set.constant_class == PC_MATRIX_COLUMNS {
            (p.columns, p.rows)
        } else {
            (p.rows, p.columns)
        };
        let (major_stride, major_count, minor_remainder) = if comps(set.table) == 1 {
            let len = off_of(set.table, set.register_count);
            let stride = minor.max(1);
            (stride, len / stride, len % stride)
        } else {
            (comps(set.table), set.register_count, 0)
        };
        UploadInfo {
            transpose,
            major,
            minor,
            major_stride,
            major_count,
            count: major_count * minor + minor_remainder,
            minor_remainder,
        }
    }

    /// Wine's init_set_constants_param.
    fn init_set_constants_param(
        &self,
        tab: &mut ConstTab,
        desc: &ConstDesc,
        p: usize,
    ) -> Result<(), Error> {
        let param = &self.params[p];
        let (param_count, const_count) = if param.element_count != 0 {
            (param.element_count, desc.elements)
        } else {
            if desc.elements > 1 {
                return Err(Error(format!(
                    "unexpected constant elements {}",
                    desc.elements
                )));
            }
            (param.member_count, desc.struct_members)
        };
        if const_count != param_count {
            return Err(Error(format!(
                "parameter {} has {param_count} elements or members, its constant {const_count}",
                param.name
            )));
        }
        if const_count != 0 {
            let start = tab.const_set.len();
            for i in 0..const_count as usize {
                let (Some(m), Some(&pm)) = (desc.members.get(i), param.members.get(i)) else {
                    return Err(Error("missing constant member".into()));
                };
                self.init_set_constants_param(tab, m, pm)?;
            }
            return self.merge_const_sets(tab, p, start);
        }
        let table = tab.regset_table(desc.register_set);
        if table >= T_COUNT {
            return Err(Error(format!(
                "unexpected register set {}",
                desc.register_set
            )));
        }
        let mut set = ConstSet {
            register_index: desc.register_index,
            register_count: desc.register_count,
            table,
            constant_class: desc.class,
            param: Some(p),
            element_count: 1,
            direct_copy: false,
        };
        let info = self.upload_info(&set);
        if info.count == 0 {
            return Ok(());
        }
        let Some(pvt) = param_vt(param.ty) else {
            return Err(Error(format!(
                "parameter {} of type {}",
                param.name, param.ty
            )));
        };
        set.direct_copy = pvt == table_type(table)
            && !info.transpose
            && info.minor == info.major_stride
            && info.count == off_of(table, set.register_count)
            && info.count * 4 <= param.bytes;
        if info.major_count > info.major
            || (info.major_count == info.major && info.minor_remainder != 0)
        {
            return Err(Error(format!(
                "constant {} exceeds its parameter",
                desc.name
            )));
        }
        tab.const_set.push(set);
        Ok(())
    }

    /// Wine's merge_const_set_entries: merge consecutive uploads of one parameter's members.
    fn merge_const_sets(&self, tab: &mut ConstTab, p: usize, start: usize) -> Result<(), Error> {
        let mut index = start;
        while tab.const_set.len() > 1 && index < tab.const_set.len() - 1 {
            let first = tab.const_set[index].clone();
            let fp = &self.params[first.param.unwrap()];
            let mut data = fp.data;
            let mut cur_off = off_of(first.table, first.register_index);
            let mut element_count: u32 = 0;
            let mut i = index;
            while i < tab.const_set.len() {
                let cs = &tab.const_set[i];
                let cp = &self.params[cs.param.unwrap()];
                let count = off_of(cs.table, cs.register_count.saturating_mul(cs.element_count));
                let start_off = off_of(cs.table, cs.register_index);
                let same = cs.table == first.table
                    && cur_off == start_off
                    && cs.direct_copy == first.direct_copy
                    && data == cp.data
                    && (cs.direct_copy
                        || (fp.ty == cp.ty
                            && fp.class == cp.class
                            && fp.columns == cp.columns
                            && fp.rows == cp.rows
                            && first.register_count == cs.register_count
                            && (i == tab.const_set.len() - 1
                                || fp.element_count == cp.element_count)));
                if !same {
                    break;
                }
                cur_off = cur_off.saturating_add(count);
                data = data.saturating_add(4usize.saturating_mul(if cs.direct_copy {
                    count as usize
                } else {
                    cp.rows
                        .saturating_mul(cp.columns)
                        .saturating_mul(cs.element_count) as usize
                }));
                element_count = element_count.saturating_add(cs.element_count);
                i = i.saturating_add(1);
            }
            if i > index + 1 {
                let param = &self.params[p];
                let f = &mut tab.const_set[index];
                f.element_count = element_count;
                if f.direct_copy {
                    f.element_count = 1;
                    if index == start && !(param.ty == PT_VOID && param.class == PC_STRUCT) {
                        if param_vt(param.ty).is_none() {
                            return Err(Error("merged parameter of an unsupported type".into()));
                        }
                        f.param = Some(p);
                    }
                    f.register_count = reg_of(f.table, cur_off) - f.register_index;
                }
                tab.const_set.drain(index + 1..i);
            }
            index = i;
        }
        Ok(())
    }

    fn parse_preshader(&self, w: &[u32]) -> Result<Preshader, Error> {
        // An empty PRES section (Microsoft's compiler writes one for a shader with no
        // preshader, a comment of just the fourcc) is no preshader. Wine reaches it as a count
        // of 1 (its section size counts the fourcc) and finds no CLIT or FXLC after; here the
        // section's words after the fourcc are none (issue 1142).
        let Some(&magic) = w.first() else {
            return Ok(Preshader::default());
        };
        let mut pres = Preshader::default();
        let (const_count, dconst): (usize, Vec<f64>) =
            match find_comment(&w[1..], u32::from_le_bytes(*b"CLIT")) {
                Some(p) if !p.is_empty() => {
                    let n = p[0] as usize;
                    if n > (p.len() - 1) / 2 {
                        return Err(Error("CLIT ends early".into()));
                    }
                    let d = (0..n)
                        .map(|i| f64::from_bits(p[1 + 2 * i] as u64 | (p[2 + 2 * i] as u64) << 32))
                        .collect();
                    (n, d)
                }
                _ => (0, Vec::new()),
            };
        let Some(code) = find_comment(&w[1..], u32::from_le_bytes(*b"FXLC")) else {
            return Ok(pres);
        };
        let count = *code.first().unwrap_or(&0) as usize;
        let mut i = 1;
        for _ in 0..count {
            let raw = *code.get(i).ok_or_else(|| Error("FXLC ends early".into()))?;
            let n_in = *code
                .get(i + 1)
                .ok_or_else(|| Error("FXLC ends early".into()))? as usize;
            i += 2;
            let opcode = (raw & 0x7ff0_0000) >> 20;
            let components = raw & 0xffff;
            if !(1..=4).contains(&components) {
                return Err(Error(format!(
                    "{components} components in a preshader instruction"
                )));
            }
            let op = OPS
                .iter()
                .position(|o| o.0 == opcode && o.1 == n_in)
                .ok_or_else(|| Error(format!("unknown preshader opcode {opcode:#x}/{n_in}")))?;
            let mut inputs = Vec::new();
            for _ in 0..n_in {
                inputs.push(parse_arg(code, &mut i)?);
            }
            let output = parse_arg(code, &mut i)?;
            if output.index.is_some() {
                return Err(Error("relative addressing in a preshader output".into()));
            }
            pres.ins.push(Ins {
                op,
                scalar: raw & 0x8000_0000 != 0,
                components,
                inputs,
                output,
            });
        }
        // The preshader's own constant table: its version word stands in for a shader's.
        let mut cw = w.to_vec();
        cw[0] = 0xfffe_0000;
        pres.inputs = self.constants_desc(&cw, false, None)?;
        if const_count % 4 != 0 {
            return Err(Error(format!("{const_count} preshader literals")));
        }
        pres.regs.sizes[T_IMMED] = (const_count / 4) as u32;
        if magic == 0x5458_0000 | 0x0100 {
            // FOURCC_TX_1 ('TX' 1.0): position and size inputs.
            pres.regs.sizes[T_INPUT] = 2;
        }
        update_sizes(&mut pres.regs.sizes, &pres.inputs);
        for ins in &pres.ins {
            let n = OPS[ins.op].1;
            for (j, input) in ins.inputs.iter().enumerate().take(n) {
                let (t, r) = match input.index {
                    None => {
                        let last = if ins.scalar && j == 0 {
                            0
                        } else {
                            ins.components - 1
                        };
                        (
                            input.reg.table,
                            reg_of(input.reg.table, input.reg.offset + last),
                        )
                    }
                    Some(ix) => (ix.table, reg_of(ix.table, ix.offset)),
                };
                if r >= pres.regs.sizes[t] {
                    return Err(Error("preshader register out of range".into()));
                }
            }
            let o = ins.output.reg;
            let s = &mut pres.regs.sizes[o.table];
            *s = (*s).max(reg_of(o.table, o.offset) + 1);
        }
        pres.regs.alloc(T_IMMED)?;
        pres.regs.immed[..const_count].copy_from_slice(&dconst);
        Ok(pres)
    }

    /// Wine's d3dx_create_param_eval for `code` (a shader, or preshader code) of type `ty`.
    pub fn create_param_eval(&self, code: &[u8], ty: u32) -> Result<Option<Box<ParamEval>>, Error> {
        let w = words_of(code);
        if w.is_empty() {
            return Ok(None);
        }
        let shader = ty == PT_VERTEXSHADER || ty == PT_PIXELSHADER;
        let mut eval = ParamEval {
            param_type: ty,
            ..Default::default()
        };
        let pres_words: Option<Vec<u32>> = if shader {
            if w[0] & 0xfffe_0000 != 0xfffe_0000 {
                return Err(Error(format!("invalid shader version {:#x}", w[0])));
            }
            find_comment(&w[1..], u32::from_le_bytes(*b"PRES")).map(|p| p.to_vec())
        } else {
            Some(w.clone())
        };
        if let Some(p) = pres_words {
            eval.pres = self.parse_preshader(&p)?;
        }
        if shader {
            eval.shader_inputs = self.constants_desc(&w, true, Some(&eval.pres))?;
            let mut sizes = eval.pres.regs.sizes;
            update_sizes(&mut sizes, &eval.shader_inputs);
            eval.pres.regs.sizes = sizes;
        }
        for t in T_INPUT..T_COUNT {
            eval.pres.regs.alloc(t)?;
        }
        eval.pres.regs.alloc_missing();
        Ok(Some(Box::new(eval)))
    }

    fn tab_dirty(&self, tab: &ConstTab, version: Option<u64>) -> bool {
        let v = version.unwrap_or(tab.update_version);
        tab.inputs
            .iter()
            .filter_map(|(_, p)| *p)
            .any(|p| self.is_dirty(p, v))
    }

    /// Whether the inputs of `p`'s evaluator changed after `version`.
    pub fn eval_input_dirty(&self, p: usize, version: u64) -> bool {
        let Some(e) = &self.params[p].eval else {
            return false;
        };
        self.tab_dirty(&e.pres.inputs, Some(version))
            || self.tab_dirty(&e.shader_inputs, Some(version))
    }

    /// Up to `n` dwords from `p`'s value on, ending with its top-level parameter's value (for
    /// the words missing at the end, the callers keep the registers' old values).
    fn span_words(&self, p: usize, n: u32) -> Vec<u32> {
        let Some(q) = self.params.get(p) else {
            return Vec::new();
        };
        let Some(top) = self.params.get(q.top.unwrap_or(p)) else {
            return Vec::new();
        };
        let end = top.data.saturating_add(top.bytes as usize);
        let avail = end.saturating_sub(q.data) >> 2;
        (0..avail.min(n as usize))
            .map(|i| self.word(q.data.saturating_add(i.saturating_mul(4))))
            .collect()
    }

    /// Wine's set_constants: refresh a table's registers from dirty parameters; with `ops`,
    /// also emit the device uploads.
    fn set_constants(
        &self,
        regs: &mut RegStore,
        tab: &mut ConstTab,
        new_version: u64,
        device: Option<(&mut Vec<Op>, u32, bool, bool)>,
    ) {
        let version = tab.update_version;
        for set in &tab.const_set {
            let Some(p) = set.param else { continue };
            if !self.is_dirty(p, version) {
                continue;
            }
            let param = &self.params[p];
            let t = set.table;
            let start = off_of(t, set.register_index);
            // A merged set (merge_const_sets) spans the elements or members after `p`, which lie
            // contiguously after its value: read them all, as Wine reads on from param->data
            // (issue 975).
            let words = if set.direct_copy {
                off_of(t, set.register_count)
            } else if set.constant_class == PC_SCALAR || set.constant_class == PC_VECTOR {
                param
                    .rows
                    .max(param.columns)
                    .saturating_mul(set.element_count)
            } else {
                param
                    .rows
                    .saturating_mul(param.columns)
                    .saturating_mul(set.element_count)
            };
            let data = self.span_words(p, words);
            if set.direct_copy {
                let n = off_of(t, set.register_count) as usize;
                regs.set_data(t, start, &data[..n.min(data.len())], table_type(t));
                continue;
            }
            let pvt = param_vt(param.ty).unwrap_or(Vt::Float);
            if set.constant_class == PC_SCALAR || set.constant_class == PC_VECTOR {
                let count = param.rows.max(param.columns);
                if count >= comps(t) {
                    let n = count.saturating_mul(set.element_count) as usize;
                    regs.set_data(t, start, &data[..n.min(data.len())], pvt);
                } else {
                    for e in 0..set.element_count {
                        // A last element the data covers only in part uploads what there is.
                        let s = e.saturating_mul(count) as usize;
                        let rest = data.get(s..).unwrap_or(&[]);
                        let chunk = rest.get(..count as usize).unwrap_or(rest);
                        regs.set_data(t, start + off_of(t, e), chunk, pvt);
                    }
                }
                continue;
            }
            let info = self.upload_info(set);
            let mut start_off = start;
            let mut base = 0usize;
            for _ in 0..set.element_count {
                let mut out = vec![
                    0u32;
                    (info.major_count * info.major_stride + info.minor_remainder)
                        as usize
                ];
                // A word past the data (a last element it covers only in part) keeps the
                // register's old value, as the vector branch does.
                // (Tracked only for an element the data doesn't cover whole.)
                let size = out.len();
                let whole = param.rows.saturating_mul(param.columns) as usize;
                let partial = data.len() < base.saturating_add(whole);
                let mut missing = if partial {
                    vec![false; size]
                } else {
                    Vec::new()
                };
                let mut get = |i: usize, k: usize| match data.get(base.saturating_add(i)) {
                    Some(&v) => v,
                    None => {
                        if let Some(m) = missing.get_mut(k) {
                            *m = true;
                        }
                        0
                    }
                };
                if info.transpose {
                    let mut i = 0;
                    while i < info.major_count {
                        for j in 0..info.minor {
                            let k = (i * info.major_stride + j) as usize;
                            let v = get((i + j * info.major) as usize, k);
                            if let Some(o) = out.get_mut(k) {
                                *o = v;
                            }
                        }
                        i += 1;
                    }
                    for j in 0..info.minor_remainder {
                        let k = (i * info.major_stride + j) as usize;
                        let v = get((i + j * info.major) as usize, k);
                        if let Some(o) = out.get_mut(k) {
                            *o = v;
                        }
                    }
                } else {
                    for i in 0..info.major_count {
                        for j in 0..info.minor {
                            let k = (i * info.major_stride + j) as usize;
                            let v = get((i * info.minor + j) as usize, k);
                            if let Some(o) = out.get_mut(k) {
                                *o = v;
                            }
                        }
                    }
                }
                // The reshaped data keeps the parameter's type; convert on the way in.
                let n = off_of(t, set.register_count) as usize;
                out.resize(n, 0);
                // Not-written components keep their old register values, as in Wine (which
                // reshapes in place).
                let old = &regs.tables[t];
                for (k, v) in out.iter_mut().enumerate() {
                    let written = if info.transpose {
                        true
                    } else {
                        (k as u32 % info.major_stride) < info.minor
                    };
                    if !written || missing.get(k).copied().unwrap_or(false) {
                        *v = old.get(start_off as usize + k).copied().unwrap_or(0);
                    }
                }
                regs.set_data(t, start_off, &out, pvt);
                start_off += off_of(t, set.register_count);
                base = base.saturating_add(param.rows.saturating_mul(param.columns) as usize);
            }
        }
        tab.update_version = new_version;
        let Some((ops, ty, update_all, pres_dirty)) = device else {
            return;
        };
        let ps = ty == PT_PIXELSHADER;
        let mut cur: Option<(usize, u32, u32)> = None;
        let flush = |cur: &Option<(usize, u32, u32)>, ops: &mut Vec<Op>| {
            if let Some((t, start, count)) = *cur {
                if count == 0 {
                    return;
                }
                let kind = match t {
                    T_OCONST => 0,
                    T_OICONST => 1,
                    _ => 2,
                };
                let s = off_of(t, start) as usize;
                let n = off_of(t, count) as usize;
                let data = regs
                    .tables
                    .get(t)
                    .and_then(|r| r.get(s..s.saturating_add(n)))
                    .map(|d| d.to_vec())
                    .unwrap_or_default();
                ops.push(Op::Const(ps, kind, start, data));
            }
        };
        for set in &tab.const_set {
            let dirty = match set.param {
                Some(p) => self.is_dirty(p, version),
                None => pres_dirty,
            };
            if !(update_all || dirty) {
                continue;
            }
            let n = set.register_count.saturating_mul(set.element_count);
            match &mut cur {
                Some((t, start, count))
                    if *t == set.table && start.saturating_add(*count) == set.register_index =>
                {
                    *count = count.saturating_add(n)
                }
                _ => {
                    flush(&cur, ops);
                    cur = Some((set.table, set.register_index, n));
                }
            }
        }
        flush(&cur, ops);
    }

    fn execute(pres: &mut Preshader) {
        for ins in pres.ins.clone() {
            let (_, n_in, all, op) = OPS[ins.op];
            let get = |regs: &RegStore, o: &Operand, comp: u32| -> f64 {
                let t = o.reg.table;
                let base = match o.index {
                    None => 0,
                    Some(ix) => regs.get(ix.table, ix.offset).round_ties_even() as i64 as u32,
                };
                let mut off = off_of(t, base) + o.reg.offset + comp;
                let mut r = reg_of(t, off);
                if r >= regs.sizes[t] {
                    let wrap = if t == T_CONST {
                        regs.sizes[t].max(1).next_power_of_two()
                    } else {
                        regs.sizes[t].max(1)
                    };
                    r %= wrap;
                    if r >= regs.sizes[t] {
                        return 0.0;
                    }
                    off = off_of(t, r) + off % comps(t);
                }
                regs.get(t, off)
            };
            let c = ins.components;
            if all {
                let mut args = [0f64; 8];
                for k in 0..n_in {
                    for j in 0..c {
                        let comp = if ins.scalar && k == 0 { 0 } else { j };
                        args[k * c as usize + j as usize] = get(&pres.regs, &ins.inputs[k], comp);
                    }
                }
                let v = exec_op(op, &args, c as usize);
                pres.regs
                    .set(ins.output.reg.table, ins.output.reg.offset, v);
            } else {
                for j in 0..c {
                    let mut args = [0f64; 8];
                    for k in 0..n_in {
                        let comp = if ins.scalar && k == 0 { 0 } else { j };
                        args[k] = get(&pres.regs, &ins.inputs[k], comp);
                    }
                    let v = exec_op(op, &args, c as usize);
                    pres.regs
                        .set(ins.output.reg.table, ins.output.reg.offset + j, v);
                }
            }
        }
    }

    /// Wine's d3dx_evaluate_parameter: run `p`'s expression into its value.
    pub fn evaluate_parameter(&mut self, p: usize) {
        let Some(mut e) = self.params[p].eval.take() else {
            return;
        };
        self.run_preshader(&mut e);
        let n = (off_of(T_OCONST, e.pres.regs.sizes[T_OCONST]) as usize)
            .min(self.params[p].bytes as usize / 4);
        let ty = self.params[p].ty;
        let data = self.params[p].data;
        for i in 0..n {
            let v = e.pres.regs.tables[T_OCONST][i];
            self.set_word(data + 4 * i, convert(ty, v, PT_FLOAT));
        }
        self.params[p].eval = Some(e);
    }

    fn run_preshader(&mut self, e: &mut ParamEval) {
        let dirty = self.tab_dirty(&e.pres.inputs, None);
        if dirty {
            let v = self.next_version();
            let mut tab = std::mem::take(&mut e.pres.inputs);
            self.set_constants(&mut e.pres.regs, &mut tab, v, None);
            e.pres.inputs = tab;
        }
        if dirty || e.pres.regs.sizes[T_INPUT] != 0 {
            Self::execute(&mut e.pres);
        }
    }

    /// An array selector's index (its expression evaluated as an int).
    pub fn evaluate_index(&mut self, p: usize) -> u32 {
        let Some(mut e) = self.params[p].eval.take() else {
            return 0;
        };
        self.run_preshader(&mut e);
        let v = e.pres.regs.tables[T_OCONST].first().copied().unwrap_or(0);
        self.params[p].eval = Some(e);
        convert(PT_INT, v, PT_FLOAT)
    }

    /// Wine's d3dx_param_eval_set_shader_constants: a shader's constant uploads.
    pub fn eval_set_shader_constants(
        &mut self,
        p: usize,
        ty: u32,
        update_all: bool,
        ops: &mut Vec<Op>,
    ) {
        let Some(mut e) = self.params[p].eval.take() else {
            return;
        };
        let new_version = self.next_version();
        let mut pres_dirty = false;
        if self.tab_dirty(&e.pres.inputs, None) {
            let mut tab = std::mem::take(&mut e.pres.inputs);
            self.set_constants(&mut e.pres.regs, &mut tab, new_version, None);
            e.pres.inputs = tab;
            Self::execute(&mut e.pres);
            pres_dirty = true;
        }
        let mut tab = std::mem::take(&mut e.shader_inputs);
        self.set_constants(
            &mut e.pres.regs,
            &mut tab,
            new_version,
            Some((ops, ty, update_all, pres_dirty)),
        );
        e.shader_inputs = tab;
        self.params[p].eval = Some(e);
    }
}

impl RegStore {
    /// Tables a size was found for after the first allocation pass.
    fn alloc_missing(&mut self) {
        for t in T_CONST..T_COUNT {
            if self.tables[t].len() < off_of(t, self.sizes[t]) as usize {
                self.tables[t].resize(off_of(t, self.sizes[t]) as usize, 0);
            }
        }
    }
}

fn update_sizes(sizes: &mut [u32; T_COUNT], tab: &ConstTab) {
    for (d, _) in &tab.inputs {
        if d.register_count == 0 {
            continue;
        }
        let t = tab.regset_table(d.register_set);
        if t < T_COUNT {
            let max = d.register_index + d.register_count - 1;
            sizes[t] = sizes[t].max(max + 1);
        }
    }
}
