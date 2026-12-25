// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/device.c d3d_device1_*/d3d_device2_*/d3d_device3_* and d3d_device_create (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/device.c:
//   Copyright (c) 1998-2004 Lionel Ulmer
//   Copyright (c) 2002-2005 Christian Costa
//   Copyright (c) 2006-2009, 2011-2013 Stefan Dösinger
//   Copyright (c) 2008 Alexander Dorofeyev
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DDevice (Direct3D 3: execute buffers) and IDirect3DDevice2 (Direct3D 5:
//! DrawPrimitive): one device object (Wine: dlls/ddraw/device.c, struct d3d_device), drawn by
//! the Direct3D 9 device into the GPU copy (bridge.rs) of its ddraw render target.

use super::bridge::{self, Kind};
use super::*;
use crate::com::com_methods;
use crate::ddraw::ddraw::{SurfIface, release_surface, surface_addref, surface_iface, surface_of};

/// D3DVERTEXTYPE's FVFs (Wine: D3DFVF_VERTEX, D3DFVF_LVERTEX, D3DFVF_TLVERTEX).
pub const FVF_VERTEX: u32 = 0x112;
pub const FVF_LVERTEX: u32 = 0x1e2;
pub const FVF_TLVERTEX: u32 = 0x1c4;

/// D3DRENDERSTATE_ numbers the device handles itself.
const RS_TEXTUREHANDLE: u32 = 1;
const RS_TEXTUREMAPBLEND: u32 = 21;
const RS_ZENABLE: u32 = 7;
const RS_SPECULARENABLE: u32 = 29;
const RS_COLORKEYENABLE: u32 = 41;
const RS_BORDERCOLOR: u32 = 43;
const RS_LIGHTING: u32 = 137;
const RS_NORMALIZENORMALS: u32 = 143;
const RS_LOCALVIEWER: u32 = 142;
const RS_STIPPLEPATTERN00: u32 = 64;
const RS_STIPPLEPATTERN31: u32 = 95;
/// D3DSTATE_OVERRIDE_BIAS.
const OVERRIDE_BIAS: u32 = 256;
/// D3DTBLEND_MODULATE.
const TBLEND_MODULATE: u32 = 2;
/// D3DDP_DONOTLIGHT.
const DP_DONOTLIGHT: u32 = 0x10;
/// The d3d9 transform states (WORLDMATRIX(0), VIEW, PROJECTION).
pub const TS_WORLD: u32 = 256;
pub const TS_VIEW: u32 = 2;
pub const TS_PROJECTION: u32 = 3;

fn fvf_of_vertex_type(t: u32) -> Option<u32> {
    match t {
        1 => Some(FVF_VERTEX),
        2 => Some(FVF_LVERTEX),
        3 => Some(FVF_TLVERTEX),
        _ => None,
    }
}

/// The device behind an interface pointer (id).
fn dev_of(this: u32) -> Option<u32> {
    match obj(this)? {
        Obj::Device(id, _) => Some(id),
        _ => None,
    }
}

fn device(id: u32) -> Option<Device> {
    lock().devices.get(&id).cloned()
}

/// Wine's d3d9 transform state for a D3DTRANSFORMSTATETYPE (wined3d_transform_state_from_ddraw).
fn transform_state(s: u32) -> u32 {
    match s {
        1 => TS_WORLD,
        4..=6 => TS_WORLD.wrapping_add(s.wrapping_sub(3)),
        s => s,
    }
}

pub fn set_transform9(state: u32, m: &[f32; 16]) {
    crate::d3d9::lock().transforms.insert(state, *m);
}

fn transform9(state: u32) -> [f32; 16] {
    crate::d3d9::lock()
        .transforms
        .get(&state)
        .copied()
        .unwrap_or(IDENTITY)
}

// provenance: wine-port dlls/ddraw/device.c IDirect3DDevice7_SetLight (LGPL-2.1-or-later)
/// A light slot of the device (Wine: IDirect3DDevice7_SetLight).
pub fn set_light(index: u32, l7: &[u32; 26]) {
    let mut st = crate::d3d9::lock();
    let on = st.lights.get(&index).is_some_and(|l| l.1);
    st.lights.insert(index, (*l7, on));
}

// provenance: wine-port dlls/ddraw/device.c IDirect3DDevice7_LightEnable (LGPL-2.1-or-later)
/// Wine: IDirect3DDevice7_LightEnable.
pub fn light_enable(index: u32, on: bool) {
    let mut st = crate::d3d9::lock();
    let e = st.lights.entry(index).or_insert(([0; 26], false));
    e.1 = on;
}

fn read_matrix(ctx: &Context, at: u32) -> Option<[f32; 16]> {
    rd_words::<16>(ctx, at).map(|w| w.map(f32::from_bits))
}

fn write_matrix(ctx: &mut Context, at: u32, m: &[f32; 16]) -> bool {
    wr_words(ctx, at, &m.map(f32::to_bits))
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_update_depth_stencil (LGPL-2.1-or-later)
/// Wine: d3d_device_update_depth_stencil: the Z-buffer attached to the render target (an
/// explicitly attached one, as GetAttachedSurface(DDSCAPS_ZBUFFER) finds it), or none.
fn find_depth(target: u32) -> u32 {
    let Some((addr, _)) = surface_of(target) else {
        return 0;
    };
    let dd = crate::ddraw::lock();
    let Some(s) = dd.surface(addr) else {
        return 0;
    };
    let z = |a: u32| {
        dd.surface(a)
            .is_some_and(|x| x.desc.ddsCaps.dwCaps.bits() & DDSCAPS_ZBUFFER != 0)
    };
    if let Some(&e) = s.explicit.iter().find(|&&e| z(e)) {
        return e;
    }
    match s.attached {
        Some(a) if z(a) => a,
        _ => 0,
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_update_depth_stencil (LGPL-2.1-or-later)
/// The render target or its depth buffer changed: rebind (Wine: d3d_device_update_depth_stencil;
/// ZENABLE follows whether there is one at device creation only).
pub fn target_changed(ctx: &mut Context, addr: u32) {
    let ids: Vec<u32> = lock()
        .devices
        .iter()
        .filter(|(_, d)| d.target == addr)
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        let ds = find_depth(addr);
        if let Some(d) = lock().devices.get_mut(&id) {
            d.target_ds = ds;
        }
        bind_targets(ctx, id);
    }
}

/// Flip moved GPU copies between surfaces: the device's targets are the surfaces' copies now.
pub fn rebind_targets(ctx: &mut Context) {
    let applied = lock().applied;
    if applied != 0 {
        bind_targets(ctx, applied);
    }
}

/// Point the Direct3D 9 device at device `id`'s render target and depth buffer (their GPU
/// copies, current: Wine's d3d_device_sync_rendertarget), and remember it as applied.
fn bind_targets(ctx: &mut Context, id: u32) -> Option<(u32, u32)> {
    // One lock: the device's state made live and the device read.
    let d = {
        let mut st = lock();
        crate::d3dim::devstate::use_state_in(&mut st, id);
        st.devices.get(&id).cloned()?
    };
    let is_p8 = surface_of(d.target).is_some_and(|(addr, _)| {
        crate::ddraw::lock()
            .surface(addr)
            .is_some_and(|s| s.desc.ddpfPixelFormat.dwFlags & DDPF_PALETTEINDEXED8 != 0)
    });
    if is_p8 {
        crate::faked::faked!(
            "d3dim",
            "a software device's palettized (P8) render target: draws and clears are skipped (Windows' RGB device renders to palette indices; GL has no P8 target)"
        );
        return None;
    }
    let rt = bridge::before_gpu_use(ctx, d.target, Kind::RenderTarget)?;
    let ds = if d.target_ds != 0 {
        bridge::before_gpu_use(ctx, d.target_ds, Kind::Depth).map_or(0, |m| m.key)
    } else {
        0
    };
    {
        let mut st = crate::d3d9::lock();
        st.render_targets = [rt.key, 0, 0, 0];
        st.depth_stencil = ds;
    }
    lock().applied = id;
    Some((rt.key, ds))
}

// provenance: wine-port dlls/ddraw/device.c fixup_texture_alpha_op (LGPL-2.1-or-later)
/// Update stage 0's D3DTSS_ALPHAOP for legacy D3DTBLEND_MODULATE based on whether the
/// currently bound stage-0 texture has an alpha channel (SELECTARG1) or not (SELECTARG2).
// Wine: dlls/ddraw/device.c fixup_texture_alpha_op
fn fixup_texture_alpha_op(id: u32) {
    let Some((legacy, blend, hardware, addr)) = device(id).map(|d| {
        (
            d.legacy_blending,
            d.texture_map_blend,
            d.hardware,
            d.textures[0],
        )
    }) else {
        return;
    };
    if !(legacy && blend == TBLEND_MODULATE) {
        return;
    }
    let tex_alpha = if addr == 0 {
        true
    } else if let Some((a, _)) = surface_of(addr) {
        let dd = crate::ddraw::lock();
        match dd.surface(a) {
            Some(s) => {
                let usable = !hardware || s.desc.ddsCaps.dwCaps.bits() & DDSCAPS_TEXTURE != 0;
                if !usable {
                    true
                } else {
                    s.desc.ddpfPixelFormat.dwRGBAlphaBitMask != 0
                }
            }
            None => true,
        }
    } else {
        true
    };
    // D3DTSS_ALPHAOP = 4; D3DTOP_SELECTARG1 = 2, D3DTOP_SELECTARG2 = 3.
    if let Some(slot) = crate::d3d9::lock()
        .stage_states
        .get_mut(0)
        .and_then(|s| s.get_mut(4))
    {
        *slot = if tex_alpha { 2 } else { 3 };
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_sync_surfaces (LGPL-2.1-or-later)
/// Bind the device's textures (their GPU copies, uploaded if the program wrote them since;
/// Wine: d3d_device_sync_surfaces) before a draw.
fn bind_textures(ctx: &mut Context, d: &Device) {
    let mut color_key = None;
    for (stage, &addr) in d.textures.iter().enumerate() {
        // No texture, or (on a hardware device) a surface made without DDSCAPS_TEXTURE: the
        // stage samples nothing (Wine: such a surface's wined3d texture has no shader-resource
        // binding; ddraw2.c test_texture_wrong_caps draws the diffuse colour).
        let usable = addr != 0
            && (!d.hardware
                || surface_of(addr).is_some_and(|(a, _)| {
                    crate::ddraw::lock()
                        .surface(a)
                        .is_some_and(|s| s.desc.ddsCaps.dwCaps.bits() & DDSCAPS_TEXTURE != 0)
                }));
        if !usable {
            crate::d3d6::set_texture(stage as u32, 0);
            continue;
        }
        let Some(m) = bridge::before_gpu_use(ctx, addr, Kind::Texture) else {
            crate::d3d6::set_texture(stage as u32, 0);
            continue;
        };
        if m.format == crate::d3d9::fmt::P8 {
            // A palettized texture is looked up through its own palette (the d3d9 device has
            // one current texture palette).
            let pal = surface_of(addr).and_then(|(a, _)| {
                let dd = crate::ddraw::lock();
                let p_addr = dd.surface(a)?.palette?;
                let p = dd.palettes.get(&p_addr)?;
                let mut e = [[0u8; 4]; 256];
                for (o, x) in e.iter_mut().zip(p.entries.iter()) {
                    *o = [x.peRed, x.peGreen, x.peBlue, 0xff];
                }
                Some(e)
            });
            if let Some(e) = pal {
                crate::d3d9::backend::set_palette(&e);
            }
        }
        crate::d3d6::set_texture(stage as u32, m.key);
        let ck_enabled = stage == 0
            && crate::d3d9::lock()
                .render_states
                .get(RS_COLORKEYENABLE as usize)
                .copied()
                .unwrap_or(0)
                != 0;
        if ck_enabled
            && let Some((key, pf)) = surface_of(addr).and_then(|(a, _)| {
                let dd = crate::ddraw::lock();
                let s = dd.surface(a)?;
                Some((s.src_color_key?, s.desc.ddpfPixelFormat.clone()))
            })
        {
            // Wine: stateblock.c (COLORKEYENABLE with a WINED3D_CKEY_SRC_BLT stage-0 texture)
            // -> the fragment shader discards stage 0's texels in the key's range.
            color_key = float_color_key(&pf, key);
            if color_key.is_none() {
                crate::faked::faked!(
                    "d3dim",
                    "COLORKEYENABLE with a color-keyed P8 (palettized) texture: the keyed texels are drawn (Wine discards them by palette index)"
                );
            }
        }
    }
    crate::d3d9::lock().color_key = color_key;
}

// provenance: wine-informed dlls/wined3d/utils.c wined3d_format_get_float_color_key
/// The colour key of an RGB texture format as the shader's low and high RGBA bounds: each
/// channel's key value, normalized, minus and plus half a step (Wine's slop), so a texel equal
/// to the key in that format falls inside whatever precision the GPU samples it at. A channel
/// the format lacks matches anything. None for a palettized (P8) format, keyed by palette
/// index in Wine (no luminance or FourCC texture reaches here: format_supported refuses them).
pub(crate) fn float_color_key(
    pf: &crate::ddraw::types::DDPIXELFORMAT,
    key: crate::ddraw::ddraw::ColorKey,
) -> Option<[f32; 8]> {
    const DDPF_ALPHAPIXELS: u32 = 0x1;
    const DDPF_RGB: u32 = 0x40;
    if pf.dwFlags & DDPF_RGB == 0 || pf.dwFlags & 0x20 != 0 {
        return None; // not RGB, or DDPF_PALETTEINDEXED8
    }
    let alpha = if pf.dwFlags & DDPF_ALPHAPIXELS != 0 {
        pf.dwRGBAlphaBitMask
    } else {
        0
    };
    let bounds = |mask: u32| {
        if mask == 0 {
            // Wine: INFINITY slop; texels are in [0, 1], so +-2 is as good.
            (-2.0, 2.0)
        } else {
            let shift = mask.trailing_zeros();
            let max = (mask >> shift) as f32;
            let slop = 0.5 / max;
            let v = |k: u32| ((k & mask) >> shift) as f32 / max;
            (v(key.low) - slop, v(key.high) + slop)
        }
    };
    let [r, g, b, a] = [pf.dwRBitMask, pf.dwGBitMask, pf.dwBBitMask, alpha].map(bounds);
    Some([r.0, g.0, b.0, a.0, r.1, g.1, b.1, a.1])
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_DrawPrimitive (LGPL-2.1-or-later)
/// Wine: d3d_device3_DrawPrimitive's setup_lighting + d3d_device7_DrawPrimitive (and the
/// indexed one): `verts` of `fvf` in guest memory.
#[allow(clippy::too_many_arguments)]
fn draw(
    ctx: &mut Context,
    id: u32,
    prim: u32,
    fvf: u32,
    verts: u32,
    count: u32,
    indices: Option<(u32, u32)>,
    flags: u32,
) -> u32 {
    if count == 0 || indices.is_some_and(|(_, n)| n == 0) {
        return D3D_OK;
    }
    let Some(d) = device(id) else {
        return DDERR_INVALIDPARAMS;
    };
    // bind_targets makes this device's state live: D3DRS_LIGHTING is written into it after.
    let Some((_, ds)) = bind_targets(ctx, id) else {
        return D3D_OK;
    };
    let lighting = d.material != 0 && fvf & 0x10 != 0 && flags & DP_DONOTLIGHT == 0;
    if let Some(r) = crate::d3d9::lock()
        .render_states
        .get_mut(RS_LIGHTING as usize)
    {
        *r = lighting as u32;
    }
    bind_textures(ctx, &d);
    crate::d3d6::draw(ctx, prim, fvf, verts, count, indices);
    bridge::after_gpu_write(d.target);
    // The Z-buffer too when the draw wrote depth (D3DRS_ZENABLE and D3DRS_ZWRITEENABLE): a
    // Lock of it then reads GL's depth back (bridge::before_cpu_read). A CPU write to it isn't
    // uploaded (faked! in bridge::before_gpu_use), so a depth-writing draw after one replaces it.
    let writes_z = {
        let st = crate::d3d9::lock();
        let rs = |i: usize| st.render_states.get(i).copied().unwrap_or(0);
        rs(7) != 0 && rs(14) != 0
    };
    if ds != 0 && writes_z {
        crate::d3d6::mark_gl(ds);
    }
    D3D_OK
}

/// Draw `count` vertices of `fvf` at guest address `verts` (execute buffers).
#[allow(clippy::too_many_arguments)]
pub fn draw_guest(
    ctx: &mut Context,
    id: u32,
    prim: u32,
    fvf: u32,
    verts: u32,
    count: u32,
    indices: Option<(u32, u32)>,
    flags: u32,
) -> u32 {
    draw(ctx, id, prim, fvf, verts, count, indices, flags)
}

/// Draw vertices held on the host (Begin/Vertex/End, execute buffers' processed vertices).
#[allow(clippy::too_many_arguments)]
pub fn draw_host(
    ctx: &mut Context,
    id: u32,
    prim: u32,
    fvf: u32,
    verts: &[u8],
    count: u32,
    indices: Option<&[u16]>,
    flags: u32,
) -> u32 {
    // Guest-sized (a garbage strided count can reach MAX_STRIDED_BYTES): a request the heap
    // can't give is DDERR_OUTOFMEMORY, as Wine's wined3d_streaming_buffer_map failing.
    let Some(vlen) = u32::try_from(verts.len()).ok() else {
        return DDERR_OUTOFMEMORY;
    };
    let Some(total) = indices
        .map_or(Some(0u32), |i| u32::try_from(i.len()).ok()?.checked_mul(2))
        .and_then(|ilen| vlen.checked_add(ilen))
    else {
        return DDERR_OUTOFMEMORY;
    };
    let Some(at) = try_heap_alloc(ctx, total.max(4)) else {
        log::warn!(
            "d3dim draw: {total} bytes of vertices and indices: heap full, DDERR_OUTOFMEMORY"
        );
        return DDERR_OUTOFMEMORY;
    };
    crate::guest::write_bytes(&mut ctx.memory, at, verts);
    let idx = indices.map(|i| {
        let bytes: Vec<u8> = i.iter().flat_map(|x| x.to_le_bytes()).collect();
        crate::guest::write_bytes(&mut ctx.memory, at.wrapping_add(vlen), &bytes);
        (at.wrapping_add(vlen), i.len() as u32)
    });
    let hr = draw(ctx, id, prim, fvf, at, count, idx, flags);
    heap_free(ctx, at);
    hr
}

// provenance: wine-port dlls/ddraw/device.c d3d_device7_Clear (LGPL-2.1-or-later)
/// Clear through the device (Wine: d3d_device7_Clear; the viewports' Clear and Clear2 call it):
/// `count` D3DRECTs at `rects`.
#[allow(clippy::too_many_arguments)]
pub fn clear(
    ctx: &mut Context,
    id: u32,
    count: u32,
    rects: u32,
    flags: u32,
    color: u32,
    z: f32,
    stencil: u32,
) -> u32 {
    let count = if rects == 0 { 0 } else { count };
    let r: Vec<[i32; 4]> = (0..count)
        .filter_map(|i| rd_words::<4>(ctx, rects.wrapping_add(16u32.wrapping_mul(i))))
        .map(|w| w.map(|x| x as i32))
        .collect();
    let Some(d) = device(id) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some((_, ds)) = bind_targets(ctx, id) else {
        return D3D_OK;
    };
    let mut st = crate::d3d9::lock();
    let rt = st.render_targets[0];
    crate::d3d9::backend::clear(ctx, &mut st, &r, flags, color, z, stencil);
    drop(st);
    crate::d3d6::mark_gl(rt);
    // D3DCLEAR_ZBUFFER: GL's depth is the Z-buffer's current copy.
    if ds != 0 && flags & 2 != 0 {
        crate::d3d6::mark_gl(ds);
    }
    bridge::after_gpu_write(d.target);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_create (LGPL-2.1-or-later)
/// Wine: d3d_device_create + d3d_device_init.
fn create(
    ctx: &mut Context,
    guid: &[u8; 16],
    target_this: u32,
    version: u32,
    outer: u32,
    ddraw: u32,
) -> Result<u32, u32> {
    let Some((addr, _)) = surface_of(target_this) else {
        return Err(DDERR_INVALIDPARAMS);
    };
    let Some((caps, palettized, has_palette, w, h)) = ({
        let dd = crate::ddraw::lock();
        dd.surface(addr).map(|s| {
            let pf = &s.desc.ddpfPixelFormat;
            (
                s.desc.ddsCaps.dwCaps.bits(),
                pf.dwFlags & DDPF_PALETTEINDEXED8 != 0,
                s.palette.is_some(),
                s.width,
                s.height,
            )
        })
    }) else {
        return Err(DDERR_INVALIDPARAMS);
    };
    if caps & DDSCAPS_3DDEVICE == 0 || caps & DDSCAPS_ZBUFFER != 0 {
        return Err(DDERR_INVALIDCAPS);
    }
    if palettized && !has_palette {
        return Err(DDERR_NOPALETTEATTACHED);
    }
    let hardware = *guid == super::guid("IID_IDirect3DTnLHalDevice")
        || *guid == super::guid("IID_IDirect3DHALDevice");
    if hardware && caps & DDSCAPS_VIDEOMEMORY == 0 {
        return Err(D3DERR_SURFACENOTINVIDMEM);
    }
    // A palettized target (with its palette): a hardware device refuses it; Windows' software
    // (RGB, ramp, MMX) devices take it (ddraw1.c 5034, ddraw2.c 5537 test_rt_caps; Wine
    // refuses both, todo_wine). Its draws and clears are skipped (bind_targets).
    if palettized && hardware {
        return Err(DDERR_INVALIDPIXELFORMAT);
    }
    // The interfaces: the id is IDirect3DDevice's.
    let iface1 = new_iface(
        ctx,
        std::ptr::addr_of_mut!(IDirect3DDevice::VTABLE),
        IDirect3DDevice::EXPORTS,
    )
    .ok_or(DDERR_OUTOFMEMORY)?;
    let iface2 = if version >= 2 {
        let p = new_iface(
            ctx,
            std::ptr::addr_of_mut!(IDirect3DDevice2::VTABLE),
            IDirect3DDevice2::EXPORTS,
        );
        match p {
            Some(p) => p,
            None => {
                heap_free(ctx, iface1);
                return Err(DDERR_OUTOFMEMORY);
            }
        }
    } else {
        0
    };
    let iface3 = if version >= 3 {
        let p = new_iface(
            ctx,
            std::ptr::addr_of_mut!(IDirect3DDevice3::VTABLE),
            IDirect3DDevice3::EXPORTS,
        );
        match p {
            Some(p) => p,
            None => {
                heap_free(ctx, iface2);
                heap_free(ctx, iface1);
                return Err(DDERR_OUTOFMEMORY);
            }
        }
    } else {
        0
    };
    let id = iface1;
    crate::d3d6::ensure_device(ctx, w, h);
    let ds = find_depth(addr);
    let d = Device {
        version,
        ddraw,
        iface1,
        iface2,
        iface3,
        refs: 1,
        outer,
        target: addr,
        rt_iface: target_this,
        target_ds: ds,
        hardware,
        legacy_projection: IDENTITY,
        legacy_clipspace: IDENTITY,
        ..Default::default()
    };
    // The live state's owner keeps its own (parked) from here: the new device's is set up next.
    crate::d3dim::devstate::park_for_new(id);
    // Wine: dlls/ddraw/main.c DDRAW_Create: WINED3D_LEGACY_FFP_LIGHTING unless the DirectDraw
    // object was made as IDirectDraw7 (DirectDrawCreateEx).
    crate::d3d9::lock().legacy_lighting = !crate::ddraw::ddraw::current_created_as_v7();
    {
        let mut st = lock();
        st.devices.insert(id, d);
        st.objs.insert(iface1, Obj::Device(id, 1));
        if iface2 != 0 {
            st.objs.insert(iface2, Obj::Device(id, 2));
        }
        if iface3 != 0 {
            st.objs.insert(iface3, Obj::Device(id, 3));
        }
    }
    if version != 1 {
        surface_addref(target_this);
    }
    // A fresh state block (Wine: wined3d_stateblock_create(WINED3D_SBT_PRIMARY)), the viewport
    // the render target's size (device_reset_viewport_state).
    {
        let mut st = crate::d3d9::lock();
        crate::d3d9::reset_states(&mut st, ds != 0, w, h);
        st.viewport = [0, 0, w, h, 0f32.to_bits(), 1f32.to_bits()];
        st.textures.clear();
        let mut set = |rs: u32, v: u32| {
            if let Some(r) = st.render_states.get_mut(rs as usize) {
                *r = v;
            }
        };
        set(RS_ZENABLE, (ds != 0) as u32);
        if version == 1 {
            // "Color keying is initially enabled for version 1 devices."
            set(RS_COLORKEYENABLE, 1);
        } else if version == 2 {
            set(RS_SPECULARENABLE, 1);
        }
        set(RS_NORMALIZENORMALS, 1);
    }
    set_render_state(ctx, id, RS_TEXTUREMAPBLEND, TBLEND_MODULATE);
    bind_targets(ctx, id);
    log::info!(
        "d3dim: Direct3D {} device on {addr:#x} ({w}x{h}, Z {ds:#x}, {})",
        match version {
            1 => 3,
            2 => 5,
            _ => 6,
        },
        if hardware { "HAL" } else { "emulation" }
    );
    Ok(id)
}

// provenance: wine-port dlls/ddraw/device.c ddraw_surface7_QueryInterface (LGPL-2.1-or-later)
/// Surface QueryInterface with a device GUID (Wine: ddraw_surface7_QueryInterface): the
/// surface's version 1 device (made on first use, aggregated by the surface) with a reference.
pub fn create_v1(ctx: &mut Context, this: u32, guid: &[u8; 16], out: u32) -> u32 {
    let Some((addr, _)) = surface_of(this) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    let have = lock().surface_device.get(&addr).copied();
    let id = match have {
        Some(id) => id,
        None => {
            // The outer unknown is the surface's IDirectDrawSurface.
            let Some(outer) = surface_iface(ctx, addr, SurfIface::V1) else {
                out_ptr(ctx, out, 0);
                return E_NOINTERFACE;
            };
            match create(ctx, guid, outer, 1, outer, 0) {
                Ok(id) => {
                    lock().surface_device.insert(addr, id);
                    id
                }
                Err(hr) => {
                    out_ptr(ctx, out, 0);
                    return hr;
                }
            }
        }
    };
    let iface1 = device(id).map_or(0, |d| d.iface1);
    addref(iface1);
    out_ptr(ctx, out, iface1);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d2_CreateDevice (LGPL-2.1-or-later)
/// IDirect3D2::CreateDevice (Wine: d3d2_CreateDevice).
pub fn create_v2(ctx: &mut Context, guid: &[u8; 16], surface: u32, out: u32, ddraw: u32) -> u32 {
    match create(ctx, guid, surface, 2, 0, ddraw) {
        Ok(id) => {
            let p = device(id).map_or(0, |d| d.iface2);
            out_ptr(ctx, out, p);
            D3D_OK
        }
        Err(hr) => {
            out_ptr(ctx, out, 0);
            hr
        }
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c d3d3_CreateDevice (LGPL-2.1-or-later)
/// IDirect3D3::CreateDevice (Wine: d3d3_CreateDevice -> d3d_device_create(version 3)): the
/// device's IDirect3DDevice3, the out pointer NULL on failure.
pub fn create_v3(ctx: &mut Context, guid: &[u8; 16], surface: u32, out: u32, ddraw: u32) -> u32 {
    match create(ctx, guid, surface, 3, 0, ddraw) {
        Ok(id) => {
            let p = device(id).map_or(0, |d| d.iface3);
            out_ptr(ctx, out, p);
            D3D_OK
        }
        Err(hr) => {
            out_ptr(ctx, out, 0);
            hr
        }
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device (LGPL-2.1-or-later)
/// Wine: d3d_device{1,2}_AddRef -> IUnknown_AddRef(outer_unknown): the surface's count for a
/// version 1 device, the device's own otherwise.
fn addref(this: u32) -> u32 {
    let Some(id) = dev_of(this) else { return 0 };
    let Some(d) = device(id) else { return 0 };
    if d.outer != 0 {
        return surface_addref(d.outer);
    }
    let mut st = lock();
    let Some(d) = st.devices.get_mut(&id) else {
        return 0;
    };
    d.refs = d.refs.saturating_add(1);
    d.refs
}

fn release(ctx: &mut Context, this: u32) -> u32 {
    let Some(id) = dev_of(this) else { return 0 };
    let Some(d) = device(id) else { return 0 };
    if d.outer != 0 {
        return release_surface(ctx, d.outer);
    }
    let left = {
        let mut st = lock();
        let Some(d) = st.devices.get_mut(&id) else {
            return 0;
        };
        d.refs = d.refs.saturating_sub(1);
        d.refs
    };
    if left == 0 {
        destroy(ctx, id);
    }
    left
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_inner_Release (LGPL-2.1-or-later)
/// Wine: d3d_device_inner_Release at 0: viewports deleted, the render target released (version
/// 2+), the interfaces freed.
fn destroy(ctx: &mut Context, id: u32) {
    let Some(d) = device(id) else { return };
    for vp in d.viewports.clone() {
        delete_viewport(ctx, id, vp);
    }
    {
        let mut st = lock();
        st.devices.remove(&id);
        st.objs.remove(&d.iface1);
        st.objs.remove(&d.iface2);
        st.objs.remove(&d.iface3);
        st.surface_device.retain(|_, v| *v != id);
        if st.applied == id {
            st.applied = 0;
        }
    }
    crate::d3dim::devstate::forget(id);
    if d.version != 1 && d.rt_iface != 0 {
        release_surface(ctx, d.rt_iface);
    }
    for p in [d.iface1, d.iface2, d.iface3] {
        if p != 0 {
            heap_free(ctx, p);
        }
    }
}

// provenance: wine-port dlls/ddraw/device.c ddraw_surface_cleanup (LGPL-2.1-or-later)
/// A version 1 device's surface died: the device goes with it (Wine: ddraw_surface_cleanup
/// releases surface->device1's inner unknown).
pub fn surface_released(ctx: &mut Context, addr: u32) {
    let id = lock().surface_device.remove(&addr);
    if let Some(id) = id {
        destroy(ctx, id);
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device_inner_QueryInterface (LGPL-2.1-or-later)
/// Wine: d3d_device_inner_QueryInterface: IUnknown answers IDirect3DDevice7 (this module has no
/// IDirect3DDevice7: answered with the version's own interface, logged as faked);
/// IDirect3DDevice3 for version 3 only; IDirect3DDevice2 for version 2+; IDirect3DDevice.
fn qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
    let Some(id) = dev_of(this) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    let Some(d) = device(id) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    if d.outer != 0 {
        // Aggregated: the surface's QueryInterface (Wine: IUnknown_QueryInterface(outer)).
        return crate::ddraw::ddraw::surface_query_interface(ctx, d.outer, riid, out) as u32;
    }
    if riid == 0 {
        out_ptr(ctx, out, 0);
        return DDERR_INVALIDPARAMS;
    }
    let p = match guid_name_at(ctx, riid) {
        Some("IID_IUnknown") if d.version >= 3 => {
            crate::faked::faked!(
                "d3dim",
                "IDirect3DDevice3::QueryInterface(IID_IUnknown) answers IDirect3DDevice3 (Wine: IDirect3DDevice7)"
            );
            d.iface3
        }
        Some("IID_IUnknown") => {
            crate::faked::faked!(
                "d3dim",
                "IDirect3DDevice2::QueryInterface(IID_IUnknown) answers IDirect3DDevice2 (Wine: IDirect3DDevice7)"
            );
            d.iface2
        }
        Some("IID_IDirect3DDevice3") if d.version == 3 => d.iface3,
        Some("IID_IDirect3DDevice2") if d.version >= 2 => d.iface2,
        Some("IID_IDirect3DDevice") => d.iface1,
        _ => 0,
    };
    if p == 0 {
        crate::faked::qi_refused(&ctx.memory, "d3dim", "IDirect3DDevice", riid);
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    }
    addref(p);
    out_ptr(ctx, out, p);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetCaps (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetCaps: both descriptions by their dwSize (V1, V2 or V3 sizes only).
fn get_caps(ctx: &mut Context, hw: u32, hel: u32) -> u32 {
    let Some(hs) = (hw != 0).then(|| rd(ctx, hw)).flatten() else {
        return DDERR_INVALIDPARAMS;
    };
    if !super::caps::desc_size_ok(hs) {
        return DDERR_INVALIDPARAMS;
    }
    let Some(ls) = (hel != 0).then(|| rd(ctx, hel)).flatten() else {
        return DDERR_INVALIDPARAMS;
    };
    if !super::caps::desc_size_ok(ls) {
        return DDERR_INVALIDPARAMS;
    }
    let d = super::caps::device_desc(ctx);
    // DD_STRUCT_COPY_BYSIZE: dwSize bytes, dwSize kept.
    let mut copy = |at: u32, size: u32| {
        let mut x = d;
        x[0] = size;
        wr_by_size(ctx, at, &x, size);
    };
    copy(hw, hs);
    copy(hel, ls);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device2_SwapTextureHandles (LGPL-2.1-or-later)
/// Wine: d3d_device2_SwapTextureHandles: both surfaces need a handle (E_INVALIDARG); the
/// bound texture handle is set again when it was one of them.
fn swap_texture_handles(ctx: &mut Context, id: u32, t1: u32, t2: u32) -> u32 {
    let (Some(a), Some(b)) = (
        super::texture::surface_of_texture(t1),
        super::texture::surface_of_texture(t2),
    ) else {
        return E_INVALIDARG;
    };
    if super::texture::handle_of(a) == 0 || super::texture::handle_of(b) == 0 {
        return E_INVALIDARG;
    }
    let h = get_render_state(id, RS_TEXTUREHANDLE);
    super::texture::swap_handles(a, b);
    if h == super::texture::handle_of(a) || h == super::texture::handle_of(b) {
        return set_render_state(ctx, id, RS_TEXTUREHANDLE, h);
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetStats (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetStats: zeros (a FIXME stub in Wine too).
fn get_stats(ctx: &mut Context, stats: u32) -> u32 {
    if stats == 0 {
        return DDERR_INVALIDPARAMS;
    }
    crate::faked::faked!(
        "d3dim",
        "IDirect3DDevice::GetStats: all counts 0 (a stub in Wine too)"
    );
    // D3DSTATS { dwSize, dwTrianglesDrawn, dwLinesDrawn, dwPointsDrawn, dwSpansDrawn,
    // dwVerticesProcessed }: dwSize kept.
    wr_words(ctx, stats.wrapping_add(4), &[0; 5]);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_AddViewport (LGPL-2.1-or-later)
/// Wine: d3d_device3_AddViewport: the viewport takes the device; a reference is added.
fn add_viewport(id: u32, vp: u32) -> u32 {
    if !super::viewport::is_viewport(vp) {
        return DDERR_INVALIDPARAMS;
    }
    super::viewport::addref(vp);
    let mut st = lock();
    if let Some(d) = st.devices.get_mut(&id) {
        d.viewports.insert(0, vp);
    }
    if let Some(v) = st.viewports.get_mut(&vp) {
        v.active_device = id;
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_DeleteViewport (LGPL-2.1-or-later)
/// Wine: d3d_device3_DeleteViewport.
fn delete_viewport(ctx: &mut Context, id: u32, vp: u32) -> u32 {
    if vp == 0 || !super::viewport::is_viewport(vp) {
        return DDERR_INVALIDPARAMS;
    }
    let was_current = {
        let mut st = lock();
        if st.viewports.get(&vp).is_none_or(|v| v.active_device != id) {
            return DDERR_INVALIDPARAMS;
        }
        let cur = st
            .devices
            .get(&id)
            .is_some_and(|d| d.current_viewport == vp);
        if cur {
            super::viewport::deactivate(&mut st, vp);
            if let Some(d) = st.devices.get_mut(&id) {
                d.current_viewport = 0;
            }
        }
        if let Some(v) = st.viewports.get_mut(&vp) {
            v.active_device = 0;
        }
        if let Some(d) = st.devices.get_mut(&id) {
            d.viewports.retain(|&x| x != vp);
        }
        cur
    };
    if was_current {
        super::viewport::release(ctx, vp);
    }
    super::viewport::release(ctx, vp);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_NextViewport (LGPL-2.1-or-later)
/// Wine: d3d_device3_NextViewport: D3DNEXT_NEXT 1, HEAD 2, TAIL 4; no reference added.
fn next_viewport(ctx: &mut Context, id: u32, vp: u32, out: u32, flags: u32) -> u32 {
    if vp == 0 {
        out_ptr(ctx, out, 0);
        return DDERR_INVALIDPARAMS;
    }
    let list = device(id).map(|d| d.viewports).unwrap_or_default();
    let next = match flags {
        1 => list
            .iter()
            .position(|&v| v == vp)
            .and_then(|i| list.get(i.saturating_add(1)).copied()),
        2 => list.first().copied(),
        4 => list.last().copied(),
        _ => {
            out_ptr(ctx, out, 0);
            return DDERR_INVALIDPARAMS;
        }
    };
    out_ptr(ctx, out, next.unwrap_or(0));
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device (LGPL-2.1-or-later)
/// Wine: d3d_device{1,2,3}_GetDirect3D: the device's DirectDraw object's IDirect3D (1),
/// IDirect3D2 (2) or IDirect3D3 (3).
fn get_direct3d(ctx: &mut Context, id: u32, out: u32, version: u32) -> u32 {
    if out == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let dd = device(id).map_or(0, |d| d.ddraw);
    super::d3d::query(ctx, version, dd, out)
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_SetCurrentViewport (LGPL-2.1-or-later)
/// Wine: d3d_device3_SetCurrentViewport.
fn set_current_viewport(ctx: &mut Context, id: u32, vp: u32) -> u32 {
    if vp == 0 || !super::viewport::is_viewport(vp) {
        return DDERR_INVALIDPARAMS;
    }
    let old = {
        let st = lock();
        let Some(d) = st.devices.get(&id) else {
            return DDERR_INVALIDPARAMS;
        };
        if d.current_viewport == vp {
            return D3D_OK;
        }
        if st.viewports.get(&vp).is_none_or(|v| v.active_device != id) {
            return DDERR_INVALIDPARAMS;
        }
        d.current_viewport
    };
    super::viewport::addref(vp);
    if old != 0 {
        super::viewport::deactivate(&mut lock(), old);
        super::viewport::release(ctx, old);
    }
    let mut st = lock();
    if let Some(d) = st.devices.get_mut(&id) {
        d.current_viewport = vp;
    }
    super::viewport::activate(&mut st, vp, false);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetCurrentViewport (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetCurrentViewport: a reference added.
fn get_current_viewport(ctx: &mut Context, id: u32, out: u32) -> u32 {
    let cur = device(id).map_or(0, |d| d.current_viewport);
    if cur == 0 {
        return D3DERR_NOCURRENTVIEWPORT;
    }
    super::viewport::addref(cur);
    out_ptr(ctx, out, cur);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device2_SetRenderTarget (LGPL-2.1-or-later)
/// Wine: d3d_device2_SetRenderTarget + d3d_device_set_render_target.
///
/// Version 3 (Wine: d3d_device3_SetRenderTarget) differs in one place: a depth buffer given as
/// the target is kept with a reference added; version 2's isn't referenced.
fn set_render_target(ctx: &mut Context, id: u32, target: u32, version: u32) -> u32 {
    let Some(d) = device(id) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some((addr, _)) = surface_of(target) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some((caps, bad_palette)) = ({
        let dd = crate::ddraw::lock();
        dd.surface(addr).map(|s| {
            let pal =
                s.desc.ddpfPixelFormat.dwFlags & DDPF_PALETTEINDEXED8 != 0 && s.palette.is_none();
            (s.desc.ddsCaps.dwCaps.bits(), pal)
        })
    }) else {
        return DDERR_INVALIDPARAMS;
    };
    if bad_palette || caps & DDSCAPS_3DDEVICE == 0 {
        return DDERR_INVALIDCAPS;
    }
    let swap_rt = |ctx: &mut Context, target_addr: u32, ds: u32| {
        surface_addref(target);
        if d.rt_iface != 0 {
            release_surface(ctx, d.rt_iface);
        }
        if let Some(x) = lock().devices.get_mut(&id) {
            x.rt_iface = target;
            x.target = target_addr;
            x.target_ds = ds;
        }
    };
    if caps & DDSCAPS_ZBUFFER != 0 {
        // Wine keeps the depth buffer as rt_iface, target NULL: referenced by version 3
        // (d3d_device3_SetRenderTarget), not by version 2.
        if version >= 3 {
            surface_addref(target);
        }
        if d.rt_iface != 0 {
            release_surface(ctx, d.rt_iface);
        }
        if let Some(x) = lock().devices.get_mut(&id) {
            x.rt_iface = target;
            x.target = 0;
            x.target_ds = 0;
        }
        return DDERR_INVALIDPIXELFORMAT;
    }
    if d.hardware && caps & DDSCAPS_VIDEOMEMORY == 0 {
        swap_rt(ctx, 0, 0);
        return D3D_OK;
    }
    if d.rt_iface == target {
        return D3D_OK;
    }
    swap_rt(ctx, addr, find_depth(addr));
    bind_targets(ctx, id);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device2_GetRenderTarget (LGPL-2.1-or-later)
/// Wine: d3d_device2_GetRenderTarget: the render target's IDirectDrawSurface (`iface`; version
/// 3's IDirectDrawSurface4, d3d_device3_GetRenderTarget), a reference added.
fn get_render_target(ctx: &mut Context, id: u32, out: u32, iface: SurfIface) -> u32 {
    if out == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let rt = device(id).map_or(0, |d| d.rt_iface);
    let Some((addr, _)) = surface_of(rt) else {
        out_ptr(ctx, out, 0);
        return DDERR_INVALIDPARAMS;
    };
    let Some(p) = surface_iface(ctx, addr, iface) else {
        return E_NOINTERFACE;
    };
    surface_addref(p);
    out_ptr(ctx, out, p);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_SetRenderState (LGPL-2.1-or-later)
/// Wine: d3d_device3_SetRenderState (with d3d_device7_SetRenderState for the rest).
pub fn set_render_state(ctx: &mut Context, id: u32, state: u32, value: u32) -> u32 {
    let _ = ctx;
    if state >= OVERRIDE_BIAS {
        return DDERR_INVALIDPARAMS;
    }
    match state {
        RS_TEXTUREHANDLE => {
            if value == 0 {
                if let Some(d) = lock().devices.get_mut(&id) {
                    d.textures[0] = 0;
                    d.texture_handle = 0;
                }
                crate::d3d9::lock().textures.remove(&0);
                fixup_texture_alpha_op(id);
                return D3D_OK;
            }
            let Some(addr) = super::texture::by_handle(value) else {
                return DDERR_INVALIDPARAMS;
            };
            if let Some(d) = lock().devices.get_mut(&id) {
                d.textures[0] = addr;
                d.texture_handle = value;
            }
            fixup_texture_alpha_op(id);
            D3D_OK
        }
        RS_TEXTUREMAPBLEND => {
            let same = device(id).is_some_and(|d| d.texture_map_blend == value);
            if same {
                return D3D_OK;
            }
            if let Some(d) = lock().devices.get_mut(&id) {
                d.legacy_blending = true;
                d.texture_map_blend = value;
            }
            // d3d6's TEXTUREMAPBLEND is Wine's d3d_device3_SetRenderState arm (stage 0's states,
            // and the MODULATE alpha fixup at each texture change).
            crate::d3d6::map_blend(value);
            fixup_texture_alpha_op(id);
            D3D_OK
        }
        RS_LIGHTING | RS_NORMALIZENORMALS | RS_LOCALVIEWER => D3D_OK,
        RS_BORDERCOLOR => 0x8000_4001, // E_NOTIMPL, as Wine
        s if (RS_STIPPLEPATTERN00..=RS_STIPPLEPATTERN31).contains(&s) => 0x8000_4001,
        _ => {
            crate::d3d6::set_render_state(state, value);
            D3D_OK
        }
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetRenderState (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetRenderState.
fn get_render_state(id: u32, state: u32) -> u32 {
    match state {
        RS_TEXTUREHANDLE => {
            let addr = device(id).map_or(0, |d| d.textures[0]);
            if addr == 0 {
                0
            } else {
                super::texture::handle_of(addr)
            }
        }
        RS_TEXTUREMAPBLEND => device(id).map_or(0, |d| d.texture_map_blend),
        RS_LIGHTING | RS_NORMALIZENORMALS | RS_LOCALVIEWER => 0xffff_ffff,
        _ => crate::d3d6::render_state(state),
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_SetLightState (LGPL-2.1-or-later)
/// D3DLIGHTSTATE_ -> D3DRENDERSTATE_ (Wine: d3d_device3_SetLightState's table).
fn light_render_state(state: u32) -> Option<u32> {
    match state {
        2 => Some(139), // AMBIENT
        4 => Some(140), // FOGVERTEXMODE
        5 => Some(36),  // FOGSTART
        6 => Some(37),  // FOGEND
        7 => Some(38),  // FOGDENSITY
        8 => Some(141), // COLORVERTEX
        _ => None,
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_SetLightState (LGPL-2.1-or-later)
/// Wine: d3d_device3_SetLightState.
fn set_light_state(ctx: &mut Context, id: u32, state: u32, value: u32) -> u32 {
    if state == 0 || state > 8 {
        return DDERR_INVALIDPARAMS;
    }
    match state {
        1 => {
            // MATERIAL: activated now (material_activate copies it).
            if value != 0 {
                let Some(m) = super::material::by_handle(value) else {
                    return DDERR_INVALIDPARAMS;
                };
                let mut mat = [0f32; 17];
                for (o, w) in mat.iter_mut().zip(m.iter().skip(1)) {
                    *o = f32::from_bits(*w);
                }
                crate::d3d9::lock().material = mat;
            }
            if let Some(d) = lock().devices.get_mut(&id) {
                d.material = value;
            }
            D3D_OK
        }
        3 => match value {
            D3DCOLOR_MONO | D3DCOLOR_RGB => D3D_OK,
            _ => DDERR_INVALIDPARAMS,
        },
        s => match light_render_state(s) {
            Some(rs) => set_render_state(ctx, id, rs, value),
            None => DDERR_INVALIDPARAMS,
        },
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetLightState (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetLightState.
fn get_light_state(ctx: &mut Context, id: u32, state: u32, out: u32) -> u32 {
    if state == 0 || state > 8 || out == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let v = match state {
        1 => device(id).map_or(0, |d| d.material),
        3 => D3DCOLOR_RGB,
        s => match light_render_state(s) {
            Some(rs) => get_render_state(id, rs),
            None => return DDERR_INVALIDPARAMS,
        },
    };
    out_ptr(ctx, out, v);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_SetTransform (LGPL-2.1-or-later)
/// Wine: d3d_device3_SetTransform: the projection is kept (legacy_projection) and set with the
/// viewport's clip-space transform on top.
fn set_transform(ctx: &mut Context, id: u32, state: u32, matrix: u32) -> u32 {
    if matrix == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let Some(m) = read_matrix(ctx, matrix) else {
        crate::guest::bad_pointer("IDirect3DDevice2::SetTransform", matrix);
        return DDERR_INVALIDPARAMS;
    };
    if state == 3 {
        let mut st = lock();
        let Some(d) = st.devices.get_mut(&id) else {
            return DDERR_INVALIDPARAMS;
        };
        let proj = multiply_matrix(&d.legacy_clipspace, &m);
        d.legacy_projection = m;
        set_transform9(TS_PROJECTION, &proj);
        return D3D_OK;
    }
    set_transform9(transform_state(state), &m);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetTransform (LGPL-2.1-or-later)
/// Wine: d3d_device3_GetTransform.
fn get_transform(ctx: &mut Context, id: u32, state: u32, matrix: u32) -> u32 {
    if matrix == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let m = if state == 3 {
        device(id).map_or(IDENTITY, |d| d.legacy_projection)
    } else {
        transform9(transform_state(state))
    };
    write_matrix(ctx, matrix, &m);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_MultiplyTransform (LGPL-2.1-or-later)
/// Wine: d3d_device3_MultiplyTransform (and wined3d_stateblock_multiply_transform: the matrix
/// times the current one).
fn multiply_transform(ctx: &mut Context, id: u32, state: u32, matrix: u32) -> u32 {
    let Some(m) = read_matrix(ctx, matrix) else {
        crate::guest::bad_pointer("IDirect3DDevice2::MultiplyTransform", matrix);
        return DDERR_INVALIDPARAMS;
    };
    if state == 3 {
        let mut st = lock();
        let Some(d) = st.devices.get_mut(&id) else {
            return DDERR_INVALIDPARAMS;
        };
        let tmp = multiply_matrix(&d.legacy_projection, &m);
        let proj = multiply_matrix(&d.legacy_clipspace, &tmp);
        d.legacy_projection = tmp;
        set_transform9(TS_PROJECTION, &proj);
        return D3D_OK;
    }
    let s = transform_state(state);
    // wined3d: multiply_matrix(&new, mat, &old) -> mat x old in D3D terms.
    let new = multiply_matrix(&transform9(s), &m);
    set_transform9(s, &new);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device7_BeginScene (LGPL-2.1-or-later)
/// Wine: d3d_device7_BeginScene / EndScene.
fn begin_scene(id: u32) -> u32 {
    let mut st = lock();
    let Some(d) = st.devices.get_mut(&id) else {
        return DDERR_INVALIDPARAMS;
    };
    if d.in_scene {
        return D3DERR_SCENE_IN_SCENE;
    }
    d.in_scene = true;
    D3D_OK
}

fn end_scene(id: u32) -> u32 {
    let mut st = lock();
    let Some(d) = st.devices.get_mut(&id) else {
        return DDERR_INVALIDPARAMS;
    };
    if !d.in_scene {
        return D3DERR_SCENE_NOT_IN_SCENE;
    }
    d.in_scene = false;
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device7_GetClipStatus (LGPL-2.1-or-later)
/// Wine: d3d_device7_GetClipStatus: the viewport as the 2D extents, flags EXTENTS2 (a stub in
/// Wine; SetClipStatus too: kept but not used).
fn get_clip_status(ctx: &mut Context, out: u32) -> u32 {
    if out == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let vp = crate::d3d9::lock().viewport;
    let f = |v: u32| (v as f32).to_bits();
    wr_words(
        ctx,
        out,
        &[
            2,
            0,
            f(vp[0]),
            f(vp[0].wrapping_add(vp[2])),
            f(vp[1]),
            f(vp[1].wrapping_add(vp[3])),
            0f32.to_bits(),
            0f32.to_bits(),
        ],
    );
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device2_Begin (LGPL-2.1-or-later)
/// Wine: d3d_device2_Begin -> d3d_device3_Begin.
fn begin(id: u32, prim: u32, vertex_type: u32, flags: u32) -> u32 {
    let Some(fvf) = fvf_of_vertex_type(vertex_type) else {
        return DDERR_INVALIDPARAMS;
    };
    begin_fvf(id, prim, vertex_type, fvf, flags)
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_Begin (LGPL-2.1-or-later)
/// Wine: d3d_device3_Begin: the primitive, its FVF (not checked) and its vertex size.
fn begin_fvf(id: u32, prim: u32, vertex_type: u32, fvf: u32, flags: u32) -> u32 {
    let (_, stride) = crate::d3d9::backend::fvf_elements(fvf);
    if let Some(d) = lock().devices.get_mut(&id) {
        d.begin = Some(Begin {
            prim,
            vertex_type,
            fvf,
            stride,
            flags,
            ..Default::default()
        });
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_Vertex (LGPL-2.1-or-later)
/// Wine: d3d_device3_Vertex: one vertex of the open primitive copied.
fn vertex(ctx: &mut Context, id: u32, v: u32) -> u32 {
    if v == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let stride = device(id).and_then(|d| d.begin).map_or(0, |b| b.stride);
    let Some(bytes) = crate::guest::bytes(&ctx.memory, v, stride as usize).map(|b| b.to_vec())
    else {
        crate::guest::bad_pointer("IDirect3DDevice2::Vertex", v);
        return DDERR_INVALIDPARAMS;
    };
    if let Some(b) = lock().devices.get_mut(&id).and_then(|d| d.begin.as_mut()) {
        b.vertices.extend_from_slice(&bytes);
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_End (LGPL-2.1-or-later)
/// Wine: d3d_device3_End: DrawPrimitive of what Vertex gave (the open primitive stays as in
/// Wine, its vertices dropped at the next Begin).
fn end(ctx: &mut Context, id: u32) -> u32 {
    let Some(b) = device(id).and_then(|d| d.begin) else {
        return D3D_OK;
    };
    let count = if b.stride == 0 {
        0
    } else {
        (b.vertices.len() as u32).checked_div(b.stride).unwrap_or(0)
    };
    draw_host(ctx, id, b.prim, b.fvf, &b.vertices, count, None, b.flags)
}

/// IDirect3DDevice2 (Direct3D 5): 33 methods.
pub mod IDirect3DDevice2 {
    use super::*;

    com_methods!(
        "IDirect3DDevice2",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetCaps",
            "SwapTextureHandles",
            "GetStats",
            "AddViewport",
            "DeleteViewport",
            "NextViewport",
            "EnumTextureFormats",
            "BeginScene",
            "EndScene",
            "GetDirect3D",
            "SetCurrentViewport",
            "GetCurrentViewport",
            "SetRenderTarget",
            "GetRenderTarget",
            "Begin",
            "BeginIndexed",
            "Vertex",
            "Index",
            "End",
            "GetRenderState",
            "SetRenderState",
            "GetLightState",
            "SetLightState",
            "SetTransform",
            "GetTransform",
            "MultiplyTransform",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "SetClipStatus",
            "GetClipStatus",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    fn id(this: u32) -> u32 {
        // Each method acts on its own device's state (Wine: a state block per device).
        crate::d3dim::devstate::use_state_of(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice2::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice2::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice2::Release");
        release(ctx, this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetCaps.
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, hw: u32, hel: u32) -> u32 {
        note("IDirect3DDevice2::GetCaps");
        get_caps(ctx, hw, hel)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SwapTextureHandles.
    #[win32_derive::dllexport]
    pub fn SwapTextureHandles(ctx: &mut Context, this: u32, t1: u32, t2: u32) -> u32 {
        note("IDirect3DDevice2::SwapTextureHandles");
        swap_texture_handles(ctx, id(this), t1, t2)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetStats.
    #[win32_derive::dllexport]
    pub fn GetStats(ctx: &mut Context, _this: u32, stats: u32) -> u32 {
        note("IDirect3DDevice2::GetStats");
        get_stats(ctx, stats)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_AddViewport.
    #[win32_derive::dllexport]
    pub fn AddViewport(_ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice2::AddViewport");
        add_viewport(id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_DeleteViewport.
    #[win32_derive::dllexport]
    pub fn DeleteViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice2::DeleteViewport");
        delete_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_NextViewport.
    #[win32_derive::dllexport]
    pub fn NextViewport(ctx: &mut Context, this: u32, viewport: u32, next: u32, flags: u32) -> u32 {
        note("IDirect3DDevice2::NextViewport");
        next_viewport(ctx, id(this), viewport, next, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device2_EnumTextureFormats (LGPL-2.1-or-later)
    /// Wine: d3d_device2_EnumTextureFormats.
    #[win32_derive::dllexport]
    pub fn EnumTextureFormats(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3DDevice2::EnumTextureFormats");
        super::caps::enum_texture_formats(ctx, cb, context)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_BeginScene.
    #[win32_derive::dllexport]
    pub fn BeginScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice2::BeginScene");
        begin_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_EndScene.
    #[win32_derive::dllexport]
    pub fn EndScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice2::EndScene");
        end_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetDirect3D.
    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, this: u32, d3d: u32) -> u32 {
        note("IDirect3DDevice2::GetDirect3D");
        get_direct3d(ctx, dev_of(this).unwrap_or(0), d3d, 2)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SetCurrentViewport.
    #[win32_derive::dllexport]
    pub fn SetCurrentViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice2::SetCurrentViewport");
        set_current_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetCurrentViewport.
    #[win32_derive::dllexport]
    pub fn GetCurrentViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice2::GetCurrentViewport");
        get_current_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SetRenderTarget.
    #[win32_derive::dllexport]
    pub fn SetRenderTarget(ctx: &mut Context, this: u32, surface: u32, _flags: u32) -> u32 {
        note("IDirect3DDevice2::SetRenderTarget");
        set_render_target(ctx, id(this), surface, 2)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetRenderTarget.
    #[win32_derive::dllexport]
    pub fn GetRenderTarget(ctx: &mut Context, this: u32, surface: u32) -> u32 {
        note("IDirect3DDevice2::GetRenderTarget");
        get_render_target(ctx, id(this), surface, SurfIface::V1)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_Begin.
    #[win32_derive::dllexport]
    pub fn Begin(_ctx: &mut Context, this: u32, prim: u32, vertex_type: u32, flags: u32) -> u32 {
        note("IDirect3DDevice2::Begin");
        begin(id(this), prim, vertex_type, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_BeginIndexed (LGPL-2.1-or-later)
    /// Wine: d3d_device3_BeginIndexed: a FIXME stub answering D3D_OK (after checking the vertex
    /// type).
    #[win32_derive::dllexport]
    pub fn BeginIndexed(
        _ctx: &mut Context,
        this: u32,
        _prim: u32,
        vertex_type: u32,
        _vertices: u32,
        _count: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DDevice2::BeginIndexed");
        let _ = id(this);
        if fvf_of_vertex_type(vertex_type).is_none() {
            return DDERR_INVALIDPARAMS;
        }
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice2::BeginIndexed: nothing is drawn (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_Vertex.
    #[win32_derive::dllexport]
    pub fn Vertex(ctx: &mut Context, this: u32, vertex: u32) -> u32 {
        note("IDirect3DDevice2::Vertex");
        super::vertex(ctx, id(this), vertex)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_Index (LGPL-2.1-or-later)
    /// Wine: d3d_device3_Index: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn Index(_ctx: &mut Context, this: u32, _index: u32) -> u32 {
        note("IDirect3DDevice2::Index");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice2::Index: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_End.
    #[win32_derive::dllexport]
    pub fn End(ctx: &mut Context, this: u32, _flags: u32) -> u32 {
        note("IDirect3DDevice2::End");
        end(ctx, id(this))
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device2_GetRenderState (LGPL-2.1-or-later)
    /// Wine: d3d_device2_GetRenderState -> d3d_device3_GetRenderState.
    #[win32_derive::dllexport]
    pub fn GetRenderState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice2::GetRenderState");
        if value == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let v = get_render_state(id(this), state);
        out_ptr(ctx, value, v);
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SetRenderState.
    #[win32_derive::dllexport]
    pub fn SetRenderState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice2::SetRenderState");
        set_render_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetLightState.
    #[win32_derive::dllexport]
    pub fn GetLightState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice2::GetLightState");
        get_light_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SetLightState.
    #[win32_derive::dllexport]
    pub fn SetLightState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice2::SetLightState");
        set_light_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_SetTransform.
    #[win32_derive::dllexport]
    pub fn SetTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice2::SetTransform");
        set_transform(ctx, id(this), state, matrix)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetTransform.
    #[win32_derive::dllexport]
    pub fn GetTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice2::GetTransform");
        get_transform(ctx, id(this), state, matrix)
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_MultiplyTransform.
    #[win32_derive::dllexport]
    pub fn MultiplyTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice2::MultiplyTransform");
        multiply_transform(ctx, id(this), state, matrix)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device2_DrawPrimitive (LGPL-2.1-or-later)
    /// Wine: d3d_device2_DrawPrimitive.
    #[win32_derive::dllexport]
    pub fn DrawPrimitive(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        vertex_type: u32,
        vertices: u32,
        count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice2::DrawPrimitive");
        let Some(fvf) = fvf_of_vertex_type(vertex_type) else {
            return DDERR_INVALIDPARAMS;
        };
        draw(ctx, id(this), prim, fvf, vertices, count, None, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device2_DrawIndexedPrimitive (LGPL-2.1-or-later)
    /// Wine: d3d_device2_DrawIndexedPrimitive.
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitive(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        vertex_type: u32,
        vertices: u32,
        vertex_count: u32,
        indices: u32,
        index_count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice2::DrawIndexedPrimitive");
        let Some(fvf) = fvf_of_vertex_type(vertex_type) else {
            return DDERR_INVALIDPARAMS;
        };
        if vertex_count == 0 {
            return D3D_OK;
        }
        draw(
            ctx,
            id(this),
            prim,
            fvf,
            vertices,
            vertex_count,
            Some((indices, index_count)),
            flags,
        )
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device7_SetClipStatus (LGPL-2.1-or-later)
    /// Wine: d3d_device7_SetClipStatus: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn SetClipStatus(_ctx: &mut Context, this: u32, _status: u32) -> u32 {
        note("IDirect3DDevice2::SetClipStatus");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice2::SetClipStatus: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device2_GetClipStatus.
    #[win32_derive::dllexport]
    pub fn GetClipStatus(ctx: &mut Context, this: u32, status: u32) -> u32 {
        note("IDirect3DDevice2::GetClipStatus");
        // The viewport read is this device's.
        let _ = id(this);
        get_clip_status(ctx, status)
    }
}

/// IDirect3DDevice (Direct3D 3): 22 methods.
pub mod IDirect3DDevice {
    use super::*;

    com_methods!(
        "IDirect3DDevice",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "GetCaps",
            "SwapTextureHandles",
            "CreateExecuteBuffer",
            "GetStats",
            "Execute",
            "AddViewport",
            "DeleteViewport",
            "NextViewport",
            "Pick",
            "GetPickRecords",
            "EnumTextureFormats",
            "CreateMatrix",
            "SetMatrix",
            "GetMatrix",
            "DeleteMatrix",
            "BeginScene",
            "EndScene",
            "GetDirect3D",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    fn id(this: u32) -> u32 {
        // Each method acts on its own device's state (Wine: a state block per device).
        crate::d3dim::devstate::use_state_of(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice::Release");
        release(ctx, this)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_device1_Initialize: a no-op answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _d3d: u32, _guid: u32, _desc: u32) -> u32 {
        note("IDirect3DDevice::Initialize");
        let _ = id(this);
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_GetCaps.
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, hw: u32, hel: u32) -> u32 {
        note("IDirect3DDevice::GetCaps");
        get_caps(ctx, hw, hel)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_SwapTextureHandles.
    #[win32_derive::dllexport]
    pub fn SwapTextureHandles(ctx: &mut Context, this: u32, t1: u32, t2: u32) -> u32 {
        note("IDirect3DDevice::SwapTextureHandles");
        swap_texture_handles(ctx, id(this), t1, t2)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_CreateExecuteBuffer (LGPL-2.1-or-later)
    /// Wine: d3d_device1_CreateExecuteBuffer.
    #[win32_derive::dllexport]
    pub fn CreateExecuteBuffer(
        ctx: &mut Context,
        this: u32,
        desc: u32,
        buffer: u32,
        outer: u32,
    ) -> u32 {
        note("IDirect3DDevice::CreateExecuteBuffer");
        if outer != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        match super::execbuf::create(ctx, id(this), desc) {
            Ok(b) => {
                out_ptr(ctx, buffer, b);
                D3D_OK
            }
            Err(hr) => hr,
        }
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_GetStats.
    #[win32_derive::dllexport]
    pub fn GetStats(ctx: &mut Context, _this: u32, stats: u32) -> u32 {
        note("IDirect3DDevice::GetStats");
        get_stats(ctx, stats)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_Execute (LGPL-2.1-or-later)
    /// Wine: d3d_device1_Execute: the viewport made current, then the buffer executed.
    #[win32_derive::dllexport]
    pub fn Execute(ctx: &mut Context, this: u32, buffer: u32, viewport: u32, _flags: u32) -> u32 {
        note("IDirect3DDevice::Execute");
        if !super::execbuf::is_buffer(buffer) {
            return DDERR_INVALIDPARAMS;
        }
        let hr = set_current_viewport(ctx, id(this), viewport);
        if hr != D3D_OK {
            return hr;
        }
        super::execbuf::execute(ctx, buffer, id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_AddViewport.
    #[win32_derive::dllexport]
    pub fn AddViewport(_ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice::AddViewport");
        add_viewport(id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_DeleteViewport.
    #[win32_derive::dllexport]
    pub fn DeleteViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice::DeleteViewport");
        delete_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_NextViewport.
    #[win32_derive::dllexport]
    pub fn NextViewport(ctx: &mut Context, this: u32, viewport: u32, next: u32, flags: u32) -> u32 {
        note("IDirect3DDevice::NextViewport");
        next_viewport(ctx, id(this), viewport, next, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_Pick (LGPL-2.1-or-later)
    /// Wine: d3d_device1_Pick: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn Pick(
        _ctx: &mut Context,
        this: u32,
        _buffer: u32,
        _viewport: u32,
        _flags: u32,
        _rect: u32,
    ) -> u32 {
        note("IDirect3DDevice::Pick");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice::Pick: picks nothing (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_GetPickRecords (LGPL-2.1-or-later)
    /// Wine: d3d_device1_GetPickRecords: a FIXME stub answering D3D_OK, writing nothing.
    #[win32_derive::dllexport]
    pub fn GetPickRecords(_ctx: &mut Context, this: u32, _count: u32, _records: u32) -> u32 {
        note("IDirect3DDevice::GetPickRecords");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice::GetPickRecords: writes nothing (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_EnumTextureFormats (LGPL-2.1-or-later)
    /// Wine: d3d_device1_EnumTextureFormats -> d3d_device2_EnumTextureFormats.
    #[win32_derive::dllexport]
    pub fn EnumTextureFormats(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3DDevice::EnumTextureFormats");
        super::caps::enum_texture_formats(ctx, cb, context)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_CreateMatrix (LGPL-2.1-or-later)
    /// Wine: d3d_device1_CreateMatrix: a zero matrix in the global handle table.
    #[win32_derive::dllexport]
    pub fn CreateMatrix(ctx: &mut Context, _this: u32, handle: u32) -> u32 {
        note("IDirect3DDevice::CreateMatrix");
        if handle == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let h = {
            let mut st = lock();
            st.next_matrix = st.next_matrix.wrapping_add(1);
            let m = st.next_matrix;
            st.matrices.insert(m, [0.0; 16]);
            alloc_handle(&mut st, Handle::Matrix(m))
        };
        out_ptr(ctx, handle, h);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_SetMatrix (LGPL-2.1-or-later)
    /// Wine: d3d_device1_SetMatrix: the device's world/view/projection follow their handles.
    #[win32_derive::dllexport]
    pub fn SetMatrix(ctx: &mut Context, this: u32, handle: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice::SetMatrix");
        if matrix == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let Some(m) = read_matrix(ctx, matrix) else {
            crate::guest::bad_pointer("IDirect3DDevice::SetMatrix", matrix);
            return DDERR_INVALIDPARAMS;
        };
        let d = device(id(this)).unwrap_or_default();
        {
            let mut st = lock();
            let Some(Handle::Matrix(k)) = get_handle(&st, handle) else {
                return DDERR_INVALIDPARAMS;
            };
            st.matrices.insert(k, m);
        }
        if handle == d.world {
            set_transform9(TS_WORLD, &m);
        }
        if handle == d.view {
            set_transform9(TS_VIEW, &m);
        }
        if handle == d.proj {
            set_transform9(TS_PROJECTION, &m);
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_GetMatrix (LGPL-2.1-or-later)
    /// Wine: d3d_device1_GetMatrix.
    #[win32_derive::dllexport]
    pub fn GetMatrix(ctx: &mut Context, _this: u32, handle: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice::GetMatrix");
        if matrix == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let m = {
            let st = lock();
            match get_handle(&st, handle) {
                Some(Handle::Matrix(k)) => st.matrices.get(&k).copied(),
                _ => None,
            }
        };
        let Some(m) = m else {
            return DDERR_INVALIDPARAMS;
        };
        write_matrix(ctx, matrix, &m);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device1_DeleteMatrix (LGPL-2.1-or-later)
    /// Wine: d3d_device1_DeleteMatrix.
    #[win32_derive::dllexport]
    pub fn DeleteMatrix(_ctx: &mut Context, _this: u32, handle: u32) -> u32 {
        note("IDirect3DDevice::DeleteMatrix");
        let mut st = lock();
        match free_handle(&mut st, handle, |h| matches!(h, Handle::Matrix(_))) {
            Some(Handle::Matrix(k)) => {
                st.matrices.remove(&k);
                D3D_OK
            }
            _ => DDERR_INVALIDPARAMS,
        }
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_BeginScene.
    #[win32_derive::dllexport]
    pub fn BeginScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice::BeginScene");
        begin_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_EndScene.
    #[win32_derive::dllexport]
    pub fn EndScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice::EndScene");
        end_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device1_GetDirect3D.
    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, this: u32, d3d: u32) -> u32 {
        note("IDirect3DDevice::GetDirect3D");
        get_direct3d(ctx, dev_of(this).unwrap_or(0), d3d, 1)
    }
}

/// For execute buffers: the device's render state set/get and transform matrix handles.
pub fn exec_set_render_state(ctx: &mut Context, id: u32, state: u32, value: u32) -> u32 {
    set_render_state(ctx, id, state, value)
}

pub fn exec_set_light_state(ctx: &mut Context, id: u32, state: u32, value: u32) -> u32 {
    set_light_state(ctx, id, state, value)
}

// provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_execute (LGPL-2.1-or-later)
/// D3DOP_STATETRANSFORM: a transform takes a matrix handle (Wine: executebuffer.c: the
/// device's world/view/proj handles, and the matrix set through IDirect3DDevice7_SetTransform).
pub fn exec_set_transform_handle(id: u32, state: u32, handle: u32) -> bool {
    let m = {
        let st = lock();
        match get_handle(&st, handle) {
            Some(Handle::Matrix(k)) => st.matrices.get(&k).copied(),
            _ => None,
        }
    };
    let Some(m) = m else { return false };
    let mut st = lock();
    let Some(d) = st.devices.get_mut(&id) else {
        return false;
    };
    match state {
        1 => {
            d.world = handle;
            set_transform9(TS_WORLD, &m);
        }
        2 => {
            d.view = handle;
            set_transform9(TS_VIEW, &m);
        }
        3 => {
            d.proj = handle;
            set_transform9(TS_PROJECTION, &m);
        }
        _ => return false,
    }
    true
}

/// The matrix behind a handle (D3DOP_MATRIXLOAD / MATRIXMULTIPLY).
pub fn matrix(handle: u32) -> Option<[f32; 16]> {
    let st = lock();
    match get_handle(&st, handle)? {
        Handle::Matrix(k) => st.matrices.get(&k).copied(),
        _ => None,
    }
}

pub fn set_matrix(handle: u32, m: [f32; 16]) -> bool {
    let mut st = lock();
    match get_handle(&st, handle) {
        Some(Handle::Matrix(k)) => {
            st.matrices.insert(k, m);
            true
        }
        _ => false,
    }
}

// provenance: wine-port dlls/ddraw/device.c prepare_clip_space_planes in_plane compute_sphere_visibility d3d_device3_ComputeSphereVisibility (LGPL-2.1-or-later)
/// IDirect3DDevice3::ComputeSphereVisibility for one sphere: the six view-volume planes of
/// world x view x projection (left, right, top, bottom, front, back) as Wine builds them, the
/// centre's signed distance d to each plane normalised by the plane normal's length, then
/// Windows' per-plane test and the device3 fold into D3DVIS_INTERSECT_* (1) / D3DVIS_OUTSIDE_*
/// (2) at bits 2 + 2 * plane, with D3DVIS_OUTSIDE_FRUSTUM (2) if any plane has it out, else
/// D3DVIS_INTERSECT_FRUSTUM (1) if any cuts it.
///
/// MS-behaviour delta (d3dim.dll 72d9f10c): the per-plane test is read from Microsoft's
/// d3dim.dll (446224 bytes, sha256 03ad13e2..., DirectX 9 dxnt.cab; Device3 vtable 0x72d911e0
/// slot 36 -> default pipeline vtable 0x72d92570 slot 7 = 72d9f212 -> 72d9f10c per sphere and
/// plane): `d + r < 0` is OUTSIDE, else `d - r < 0.5f` (the float constant at 72d91f0c, an
/// absolute distance) is INTERSECT. Wine's in_plane(equality) cuts at |d| <= r and is outside
/// at d <= -r, which gives the todo_wine rows 2 and 5 of ddraw4.c test_compute_sphere_visibility
/// (16287); Windows' 0x1555 and 0x1505 follow from the 0.5 threshold. Windows' plane
/// construction (inverse of world x view x proj x clip, planes through the homogenised unit
/// cube's corners; 72dbb947, 72d9f590, 72dbb85f) gave the same answers as Wine's planes with
/// these comparisons on all twelve rows and on 20000 random spheres in an emulation of those
/// routines, so only the comparisons differ. Not modelled: d3dim's
/// D3DERR_INVALIDMATRIX for a singular matrix (Wine never fails either).
pub(crate) fn sphere_visibility(m: &[f32; 16], c: [f32; 3], r: f32) -> u32 {
    let at = |row: usize, col: usize| m.get(ix(row, col)).copied().unwrap_or(0.0);
    // prepare_clip_space_planes: plane.x/y/z/w = m._1k/_2k/_3k/_4k combinations.
    let pl = |f: &dyn Fn(usize) -> f32| [f(0), f(1), f(2), f(3)];
    let planes = [
        pl(&|i| at(i, 3) + at(i, 0)),
        pl(&|i| at(i, 3) - at(i, 0)),
        pl(&|i| at(i, 3) - at(i, 1)),
        pl(&|i| at(i, 3) + at(i, 1)),
        pl(&|i| at(i, 2)),
        pl(&|i| at(i, 3) - at(i, 2)),
    ];
    let (mut out, mut intersect, mut outside) = (0u32, false, false);
    for (j, p) in planes.iter().enumerate() {
        // in_plane's normalised distance (wine-port).
        let norm = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        let distance = (p[0] * c[0] + p[1] * c[1] + p[2] * c[2] + p[3]) / norm;
        let shift = (j as u32).wrapping_mul(2).wrapping_add(2);
        // MS-behaviour delta (d3dim.dll 72d9f10c): outside when d + r < 0, else cut when
        // d - r < 0.5 (constant 0.5f at 72d91f0c).
        if distance + r < 0.0 {
            out |= 2u32.wrapping_shl(shift);
            outside = true;
        } else if distance - r < 0.5 {
            out |= 1u32.wrapping_shl(shift);
            intersect = true;
        }
    }
    if outside {
        out | 2
    } else if intersect {
        out | 1
    } else {
        out
    }
}

/// The device's world x view x projection (Wine's executebuffer.c computes it with the
/// projection from the state block).
pub fn world_view_proj() -> [f32; 16] {
    let m = multiply_matrix(&transform9(TS_VIEW), &transform9(TS_WORLD));
    multiply_matrix(&transform9(TS_PROJECTION), &m)
}

/// The device's state Wine's execute buffers read (its current viewport's D3DVIEWPORT, material).
pub fn current(id: u32) -> Option<Device> {
    device(id)
}

/// The most a strided draw packs (a guest vertex count is not trusted with host memory; a
/// stride-0 array never fails its read).
const MAX_STRIDED_BYTES: usize = 64 << 20;

// provenance: wine-port dlls/ddraw/device.c pack_strided_data (LGPL-2.1-or-later)
/// Wine: pack_strided_data: `count` vertices of `fvf` gathered from a
/// D3DDRAWPRIMITIVESTRIDEDDATA at `strided` (position, normal, diffuse, specular, then eight
/// texture coordinate sets, each a {pointer, stride}) into one interleaved buffer. What's read
/// is the FVF's, not which pointers are set. Err(DDERR_INVALIDPARAMS) when guest memory can't
/// be read, Err(DDERR_OUTOFMEMORY) past MAX_STRIDED_BYTES.
pub(super) fn pack_strided(
    ctx: &Context,
    strided: u32,
    fvf: u32,
    count: u32,
) -> Result<Vec<u8>, u32> {
    let src = rd_words::<24>(ctx, strided).ok_or(DDERR_INVALIDPARAMS)?;
    let ptr = |i: usize| -> Result<(u32, u32), u32> {
        let at = i.checked_mul(2).ok_or(DDERR_INVALIDPARAMS)?;
        let p = src.get(at).copied().ok_or(DDERR_INVALIDPARAMS)?;
        let st = at
            .checked_add(1)
            .and_then(|k| src.get(k).copied())
            .ok_or(DDERR_INVALIDPARAMS)?;
        Ok((p, st))
    };
    // (source pointer and stride, bytes per vertex) in FVF order.
    let mut parts: Vec<((u32, u32), u32)> = Vec::new();
    if fvf & 0xe != 0 {
        // D3DFVF_POSITION_MASK: XYZRHW's four floats, any other position's three (as Wine).
        parts.push((ptr(0)?, if fvf & 0x4 != 0 { 16 } else { 12 }));
    }
    if fvf & 0x10 != 0 {
        parts.push((ptr(1)?, 12));
    }
    if fvf & 0x40 != 0 {
        parts.push((ptr(2)?, 4));
    }
    if fvf & 0x80 != 0 {
        parts.push((ptr(3)?, 4));
    }
    let tex_count = ((fvf >> 8) & 0xf).min(8);
    for t in 0..tex_count {
        // D3DFVF_TEXCOORDSIZE (two bits per set from bit 16): 0 two floats, 1 three, 2 four,
        // 3 one.
        let shift = t
            .checked_mul(2)
            .and_then(|x| x.checked_add(16))
            .unwrap_or(32);
        let bytes = match fvf.checked_shr(shift).unwrap_or(0) & 3 {
            0 => 8,
            1 => 12,
            2 => 16,
            _ => 4,
        };
        parts.push((
            ptr((t as usize).checked_add(4).ok_or(DDERR_INVALIDPARAMS)?)?,
            bytes,
        ));
    }
    // Wine packs into a streaming buffer of count x the FVF's vertex size (its map fails
    // past what it can hold); here a host buffer bounded the same way, each vertex
    // zero-padded to the FVF's size (XYZBn weights, RESERVED1).
    let (_, vsize) = crate::d3d9::backend::fvf_elements(fvf);
    if vsize == 0 {
        // Nothing per vertex (no FVF parts): nothing to read, however many vertices.
        return Ok(Vec::new());
    }
    let Some(total) = (count as usize)
        .checked_mul(vsize as usize)
        .filter(|&n| n <= MAX_STRIDED_BYTES)
    else {
        // Our cap, not Wine's (it maps a streaming buffer of any size and fails only when
        // wined3d can't): logged as a deliberate difference.
        crate::faked::faked!(
            kind: "differs",
            "d3dim",
            "Draw(Indexed)PrimitiveStrided past 64 MB of packed vertices: DDERR_OUTOFMEMORY (Wine tries the allocation)"
        );
        return Err(DDERR_OUTOFMEMORY);
    };
    let mut out = Vec::new();
    if out.try_reserve_exact(total).is_err() {
        // Within the cap, but the host had no memory: Wine's map fails the same way.
        log::warn!("d3dim: strided draw: no host memory for {total} packed vertex bytes");
        return Err(DDERR_OUTOFMEMORY);
    }
    out.resize(total, 0u8);
    for i in 0..count {
        let mut at = (i as usize).saturating_mul(vsize as usize);
        let end_of_vertex = at.saturating_add(vsize as usize);
        for &((from, stride), len) in &parts {
            let src = crate::guest::bytes(
                &ctx.memory,
                from.wrapping_add(i.wrapping_mul(stride)),
                len as usize,
            )
            .ok_or(DDERR_INVALIDPARAMS)?;
            // Copied up to the vertex's end (an XYZBn position is 16 bytes, as Wine copies it).
            let room = end_of_vertex.saturating_sub(at);
            for (d, b) in out.iter_mut().skip(at).take(room).zip(src.iter()) {
                *d = *b;
            }
            at = at.saturating_add(src.len());
        }
    }
    Ok(out)
}

// provenance: wine-port dlls/ddraw/device.c d3d_device7_DrawPrimitiveStrided d3d_device7_DrawIndexedPrimitiveStrided (LGPL-2.1-or-later)
/// Wine: d3d_device3_Draw(Indexed)PrimitiveStrided -> setup_lighting + the device7 draw: no
/// vertices (or no indices) draw nothing; otherwise the strided data packed and drawn.
#[allow(clippy::too_many_arguments)]
fn draw_strided(
    ctx: &mut Context,
    id: u32,
    prim: u32,
    fvf: u32,
    strided: u32,
    count: u32,
    indices: Option<(u32, u32)>,
    flags: u32,
    name: &'static str,
) -> u32 {
    if count == 0 || indices.is_some_and(|(_, n)| n == 0) {
        return D3D_OK;
    }
    let verts = match pack_strided(ctx, strided, fvf, count) {
        Ok(v) => v,
        Err(hr) => {
            // DDERR_OUTOFMEMORY was logged by pack_strided (the cap or the host).
            if hr == DDERR_INVALIDPARAMS {
                crate::guest::bad_pointer(name, strided);
            }
            return hr;
        }
    };
    let idx: Option<Vec<u16>> = match indices {
        None => None,
        Some((at, n)) => {
            // Bounded like the vertices: a garbage index count is DDERR_OUTOFMEMORY (Wine's
            // index streaming-buffer map fails), not a host allocation of up to 4 GB.
            let len = (n as usize).saturating_mul(2);
            if len > MAX_STRIDED_BYTES {
                crate::faked::faked!(
                    kind: "differs",
                    "d3dim",
                    "DrawIndexedPrimitiveStrided past 64 MB of indices: DDERR_OUTOFMEMORY (Wine tries the allocation)"
                );
                return DDERR_OUTOFMEMORY;
            }
            let Some(b) = crate::guest::bytes(&ctx.memory, at, len) else {
                crate::guest::bad_pointer(name, at);
                return DDERR_INVALIDPARAMS;
            };
            let mut v: Vec<u16> = Vec::new();
            if v.try_reserve_exact(n as usize).is_err() {
                return DDERR_OUTOFMEMORY;
            }
            v.extend(b.chunks_exact(2).map(|c| {
                u16::from_le_bytes([
                    c.first().copied().unwrap_or(0),
                    c.get(1).copied().unwrap_or(0),
                ])
            }));
            Some(v)
        }
    };
    draw_host(ctx, id, prim, fvf, &verts, count, idx.as_deref(), flags)
}

/// IDirect3DDevice3 (Direct3D 6): 42 methods. Wine's d3d_device3_* on the one device object the
/// older interfaces share: FVFs where version 2 has vertex types, IDirect3DTexture2 per stage
/// where it has texture handles, vertex buffers (crate::d3d6's, see IDirect3D3::
/// CreateVertexBuffer), strided vertices, and the IDirectDrawSurface4 render target.
pub mod IDirect3DDevice3 {
    use super::*;

    com_methods!(
        "IDirect3DDevice3",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetCaps",
            "GetStats",
            "AddViewport",
            "DeleteViewport",
            "NextViewport",
            "EnumTextureFormats",
            "BeginScene",
            "EndScene",
            "GetDirect3D",
            "SetCurrentViewport",
            "GetCurrentViewport",
            "SetRenderTarget",
            "GetRenderTarget",
            "Begin",
            "BeginIndexed",
            "Vertex",
            "Index",
            "End",
            "GetRenderState",
            "SetRenderState",
            "GetLightState",
            "SetLightState",
            "SetTransform",
            "GetTransform",
            "MultiplyTransform",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "SetClipStatus",
            "GetClipStatus",
            "DrawPrimitiveStrided",
            "DrawIndexedPrimitiveStrided",
            "DrawPrimitiveVB",
            "DrawIndexedPrimitiveVB",
            "ComputeSphereVisibility",
            "GetTexture",
            "SetTexture",
            "GetTextureStageState",
            "SetTextureStageState",
            "ValidateDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// DDRAW_MAX_TEXTURES: the texture stages.
    const MAX_TEXTURES: u32 = 8;
    /// D3DTSS_TEXTURETRANSFORMFLAGS, the last texture stage state.
    const TSS_LAST: u32 = 24;

    fn id(this: u32) -> u32 {
        // Each method acts on its own device's state (Wine: a state block per device).
        crate::d3dim::devstate::use_state_of(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice3::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice3::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice3::Release");
        release(ctx, this)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetCaps.
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, hw: u32, hel: u32) -> u32 {
        note("IDirect3DDevice3::GetCaps");
        get_caps(ctx, hw, hel)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetStats.
    #[win32_derive::dllexport]
    pub fn GetStats(ctx: &mut Context, _this: u32, stats: u32) -> u32 {
        note("IDirect3DDevice3::GetStats");
        get_stats(ctx, stats)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_AddViewport.
    #[win32_derive::dllexport]
    pub fn AddViewport(_ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice3::AddViewport");
        add_viewport(id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_DeleteViewport.
    #[win32_derive::dllexport]
    pub fn DeleteViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice3::DeleteViewport");
        delete_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_NextViewport.
    #[win32_derive::dllexport]
    pub fn NextViewport(ctx: &mut Context, this: u32, viewport: u32, next: u32, flags: u32) -> u32 {
        note("IDirect3DDevice3::NextViewport");
        next_viewport(ctx, id(this), viewport, next, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_EnumTextureFormats (LGPL-2.1-or-later)
    /// Wine: d3d_device3_EnumTextureFormats -> d3d_device7_EnumTextureFormats: DDPIXELFORMATs,
    /// not version 2's DDSURFACEDESCs. Wine's DXT and bump-map formats aren't offered (the
    /// d3d9 backend samples neither through ddraw surfaces).
    #[win32_derive::dllexport]
    pub fn EnumTextureFormats(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3DDevice3::EnumTextureFormats");
        super::super::caps::enum_pixel_formats(
            ctx,
            &super::super::caps::TEXTURE_FORMATS,
            cb,
            context,
        )
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_BeginScene.
    #[win32_derive::dllexport]
    pub fn BeginScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice3::BeginScene");
        begin_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_EndScene.
    #[win32_derive::dllexport]
    pub fn EndScene(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice3::EndScene");
        end_scene(id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetDirect3D: the DirectDraw object's IDirect3D3.
    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, this: u32, d3d: u32) -> u32 {
        note("IDirect3DDevice3::GetDirect3D");
        get_direct3d(ctx, dev_of(this).unwrap_or(0), d3d, 3)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_SetCurrentViewport.
    #[win32_derive::dllexport]
    pub fn SetCurrentViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice3::SetCurrentViewport");
        set_current_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetCurrentViewport.
    #[win32_derive::dllexport]
    pub fn GetCurrentViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice3::GetCurrentViewport");
        get_current_viewport(ctx, id(this), viewport)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_SetRenderTarget (an IDirectDrawSurface4).
    #[win32_derive::dllexport]
    pub fn SetRenderTarget(ctx: &mut Context, this: u32, surface: u32, _flags: u32) -> u32 {
        note("IDirect3DDevice3::SetRenderTarget");
        set_render_target(ctx, id(this), surface, 3)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetRenderTarget: the IDirectDrawSurface4.
    #[win32_derive::dllexport]
    pub fn GetRenderTarget(ctx: &mut Context, this: u32, surface: u32) -> u32 {
        note("IDirect3DDevice3::GetRenderTarget");
        get_render_target(ctx, id(this), surface, SurfIface::V4)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_Begin: an FVF, not checked.
    #[win32_derive::dllexport]
    pub fn Begin(_ctx: &mut Context, this: u32, prim: u32, fvf: u32, flags: u32) -> u32 {
        note("IDirect3DDevice3::Begin");
        begin_fvf(id(this), prim, 0, fvf, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_BeginIndexed (LGPL-2.1-or-later)
    /// Wine: d3d_device3_BeginIndexed: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn BeginIndexed(
        _ctx: &mut Context,
        this: u32,
        _prim: u32,
        _fvf: u32,
        _vertices: u32,
        _count: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::BeginIndexed");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice3::BeginIndexed: nothing is drawn (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_Vertex.
    #[win32_derive::dllexport]
    pub fn Vertex(ctx: &mut Context, this: u32, vertex: u32) -> u32 {
        note("IDirect3DDevice3::Vertex");
        super::vertex(ctx, id(this), vertex)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_Index (LGPL-2.1-or-later)
    /// Wine: d3d_device3_Index: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn Index(_ctx: &mut Context, this: u32, _index: u32) -> u32 {
        note("IDirect3DDevice3::Index");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice3::Index: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_End.
    #[win32_derive::dllexport]
    pub fn End(ctx: &mut Context, this: u32, _flags: u32) -> u32 {
        note("IDirect3DDevice3::End");
        end(ctx, id(this))
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetRenderState.
    #[win32_derive::dllexport]
    pub fn GetRenderState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice3::GetRenderState");
        if value == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let v = get_render_state(id(this), state);
        out_ptr(ctx, value, v);
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_SetRenderState.
    #[win32_derive::dllexport]
    pub fn SetRenderState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice3::SetRenderState");
        set_render_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetLightState.
    #[win32_derive::dllexport]
    pub fn GetLightState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice3::GetLightState");
        get_light_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_SetLightState.
    #[win32_derive::dllexport]
    pub fn SetLightState(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
        note("IDirect3DDevice3::SetLightState");
        set_light_state(ctx, id(this), state, value)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_SetTransform.
    #[win32_derive::dllexport]
    pub fn SetTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice3::SetTransform");
        set_transform(ctx, id(this), state, matrix)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetTransform.
    #[win32_derive::dllexport]
    pub fn GetTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice3::GetTransform");
        get_transform(ctx, id(this), state, matrix)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_MultiplyTransform.
    #[win32_derive::dllexport]
    pub fn MultiplyTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice3::MultiplyTransform");
        multiply_transform(ctx, id(this), state, matrix)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_DrawPrimitive (LGPL-2.1-or-later)
    /// Wine: d3d_device3_DrawPrimitive: setup_lighting, then d3d_device7_DrawPrimitive (an FVF).
    #[win32_derive::dllexport]
    pub fn DrawPrimitive(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        fvf: u32,
        vertices: u32,
        count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawPrimitive");
        draw(ctx, id(this), prim, fvf, vertices, count, None, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_DrawIndexedPrimitive (LGPL-2.1-or-later)
    /// Wine: d3d_device3_DrawIndexedPrimitive -> d3d_device7_DrawIndexedPrimitive.
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitive(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        fvf: u32,
        vertices: u32,
        vertex_count: u32,
        indices: u32,
        index_count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawIndexedPrimitive");
        draw(
            ctx,
            id(this),
            prim,
            fvf,
            vertices,
            vertex_count,
            Some((indices, index_count)),
            flags,
        )
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device7_SetClipStatus (LGPL-2.1-or-later)
    /// Wine: d3d_device3_SetClipStatus -> d3d_device7_SetClipStatus, a FIXME stub.
    #[win32_derive::dllexport]
    pub fn SetClipStatus(_ctx: &mut Context, this: u32, _status: u32) -> u32 {
        note("IDirect3DDevice3::SetClipStatus");
        let _ = id(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DDevice3::SetClipStatus: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_GetClipStatus.
    #[win32_derive::dllexport]
    pub fn GetClipStatus(ctx: &mut Context, this: u32, status: u32) -> u32 {
        note("IDirect3DDevice3::GetClipStatus");
        // The viewport read is this device's.
        let _ = id(this);
        get_clip_status(ctx, status)
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_DrawPrimitiveStrided.
    #[win32_derive::dllexport]
    pub fn DrawPrimitiveStrided(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        fvf: u32,
        strided: u32,
        count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawPrimitiveStrided");
        draw_strided(
            ctx,
            id(this),
            prim,
            fvf,
            strided,
            count,
            None,
            flags,
            "IDirect3DDevice3::DrawPrimitiveStrided",
        )
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_DrawIndexedPrimitiveStrided.
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveStrided(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        fvf: u32,
        strided: u32,
        vertex_count: u32,
        indices: u32,
        index_count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawIndexedPrimitiveStrided");
        draw_strided(
            ctx,
            id(this),
            prim,
            fvf,
            strided,
            vertex_count,
            Some((indices, index_count)),
            flags,
            "IDirect3DDevice3::DrawIndexedPrimitiveStrided",
        )
    }

    /// A vertex buffer's (FVF, data, stride, vertex count): crate::d3d6's, which
    /// IDirect3D3::CreateVertexBuffer makes on a crate::ddraw object.
    fn vertex_buffer(vb: u32) -> Option<(u32, u32, u32, u32)> {
        let st = crate::d3d6::lock();
        let b = st.vbs.get(&vb)?;
        Some((b.fvf, b.data, b.stride, b.count))
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_DrawPrimitiveVB (LGPL-2.1-or-later)
    /// Wine: d3d_device3_DrawPrimitiveVB: setup_lighting by the buffer's FVF, then
    /// d3d_device7_DrawPrimitiveVB from `start` (vertices past the buffer's end aren't read).
    #[win32_derive::dllexport]
    pub fn DrawPrimitiveVB(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        vb: u32,
        start: u32,
        count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawPrimitiveVB");
        let Some((fvf, data, stride, size)) = vertex_buffer(vb) else {
            return DDERR_INVALIDPARAMS;
        };
        if count == 0 {
            return D3D_OK;
        }
        // Past the buffer's end: nothing read. Wine maps that range of a system-memory buffer,
        // which fails: D3DERR_VERTEXBUFFERLOCKED.
        if start.checked_add(count).is_none_or(|e| e > size) {
            return D3DERR_VERTEXBUFFERLOCKED;
        }
        let at = data.wrapping_add(start.wrapping_mul(stride));
        draw(ctx, id(this), prim, fvf, at, count, None, flags)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_DrawIndexedPrimitiveVB (LGPL-2.1-or-later)
    /// Wine: d3d_device3_DrawIndexedPrimitiveVB: the whole buffer, indexed.
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveVB(
        ctx: &mut Context,
        this: u32,
        prim: u32,
        vb: u32,
        indices: u32,
        index_count: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DDevice3::DrawIndexedPrimitiveVB");
        let Some((fvf, data, stride, size)) = vertex_buffer(vb) else {
            return DDERR_INVALIDPARAMS;
        };
        if stride == 0 {
            return D3D_OK;
        }
        draw(
            ctx,
            id(this),
            prim,
            fvf,
            data,
            size,
            Some((indices, index_count)),
            flags,
        )
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_ComputeSphereVisibility, with d3dim.dll's
    /// per-plane comparisons (sphere_visibility), so rows 2 and 5 of ddraw4.c 16287 pass.
    /// Each sphere's D3DVIS_* flags against the view volume of world x view x projection
    /// (sphere_visibility). A sphere array past guest memory is DDERR_INVALIDPARAMS.
    #[win32_derive::dllexport]
    pub fn ComputeSphereVisibility(
        ctx: &mut Context,
        this: u32,
        centers: u32,
        radii: u32,
        sphere_count: u32,
        _flags: u32,
        ret: u32,
    ) -> u32 {
        note("IDirect3DDevice3::ComputeSphereVisibility");
        // id() makes this device's transforms the live ones.
        let _ = id(this);
        let m = world_view_proj();
        // A guest count is not trusted with a loop: at most 1M spheres (16 MiB of arrays).
        for i in 0..sphere_count.min(0x10_0000) {
            let at = |base: u32, k: u32| rd(ctx, base.wrapping_add(k)).map(f32::from_bits);
            let c = i.wrapping_mul(12);
            let (Some(x), Some(y), Some(z), Some(r)) = (
                at(centers, c),
                at(centers, c.wrapping_add(4)),
                at(centers, c.wrapping_add(8)),
                at(radii, i.wrapping_mul(4)),
            ) else {
                crate::guest::bad_pointer("IDirect3DDevice3::ComputeSphereVisibility", centers);
                return DDERR_INVALIDPARAMS;
            };
            if !wr(
                ctx,
                ret.wrapping_add(i.wrapping_mul(4)),
                sphere_visibility(&m, [x, y, z], r),
            ) {
                crate::guest::bad_pointer("IDirect3DDevice3::ComputeSphereVisibility", ret);
                return DDERR_INVALIDPARAMS;
            }
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_GetTexture d3d_device7_GetTexture (LGPL-2.1-or-later)
    /// Wine: d3d_device3_GetTexture -> d3d_device7_GetTexture: NULL out is DDERR_INVALIDPARAMS;
    /// past the stages, or nothing bound, NULL; otherwise the IDirect3DTexture2, referenced.
    #[win32_derive::dllexport]
    pub fn GetTexture(ctx: &mut Context, this: u32, stage: u32, texture: u32) -> u32 {
        note("IDirect3DDevice3::GetTexture");
        if texture == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let addr = device(id(this))
            .and_then(|d| d.textures.get(stage as usize).copied())
            .unwrap_or(0);
        super::super::texture::texture2_of(ctx, addr, texture)
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_SetTexture (LGPL-2.1-or-later)
    /// Wine: d3d_device3_SetTexture: the stage's texture, D3D_OK always. A surface without
    /// DDSCAPS_TEXTURE is kept too: GetTexture answers it on a hardware device as well
    /// (Windows, ddraw4.c test_texture_wrong_caps:19161; Wine todo_wine answers NULL), while
    /// draws on one sample nothing from it (bind_textures). The MODULATE alpha fixup happens
    /// at the draw (bind_textures).
    #[win32_derive::dllexport]
    pub fn SetTexture(_ctx: &mut Context, this: u32, stage: u32, texture: u32) -> u32 {
        note("IDirect3DDevice3::SetTexture");
        let id = id(this);
        let addr = if texture == 0 {
            0
        } else {
            super::super::texture::surface_of_texture(texture).unwrap_or(0)
        };
        if let Some(slot) = lock()
            .devices
            .get_mut(&id)
            .and_then(|d| d.textures.get_mut(stage as usize))
        {
            *slot = addr;
        }
        if stage == 0 {
            fixup_texture_alpha_op(id);
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device7_GetTextureStageState (LGPL-2.1-or-later)
    /// Wine: d3d_device3_GetTextureStageState -> d3d_device7_GetTextureStageState: NULL out is
    /// DDERR_INVALIDPARAMS; a state past D3DTSS_TEXTURETRANSFORMFLAGS is DD_OK, nothing written;
    /// a stage past the eighth answers 0.
    #[win32_derive::dllexport]
    pub fn GetTextureStageState(
        ctx: &mut Context,
        this: u32,
        stage: u32,
        state: u32,
        value: u32,
    ) -> u32 {
        note("IDirect3DDevice3::GetTextureStageState");
        let _ = id(this);
        if value == 0 {
            return DDERR_INVALIDPARAMS;
        }
        if state > TSS_LAST {
            return D3D_OK;
        }
        let v = if stage >= MAX_TEXTURES {
            0
        } else {
            crate::d3d6::stage_state(stage, state)
        };
        out_ptr(ctx, value, v);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/device.c d3d_device3_SetTextureStageState d3d_device7_SetTextureStageState (LGPL-2.1-or-later)
    /// Wine: d3d_device3_SetTextureStageState: the same value again changes nothing; a new one
    /// ends legacy texture blending (TEXTUREMAPBLEND's stage-0 setup and its MODULATE alpha
    /// fixup at texture changes), then d3d_device7_SetTextureStageState: a state past
    /// D3DTSS_TEXTURETRANSFORMFLAGS or a stage past the eighth is ignored; the sampler states
    /// (ADDRESS..MAXANISOTROPY) go to d3d9's sampler states. D3D_OK always.
    #[win32_derive::dllexport]
    pub fn SetTextureStageState(
        _ctx: &mut Context,
        this: u32,
        stage: u32,
        state: u32,
        value: u32,
    ) -> u32 {
        note("IDirect3DDevice3::SetTextureStageState");
        // The comparison is with this device's state, so it is made live first.
        let id = id(this);
        let in_range = state <= TSS_LAST && stage < MAX_TEXTURES;
        if in_range && crate::d3d6::stage_state(stage, state) == value {
            return D3D_OK;
        }
        if let Some(d) = lock().devices.get_mut(&id) {
            d.legacy_blending = false;
        }
        // Wine's fixup_texture_alpha_op runs only under legacy blending.
        crate::d3d6::lock().map_blend = None;
        if in_range {
            crate::d3d6::set_stage_state(stage, state, value);
        }
        D3D_OK
    }

    /// Wine: dlls/ddraw/device.c d3d_device3_ValidateDevice -> wined3d_device_validate_device:
    /// one pass. Wine refuses some texture filter and blend combinations; not checked here.
    #[win32_derive::dllexport]
    pub fn ValidateDevice(ctx: &mut Context, this: u32, passes: u32) -> u32 {
        note("IDirect3DDevice3::ValidateDevice");
        let _ = id(this);
        crate::faked::faked!(kind: "differs", "d3dim", "IDirect3DDevice3::ValidateDevice: always one pass (Wine refuses some filter and blend combinations)");
        out_ptr(ctx, passes, 1);
        D3D_OK
    }
}
