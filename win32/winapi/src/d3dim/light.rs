// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/light.c d3d_light_* (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/light.c:
//   Copyright (c) 1998 / 2002 Lionel ULMER
//   Copyright (c) 2006        Stefan DÖSINGER
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DLight (Wine: dlls/ddraw/light.c, struct d3d_light): a light a viewport holds
//! (AddLight); active lights of the device's current viewport are the device's lights.

use super::*;
use crate::com::com_methods;

/// D3DLIGHT2's dwFlags.
const D3DLIGHT_ACTIVE: u32 = 1;
const D3DLIGHT_NO_SPECULAR: u32 = 2;
/// The device's light slots (Wine: DDRAW_MAX_ACTIVE_LIGHTS).
pub const MAX_ACTIVE_LIGHTS: u32 = 32;

// provenance: wine-port dlls/ddraw/light.c d3d3_CreateLight (LGPL-2.1-or-later)
/// Wine: d3d3_CreateLight + d3d_light_init: one reference.
pub fn create(ctx: &mut Context) -> Option<u32> {
    let this = unsafe {
        new_iface(
            ctx,
            &mut *std::ptr::addr_of_mut!(IDirect3DLight::VTABLE),
            IDirect3DLight::EXPORTS,
        )
    }?;
    let mut st = lock();
    st.lights.insert(
        this,
        Light {
            refs: 1,
            ..Default::default()
        },
    );
    st.objs.insert(this, Obj::Light(this));
    Some(this)
}

fn is_light(this: u32) -> bool {
    matches!(obj(this), Some(Obj::Light(_)))
}

/// The device whose current viewport `vp` is, if any (Wine's checks in light_activate).
fn device_of_current(st: &State, vp: u32) -> Option<u32> {
    let dev = st.viewports.get(&vp)?.active_device;
    (st.devices.get(&dev)?.current_viewport == vp).then_some(dev)
}

// provenance: wine-port dlls/ddraw/light.c light_update (LGPL-2.1-or-later)
/// Wine: light_update: the light's D3DLIGHT7 into its device slot.
fn update(st: &State, light: u32) {
    let Some(l) = st.lights.get(&light) else {
        return;
    };
    if l.active_viewport == 0 || l.active_light_index == 0 {
        return;
    }
    if st
        .viewports
        .get(&l.active_viewport)
        .is_none_or(|v| v.active_device == 0)
    {
        return;
    }
    super::device::set_light(l.active_light_index, &l.light7);
}

// provenance: wine-port dlls/ddraw/light.c viewport_alloc_active_light_index (LGPL-2.1-or-later)
/// Wine: viewport_alloc_active_light_index: a free slot of the viewport (deactivating the first
/// active light when all are taken).
fn alloc_index(st: &mut State, light: u32) {
    let Some(vp) = st.lights.get(&light).map(|l| l.active_viewport) else {
        return;
    };
    if st
        .lights
        .get(&light)
        .is_some_and(|l| l.active_light_index != 0)
    {
        return;
    }
    let full = st
        .viewports
        .get(&vp)
        .is_some_and(|v| v.active_lights_count >= MAX_ACTIVE_LIGHTS);
    if full {
        let lights = st
            .viewports
            .get(&vp)
            .map(|v| v.lights.clone())
            .unwrap_or_default();
        if let Some(&victim) = lights
            .iter()
            .find(|l| st.lights.get(l).is_some_and(|x| x.active_light_index != 0))
        {
            deactivate(st, victim);
            if let Some(v) = st.viewports.get_mut(&vp) {
                v.lights.retain(|&x| x != light);
                v.lights.push(light);
            }
        }
    }
    let Some(v) = st.viewports.get_mut(&vp) else {
        return;
    };
    let free = !v.map_lights;
    if free == 0 {
        return;
    }
    let i = free.trailing_zeros();
    v.map_lights |= 1u32.checked_shl(i).unwrap_or(0);
    v.active_lights_count = v.active_lights_count.saturating_add(1);
    if let Some(l) = st.lights.get_mut(&light) {
        l.active_light_index = i.saturating_add(1);
    }
}

// provenance: wine-port dlls/ddraw/light.c viewport_free_active_light_index (LGPL-2.1-or-later)
/// Wine: viewport_free_active_light_index.
fn free_index(st: &mut State, light: u32) {
    let Some(l) = st.lights.get(&light) else {
        return;
    };
    let (vp, idx) = (l.active_viewport, l.active_light_index);
    if idx == 0 {
        return;
    }
    if let Some(v) = st.viewports.get_mut(&vp) {
        v.active_lights_count = v.active_lights_count.saturating_sub(1);
        v.map_lights &= !1u32.checked_shl(idx.saturating_sub(1)).unwrap_or(0);
    }
    if let Some(l) = st.lights.get_mut(&light) {
        l.active_light_index = 0;
    }
}

// provenance: wine-port dlls/ddraw/light.c light_activate (LGPL-2.1-or-later)
/// Wine: light_activate: an active light of the current viewport takes a slot and is enabled.
pub fn activate(st: &mut State, light: u32) {
    let Some(l) = st.lights.get(&light) else {
        return;
    };
    let (vp, flags) = (l.active_viewport, l.light.get(19).copied().unwrap_or(0));
    let Some(dev) = device_of_current(st, vp).filter(|_| vp != 0) else {
        return;
    };
    // The light is the viewport's device's (devstate.rs).
    super::devstate::use_state_in(st, dev);
    if flags & D3DLIGHT_ACTIVE != 0 {
        alloc_index(st, light);
        update(st, light);
        if let Some(l) = st.lights.get(&light) {
            super::device::light_enable(l.active_light_index, true);
        }
    }
}

// provenance: wine-port dlls/ddraw/light.c light_deactivate (LGPL-2.1-or-later)
/// Wine: light_deactivate.
pub fn deactivate(st: &mut State, light: u32) {
    let Some(l) = st.lights.get(&light) else {
        return;
    };
    let (vp, idx) = (l.active_viewport, l.active_light_index);
    let Some(dev) = device_of_current(st, vp).filter(|_| vp != 0) else {
        return;
    };
    // The light is the viewport's device's (devstate.rs).
    super::devstate::use_state_in(st, dev);
    if idx != 0 {
        super::device::light_enable(idx, false);
        free_index(st, light);
    }
}

/// IDirect3DLight: 6 methods.
pub mod IDirect3DLight {
    use super::*;

    com_methods!(
        "IDirect3DLight",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "SetLight",
            "GetLight"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: wine-port dlls/ddraw/light.c d3d_light_QueryInterface (LGPL-2.1-or-later)
    /// Wine: d3d_light_QueryInterface: a FIXME stub answering E_NOINTERFACE for everything
    /// (IUnknown and IDirect3DLight too), *object cleared.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DLight::QueryInterface");
        let _ = is_light(this);
        crate::faked::qi_refused(&ctx.memory, "d3dim", "IDirect3DLight", riid);
        out_ptr(ctx, ppvObject, 0);
        E_NOINTERFACE
    }

    /// Wine: dlls/ddraw/light.c d3d_light_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DLight::AddRef");
        let mut st = lock();
        let Some(l) = st.lights.get_mut(&this) else {
            return 0;
        };
        l.refs = l.refs.saturating_add(1);
        l.refs
    }

    // provenance: wine-port dlls/ddraw/light.c d3d_light_Release (LGPL-2.1-or-later)
    /// Wine: d3d_light_Release: freed at 0 (a viewport holding it holds a reference).
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DLight::Release");
        let left = {
            let mut st = lock();
            let Some(l) = st.lights.get_mut(&this) else {
                return 0;
            };
            l.refs = l.refs.saturating_sub(1);
            let left = l.refs;
            if left == 0 {
                st.lights.remove(&this);
                st.objs.remove(&this);
            }
            left
        };
        if left == 0 {
            heap_free(ctx, this);
        }
        left
    }

    // provenance: wine-port dlls/ddraw/light.c d3d_light_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_light_Initialize: D3D_OK.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _d3d: u32) -> u32 {
        note("IDirect3DLight::Initialize");
        if !is_light(this) {
            return DDERR_INVALIDPARAMS;
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/light.c d3d_light_SetLight (LGPL-2.1-or-later)
    /// Wine: d3d_light_SetLight: D3DLIGHT or D3DLIGHT2 (flags D3DLIGHT_ACTIVE when a D3DLIGHT),
    /// its D3DLIGHT7 (diffuse the color, specular too unless D3DLIGHT_NO_SPECULAR, no ambient);
    /// type 0 or past D3DLIGHT_PARALLELPOINT is DDERR_INVALIDPARAMS.
    #[win32_derive::dllexport]
    pub fn SetLight(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DLight::SetLight");
        if !is_light(this) {
            return DDERR_INVALIDPARAMS;
        }
        let Some(d) = rd_words::<19>(ctx, data) else {
            crate::guest::bad_pointer("IDirect3DLight::SetLight", data);
            return DDERR_INVALIDPARAMS;
        };
        let size = d[0];
        let flags = if size >= 80 {
            rd(ctx, data.wrapping_add(76)).unwrap_or(0)
        } else {
            D3DLIGHT_ACTIVE
        };
        let ty = d[1];
        if ty == 0 || ty > 4 {
            return DDERR_INVALIDPARAMS;
        }
        let color = [d[2], d[3], d[4], d[5]];
        let zero = [0u32; 4];
        let specular = if flags & D3DLIGHT_NO_SPECULAR != 0 {
            zero
        } else {
            color
        };
        // type, diffuse, specular, ambient (0), then position, direction, range .. phi.
        let mut l7 = [0u32; 26];
        for (o, v) in l7.iter_mut().zip(
            std::iter::once(ty)
                .chain(color)
                .chain(specular)
                .chain(zero)
                .chain(d.iter().skip(6).take(13).copied()),
        ) {
            *o = v;
        }
        let mut light = [0u32; 20];
        light[..19].copy_from_slice(&d);
        let mut st = lock();
        if flags & D3DLIGHT_ACTIVE == 0 {
            deactivate(&mut st, this);
        }
        light[19] = flags;
        if let Some(l) = st.lights.get_mut(&this) {
            l.light = light;
            l.light7 = l7;
        }
        activate(&mut st, this);
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/light.c d3d_light_GetLight (LGPL-2.1-or-later)
    /// Wine: d3d_light_GetLight: dwSize bytes of the D3DLIGHT2 as set.
    #[win32_derive::dllexport]
    pub fn GetLight(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DLight::GetLight");
        let Some(size) = rd(ctx, data) else {
            crate::guest::bad_pointer("IDirect3DLight::GetLight", data);
            return DDERR_INVALIDPARAMS;
        };
        let l = lock().lights.get(&this).map(|l| l.light).unwrap_or([0; 20]);
        wr_by_size(ctx, data, &l, size);
        D3D_OK
    }
}
