// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/d3dx9_36/mesh.c (LGPL-2.1-or-later)
// The whole file, as a precaution: its header says ported from Wine's mesh.c. See NOTICE and
// doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/mesh.c:
//   Copyright (C) 2005 Henri Verbeet
//   Copyright (C) 2006 Ivan Gyurdiev
//   Copyright (C) 2009 David Adam
//   Copyright (C) 2010 Tony Wasserka
//   Copyright (C) 2011 Dylan Smith
//   Copyright (C) 2011 Michael Mc Donnell
//   Copyright (C) 2013 Christian Costa
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.
//! ID3DXMesh and the mesh functions bf2142 imports, ported from Wine's dlls/d3dx9_36/mesh.c
//! (wine-12.0-rc1): D3DXCreateMesh/D3DXCreateMeshFVF, the mesh's methods, the shapes
//! (D3DXCreateBox, Polygon, Sphere, Cylinder, Torus), D3DXComputeNormals (Wine's
//! D3DXComputeTangentFrameEx normals path) and D3DXConvertMeshSubsetToSingleStrip (Wine's stub).
//!
//! The mesh's vertex and index buffers and vertex declaration are the device's own objects, as in
//! Wine; its attribute buffer is guest memory (LockAttributeBuffer hands out a pointer). Where Wine
//! is partial, so is this, with a faked! site: D3DXMESHOPT_VERTEXCACHE and STRIPREORDER, the
//! vertex reordering of D3DXMESHOPT_ATTRSORT, the vertex component conversions Wine leaves out.

use super::*;
use crate::faked::faked;
use crate::guest;
use d3d9::IDirect3DDevice9 as D;

const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;

pub const D3DXMESH_32BIT: u32 = 0x001;
const D3DXMESH_DONOTCLIP: u32 = 0x002;
const D3DXMESH_POINTS: u32 = 0x004;
const D3DXMESH_RTPATCHES: u32 = 0x008;
const D3DXMESH_NPATCHES: u32 = 0x4000;
const D3DXMESH_VB_SYSTEMMEM: u32 = 0x010;
const D3DXMESH_VB_MANAGED: u32 = 0x020;
const D3DXMESH_VB_WRITEONLY: u32 = 0x040;
const D3DXMESH_VB_DYNAMIC: u32 = 0x080;
const D3DXMESH_VB_SOFTWAREPROCESSING: u32 = 0x8000;
const D3DXMESH_IB_SYSTEMMEM: u32 = 0x100;
const D3DXMESH_IB_MANAGED: u32 = 0x200;
const D3DXMESH_IB_WRITEONLY: u32 = 0x400;
const D3DXMESH_IB_DYNAMIC: u32 = 0x800;
const D3DXMESH_IB_SOFTWAREPROCESSING: u32 = 0x10000;
pub const D3DXMESH_VB_SHARE: u32 = 0x1000;
const D3DXMESH_USEHWONLY: u32 = 0x2000;
pub const D3DXMESH_MANAGED: u32 = 0x220;

pub const D3DXMESHOPT_COMPACT: u32 = 0x0100_0000;
pub const D3DXMESHOPT_ATTRSORT: u32 = 0x0200_0000;
pub const D3DXMESHOPT_VERTEXCACHE: u32 = 0x0400_0000;
pub const D3DXMESHOPT_STRIPREORDER: u32 = 0x0800_0000;
pub const D3DXMESHOPT_IGNOREVERTS: u32 = 0x1000_0000;

const D3DUSAGE_WRITEONLY: u32 = 0x8;
const D3DUSAGE_SOFTWAREPROCESSING: u32 = 0x10;
const D3DUSAGE_DONOTCLIP: u32 = 0x20;
const D3DUSAGE_POINTS: u32 = 0x40;
const D3DUSAGE_RTPATCHES: u32 = 0x80;
const D3DUSAGE_NPATCHES: u32 = 0x100;
const D3DUSAGE_DYNAMIC: u32 = 0x200;
const D3DPOOL_DEFAULT: u32 = 0;
const D3DPOOL_MANAGED: u32 = 1;
const D3DPOOL_SYSTEMMEM: u32 = 2;
const D3DFMT_INDEX16: u32 = 101;
const D3DFMT_INDEX32: u32 = 102;
const D3DLOCK_READONLY: u32 = 0x10;
const D3DPT_TRIANGLELIST: u32 = 4;

pub const D3DFVF_XYZ: u32 = 0x002;
const D3DFVF_XYZRHW: u32 = 0x004;
const D3DFVF_XYZB1: u32 = 0x006;
const D3DFVF_XYZB2: u32 = 0x008;
const D3DFVF_XYZB3: u32 = 0x00a;
const D3DFVF_XYZB4: u32 = 0x00c;
const D3DFVF_XYZB5: u32 = 0x00e;
const D3DFVF_XYZW: u32 = 0x4002;
const D3DFVF_POSITION_MASK: u32 = 0x400e;
pub const D3DFVF_NORMAL: u32 = 0x010;
const D3DFVF_PSIZE: u32 = 0x020;
const D3DFVF_DIFFUSE: u32 = 0x040;
const D3DFVF_SPECULAR: u32 = 0x080;
const D3DFVF_TEXCOUNT_MASK: u32 = 0xf00;
const D3DFVF_TEXCOUNT_SHIFT: u32 = 8;
const D3DFVF_LASTBETA_UBYTE4: u32 = 0x1000;
const D3DFVF_LASTBETA_D3DCOLOR: u32 = 0x8000;
const D3DFVF_RESERVED0: u32 = 0x001;
const D3DFVF_RESERVED2: u32 = 0x6000;

pub const FLOAT1: u8 = 0;
pub const FLOAT2: u8 = 1;
pub const FLOAT3: u8 = 2;
pub const FLOAT4: u8 = 3;
pub const D3DCOLOR: u8 = 4;
pub const UBYTE4: u8 = 5;
pub const SHORT2: u8 = 6;
pub const SHORT4: u8 = 7;
pub const UBYTE4N: u8 = 8;
pub const SHORT2N: u8 = 9;
pub const SHORT4N: u8 = 10;
pub const USHORT2N: u8 = 11;
pub const USHORT4N: u8 = 12;
pub const FLOAT16_2: u8 = 15;
pub const FLOAT16_4: u8 = 16;
pub const UNUSED: u8 = 17;

pub const USAGE_POSITION: u8 = 0;
pub const USAGE_BLENDWEIGHT: u8 = 1;
pub const USAGE_BLENDINDICES: u8 = 2;
pub const USAGE_NORMAL: u8 = 3;
pub const USAGE_PSIZE: u8 = 4;
pub const USAGE_TEXCOORD: u8 = 5;
pub const USAGE_POSITIONT: u8 = 9;
pub const USAGE_COLOR: u8 = 10;

/// MAX_FVF_DECL_SIZE (MAXD3DDECLLENGTH + 1).
pub const MAX_FVF_DECL_SIZE: usize = 65;
const D3DX_PI: f32 = std::f32::consts::PI;

/// include/d3dx9mesh.h.
pub const IID_ID3DXBASEMESH: [u8; 16] = guid(
    0x7ed943dd,
    0x52e8,
    0x40b5,
    [0xa8, 0xd8, 0x76, 0x68, 0x5c, 0x40, 0x63, 0x30],
);
pub const IID_ID3DXMESH: [u8; 16] = guid(
    0x4020e5c2,
    0x1403,
    0x4929,
    [0x88, 0x3f, 0xe2, 0xe8, 0x49, 0xfa, 0xc1, 0x95],
);

/// A D3DVERTEXELEMENT9: Stream (u16), Offset (u16), Type, Method, Usage, UsageIndex.
pub type Elem = [u8; 8];
pub const END: Elem = [0xff, 0, 0, 0, UNUSED, 0, 0, 0];

pub fn elem(offset: u32, ty: u8, usage: u8, index: u8) -> Elem {
    let o = (offset as u16).to_le_bytes();
    [0, 0, o[0], o[1], ty, 0, usage, index]
}

fn stream(e: &Elem) -> u16 {
    u16::from_le_bytes([e[0], e[1]])
}
fn offset(e: &Elem) -> u32 {
    u16::from_le_bytes([e[2], e[3]]) as u32
}

/// Wine's d3dx_decltype_size (None past FLOAT16_4).
pub fn type_size(t: u8) -> Option<u32> {
    [4u32, 8, 12, 16, 4, 4, 4, 8, 4, 4, 8, 4, 8, 4, 4, 4, 8]
        .get(t as usize)
        .copied()
}

/// A declaration from guest memory, through its D3DDECL_END (at most MAX_FVF_DECL_SIZE
/// elements; one without an end in that many has none in the result).
pub fn read_decl(mem: &runtime::Memory, p: u32) -> Vec<Elem> {
    let mut v = Vec::new();
    for i in 0..MAX_FVF_DECL_SIZE as u32 {
        let e: Elem = mem.read(p.wrapping_add(i << 3));
        v.push(e);
        if stream(&e) == 0xff {
            break;
        }
    }
    v
}

fn write_decl(mem: &mut runtime::Memory, p: u32, decl: &[Elem]) {
    for (i, e) in decl.iter().enumerate() {
        mem.write::<Elem>(p.wrapping_add((i as u32) << 3), *e);
    }
}

/// An element of `decl`, D3DDECL_END past its end (as Wine reads its fixed-size arrays).
fn at(decl: &[Elem], i: usize) -> Elem {
    decl.get(i).copied().unwrap_or(END)
}

/// D3DXDeclaratorFromFVF: the declaration with its end.
// Wine: dlls/d3dx9_36/mesh.c D3DXDeclaratorFromFVF
pub fn declarator_from_fvf(fvf: u32) -> Result<Vec<Elem>, u32> {
    if fvf & (D3DFVF_RESERVED0 | D3DFVF_RESERVED2) != 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let mut d = Vec::new();
    let mut off = 0u32;
    let mut add = |d: &mut Vec<Elem>, ty: u8, usage: u8, idx: u8| {
        d.push(elem(off, ty, usage, idx));
        off = off.wrapping_add(type_size(ty).unwrap_or(0));
    };
    if fvf & D3DFVF_POSITION_MASK != 0 {
        let pos = fvf & D3DFVF_XYZB5;
        let has_blend = pos >= D3DFVF_XYZB1;
        let mut blend_count = 1u32.wrapping_add(pos.wrapping_sub(D3DFVF_XYZB1) >> 1);
        let has_blend_idx = fvf & (D3DFVF_LASTBETA_D3DCOLOR | D3DFVF_LASTBETA_UBYTE4) != 0;
        if has_blend_idx {
            blend_count = blend_count.wrapping_sub(1);
        }
        if fvf & D3DFVF_POSITION_MASK == D3DFVF_XYZW || (has_blend && blend_count > 4) {
            return Err(D3DERR_INVALIDCALL);
        }
        if fvf & D3DFVF_POSITION_MASK == D3DFVF_XYZRHW {
            add(&mut d, FLOAT4, USAGE_POSITIONT, 0);
        } else {
            add(&mut d, FLOAT3, USAGE_POSITION, 0);
        }
        if has_blend {
            match blend_count {
                1 => add(&mut d, FLOAT1, USAGE_BLENDWEIGHT, 0),
                2 => add(&mut d, FLOAT2, USAGE_BLENDWEIGHT, 0),
                3 => add(&mut d, FLOAT3, USAGE_BLENDWEIGHT, 0),
                4 => add(&mut d, FLOAT4, USAGE_BLENDWEIGHT, 0),
                _ => {}
            }
            if has_blend_idx {
                if fvf & D3DFVF_LASTBETA_UBYTE4 != 0 {
                    add(&mut d, UBYTE4, USAGE_BLENDINDICES, 0);
                } else {
                    add(&mut d, D3DCOLOR, USAGE_BLENDINDICES, 0);
                }
            }
        }
    }
    if fvf & D3DFVF_NORMAL != 0 {
        add(&mut d, FLOAT3, USAGE_NORMAL, 0);
    }
    if fvf & D3DFVF_PSIZE != 0 {
        add(&mut d, FLOAT1, USAGE_PSIZE, 0);
    }
    if fvf & D3DFVF_DIFFUSE != 0 {
        add(&mut d, D3DCOLOR, USAGE_COLOR, 0);
    }
    if fvf & D3DFVF_SPECULAR != 0 {
        add(&mut d, D3DCOLOR, USAGE_COLOR, 1);
    }
    let tex_count = (fvf & D3DFVF_TEXCOUNT_MASK) >> D3DFVF_TEXCOUNT_SHIFT;
    for i in 0..tex_count {
        let ty = match (fvf >> (i << 1).wrapping_add(16)) & 3 {
            3 => FLOAT1,
            0 => FLOAT2,
            1 => FLOAT3,
            _ => FLOAT4,
        };
        add(&mut d, ty, USAGE_TEXCOORD, i as u8);
    }
    d.push(END);
    Ok(d)
}

/// D3DXFVFFromDeclarator.
// Wine: dlls/d3dx9_36/mesh.c D3DXFVFFromDeclarator
pub fn fvf_from_declarator(decl: &[Elem]) -> Result<u32, u32> {
    let t = |i: usize| at(decl, i)[4];
    let u = |i: usize| at(decl, i)[6];
    let ui = |i: usize| at(decl, i)[7];
    let mut fvf = 0u32;
    let mut i = 0usize;
    if t(0) == FLOAT3 && u(0) == USAGE_POSITION {
        if t(1) == FLOAT4
            && u(1) == USAGE_BLENDWEIGHT
            && ui(1) == 0
            && t(2) == FLOAT1
            && u(2) == USAGE_BLENDINDICES
            && ui(2) == 0
        {
            return Err(D3DERR_INVALIDCALL);
        } else if (t(1) == UBYTE4 || t(1) == D3DCOLOR) && u(1) == USAGE_BLENDINDICES && ui(1) == 0 {
            fvf |= D3DFVF_XYZB1
                | if t(1) == UBYTE4 {
                    D3DFVF_LASTBETA_UBYTE4
                } else {
                    D3DFVF_LASTBETA_D3DCOLOR
                };
            i = 2;
        } else if t(1) <= FLOAT4 && u(1) == USAGE_BLENDWEIGHT && ui(1) == 0 {
            if (t(2) == UBYTE4 || t(2) == D3DCOLOR) && u(2) == USAGE_BLENDINDICES && ui(2) == 0 {
                fvf |= if t(2) == UBYTE4 {
                    D3DFVF_LASTBETA_UBYTE4
                } else {
                    D3DFVF_LASTBETA_D3DCOLOR
                };
                fvf |= match t(1) {
                    FLOAT1 => D3DFVF_XYZB2,
                    FLOAT2 => D3DFVF_XYZB3,
                    FLOAT3 => D3DFVF_XYZB4,
                    _ => D3DFVF_XYZB5,
                };
                i = 3;
            } else {
                fvf |= match t(1) {
                    FLOAT1 => D3DFVF_XYZB1,
                    FLOAT2 => D3DFVF_XYZB2,
                    FLOAT3 => D3DFVF_XYZB3,
                    _ => D3DFVF_XYZB4,
                };
                i = 2;
            }
        } else {
            fvf |= D3DFVF_XYZ;
            i = 1;
        }
    } else if t(0) == FLOAT4 && u(0) == USAGE_POSITIONT && ui(0) == 0 {
        fvf |= D3DFVF_XYZRHW;
        i = 1;
    }
    if t(i) == FLOAT3 && u(i) == USAGE_NORMAL {
        fvf |= D3DFVF_NORMAL;
        i = i.wrapping_add(1);
    }
    if t(i) == FLOAT1 && u(i) == USAGE_PSIZE && ui(i) == 0 {
        fvf |= D3DFVF_PSIZE;
        i = i.wrapping_add(1);
    }
    if t(i) == D3DCOLOR && u(i) == USAGE_COLOR && ui(i) == 0 {
        fvf |= D3DFVF_DIFFUSE;
        i = i.wrapping_add(1);
    }
    if t(i) == D3DCOLOR && u(i) == USAGE_COLOR && ui(i) == 1 {
        fvf |= D3DFVF_SPECULAR;
        i = i.wrapping_add(1);
    }
    let mut texture = 0u32;
    while texture < 8 {
        let e = at(decl, i);
        if stream(&e) == 0xff {
            break;
        }
        if e[6] != USAGE_TEXCOORD || e[7] as u32 != texture {
            return Err(D3DERR_INVALIDCALL);
        }
        let shift = (texture << 1).wrapping_add(16);
        fvf |= match e[4] {
            FLOAT1 => 3 << shift,
            FLOAT2 => 0,
            FLOAT3 => 1 << shift,
            FLOAT4 => 2 << shift,
            _ => return Err(D3DERR_INVALIDCALL),
        };
        i = i.wrapping_add(1);
        texture = texture.wrapping_add(1);
    }
    fvf |= texture << D3DFVF_TEXCOUNT_SHIFT;
    let mut off = 0u32;
    for e in decl.iter().take_while(|e| stream(e) != 0xff) {
        if offset(e) != off {
            return Err(D3DERR_INVALIDCALL);
        }
        off = off.wrapping_add(type_size(e[4]).unwrap_or(0));
    }
    Ok(fvf)
}

/// D3DXGetDeclVertexSize for a stream.
// Wine: dlls/d3dx9_36/mesh.c D3DXGetDeclVertexSize
pub fn decl_vertex_size(decl: &[Elem], stream_idx: u16) -> u32 {
    let mut size = 0u32;
    for e in decl.iter().take_while(|e| stream(e) != 0xff) {
        if stream(e) != stream_idx {
            continue;
        }
        let Some(ts) = type_size(e[4]) else { continue };
        size = size.max(offset(e).wrapping_add(ts));
    }
    size
}

#[derive(Clone, Default)]
struct Mesh {
    refs: u32,
    numfaces: u32,
    numvertices: u32,
    options: u32,
    fvf: u32,
    device: u32,
    /// The cached declaration, its end included (Wine's num_elem entries).
    decl: Vec<Elem>,
    /// The device's vertex declaration, 0 for one it refused (DrawSubset then fails).
    vdecl: u32,
    vsize: u32,
    vb: u32,
    ib: u32,
    /// numfaces DWORDs of guest memory.
    attrib: u32,
    attrib_lock: i32,
    /// D3DXATTRIBUTERANGE: AttribId, FaceStart, FaceCount, VertexStart, VertexCount.
    table: Vec<[u32; 5]>,
}

#[derive(Default)]
struct Meshes(HashMap<u32, Mesh>);
static MESHES: Mutex<Option<Meshes>> = Mutex::new(None);

fn meshes() -> LockedState<Meshes> {
    LockedState::from_or_init(&MESHES, Default::default)
}

fn mesh(this: u32) -> Option<Mesh> {
    meshes().0.get(&this).cloned()
}

/// A mesh for a call that reads all its vertices or faces into host tables. D3DXCreateMesh
/// wraps numvertices * vertex size and numfaces * 3 * index size to 32 bits, as Microsoft's
/// d3dx9_27 and Wine do (tools/wineprobe/d3dx9_mesh_wrap.ms-d3dx9_27.txt: 0x40000001 vertices
/// of 4 bytes make a 4-byte buffer, S_OK); such a mesh's buffers hold fewer elements than
/// it claims, which Microsoft's code would read past. Refused here (E_OUTOFMEMORY) rather
/// than tables of billions of entries (issue 984).
fn sized_mesh(this: u32) -> Result<Mesh, u32> {
    let m = mesh(this).ok_or(D3DERR_INVALIDCALL)?;
    let isize: u64 = if m.options & D3DXMESH_32BIT != 0 {
        4
    } else {
        2
    };
    let vbytes = u64::from(m.numvertices).saturating_mul(u64::from(m.vsize));
    let ibytes = u64::from(m.numfaces)
        .saturating_mul(3)
        .saturating_mul(isize);
    if vbytes > u64::from(u32::MAX) || ibytes > u64::from(u32::MAX) {
        crate::faked::faked!(
            "d3dx9",
            "ID3DXMesh: a mesh whose vertex/index counts wrapped its buffer sizes refuses whole-mesh calls (E_OUTOFMEMORY; Microsoft reads past its buffers)"
        );
        return Err(E_OUTOFMEMORY);
    }
    Ok(m)
}

fn update(this: u32, f: impl FnOnce(&mut Mesh)) {
    if let Some(m) = meshes().0.get_mut(&this) {
        f(m);
    }
}

/// Whether `this` is one of this module's meshes (Wine compares the vtable).
pub fn is_mesh(this: u32) -> bool {
    meshes().0.contains_key(&this)
}

fn out_obj(ctx: &mut Context, f: impl FnOnce(&mut Context, u32) -> u32) -> Result<u32, u32> {
    match with_scratch(ctx, 4, |ctx, p| (f(ctx, p), ctx.memory.read::<u32>(p))) {
        Some((S_OK, v)) => Ok(v),
        Some((hr, _)) => Err(hr),
        None => Err(E_OUTOFMEMORY),
    }
}

/// Lock a whole vertex (or index) buffer: its data's guest address.
fn lock_buf(ctx: &mut Context, buf: u32, vertex: bool, flags: u32) -> Result<u32, u32> {
    out_obj(ctx, |ctx, p| {
        if vertex {
            d3d9::IDirect3DVertexBuffer9::Lock(ctx, buf, 0, 0, p, flags)
        } else {
            d3d9::IDirect3DIndexBuffer9::Lock(ctx, buf, 0, 0, p, flags)
        }
    })
}

fn unlock_buf(ctx: &mut Context, buf: u32, vertex: bool) -> u32 {
    if vertex {
        d3d9::IDirect3DVertexBuffer9::Unlock(ctx, buf)
    } else {
        d3d9::IDirect3DIndexBuffer9::Unlock(ctx, buf)
    }
}

fn read_vec(ctx: &Context, p: u32, n: u32) -> Vec<u8> {
    guest::bytes(&ctx.memory, p, n as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_else(|| vec![0; n as usize])
}

fn write_vec(ctx: &mut Context, p: u32, b: &[u8]) {
    guest::write_bytes(&mut ctx.memory, p, b);
}

/// `x / 3` and `x % 3` (the face of an index, its corner), without an arithmetic panic path.
fn div3(x: u32) -> u32 {
    x.checked_div(3).unwrap_or(0)
}
fn rem3(x: u32) -> u32 {
    x.checked_rem(3).unwrap_or(0)
}
fn rem(x: u32, n: u32) -> u32 {
    x.checked_rem(n).unwrap_or(0)
}

/// Little-endian words, halves and floats from a byte slice (0 past its end).
fn le32(b: &[u8]) -> u32 {
    <[u8; 4]>::try_from(b.get(..4).unwrap_or_default()).map_or(0, u32::from_le_bytes)
}
fn le16(b: &[u8]) -> u16 {
    <[u8; 2]>::try_from(b.get(..2).unwrap_or_default()).map_or(0, u16::from_le_bytes)
}

/// Copy as much of `src` as fits into `dst`.
fn copy_into(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d = *s;
    }
}

fn words(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(le32).collect()
}

fn to_bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// The mesh's indices, widened to 32 bits.
fn read_indices(ctx: &mut Context, m: &Mesh) -> Result<Vec<u32>, u32> {
    let p = lock_buf(ctx, m.ib, false, D3DLOCK_READONLY)?;
    let n = m.numfaces.wrapping_mul(3);
    let v = if m.options & D3DXMESH_32BIT != 0 {
        words(&read_vec(ctx, p, n.wrapping_mul(4)))
    } else {
        read_vec(ctx, p, n.wrapping_mul(2))
            .chunks_exact(2)
            .map(|c| le16(c) as u32)
            .collect()
    };
    unlock_buf(ctx, m.ib, false);
    Ok(v)
}

/// Store `idx` as the mesh's indices (16-bit ones truncated, as Wine's WORD stores).
fn write_indices(ctx: &mut Context, m: &Mesh, idx: &[u32]) -> Result<(), u32> {
    let p = lock_buf(ctx, m.ib, false, 0)?;
    let b: Vec<u8> = if m.options & D3DXMESH_32BIT != 0 {
        to_bytes(idx)
    } else {
        idx.iter().flat_map(|x| (*x as u16).to_le_bytes()).collect()
    };
    write_vec(ctx, p, &b);
    unlock_buf(ctx, m.ib, false);
    Ok(())
}

fn read_attrib(ctx: &Context, m: &Mesh) -> Vec<u32> {
    words(&read_vec(ctx, m.attrib, m.numfaces.wrapping_mul(4)))
}

/// Whether D3DXCreateMesh and D3DXCreateMeshFVF refuse these counts: a 16-bit mesh takes at most
/// 0xfffe faces and 0xfffe vertices (0xffff is refused, where Wine takes any count), a 32-bit
/// mesh fewer than 0xffffffff vertices (d3dx9_mesh_limits.ms-d3dx9_27.txt, issue 1213). Only
/// D3DXCreateMesh is recorded; D3DXCreateMeshFVF takes the same limits by assumption, and the
/// clone and shape functions build their meshes without it.
fn counts_refused(numfaces: u32, numvertices: u32, options: u32) -> bool {
    if options & D3DXMESH_32BIT != 0 {
        numvertices == u32::MAX
    } else {
        numfaces > 0xfffe || numvertices > 0xfffe
    }
}

/// D3DXCreateMesh's work.
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateMesh
fn create_mesh(
    ctx: &mut Context,
    numfaces: u32,
    numvertices: u32,
    options: u32,
    decl: &[Elem],
    device: u32,
) -> Result<u32, u32> {
    if numfaces == 0
        || numvertices == 0
        || decl.is_empty()
        || device == 0
        || options & (D3DXMESH_VB_SHARE | D3DXMESH_USEHWONLY | 0xfffe_0000) != 0
    {
        return Err(D3DERR_INVALIDCALL);
    }
    // A 32-bit mesh whose index buffer's byte size (faces * 12) wraps to 0: E_INVALIDARG
    // (d3dx9_mesh_limits.ms-d3dx9_27.txt: 0x40000000 faces; d3dx9_mesh_limits2: 0x80000000;
    // d3dx9_mesh_wrap2.ms-d3dx9_27.txt: 0xc0000000). The answer is the device's, which the
    // recording had under d3dx9. Other wrapped sizes make a smaller buffer than the mesh claims;
    // see the attribute table below.
    if options & D3DXMESH_32BIT != 0 && numfaces.wrapping_mul(12) == 0 {
        return Err(E_INVALIDARG);
    }
    let mut num_elem = 0usize;
    while num_elem < MAX_FVF_DECL_SIZE - 1 && stream(&at(decl, num_elem)) != 0xff {
        if stream(&at(decl, num_elem)) != 0 {
            return Err(D3DERR_INVALIDCALL);
        }
        num_elem = num_elem.wrapping_add(1);
    }
    let num_elem = num_elem.wrapping_add(1);
    if num_elem >= MAX_FVF_DECL_SIZE {
        return Err(D3DERR_INVALIDCALL);
    }
    let decl: Vec<Elem> = (0..num_elem).map(|i| at(decl, i)).collect();
    let index_format = if options & D3DXMESH_32BIT != 0 {
        D3DFMT_INDEX32
    } else {
        D3DFMT_INDEX16
    };
    let mut iu = 0;
    let mut vu = 0;
    for (o, u) in [
        (D3DXMESH_DONOTCLIP, D3DUSAGE_DONOTCLIP),
        (D3DXMESH_POINTS, D3DUSAGE_POINTS),
        (D3DXMESH_RTPATCHES, D3DUSAGE_RTPATCHES),
        (D3DXMESH_NPATCHES, D3DUSAGE_NPATCHES),
    ] {
        if options & o != 0 {
            iu |= u;
            vu |= u;
        }
    }
    let vpool = if options & D3DXMESH_VB_SYSTEMMEM != 0 {
        D3DPOOL_SYSTEMMEM
    } else if options & D3DXMESH_VB_MANAGED != 0 {
        D3DPOOL_MANAGED
    } else {
        D3DPOOL_DEFAULT
    };
    let ipool = if options & D3DXMESH_IB_SYSTEMMEM != 0 {
        D3DPOOL_SYSTEMMEM
    } else if options & D3DXMESH_IB_MANAGED != 0 {
        D3DPOOL_MANAGED
    } else {
        D3DPOOL_DEFAULT
    };
    for (o, u) in [
        (D3DXMESH_VB_WRITEONLY, D3DUSAGE_WRITEONLY),
        (D3DXMESH_VB_DYNAMIC, D3DUSAGE_DYNAMIC),
        (D3DXMESH_VB_SOFTWAREPROCESSING, D3DUSAGE_SOFTWAREPROCESSING),
    ] {
        if options & o != 0 {
            vu |= u;
        }
    }
    for (o, u) in [
        (D3DXMESH_IB_WRITEONLY, D3DUSAGE_WRITEONLY),
        (D3DXMESH_IB_DYNAMIC, D3DUSAGE_DYNAMIC),
        (D3DXMESH_IB_SOFTWAREPROCESSING, D3DUSAGE_SOFTWAREPROCESSING),
    ] {
        if options & o != 0 {
            iu |= u;
        }
    }
    let fvf = fvf_from_declarator(&decl).unwrap_or(0);
    let dbytes: Vec<u8> = decl.iter().flatten().copied().collect();
    let vdecl = with_scratch(ctx, dbytes.len() as u32, |ctx, p| {
        write_vec(ctx, p, &dbytes);
        out_obj(ctx, |ctx, o| D::CreateVertexDeclaration(ctx, device, p, o))
    })
    .unwrap_or(Err(E_OUTOFMEMORY))?;
    let vsize = decl_vertex_size(&decl, 0);
    // The vertex buffer's byte size wrapping to 0 is E_INVALIDARG, as the index buffer's above
    // (d3dx9_mesh_wrap2.ms-d3dx9_27.txt: 0x40000000 vertices of 4 bytes, 0x20000000 of 8,
    // 0x10000000 of 16, 0x80000000 of 4); other wrapped sizes make a smaller buffer than the
    // mesh claims, which Microsoft takes (0x40000001 of 4 bytes, 0x55555556 of 12).
    if vsize != 0 && numvertices.wrapping_mul(vsize) == 0 {
        d3d9::release(ctx, vdecl);
        return Err(E_INVALIDARG);
    }
    let vb = match out_obj(ctx, |ctx, o| {
        D::CreateVertexBuffer(
            ctx,
            device,
            numvertices.wrapping_mul(vsize),
            vu,
            fvf,
            vpool,
            o,
            0,
        )
    }) {
        Ok(v) => v,
        Err(hr) => {
            d3d9::release(ctx, vdecl);
            return Err(hr);
        }
    };
    let isize = if index_format == D3DFMT_INDEX16 { 2 } else { 4 };
    let ib = match out_obj(ctx, |ctx, o| {
        D::CreateIndexBuffer(
            ctx,
            device,
            numfaces.wrapping_mul(3).wrapping_mul(isize),
            iu,
            index_format,
            ipool,
            o,
            0,
        )
    }) {
        Ok(v) => v,
        Err(hr) => {
            d3d9::release(ctx, vb);
            d3d9::release(ctx, vdecl);
            return Err(hr);
        }
    };
    // The attribute table: 4 bytes a face. Its size wraps from 0x40000000 faces, and Microsoft
    // takes those meshes (0x40000001 and 0x55555556 faces are S_OK with 12 and 8 byte buffers); a
    // table smaller than the faces the mesh claims isn't safe to hand out, so they are refused.
    // A table that doesn't fit the guest's heap is E_OUTOFMEMORY (Heap::alloc panics when full);
    // Microsoft takes 0x15555555 and 0x15555556 faces (a table of about 1.4 GB), refuses
    // 0x20000000 and 0x3fffffff of them with E_OUTOFMEMORY too.
    let bytes = numfaces.wrapping_mul(4);
    let attrib = if numfaces > 0x3fff_ffff {
        crate::faked::faked!(
            kind: "differs",
            "d3dx9",
            "D3DXCreateMesh: a 32-bit mesh of more than 0x3fffffff faces (an attribute table whose size wraps) is refused with E_OUTOFMEMORY; Microsoft's returns S_OK for 0x40000001 and 0x55555556"
        );
        None
    } else {
        let at = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, bytes.max(4));
        // Microsoft's E_OUTOFMEMORY from 0x20000000 faces on is the same answer (recorded).
        if at.is_none() && numfaces < 0x2000_0000 {
            crate::faked::faked!(
                kind: "differs",
                "d3dx9",
                "D3DXCreateMesh: an attribute table that doesn't fit the guest's heap is E_OUTOFMEMORY; Microsoft's takes tables up to about 1.4 GB (0x15555555 faces)"
            );
        }
        at
    };
    let Some(attrib) = attrib else {
        d3d9::release(ctx, ib);
        d3d9::release(ctx, vb);
        d3d9::release(ctx, vdecl);
        return Err(E_OUTOFMEMORY);
    };
    if let Some(b) = guest::bytes_mut(&mut ctx.memory, attrib, bytes as usize) {
        b.fill(0);
    }
    let obj = ID3DXMesh::new(ctx);
    d3d9::addref(device);
    meshes().0.insert(
        obj,
        Mesh {
            refs: 1,
            numfaces,
            numvertices,
            options,
            fvf,
            device,
            decl,
            vdecl,
            vsize,
            vb,
            ib,
            attrib,
            attrib_lock: 0,
            table: Vec::new(),
        },
    );
    Ok(obj)
}

/// `null_on_failure`: D3DXCreateMesh and D3DXCreateMeshFVF write NULL to `out` on E_OUTOFMEMORY and
/// E_INVALIDARG (recorded); the clones leave the caller's pointer alone when they fail (not
/// recorded).
pub(super) fn out_mesh(
    ctx: &mut Context,
    r: Result<u32, u32>,
    out: u32,
    null_on_failure: bool,
) -> u32 {
    match r {
        Ok(m) => {
            ctx.memory.write::<u32>(out, m);
            S_OK
        }
        Err(hr) => {
            // d3dx9_mesh_wrap2.ms-d3dx9_27.txt: D3DXCreateMesh NULLs the out pointer on
            // E_OUTOFMEMORY and E_INVALIDARG.
            if null_on_failure && (hr == E_OUTOFMEMORY || hr == E_INVALIDARG) {
                ctx.memory.write::<u32>(out, 0);
            }
            hr
        }
    }
}

/// HRESULT (DWORD numfaces; DWORD numvertices; DWORD options;
/// const D3DVERTEXELEMENT9 *declaration; IDirect3DDevice9 *device; ID3DXMesh **mesh)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateMesh
#[win32_derive::dllexport]
pub fn D3DXCreateMesh(
    ctx: &mut Context,
    numfaces: u32,
    numvertices: u32,
    options: u32,
    declaration: u32,
    device: u32,
    mesh: u32,
) -> u32 {
    note("D3DXCreateMesh");
    if declaration == 0 || mesh == 0 {
        return D3DERR_INVALIDCALL;
    }
    let decl = read_decl(&ctx.memory, declaration);
    let r = if counts_refused(numfaces, numvertices, options) {
        Err(D3DERR_INVALIDCALL)
    } else {
        create_mesh(ctx, numfaces, numvertices, options, &decl, device)
    };
    out_mesh(ctx, r, mesh, true)
}

/// HRESULT (DWORD face_count; DWORD vertex_count; DWORD options; DWORD fvf;
/// IDirect3DDevice9 *device; ID3DXMesh **mesh)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateMeshFVF
#[win32_derive::dllexport]
pub fn D3DXCreateMeshFVF(
    ctx: &mut Context,
    face_count: u32,
    vertex_count: u32,
    options: u32,
    fvf: u32,
    device: u32,
    mesh: u32,
) -> u32 {
    note("D3DXCreateMeshFVF");
    let decl = match declarator_from_fvf(fvf) {
        Ok(d) => d,
        Err(hr) => return hr,
    };
    if mesh == 0 {
        return D3DERR_INVALIDCALL;
    }
    let r = if counts_refused(face_count, vertex_count, options) {
        Err(D3DERR_INVALIDCALL)
    } else {
        create_mesh(ctx, face_count, vertex_count, options, &decl, device)
    };
    out_mesh(ctx, r, mesh, true)
}

/// HRESULT (ID3DXBaseMesh *mesh_in; DWORD attribute_id; DWORD ib_flags;
/// IDirect3DIndexBuffer9 **index_buffer; DWORD *index_count)
// Wine: dlls/d3dx9_36/mesh.c D3DXConvertMeshSubsetToSingleStrip is a stub: E_NOTIMPL.
#[win32_derive::dllexport]
pub fn D3DXConvertMeshSubsetToSingleStrip(
    _ctx: &mut Context,
    _mesh_in: u32,
    _attribute_id: u32,
    _ib_flags: u32,
    _index_buffer: u32,
    _index_count: u32,
) -> u32 {
    note("D3DXConvertMeshSubsetToSingleStrip");
    faked!(
        "d3dx9",
        "D3DXConvertMeshSubsetToSingleStrip: Wine's stub (mesh.c): E_NOTIMPL, no strip"
    );
    E_NOTIMPL
}

// --- Vertex component conversion (CloneMesh) -------------------------------------------------

fn f32_at(b: &[u8], i: usize) -> f32 {
    let i = i.wrapping_mul(4);
    b.get(i..i.wrapping_add(4))
        .map_or(0.0, |c| f32::from_bits(le32(c)))
}

fn i16_at(b: &[u8], i: usize) -> f32 {
    let i = i.wrapping_mul(2);
    b.get(i..i.wrapping_add(2))
        .map_or(0.0, |c| le16(c) as i16 as f32)
}

fn u8_at(b: &[u8], i: usize) -> f32 {
    b.get(i).map_or(0.0, |&x| x as f32)
}

fn half_to_f32(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as f32;
    match e {
        0 => s * m * 2f32.powi(-24),
        31 => {
            if m == 0.0 {
                s * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => s * (1.0 + m * (1.0 / 1024.0)) * 2f32.powi(e.wrapping_sub(15)),
    }
}

fn f32_to_half(f: f32) -> u16 {
    // D3DXFloat32To16Array's conversion (math.rs).
    super::math::float_32_to_16(f)
}

fn simple_round(v: f32) -> i32 {
    (v + 0.5) as i32
}

fn clamp_ubyten(v: f32) -> f32 {
    let v = v * 255.0;
    if v < 0.0 { 0.0 } else { v.min(255.0) }
}

fn clamp_shortn(v: f32) -> f32 {
    let v = v * 32767.0;
    if v <= -32768.0 {
        -32767.0
    } else if v > 32767.0 {
        32767.0
    } else {
        v
    }
}

fn clamp_ushortn(v: f32) -> f32 {
    let v = v * 65535.0;
    if v < 0.0 { 0.0 } else { v.min(65535.0) }
}

/// Wine's convert_float4: `src` (x, y, z, w) stored as `ty`; false for a type it doesn't write.
fn convert_float4(dst: &mut Vec<u8>, s: [f32; 4], ty: u8) -> bool {
    let [x, y, z, w] = s;
    match ty {
        FLOAT1..=FLOAT4 => {
            for v in s.iter().take((ty as usize).wrapping_add(1)) {
                dst.extend(v.to_le_bytes());
            }
        }
        D3DCOLOR => {
            for v in [z, y, x, w] {
                dst.push(simple_round(clamp_ubyten(v)) as u8);
            }
        }
        UBYTE4 => {
            for v in s {
                dst.push(if v < 0.0 { 0 } else { simple_round(v) as u8 });
            }
        }
        SHORT2 | SHORT4 => {
            let n = if ty == SHORT2 { 2 } else { 4 };
            for v in s.iter().take(n) {
                dst.extend((simple_round(*v) as i16).to_le_bytes());
            }
        }
        UBYTE4N => {
            for v in s {
                dst.push(simple_round(clamp_ubyten(v)) as u8);
            }
        }
        SHORT2N | SHORT4N => {
            let n = if ty == SHORT2N { 2 } else { 4 };
            for v in s.iter().take(n) {
                dst.extend((simple_round(clamp_shortn(*v)) as i16).to_le_bytes());
            }
        }
        USHORT2N | USHORT4N => {
            let n = if ty == USHORT2N { 2 } else { 4 };
            for v in s.iter().take(n) {
                dst.extend((simple_round(clamp_ushortn(*v)) as u16).to_le_bytes());
            }
        }
        FLOAT16_2 | FLOAT16_4 => {
            let n = if ty == FLOAT16_2 { 2 } else { 4 };
            for v in s.iter().take(n) {
                dst.extend(f32_to_half(*v).to_le_bytes());
            }
        }
        _ => return false,
    }
    true
}

/// Wine's convert_component: `src` of type `ts` as type `td` (None: a conversion Wine lacks,
/// the destination left zeroed).
fn convert_component(src: &[u8], td: u8, ts: u8) -> Option<Vec<u8>> {
    let s = match ts {
        FLOAT1 => [f32_at(src, 0), 0.0, 0.0, 1.0],
        FLOAT2 => [f32_at(src, 0), f32_at(src, 1), 0.0, 1.0],
        FLOAT3 => [f32_at(src, 0), f32_at(src, 1), f32_at(src, 2), 1.0],
        FLOAT4 => [
            f32_at(src, 0),
            f32_at(src, 1),
            f32_at(src, 2),
            f32_at(src, 3),
        ],
        D3DCOLOR => [
            u8_at(src, 2) / 255.0,
            u8_at(src, 1) / 255.0,
            u8_at(src, 0) / 255.0,
            u8_at(src, 3) / 255.0,
        ],
        UBYTE4 => [u8_at(src, 0), u8_at(src, 1), u8_at(src, 2), u8_at(src, 3)],
        SHORT2 => [i16_at(src, 0), i16_at(src, 1), 0.0, 1.0],
        SHORT4 => [
            i16_at(src, 0),
            i16_at(src, 1),
            i16_at(src, 2),
            i16_at(src, 3),
        ],
        UBYTE4N => [
            u8_at(src, 0) / 255.0,
            u8_at(src, 1) / 255.0,
            u8_at(src, 2) / 255.0,
            u8_at(src, 3) / 255.0,
        ],
        SHORT2N => [i16_at(src, 0) / 32767.0, i16_at(src, 1) / 32767.0, 0.0, 1.0],
        SHORT4N => [
            i16_at(src, 0) / 32767.0,
            i16_at(src, 1) / 32767.0,
            i16_at(src, 2) / 32767.0,
            i16_at(src, 3) / 32767.0,
        ],
        FLOAT16_2 | FLOAT16_4 => {
            let h = |i: usize| {
                let i = i.wrapping_mul(2);
                src.get(i..i.wrapping_add(2))
                    .map_or(0.0, |c| half_to_f32(le16(c)))
            };
            if ts == FLOAT16_2 {
                [h(0), h(1), 0.0, 1.0]
            } else {
                [h(0), h(1), h(2), h(3)]
            }
        }
        _ => return None,
    };
    let mut out = Vec::new();
    convert_float4(&mut out, s, td).then_some(out)
}

// --- Geometry helpers ---------------------------------------------------------------------------

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

/// D3DXVec3Normalize (a zero vector stays zero).
fn vnormalize(v: [f32; 3]) -> [f32; 3] {
    let n = length(v);
    if n == 0.0 {
        return [0.0; 3];
    }
    [v[0] / n, v[1] / n, v[2] / n]
}

/// The float3 at `off` of vertex `i`.
fn vec3_at(vb: &[u8], vsize: u32, i: u32, off: u32) -> [f32; 3] {
    let base = (vsize as usize)
        .wrapping_mul(i as usize)
        .wrapping_add(off as usize);
    let f = |k: usize| {
        let p = base.wrapping_add(k.wrapping_mul(4));
        vb.get(p..p.wrapping_add(4))
            .map_or(0.0, |c| f32::from_bits(le32(c)))
    };
    [f(0), f(1), f(2)]
}

fn put_f32s(vb: &mut [u8], at: usize, v: &[f32]) {
    for (k, x) in v.iter().enumerate() {
        let p = at.wrapping_add(k.wrapping_mul(4));
        if let Some(d) = vb.get_mut(p..p.wrapping_add(4)) {
            copy_into(d, &x.to_le_bytes());
        }
    }
}

// --- The methods' work ------------------------------------------------------------------------

/// GenerateAdjacency's work, on the vertices' positions (each vertex's first float3).
// Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GenerateAdjacency
fn generate_adjacency(vb: &[u8], vsize: u32, idx: &[u32], nv: u32, epsilon: f32) -> Vec<u32> {
    const NONE: u32 = u32::MAX;
    let nf3 = idx.len();
    let pos = |i: u32| vec3_at(vb, vsize, i, 0);
    let mut adjacency = vec![NONE; nf3];
    let mut shared = vec![NONE; nf3];
    // (key, vertex index, first shared index)
    let mut sorted: Vec<(f32, u32, u32)> = (0..nv)
        .map(|i| {
            let p = pos(i);
            (p[0] + p[1] + p[2], i, NONE)
        })
        .collect();
    for (i, &v) in idx.iter().enumerate() {
        if let Some(s) = sorted.get_mut(v as usize) {
            if let Some(x) = shared.get_mut(i) {
                *x = s.2;
            }
            s.2 = i as u32;
        }
    }
    // qsort by key (Wine's qsort isn't stable; equal keys keep vertex order here).
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let get = |v: &[u32], i: u32| v.get(i as usize).copied().unwrap_or(NONE);
    let eps_sq = epsilon * epsilon;
    for i in 0..sorted.len() {
        let (key_a, va, _) = sorted.get(i).copied().unwrap_or((0.0, 0, NONE));
        let vertex_a = pos(va);
        let mut shared_a = sorted.get(i).map_or(NONE, |s| s.2);
        while shared_a != NONE {
            let mut j = i;
            let mut shared_b = get(&shared, shared_a);
            loop {
                while shared_b != NONE {
                    let base_a = div3(shared_a).wrapping_mul(3);
                    let base_b = div3(shared_b).wrapping_mul(3);
                    let mut adjacent =
                        (0..3).any(|k| get(&adjacency, base_b.wrapping_add(k)) == div3(shared_a));
                    if !adjacent {
                        for k in 1..=2u32 {
                            let via = base_a.wrapping_add(rem3(shared_a.wrapping_add(k)));
                            let vib = base_b
                                .wrapping_add(rem3(shared_b.wrapping_add(3u32.wrapping_sub(k))));
                            let (ia, ib) = (get(idx, via), get(idx, vib));
                            adjacent = ia == ib;
                            if !adjacent && epsilon >= 0.0 {
                                let d = sub(pos(ia), pos(ib));
                                let lsq = dot(d, d);
                                adjacent = if epsilon == 0.0 {
                                    lsq == 0.0
                                } else {
                                    lsq < eps_sq
                                };
                            }
                            if adjacent {
                                let adj_a = base_a
                                    .wrapping_add(2)
                                    .wrapping_sub(rem3(via.wrapping_add(shared_a).wrapping_add(1)));
                                let adj_b = base_b
                                    .wrapping_add(2)
                                    .wrapping_sub(rem3(vib.wrapping_add(shared_b).wrapping_add(1)));
                                if get(&adjacency, adj_a) == NONE && get(&adjacency, adj_b) == NONE
                                {
                                    if let Some(x) = adjacency.get_mut(adj_a as usize) {
                                        *x = div3(base_b);
                                    }
                                    if let Some(x) = adjacency.get_mut(adj_b as usize) {
                                        *x = div3(base_a);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    shared_b = get(&shared, shared_b);
                }
                let mut found = false;
                while {
                    j = j.wrapping_add(1);
                    j < sorted.len()
                } {
                    let (key_b, vb_i, _) = sorted.get(j).copied().unwrap_or((0.0, 0, NONE));
                    if key_b - key_a > epsilon * 3.0 {
                        j = sorted.len();
                        break;
                    }
                    let vertex_b = pos(vb_i);
                    if (vertex_a[0] - vertex_b[0]).abs() <= epsilon
                        && (vertex_a[1] - vertex_b[1]).abs() <= epsilon
                        && (vertex_a[2] - vertex_b[2]).abs() <= epsilon
                    {
                        found = true;
                        break;
                    }
                }
                if !found || j >= sorted.len() {
                    break;
                }
                shared_b = sorted.get(j).map_or(NONE, |s| s.2);
            }
            let next = get(&shared, sorted.get(i).map_or(NONE, |s| s.2));
            if let Some(s) = sorted.get_mut(i) {
                s.2 = next;
            }
            shared_a = next;
        }
    }
    adjacency
}

/// ConvertPointRepsToAdjacency's work.
// Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_ConvertPointRepsToAdjacency, init_edge_face_map,
// find_adjacent_face (each vertex's list newest first, as list_add_head builds it)
fn point_reps_to_adjacency(idx: &[u32], reps: &[u32], nf: u32) -> Vec<u32> {
    let rep = |v: u32| reps.get(v as usize).copied().unwrap_or(v);
    let ix = |i: u32| idx.get(i as usize).copied().unwrap_or(0);
    let mut lists: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    for face in 0..nf {
        for edge in 0..3u32 {
            let v1 = ix(face.wrapping_mul(3).wrapping_add(edge));
            let v2 = ix(face
                .wrapping_mul(3)
                .wrapping_add(rem3(edge.wrapping_add(1))));
            if v1 != v2 {
                lists.entry(rep(v1)).or_default().push((rep(v2), face));
            }
        }
    }
    let mut adjacency = Vec::with_capacity(idx.len());
    for face in 0..nf {
        for edge in 0..3u32 {
            let v1 = rep(ix(face.wrapping_mul(3).wrapping_add(edge)));
            let v2 = rep(ix(face
                .wrapping_mul(3)
                .wrapping_add(rem3(edge.wrapping_add(1)))));
            let adj = lists
                .get(&v2)
                .and_then(|l| l.iter().rev().find(|(w, _)| *w == v1))
                .map_or(u32::MAX, |(_, f)| *f);
            adjacency.push(adj);
        }
    }
    adjacency
}

/// ConvertAdjacencyToPointReps's work; Err for an adjacent face out of range.
// Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_ConvertAdjacencyToPointReps, propagate_face_vertices
fn adjacency_to_point_reps(
    adjacency: &[u32],
    idx: &[u32],
    nf: u32,
    nv: u32,
) -> Result<Vec<u32>, u32> {
    let mut reps: Vec<u32> = (0..nv).collect();
    let mut new_idx = idx.to_vec();
    let propagate = |face: u32, reps: &mut Vec<u32>, new_idx: &mut Vec<u32>| -> Result<(), u32> {
        let base = face.wrapping_mul(3);
        for edge in 0..3u32 {
            let adj = adjacency
                .get(base.wrapping_add(edge) as usize)
                .copied()
                .unwrap_or(u32::MAX);
            if adj == u32::MAX {
                continue;
            }
            if adj >= nf {
                return Err(D3DERR_INVALIDCALL);
            }
            let adj_base = adj.wrapping_mul(3);
            let mut opp = 0u32;
            while opp < 3 {
                if adjacency.get(adj_base.wrapping_add(opp) as usize).copied() == Some(face) {
                    break;
                }
                opp = opp.wrapping_add(1);
            }
            for i in 0..2u32 {
                let from =
                    base.wrapping_add(rem3(edge.wrapping_add(1u32.wrapping_sub(i)))) as usize;
                let to = adj_base.wrapping_add(rem3(opp.wrapping_add(i))) as usize;
                let (Some(&f), Some(&t)) = (new_idx.get(from), new_idx.get(to)) else {
                    continue;
                };
                if t > f {
                    if let Some(x) = new_idx.get_mut(to) {
                        *x = f;
                    }
                    let old = idx.get(to).copied().unwrap_or(0);
                    if let Some(x) = reps.get_mut(old as usize) {
                        *x = f;
                    }
                }
            }
        }
        Ok(())
    };
    for face in 0..nf {
        propagate(face, &mut reps, &mut new_idx)?;
    }
    for face in 0..nf {
        propagate(
            nf.wrapping_sub(1).wrapping_sub(face),
            &mut reps,
            &mut new_idx,
        )?;
    }
    Ok(reps)
}

/// CloneMesh's work.
// Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_CloneMesh, convert_vertex_buffer
fn clone_mesh(
    ctx: &mut Context,
    this: u32,
    options: u32,
    decl: &[Elem],
    device: u32,
) -> Result<u32, u32> {
    let m = sized_mesh(this)?;
    let clone = create_mesh(
        ctx,
        m.numfaces,
        m.numvertices,
        options & !D3DXMESH_VB_SHARE,
        decl,
        device,
    )?;
    let c = mesh(clone).ok_or(D3DERR_INVALIDCALL)?;
    let decl_len = |d: &[Elem]| d.iter().take_while(|e| stream(e) != 0xff).count();
    let n1 = decl_len(decl);
    let same = n1 == decl_len(&m.decl) && decl.get(..n1) == m.decl.get(..n1);
    let fail = |ctx: &mut Context, hr: u32| {
        ID3DXMesh::Release(ctx, clone);
        Err(hr)
    };
    if options & D3DXMESH_VB_SHARE != 0 {
        if !same {
            return fail(ctx, D3DERR_INVALIDCALL);
        }
        d3d9::addref(m.vb);
        d3d9::release(ctx, c.vb);
        update(clone, |c| c.vb = m.vb);
    } else {
        let nbytes = m.numvertices.wrapping_mul(m.vsize);
        let src = match lock_buf(ctx, m.vb, true, D3DLOCK_READONLY) {
            Ok(p) => read_vec(ctx, p, nbytes),
            Err(hr) => return fail(ctx, hr),
        };
        unlock_buf(ctx, m.vb, true);
        let dst_bytes = if same {
            src
        } else {
            let mut dst = vec![0u8; c.numvertices.wrapping_mul(c.vsize) as usize];
            for oe in m.decl.iter().take_while(|e| stream(e) != 0xff) {
                let Some(ne) = c
                    .decl
                    .iter()
                    .take_while(|e| stream(e) != 0xff)
                    .find(|e| e[6] == oe[6] && e[7] == oe[7])
                else {
                    continue;
                };
                let ts = type_size(oe[4]).unwrap_or(0) as usize;
                for j in 0..m.numvertices as usize {
                    let s = j
                        .wrapping_mul(m.vsize as usize)
                        .wrapping_add(offset(oe) as usize);
                    let d = j
                        .wrapping_mul(c.vsize as usize)
                        .wrapping_add(offset(ne) as usize);
                    let comp = src.get(s..s.wrapping_add(ts)).unwrap_or_default();
                    let out = if oe[4] == ne[4] {
                        Some(comp.to_vec())
                    } else {
                        let r = convert_component(comp, ne[4], oe[4]);
                        if r.is_none() {
                            faked!(
                                "d3dx9",
                                "ID3DXMesh::CloneMesh: a vertex component conversion Wine lacks (mesh.c convert_component): left zero"
                            );
                        }
                        r
                    };
                    if let Some(out) = out
                        && let Some(dd) = dst.get_mut(d..d.wrapping_add(out.len()))
                    {
                        copy_into(dd, &out);
                    }
                }
            }
            dst
        };
        match lock_buf(ctx, c.vb, true, 0) {
            Ok(p) => write_vec(ctx, p, &dst_bytes),
            Err(hr) => return fail(ctx, hr),
        }
        unlock_buf(ctx, c.vb, true);
    }
    let idx = match read_indices(ctx, &m) {
        Ok(v) => v,
        Err(hr) => return fail(ctx, hr),
    };
    let c = mesh(clone).ok_or(D3DERR_INVALIDCALL)?;
    if let Err(hr) = write_indices(ctx, &c, &idx) {
        return fail(ctx, hr);
    }
    let attrib = read_attrib(ctx, &m);
    write_vec(ctx, c.attrib, &to_bytes(&attrib));
    update(clone, |c| c.table = m.table.clone());
    Ok(clone)
}

/// OptimizeInplace's work.
// Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_OptimizeInplace, compact_mesh,
// remap_faces_for_attrsort, fill_attribute_table
fn optimize_inplace(
    ctx: &mut Context,
    this: u32,
    flags: u32,
    adjacency_in: u32,
    adjacency_out: u32,
    face_remap_out: u32,
    vertex_remap_out: u32,
) -> u32 {
    if flags == 0 {
        return D3DERR_INVALIDCALL;
    }
    let cache_strip = D3DXMESHOPT_VERTEXCACHE | D3DXMESHOPT_STRIPREORDER;
    if adjacency_in == 0 && flags & cache_strip != 0 {
        return D3DERR_INVALIDCALL;
    }
    if flags & cache_strip == cache_strip {
        return D3DERR_INVALIDCALL;
    }
    // (The argument checks first, as Wine's; then the mesh's sizes.)
    let m = match sized_mesh(this) {
        Ok(m) => m,
        Err(hr) => return hr,
    };
    if flags & cache_strip != 0 {
        faked!(
            "d3dx9",
            "ID3DXMesh::OptimizeInplace: D3DXMESHOPT_VERTEXCACHE/STRIPREORDER, Wine's FIXME (mesh.c): E_NOTIMPL"
        );
        return E_NOTIMPL;
    }
    let nf = m.numfaces;
    let mut idx = match read_indices(ctx, &m) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let mut vertex_remap: Option<Vec<u32>> = None;
    let mut new_nv = 0u32;
    let mut face_remap: Option<Vec<u32>> = None;
    let mut sorted_attrib: Vec<u32> = Vec::new();
    if flags & (D3DXMESHOPT_COMPACT | D3DXMESHOPT_IGNOREVERTS | D3DXMESHOPT_ATTRSORT)
        == D3DXMESHOPT_COMPACT
    {
        // compact_mesh
        let nv = m.numvertices as usize;
        let mut remap = vec![0u32; nv];
        for &v in &idx {
            if let Some(x) = remap.get_mut(v as usize) {
                *x = 1;
            }
        }
        let mut used = 0u32;
        for x in remap.iter_mut() {
            if *x != 0 {
                *x = used;
                used = used.wrapping_add(1);
            } else {
                *x = u32::MAX;
            }
        }
        for v in idx.iter_mut() {
            *v = remap.get(*v as usize).copied().unwrap_or(u32::MAX);
        }
        let mut back = vec![u32::MAX; nv];
        let mut k = 0usize;
        for (i, &x) in remap.iter().enumerate() {
            if x != u32::MAX {
                if let Some(b) = back.get_mut(k) {
                    *b = i as u32;
                }
                k = k.wrapping_add(1);
            }
        }
        new_nv = used;
        vertex_remap = Some(back);
    } else if flags & D3DXMESHOPT_ATTRSORT != 0 {
        if flags & D3DXMESHOPT_IGNOREVERTS == 0 {
            faked!(
                "d3dx9",
                "ID3DXMesh::OptimizeInplace: D3DXMESHOPT_ATTRSORT vertex reordering, Wine's FIXME (mesh.c): faces sorted only"
            );
        }
        let attrib = read_attrib(ctx, &m);
        let mut order: Vec<u32> = (0..nf).collect();
        // A stable sort by attribute (Wine's comparison falls back to the position).
        order.sort_by_key(|&f| attrib.get(f as usize).copied().unwrap_or(0));
        let mut remap = vec![0u32; nf as usize];
        for (new, &old) in order.iter().enumerate() {
            if let Some(x) = remap.get_mut(old as usize) {
                *x = new as u32;
            }
        }
        sorted_attrib = vec![0u32; nf as usize];
        for (old, &new) in remap.iter().enumerate() {
            if let Some(x) = sorted_attrib.get_mut(new as usize) {
                *x = attrib.get(old).copied().unwrap_or(0);
            }
        }
        face_remap = Some(remap);
    }
    let mut new_vb = 0u32;
    let mut out_remap: Option<Vec<u32>> = None;
    if let Some(remap) = &vertex_remap {
        let vsize = m.vsize;
        let desc = with_scratch(ctx, 24, |ctx, p| {
            d3d9::IDirect3DVertexBuffer9::GetDesc(ctx, m.vb, p);
            ctx.memory.read::<[u32; 6]>(p)
        })
        .unwrap_or_default();
        let (usage, pool) = (desc[2], desc[3]);
        new_vb = match out_obj(ctx, |ctx, o| {
            D::CreateVertexBuffer(
                ctx,
                m.device,
                m.numvertices.wrapping_mul(vsize),
                usage,
                m.fvf,
                pool,
                o,
                0,
            )
        }) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let orig = match lock_buf(ctx, m.vb, true, D3DLOCK_READONLY) {
            Ok(p) => read_vec(ctx, p, m.numvertices.wrapping_mul(vsize)),
            Err(hr) => {
                d3d9::release(ctx, new_vb);
                return hr;
            }
        };
        unlock_buf(ctx, m.vb, true);
        let mut out = vec![0u8; m.numvertices.wrapping_mul(vsize) as usize];
        for i in 0..new_nv as usize {
            let src = remap.get(i).copied().unwrap_or(0) as usize;
            let s = src.wrapping_mul(vsize as usize);
            let d = i.wrapping_mul(vsize as usize);
            if let (Some(sv), Some(dv)) = (
                orig.get(s..s.wrapping_add(vsize as usize)),
                out.get_mut(d..d.wrapping_add(vsize as usize)),
            ) {
                copy_into(dv, sv);
            }
        }
        match lock_buf(ctx, new_vb, true, 0) {
            Ok(p) => write_vec(ctx, p, &out),
            Err(hr) => {
                d3d9::release(ctx, new_vb);
                return hr;
            }
        }
        unlock_buf(ctx, new_vb, true);
        out_remap = Some(remap.clone());
    } else if vertex_remap_out != 0 {
        out_remap = Some((0..m.numvertices).collect());
    }
    // The vertex remap's buffer before anything of the mesh changes: without heap for it the
    // call fails with the mesh as it was (Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_OptimizeInplace
    // creates it before it rewrites the buffers).
    let remap_buf = match out_remap.as_ref().filter(|_| vertex_remap_out != 0) {
        Some(r) => match new_buffer(ctx, &to_bytes(r)) {
            Ok(b) => Some(b),
            Err(hr) => {
                if new_vb != 0 {
                    d3d9::release(ctx, new_vb);
                }
                return hr;
            }
        },
        None => None,
    };
    if let Some(remap) = &face_remap {
        // Wine: d3dx9_mesh_OptimizeInplace takes the attribute lock and drops the table for
        // the sort; here only once nothing can fail (the remap buffer exists), so a failed
        // call leaves the mesh unlocked with its table (review of issue 984).
        update(this, |m| {
            m.attrib_lock = m.attrib_lock.wrapping_add(1);
            m.table.clear();
        });
        write_vec(ctx, m.attrib, &to_bytes(&sorted_attrib));
        let mut new_idx = vec![0u32; idx.len()];
        for (old, &new) in remap.iter().enumerate() {
            for k in 0..3usize {
                let s = old.wrapping_mul(3).wrapping_add(k);
                let d = (new as usize).wrapping_mul(3).wrapping_add(k);
                if let (Some(&v), Some(x)) = (idx.get(s), new_idx.get_mut(d)) {
                    *x = v;
                }
            }
        }
        let _ = write_indices(ctx, &m, &new_idx);
        // fill_attribute_table
        let mut table: Vec<[u32; 5]> = Vec::new();
        let mut start = 0usize;
        while start < sorted_attrib.len() {
            let id = sorted_attrib.get(start).copied().unwrap_or(0);
            let mut end = start;
            let (mut lo, mut hi) = (u32::MAX, 0u32);
            while end < sorted_attrib.len() && sorted_attrib.get(end).copied() == Some(id) {
                for k in 0..3usize {
                    let v = new_idx
                        .get(end.wrapping_mul(3).wrapping_add(k))
                        .copied()
                        .unwrap_or(0);
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                end = end.wrapping_add(1);
            }
            table.push([
                id,
                start as u32,
                end.wrapping_sub(start) as u32,
                lo,
                hi.wrapping_sub(lo).wrapping_add(1),
            ]);
            start = end;
        }
        update(this, |m| {
            m.table = table;
            m.attrib_lock = m.attrib_lock.wrapping_sub(1);
        });
    } else {
        let _ = write_indices(ctx, &m, &idx);
    }
    let n3 = nf.wrapping_mul(3);
    if adjacency_out != 0 {
        let adj_in = words(&read_vec(ctx, adjacency_in, n3.wrapping_mul(4)));
        let adj_out = match &face_remap {
            Some(remap) => {
                let r = |i: u32| {
                    if i == u32::MAX {
                        i
                    } else {
                        remap.get(i as usize).copied().unwrap_or(u32::MAX)
                    }
                };
                let mut out = vec![0u32; n3 as usize];
                for (old, &new) in remap.iter().enumerate() {
                    for k in 0..3usize {
                        let s = old.wrapping_mul(3).wrapping_add(k);
                        let d = (new as usize).wrapping_mul(3).wrapping_add(k);
                        if let Some(x) = out.get_mut(d) {
                            *x = r(adj_in.get(s).copied().unwrap_or(u32::MAX));
                        }
                    }
                }
                out
            }
            None => adj_in,
        };
        write_vec(ctx, adjacency_out, &to_bytes(&adj_out));
    }
    if face_remap_out != 0 {
        let mut out: Vec<u32> = (0..nf).collect();
        if let Some(remap) = &face_remap {
            for (i, &new) in remap.iter().enumerate() {
                if let Some(x) = out.get_mut(new as usize) {
                    *x = i as u32;
                }
            }
        }
        write_vec(ctx, face_remap_out, &to_bytes(&out));
    }
    if let Some(buf) = remap_buf {
        ctx.memory.write::<u32>(vertex_remap_out, buf);
    }
    if new_vb != 0 {
        d3d9::release(ctx, m.vb);
        update(this, |m| {
            m.vb = new_vb;
            m.numvertices = new_nv;
        });
    }
    S_OK
}

/// D3DXComputeTangentFrameEx's normals path, as D3DXComputeNormals calls it: in place, weighted
/// by angle, into the mesh's NORMAL 0 element.
// Wine: dlls/d3dx9_36/mesh.c D3DXComputeTangentFrameEx
fn compute_normals(ctx: &mut Context, this: u32, adjacency: u32) -> u32 {
    let m = match sized_mesh(this) {
        Ok(m) => m,
        Err(hr) => return hr,
    };
    let live = |d: &Elem| stream(d) != 0xff;
    let decl: Vec<Elem> = m.decl.iter().copied().take_while(live).collect();
    // Wine's loop over the declaration keeps the last match of each (issue 558).
    let pos = decl
        .iter()
        .rfind(|e| e[6] == USAGE_POSITION && e[7] == 0)
        .copied();
    let nrm = decl
        .iter()
        .rfind(|e| e[6] == USAGE_NORMAL && e[7] == 0)
        .copied();
    let (Some(pos), Some(nrm)) = (pos, nrm) else {
        return D3DERR_INVALIDCALL;
    };
    let normal_floats = match nrm[4] {
        FLOAT3 => 3usize,
        FLOAT4 => 4,
        _ => return D3DERR_INVALIDCALL,
    };
    let (nf, nv, vsize) = (m.numfaces, m.numvertices, m.vsize);
    let idx = match read_indices(ctx, &m) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let reps: Vec<u32> = if adjacency != 0 {
        let adj = words(&read_vec(ctx, adjacency, nf.wrapping_mul(12)));
        match adjacency_to_point_reps(&adj, &idx, nf, nv) {
            Ok(r) => r,
            Err(hr) => return hr,
        }
    } else {
        (0..nv).collect()
    };
    let p = match lock_buf(ctx, m.vb, true, 0) {
        Ok(p) => p,
        Err(hr) => return hr,
    };
    let mut vb = read_vec(ctx, p, nv.wrapping_mul(vsize));
    let noff = offset(&nrm) as usize;
    let nat = |i: u32| (i as usize).wrapping_mul(vsize as usize).wrapping_add(noff);
    for i in 0..nv {
        let default = [0.0f32, 0.0, 0.0, 1.0];
        put_f32s(
            &mut vb,
            nat(i),
            default.get(..normal_floats).unwrap_or_default(),
        );
    }
    // Wine: dlls/d3dx9_36/mesh.c read_vec3: FLOAT1/2 positions are padded with zeros,
    // FLOAT3/4 read as three floats, and any other type is the zero vector (its ERR "Cannot
    // read vec3"), not three floats of whatever the element holds (issue 558).
    // provenance: wine-informed dlls/d3dx9_36/mesh.c read_vec3, D3DXComputeTangentFrameEx
    let pf = match pos[4] {
        FLOAT1 => 1usize,
        FLOAT2 => 2,
        FLOAT3 | FLOAT4 => 3,
        _ => 0,
    };
    let read_pos = |vb: &[u8], i: u32| {
        let mut v = vec3_at(vb, vsize, i, offset(&pos));
        for x in v.iter_mut().skip(pf) {
            *x = 0.0;
        }
        v
    };
    let angle = |a: [f32; 3], b: [f32; 3]| {
        let d = length(a) * length(b);
        if d == 0.0 {
            0.0
        } else {
            (dot(a, b) / d).acos()
        }
    };
    for f in 0..nf {
        let fi: [u32; 3] = std::array::from_fn(|k| {
            idx.get((f as usize).wrapping_mul(3).wrapping_add(k))
                .copied()
                .unwrap_or(0)
        });
        let [v0, v1, v2] = fi.map(|i| read_pos(&vb, i));
        let a = sub(v0, v1);
        let b = sub(v0, v2);
        let c = cross(a, b);
        let weights = [
            angle(a, b),
            angle(sub(v1, v0), sub(v1, v2)),
            angle(sub(v2, v0), sub(v2, v1)),
        ];
        let face_normal = vnormalize(c);
        for (j, &w) in weights.iter().enumerate() {
            let rep = reps
                .get(fi.get(j).copied().unwrap_or(0) as usize)
                .copied()
                .unwrap_or(0);
            let cur = vec3_at(&vb, vsize, rep, noff as u32);
            let n = [
                cur[0] + face_normal[0] * w,
                cur[1] + face_normal[1] * w,
                cur[2] + face_normal[2] * w,
            ];
            put_f32s(&mut vb, nat(rep), &n);
        }
    }
    for i in 0..nv {
        let rep = reps.get(i as usize).copied().unwrap_or(i);
        let rn = vec3_at(&vb, vsize, rep, noff as u32);
        if i == rep {
            put_f32s(&mut vb, nat(rep), &vnormalize(rn));
        } else {
            put_f32s(&mut vb, nat(i), &rn);
        }
    }
    write_vec(ctx, p, &vb);
    unlock_buf(ctx, m.vb, true);
    S_OK
}

/// HRESULT (ID3DXBaseMesh *mesh; const DWORD *adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXComputeNormals: a mesh not Wine's is D3DERR_INVALIDCALL;
// then D3DXComputeTangentFrameEx(NORMAL 0, GENERATE_IN_PLACE | CALCULATE_NORMALS), which fails
// a NULL mesh with D3DERR_INVALIDCALL.
#[win32_derive::dllexport]
pub fn D3DXComputeNormals(ctx: &mut Context, mesh: u32, adjacency: u32) -> u32 {
    note("D3DXComputeNormals");
    if mesh == 0 || !is_mesh(mesh) {
        return D3DERR_INVALIDCALL;
    }
    compute_normals(ctx, mesh, adjacency)
}

// --- Shapes ------------------------------------------------------------------------------------

/// A D3DXMESH_MANAGED XYZ|NORMAL mesh of `faces` and `verts`, filled by `fill` (vertices as
/// position + normal, faces as WORD triples).
fn shape(
    ctx: &mut Context,
    device: u32,
    faces: u32,
    verts: u32,
    fill: impl FnOnce(&mut Vec<f32>, &mut Vec<u16>),
) -> Result<u32, u32> {
    let decl = declarator_from_fvf(D3DFVF_XYZ | D3DFVF_NORMAL)?;
    let m = create_mesh(ctx, faces, verts, D3DXMESH_MANAGED, &decl, device)?;
    let Some(mm) = mesh(m) else {
        return Err(D3DERR_INVALIDCALL);
    };
    let mut v = vec![0f32; (verts as usize).wrapping_mul(6)];
    let mut f = vec![0u16; (faces as usize).wrapping_mul(3)];
    fill(&mut v, &mut f);
    let vb: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    let ib: Vec<u8> = f.iter().flat_map(|x| x.to_le_bytes()).collect();
    for (buf, vertex, data) in [(mm.vb, true, vb), (mm.ib, false, ib)] {
        match lock_buf(ctx, buf, vertex, 0) {
            Ok(p) => write_vec(ctx, p, &data),
            Err(hr) => {
                ID3DXMesh::Release(ctx, m);
                return Err(hr);
            }
        }
        unlock_buf(ctx, buf, vertex);
    }
    Ok(m)
}

fn set_vertex(v: &mut [f32], i: u32, p: [f32; 3], n: [f32; 3]) {
    let at = (i as usize).wrapping_mul(6);
    for (k, x) in p.iter().chain(n.iter()).enumerate() {
        if let Some(d) = v.get_mut(at.wrapping_add(k)) {
            *d = *x;
        }
    }
}

fn set_face(f: &mut [u16], i: u32, a: u32, b: u32, c: u32) {
    let at = (i as usize).wrapping_mul(3);
    for (k, x) in [a, b, c].into_iter().enumerate() {
        if let Some(d) = f.get_mut(at.wrapping_add(k)) {
            *d = x as u16;
        }
    }
}

/// The mesh into `*mesh` and its adjacency (the given one, or GenerateAdjacency(0)) into
/// `*adjacency`, as Wine's shape functions finish.
fn finish_shape(
    ctx: &mut Context,
    r: Result<u32, u32>,
    mesh_out: u32,
    adjacency: u32,
    table: Option<&dyn Fn() -> Vec<u32>>,
) -> u32 {
    let m = match r {
        Ok(m) => m,
        Err(hr) => return hr,
    };
    if adjacency != 0 {
        // Built only now, for a mesh that was created and an adjacency the caller asked for (Wine
        // builds it inside `if (adjacency)` after a successful create): a guest's sides count
        // that fails the create costs nothing.
        let adj = match table {
            Some(t) => t(),
            None => {
                let Some(mm) = mesh(m) else {
                    return D3DERR_INVALIDCALL;
                };
                let idx = read_indices(ctx, &mm).unwrap_or_default();
                let vb = match lock_buf(ctx, mm.vb, true, D3DLOCK_READONLY) {
                    Ok(p) => read_vec(ctx, p, mm.numvertices.wrapping_mul(mm.vsize)),
                    Err(hr) => {
                        ID3DXMesh::Release(ctx, m);
                        return hr;
                    }
                };
                unlock_buf(ctx, mm.vb, true);
                generate_adjacency(&vb, mm.vsize, &idx, mm.numvertices, 0.0)
            }
        };
        let buf = match new_buffer(ctx, &to_bytes(&adj)) {
            Ok(b) => b,
            Err(hr) => {
                ID3DXMesh::Release(ctx, m);
                return hr;
            }
        };
        ctx.memory.write::<u32>(adjacency, buf);
    }
    ctx.memory.write::<u32>(mesh_out, m);
    S_OK
}

/// HRESULT (IDirect3DDevice9 *device; float length; UINT sides; ID3DXMesh **mesh;
/// ID3DXBuffer **adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreatePolygon
#[win32_derive::dllexport]
pub fn D3DXCreatePolygon(
    ctx: &mut Context,
    device: u32,
    length: f32,
    sides: u32,
    mesh: u32,
    adjacency: u32,
) -> u32 {
    note("D3DXCreatePolygon");
    if device == 0 || length < 0.0 || sides < 3 || mesh == 0 {
        return D3DERR_INVALIDCALL;
    }
    let r = shape(ctx, device, sides, sides.wrapping_add(1), |v, f| {
        let angle = D3DX_PI / sides as f32;
        let scale = 0.5 * length / angle.sin();
        let angle = angle * 2.0;
        set_vertex(v, 0, [0.0; 3], [0.0, 0.0, 1.0]);
        for i in 0..sides {
            let a = angle * i as f32;
            set_vertex(
                v,
                i.wrapping_add(1),
                [a.cos() * scale, a.sin() * scale, 0.0],
                [0.0, 0.0, 1.0],
            );
            let last = if i == sides.wrapping_sub(1) {
                1
            } else {
                i.wrapping_add(2)
            };
            set_face(f, i, 0, i.wrapping_add(1), last);
        }
    });
    let adj = || {
        let mut adj = Vec::new();
        for i in 0..sides {
            let prev = if i == 0 {
                sides.wrapping_sub(1)
            } else {
                i.wrapping_sub(1)
            };
            let next = if i == sides.wrapping_sub(1) {
                0
            } else {
                i.wrapping_add(1)
            };
            adj.extend([prev, u32::MAX, next]);
        }
        adj
    };
    finish_shape(ctx, r, mesh, adjacency, Some(&adj))
}

/// HRESULT (IDirect3DDevice9 *device; float width; float height; float depth;
/// ID3DXMesh **mesh; ID3DXBuffer **adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateBox
#[win32_derive::dllexport]
pub fn D3DXCreateBox(
    ctx: &mut Context,
    device: u32,
    width: f32,
    height: f32,
    depth: f32,
    mesh: u32,
    adjacency: u32,
) -> u32 {
    note("D3DXCreateBox");
    const UNIT: [[f32; 3]; 24] = [
        [-0.5, -0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [-0.5, 0.5, 0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, 0.5, 0.5],
        [0.5, 0.5, 0.5],
        [0.5, 0.5, -0.5],
        [0.5, 0.5, -0.5],
        [0.5, 0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, -0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, -0.5, 0.5],
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
        [-0.5, -0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [0.5, 0.5, -0.5],
        [0.5, -0.5, -0.5],
    ];
    const NORMALS: [[f32; 3]; 6] = [
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    const ADJACENCY: [u32; 36] = [
        6, 9, 1, 2, 10, 0, 1, 9, 3, 4, 10, 2, 3, 8, 5, 7, 11, 4, 0, 11, 7, 5, 8, 6, 7, 4, 9, 2, 0,
        8, 1, 3, 11, 5, 6, 10,
    ];
    if device == 0 || width < 0.0 || height < 0.0 || depth < 0.0 || mesh == 0 {
        return D3DERR_INVALIDCALL;
    }
    let r = shape(ctx, device, 12, 24, |v, f| {
        for (i, u) in UNIT.iter().enumerate() {
            let n = NORMALS.get(i >> 2).copied().unwrap_or_default();
            set_vertex(v, i as u32, [width * u[0], height * u[1], depth * u[2]], n);
        }
        let mut face = 0u32;
        for i in 0..12u32 {
            let a = face;
            let b = face.wrapping_add(1);
            face = face.wrapping_add(2);
            let c = if i & 1 != 0 {
                face.wrapping_sub(4)
            } else {
                face
            };
            set_face(f, i, a, b, c);
        }
    });
    finish_shape(ctx, r, mesh, adjacency, Some(&|| ADJACENCY.to_vec()))
}

/// Wine's compute_sincos_table.
fn sincos(start: f32, step: f32, n: u32) -> (Vec<f32>, Vec<f32>) {
    let mut angle = start;
    let mut s = Vec::new();
    let mut c = Vec::new();
    for _ in 0..n {
        s.push(angle.sin());
        c.push(angle.cos());
        angle += step;
    }
    (s, c)
}

/// Wine's vertex_index: stack * slices + slice + 1.
fn vi(slices: u32, slice: u32, stack: u32) -> u32 {
    stack
        .wrapping_mul(slices)
        .wrapping_add(slice)
        .wrapping_add(1)
}

/// HRESULT (IDirect3DDevice9 *device; float radius; UINT slices; UINT stacks;
/// ID3DXMesh **mesh; ID3DXBuffer **adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateSphere
#[win32_derive::dllexport]
pub fn D3DXCreateSphere(
    ctx: &mut Context,
    device: u32,
    radius: f32,
    slices: u32,
    stacks: u32,
    mesh: u32,
    adjacency: u32,
) -> u32 {
    note("D3DXCreateSphere");
    if device == 0 || radius < 0.0 || slices < 2 || stacks < 2 || mesh == 0 {
        return D3DERR_INVALIDCALL;
    }
    let nv = slices.wrapping_mul(stacks.wrapping_sub(1)).wrapping_add(2);
    let nf = slices
        .wrapping_mul(2)
        .wrapping_add(stacks.wrapping_sub(2).wrapping_mul(slices.wrapping_mul(2)));
    let r = shape(ctx, device, nf, nv, |v, f| {
        let (psin, pcos) = sincos(D3DX_PI / 2.0, -2.0 * D3DX_PI / slices as f32, slices);
        let theta_step = D3DX_PI / stacks as f32;
        let mut theta = theta_step;
        let mut vertex = 0u32;
        let mut face = 0u32;
        let mut push = |f: &mut [u16], a: u32, b: u32, c: u32| {
            set_face(f, face, a, b, c);
            face = face.wrapping_add(1);
        };
        set_vertex(v, vertex, [0.0, 0.0, radius], [0.0, 0.0, 1.0]);
        vertex = vertex.wrapping_add(1);
        let mut stack = 0u32;
        let mut slice;
        while stack < stacks.wrapping_sub(1) {
            let (st, ct) = (theta.sin(), theta.cos());
            slice = 0;
            while slice < slices {
                let pc = pcos.get(slice as usize).copied().unwrap_or(0.0);
                let ps = psin.get(slice as usize).copied().unwrap_or(0.0);
                set_vertex(
                    v,
                    vertex,
                    [radius * st * pc, radius * st * ps, radius * ct],
                    [st * pc, st * ps, ct],
                );
                vertex = vertex.wrapping_add(1);
                if slice > 0 {
                    if stack == 0 {
                        push(f, 0, slice.wrapping_add(1), slice);
                    } else {
                        let s1 = slice.wrapping_sub(1);
                        let k1 = stack.wrapping_sub(1);
                        push(
                            f,
                            vi(slices, s1, k1),
                            vi(slices, slice, k1),
                            vi(slices, s1, stack),
                        );
                        push(
                            f,
                            vi(slices, slice, k1),
                            vi(slices, slice, stack),
                            vi(slices, s1, stack),
                        );
                    }
                }
                slice = slice.wrapping_add(1);
            }
            theta += theta_step;
            if stack == 0 {
                push(f, 0, 1, slice);
            } else {
                let s1 = slice.wrapping_sub(1);
                let k1 = stack.wrapping_sub(1);
                push(
                    f,
                    vi(slices, s1, k1),
                    vi(slices, 0, k1),
                    vi(slices, s1, stack),
                );
                push(
                    f,
                    vi(slices, 0, k1),
                    vi(slices, 0, stack),
                    vi(slices, s1, stack),
                );
            }
            stack = stack.wrapping_add(1);
        }
        set_vertex(v, vertex, [0.0, 0.0, -radius], [0.0, 0.0, -1.0]);
        let k1 = stack.wrapping_sub(1);
        slice = 1;
        while slice < slices {
            push(
                f,
                vi(slices, slice.wrapping_sub(1), k1),
                vi(slices, slice, k1),
                vertex,
            );
            slice = slice.wrapping_add(1);
        }
        push(
            f,
            vi(slices, slice.wrapping_sub(1), k1),
            vi(slices, 0, k1),
            vertex,
        );
    });
    finish_shape(ctx, r, mesh, adjacency, None)
}

/// HRESULT (IDirect3DDevice9 *device; float radius1; float radius2; float length;
/// UINT slices; UINT stacks; ID3DXMesh **mesh; ID3DXBuffer **adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateCylinder
#[win32_derive::dllexport]
pub fn D3DXCreateCylinder(
    ctx: &mut Context,
    device: u32,
    radius1: f32,
    radius2: f32,
    length: f32,
    slices: u32,
    stacks: u32,
    mesh: u32,
    adjacency: u32,
) -> u32 {
    note("D3DXCreateCylinder");
    if device == 0
        || radius1 < 0.0
        || radius2 < 0.0
        || length < 0.0
        || slices < 2
        || stacks < 1
        || mesh == 0
    {
        return D3DERR_INVALIDCALL;
    }
    let nv = slices.wrapping_mul(stacks.wrapping_add(3)).wrapping_add(2);
    let nf = slices
        .wrapping_mul(2)
        .wrapping_add(stacks.wrapping_mul(slices.wrapping_mul(2)));
    let r = shape(ctx, device, nf, nv, |v, f| {
        let (tsin, tcos) = sincos(D3DX_PI / 2.0, -2.0 * D3DX_PI / slices as f32, slices);
        let tc = |s: u32| tcos.get(s as usize).copied().unwrap_or(0.0);
        let ts = |s: u32| tsin.get(s as usize).copied().unwrap_or(0.0);
        let mut vertex = 0u32;
        let mut face = 0u32;
        let mut push = |f: &mut [u16], a: u32, b: u32, c: u32| {
            set_face(f, face, a, b, c);
            face = face.wrapping_add(1);
        };
        let delta_radius = radius1 - radius2;
        let mut radius = radius1;
        let radius_step = delta_radius / stacks as f32;
        let mut z = -length / 2.0;
        let z_step = length / stacks as f32;
        let mut z_normal = delta_radius / length;
        if z_normal.is_nan() {
            z_normal = 0.0;
        }
        set_vertex(v, vertex, [0.0, 0.0, z], [0.0, 0.0, -1.0]);
        vertex = vertex.wrapping_add(1);
        let mut slice = 0u32;
        while slice < slices {
            set_vertex(
                v,
                vertex,
                [radius * tc(slice), radius * ts(slice), z],
                [0.0, 0.0, -1.0],
            );
            if slice > 0 {
                push(f, 0, slice, slice.wrapping_add(1));
            }
            slice = slice.wrapping_add(1);
            vertex = vertex.wrapping_add(1);
        }
        push(f, 0, slice, 1);
        let mut stack = 1u32;
        while stack <= stacks.wrapping_add(1) {
            slice = 0;
            while slice < slices {
                let n = vnormalize([tc(slice), ts(slice), z_normal]);
                set_vertex(v, vertex, [radius * tc(slice), radius * ts(slice), z], n);
                if stack > 1 && slice > 0 {
                    let s1 = slice.wrapping_sub(1);
                    let k1 = stack.wrapping_sub(1);
                    push(
                        f,
                        vi(slices, s1, k1),
                        vi(slices, s1, stack),
                        vi(slices, slice, k1),
                    );
                    push(
                        f,
                        vi(slices, slice, k1),
                        vi(slices, s1, stack),
                        vi(slices, slice, stack),
                    );
                }
                slice = slice.wrapping_add(1);
                vertex = vertex.wrapping_add(1);
            }
            if stack > 1 {
                let s1 = slice.wrapping_sub(1);
                let k1 = stack.wrapping_sub(1);
                push(
                    f,
                    vi(slices, s1, k1),
                    vi(slices, s1, stack),
                    vi(slices, 0, k1),
                );
                push(
                    f,
                    vi(slices, 0, k1),
                    vi(slices, s1, stack),
                    vi(slices, 0, stack),
                );
            }
            if stack < stacks.wrapping_add(1) {
                z += z_step;
                radius -= radius_step;
            }
            stack = stack.wrapping_add(1);
        }
        slice = 0;
        while slice < slices {
            set_vertex(
                v,
                vertex,
                [radius * tc(slice), radius * ts(slice), z],
                [0.0, 0.0, 1.0],
            );
            if slice > 0 {
                push(
                    f,
                    vi(slices, slice.wrapping_sub(1), stack),
                    nv.wrapping_sub(1),
                    vi(slices, slice, stack),
                );
            }
            slice = slice.wrapping_add(1);
            vertex = vertex.wrapping_add(1);
        }
        set_vertex(v, vertex, [0.0, 0.0, z], [0.0, 0.0, 1.0]);
        push(
            f,
            vi(slices, slice.wrapping_sub(1), stack),
            nv.wrapping_sub(1),
            vi(slices, 0, stack),
        );
    });
    finish_shape(ctx, r, mesh, adjacency, None)
}

/// HRESULT (IDirect3DDevice9 *device; float innerradius; float outerradius; UINT sides;
/// UINT rings; ID3DXMesh **mesh; ID3DXBuffer **adjacency)
// Wine: dlls/d3dx9_36/mesh.c D3DXCreateTorus
#[win32_derive::dllexport]
pub fn D3DXCreateTorus(
    ctx: &mut Context,
    device: u32,
    innerradius: f32,
    outerradius: f32,
    sides: u32,
    rings: u32,
    mesh: u32,
    adjacency: u32,
) -> u32 {
    note("D3DXCreateTorus");
    let nv = sides.wrapping_mul(rings);
    let nf = nv.wrapping_mul(2);
    if device == 0 || innerradius < 0.0 || outerradius < 0.0 || sides < 3 || rings < 3 || mesh == 0
    {
        return D3DERR_INVALIDCALL;
    }
    let r = shape(ctx, device, nf, nv, |v, f| {
        let phi_step = D3DX_PI / sides as f32 * 2.0;
        let theta_step = D3DX_PI / rings as f32 * -2.0;
        let mut theta = 0.0f32;
        for i in 0..rings {
            let mut phi = 0.0f32;
            let (st, ct) = (theta.sin(), theta.cos());
            for j in 0..sides {
                let (sp, cp) = (phi.sin(), phi.cos());
                set_vertex(
                    v,
                    i.wrapping_mul(sides).wrapping_add(j),
                    [
                        (innerradius * cp + outerradius) * ct,
                        (innerradius * cp + outerradius) * st,
                        innerradius * sp,
                    ],
                    [cp * ct, cp * st, sp],
                );
                phi += phi_step;
            }
            theta += theta_step;
        }
        let s2 = sides.wrapping_mul(2);
        let mut i = 0u32;
        while i < nf.wrapping_sub(s2) {
            let h = i >> 1;
            let a = if i & 1 != 0 { h.wrapping_add(sides) } else { h };
            let b = if rem(h.wrapping_add(1), sides) != 0 {
                h.wrapping_add(1)
            } else {
                h.wrapping_add(1).wrapping_sub(sides)
            };
            let c = if rem(i.wrapping_add(1), s2) != 0 {
                (i.wrapping_add(1) >> 1).wrapping_add(sides)
            } else {
                i.wrapping_add(1) >> 1
            };
            set_face(f, i, a, b, c);
            i = i.wrapping_add(1);
        }
        let mut j = 0u32;
        while i < nf {
            let h = i >> 1;
            let a = if i & 1 != 0 { j >> 1 } else { h };
            let b = if rem(h.wrapping_add(1), sides) != 0 {
                h.wrapping_add(1)
            } else {
                h.wrapping_add(1).wrapping_sub(sides)
            };
            let c = if i == nf.wrapping_sub(1) {
                0
            } else {
                j.wrapping_add(1) >> 1
            };
            set_face(f, i, a, b, c);
            i = i.wrapping_add(1);
            j = j.wrapping_add(1);
        }
    });
    finish_shape(ctx, r, mesh, adjacency, None)
}

pub mod ID3DXMesh {
    use super::*;

    com_methods!(
        "ID3DXMesh",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "DrawSubset",
            "GetNumFaces",
            "GetNumVertices",
            "GetFVF",
            "GetDeclaration",
            "GetNumBytesPerVertex",
            "GetOptions",
            "GetDevice",
            "CloneMeshFVF",
            "CloneMesh",
            "GetVertexBuffer",
            "GetIndexBuffer",
            "LockVertexBuffer",
            "UnlockVertexBuffer",
            "LockIndexBuffer",
            "UnlockIndexBuffer",
            "GetAttributeTable",
            "ConvertPointRepsToAdjacency",
            "ConvertAdjacencyToPointReps",
            "GenerateAdjacency",
            "UpdateSemantics",
            "LockAttributeBuffer",
            "UnlockAttributeBuffer",
            "Optimize",
            "OptimizeInplace",
            "SetAttributeTable",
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

    /// HRESULT (REFIID riid; void **out)
    // Wine: d3dx9_mesh_QueryInterface: IUnknown, ID3DXBaseMesh, ID3DXMesh.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXMesh::QueryInterface");
        query(
            ctx,
            this,
            riid,
            out,
            &[IID_ID3DXBASEMESH, IID_ID3DXMESH],
            AddRef,
            // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_QueryInterface leaves *out on a miss.
            // provenance: wine-informed dlls/d3dx9_36/mesh.c d3dx9_mesh_QueryInterface
            false,
        )
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::AddRef");
        let mut n = 0;
        update(this, |m| {
            m.refs = m.refs.wrapping_add(1);
            n = m.refs;
        });
        n
    }

    /// ULONG ()
    // Wine: d3dx9_mesh_Release: the buffers, declaration and device released with the last
    // reference.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::Release");
        let mut st = meshes();
        let Some(m) = st.0.get_mut(&this) else {
            return 0;
        };
        m.refs = m.refs.saturating_sub(1);
        let refs = m.refs;
        if refs == 0
            && let Some(m) = st.0.remove(&this)
        {
            drop(st);
            d3d9::release(ctx, m.ib);
            d3d9::release(ctx, m.vb);
            if m.vdecl != 0 {
                d3d9::release(ctx, m.vdecl);
            }
            d3d9::release(ctx, m.device);
            kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, m.attrib);
        }
        refs
    }

    /// HRESULT (DWORD attrib_id)
    // Wine: d3dx9_mesh_DrawSubset: E_FAIL without a vertex declaration; each run of faces with
    // the attribute drawn as a triangle list.
    #[win32_derive::dllexport]
    pub fn DrawSubset(ctx: &mut Context, this: u32, attrib_id: u32) -> u32 {
        note("ID3DXMesh::DrawSubset");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if m.vdecl == 0 {
            return E_FAIL;
        }
        let dev = m.device;
        for hr in [
            D::SetVertexDeclaration(ctx, dev, m.vdecl),
            D::SetStreamSource(ctx, dev, 0, m.vb, 0, m.vsize),
            D::SetIndices(ctx, dev, m.ib),
        ] {
            if hr != S_OK {
                return hr;
            }
        }
        let attrib = read_attrib(ctx, &m);
        let nf = attrib.len();
        let mut end = 0usize;
        while end < nf {
            let Some(start) = (end..nf).find(|&i| attrib.get(i).copied() == Some(attrib_id)) else {
                break;
            };
            end = (start.wrapping_add(1)..nf)
                .find(|&i| attrib.get(i).copied() != Some(attrib_id))
                .unwrap_or(nf);
            let hr = D::DrawIndexedPrimitive(
                ctx,
                dev,
                D3DPT_TRIANGLELIST,
                0,
                0,
                m.numvertices,
                (start as u32).wrapping_mul(3),
                end.wrapping_sub(start) as u32,
            );
            if hr != S_OK {
                return hr;
            }
        }
        S_OK
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetNumFaces
    #[win32_derive::dllexport]
    pub fn GetNumFaces(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::GetNumFaces");
        mesh(this).map_or(0, |m| m.numfaces)
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetNumVertices
    #[win32_derive::dllexport]
    pub fn GetNumVertices(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::GetNumVertices");
        mesh(this).map_or(0, |m| m.numvertices)
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetFVF
    #[win32_derive::dllexport]
    pub fn GetFVF(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::GetFVF");
        mesh(this).map_or(0, |m| m.fvf)
    }

    /// HRESULT (D3DVERTEXELEMENT9 declaration[MAX_FVF_DECL_SIZE])
    // Wine: d3dx9_mesh_GetDeclaration: the cached declaration, its end included.
    #[win32_derive::dllexport]
    pub fn GetDeclaration(ctx: &mut Context, this: u32, declaration: u32) -> u32 {
        note("ID3DXMesh::GetDeclaration");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if declaration == 0 {
            return D3DERR_INVALIDCALL;
        }
        write_decl(&mut ctx.memory, declaration, &m.decl);
        S_OK
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetNumBytesPerVertex
    #[win32_derive::dllexport]
    pub fn GetNumBytesPerVertex(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::GetNumBytesPerVertex");
        mesh(this).map_or(0, |m| m.vsize)
    }

    /// DWORD ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetOptions
    #[win32_derive::dllexport]
    pub fn GetOptions(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::GetOptions");
        mesh(this).map_or(0, |m| m.options)
    }

    /// HRESULT (IDirect3DDevice9 **device)
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXMesh::GetDevice");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(device, m.device);
        d3d9::addref(m.device);
        S_OK
    }

    /// HRESULT (DWORD options; DWORD fvf; IDirect3DDevice9 *device; ID3DXMesh **clone_mesh)
    // Wine: d3dx9_mesh_CloneMeshFVF
    #[win32_derive::dllexport]
    pub fn CloneMeshFVF(
        ctx: &mut Context,
        this: u32,
        options: u32,
        fvf: u32,
        device: u32,
        clone_mesh: u32,
    ) -> u32 {
        note("ID3DXMesh::CloneMeshFVF");
        let decl = match declarator_from_fvf(fvf) {
            Ok(d) => d,
            Err(hr) => return hr,
        };
        if clone_mesh == 0 {
            return D3DERR_INVALIDCALL;
        }
        let r = super::clone_mesh(ctx, this, options, &decl, device);
        out_mesh(ctx, r, clone_mesh, false)
    }

    /// HRESULT (DWORD options; const D3DVERTEXELEMENT9 *declaration;
    /// IDirect3DDevice9 *device; ID3DXMesh **clone_mesh)
    // Wine: d3dx9_mesh_CloneMesh
    #[win32_derive::dllexport]
    pub fn CloneMesh(
        ctx: &mut Context,
        this: u32,
        options: u32,
        declaration: u32,
        device: u32,
        clone_mesh: u32,
    ) -> u32 {
        note("ID3DXMesh::CloneMesh");
        if clone_mesh == 0 || declaration == 0 {
            return D3DERR_INVALIDCALL;
        }
        let decl = read_decl(&ctx.memory, declaration);
        let r = super::clone_mesh(ctx, this, options, &decl, device);
        out_mesh(ctx, r, clone_mesh, false)
    }

    /// HRESULT (IDirect3DVertexBuffer9 **vertex_buffer)
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetVertexBuffer
    #[win32_derive::dllexport]
    pub fn GetVertexBuffer(ctx: &mut Context, this: u32, vertex_buffer: u32) -> u32 {
        note("ID3DXMesh::GetVertexBuffer");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if vertex_buffer == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(vertex_buffer, m.vb);
        d3d9::addref(m.vb);
        S_OK
    }

    /// HRESULT (IDirect3DIndexBuffer9 **index_buffer)
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_GetIndexBuffer
    #[win32_derive::dllexport]
    pub fn GetIndexBuffer(ctx: &mut Context, this: u32, index_buffer: u32) -> u32 {
        note("ID3DXMesh::GetIndexBuffer");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if index_buffer == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(index_buffer, m.ib);
        d3d9::addref(m.ib);
        S_OK
    }

    /// HRESULT (DWORD flags; void **data)
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_LockVertexBuffer
    #[win32_derive::dllexport]
    pub fn LockVertexBuffer(ctx: &mut Context, this: u32, flags: u32, data: u32) -> u32 {
        note("ID3DXMesh::LockVertexBuffer");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        d3d9::IDirect3DVertexBuffer9::Lock(ctx, m.vb, 0, 0, data, flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_UnlockVertexBuffer
    #[win32_derive::dllexport]
    pub fn UnlockVertexBuffer(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::UnlockVertexBuffer");
        mesh(this).map_or(D3DERR_INVALIDCALL, |m| unlock_buf(ctx, m.vb, true))
    }

    /// HRESULT (DWORD flags; void **data)
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_LockIndexBuffer
    #[win32_derive::dllexport]
    pub fn LockIndexBuffer(ctx: &mut Context, this: u32, flags: u32, data: u32) -> u32 {
        note("ID3DXMesh::LockIndexBuffer");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        d3d9::IDirect3DIndexBuffer9::Lock(ctx, m.ib, 0, 0, data, flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_UnlockIndexBuffer
    #[win32_derive::dllexport]
    pub fn UnlockIndexBuffer(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::UnlockIndexBuffer");
        mesh(this).map_or(D3DERR_INVALIDCALL, |m| unlock_buf(ctx, m.ib, false))
    }

    /// HRESULT (D3DXATTRIBUTERANGE *attrib_table; DWORD *attrib_table_size)
    // Wine: d3dx9_mesh_GetAttributeTable (the whole table copied, as Wine's does)
    #[win32_derive::dllexport]
    pub fn GetAttributeTable(
        ctx: &mut Context,
        this: u32,
        attrib_table: u32,
        attrib_table_size: u32,
    ) -> u32 {
        note("ID3DXMesh::GetAttributeTable");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if attrib_table_size != 0 {
            ctx.memory
                .write::<u32>(attrib_table_size, m.table.len() as u32);
        }
        if attrib_table != 0 {
            for (i, r) in m.table.iter().enumerate() {
                ctx.memory
                    .write::<[u32; 5]>(attrib_table.wrapping_add((i as u32).wrapping_mul(20)), *r);
            }
        }
        S_OK
    }

    /// HRESULT (const DWORD *point_reps; DWORD *adjacency)
    // Wine: d3dx9_mesh_ConvertPointRepsToAdjacency
    #[win32_derive::dllexport]
    pub fn ConvertPointRepsToAdjacency(
        ctx: &mut Context,
        this: u32,
        point_reps: u32,
        adjacency: u32,
    ) -> u32 {
        note("ID3DXMesh::ConvertPointRepsToAdjacency");
        if adjacency == 0 {
            return D3DERR_INVALIDCALL;
        }
        let m = match sized_mesh(this) {
            Ok(m) => m,
            Err(hr) => return hr,
        };
        let reps: Vec<u32> = if point_reps == 0 {
            (0..m.numvertices).collect()
        } else {
            words(&read_vec(ctx, point_reps, m.numvertices.wrapping_mul(4)))
        };
        let idx = match read_indices(ctx, &m) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let adj = point_reps_to_adjacency(&idx, &reps, m.numfaces);
        write_vec(ctx, adjacency, &to_bytes(&adj));
        S_OK
    }

    /// HRESULT (const DWORD *adjacency; DWORD *point_reps)
    // Wine: d3dx9_mesh_ConvertAdjacencyToPointReps
    #[win32_derive::dllexport]
    pub fn ConvertAdjacencyToPointReps(
        ctx: &mut Context,
        this: u32,
        adjacency: u32,
        point_reps: u32,
    ) -> u32 {
        note("ID3DXMesh::ConvertAdjacencyToPointReps");
        if adjacency == 0 || point_reps == 0 {
            return D3DERR_INVALIDCALL;
        }
        let m = match sized_mesh(this) {
            Ok(m) => m,
            Err(hr) => return hr,
        };
        if m.numfaces == 0 {
            return D3DERR_INVALIDCALL;
        }
        let idx = match read_indices(ctx, &m) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let adj = words(&read_vec(ctx, adjacency, m.numfaces.wrapping_mul(12)));
        // Wine fills point_reps before it can fail on an out-of-range face.
        let ident: Vec<u32> = (0..m.numvertices).collect();
        write_vec(ctx, point_reps, &to_bytes(&ident));
        match adjacency_to_point_reps(&adj, &idx, m.numfaces, m.numvertices) {
            Ok(reps) => {
                write_vec(ctx, point_reps, &to_bytes(&reps));
                S_OK
            }
            Err(hr) => hr,
        }
    }

    /// HRESULT (FLOAT epsilon; DWORD *adjacency)
    // Wine: d3dx9_mesh_GenerateAdjacency
    #[win32_derive::dllexport]
    pub fn GenerateAdjacency(ctx: &mut Context, this: u32, epsilon: f32, adjacency: u32) -> u32 {
        note("ID3DXMesh::GenerateAdjacency");
        if adjacency == 0 {
            return D3DERR_INVALIDCALL;
        }
        let m = match sized_mesh(this) {
            Ok(m) => m,
            Err(hr) => return hr,
        };
        let vb = match lock_buf(ctx, m.vb, true, D3DLOCK_READONLY) {
            Ok(p) => read_vec(ctx, p, m.numvertices.wrapping_mul(m.vsize)),
            Err(hr) => return hr,
        };
        unlock_buf(ctx, m.vb, true);
        let idx = match read_indices(ctx, &m) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let adj = generate_adjacency(&vb, m.vsize, &idx, m.numvertices, epsilon);
        write_vec(ctx, adjacency, &to_bytes(&adj));
        S_OK
    }

    /// HRESULT (D3DVERTEXELEMENT9 declaration[MAX_FVF_DECL_SIZE])
    // Wine: d3dx9_mesh_UpdateSemantics: same vertex size and stream 0 only; a declaration the
    // device refuses is kept (D3D_OK) and DrawSubset then fails.
    #[win32_derive::dllexport]
    pub fn UpdateSemantics(ctx: &mut Context, this: u32, declaration: u32) -> u32 {
        note("ID3DXMesh::UpdateSemantics");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if declaration == 0 {
            return D3DERR_INVALIDCALL;
        }
        let decl = read_decl(&ctx.memory, declaration);
        if decl_vertex_size(&decl, stream(&at(&decl, 0))) != m.vsize {
            return D3DERR_INVALIDCALL;
        }
        let mut i = 0usize;
        while i < MAX_FVF_DECL_SIZE && stream(&at(&decl, i)) != 0xff {
            if stream(&at(&decl, i)) != 0 {
                return D3DERR_INVALIDCALL;
            }
            i = i.wrapping_add(1);
        }
        if i >= MAX_FVF_DECL_SIZE {
            return S_OK;
        }
        let decl: Vec<Elem> = (0..=i).map(|k| at(&decl, k)).collect();
        if m.vdecl != 0 {
            d3d9::release(ctx, m.vdecl);
        }
        let vdecl = out_obj(ctx, |ctx, o| {
            D::CreateVertexDeclaration(ctx, m.device, declaration, o)
        })
        .unwrap_or(0);
        update(this, |m| {
            m.decl = decl;
            m.vdecl = vdecl;
        });
        S_OK
    }

    /// HRESULT (DWORD flags; DWORD **data)
    // Wine: d3dx9_mesh_LockAttributeBuffer: a writable lock drops the attribute table.
    #[win32_derive::dllexport]
    pub fn LockAttributeBuffer(ctx: &mut Context, this: u32, flags: u32, data: u32) -> u32 {
        note("ID3DXMesh::LockAttributeBuffer");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        update(this, |m| {
            m.attrib_lock = m.attrib_lock.wrapping_add(1);
            if flags & D3DLOCK_READONLY == 0 {
                m.table.clear();
            }
        });
        if data != 0 {
            ctx.memory.write::<u32>(data, m.attrib);
        }
        S_OK
    }

    /// HRESULT ()
    // Wine: d3dx9_mesh_UnlockAttributeBuffer: D3DERR_INVALIDCALL when not locked.
    #[win32_derive::dllexport]
    pub fn UnlockAttributeBuffer(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXMesh::UnlockAttributeBuffer");
        let mut hr = D3DERR_INVALIDCALL;
        update(this, |m| {
            if m.attrib_lock > 0 {
                m.attrib_lock = m.attrib_lock.wrapping_sub(1);
                hr = S_OK;
            }
        });
        hr
    }

    /// HRESULT (DWORD flags; const DWORD *adjacency_in; DWORD *adjacency_out;
    /// DWORD *face_remap; ID3DXBuffer **vertex_remap; ID3DXMesh **opt_mesh)
    // Wine: d3dx9_mesh_Optimize: a clone, optimized in place.
    #[win32_derive::dllexport]
    pub fn Optimize(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        adjacency_in: u32,
        adjacency_out: u32,
        face_remap: u32,
        vertex_remap: u32,
        opt_mesh: u32,
    ) -> u32 {
        note("ID3DXMesh::Optimize");
        let Some(m) = mesh(this) else {
            return D3DERR_INVALIDCALL;
        };
        if opt_mesh == 0 {
            return D3DERR_INVALIDCALL;
        }
        let clone = match super::clone_mesh(ctx, this, m.options, &m.decl, m.device) {
            Ok(c) => c,
            Err(hr) => return hr,
        };
        let hr = optimize_inplace(
            ctx,
            clone,
            flags,
            adjacency_in,
            adjacency_out,
            face_remap,
            vertex_remap,
        );
        if hr == S_OK {
            ctx.memory.write::<u32>(opt_mesh, clone);
        } else {
            Release(ctx, clone);
        }
        hr
    }

    /// HRESULT (DWORD flags; const DWORD *adjacency_in; DWORD *adjacency_out;
    /// DWORD *face_remap; ID3DXBuffer **vertex_remap)
    // Wine: d3dx9_mesh_OptimizeInplace
    #[win32_derive::dllexport]
    pub fn OptimizeInplace(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        adjacency_in: u32,
        adjacency_out: u32,
        face_remap: u32,
        vertex_remap: u32,
    ) -> u32 {
        note("ID3DXMesh::OptimizeInplace");
        optimize_inplace(
            ctx,
            this,
            flags,
            adjacency_in,
            adjacency_out,
            face_remap,
            vertex_remap,
        )
    }

    /// HRESULT (const D3DXATTRIBUTERANGE *attrib_table; DWORD attrib_table_size)
    // Wine: d3dx9_mesh_SetAttributeTable: a table with a size of 0 is D3DERR_INVALIDCALL.
    #[win32_derive::dllexport]
    pub fn SetAttributeTable(
        ctx: &mut Context,
        this: u32,
        attrib_table: u32,
        attrib_table_size: u32,
    ) -> u32 {
        note("ID3DXMesh::SetAttributeTable");
        if mesh(this).is_none() {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3dx9_36/mesh.c d3dx9_mesh_SetAttributeTable (a malloc of the table's
        // size, E_OUTOFMEMORY when it fails; a table with no size is INVALIDCALL).
        // provenance: wine-informed dlls/d3dx9_36/mesh.c d3dx9_mesh_SetAttributeTable
        if attrib_table_size == 0 {
            if attrib_table != 0 {
                return D3DERR_INVALIDCALL;
            }
            update(this, |m| m.table = Vec::new());
            return S_OK;
        }
        // Past what a 32-bit malloc gives (or a size that wraps in Wine's 32-bit size_t, which
        // Wine would allocate short and overrun): E_OUTOFMEMORY, as Wine's failed malloc.
        let Some(size) = attrib_table_size
            .checked_mul(20)
            .filter(|&n| u64::from(n) <= super::pixel::MAX_ALLOC)
        else {
            return E_OUTOFMEMORY;
        };
        let Some(raw) = crate::guest::bytes(&ctx.memory, attrib_table, size as usize) else {
            // Wine's CopyMemory would fault on a table that isn't the program's memory.
            crate::guest::bad_pointer("ID3DXMesh::SetAttributeTable", attrib_table);
            return D3DERR_INVALIDCALL;
        };
        let table: Vec<[u32; 5]> = raw
            .chunks_exact(20)
            .map(|c| {
                let mut e = [0u32; 5];
                for (w, b) in e.iter_mut().zip(c.chunks_exact(4)) {
                    *w = u32::from_le_bytes(b.try_into().unwrap_or([0; 4]));
                }
                e
            })
            .collect();
        update(this, |m| m.table = table);
        S_OK
    }
}
