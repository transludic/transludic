//! mesh.rs against Wine's dlls/d3dx9_36/tests/mesh.c (wine-12.0-rc1): D3DXCreateMeshTest and
//! D3DXCreateMeshFVFTest (arguments, the mesh's description), test_fvf_decl_conversion (some of
//! its pairs), D3DXCreateBoxTest, D3DXCreatePolygonTest, D3DXCreateSphereTest,
//! D3DXCreateCylinderTest and D3DXCreateTorusTest with the test's own compute_* geometry and
//! compare_mesh, and checks of the attribute buffer and table, adjacency, Optimize, CloneMesh
//! and D3DXComputeNormals.

use super::image_tests::big_context;
use super::mesh::*;
use super::*;
use crate::d3d9;
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const ADJ: u32 = 0x3004;
const DECL: u32 = 0x3100;
const BIG: u32 = 0x40_0000;
const BIG2: u32 = 0x41_0000;
const D3DPOOL_MANAGED: u32 = 1;
const D3DFMT_VERTEXDATA: u32 = 100;
const D3DFMT_INDEX16: u32 = 101;
const ADMITTED: f32 = 0.0001;

fn setup() -> Context {
    let ctx = big_context();
    unsafe {
        ID3DXMesh::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexDeclaration9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DIndexBuffer9::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    ctx
}

/// The test's struct mesh: (position, normal) vertices and WORD faces.
#[derive(Default)]
struct Expected {
    vertices: Vec<([f32; 3], [f32; 3])>,
    faces: Vec<[u16; 3]>,
}

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() < ADMITTED)
}

/// Wine's compare_mesh (an XYZ|NORMAL, D3DPOOL_MANAGED, 16-bit mesh).
fn compare_mesh(c: &mut Context, name: &str, m: u32, e: &Expected) {
    let nv = ID3DXMesh::GetNumVertices(c, m);
    let nf = ID3DXMesh::GetNumFaces(c, m);
    assert_eq!(nv as usize, e.vertices.len(), "{name}");
    assert_eq!(nf as usize, e.faces.len(), "{name}");
    assert_eq!(ID3DXMesh::GetVertexBuffer(c, m, OUT), S_OK);
    let vb = c.memory.read::<u32>(OUT);
    assert_eq!(d3d9::IDirect3DVertexBuffer9::GetDesc(c, vb, DECL), S_OK);
    let [format, _, usage, pool, size, fvf] = c.memory.read::<[u32; 6]>(DECL);
    assert_eq!(
        (format, usage, pool, fvf),
        (
            D3DFMT_VERTEXDATA,
            0,
            D3DPOOL_MANAGED,
            D3DFVF_XYZ | D3DFVF_NORMAL
        ),
        "{name}"
    );
    assert_eq!(size, nv.wrapping_mul(24), "{name}");
    assert_eq!(
        d3d9::IDirect3DVertexBuffer9::Lock(c, vb, 0, 0, OUT, 0),
        S_OK
    );
    let p = c.memory.read::<u32>(OUT);
    for (i, (pos, nrm)) in e.vertices.iter().enumerate() {
        let at = p.wrapping_add((i as u32).wrapping_mul(24));
        let v: [f32; 6] = c.memory.read(at);
        assert!(
            close([v[0], v[1], v[2]], *pos),
            "{name} vertex {i} position {v:?} {pos:?}"
        );
        assert!(
            close([v[3], v[4], v[5]], *nrm),
            "{name} vertex {i} normal {v:?} {nrm:?}"
        );
    }
    d3d9::IDirect3DVertexBuffer9::Unlock(c, vb);
    d3d9::release(c, vb);
    assert_eq!(ID3DXMesh::GetIndexBuffer(c, m, OUT), S_OK);
    let ib = c.memory.read::<u32>(OUT);
    assert_eq!(d3d9::IDirect3DIndexBuffer9::GetDesc(c, ib, DECL), S_OK);
    let [format, _, usage, pool, size] = c.memory.read::<[u32; 5]>(DECL);
    assert_eq!(
        (format, usage, pool),
        (D3DFMT_INDEX16, 0, D3DPOOL_MANAGED),
        "{name}"
    );
    assert_eq!(size, nf.wrapping_mul(6), "{name}");
    assert_eq!(d3d9::IDirect3DIndexBuffer9::Lock(c, ib, 0, 0, OUT, 0), S_OK);
    let p = c.memory.read::<u32>(OUT);
    for (i, f) in e.faces.iter().enumerate() {
        let got: [u16; 3] = c.memory.read(p.wrapping_add((i as u32).wrapping_mul(6)));
        assert_eq!(got, *f, "{name} face {i}");
    }
    d3d9::IDirect3DIndexBuffer9::Unlock(c, ib);
    d3d9::release(c, ib);
}

const PI: f32 = std::f32::consts::PI;

fn sincos(start: f32, step: f32, n: u32) -> (Vec<f32>, Vec<f32>) {
    let mut a = start;
    let mut s = Vec::new();
    let mut c = Vec::new();
    for _ in 0..n {
        s.push(a.sin());
        c.push(a.cos());
        a += step;
    }
    (s, c)
}

fn get(v: &[f32], i: u32) -> f32 {
    v.get(i as usize).copied().unwrap_or(f32::NAN)
}

fn vi(slices: u32, slice: u32, stack: u32) -> u16 {
    stack
        .wrapping_mul(slices)
        .wrapping_add(slice)
        .wrapping_add(1) as u16
}

/// The test's compute_box.
fn compute_box(w: f32, h: f32, d: f32) -> Expected {
    const UNIT: [[f32; 3]; 24] = [
        [-1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, -1.0, 1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, -1.0, -1.0],
    ];
    const NORMALS: [[f32; 3]; 6] = [
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let (w, h, d) = (w / 2.0, h / 2.0, d / 2.0);
    let mut e = Expected::default();
    for (i, u) in UNIT.iter().enumerate() {
        e.vertices.push((
            [w * u[0], h * u[1], d * u[2]],
            NORMALS.get(i >> 2).copied().unwrap_or_default(),
        ));
    }
    let mut face = 0u16;
    for i in 0..12 {
        let a = face;
        let b = face.wrapping_add(1);
        face = face.wrapping_add(2);
        e.faces.push([
            a,
            b,
            if i & 1 != 0 {
                face.wrapping_sub(4)
            } else {
                face
            },
        ]);
    }
    e
}

/// The test's compute_polygon.
fn compute_polygon(length: f32, sides: u32) -> Expected {
    let mut e = Expected::default();
    let angle = PI / sides as f32;
    let scale = 0.5 * length / angle.sin();
    let angle = angle * 2.0;
    e.vertices.push(([0.0; 3], [0.0, 0.0, 1.0]));
    for i in 0..sides {
        let a = angle * i as f32;
        e.vertices
            .push(([a.cos() * scale, a.sin() * scale, 0.0], [0.0, 0.0, 1.0]));
        e.faces
            .push([0, i.wrapping_add(1) as u16, i.wrapping_add(2) as u16]);
    }
    if let Some(f) = e.faces.last_mut() {
        f[2] = 1;
    }
    e
}

/// The test's compute_sphere.
fn compute_sphere(radius: f32, slices: u32, stacks: u32) -> Expected {
    let theta_step = PI / stacks as f32;
    let (tsin, tcos) = sincos(theta_step, theta_step, stacks);
    let (psin, pcos) = sincos(PI / 2.0, -2.0 * PI / slices as f32, slices);
    let mut e = Expected::default();
    e.vertices.push(([0.0, 0.0, radius], [0.0, 0.0, 1.0]));
    let mut stack = 0u32;
    let mut slice;
    while stack < stacks.wrapping_sub(1) {
        slice = 0;
        while slice < slices {
            let (st, ct) = (get(&tsin, stack), get(&tcos, stack));
            let (ps, pc) = (get(&psin, slice), get(&pcos, slice));
            e.vertices.push((
                [radius * st * pc, radius * st * ps, radius * ct],
                [st * pc, st * ps, ct],
            ));
            if slice > 0 {
                if stack == 0 {
                    e.faces
                        .push([0, slice.wrapping_add(1) as u16, slice as u16]);
                } else {
                    let (s1, k1) = (slice.wrapping_sub(1), stack.wrapping_sub(1));
                    e.faces.push([
                        vi(slices, s1, k1),
                        vi(slices, slice, k1),
                        vi(slices, s1, stack),
                    ]);
                    e.faces.push([
                        vi(slices, slice, k1),
                        vi(slices, slice, stack),
                        vi(slices, s1, stack),
                    ]);
                }
            }
            slice = slice.wrapping_add(1);
        }
        let (s1, k1) = (slice.wrapping_sub(1), stack.wrapping_sub(1));
        if stack == 0 {
            e.faces.push([0, 1, slice as u16]);
        } else {
            e.faces
                .push([vi(slices, s1, k1), vi(slices, 0, k1), vi(slices, s1, stack)]);
            e.faces.push([
                vi(slices, 0, k1),
                vi(slices, 0, stack),
                vi(slices, s1, stack),
            ]);
        }
        stack = stack.wrapping_add(1);
    }
    let vertex = e.vertices.len() as u16;
    e.vertices.push(([0.0, 0.0, -radius], [0.0, 0.0, -1.0]));
    let k1 = stack.wrapping_sub(1);
    slice = 1;
    while slice < slices {
        e.faces.push([
            vi(slices, slice.wrapping_sub(1), k1),
            vi(slices, slice, k1),
            vertex,
        ]);
        slice = slice.wrapping_add(1);
    }
    e.faces.push([
        vi(slices, slice.wrapping_sub(1), k1),
        vi(slices, 0, k1),
        vertex,
    ]);
    e
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n == 0.0 {
        return [0.0; 3];
    }
    [v[0] / n, v[1] / n, v[2] / n]
}

/// The test's compute_cylinder.
fn compute_cylinder(r1: f32, r2: f32, length: f32, slices: u32, stacks: u32) -> Expected {
    let (tsin, tcos) = sincos(PI / 2.0, -2.0 * PI / slices as f32, slices);
    let nv = slices.wrapping_mul(stacks.wrapping_add(3)).wrapping_add(2);
    let mut e = Expected::default();
    let delta = r1 - r2;
    let mut radius = r1;
    let radius_step = delta / stacks as f32;
    let mut z = -length / 2.0;
    let z_step = length / stacks as f32;
    let mut z_normal = delta / length;
    if z_normal.is_nan() {
        z_normal = 0.0;
    }
    e.vertices.push(([0.0, 0.0, z], [0.0, 0.0, -1.0]));
    let mut slice = 0u32;
    while slice < slices {
        e.vertices.push((
            [radius * get(&tcos, slice), radius * get(&tsin, slice), z],
            [0.0, 0.0, -1.0],
        ));
        if slice > 0 {
            e.faces
                .push([0, slice as u16, slice.wrapping_add(1) as u16]);
        }
        slice = slice.wrapping_add(1);
    }
    e.faces.push([0, slice as u16, 1]);
    let mut stack = 1u32;
    while stack <= stacks.wrapping_add(1) {
        slice = 0;
        while slice < slices {
            let n = normalize([get(&tcos, slice), get(&tsin, slice), z_normal]);
            e.vertices.push((
                [radius * get(&tcos, slice), radius * get(&tsin, slice), z],
                n,
            ));
            if stack > 1 && slice > 0 {
                let (s1, k1) = (slice.wrapping_sub(1), stack.wrapping_sub(1));
                e.faces.push([
                    vi(slices, s1, k1),
                    vi(slices, s1, stack),
                    vi(slices, slice, k1),
                ]);
                e.faces.push([
                    vi(slices, slice, k1),
                    vi(slices, s1, stack),
                    vi(slices, slice, stack),
                ]);
            }
            slice = slice.wrapping_add(1);
        }
        if stack > 1 {
            let (s1, k1) = (slice.wrapping_sub(1), stack.wrapping_sub(1));
            e.faces
                .push([vi(slices, s1, k1), vi(slices, s1, stack), vi(slices, 0, k1)]);
            e.faces.push([
                vi(slices, 0, k1),
                vi(slices, s1, stack),
                vi(slices, 0, stack),
            ]);
        }
        if stack < stacks.wrapping_add(1) {
            z += z_step;
            radius -= radius_step;
        }
        stack = stack.wrapping_add(1);
    }
    let last = nv.wrapping_sub(1) as u16;
    slice = 0;
    while slice < slices {
        e.vertices.push((
            [radius * get(&tcos, slice), radius * get(&tsin, slice), z],
            [0.0, 0.0, 1.0],
        ));
        if slice > 0 {
            e.faces.push([
                vi(slices, slice.wrapping_sub(1), stack),
                last,
                vi(slices, slice, stack),
            ]);
        }
        slice = slice.wrapping_add(1);
    }
    e.vertices.push(([0.0, 0.0, z], [0.0, 0.0, 1.0]));
    e.faces.push([
        vi(slices, slice.wrapping_sub(1), stack),
        last,
        vi(slices, 0, stack),
    ]);
    e
}

/// The test's compute_torus.
fn compute_torus(inner: f32, outer: f32, sides: u32, rings: u32) -> Expected {
    let nv = sides.wrapping_mul(rings);
    let nf = nv.wrapping_mul(2);
    let mut e = Expected::default();
    let phi_step = PI / sides as f32 * 2.0;
    let theta_step = PI / rings as f32 * -2.0;
    let mut theta = 0.0f32;
    for _ in 0..rings {
        let mut phi = 0.0f32;
        let (ct, st) = (theta.cos(), theta.sin());
        for _ in 0..sides {
            let (sp, cp) = (phi.sin(), phi.cos());
            e.vertices.push((
                [
                    (inner * cp + outer) * ct,
                    (inner * cp + outer) * st,
                    inner * sp,
                ],
                [cp * ct, cp * st, sp],
            ));
            phi += phi_step;
        }
        theta += theta_step;
    }
    let s2 = sides.wrapping_mul(2);
    let mut i = 0u32;
    while i < nf.wrapping_sub(s2) {
        let h = i >> 1;
        e.faces.push([
            (if i & 1 != 0 { h.wrapping_add(sides) } else { h }) as u16,
            (if h.wrapping_add(1) % sides != 0 {
                h.wrapping_add(1)
            } else {
                h.wrapping_add(1).wrapping_sub(sides)
            }) as u16,
            (if i.wrapping_add(1) % s2 != 0 {
                (i.wrapping_add(1) >> 1).wrapping_add(sides)
            } else {
                i.wrapping_add(1) >> 1
            }) as u16,
        ]);
        i = i.wrapping_add(1);
    }
    let mut j = 0u32;
    while i < nf {
        let h = i >> 1;
        e.faces.push([
            (if i & 1 != 0 { j >> 1 } else { h }) as u16,
            (if h.wrapping_add(1) % sides != 0 {
                h.wrapping_add(1)
            } else {
                h.wrapping_add(1).wrapping_sub(sides)
            }) as u16,
            (if i == nf.wrapping_sub(1) {
                0
            } else {
                j.wrapping_add(1) >> 1
            }) as u16,
        ]);
        i = i.wrapping_add(1);
        j = j.wrapping_add(1);
    }
    e
}

fn buffer_words(c: &mut Context, b: u32) -> Vec<u32> {
    let p = ID3DXBuffer::GetBufferPointer(c, b);
    let n = ID3DXBuffer::GetBufferSize(c, b);
    (0..n >> 2)
        .map(|i| c.memory.read::<u32>(p.wrapping_add(i << 2)))
        .collect()
}

#[test]
fn create_box() {
    in_own_process(concat!(module_path!(), "::create_box"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(
            D3DXCreateBox(c, DEV, 2.0, 20.0, 4.9, 0, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateBox(c, 0, 22.0, 20.0, 4.9, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateBox(c, DEV, -2.0, 20.0, 4.9, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateBox(c, DEV, 22.0, -20.0, 4.9, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateBox(c, DEV, 22.0, 20.0, -4.9, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(D3DXCreateBox(c, DEV, 10.9, 20.0, 4.9, OUT, ADJ), S_OK);
        let adj = c.memory.read::<u32>(ADJ);
        assert_eq!(
            buffer_words(c, adj),
            [
                6, 9, 1, 2, 10, 0, 1, 9, 3, 4, 10, 2, 3, 8, 5, 7, 11, 4, 0, 11, 7, 5, 8, 6, 7, 4,
                9, 2, 0, 8, 1, 3, 11, 5, 6, 10
            ]
        );
        let m = c.memory.read::<u32>(OUT);
        compare_mesh(c, "box", m, &compute_box(10.9, 20.0, 4.9));
        assert_eq!(ID3DXMesh::Release(c, m), 0);
    });
}

#[test]
fn create_polygon() {
    in_own_process(concat!(module_path!(), "::create_polygon"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(
            D3DXCreatePolygon(c, DEV, 2.0, 11, 0, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreatePolygon(c, 0, 2.0, 11, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreatePolygon(c, DEV, -2.0, 11, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        c.memory.write::<[u32; 2]>(OUT, [0xdead_beef; 2]);
        assert_eq!(
            D3DXCreatePolygon(c, DEV, 2.0, 0, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(c.memory.read::<[u32; 2]>(OUT), [0xdead_beef; 2]);
        assert_eq!(
            D3DXCreatePolygon(c, DEV, 2.0, 2, OUT, ADJ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(D3DXCreatePolygon(c, DEV, 3.0, 11, OUT, ADJ), S_OK);
        let adj = buffer_words(c, c.memory.read::<u32>(ADJ));
        assert_eq!(adj.len(), 33);
        for i in 0..11u32 {
            let k = (i as usize).wrapping_mul(3);
            assert_eq!(
                adj.get(k..k.wrapping_add(3)),
                Some(&[(i + 10) % 11, u32::MAX, (i + 1) % 11][..])
            );
        }
        let m = c.memory.read::<u32>(OUT);
        ID3DXMesh::Release(c, m);
        for (l, s) in [
            (2.0, 3),
            (10.0, 3),
            (10.0, 5),
            (10.0, 10),
            (20.0, 10),
            (20.0, 32000),
        ] {
            assert_eq!(D3DXCreatePolygon(c, DEV, l, s, OUT, 0), S_OK);
            let m = c.memory.read::<u32>(OUT);
            compare_mesh(c, &format!("polygon ({l}, {s})"), m, &compute_polygon(l, s));
            assert_eq!(ID3DXMesh::Release(c, m), 0);
        }
    });
}

/// Guest counts far past any mesh: the call fails without building the adjacency table first
/// (Wine builds it only after a successful create, when asked for: sides = 0xffffffff used to
/// loop 4G times on the host) or panicking in the attribute table's allocation (Wine's bound
/// check comes first). Only failure is asserted: the HRESULT is whichever step Wine fails at.
#[test]
fn create_huge_counts_fail() {
    in_own_process(concat!(module_path!(), "::create_huge_counts_fail"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_ne!(D3DXCreatePolygon(c, DEV, 2.0, u32::MAX, OUT, ADJ), S_OK);
        assert_ne!(D3DXCreatePolygon(c, DEV, 2.0, u32::MAX, OUT, 0), S_OK);
        let decl1 = [
            elem(0, FLOAT3, USAGE_POSITION, 0),
            elem(12, FLOAT3, USAGE_NORMAL, 0),
            END,
        ];
        let d1 = put_decl(c, BIG, &decl1);
        for faces in [0x3000_0000, 0x4000_0000, u32::MAX] {
            assert_ne!(
                D3DXCreateMesh(c, faces, 3, D3DXMESH_MANAGED, d1, DEV, OUT),
                S_OK,
                "{faces:#x}"
            );
        }
        // Past the index buffer to the attribute table (issue 558): 0x5555_5556 32-bit
        // triangles wrap the index buffer's size to 8 bytes, which the device makes, and the
        // table's 0x5555_5556 dwords overflow Wine's 32-bit calloc (dlls/d3dx9_36/mesh.c
        // D3DXCreateMesh: calloc(numfaces, sizeof(DWORD)), NULL -> E_OUTOFMEMORY). A 16-bit
        // mesh of that many faces is D3DERR_INVALIDCALL (issue 1213).
        // provenance: wine-informed dlls/d3dx9_36/mesh.c D3DXCreateMesh
        assert_eq!(
            D3DXCreateMesh(c, 0x5555_5556, 3, D3DXMESH_MANAGED, d1, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMesh(
                c,
                0x5555_5556,
                3,
                D3DXMESH_MANAGED | D3DXMESH_32BIT,
                d1,
                DEV,
                OUT
            ),
            0x8007_000e
        );
    });
}

#[test]
fn create_sphere() {
    in_own_process(concat!(module_path!(), "::create_sphere"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        for (dev, r, sl, st, out) in [
            (0, 0.0, 0, 0, 0),
            (0, 0.1, 0, 0, 0),
            (0, 0.0, 1, 0, 0),
            (0, 0.0, 0, 1, 0),
            (DEV, 1.0, 1, 1, OUT),
            (DEV, 1.0, 2, 1, OUT),
            (DEV, 1.0, 1, 2, OUT),
            (DEV, -0.1, 1, 2, OUT),
        ] {
            assert_eq!(
                D3DXCreateSphere(c, dev, r, sl, st, out, 0),
                D3DERR_INVALIDCALL
            );
        }
        for (r, sl, st) in [
            (0.0, 2, 2),
            (1.0, 2, 2),
            (1.0, 3, 2),
            (1.0, 4, 4),
            (1.0, 3, 4),
            (5.0, 6, 7),
            (10.0, 11, 12),
        ] {
            assert_eq!(D3DXCreateSphere(c, DEV, r, sl, st, OUT, ADJ), S_OK);
            let m = c.memory.read::<u32>(OUT);
            compare_mesh(
                c,
                &format!("sphere ({r}, {sl}, {st})"),
                m,
                &compute_sphere(r, sl, st),
            );
            // The adjacency is GenerateAdjacency(0)'s: each face's neighbours name it back.
            let adj = buffer_words(c, c.memory.read::<u32>(ADJ));
            assert_eq!(
                adj.len() as u32,
                ID3DXMesh::GetNumFaces(c, m).wrapping_mul(3)
            );
            if r > 0.0 {
                for (i, &a) in adj.iter().enumerate() {
                    let f = (i / 3) as u32;
                    if a != u32::MAX {
                        let k = (a as usize).wrapping_mul(3);
                        assert!(
                            adj.get(k..k.wrapping_add(3))
                                .is_some_and(|n| n.contains(&f))
                        );
                    }
                }
            }
            assert_eq!(ID3DXMesh::Release(c, m), 0);
        }
    });
}

#[test]
fn create_cylinder() {
    in_own_process(concat!(module_path!(), "::create_cylinder"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let call = |c: &mut Context, dev, r1, r2, l, sl, st, out| {
            D3DXCreateCylinder(c, dev, r1, r2, l, sl, st, out, 0)
        };
        assert_eq!(call(c, 0, 0.0, 0.0, 0.0, 0, 0, 0), D3DERR_INVALIDCALL);
        assert_eq!(call(c, 0, 1.0, 1.0, 1.0, 2, 1, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, -0.1, 1.0, 1.0, 2, 1, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, 1.0, -0.1, 1.0, 2, 1, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, 1.0, 1.0, -0.1, 2, 1, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, 1.0, 1.0, 1.0, 1, 1, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, 1.0, 1.0, 1.0, 2, 0, OUT), D3DERR_INVALIDCALL);
        assert_eq!(call(c, DEV, 1.0, 1.0, 1.0, 2, 1, 0), D3DERR_INVALIDCALL);
        for (r1, r2, l) in [(0.0, 1.0, 1.0), (1.0, 0.0, 1.0), (1.0, 1.0, 0.0)] {
            assert_eq!(call(c, DEV, r1, r2, l, 2, 1, OUT), S_OK);
            let m = c.memory.read::<u32>(OUT);
            ID3DXMesh::Release(c, m);
        }
        for (r1, r2, l, sl, st) in [
            (0.0, 0.0, 0.0, 2, 1),
            (1.0, 1.0, 1.0, 2, 1),
            (1.0, 1.0, 2.0, 3, 4),
            (3.0, 2.0, 4.0, 3, 4),
            (2.0, 3.0, 4.0, 3, 4),
            (3.0, 4.0, 5.0, 11, 20),
        ] {
            assert_eq!(call(c, DEV, r1, r2, l, sl, st, OUT), S_OK);
            let m = c.memory.read::<u32>(OUT);
            let name = format!("cylinder ({r1}, {r2}, {l}, {sl}, {st})");
            compare_mesh(c, &name, m, &compute_cylinder(r1, r2, l, sl, st));
            assert_eq!(ID3DXMesh::Release(c, m), 0);
        }
    });
}

#[test]
fn create_torus() {
    in_own_process(concat!(module_path!(), "::create_torus"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(
            D3DXCreateTorus(c, 0, 0.0, 0.0, 3, 3, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTorus(c, DEV, -1.0, 0.0, 3, 3, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTorus(c, DEV, 0.0, -1.0, 3, 3, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTorus(c, DEV, 0.0, 0.0, 2, 3, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTorus(c, DEV, 0.0, 0.0, 3, 2, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTorus(c, DEV, 0.0, 0.0, 3, 3, 0, 0),
            D3DERR_INVALIDCALL
        );
        for (i, o, s, r) in [
            (0.0, 0.0, 3, 3),
            (1.0, 1.0, 3, 3),
            (1.0, 1.0, 32, 64),
            (0.0, 1.0, 5, 5),
            (1.0, 0.0, 5, 5),
            (5.0, 0.2, 8, 8),
            (0.2, 1.0, 60, 3),
            (0.2, 1.0, 8, 70),
        ] {
            assert_eq!(D3DXCreateTorus(c, DEV, i, o, s, r, OUT, 0), S_OK);
            let m = c.memory.read::<u32>(OUT);
            compare_mesh(
                c,
                &format!("torus ({i}, {o}, {s}, {r})"),
                m,
                &compute_torus(i, o, s, r),
            );
            assert_eq!(ID3DXMesh::Release(c, m), 0);
        }
    });
}

fn put_decl(c: &mut Context, at: u32, d: &[Elem]) -> u32 {
    for (i, e) in d.iter().enumerate() {
        c.memory.write::<Elem>(at.wrapping_add((i as u32) << 3), *e);
    }
    at
}

/// D3DXCreateMeshTest / D3DXCreateMeshFVFTest's checks.
#[test]
fn create_mesh() {
    in_own_process(concat!(module_path!(), "::create_mesh"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let decl1 = [
            elem(0, FLOAT3, USAGE_POSITION, 0),
            elem(12, FLOAT3, USAGE_NORMAL, 0),
            END,
        ];
        let d1 = put_decl(c, BIG, &decl1);
        assert_eq!(D3DXCreateMesh(c, 0, 0, 0, 0, 0, 0), D3DERR_INVALIDCALL);
        assert_eq!(
            D3DXCreateMesh(c, 1, 3, D3DXMESH_MANAGED, d1, 0, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMesh(c, 0, 3, D3DXMESH_MANAGED, d1, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMesh(c, 1, 0, D3DXMESH_MANAGED, d1, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(D3DXCreateMesh(c, 1, 3, 0, d1, DEV, OUT), S_OK);
        let m = c.memory.read::<u32>(OUT);
        ID3DXMesh::Release(c, m);
        assert_eq!(
            D3DXCreateMesh(c, 1, 3, D3DXMESH_MANAGED, 0, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMesh(c, 1, 3, D3DXMESH_MANAGED, d1, DEV, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMesh(c, 1, 3, D3DXMESH_MANAGED, d1, DEV, OUT),
            S_OK
        );
        let m = c.memory.read::<u32>(OUT);
        assert_eq!(ID3DXMesh::GetDevice(c, m, 0), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXMesh::GetDevice(c, m, ADJ), S_OK);
        assert_eq!(c.memory.read::<u32>(ADJ), DEV);
        assert_eq!(ID3DXMesh::GetDeclaration(c, m, 0), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXMesh::GetDeclaration(c, m, DECL), S_OK);
        for (i, e) in decl1.iter().enumerate() {
            assert_eq!(
                c.memory.read::<Elem>(DECL.wrapping_add((i as u32) << 3)),
                *e
            );
        }
        assert_eq!(ID3DXMesh::GetFVF(c, m), D3DFVF_XYZ | D3DFVF_NORMAL);
        assert_eq!(ID3DXMesh::GetOptions(c, m), D3DXMESH_MANAGED);
        assert_eq!(ID3DXMesh::GetNumBytesPerVertex(c, m), 24);
        assert_eq!(ID3DXMesh::GetNumFaces(c, m), 1);
        assert_eq!(ID3DXMesh::GetNumVertices(c, m), 3);
        assert_eq!(ID3DXMesh::Release(c, m), 0);
        // decl3: a second stream.
        let decl3 = [
            elem(0, FLOAT3, USAGE_POSITION, 0),
            [1, 0, 0, 0, FLOAT3, 0, USAGE_NORMAL, 0],
            END,
        ];
        let d3 = put_decl(c, BIG, &decl3);
        assert_eq!(
            D3DXCreateMesh(c, 1, 3, D3DXMESH_MANAGED, d3, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        // D3DXCreateMeshFVF: reserved bits, and the declaration from the FVF.
        assert_eq!(
            D3DXCreateMeshFVF(c, 1, 3, D3DXMESH_MANAGED, 1, DEV, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateMeshFVF(
                c,
                1,
                3,
                D3DXMESH_MANAGED,
                D3DFVF_XYZ | D3DFVF_NORMAL,
                DEV,
                OUT
            ),
            S_OK
        );
        let m = c.memory.read::<u32>(OUT);
        assert_eq!(ID3DXMesh::GetDeclaration(c, m, DECL), S_OK);
        for (i, e) in decl1.iter().enumerate() {
            assert_eq!(
                c.memory.read::<Elem>(DECL.wrapping_add((i as u32) << 3)),
                *e
            );
        }
        assert_eq!(ID3DXMesh::Release(c, m), 0);
    });
}

/// Some of test_fvf_decl_conversion's pairs, both ways.
#[test]
fn fvf_decl_conversion() {
    const D3DFVF_XYZRHW: u32 = 0x004;
    const D3DFVF_PSIZE: u32 = 0x020;
    const D3DFVF_DIFFUSE: u32 = 0x040;
    const D3DFVF_SPECULAR: u32 = 0x080;
    const D3DFVF_XYZB5: u32 = 0x00e;
    const D3DFVF_LASTBETA_UBYTE4: u32 = 0x1000;
    let tex = |n: u32| n << 8;
    let cases: Vec<(u32, Vec<Elem>)> = vec![
        (D3DFVF_XYZ, vec![elem(0, FLOAT3, USAGE_POSITION, 0)]),
        (D3DFVF_XYZRHW, vec![elem(0, FLOAT4, USAGE_POSITIONT, 0)]),
        (D3DFVF_NORMAL, vec![elem(0, FLOAT3, USAGE_NORMAL, 0)]),
        (D3DFVF_PSIZE, vec![elem(0, FLOAT1, USAGE_PSIZE, 0)]),
        (D3DFVF_DIFFUSE, vec![elem(0, D3DCOLOR, USAGE_COLOR, 0)]),
        (D3DFVF_SPECULAR, vec![elem(0, D3DCOLOR, USAGE_COLOR, 1)]),
        (
            D3DFVF_XYZB5 | D3DFVF_LASTBETA_UBYTE4,
            vec![
                elem(0, FLOAT3, USAGE_POSITION, 0),
                elem(12, FLOAT4, USAGE_BLENDWEIGHT, 0),
                elem(28, UBYTE4, USAGE_BLENDINDICES, 0),
            ],
        ),
        (
            D3DFVF_XYZ | D3DFVF_NORMAL | D3DFVF_DIFFUSE | tex(2) | (3 << 18),
            vec![
                elem(0, FLOAT3, USAGE_POSITION, 0),
                elem(12, FLOAT3, USAGE_NORMAL, 0),
                elem(24, D3DCOLOR, USAGE_COLOR, 0),
                elem(28, FLOAT2, USAGE_TEXCOORD, 0),
                elem(36, FLOAT1, USAGE_TEXCOORD, 1),
            ],
        ),
    ];
    for (fvf, mut d) in cases {
        d.push(END);
        assert_eq!(declarator_from_fvf(fvf), Ok(d.clone()), "{fvf:#x}");
        assert_eq!(fvf_from_declarator(&d), Ok(fvf), "{fvf:#x}");
    }
    // Reserved bits; XYZW; an offset gap.
    assert_eq!(declarator_from_fvf(0x6000), Err(D3DERR_INVALIDCALL));
    assert_eq!(declarator_from_fvf(0x4002), Err(D3DERR_INVALIDCALL));
    let gap = [
        elem(0, FLOAT3, USAGE_POSITION, 0),
        elem(16, FLOAT3, USAGE_NORMAL, 0),
        END,
    ];
    assert_eq!(fvf_from_declarator(&gap), Err(D3DERR_INVALIDCALL));
}

/// The attribute buffer and table, DrawSubset's runs, Optimize(ATTRSORT), the adjacency
/// conversions, CloneMesh to 32-bit indices, and D3DXComputeNormals on a box.
#[test]
fn mesh_methods() {
    in_own_process(concat!(module_path!(), "::mesh_methods"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(D3DXCreateBox(c, DEV, 1.0, 1.0, 1.0, OUT, ADJ), S_OK);
        let m = c.memory.read::<u32>(OUT);
        let box_adj = c.memory.read::<u32>(ADJ);
        let adj = buffer_words(c, box_adj);

        // Attribute buffer: unlock without lock fails; a table needs a size.
        assert_eq!(ID3DXMesh::UnlockAttributeBuffer(c, m), D3DERR_INVALIDCALL);
        assert_eq!(
            ID3DXMesh::SetAttributeTable(c, m, BIG, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(ID3DXMesh::LockAttributeBuffer(c, m, 0, ADJ), S_OK);
        let ab = c.memory.read::<u32>(ADJ);
        // Faces alternate attributes 1, 0.
        for f in 0..12u32 {
            c.memory.write::<u32>(ab.wrapping_add(f << 2), (f & 1) ^ 1);
        }
        assert_eq!(ID3DXMesh::UnlockAttributeBuffer(c, m), S_OK);
        assert_eq!(ID3DXMesh::GetAttributeTable(c, m, 0, ADJ), S_OK);
        assert_eq!(c.memory.read::<u32>(ADJ), 0);
        assert_eq!(ID3DXMesh::DrawSubset(c, m, 0), S_OK);

        // Optimize(ATTRSORT | IGNOREVERTS): faces sorted by attribute, a table of two ranges.
        let flags = D3DXMESHOPT_ATTRSORT | D3DXMESHOPT_IGNOREVERTS;
        let adj_in = ID3DXBuffer::GetBufferPointer(c, box_adj);
        assert_eq!(
            ID3DXMesh::Optimize(c, m, 0, adj_in, 0, 0, 0, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            ID3DXMesh::Optimize(c, m, flags, adj_in, BIG2, BIG, 0, OUT),
            S_OK
        );
        let o = c.memory.read::<u32>(OUT);
        assert_eq!(ID3DXMesh::GetAttributeTable(c, o, DECL, ADJ), S_OK);
        assert_eq!(c.memory.read::<u32>(ADJ), 2);
        let t: [[u32; 5]; 2] = c.memory.read(DECL);
        assert_eq!([t[0][0], t[0][1], t[0][2]], [0, 0, 6]);
        assert_eq!([t[1][0], t[1][1], t[1][2]], [1, 6, 6]);
        // face_remap: new face i was old face remap[i] (old odd faces first).
        let remap: [u32; 12] = c.memory.read(BIG);
        assert_eq!(remap, [1, 3, 5, 7, 9, 11, 0, 2, 4, 6, 8, 10]);
        // The adjacency follows the faces.
        let adj_out: [u32; 36] = c.memory.read(BIG2);
        for (new, &old) in remap.iter().enumerate() {
            for k in 0..3usize {
                let a = adj
                    .get((old as usize).wrapping_mul(3).wrapping_add(k))
                    .copied()
                    .unwrap_or(0);
                let want = remap.iter().position(|&x| x == a).unwrap_or(usize::MAX) as u32;
                assert_eq!(
                    adj_out.get(new.wrapping_mul(3).wrapping_add(k)).copied(),
                    Some(want)
                );
            }
        }
        assert_eq!(ID3DXMesh::Release(c, o), 0);

        // GenerateAdjacency(0) on the box: Wine's table.
        assert_eq!(
            ID3DXMesh::GenerateAdjacency(c, m, 0.0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(ID3DXMesh::GenerateAdjacency(c, m, 0.0, BIG), S_OK);
        let generated: [u32; 36] = c.memory.read(BIG);
        assert_eq!(generated.to_vec(), adj);
        // Point reps from the adjacency and back.
        assert_eq!(
            ID3DXMesh::ConvertAdjacencyToPointReps(c, m, adj_in, BIG2),
            S_OK
        );
        let reps: [u32; 24] = c.memory.read(BIG2);
        assert!(reps.iter().enumerate().all(|(i, &r)| r as usize <= i));
        assert_eq!(
            ID3DXMesh::ConvertPointRepsToAdjacency(c, m, BIG2, BIG),
            S_OK
        );
        let back: [u32; 36] = c.memory.read(BIG);
        assert_eq!(back.to_vec(), adj);
        // Identity point reps: the box's faces share no vertex, so pairs within a side only.
        assert_eq!(ID3DXMesh::ConvertPointRepsToAdjacency(c, m, 0, BIG), S_OK);
        let ident: [u32; 36] = c.memory.read(BIG);
        assert_eq!(ident.iter().filter(|&&a| a != u32::MAX).count(), 12);

        // CloneMeshFVF to 32-bit indices, the same vertices.
        assert_eq!(
            ID3DXMesh::CloneMeshFVF(
                c,
                m,
                D3DXMESH_MANAGED | D3DXMESH_32BIT,
                D3DFVF_XYZ | D3DFVF_NORMAL,
                DEV,
                OUT
            ),
            S_OK
        );
        let cl = c.memory.read::<u32>(OUT);
        assert_eq!(
            ID3DXMesh::GetOptions(c, cl),
            D3DXMESH_MANAGED | D3DXMESH_32BIT
        );
        assert_eq!(ID3DXMesh::LockIndexBuffer(c, cl, 0, ADJ), S_OK);
        let ip = c.memory.read::<u32>(ADJ);
        let first: [u32; 6] = c.memory.read(ip);
        assert_eq!(first, [0, 1, 2, 2, 3, 0]);
        ID3DXMesh::UnlockIndexBuffer(c, cl);
        // CloneMeshFVF to XYZ only: the normal dropped, positions kept.
        assert_eq!(
            ID3DXMesh::CloneMeshFVF(c, m, D3DXMESH_MANAGED, D3DFVF_XYZ, DEV, OUT),
            S_OK
        );
        let xyz = c.memory.read::<u32>(OUT);
        assert_eq!(ID3DXMesh::GetNumBytesPerVertex(c, xyz), 12);
        assert_eq!(ID3DXMesh::LockVertexBuffer(c, xyz, 0, ADJ), S_OK);
        let v0: [f32; 3] = c.memory.read(c.memory.read::<u32>(ADJ));
        assert_eq!(v0, [-0.5, -0.5, -0.5]);
        ID3DXMesh::UnlockVertexBuffer(c, xyz);
        assert_eq!(ID3DXMesh::Release(c, xyz), 0);

        // D3DXComputeNormals: the box's normals zeroed, then recomputed.
        assert_eq!(ID3DXMesh::LockVertexBuffer(c, cl, 0, ADJ), S_OK);
        let vp = c.memory.read::<u32>(ADJ);
        for i in 0..24u32 {
            c.memory
                .write::<[f32; 3]>(vp.wrapping_add(i * 24 + 12), [0.0; 3]);
        }
        ID3DXMesh::UnlockVertexBuffer(c, cl);
        assert_eq!(D3DXComputeNormals(c, 0, 0), D3DERR_INVALIDCALL);
        assert_eq!(D3DXComputeNormals(c, 0x1234, 0), D3DERR_INVALIDCALL);
        assert_eq!(D3DXComputeNormals(c, cl, 0), S_OK);
        let want = compute_box(1.0, 1.0, 1.0);
        assert_eq!(ID3DXMesh::LockVertexBuffer(c, cl, 0, ADJ), S_OK);
        let vp = c.memory.read::<u32>(ADJ);
        for (i, (_, n)) in want.vertices.iter().enumerate() {
            let got: [f32; 3] = c.memory.read(vp.wrapping_add((i as u32) * 24 + 12));
            assert!(close(got, *n), "normal {i}: {got:?} {n:?}");
        }
        ID3DXMesh::UnlockVertexBuffer(c, cl);
        assert_eq!(ID3DXMesh::Release(c, cl), 0);

        // Wine's stub.
        assert_eq!(
            D3DXConvertMeshSubsetToSingleStrip(c, m, 0, 0, OUT, ADJ),
            E_NOTIMPL
        );
        assert_eq!(ID3DXMesh::Release(c, m), 0);
    });
}

/// test_compute_normals' box cases: a mesh without a normal is D3DERR_INVALIDCALL; with the
/// box's adjacency, each corner's normal is the average of its three faces' (Wine's
/// box_normals_adjacency).
#[test]
fn compute_normals_adjacency() {
    in_own_process(
        concat!(module_path!(), "::compute_normals_adjacency"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            assert_eq!(D3DXCreateBox(c, DEV, 1.0, 1.0, 1.0, OUT, ADJ), S_OK);
            let m = c.memory.read::<u32>(OUT);
            let adj = ID3DXBuffer::GetBufferPointer(c, c.memory.read::<u32>(ADJ));
            assert_eq!(
                ID3DXMesh::CloneMeshFVF(c, m, D3DXMESH_MANAGED, D3DFVF_XYZ, DEV, OUT),
                S_OK
            );
            let xyz = c.memory.read::<u32>(OUT);
            assert_eq!(D3DXComputeNormals(c, xyz, 0), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXMesh::Release(c, xyz), 0);
            assert_eq!(D3DXComputeNormals(c, m, adj), S_OK);
            let k = 1.0 / 3f32.sqrt();
            let want = compute_box(1.0, 1.0, 1.0);
            assert_eq!(ID3DXMesh::LockVertexBuffer(c, m, 0, OUT), S_OK);
            let vp = c.memory.read::<u32>(OUT);
            for (i, (p, _)) in want.vertices.iter().enumerate() {
                // The corner's direction: the signs of its position.
                let n = p.map(|x| if x < 0.0 { -k } else { k });
                let got: [f32; 3] = c
                    .memory
                    .read(vp.wrapping_add((i as u32).wrapping_mul(24).wrapping_add(12)));
                assert!(close(got, n), "normal {i}: {got:?} {n:?}");
            }
            ID3DXMesh::UnlockVertexBuffer(c, m);
            assert_eq!(ID3DXMesh::Release(c, m), 0);
        },
    );
}
