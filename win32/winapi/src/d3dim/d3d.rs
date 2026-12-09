// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/ddraw.c d3d1_*/d3d2_* (IDirect3D, IDirect3D2) (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/ddraw.c:
//   Copyright 1997-2000 Marcus Meissner
//   Copyright 1998-2000 Lionel Ulmer
//   Copyright 2000-2001 TransGaming Technologies Inc.
//   Copyright 2006 Stefan Dösinger
//   Copyright 2008 Denver Gingerich
//   Copyright 2007-2008, 2011, 2013 Stefan Dösinger for CodeWeavers
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3D and IDirect3D2: interfaces of the DirectDraw object (Wine: dlls/ddraw/ddraw.c,
//! struct ddraw's IDirect3D_iface and IDirect3D2_iface). Their references are IDirectDraw's
//! (d3d1_AddRef/d3d2_AddRef -> ddraw1_AddRef), QueryInterface is the DirectDraw object's.

use super::*;
use crate::com::com_methods;
use crate::ddraw::ddraw::{
    DdIface, ddraw_addref, ddraw_iface, ddraw_query_interface, ddraw_release,
};

/// IDirectDraw of the live DirectDraw object (what Direct3D's references count on).
fn dd1(ctx: &mut Context) -> Option<u32> {
    ddraw_iface(ctx, DdIface::V1)
}

// provenance: wine-port dlls/ddraw/ddraw.c ddraw7_QueryInterface (LGPL-2.1-or-later)
/// The DirectDraw object's IDirect3D (`version` 1) or IDirect3D2 (2) with a reference added,
/// written to `out` (Wine: ddraw7_QueryInterface's IID_IDirect3D / IID_IDirect3D2 arms).
pub fn query(ctx: &mut Context, version: u32, out: u32) -> u32 {
    let have = {
        let st = lock();
        if version == 1 { st.d3d1 } else { st.d3d2 }
    };
    let this = if have != 0 {
        have
    } else {
        let made = unsafe {
            if version == 1 {
                new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3D::VTABLE),
                    IDirect3D::EXPORTS,
                )
            } else {
                new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3D2::VTABLE),
                    IDirect3D2::EXPORTS,
                )
            }
        };
        let Some(this) = made else {
            out_ptr(ctx, out, 0);
            return E_NOINTERFACE;
        };
        let mut st = lock();
        if version == 1 {
            st.d3d1 = this;
        } else {
            st.d3d2 = this;
        }
        st.objs.insert(this, Obj::D3d(version));
        this
    };
    if let Some(dd) = dd1(ctx) {
        ddraw_addref(dd);
    }
    out_ptr(ctx, out, this);
    D3D_OK
}

fn addref(ctx: &mut Context) -> u32 {
    dd1(ctx).map_or(0, ddraw_addref)
}

fn release(ctx: &mut Context) -> u32 {
    dd1(ctx).map_or(0, ddraw_release)
}

fn qi(ctx: &mut Context, riid: u32, out: u32) -> u32 {
    match dd1(ctx) {
        Some(dd) => ddraw_query_interface(ctx, dd, riid, out) as u32,
        None => {
            out_ptr(ctx, out, 0);
            DDERR_INVALIDOBJECT
        }
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c d3d3_CreateLight (LGPL-2.1-or-later)
/// Wine: d3d3_CreateLight (d3d1/d3d2 forward to it).
fn create_light(ctx: &mut Context, light: u32, outer: u32) -> u32 {
    if outer != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    match super::light::create(ctx) {
        Some(l) => {
            out_ptr(ctx, light, l);
            D3D_OK
        }
        None => DDERR_OUTOFMEMORY,
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c d3d1_CreateMaterial (LGPL-2.1-or-later)
/// Wine: d3d1_CreateMaterial / d3d2_CreateMaterial (no aggregation check there).
fn create_material(ctx: &mut Context, material: u32, version: u32) -> u32 {
    match super::material::create(ctx, version) {
        Some(m) => {
            out_ptr(ctx, material, m);
            D3D_OK
        }
        None => DDERR_OUTOFMEMORY,
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c d3d3_CreateViewport (LGPL-2.1-or-later)
/// Wine: d3d3_CreateViewport.
fn create_viewport(ctx: &mut Context, viewport: u32, outer: u32) -> u32 {
    if outer != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    match super::viewport::create(ctx) {
        Some(v) => {
            out_ptr(ctx, viewport, v);
            D3D_OK
        }
        None => DDERR_OUTOFMEMORY,
    }
}

/// IDirect3D (Direct3D 3): 9 methods.
pub mod IDirect3D {
    use super::*;

    com_methods!(
        "IDirect3D",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "EnumDevices",
            "CreateLight",
            "CreateMaterial",
            "CreateViewport",
            "FindDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_QueryInterface (LGPL-2.1-or-later)
    /// Wine: d3d1_QueryInterface -> ddraw7_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D::QueryInterface");
        qi(ctx, riid, ppvObject)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_AddRef (LGPL-2.1-or-later)
    /// Wine: d3d1_AddRef -> ddraw1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D::AddRef");
        addref(ctx)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_Release (LGPL-2.1-or-later)
    /// Wine: d3d1_Release -> ddraw1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D::Release");
        release(ctx)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d1_Initialize: DDERR_ALREADYINITIALIZED.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _riid: u32) -> u32 {
        note("IDirect3D::Initialize");
        let _ = this;
        DDERR_ALREADYINITIALIZED
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_EnumDevices (LGPL-2.1-or-later)
    /// Wine: d3d1_EnumDevices: descriptions up to dwMinTextureWidth (D3DDEVICEDESC_V1).
    #[win32_derive::dllexport]
    pub fn EnumDevices(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3D::EnumDevices");
        super::caps::enum_devices(ctx, cb, context, 1, super::caps::DESC_V1)
    }

    /// HRESULT (IDirect3DLight **light; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateLight(ctx: &mut Context, _this: u32, light: u32, outer: u32) -> u32 {
        note("IDirect3D::CreateLight");
        create_light(ctx, light, outer)
    }

    /// HRESULT (IDirect3DMaterial **material; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateMaterial(ctx: &mut Context, _this: u32, material: u32, _outer: u32) -> u32 {
        note("IDirect3D::CreateMaterial");
        create_material(ctx, material, 1)
    }

    /// HRESULT (IDirect3DViewport **viewport; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateViewport(ctx: &mut Context, _this: u32, viewport: u32, outer: u32) -> u32 {
        note("IDirect3D::CreateViewport");
        create_viewport(ctx, viewport, outer)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_FindDevice (LGPL-2.1-or-later)
    /// Wine: d3d1_FindDevice.
    #[win32_derive::dllexport]
    pub fn FindDevice(ctx: &mut Context, _this: u32, search: u32, result: u32) -> u32 {
        note("IDirect3D::FindDevice");
        super::caps::find_device(
            ctx,
            search,
            result,
            &[
                "IID_IDirect3DHALDevice",
                "IID_IDirect3DRGBDevice",
                "IID_IDirect3DRampDevice",
            ],
            super::caps::DESC_V1,
        )
    }
}

/// IDirect3D2 (Direct3D 5): 9 methods.
pub mod IDirect3D2 {
    use super::*;

    com_methods!(
        "IDirect3D2",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "EnumDevices",
            "CreateLight",
            "CreateMaterial",
            "CreateViewport",
            "FindDevice",
            "CreateDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_QueryInterface (LGPL-2.1-or-later)
    /// Wine: d3d2_QueryInterface -> ddraw7_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D2::QueryInterface");
        qi(ctx, riid, ppvObject)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_AddRef (LGPL-2.1-or-later)
    /// Wine: d3d2_AddRef -> ddraw1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D2::AddRef");
        addref(ctx)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_Release (LGPL-2.1-or-later)
    /// Wine: d3d2_Release -> ddraw1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D2::Release");
        release(ctx)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_EnumDevices (LGPL-2.1-or-later)
    /// Wine: d3d2_EnumDevices: descriptions up to dwMaxTextureRepeat (D3DDEVICEDESC_V2).
    #[win32_derive::dllexport]
    pub fn EnumDevices(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3D2::EnumDevices");
        super::caps::enum_devices(ctx, cb, context, 2, super::caps::DESC_V2)
    }

    /// HRESULT (IDirect3DLight **light; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateLight(ctx: &mut Context, _this: u32, light: u32, outer: u32) -> u32 {
        note("IDirect3D2::CreateLight");
        create_light(ctx, light, outer)
    }

    /// HRESULT (IDirect3DMaterial2 **material; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateMaterial(ctx: &mut Context, _this: u32, material: u32, _outer: u32) -> u32 {
        note("IDirect3D2::CreateMaterial");
        create_material(ctx, material, 2)
    }

    /// HRESULT (IDirect3DViewport2 **viewport; IUnknown *outer)
    #[win32_derive::dllexport]
    pub fn CreateViewport(ctx: &mut Context, _this: u32, viewport: u32, outer: u32) -> u32 {
        note("IDirect3D2::CreateViewport");
        create_viewport(ctx, viewport, outer)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_FindDevice (LGPL-2.1-or-later)
    /// Wine: d3d2_FindDevice.
    #[win32_derive::dllexport]
    pub fn FindDevice(ctx: &mut Context, _this: u32, search: u32, result: u32) -> u32 {
        note("IDirect3D2::FindDevice");
        super::caps::find_device(
            ctx,
            search,
            result,
            &[
                "IID_IDirect3DHALDevice",
                "IID_IDirect3DMMXDevice",
                "IID_IDirect3DRGBDevice",
                "IID_IDirect3DRampDevice",
            ],
            super::caps::DESC_V2,
        )
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_CreateDevice (LGPL-2.1-or-later)
    /// Wine: d3d2_CreateDevice -> d3d_device_create(version 2, no outer unknown).
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        _this: u32,
        rclsid: u32,
        surface: u32,
        device: u32,
    ) -> u32 {
        note("IDirect3D2::CreateDevice");
        let g = guid_at(ctx, rclsid).unwrap_or([0; 16]);
        super::device::create_v2(ctx, &g, surface, device)
    }
}
