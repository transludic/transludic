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
    DdIface, ddraw_addref, ddraw_iface, ddraw_iface_on, ddraw_query_interface, ddraw_release,
};

/// IDirectDraw of the DirectDraw object that `dd` (any of its interfaces) is, or of the live one
/// when `dd` is 0 (what Direct3D's references count on).
fn dd1_of(ctx: &mut Context, dd: u32) -> Option<u32> {
    if dd == 0 {
        ddraw_iface(ctx, DdIface::V1)
    } else {
        ddraw_iface_on(ctx, dd, DdIface::V1)
    }
}

/// The IDirectDraw of the DirectDraw object an IDirect3D* interface belongs to.
fn dd_of(ctx: &mut Context, this: u32) -> Option<u32> {
    match obj(this) {
        Some(Obj::D3d(_, dd)) => Some(dd),
        // Not one of ours (a test calling with no object): the live DirectDraw object.
        _ => dd1_of(ctx, 0),
    }
}

/// The DirectDraw object (its IDirectDraw) behind IDirect3D* interface `this`, for the device
/// it makes.
pub fn ddraw_of(ctx: &mut Context, this: u32) -> u32 {
    dd_of(ctx, this).unwrap_or(0)
}

// provenance: wine-port dlls/ddraw/ddraw.c ddraw7_QueryInterface (LGPL-2.1-or-later)
/// DirectDraw object `dd`'s (any of its interfaces; 0: the live one) IDirect3D (`version` 1),
/// IDirect3D2 (2) or IDirect3D3 (3) with a reference added, written to `out` (Wine:
/// ddraw7_QueryInterface's IID_IDirect3D* arms: interfaces of that ddraw object).
pub fn query(ctx: &mut Context, version: u32, dd: u32, out: u32) -> u32 {
    // The device's DirectDraw object may be gone: the live one answers, as before devices
    // remembered theirs.
    let Some(dd) = dd1_of(ctx, dd).or_else(|| dd1_of(ctx, 0)) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    let slot = version.clamp(1, 3).saturating_sub(1) as usize;
    let have = lock()
        .d3d_of
        .get(&dd)
        .and_then(|v| v.get(slot).copied())
        .unwrap_or(0);
    let this = if have != 0 {
        have
    } else {
        let made = unsafe {
            match version {
                1 => new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3D::VTABLE),
                    IDirect3D::EXPORTS,
                ),
                2 => new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3D2::VTABLE),
                    IDirect3D2::EXPORTS,
                ),
                _ => new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3D3::VTABLE),
                    IDirect3D3::EXPORTS,
                ),
            }
        };
        let Some(this) = made else {
            out_ptr(ctx, out, 0);
            return E_NOINTERFACE;
        };
        let mut st = lock();
        if let Some(p) = st.d3d_of.entry(dd).or_default().get_mut(slot) {
            *p = this;
        }
        st.objs.insert(this, Obj::D3d(version, dd));
        this
    };
    ddraw_addref(dd);
    out_ptr(ctx, out, this);
    D3D_OK
}

fn addref(ctx: &mut Context, this: u32) -> u32 {
    dd_of(ctx, this).map_or(0, ddraw_addref)
}

fn release(ctx: &mut Context, this: u32) -> u32 {
    dd_of(ctx, this).map_or(0, ddraw_release)
}

fn qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
    match dd_of(ctx, this) {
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
        qi(ctx, _this, riid, ppvObject)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_AddRef (LGPL-2.1-or-later)
    /// Wine: d3d1_AddRef -> ddraw1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D::AddRef");
        addref(ctx, _this)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d1_Release (LGPL-2.1-or-later)
    /// Wine: d3d1_Release -> ddraw1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D::Release");
        release(ctx, _this)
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
    /// Wine: dlls/ddraw/ddraw.c d3d1_CreateLight.
    #[win32_derive::dllexport]
    pub fn CreateLight(ctx: &mut Context, _this: u32, light: u32, outer: u32) -> u32 {
        note("IDirect3D::CreateLight");
        create_light(ctx, light, outer)
    }

    /// HRESULT (IDirect3DMaterial **material; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d1_CreateMaterial.
    #[win32_derive::dllexport]
    pub fn CreateMaterial(ctx: &mut Context, _this: u32, material: u32, _outer: u32) -> u32 {
        note("IDirect3D::CreateMaterial");
        create_material(ctx, material, 1)
    }

    /// HRESULT (IDirect3DViewport **viewport; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d1_CreateViewport.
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
        qi(ctx, _this, riid, ppvObject)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_AddRef (LGPL-2.1-or-later)
    /// Wine: d3d2_AddRef -> ddraw1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D2::AddRef");
        addref(ctx, _this)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_Release (LGPL-2.1-or-later)
    /// Wine: d3d2_Release -> ddraw1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D2::Release");
        release(ctx, _this)
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d2_EnumDevices (LGPL-2.1-or-later)
    /// Wine: d3d2_EnumDevices: descriptions up to dwMaxTextureRepeat (D3DDEVICEDESC_V2).
    #[win32_derive::dllexport]
    pub fn EnumDevices(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3D2::EnumDevices");
        super::caps::enum_devices(ctx, cb, context, 2, super::caps::DESC_V2)
    }

    /// HRESULT (IDirect3DLight **light; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d2_CreateLight.
    #[win32_derive::dllexport]
    pub fn CreateLight(ctx: &mut Context, _this: u32, light: u32, outer: u32) -> u32 {
        note("IDirect3D2::CreateLight");
        create_light(ctx, light, outer)
    }

    /// HRESULT (IDirect3DMaterial2 **material; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d2_CreateMaterial.
    #[win32_derive::dllexport]
    pub fn CreateMaterial(ctx: &mut Context, _this: u32, material: u32, _outer: u32) -> u32 {
        note("IDirect3D2::CreateMaterial");
        create_material(ctx, material, 2)
    }

    /// HRESULT (IDirect3DViewport2 **viewport; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d2_CreateViewport.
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
        let dd = ddraw_of(ctx, _this);
        super::device::create_v2(ctx, &g, surface, device, dd)
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c d3d3_* (LGPL-2.1-or-later)
/// IDirect3D3 (Direct3D 6's) of a crate::ddraw DirectDraw object: references and
/// QueryInterface are IDirectDraw's, as Wine's d3d3_*; lights, materials, viewports and
/// IDirect3DDevice3 devices are this module's; vertex buffers are crate::d3d6's (faked: see
/// CreateVertexBuffer).
pub mod IDirect3D3 {
    use super::*;

    com_methods!(
        "IDirect3D3",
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
            "CreateVertexBuffer",
            "EnumZBufferFormats",
            "EvictManagedTextures",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: d3d3_QueryInterface -> ddraw7_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D3::QueryInterface");
        qi(ctx, _this, riid, ppvObject)
    }

    /// Wine: d3d3_AddRef -> ddraw1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D3::AddRef");
        addref(ctx, _this)
    }

    /// Wine: d3d3_Release -> ddraw1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D3::Release");
        release(ctx, _this)
    }

    /// Wine: d3d3_EnumDevices: version 3 (no Ramp device), whole D3DDEVICEDESCs.
    #[win32_derive::dllexport]
    pub fn EnumDevices(ctx: &mut Context, _this: u32, cb: u32, context: u32) -> u32 {
        note("IDirect3D3::EnumDevices");
        super::caps::enum_devices(ctx, cb, context, 3, super::caps::DESC_V3)
    }

    /// HRESULT (IDirect3DLight **light; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d3_CreateLight.
    #[win32_derive::dllexport]
    pub fn CreateLight(ctx: &mut Context, _this: u32, light: u32, outer: u32) -> u32 {
        note("IDirect3D3::CreateLight");
        create_light(ctx, light, outer)
    }

    /// Wine: d3d3_CreateMaterial: no aggregation; an IDirect3DMaterial3.
    #[win32_derive::dllexport]
    pub fn CreateMaterial(ctx: &mut Context, _this: u32, material: u32, outer: u32) -> u32 {
        note("IDirect3D3::CreateMaterial");
        if outer != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        create_material(ctx, material, 3)
    }

    /// HRESULT (IDirect3DViewport3 **viewport; IUnknown *outer)
    /// Wine: dlls/ddraw/ddraw.c d3d3_CreateViewport.
    #[win32_derive::dllexport]
    pub fn CreateViewport(ctx: &mut Context, _this: u32, viewport: u32, outer: u32) -> u32 {
        note("IDirect3D3::CreateViewport");
        create_viewport(ctx, viewport, outer)
    }

    /// Wine: d3d3_FindDevice.
    #[win32_derive::dllexport]
    pub fn FindDevice(ctx: &mut Context, _this: u32, search: u32, result: u32) -> u32 {
        note("IDirect3D3::FindDevice");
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
            super::caps::DESC_V3,
        )
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d3_CreateDevice (LGPL-2.1-or-later)
    /// Wine: d3d3_CreateDevice: no aggregation; d3d_device_create(version 3) on the
    /// IDirectDrawSurface4, its IDirect3DDevice3 out (NULL on failure).
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        _this: u32,
        rclsid: u32,
        surface: u32,
        device: u32,
        outer: u32,
    ) -> u32 {
        note("IDirect3D3::CreateDevice");
        if outer != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        let g = guid_at(ctx, rclsid).unwrap_or([0; 16]);
        let dd = ddraw_of(ctx, _this);
        super::device::create_v3(ctx, &g, surface, device, dd)
    }

    /// Wine: d3d3_CreateVertexBuffer. A vertex buffer is device-independent memory: crate::d3d6's
    /// (IDirect3DVertexBuffer), when the program's layout has its methods; otherwise refused.
    /// Either way faked: d3d6's buffer doesn't keep the caps Wine's does, and a refused call
    /// leaves *buffer as the program had it (Wine's d3d3_CreateVertexBuffer on any failure).
    #[win32_derive::dllexport]
    pub fn CreateVertexBuffer(
        ctx: &mut Context,
        this: u32,
        desc: u32,
        buffer: u32,
        flags: u32,
        outer: u32,
    ) -> u32 {
        note("IDirect3D3::CreateVertexBuffer");
        let vb = crate::d3d6::IDirect3DVertexBuffer::EXPORTS;
        let vtable = unsafe { *std::ptr::addr_of!(crate::d3d6::IDirect3DVertexBuffer::VTABLE) };
        // Wine: d3d3_CreateVertexBuffer: aggregation, then a NULL out or desc, first.
        if outer != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        if buffer == 0 || desc == 0 {
            return DDERR_INVALIDPARAMS;
        }
        // A buffer crate::d3d6 would refuse (past its 64 MB cap, issue 1036, or a size that
        // wraps) needs 65535+ vertices: D3DERR_TOOMANYVERTICES, the Windows drivers'
        // 16-bit-index limit that Wine's ddraw4.c test_draw_timing accepts and retries with
        // 65534 (Microsoft behaviour first). Wine allocates the buffer, or for a wrapped size
        // fails in wined3d: faked "differs".
        if let Some([_, _, fvf, count]) = crate::Ptr::<[u32; 4]>::new(desc).read(&ctx.memory) {
            let (_, stride) = crate::d3d9::backend::fvf_elements(fvf);
            if count >= 0xffff && stride.checked_mul(count).is_none_or(|n| n > 64 << 20) {
                crate::faked::faked!(
                    kind: "differs",
                    "d3dim",
                    "IDirect3D3::CreateVertexBuffer past 64 MB or wrapping: D3DERR_TOOMANYVERTICES (Windows drivers' 64k limit; Wine makes the buffer or fails in wined3d)"
                );
                // *buffer is left alone, as Wine's d3d3_CreateVertexBuffer on any failure.
                return D3DERR_TOOMANYVERTICES;
            }
        }
        if crate::com::can_make(crate::d3d6::DLL, vtable, vb) {
            crate::faked::faked!(
                "d3dim",
                "IDirect3D3::CreateVertexBuffer on a crate::ddraw object: crate::d3d6's vertex buffer (no caps kept, unlike Wine's)"
            );
            return crate::d3d6::IDirect3D3::CreateVertexBuffer(
                ctx, this, desc, buffer, flags, outer,
            );
        }
        crate::faked::faked!(
            "d3dim",
            "IDirect3D3::CreateVertexBuffer on a crate::ddraw object: refused, no IDirect3DVertexBuffer in this layout (Wine makes one)"
        );
        DDERR_INVALIDPARAMS
    }

    // provenance: wine-port dlls/ddraw/ddraw.c d3d3_EnumZBufferFormats (LGPL-2.1-or-later)
    /// Wine: d3d3_EnumZBufferFormats -> d3d7_EnumZBufferFormats: the depth formats, whatever
    /// the device GUID (Wine asks wined3d per device type; every type has the same here).
    #[win32_derive::dllexport]
    pub fn EnumZBufferFormats(
        ctx: &mut Context,
        _this: u32,
        _device_iid: u32,
        cb: u32,
        context: u32,
    ) -> u32 {
        note("IDirect3D3::EnumZBufferFormats");
        super::caps::enum_z_formats(ctx, cb, context)
    }

    /// Wine: d3d3_EvictManagedTextures -> d3d7_EvictManagedTextures: D3D_OK (nothing managed
    /// here to evict).
    #[win32_derive::dllexport]
    pub fn EvictManagedTextures(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D3::EvictManagedTextures");
        D3D_OK
    }
}
