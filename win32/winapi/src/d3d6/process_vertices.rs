//! IDirect3DVertexBuffer::ProcessVertices with D3DVOP_TRANSFORM: the source buffer's positions
//! through the device's world, view and projection matrices and the current viewport into the
//! destination buffer (issue 1677).
//!
//! The viewport's part is Direct3D's legacy clip space (Wine: dlls/ddraw/viewport.c
//! viewport_activate): a D3DVIEWPORT2 maps its clip volume (dvClipX/Y/Width/Height,
//! dvMinZ..dvMaxZ, as given, not clamped) onto -1..1 (z 0..1); a D3DVIEWPORT scales x and y by
//! dvScaleX/Y over half its size and leaves z alone. The screen mapping then uses
//! dwX/dwY/dwWidth/dwHeight with z 0..1. The per-vertex math is Wine's dlls/wined3d/device.c
//! process_vertices_strided: divide by w, flip y, scale to the viewport, rhw = 1/w.
// provenance-default: wine-informed (dlls/ddraw/viewport.c viewport_activate, dlls/ddraw/vertexbuffer.c d3d_vertex_buffer7_ProcessVertices, dlls/wined3d/device.c process_vertices_strided)

use super::d3d::{clip_status_viewport, transform_state};
use super::*;

const D3DVOP_LIGHT: u32 = 0x400;
const D3DVOP_TRANSFORM: u32 = 0x1;
const D3DVOP_CLIP: u32 = 0x4;
const D3DVOP_EXTENTS: u32 = 0x8;
const D3DFVF_POSITION_MASK: u32 = 0x400e;
const D3DFVF_XYZ: u32 = 0x2;
const D3DFVF_XYZRHW: u32 = 0x4;

/// A D3DMATRIX's rows.
fn rows(m: &[f32; 16]) -> [[f32; 4]; 4] {
    #[rustfmt::skip]
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = *m;
    [[a, b, c, d], [e, f, g, h], [i, j, k, l], [m, n, o, p]]
}

/// a × b, D3DMATRIX order (row vectors: a vertex goes through a, then b).
pub(super) fn mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let rb = rows(b);
    let product = rows(a).map(|row| {
        let col = |c: usize| -> f32 {
            row.iter()
                .zip(rb.iter())
                .map(|(x, b_row)| x * b_row.get(c).copied().unwrap_or(0.0))
                .sum()
        };
        [col(0), col(1), col(2), col(3)]
    });
    let mut m = [0f32; 16];
    for (out, v) in m.iter_mut().zip(product.iter().flatten()) {
        *out = *v;
    }
    m
}

/// The viewport's clip-space matrix and its screen rectangle (x, y, width, height). Wine:
/// viewport_activate (scale and offset per D3DVIEWPORT2 or D3DVIEWPORT); a viewport never set
/// adds nothing and the device's viewport rectangle (`fallback`) applies.
pub(super) fn clip_space(v: Option<&Viewport>, fallback: [f32; 4]) -> ([f32; 16], [f32; 4]) {
    let (scale, offset, rect) = match v {
        Some(v) if v.version == 2 => {
            let [cx, cy, cw, ch] = v.clip;
            let [min_z, max_z] = v.raw_z;
            (
                [2.0 / cw, 2.0 / ch, 1.0 / (max_z - min_z)],
                [
                    -2.0 * cx / cw - 1.0,
                    -2.0 * cy / ch + 1.0,
                    -min_z / (max_z - min_z),
                ],
                [v.x as f32, v.y as f32, v.w as f32, v.h as f32],
            )
        }
        Some(v) if v.version == 1 => {
            let [sx, sy] = v.scale;
            (
                [2.0 * sx / v.w as f32, 2.0 * sy / v.h as f32, 1.0],
                [0.0; 3],
                [v.x as f32, v.y as f32, v.w as f32, v.h as f32],
            )
        }
        _ => return (d3d9::IDENTITY, fallback),
    };
    let [sx, sy, sz] = scale;
    let [ox, oy, oz] = offset;
    #[rustfmt::skip]
    let m = [
        sx, 0.0, 0.0, 0.0,
        0.0, sy, 0.0, 0.0,
        0.0, 0.0, sz, 0.0,
        ox, oy, oz, 1.0,
    ];
    (m, rect)
}

/// One position through `m` (world × view × projection × clip space) onto the viewport
/// rectangle `rect` (z range 0..1): x, y, z and rhw. Wine: process_vertices_strided (clipping
/// off, as Wine's: "Clipping is broken and disabled for now").
pub(super) fn transform(m: &[f32; 16], rect: [f32; 4], p: [f32; 3]) -> [f32; 4] {
    #[rustfmt::skip]
    let [m11, m12, m13, m14, m21, m22, m23, m24, m31, m32, m33, m34, m41, m42, m43, m44] = *m;
    let [px, py, pz] = p;
    let x = px * m11 + py * m21 + pz * m31 + m41;
    let y = px * m12 + py * m22 + pz * m32 + m42;
    let z = px * m13 + py * m23 + pz * m33 + m43;
    let w = px * m14 + py * m24 + pz * m34 + m44;
    let [vx, vy, vw, vh] = rect;
    let (x, y, z) = (x / w, -(y / w), z / w);
    [
        x * vw / 2.0 + vw / 2.0 + vx,
        y * vh / 2.0 + vh / 2.0 + vy,
        z,
        1.0 / w,
    ]
}

/// IDirect3DVertexBuffer::ProcessVertices on `dst` (Wine: d3d_vertex_buffer7_ProcessVertices):
/// without D3DVOP_TRANSFORM DDERR_INVALIDPARAMS; positions only (an XYZ source into an XYZ or
/// XYZRHW destination); lighting, clipping and extents are not done (faked, logged).
pub(super) fn process(
    ctx: &mut Context,
    dst: u32,
    vertex_op: u32,
    dst_idx: u32,
    count: u32,
    src: u32,
    src_idx: u32,
) -> u32 {
    if vertex_op & D3DVOP_TRANSFORM == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let (d, s, viewport) = {
        let st = lock();
        (
            st.vbs.get(&dst).copied(),
            st.vbs.get(&src).copied(),
            st.viewports.get(&st.viewport).copied(),
        )
    };
    let (Some(d), Some(s)) = (d, s) else {
        return DDERR_INVALIDPARAMS;
    };
    let dst_pos = d.fvf & D3DFVF_POSITION_MASK;
    if s.fvf & D3DFVF_POSITION_MASK != D3DFVF_XYZ
        || (dst_pos != D3DFVF_XYZ && dst_pos != D3DFVF_XYZRHW)
    {
        crate::faked::faked!(
            "d3d6",
            "ProcessVertices: only an XYZ source into an XYZ or XYZRHW destination is processed (DDERR_INVALIDPARAMS)"
        );
        return DDERR_INVALIDPARAMS;
    }
    if vertex_op & (D3DVOP_LIGHT | D3DVOP_CLIP | D3DVOP_EXTENTS) != 0
        || d.fvf & !D3DFVF_POSITION_MASK != 0
    {
        crate::faked::faked!(
            "d3d6",
            "ProcessVertices: lighting, clipping, extents and the destination's other elements are not done (positions only; Wine clips nothing either)"
        );
    }
    let in_range = |idx: u32, vb: &Vb| idx.checked_add(count).is_some_and(|end| end <= vb.count);
    if !in_range(dst_idx, &d) || !in_range(src_idx, &s) {
        return DDERR_INVALIDPARAMS;
    }
    let (world, view, proj) = {
        let st = d3d9::lock();
        let get = |t: u32| {
            st.transforms
                .get(&transform_state(t))
                .copied()
                .unwrap_or(d3d9::IDENTITY)
        };
        (get(1), get(2), get(3))
    };
    let fallback = {
        let (x, y, w, h) = clip_status_viewport();
        [x as f32, y as f32, w as f32, h as f32]
    };
    let (clip, rect) = clip_space(viewport.as_ref(), fallback);
    let m = mul(&mul(&mul(&world, &view), &proj), &clip);
    let at = |vb: &Vb, idx: u32, i: u32| {
        vb.data
            .wrapping_add(idx.wrapping_add(i).wrapping_mul(vb.stride))
    };
    for i in 0..count {
        let p: [f32; 3] = ctx.memory.read(at(&s, src_idx, i));
        let [x, y, z, rhw] = transform(&m, rect, p);
        let out = at(&d, dst_idx, i);
        if dst_pos == D3DFVF_XYZRHW {
            ctx.memory.write::<[f32; 4]>(out, [x, y, z, rhw]);
        } else {
            ctx.memory.write::<[f32; 3]>(out, [x, y, z]);
            // A position-only XYZ destination: Windows writes rhw after z even here, onto the
            // next vertex (ddraw7.c 985-990; Wine: process_vertices_strided "SIC, see ddraw
            // test!"). Any other element after z (diffuse, normal...) is Wine's to write over it,
            // so there rhw is not written. Not past the buffer.
            if d.fvf & !D3DFVF_POSITION_MASK != 0 {
                continue;
            }
            let rhw_at = out.wrapping_add(12);
            let end = d.data.wrapping_add(d.count.wrapping_mul(d.stride));
            if rhw_at.checked_add(4).is_some_and(|e| e <= end) {
                ctx.memory.write::<f32>(rhw_at, rhw);
            } else {
                crate::faked::faked!(
                    "d3d6",
                    "ProcessVertices: an XYZ destination's last vertex's rhw is not written past the buffer (Windows writes it after z)"
                );
            }
        }
    }
    DD_OK
}
