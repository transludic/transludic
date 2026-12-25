// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/shader.c ID3DXConstantTable (LGPL-2.1-or-later)
// A port of Wine's ID3DXConstantTable. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/shader.c:
//   Copyright 2008 Luis Busquets
//   Copyright 2009 Matteo Bruni
//   Copyright 2011 Travis Athougies
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! ID3DXConstantTable and D3DXGetShaderConstantTable(Ex): Wine's dlls/d3dx9_36/shader.c
//! (wine-12.0-rc1), ported, kept apart from shader.rs's bytecode helpers so the port can be
//! replaced as a unit. The CTAB parser is preshader.rs's (shared with effects), with the name
//! and default-value offsets and Bytes Wine's parse_ctab_constant_type also records.

use super::preshader::{ConstDesc, parse_ctab_constants};
use super::shader::*;
use super::*;
use crate::guest;

/// One constant of a table (Wine's struct ctab_constant): its desc and its elements or
/// members (indices into Table::nodes).
#[derive(Clone, Debug)]
pub(super) struct Node {
    pub desc: ConstDesc,
    pub children: Vec<usize>,
}

/// An ID3DXConstantTable (Wine's ID3DXConstantTableImpl).
#[derive(Clone, Debug)]
pub(super) struct Table {
    refs: u32,
    /// The guest copy of the CTAB (GetBufferPointer; Name, DefaultValue and Creator point in
    /// it) and its size.
    ctab: u32,
    size: u32,
    flags: u32,
    creator: u32,
    pub version: u32,
    /// Constants as the header counts them (D3DXCONSTANTTABLE_DESC.Constants).
    pub constants: u32,
    pub nodes: Vec<Node>,
    pub top: Vec<usize>,
    /// The handles: node i is `handles + 4 * i` (guest memory of the table's own, so no
    /// handle is a program's string).
    handles: u32,
}

impl Table {
    fn handle(&self, i: usize) -> u32 {
        self.handles.wrapping_add((i as u32).wrapping_mul(4))
    }

    fn node_of(&self, handle: u32) -> Option<usize> {
        let off = handle.wrapping_sub(self.handles);
        let i = (off >> 2) as usize;
        (handle != 0 && off % 4 == 0 && i < self.nodes.len()).then_some(i)
    }

    fn desc(&self, i: usize) -> Option<&ConstDesc> {
        self.nodes.get(i).map(|n| &n.desc)
    }
}

fn flatten(nodes: &mut Vec<Node>, c: &ConstDesc) -> usize {
    let i = nodes.len();
    let mut desc = c.clone();
    desc.members = Vec::new();
    nodes.push(Node {
        desc,
        children: Vec::new(),
    });
    let kids: Vec<usize> = c.members.iter().map(|m| flatten(nodes, m)).collect();
    if let Some(n) = nodes.get_mut(i) {
        n.children = kids;
    }
    i
}

#[derive(Default)]
struct Tables(HashMap<u32, Table>);
static TABLES: Mutex<Option<Tables>> = Mutex::new(None);

fn tables() -> LockedState<Tables> {
    LockedState::from_or_init(&TABLES, Default::default)
}

pub(super) fn table(this: u32) -> Option<Table> {
    tables().0.get(&this).cloned()
}

/// HRESULT (const DWORD *byte_code; DWORD flags; ID3DXConstantTable **constant_table)
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderConstantTableEx
#[win32_derive::dllexport]
pub fn D3DXGetShaderConstantTableEx(
    ctx: &mut Context,
    byte_code: u32,
    flags: u32,
    constant_table: u32,
) -> u32 {
    note("D3DXGetShaderConstantTableEx");
    if constant_table != 0 {
        put(ctx, constant_table, 0);
    }
    if byte_code == 0 || constant_table == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(version) = word(ctx, byte_code) else {
        return D3DERR_INVALIDCALL;
    };
    if version & 0xfffe_0000 != 0xfffe_0000 {
        // Not shader bytecode: D3D_OK and no table, as Wine.
        return S_OK;
    }
    if flags & !D3DXCONSTTABLE_LARGEADDRESSAWARE != 0 {
        // Wine: FIXME("Flags %#lx not handled.\n", flags), then on as if they weren't there.
        crate::faked::faked!(
            "d3dx9",
            "D3DXGetShaderConstantTableEx: flags other than LARGEADDRESSAWARE ignored (Wine's FIXME)"
        );
    }
    let Ok(Some((data, size))) = find_comment(ctx, byte_code, CTAB) else {
        return D3DXERR_INVALIDDATA;
    };
    if size < 28 {
        return D3DXERR_INVALIDDATA;
    }
    let Some(bytes) = guest::bytes(&ctx.memory, data, size as usize).map(<[u8]>::to_vec) else {
        return D3DXERR_INVALIDDATA;
    };
    let rd = |o: usize| bytes.get(o..o.wrapping_add(4)).map_or(0, |w| le32(w));
    if rd(0) != 28 {
        return D3DXERR_INVALIDDATA;
    }
    let mut nodes = Vec::new();
    let Some(constants) = parse_ctab_constants(&bytes) else {
        return D3DXERR_INVALIDDATA;
    };
    let top: Vec<usize> = constants.iter().map(|c| flatten(&mut nodes, c)).collect();
    // Allocations that can fail (Heap::alloc panics when full): Wine's E_OUTOFMEMORY.
    let heap = |ctx: &mut Context, n: Option<u32>| {
        n.and_then(|n| {
            kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, n.max(4))
        })
    };
    let free = |ctx: &mut Context, p: Option<u32>| {
        if let Some(p) = p {
            kernel32::lock().process_heap.free(&mut ctx.memory, p);
        }
    };
    let ctab = heap(ctx, Some(size));
    let handles = heap(
        ctx,
        u32::try_from(nodes.len())
            .ok()
            .and_then(|n| n.checked_mul(4)),
    );
    let (Some(ctab), Some(handles)) = (ctab, handles) else {
        free(ctx, ctab);
        free(ctx, handles);
        return 0x8007_000e; // E_OUTOFMEMORY
    };
    if !guest::write_bytes(&mut ctx.memory, ctab, &bytes) {
        free(ctx, Some(ctab));
        free(ctx, Some(handles));
        return 0x8007_000e; // E_OUTOFMEMORY
    }
    let creator = rd(4);
    let table = Table {
        refs: 1,
        ctab,
        size,
        flags,
        creator: if creator != 0 {
            ctab.wrapping_add(creator)
        } else {
            0
        },
        version: rd(8),
        constants: rd(12),
        nodes,
        top,
        handles,
    };
    let this = ID3DXConstantTable::new(ctx);
    tables().0.insert(this, table);
    put(ctx, constant_table, this);
    S_OK
}

/// HRESULT (const DWORD *byte_code; ID3DXConstantTable **constant_table)
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderConstantTable
#[win32_derive::dllexport]
pub fn D3DXGetShaderConstantTable(ctx: &mut Context, byte_code: u32, constant_table: u32) -> u32 {
    note("D3DXGetShaderConstantTable");
    D3DXGetShaderConstantTableEx(ctx, byte_code, 0, constant_table)
}

/// C's atoi: optional blanks and sign, then digits (wrapping as the UINT Wine stores it in).
pub(super) fn atoi(s: &[u8]) -> u32 {
    let mut i = 0;
    while s
        .get(i)
        .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
    {
        i = i.wrapping_add(1);
    }
    let neg = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i = i.wrapping_add(1);
    }
    let mut v: u32 = 0;
    while let Some(d) = s.get(i).filter(|c| c.is_ascii_digit()) {
        v = v
            .wrapping_mul(10)
            .wrapping_add(u32::from(d.wrapping_sub(b'0')));
        i = i.wrapping_add(1);
    }
    if neg { v.wrapping_neg() } else { v }
}

// Wine: dlls/d3dx9_36/shader.c get_constant_element_by_name
fn element_by_name(t: &Table, c: usize, name: &[u8]) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let element = atoi(name);
    // (Wine reads past a missing ']'; here the name doesn't match.)
    let close = name.iter().position(|b| *b == b']')?;
    let part = name.get(close.wrapping_add(1)..).unwrap_or_default();
    let node = t.nodes.get(c)?;
    if node.desc.elements > element {
        let sub = if node.children.is_empty() {
            c
        } else {
            *node.children.get(element as usize)?
        };
        return match part.first() {
            Some(b'.') => by_name(t, Some(sub), part.get(1..).unwrap_or_default()),
            Some(b'[') => element_by_name(t, sub, part.get(1..).unwrap_or_default()),
            None => Some(sub),
            Some(_) => None,
        };
    }
    None
}

// Wine: dlls/d3dx9_36/shader.c get_constant_by_name
fn by_name(t: &Table, constant: Option<usize>, name: &[u8]) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let (count, handles): (u32, &[usize]) = match constant {
        None => (t.constants, &t.top),
        Some(c) => {
            let n = t.nodes.get(c)?;
            (n.desc.struct_members, &n.children)
        }
    };
    let length = name
        .iter()
        .position(|b| *b == b'[' || *b == b'.')
        .unwrap_or(name.len());
    let (head, part) = (
        name.get(..length).unwrap_or_default(),
        name.get(length..).unwrap_or_default(),
    );
    for i in 0..count as usize {
        let h = *handles.get(i)?;
        if t.desc(h)?.name.as_bytes() == head {
            return match part.first() {
                Some(b'.') => by_name(t, Some(h), part.get(1..).unwrap_or_default()),
                Some(b'[') => element_by_name(t, h, part.get(1..).unwrap_or_default()),
                _ => Some(h),
            };
        }
    }
    None
}

// Wine: dlls/d3dx9_36/shader.c get_valid_constant
fn valid_constant(ctx: &Context, t: &Table, handle: u32) -> Option<usize> {
    if handle == 0 {
        return None;
    }
    if let Some(i) = t.node_of(handle) {
        return Some(i);
    }
    if t.flags & D3DXCONSTTABLE_LARGEADDRESSAWARE != 0 {
        return None;
    }
    by_name(t, None, &cstr(ctx, handle)?)
}

/// Where Set* reads its values (Wine's indata and is_pointer).
#[derive(Clone, Copy)]
enum In<'a> {
    /// NULL: zeros.
    Null,
    /// Values on Wine's own stack (a scalar argument, the transposed bool matrix).
    Host(&'a [u32]),
    /// A guest array of dwords.
    Guest(u32),
    /// A guest array of pointers to 16-dword matrices.
    Pointers(u32),
}

// Wine: dlls/d3dx9_36/shader.c get_index
fn get_index(ctx: &Context, indata: In, index: u32) -> u32 {
    match indata {
        In::Null => 0,
        In::Host(v) => v.get(index as usize).copied().unwrap_or(0),
        In::Guest(a) => word(ctx, at(a, index)).unwrap_or(0),
        In::Pointers(a) => word(ctx, at(a, index >> 4))
            .and_then(|m| word(ctx, at(m, index & 15)))
            .unwrap_or(0),
    }
}

/// The device's Set{Vertex,Pixel}ShaderConstant{B,I,F} of one register from `v`.
fn set_register(
    ctx: &mut Context,
    device: u32,
    vs: bool,
    regset: u32,
    reg: u32,
    v: &[u32],
    scratch: u32,
) {
    for (i, w) in v.iter().enumerate() {
        put(ctx, at(scratch, i as u32), *w);
    }
    use d3d9::IDirect3DDevice9 as D;
    let _ = match (regset, vs) {
        (RS_BOOL, true) => D::SetVertexShaderConstantB(ctx, device, reg, scratch, 1),
        (RS_BOOL, false) => D::SetPixelShaderConstantB(ctx, device, reg, scratch, 1),
        (RS_INT4, true) => D::SetVertexShaderConstantI(ctx, device, reg, scratch, 1),
        (RS_INT4, false) => D::SetPixelShaderConstantI(ctx, device, reg, scratch, 1),
        (_, true) => D::SetVertexShaderConstantF(ctx, device, reg, scratch, 1),
        (_, false) => D::SetPixelShaderConstantF(ctx, device, reg, scratch, 1),
    };
}

/// What `set` works with: the table, the device and a 16-byte guest scratch for values.
struct Setter<'t> {
    t: &'t Table,
    device: u32,
    scratch: u32,
}

impl Setter<'_> {
    /// Wine's set(): the registers of `c` from `indata` (`size` input values left), returning
    /// how many input values it took.
    // Wine: dlls/d3dx9_36/shader.c set
    #[allow(clippy::too_many_arguments)]
    fn set(
        &self,
        ctx: &mut Context,
        c: usize,
        indata: In,
        intype: u32,
        size: &mut u32,
        incol: u32,
        inclass: u32,
        index: u32,
        is_pointer: bool,
    ) -> u32 {
        let Some(node) = self.t.nodes.get(c) else {
            return 0;
        };
        let desc = &node.desc;
        let kid = |k: usize| node.children.get(k).copied();
        let rc = desc.rows.wrapping_mul(desc.columns);
        if *size < rc {
            *size = 0;
            return 0;
        }
        let mut last: u32 = 0;
        if desc.class == PC_STRUCT {
            if desc.elements > 1 {
                // A struct array sets its first element from the last complete input.
                let offset = (*size).checked_div(rc).unwrap_or(0).wrapping_sub(1);
                let offset = desc.elements.wrapping_sub(1).min(offset);
                last = offset.wrapping_mul(rc);
                if let Some(k) = kid(0) {
                    if (is_pointer || inclass == PC_MATRIX_ROWS) && desc.register_set != RS_BOOL {
                        self.set(
                            ctx,
                            k,
                            In::Null,
                            intype,
                            size,
                            incol,
                            inclass,
                            0,
                            is_pointer,
                        );
                    } else {
                        let n = self.set(
                            ctx,
                            k,
                            indata,
                            intype,
                            size,
                            incol,
                            inclass,
                            index.wrapping_add(last),
                            is_pointer,
                        );
                        last = last.wrapping_add(n);
                    }
                }
            } else if inclass == PC_MATRIX_ROWS && desc.register_set == RS_BOOL {
                // 16 bools from a matrix: its transpose.
                let m: Vec<u32> = (0..16)
                    .map(|k| {
                        if is_pointer {
                            get_index(ctx, indata, (index & !15).wrapping_add(k))
                        } else {
                            get_index(ctx, indata, k)
                        }
                    })
                    .collect();
                let tr: Vec<u32> = (0..16usize)
                    .map(|k| m.get(((k & 3) << 2) | (k >> 2)).copied().unwrap_or(0))
                    .collect();
                for k in 0..desc.struct_members as usize {
                    if let Some(member) = kid(k) {
                        let n = self.set(
                            ctx,
                            member,
                            In::Host(&tr),
                            intype,
                            size,
                            incol,
                            PC_SCALAR,
                            index.wrapping_add(last),
                            is_pointer,
                        );
                        last = last.wrapping_add(n);
                    }
                }
            } else if (is_pointer || inclass == PC_MATRIX_ROWS) && desc.register_set != RS_BOOL {
                // Only the first member is set; the others get zeros.
                if let Some(k) = kid(0) {
                    last = self.set(
                        ctx,
                        k,
                        indata,
                        intype,
                        size,
                        incol,
                        inclass,
                        index.wrapping_add(last),
                        is_pointer,
                    );
                }
                for k in 1..desc.struct_members as usize {
                    if let Some(member) = kid(k) {
                        self.set(
                            ctx,
                            member,
                            In::Null,
                            intype,
                            size,
                            incol,
                            inclass,
                            0,
                            is_pointer,
                        );
                    }
                }
            } else {
                for k in 0..desc.struct_members as usize {
                    if let Some(member) = kid(k) {
                        let n = self.set(
                            ctx,
                            member,
                            indata,
                            intype,
                            size,
                            incol,
                            PC_SCALAR,
                            index.wrapping_add(last),
                            is_pointer,
                        );
                        last = last.wrapping_add(n);
                    }
                }
            }
            return last;
        }

        if desc.elements > 1 {
            for k in 0..desc.elements {
                if *size == 0 {
                    break;
                }
                let Some(e) = kid(k as usize) else {
                    break;
                };
                let n = self.set(
                    ctx,
                    e,
                    indata,
                    intype,
                    size,
                    incol,
                    inclass,
                    index.wrapping_add(last),
                    is_pointer,
                );
                last = last.wrapping_add(n);
                // Matrix rows into a vector array: a row's vector per register.
                if inclass == PC_MATRIX_ROWS && desc.class == PC_VECTOR && k % 4 == 3 {
                    last = last.wrapping_add(12);
                    *size = size.saturating_sub(12);
                }
            }
            return last;
        }

        let (mut cin, mut rin) = (1u32, 1u32);
        let (regcount, regsize) = match desc.class {
            PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS => {
                if inclass == PC_MATRIX_ROWS {
                    cin = incol;
                } else {
                    rin = incol;
                }
                (desc.register_count.min(desc.rows), desc.columns)
            }
            PC_MATRIX_COLUMNS => {
                if inclass == PC_MATRIX_ROWS {
                    rin = incol;
                } else {
                    cin = incol;
                }
                (desc.register_count.min(desc.columns), desc.rows)
            }
            _ => return 0,
        };
        let ret;
        match inclass {
            PC_SCALAR => {
                ret = rc;
                *size = size.wrapping_sub(rc);
            }
            PC_VECTOR => match desc.class {
                PC_MATRIX_ROWS => {
                    if *size < regcount.wrapping_mul(4) {
                        *size = 0;
                        return 0;
                    }
                    ret = regcount.wrapping_mul(4);
                    *size = size.wrapping_sub(ret);
                }
                PC_MATRIX_COLUMNS => {
                    ret = regsize.wrapping_mul(4);
                    *size = size.wrapping_sub(regcount.wrapping_mul(4));
                }
                PC_SCALAR => {
                    ret = 1;
                    *size = size.wrapping_sub(1);
                }
                PC_VECTOR => {
                    ret = 4;
                    *size = size.wrapping_sub(4);
                }
                _ => return 0,
            },
            PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => {
                ret = match desc.class {
                    PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => {
                        if *size < 16 {
                            *size = 0;
                            return 0;
                        }
                        16
                    }
                    PC_SCALAR if inclass == PC_MATRIX_ROWS => 4,
                    PC_SCALAR => 1,
                    PC_VECTOR if inclass == PC_MATRIX_ROWS => 1,
                    PC_VECTOR => 4,
                    _ => return 0,
                };
                *size = size.wrapping_sub(ret);
            }
            _ => return 0,
        }

        let vs = self.t.version & 0xffff_0000 == 0xfffe_0000;
        match desc.register_set {
            RS_BOOL => {
                let count = desc.register_count.min(rc);
                let mut l = 0u32;
                for i in 0..count {
                    let src = index
                        .wrapping_add(i.checked_div(regsize).unwrap_or(0).wrapping_mul(rin))
                        .wrapping_add(l.wrapping_mul(cin));
                    let t = get_index(ctx, indata, src);
                    let v = fx::convert(desc.ty, t, intype);
                    let out = fx::convert(PT_BOOL, v, desc.ty);
                    set_register(
                        ctx,
                        self.device,
                        vs,
                        RS_BOOL,
                        desc.register_index.wrapping_add(i),
                        &[out],
                        self.scratch,
                    );
                    l = l.wrapping_add(1);
                    if l >= regsize {
                        l = 0;
                    }
                }
            }
            RS_INT4 | RS_FLOAT4 => {
                let (outtype, init) = if desc.register_set == RS_INT4 {
                    (PT_INT, [0, 0, 1, 0])
                } else {
                    (PT_FLOAT, [0; 4])
                };
                for i in 0..regcount {
                    let mut vec = init;
                    for l in 0..regsize.min(4) {
                        let src = index
                            .wrapping_add(i.wrapping_mul(rin))
                            .wrapping_add(l.wrapping_mul(cin));
                        let t = get_index(ctx, indata, src);
                        let v = fx::convert(desc.ty, t, intype);
                        if let Some(slot) = vec.get_mut(l as usize) {
                            *slot = fx::convert(outtype, v, desc.ty);
                        }
                    }
                    set_register(
                        ctx,
                        self.device,
                        vs,
                        desc.register_set,
                        desc.register_index.wrapping_add(i),
                        &vec,
                        self.scratch,
                    );
                }
            }
            _ => return 0,
        }
        ret
    }
}

/// Run Wine's set() on the table's constant `handle` (a valid constant first, else
/// INVALIDCALL), with `run` choosing the arguments from the constant's desc.
fn with_constant(
    ctx: &mut Context,
    this: u32,
    device: u32,
    handle: u32,
    run: impl FnOnce(&mut Context, &Setter, usize, &ConstDesc) -> u32,
) -> u32 {
    let Some(t) = table(this) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(c) = valid_constant(ctx, &t, handle) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(desc) = t.desc(c).cloned() else {
        return D3DERR_INVALIDCALL;
    };
    let scratch = surface::Scratch::sized(ctx, 16);
    let s = Setter {
        t: &t,
        device,
        scratch: scratch.addr(),
    };
    let hr = run(ctx, &s, c, &desc);
    scratch.done(ctx);
    hr
}

// Wine: dlls/d3dx9_36/shader.c set_scalar
fn set_scalar(
    ctx: &mut Context,
    this: u32,
    device: u32,
    handle: u32,
    value: u32,
    intype: u32,
) -> u32 {
    with_constant(ctx, this, device, handle, |ctx, s, c, d| match d.class {
        PC_SCALAR => {
            let mut count = 1;
            s.set(
                ctx,
                c,
                In::Host(&[value]),
                intype,
                &mut count,
                d.columns,
                PC_SCALAR,
                0,
                false,
            );
            S_OK
        }
        PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS | PC_STRUCT => S_OK,
        _ => D3DERR_INVALIDCALL,
    })
}

/// Wine's set_scalar_array, set_vector, set_vector_array, set_matrix_array and
/// set_matrix_pointer_array: (input, count, input columns, input class, type).
#[allow(clippy::too_many_arguments)]
fn set_array(
    ctx: &mut Context,
    this: u32,
    device: u32,
    handle: u32,
    indata: In,
    count: u32,
    incol: Option<u32>,
    inclass: u32,
    intype: u32,
    is_pointer: bool,
    // Classes that answer D3D_OK without setting anything (set_vector's matrices).
    skip: &[u32],
) -> u32 {
    with_constant(ctx, this, device, handle, |ctx, s, c, d| match d.class {
        cl if skip.contains(&cl) => S_OK,
        PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS | PC_STRUCT => {
            let mut size = count;
            s.set(
                ctx,
                c,
                indata,
                intype,
                &mut size,
                incol.unwrap_or(d.columns),
                inclass,
                0,
                is_pointer,
            );
            S_OK
        }
        _ => D3DERR_INVALIDCALL,
    })
}

/// ID3DXConstantTable: 27 methods (IUnknown, ID3DXBuffer, its own), in Wine's vtable order.
pub mod ID3DXConstantTable {
    use super::*;

    com_methods!(
        "ID3DXConstantTable",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetBufferPointer",
            "GetBufferSize",
            "GetDesc",
            "GetConstantDesc",
            "GetSamplerIndex",
            "GetConstant",
            "GetConstantByName",
            "GetConstantElement",
            "SetDefaults",
            "SetValue",
            "SetBool",
            "SetBoolArray",
            "SetInt",
            "SetIntArray",
            "SetFloat",
            "SetFloatArray",
            "SetVector",
            "SetVectorArray",
            "SetMatrix",
            "SetMatrixArray",
            "SetMatrixPointerArray",
            "SetMatrixTranspose",
            "SetMatrixTransposeArray",
            "SetMatrixTransposePointerArray",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
    const IID_ID3DXBUFFER: [u8; 16] = [
        0x08, 0xfb, 0xa5, 0x8b, 0x95, 0x51, 0xe2, 0x40, 0xac, 0x58, 0x0d, 0x98, 0x9c, 0x3a, 0x01,
        0x02,
    ];
    /// The d3dx9 < 43 IID (include/d3dx9shader.h).
    const IID_ID3DXCONSTANTTABLE: [u8; 16] = [
        0x90, 0x31, 0xca, 0x9d, 0xb9, 0x38, 0xc3, 0x4f, 0x92, 0xe3, 0x39, 0xc6, 0xdd, 0xfb, 0x35,
        0x8b,
    ];

    /// HRESULT (REFIID riid; void **out)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXConstantTable::QueryInterface");
        let iid = guest::bytes(&ctx.memory, riid, 16).map(<[u8]>::to_vec);
        match iid {
            Some(g)
                if [IID_IUNKNOWN, IID_ID3DXBUFFER, IID_ID3DXCONSTANTTABLE]
                    .iter()
                    .any(|i| g == i) =>
            {
                AddRef(ctx, this);
                put(ctx, out, this);
                S_OK
            }
            _ => E_NOINTERFACE,
        }
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXConstantTable::AddRef");
        match tables().0.get_mut(&this) {
            Some(t) => {
                t.refs = t.refs.wrapping_add(1);
                t.refs
            }
            None => 0,
        }
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXConstantTable::Release");
        let mut st = tables();
        let Some(t) = st.0.get_mut(&this) else {
            return 0;
        };
        t.refs = t.refs.saturating_sub(1);
        let refs = t.refs;
        if refs == 0 {
            if let Some(t) = st.0.remove(&this) {
                drop(st);
                let heap = &mut kernel32::lock().process_heap;
                heap.free(&mut ctx.memory, t.ctab);
                heap.free(&mut ctx.memory, t.handles);
            }
        }
        refs
    }

    /// void * ()
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetBufferPointer
    #[win32_derive::dllexport]
    pub fn GetBufferPointer(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXConstantTable::GetBufferPointer");
        table(this).map_or(0, |t| t.ctab)
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetBufferSize
    #[win32_derive::dllexport]
    pub fn GetBufferSize(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXConstantTable::GetBufferSize");
        table(this).map_or(0, |t| t.size)
    }

    /// HRESULT (D3DXCONSTANTTABLE_DESC *desc)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("ID3DXConstantTable::GetDesc");
        let Some(t) = table(this) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        for (i, v) in [t.creator, t.version, t.constants].into_iter().enumerate() {
            put(ctx, at(desc, i as u32), v);
        }
        S_OK
    }

    /// HRESULT (D3DXHANDLE constant; D3DXCONSTANT_DESC *desc; UINT *count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetConstantDesc
    #[win32_derive::dllexport]
    pub fn GetConstantDesc(
        ctx: &mut Context,
        this: u32,
        constant: u32,
        desc: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::GetConstantDesc");
        let Some(t) = table(this) else {
            return D3DERR_INVALIDCALL;
        };
        let Some(d) = valid_constant(ctx, &t, constant).and_then(|c| t.desc(c).cloned()) else {
            return D3DERR_INVALIDCALL;
        };
        if desc != 0 {
            let words = [
                t.ctab.wrapping_add(d.name_offset),
                d.register_set,
                d.register_index,
                d.register_count,
                d.class,
                d.ty,
                d.rows,
                d.columns,
                d.elements,
                d.struct_members,
                d.bytes,
                d.default_offset.map_or(0, |o| t.ctab.wrapping_add(o)),
            ];
            for (i, v) in words.into_iter().enumerate() {
                put(ctx, at(desc, i as u32), v);
            }
        }
        if count != 0 {
            put(ctx, count, 1);
        }
        S_OK
    }

    /// UINT (D3DXHANDLE constant)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetSamplerIndex
    #[win32_derive::dllexport]
    pub fn GetSamplerIndex(ctx: &mut Context, this: u32, constant: u32) -> u32 {
        note("ID3DXConstantTable::GetSamplerIndex");
        let Some(t) = table(this) else {
            return u32::MAX;
        };
        match valid_constant(ctx, &t, constant).and_then(|c| t.desc(c)) {
            Some(d) if d.register_set == RS_SAMPLER => d.register_index,
            _ => u32::MAX,
        }
    }

    /// D3DXHANDLE (D3DXHANDLE constant; UINT index)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetConstant
    #[win32_derive::dllexport]
    pub fn GetConstant(ctx: &mut Context, this: u32, constant: u32, index: u32) -> u32 {
        note("ID3DXConstantTable::GetConstant");
        let Some(t) = table(this) else {
            return 0;
        };
        let found = if constant != 0 {
            valid_constant(ctx, &t, constant)
                .and_then(|c| t.nodes.get(c))
                .filter(|n| index < n.desc.struct_members)
                .and_then(|n| n.children.get(index as usize).copied())
        } else if index < t.constants {
            t.top.get(index as usize).copied()
        } else {
            None
        };
        found.map_or(0, |i| t.handle(i))
    }

    /// D3DXHANDLE (D3DXHANDLE constant; const char *name)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetConstantByName
    #[win32_derive::dllexport]
    pub fn GetConstantByName(ctx: &mut Context, this: u32, constant: u32, name: u32) -> u32 {
        note("ID3DXConstantTable::GetConstantByName");
        let Some(t) = table(this) else {
            return 0;
        };
        let c = valid_constant(ctx, &t, constant);
        let Some(name) = (name != 0).then(|| cstr(ctx, name)).flatten() else {
            return 0;
        };
        by_name(&t, c, &name).map_or(0, |i| t.handle(i))
    }

    /// D3DXHANDLE (D3DXHANDLE constant; UINT index)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_GetConstantElement
    #[win32_derive::dllexport]
    pub fn GetConstantElement(ctx: &mut Context, this: u32, constant: u32, index: u32) -> u32 {
        note("ID3DXConstantTable::GetConstantElement");
        let Some(t) = table(this) else {
            return 0;
        };
        let Some(c) = valid_constant(ctx, &t, constant) else {
            return 0;
        };
        let Some(n) = t.nodes.get(c) else {
            return 0;
        };
        if index >= n.desc.elements {
            return 0;
        }
        let e = if n.desc.elements > 1 {
            n.children.get(index as usize).copied()
        } else {
            Some(c)
        };
        e.map_or(0, |i| t.handle(i))
    }

    /// HRESULT (IDirect3DDevice9 *device)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetDefaults
    #[win32_derive::dllexport]
    pub fn SetDefaults(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXConstantTable::SetDefaults");
        let Some(t) = table(this) else {
            return D3DERR_INVALIDCALL;
        };
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        let vs = t.version & 0xffff_0000 == 0xfffe_0000;
        use d3d9::IDirect3DDevice9 as D;
        for &i in t.top.iter().take(t.constants as usize) {
            let Some(d) = t.desc(i) else {
                continue;
            };
            let Some(off) = d.default_offset else {
                continue;
            };
            let (reg, data, n) = (d.register_index, t.ctab.wrapping_add(off), d.register_count);
            let hr = match (d.register_set, vs) {
                (RS_BOOL, true) => D::SetVertexShaderConstantB(ctx, device, reg, data, n),
                (RS_BOOL, false) => D::SetPixelShaderConstantB(ctx, device, reg, data, n),
                (RS_INT4, true) => D::SetVertexShaderConstantI(ctx, device, reg, data, n),
                (RS_INT4, false) => D::SetPixelShaderConstantI(ctx, device, reg, data, n),
                (RS_FLOAT4, true) => D::SetVertexShaderConstantF(ctx, device, reg, data, n),
                (RS_FLOAT4, false) => D::SetPixelShaderConstantF(ctx, device, reg, data, n),
                _ => {
                    // Wine's FIXME "Unhandled register set" (a sampler's default): E_NOTIMPL.
                    crate::faked::faked!(
                        "d3dx9",
                        "ID3DXConstantTable::SetDefaults: a sampler register set's default not set (E_NOTIMPL, Wine's FIXME)"
                    );
                    E_NOTIMPL
                }
            };
            if hr != S_OK {
                return hr;
            }
        }
        S_OK
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const void *data; UINT bytes)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetValue
    #[win32_derive::dllexport]
    pub fn SetValue(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        data: u32,
        bytes: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetValue");
        if device == 0 || data == 0 {
            return D3DERR_INVALIDCALL;
        }
        with_constant(ctx, this, device, constant, |ctx, s, c, d| match d.class {
            PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS | PC_STRUCT => {
                let mut n = bytes >> 2;
                s.set(
                    ctx,
                    c,
                    In::Guest(data),
                    d.ty,
                    &mut n,
                    d.columns,
                    PC_SCALAR,
                    0,
                    false,
                );
                S_OK
            }
            _ => D3DERR_INVALIDCALL,
        })
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; BOOL b)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetBool
    #[win32_derive::dllexport]
    pub fn SetBool(ctx: &mut Context, this: u32, device: u32, constant: u32, b: u32) -> u32 {
        note("ID3DXConstantTable::SetBool");
        set_scalar(ctx, this, device, constant, b, PT_BOOL)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const BOOL *b; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetBoolArray
    #[win32_derive::dllexport]
    pub fn SetBoolArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        b: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetBoolArray");
        set_array(
            ctx,
            this,
            device,
            constant,
            In::Guest(b),
            count,
            None,
            PC_SCALAR,
            PT_BOOL,
            false,
            &[],
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; INT n)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetInt
    #[win32_derive::dllexport]
    pub fn SetInt(ctx: &mut Context, this: u32, device: u32, constant: u32, n: u32) -> u32 {
        note("ID3DXConstantTable::SetInt");
        set_scalar(ctx, this, device, constant, n, PT_INT)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const INT *n; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetIntArray
    #[win32_derive::dllexport]
    pub fn SetIntArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        n: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetIntArray");
        set_array(
            ctx,
            this,
            device,
            constant,
            In::Guest(n),
            count,
            None,
            PC_SCALAR,
            PT_INT,
            false,
            &[],
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; FLOAT f)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetFloat
    #[win32_derive::dllexport]
    pub fn SetFloat(ctx: &mut Context, this: u32, device: u32, constant: u32, f: f32) -> u32 {
        note("ID3DXConstantTable::SetFloat");
        set_scalar(ctx, this, device, constant, f.to_bits(), PT_FLOAT)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const FLOAT *f; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetFloatArray
    #[win32_derive::dllexport]
    pub fn SetFloatArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        f: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetFloatArray");
        set_array(
            ctx,
            this,
            device,
            constant,
            In::Guest(f),
            count,
            None,
            PC_SCALAR,
            PT_FLOAT,
            false,
            &[],
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXVECTOR4 *vector)
    // Wine: dlls/d3dx9_36/shader.c set_vector
    #[win32_derive::dllexport]
    pub fn SetVector(ctx: &mut Context, this: u32, device: u32, constant: u32, vector: u32) -> u32 {
        note("ID3DXConstantTable::SetVector");
        let skip = [PC_MATRIX_ROWS, PC_MATRIX_COLUMNS];
        set_array(
            ctx,
            this,
            device,
            constant,
            In::Guest(vector),
            4,
            Some(4),
            PC_VECTOR,
            PT_FLOAT,
            false,
            &skip,
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXVECTOR4 *vector;
    /// UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetVectorArray
    #[win32_derive::dllexport]
    pub fn SetVectorArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        vector: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetVectorArray");
        let n = count.wrapping_mul(4);
        set_array(
            ctx,
            this,
            device,
            constant,
            In::Guest(vector),
            n,
            Some(4),
            PC_VECTOR,
            PT_FLOAT,
            false,
            &[],
        )
    }

    fn matrices(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        m: In,
        count: u32,
        transpose: bool,
    ) -> u32 {
        let class = if transpose {
            PC_MATRIX_ROWS
        } else {
            PC_MATRIX_COLUMNS
        };
        let ptr = matches!(m, In::Pointers(_));
        set_array(
            ctx,
            this,
            device,
            constant,
            m,
            count.wrapping_mul(16),
            Some(4),
            class,
            PT_FLOAT,
            ptr,
            &[],
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX *matrix)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrix
    #[win32_derive::dllexport]
    pub fn SetMatrix(ctx: &mut Context, this: u32, device: u32, constant: u32, matrix: u32) -> u32 {
        note("ID3DXConstantTable::SetMatrix");
        matrices(ctx, this, device, constant, In::Guest(matrix), 1, false)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX *matrix; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrixArray
    #[win32_derive::dllexport]
    pub fn SetMatrixArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetMatrixArray");
        matrices(ctx, this, device, constant, In::Guest(matrix), count, false)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX **matrix; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrixPointerArray
    #[win32_derive::dllexport]
    pub fn SetMatrixPointerArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetMatrixPointerArray");
        matrices(
            ctx,
            this,
            device,
            constant,
            In::Pointers(matrix),
            count,
            false,
        )
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX *matrix)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrixTranspose
    #[win32_derive::dllexport]
    pub fn SetMatrixTranspose(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        matrix: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetMatrixTranspose");
        matrices(ctx, this, device, constant, In::Guest(matrix), 1, true)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX *matrix; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrixTransposeArray
    #[win32_derive::dllexport]
    pub fn SetMatrixTransposeArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetMatrixTransposeArray");
        matrices(ctx, this, device, constant, In::Guest(matrix), count, true)
    }

    /// HRESULT (IDirect3DDevice9 *device; D3DXHANDLE constant; const D3DXMATRIX **matrix; UINT count)
    // Wine: dlls/d3dx9_36/shader.c ID3DXConstantTableImpl_SetMatrixTransposePointerArray
    #[win32_derive::dllexport]
    pub fn SetMatrixTransposePointerArray(
        ctx: &mut Context,
        this: u32,
        device: u32,
        constant: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXConstantTable::SetMatrixTransposePointerArray");
        matrices(
            ctx,
            this,
            device,
            constant,
            In::Pointers(matrix),
            count,
            true,
        )
    }
}
