// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/viewport.c d3d_viewport_* (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/viewport.c:
//   Copyright (c) 1998 Lionel ULMER
//   Copyright (c) 2006-2007 Stefan DÖSINGER
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DViewport, IDirect3DViewport2 and IDirect3DViewport3: one interface (Wine:
//! dlls/ddraw/viewport.c, d3d_viewport_vtbl serves all three; the older vtables are prefixes).

use super::*;
use crate::com::com_methods;

/// D3DCLEAR_TARGET, D3DCLEAR_ZBUFFER.
const D3DCLEAR_TARGET: u32 = 1;
const D3DCLEAR_ZBUFFER: u32 = 2;

// provenance: wine-port dlls/ddraw/viewport.c d3d3_CreateViewport (LGPL-2.1-or-later)
/// Wine: d3d3_CreateViewport + d3d_viewport_init: one reference, no data set.
pub fn create(ctx: &mut Context) -> Option<u32> {
    let this = unsafe {
        new_iface(
            ctx,
            &mut *std::ptr::addr_of_mut!(IDirect3DViewport3::VTABLE),
            IDirect3DViewport3::EXPORTS,
        )
    }?;
    let mut st = lock();
    st.viewports.insert(
        this,
        Viewport {
            refs: 1,
            ..Default::default()
        },
    );
    st.objs.insert(this, Obj::Viewport(this));
    Some(this)
}

pub fn is_viewport(this: u32) -> bool {
    matches!(obj(this), Some(Obj::Viewport(_)))
}

pub fn addref(this: u32) -> u32 {
    let mut st = lock();
    let Some(v) = st.viewports.get_mut(&this) else {
        return 0;
    };
    v.refs = v.refs.saturating_add(1);
    v.refs
}

pub fn release(ctx: &mut Context, this: u32) -> u32 {
    let left = {
        let mut st = lock();
        let Some(v) = st.viewports.get_mut(&this) else {
            return 0;
        };
        v.refs = v.refs.saturating_sub(1);
        let left = v.refs;
        if left == 0 {
            // Its lights stay alive with the references they hold elsewhere; Wine frees the
            // viewport without touching them (d3d_viewport_Release).
            st.viewports.remove(&this);
            st.objs.remove(&this);
        }
        left
    };
    if left == 0 {
        heap_free(ctx, this);
    }
    left
}

// provenance: wine-port dlls/ddraw/viewport.c viewport_activate (LGPL-2.1-or-later)
/// Wine: viewport_activate: the viewport's rectangle becomes the device's viewport, its clip
/// volume the clip-space transform on top of the projection (update_clip_space); its active
/// lights are enabled unless `ignore_lights`.
pub fn activate(st: &mut State, vp: u32, ignore_lights: bool) {
    let Some(v) = st.viewports.get(&vp).cloned() else {
        return;
    };
    // The transform, viewport and lights set here are the active device's (devstate.rs).
    super::devstate::use_state_in(st, v.active_device);
    if !ignore_lights {
        for l in &v.lights {
            super::light::activate(st, *l);
        }
    }
    if v.version == 0 || v.active_device == 0 {
        return;
    }
    let f = |w: u32| f32::from_bits(w);
    let (x, y, w, h, scale, offset) = if v.version == 2 {
        let p = &v.vp2;
        let (cx, cy, cw, ch, minz, maxz) = (f(p[5]), f(p[6]), f(p[7]), f(p[8]), f(p[9]), f(p[10]));
        (
            p[1],
            p[2],
            p[3],
            p[4],
            [2.0 / cw, 2.0 / ch, 1.0 / (maxz - minz)],
            [
                -2.0 * cx / cw - 1.0,
                -2.0 * cy / ch + 1.0,
                -minz / (maxz - minz),
            ],
        )
    } else {
        let p = &v.vp1;
        (
            p[1],
            p[2],
            p[3],
            p[4],
            [
                2.0 * f(p[5]) / p[3] as f32,
                2.0 * f(p[6]) / p[4] as f32,
                1.0,
            ],
            [0.0, 0.0, 0.0],
        )
    };
    let clip = [
        scale[0], 0.0, 0.0, 0.0, 0.0, scale[1], 0.0, 0.0, 0.0, 0.0, scale[2], 0.0, offset[0],
        offset[1], offset[2], 1.0,
    ];
    let dev = v.active_device;
    if let Some(d) = st.devices.get_mut(&dev) {
        d.legacy_clipspace = clip;
        let proj = multiply_matrix(&clip, &d.legacy_projection);
        super::device::set_transform9(3, &proj);
    }
    // D3DVIEWPORT7 with dvMinZ 0, dvMaxZ 1 (Wine sets them so for both versions).
    crate::d3d9::lock().viewport = [x, y, w, h, 0f32.to_bits(), 1f32.to_bits()];
}

// provenance: wine-port dlls/ddraw/viewport.c viewport_deactivate (LGPL-2.1-or-later)
/// Wine: viewport_deactivate: its lights are disabled.
pub fn deactivate(st: &mut State, vp: u32) {
    let lights = st
        .viewports
        .get(&vp)
        .map(|v| v.lights.clone())
        .unwrap_or_default();
    for l in lights {
        super::light::deactivate(st, l);
    }
}

// provenance: wine-port dlls/ddraw/viewport.c wined3d_bound_range (LGPL-2.1-or-later)
/// Wine: wined3d_bound_range.
fn bound(start: u32, count: u32, limit: u32) -> bool {
    limit.checked_sub(start).is_some_and(|room| count <= room)
}

/// The render target size of the device the viewport is bound to, for version 2+ devices
/// (Wine's check in SetViewport/SetViewport2); Err(hr) when it has no render target.
fn check_rect(st: &State, dev: u32, x: u32, y: u32, w: u32, h: u32) -> Result<(), u32> {
    let Some(d) = st.devices.get(&dev) else {
        return Ok(());
    };
    if d.version <= 1 {
        return Ok(());
    }
    let Some((addr, _)) = crate::ddraw::ddraw::surface_of(d.target) else {
        return Err(DDERR_INVALIDCAPS);
    };
    let Some((tw, th)) = ({
        let dd = crate::ddraw::lock();
        dd.surface(addr).map(|s| (s.width, s.height))
    }) else {
        return Err(DDERR_INVALIDCAPS);
    };
    if !bound(x, w, tw) || !bound(y, h, th) {
        return Err(DDERR_INVALIDPARAMS);
    }
    Ok(())
}

// provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_SetViewport (LGPL-2.1-or-later)
/// Wine: d3d_viewport_SetViewport (`version` 1) and SetViewport2 (2).
fn set(ctx: &mut Context, this: u32, data: u32, version: u32) -> u32 {
    if data == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let Some(mut d) = rd_words::<11>(ctx, data) else {
        crate::guest::bad_pointer("IDirect3DViewport::SetViewport", data);
        return DDERR_INVALIDPARAMS;
    };
    if d[0] != 44 {
        return DDERR_INVALIDPARAMS;
    }
    let mut st = lock();
    let Some(dev) = st.viewports.get(&this).map(|v| v.active_device) else {
        return DDERR_INVALIDPARAMS;
    };
    if dev == 0 {
        return D3DERR_VIEWPORTHASNODEVICE;
    }
    if let Err(hr) = check_rect(&st, dev, d[1], d[2], d[3], d[4]) {
        return hr;
    }
    if let Some(v) = st.viewports.get_mut(&this) {
        v.version = version;
        if version == 1 {
            // "Empirical testing on a couple of d3d1 games showed that these values should be
            // ignored" (Wine).
            d[9] = 0f32.to_bits();
            d[10] = 1f32.to_bits();
            v.vp1 = d;
        } else {
            v.vp2 = d;
        }
    }
    if st
        .devices
        .get(&dev)
        .is_some_and(|x| x.current_viewport == this)
    {
        activate(&mut st, this, false);
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_GetViewport (LGPL-2.1-or-later)
/// Wine: d3d_viewport_GetViewport (`version` 1) and GetViewport2 (2), converting from the
/// other version when that is what was set.
fn get(ctx: &mut Context, this: u32, data: u32, version: u32) -> u32 {
    if data == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let Some(v) = lock().viewports.get(&this).cloned() else {
        return DDERR_INVALIDPARAMS;
    };
    let Some(size) = rd(ctx, data) else {
        crate::guest::bad_pointer("IDirect3DViewport::GetViewport", data);
        return DDERR_INVALIDPARAMS;
    };
    // Windows wants dwSize to be the structure's (44 bytes for D3DVIEWPORT and D3DVIEWPORT2),
    // checked before whether data was set: ddraw1.c:1564-1570, ddraw2.c:1738-1754, ddraw4.c
    // test_viewport_object 1901-1917 (DDERR_INVALIDPARAMS for 0, 45 and 43; Wine todo_wine,
    // it copies dwSize bytes).
    if size != 44 {
        return DDERR_INVALIDPARAMS;
    }
    if v.version == 0 {
        return D3DERR_VIEWPORTDATANOTSET;
    }
    let f = |w: u32| f32::from_bits(w);
    let b = |x: f32| x.to_bits();
    let out = if v.version == version {
        if version == 1 { v.vp1 } else { v.vp2 }
    } else if version == 1 {
        let p = &v.vp2;
        [
            44,
            p[1],
            p[2],
            p[3],
            p[4],
            b(p[3] as f32 / f(p[7])),
            b(p[4] as f32 / f(p[8])),
            b(f(p[7]) + f(p[5])),
            p[6],
            b(0.0),
            b(1.0),
        ]
    } else {
        let p = &v.vp1;
        let cw = p[3] as f32 / f(p[5]);
        let ch = p[4] as f32 / f(p[6]);
        [
            44,
            p[1],
            p[2],
            p[3],
            p[4],
            b(-cw / 2.0),
            b(ch / 2.0),
            b(cw),
            b(ch),
            b(0.0),
            b(1.0),
        ]
    };
    wr_by_size(ctx, data, &out, size);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_Clear (LGPL-2.1-or-later)
/// Wine: d3d_viewport_Clear and Clear2: the viewport activated for the clear (lights left
/// alone), the device's current one again after.
#[allow(clippy::too_many_arguments)]
fn clear(
    ctx: &mut Context,
    this: u32,
    count: u32,
    rects: u32,
    flags: u32,
    color: u32,
    z: f32,
    stencil: u32,
) -> u32 {
    if rects == 0 || count == 0 {
        return D3D_OK;
    }
    let dev = lock().viewports.get(&this).map_or(0, |v| v.active_device);
    if dev == 0 {
        return D3DERR_VIEWPORTHASNODEVICE;
    }
    activate(&mut lock(), this, true);
    let hr = super::device::clear(ctx, dev, count, rects, flags, color, z, stencil);
    let mut st = lock();
    let cur = st.devices.get(&dev).map_or(0, |d| d.current_viewport);
    if cur != 0 {
        activate(&mut st, cur, true);
    }
    hr
}

/// IDirect3DViewport3 (also handed out as IDirect3DViewport and IDirect3DViewport2): 21 methods.
pub mod IDirect3DViewport3 {
    use super::*;

    com_methods!(
        "IDirect3DViewport3",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "GetViewport",
            "SetViewport",
            "TransformVertices",
            "LightElements",
            "SetBackground",
            "GetBackground",
            "SetBackgroundDepth",
            "GetBackgroundDepth",
            "Clear",
            "AddLight",
            "DeleteLight",
            "NextLight",
            "GetViewport2",
            "SetViewport2",
            "SetBackgroundDepth2",
            "GetBackgroundDepth2",
            "Clear2",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_QueryInterface (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_QueryInterface: IDirect3DViewport, 2, 3 and IUnknown are itself.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DViewport::QueryInterface");
        match guid_name_at(ctx, riid) {
            Some(
                "IID_IDirect3DViewport3"
                | "IID_IDirect3DViewport2"
                | "IID_IDirect3DViewport"
                | "IID_IUnknown",
            ) => {
                addref(this);
                out_ptr(ctx, ppvObject, this);
                D3D_OK
            }
            _ => {
                crate::faked::qi_refused(&ctx.memory, "d3dim", "IDirect3DViewport", riid);
                out_ptr(ctx, ppvObject, 0);
                E_NOINTERFACE
            }
        }
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DViewport::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DViewport::Release");
        release(ctx, this)
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_Initialize: DDERR_ALREADYINITIALIZED.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _d3d: u32) -> u32 {
        note("IDirect3DViewport::Initialize");
        let _ = is_viewport(this);
        DDERR_ALREADYINITIALIZED
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_GetViewport.
    #[win32_derive::dllexport]
    pub fn GetViewport(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DViewport::GetViewport");
        get(ctx, this, data, 1)
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_SetViewport.
    #[win32_derive::dllexport]
    pub fn SetViewport(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DViewport::SetViewport");
        set(ctx, this, data, 1)
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_TransformVertices (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_TransformVertices: through world, view and projection (the
    /// clip-space transform of the viewport undone for the homogeneous output), to the D3DVIEWPORT
    /// rectangle; D3DTRANSFORM_CLIPPED computes the clip flags and their intersection.
    #[win32_derive::dllexport]
    pub fn TransformVertices(
        ctx: &mut Context,
        this: u32,
        count: u32,
        data: u32,
        flags: u32,
        offscreen: u32,
    ) -> u32 {
        note("IDirect3DViewport::TransformVertices");
        transform_vertices(ctx, this, count, data, flags, offscreen)
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_LightElements (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_LightElements: DDERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn LightElements(_ctx: &mut Context, this: u32, _count: u32, _data: u32) -> u32 {
        note("IDirect3DViewport::LightElements");
        let _ = is_viewport(this);
        DDERR_UNSUPPORTED
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_SetBackground (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_SetBackground: a material handle (an invalid one is
    /// DDERR_INVALIDPARAMS).
    #[win32_derive::dllexport]
    pub fn SetBackground(_ctx: &mut Context, this: u32, material: u32) -> u32 {
        note("IDirect3DViewport::SetBackground");
        let Some(id) = super::material::id_by_handle(material) else {
            return DDERR_INVALIDPARAMS;
        };
        if let Some(v) = lock().viewports.get_mut(&this) {
            v.background = id;
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_GetBackground (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_GetBackground.
    #[win32_derive::dllexport]
    pub fn GetBackground(ctx: &mut Context, this: u32, material: u32, valid: u32) -> u32 {
        note("IDirect3DViewport::GetBackground");
        let bg = lock().viewports.get(&this).map_or(0, |v| v.background);
        let handle = super::material::material(bg).map_or(0, |(_, h)| h);
        out_ptr(ctx, valid, (bg != 0) as u32);
        out_ptr(ctx, material, if bg != 0 { handle } else { 0 });
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_SetBackgroundDepth (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_SetBackgroundDepth: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn SetBackgroundDepth(_ctx: &mut Context, this: u32, _surface: u32) -> u32 {
        note("IDirect3DViewport::SetBackgroundDepth");
        let _ = is_viewport(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DViewport::SetBackgroundDepth: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_GetBackgroundDepth (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_GetBackgroundDepth: a stub answering DD_OK, writing nothing.
    #[win32_derive::dllexport]
    pub fn GetBackgroundDepth(_ctx: &mut Context, this: u32, _surface: u32, _valid: u32) -> u32 {
        note("IDirect3DViewport::GetBackgroundDepth");
        let _ = is_viewport(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DViewport::GetBackgroundDepth: writes nothing (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_Clear (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_Clear: the target with the background material's diffuse color
    /// (black without one), the Z-buffer with 1.0.
    #[win32_derive::dllexport]
    pub fn Clear(ctx: &mut Context, this: u32, count: u32, rects: u32, flags: u32) -> u32 {
        note("IDirect3DViewport::Clear");
        let mut color = 0;
        if flags & D3DCLEAR_TARGET != 0 {
            let bg = lock().viewports.get(&this).map_or(0, |v| v.background);
            if let Some((m, _)) = super::material::material(bg) {
                let f = |i: usize| f32::from_bits(m.get(i).copied().unwrap_or(0));
                color = d3drgba(f(1), f(2), f(3), f(4));
            }
        }
        clear(
            ctx,
            this,
            count,
            rects,
            flags & (D3DCLEAR_ZBUFFER | D3DCLEAR_TARGET),
            color,
            1.0,
            0,
        )
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_AddLight (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_AddLight: a light already in a viewport is D3DERR_LIGHTHASVIEWPORT;
    /// the viewport takes a reference.
    #[win32_derive::dllexport]
    pub fn AddLight(_ctx: &mut Context, this: u32, light: u32) -> u32 {
        note("IDirect3DViewport::AddLight");
        let mut st = lock();
        if !st.viewports.contains_key(&this) {
            return DDERR_INVALIDPARAMS;
        }
        let Some(l) = st.lights.get_mut(&light) else {
            return DDERR_INVALIDPARAMS;
        };
        if l.active_viewport != 0 {
            return D3DERR_LIGHTHASVIEWPORT;
        }
        l.active_viewport = this;
        l.refs = l.refs.saturating_add(1);
        if let Some(v) = st.viewports.get_mut(&this) {
            v.lights.push(light);
        }
        super::light::activate(&mut st, light);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_DeleteLight (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_DeleteLight.
    #[win32_derive::dllexport]
    pub fn DeleteLight(ctx: &mut Context, this: u32, light: u32) -> u32 {
        note("IDirect3DViewport::DeleteLight");
        {
            let mut st = lock();
            if st
                .lights
                .get(&light)
                .is_none_or(|l| l.active_viewport != this)
            {
                return DDERR_INVALIDPARAMS;
            }
            super::light::deactivate(&mut st, light);
            if let Some(v) = st.viewports.get_mut(&this) {
                v.lights.retain(|&l| l != light);
            }
            if let Some(l) = st.lights.get_mut(&light) {
                l.active_viewport = 0;
            }
        }
        super::light::IDirect3DLight::Release(ctx, light);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_NextLight (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_NextLight: D3DNEXT_NEXT (1), HEAD (2), TAIL (4); a reference added.
    #[win32_derive::dllexport]
    pub fn NextLight(ctx: &mut Context, this: u32, light: u32, next: u32, flags: u32) -> u32 {
        note("IDirect3DViewport::NextLight");
        if next == 0 {
            return DDERR_INVALIDPARAMS;
        }
        let found = {
            let st = lock();
            let lights = st
                .viewports
                .get(&this)
                .map(|v| v.lights.clone())
                .unwrap_or_default();
            match flags {
                1 => {
                    let ok = st
                        .lights
                        .get(&light)
                        .is_some_and(|l| l.active_viewport == this);
                    if ok {
                        lights
                            .iter()
                            .position(|&l| l == light)
                            .and_then(|i| lights.get(i.saturating_add(1)).copied())
                    } else {
                        None
                    }
                }
                2 => lights.first().copied(),
                4 => lights.last().copied(),
                _ => None,
            }
        };
        match found {
            Some(l) => {
                super::light::IDirect3DLight::AddRef(ctx, l);
                out_ptr(ctx, next, l);
                D3D_OK
            }
            None => {
                out_ptr(ctx, next, 0);
                DDERR_INVALIDPARAMS
            }
        }
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_GetViewport2.
    #[win32_derive::dllexport]
    pub fn GetViewport2(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DViewport::GetViewport2");
        get(ctx, this, data, 2)
    }

    /// Wine: dlls/ddraw/viewport.c d3d_viewport_SetViewport2.
    #[win32_derive::dllexport]
    pub fn SetViewport2(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DViewport::SetViewport2");
        set(ctx, this, data, 2)
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_SetBackgroundDepth2 (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_SetBackgroundDepth2: a FIXME stub answering D3D_OK.
    #[win32_derive::dllexport]
    pub fn SetBackgroundDepth2(_ctx: &mut Context, this: u32, _surface: u32) -> u32 {
        note("IDirect3DViewport::SetBackgroundDepth2");
        let _ = is_viewport(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DViewport::SetBackgroundDepth2: ignored (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_GetBackgroundDepth2 (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_GetBackgroundDepth2: a stub answering D3D_OK, writing nothing.
    #[win32_derive::dllexport]
    pub fn GetBackgroundDepth2(_ctx: &mut Context, this: u32, _surface: u32, _valid: u32) -> u32 {
        note("IDirect3DViewport::GetBackgroundDepth2");
        let _ = is_viewport(this);
        crate::faked::faked!(
            "d3dim",
            "IDirect3DViewport::GetBackgroundDepth2: writes nothing (a stub in Wine too)"
        );
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_Clear2 (LGPL-2.1-or-later)
    /// Wine: d3d_viewport_Clear2.
    #[win32_derive::dllexport]
    pub fn Clear2(
        ctx: &mut Context,
        this: u32,
        count: u32,
        rects: u32,
        flags: u32,
        color: u32,
        z: u32,
        stencil: u32,
    ) -> u32 {
        note("IDirect3DViewport::Clear2");
        clear(
            ctx,
            this,
            count,
            rects,
            flags,
            color,
            f32::from_bits(z),
            stencil,
        )
    }
}

/// D3DCLIP_ flags.
const D3DCLIP_LEFT: u32 = 1;
const D3DCLIP_RIGHT: u32 = 2;
const D3DCLIP_TOP: u32 = 4;
const D3DCLIP_BOTTOM: u32 = 8;
const D3DCLIP_FRONT: u32 = 0x10;
const D3DCLIP_BACK: u32 = 0x20;

// provenance: wine-port dlls/ddraw/viewport.c d3d_viewport_TransformVertices (LGPL-2.1-or-later)
/// Wine: d3d_viewport_TransformVertices.
fn transform_vertices(
    ctx: &mut Context,
    this: u32,
    count: u32,
    data: u32,
    flags: u32,
    offscreen: u32,
) -> u32 {
    // D3DTRANSFORMDATA { dwSize, lpIn, dwInSize, lpOut, dwOutSize, lpHOut, dwClip,
    // dwClipIntersection, dwClipUnion, drExtent } is 52 bytes.
    let Some(td) = rd_words::<6>(ctx, data).filter(|t| t[0] == 52) else {
        return DDERR_INVALIDPARAMS;
    };
    // D3DTRANSFORM_CLIPPED 1, UNCLIPPED 2.
    if flags & 3 == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let (lp_in, in_size, lp_out, out_size, lp_hout) = (td[1], td[2], td[3], td[4], td[5]);
    let (dev, vp1) = {
        let st = lock();
        let Some(v) = st.viewports.get(&this) else {
            return DDERR_INVALIDPARAMS;
        };
        (v.active_device, v.vp1)
    };
    let (activate_it, clipspace) = {
        let st = lock();
        let Some(d) = st.devices.get(&dev) else {
            // Windows crashes here (Wine's comment); refuse instead.
            return D3DERR_VIEWPORTHASNODEVICE;
        };
        (d.current_viewport != this, d.legacy_clipspace)
    };
    if activate_it {
        activate(&mut lock(), this, true);
    }
    // The transforms are the viewport's device's (devstate.rs).
    super::devstate::use_state(dev);
    let mat = {
        let st = crate::d3d9::lock();
        let t = |s: u32| st.transforms.get(&s).copied().unwrap_or(IDENTITY);
        let m = multiply_matrix(&t(2), &t(256));
        multiply_matrix(&t(3), &m)
    };
    // world x view x projection, as Wine's two multiply_matrix calls.
    let m = |r: usize, c: usize| {
        mat.get(super::ix(r.wrapping_sub(1), c.wrapping_sub(1)))
            .copied()
            .unwrap_or(0.0)
    };
    let clipped = flags & 1 != 0;
    let mut off = if clipped { !0u32 } else { 0 };
    let cs = |i: usize| clipspace.get(i).copied().unwrap_or(0.0);
    for i in 0..count {
        let src = lp_in.wrapping_add(in_size.wrapping_mul(i));
        let dst = lp_out.wrapping_add(out_size.wrapping_mul(i));
        let Some(v) = rd_words::<8>(ctx, src) else {
            break;
        };
        let (ix, iy, iz) = (
            f32::from_bits(v[0]),
            f32::from_bits(v[1]),
            f32::from_bits(v[2]),
        );
        let x = ix * m(1, 1) + iy * m(2, 1) + iz * m(3, 1) + m(4, 1);
        let y = ix * m(1, 2) + iy * m(2, 2) + iz * m(3, 2) + m(4, 2);
        let z = ix * m(1, 3) + iy * m(2, 3) + iz * m(3, 3) + m(4, 3);
        let w = ix * m(1, 4) + iy * m(2, 4) + iz * m(3, 4) + m(4, 4);
        if clipped {
            let h = lp_hout.wrapping_add(16u32.wrapping_mul(i));
            let mut cf = 0;
            if x > w {
                cf |= D3DCLIP_RIGHT;
            }
            if x < -w {
                cf |= D3DCLIP_LEFT;
            }
            if y > w {
                cf |= D3DCLIP_TOP;
            }
            if y < -w {
                cf |= D3DCLIP_BOTTOM;
            }
            if z < 0.0 {
                cf |= D3DCLIP_FRONT;
            }
            if z > w {
                cf |= D3DCLIP_BACK;
            }
            wr_words(
                ctx,
                h,
                &[
                    cf,
                    ((x - cs(12) * w) / cs(0)).to_bits(),
                    ((y - cs(13) * w) / cs(5)).to_bits(),
                    ((z - cs(14) * w) / cs(10)).to_bits(),
                ],
            );
            off &= cf;
            if cf != 0 {
                wr_words(
                    ctx,
                    dst,
                    &[x.to_bits(), y.to_bits(), z.to_bits(), w.to_bits()],
                );
                continue;
            }
        }
        let rw = 1.0 / w;
        let (x, y, z) = (x * rw, y * rw, z * rw);
        let ox = (x + 1.0) * vp1[3] as f32 * 0.5 + vp1[1] as f32;
        let oy = (-y + 1.0) * vp1[4] as f32 * 0.5 + vp1[2] as f32;
        wr_words(
            ctx,
            dst,
            &[
                ox.to_bits(),
                oy.to_bits(),
                z.to_bits(),
                rw.to_bits(),
                v[4],
                v[5],
                v[6],
                v[7],
            ],
        );
    }
    out_ptr(ctx, offscreen, off);
    if activate_it {
        let mut st = lock();
        let cur = st.devices.get(&dev).map_or(0, |d| d.current_viewport);
        if cur != 0 {
            activate(&mut st, cur, true);
        }
    }
    D3D_OK
}
