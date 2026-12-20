// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/material.c d3d_material* (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/material.c:
//   Copyright (c) 2002 Lionel ULMER
//   Copyright (c) 2006 Stefan DÖSINGER
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DMaterial, IDirect3DMaterial2 and IDirect3DMaterial3: one material object (Wine:
//! dlls/ddraw/material.c, struct d3d_material) with three interfaces sharing one reference
//! count; its handle is in the global handle table.

use super::*;
use crate::com::com_methods;

/// Interface `version` (1, 2, 3) of material `id`, made on first use.
fn iface(ctx: &mut Context, id: u32, version: u32) -> Option<u32> {
    let slot = version.checked_sub(1)? as usize;
    let have = lock().materials.get(&id)?.ifaces.get(slot).copied()?;
    if have != 0 {
        return Some(have);
    }
    let this = unsafe {
        match version {
            1 => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial::VTABLE),
                IDirect3DMaterial::EXPORTS,
            ),
            2 => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial2::VTABLE),
                IDirect3DMaterial2::EXPORTS,
            ),
            _ => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial3::VTABLE),
                IDirect3DMaterial3::EXPORTS,
            ),
        }
    }?;
    let mut st = lock();
    st.objs.insert(this, Obj::Material(id, version));
    if let Some(i) = st
        .materials
        .get_mut(&id)
        .and_then(|m| m.ifaces.get_mut(slot))
    {
        *i = this;
    }
    Some(this)
}

// provenance: wine-port dlls/ddraw/material.c d3d_material_create (LGPL-2.1-or-later)
/// Wine: d3d_material_create: a new material (one reference), as interface `version`.
pub fn create(ctx: &mut Context, version: u32) -> Option<u32> {
    // The id is the first interface made; make it, then file the object under it.
    let this = unsafe {
        match version {
            1 => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial::VTABLE),
                IDirect3DMaterial::EXPORTS,
            ),
            2 => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial2::VTABLE),
                IDirect3DMaterial2::EXPORTS,
            ),
            _ => new_iface(
                ctx,
                &mut *std::ptr::addr_of_mut!(IDirect3DMaterial3::VTABLE),
                IDirect3DMaterial3::EXPORTS,
            ),
        }
    }?;
    let mut m = Material {
        refs: 1,
        ..Default::default()
    };
    if let Some(i) = m.ifaces.get_mut(version.saturating_sub(1) as usize) {
        *i = this;
    }
    let mut st = lock();
    st.materials.insert(this, m);
    st.objs.insert(this, Obj::Material(this, version));
    Some(this)
}

fn id_of(this: u32) -> Option<u32> {
    match obj(this)? {
        Obj::Material(id, _) => Some(id),
        _ => None,
    }
}

// provenance: wine-port dlls/ddraw/material.c d3d_material3_QueryInterface (LGPL-2.1-or-later)
/// Wine: d3d_material3_QueryInterface (the others forward to it with the Material3 interface,
/// so IUnknown answers IDirect3DMaterial3).
fn qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
    let id = id_of(this);
    let want = match guid_name_at(ctx, riid) {
        Some("IID_IUnknown" | "IID_IDirect3DMaterial3") => Some(3),
        Some("IID_IDirect3DMaterial2") => Some(2),
        Some("IID_IDirect3DMaterial") => Some(1),
        _ => None,
    };
    let (Some(id), Some(want)) = (id, want) else {
        crate::faked::qi_refused(&ctx.memory, "d3dim", "IDirect3DMaterial", riid);
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    let Some(p) = iface(ctx, id, want) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    addref(this);
    out_ptr(ctx, out, p);
    D3D_OK
}

fn addref(this: u32) -> u32 {
    let Some(id) = id_of(this) else { return 0 };
    let mut st = lock();
    let Some(m) = st.materials.get_mut(&id) else {
        return 0;
    };
    m.refs = m.refs.saturating_add(1);
    m.refs
}

// provenance: wine-port dlls/ddraw/material.c d3d_material3_Release (LGPL-2.1-or-later)
/// Wine: d3d_material3_Release: at 0 its handle is freed with it.
fn release(ctx: &mut Context, this: u32) -> u32 {
    let Some(id) = id_of(this) else { return 0 };
    let mut st = lock();
    let Some(m) = st.materials.get_mut(&id) else {
        return 0;
    };
    m.refs = m.refs.saturating_sub(1);
    let left = m.refs;
    if left == 0 {
        let gone = st.materials.remove(&id).unwrap_or_default();
        for &(_, h) in &gone.device_handles {
            free_handle(&mut st, h, |h| matches!(h, Handle::Material(_)));
        }
        let ifaces: Vec<u32> = gone.ifaces.iter().copied().filter(|&i| i != 0).collect();
        for i in &ifaces {
            st.objs.remove(i);
        }
        drop(st);
        for i in ifaces {
            heap_free(ctx, i);
        }
    }
    left
}

// provenance: wine-port dlls/ddraw/material.c d3d_material3_SetMaterial (LGPL-2.1-or-later)
/// Wine: d3d_material3_SetMaterial: the structure, dwSize bytes of it (zero-filled first).
fn set_material(ctx: &mut Context, this: u32, mat: u32) -> u32 {
    let Some(id) = id_of(this) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some(size) = rd(ctx, mat) else {
        crate::guest::bad_pointer("IDirect3DMaterial::SetMaterial", mat);
        return DDERR_INVALIDPARAMS;
    };
    // Wine copies dwSize bytes whatever it is: more than a D3DMATERIAL is read no further here.
    let n = (size >> 2).min(20) as usize;
    let mut m = [0u32; 20];
    for (i, w) in m.iter_mut().enumerate().take(n) {
        *w = rd(ctx, mat.wrapping_add((i as u32).wrapping_mul(4))).unwrap_or(0);
    }
    if let Some(x) = lock().materials.get_mut(&id) {
        x.mat = m;
    }
    // A material that is the device's current one (D3DLIGHTSTATE_MATERIAL) is applied at the
    // next draw (device.rs apply_material reads it).
    D3D_OK
}

// provenance: wine-port dlls/ddraw/material.c d3d_material3_GetMaterial (LGPL-2.1-or-later)
/// Wine: d3d_material3_GetMaterial: dwSize bytes of the stored structure.
fn get_material(ctx: &mut Context, this: u32, mat: u32) -> u32 {
    let Some(id) = id_of(this) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some(size) = rd(ctx, mat) else {
        crate::guest::bad_pointer("IDirect3DMaterial::GetMaterial", mat);
        return DDERR_INVALIDPARAMS;
    };
    let m = lock().materials.get(&id).map(|m| m.mat).unwrap_or([0; 20]);
    wr_by_size(ctx, mat, &m, size);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/material.c d3d_material3_GetHandle (LGPL-2.1-or-later)
/// Wine: d3d_material3_GetHandle: allocated once, kept until the material dies. Windows instead
/// gives each device its own handle (ddraw1.c:16650, ddraw2.c:16883: todo_wine in Wine), all
/// valid on any device (the tests then use the first device's handle on the second).
fn material_handle(ctx: &mut Context, this: u32, device: u32, handle: u32) -> u32 {
    let Some(id) = id_of(this) else {
        return DDERR_INVALIDPARAMS;
    };
    // The same device through IDirect3DDevice or IDirect3DDevice2 is one device.
    let key = match obj(device) {
        Some(Obj::Device(dev, _)) => dev,
        _ => device,
    };
    let h = {
        let mut st = lock();
        let have = st.materials.get(&id).and_then(|m| {
            m.device_handles
                .iter()
                .find(|&&(d, _)| d == key)
                .map(|&(_, h)| h)
        });
        match have {
            Some(h) => h,
            None => {
                let h = alloc_handle(&mut st, Handle::Material(id));
                if let Some(m) = st.materials.get_mut(&id) {
                    if m.handle == 0 {
                        m.handle = h;
                    }
                    m.device_handles.push((key, h));
                }
                h
            }
        }
    };
    out_ptr(ctx, handle, h);
    D3D_OK
}

/// The D3DMATERIAL of the material behind `handle`.
pub fn by_handle(handle: u32) -> Option<[u32; 20]> {
    let st = lock();
    match super::get_handle(&st, handle)? {
        Handle::Material(id) => st.materials.get(&id).map(|m| m.mat),
        _ => None,
    }
}

/// The material (id) behind `handle`.
pub fn id_by_handle(handle: u32) -> Option<u32> {
    match super::get_handle(&lock(), handle)? {
        Handle::Material(id) => Some(id),
        _ => None,
    }
}

/// Material `id`'s D3DMATERIAL and handle.
pub fn material(id: u32) -> Option<([u32; 20], u32)> {
    lock().materials.get(&id).map(|m| (m.mat, m.handle))
}

/// IDirect3DMaterial (Direct3D 3): 9 methods.
pub mod IDirect3DMaterial {
    use super::*;

    com_methods!(
        "IDirect3DMaterial",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "SetMaterial",
            "GetMaterial",
            "GetHandle",
            "Reserve",
            "Unreserve",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: dlls/ddraw/material.c d3d_material1_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DMaterial::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/material.c d3d_material1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/material.c d3d_material1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial::Release");
        release(ctx, this)
    }

    // provenance: wine-port dlls/ddraw/material.c d3d_material1_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_material1_Initialize: a no-op, D3D_OK.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _d3d: u32) -> u32 {
        note("IDirect3DMaterial::Initialize");
        if id_of(this).is_none() {
            return DDERR_INVALIDPARAMS;
        }
        D3D_OK
    }

    /// Wine: dlls/ddraw/material.c d3d_material1_SetMaterial.
    #[win32_derive::dllexport]
    pub fn SetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial::SetMaterial");
        set_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material1_GetMaterial.
    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial::GetMaterial");
        get_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material1_GetHandle.
    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, device: u32, handle: u32) -> u32 {
        note("IDirect3DMaterial::GetHandle");
        material_handle(ctx, this, device, handle)
    }

    // provenance: wine-port dlls/ddraw/material.c d3d_material1_Reserve (LGPL-2.1-or-later)
    /// Wine: d3d_material1_Reserve: DDERR_UNSUPPORTED ("not implemented", the DirectX 5 SDK).
    #[win32_derive::dllexport]
    pub fn Reserve(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial::Reserve");
        let _ = id_of(this);
        DDERR_UNSUPPORTED
    }

    // provenance: wine-port dlls/ddraw/material.c d3d_material1_Unreserve (LGPL-2.1-or-later)
    /// Wine: d3d_material1_Unreserve: DDERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn Unreserve(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial::Unreserve");
        let _ = id_of(this);
        DDERR_UNSUPPORTED
    }
}

/// IDirect3DMaterial2 (Direct3D 5): 6 methods.
pub mod IDirect3DMaterial2 {
    use super::*;

    com_methods!(
        "IDirect3DMaterial2",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetMaterial",
            "GetMaterial",
            "GetHandle"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: dlls/ddraw/material.c d3d_material2_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DMaterial2::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/material.c d3d_material2_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial2::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/material.c d3d_material2_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial2::Release");
        release(ctx, this)
    }

    /// Wine: dlls/ddraw/material.c d3d_material2_SetMaterial.
    #[win32_derive::dllexport]
    pub fn SetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial2::SetMaterial");
        set_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material2_GetMaterial.
    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial2::GetMaterial");
        get_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material2_GetHandle.
    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, device: u32, handle: u32) -> u32 {
        note("IDirect3DMaterial2::GetHandle");
        material_handle(ctx, this, device, handle)
    }
}

/// IDirect3DMaterial3 (what IUnknown answers): 6 methods.
pub mod IDirect3DMaterial3 {
    use super::*;

    com_methods!(
        "IDirect3DMaterial3",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetMaterial",
            "GetMaterial",
            "GetHandle"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: dlls/ddraw/material.c d3d_material3_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DMaterial3::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/material.c d3d_material3_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial3::AddRef");
        addref(this)
    }

    /// Wine: dlls/ddraw/material.c d3d_material3_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DMaterial3::Release");
        release(ctx, this)
    }

    /// Wine: dlls/ddraw/material.c d3d_material3_SetMaterial.
    #[win32_derive::dllexport]
    pub fn SetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial3::SetMaterial");
        set_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material3_GetMaterial.
    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, this: u32, mat: u32) -> u32 {
        note("IDirect3DMaterial3::GetMaterial");
        get_material(ctx, this, mat)
    }

    /// Wine: dlls/ddraw/material.c d3d_material3_GetHandle.
    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, device: u32, handle: u32) -> u32 {
        note("IDirect3DMaterial3::GetHandle");
        material_handle(ctx, this, device, handle)
    }
}
