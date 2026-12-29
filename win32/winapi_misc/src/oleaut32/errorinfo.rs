//! OLE Automation error info (`CreateErrorInfo`, `SetErrorInfo`, `GetErrorInfo`) and the
//! `IErrorInfo` / `ICreateErrorInfo` / `ISupportErrorInfo` COM object, with per-thread storage
//! keyed by `ctx.thread_id`.
// provenance-default: wine-informed (dlls/combase/errorinfo.c behaviour; own structure)

#![allow(non_snake_case)]

use std::sync::Mutex;

use runtime::Context;

use crate::com::{self, com_methods};
use crate::fxhash::FxHashMap as HashMap;

use super::alloc_bstr_units;

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
// {1CF2B120-547D-101B-8E65-08002B2BD119}
const IID_IERRORINFO: [u8; 16] = [
    0x20, 0xb1, 0xf2, 0x1c, 0x7d, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];
// {22F03340-547D-101B-8E65-08002B2BD119}
const IID_ICREATEERRORINFO: [u8; 16] = [
    0x40, 0x33, 0xf0, 0x22, 0x7d, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];
// {DF0B3D60-548F-101B-8E65-08002B2BD119}
const IID_ISUPPORTERRORINFO: [u8; 16] = [
    0x60, 0x3d, 0x0b, 0xdf, 0x8f, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];

struct ErrorInfoData {
    refs: u32,
    err_ptr: u32,
    create_ptr: u32,
    support_ptr: u32,
    guid: [u8; 16],
    source: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
    help_file: Option<Vec<u16>>,
    help_context: u32,
}

#[derive(Default)]
struct ErrorInfoState {
    err_vtable: u32,
    create_vtable: u32,
    support_vtable: u32,
    next_id: u32,
    objects: HashMap<u32, ErrorInfoData>,
    /// Any interface pointer (err_ptr, create_ptr, support_ptr) -> object id.
    ptr_to_id: HashMap<u32, u32>,
    /// Per-thread current IErrorInfo* (thread_id -> guest pointer).
    thread_slots: HashMap<u32, u32>,
}

static STATE: Mutex<Option<ErrorInfoState>> = Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut ErrorInfoState) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

fn read_wstr_opt(ctx: &Context, call: &'static str, ptr: u32) -> Result<Option<Vec<u16>>, u32> {
    if ptr == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut off = 0u32;
    loop {
        let Some(addr) = ptr.checked_add(off) else {
            crate::guest::bad_pointer(call, ptr);
            return Err(E_INVALIDARG);
        };
        let Some(unit) = crate::guest::user_bytes(&ctx.memory, addr, 2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_le_bytes)
        else {
            crate::guest::bad_pointer(call, ptr);
            return Err(E_INVALIDARG);
        };
        if unit == 0 {
            break;
        }
        out.push(unit);
        let Some(next) = off.checked_add(2) else {
            crate::guest::bad_pointer(call, ptr);
            return Err(E_INVALIDARG);
        };
        off = next;
    }
    Ok(Some(out))
}

fn get_bstr_field(
    ctx: &mut Context,
    this: u32,
    out_ptr: u32,
    extract: impl FnOnce(&ErrorInfoData) -> Option<Vec<u16>>,
) -> u32 {
    if out_ptr == 0 {
        return E_INVALIDARG;
    }
    let Some(text) = state(|s| {
        let &id = s.ptr_to_id.get(&this)?;
        s.objects.get(&id).map(extract)
    }) else {
        return E_INVALIDARG;
    };
    let bstr = match text {
        None => 0,
        Some(units) => {
            let b = alloc_bstr_units(ctx, &units);
            if b == 0 {
                return E_OUTOFMEMORY;
            }
            b
        }
    };
    if !crate::guest::write_ptr(ctx, out_ptr, bstr.into()) {
        super::ordinal6(ctx, bstr);
        return E_INVALIDARG;
    }
    S_OK
}

fn qi_common(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    if ppv == 0 {
        return E_POINTER;
    }
    crate::guest::write_ptr(ctx, ppv, 0);
    let Some(iid) =
        crate::guest::user_bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
    else {
        return E_NOINTERFACE;
    };
    let target = state(|s| {
        let &id = s.ptr_to_id.get(&this)?;
        let obj = s.objects.get_mut(&id)?;
        let out = if iid == IID_IUNKNOWN || iid == IID_IERRORINFO {
            obj.err_ptr
        } else if iid == IID_ICREATEERRORINFO {
            obj.create_ptr
        } else if iid == IID_ISUPPORTERRORINFO {
            obj.support_ptr
        } else {
            return None;
        };
        obj.refs = obj.refs.saturating_add(1);
        Some(out)
    });
    match target {
        Some(ptr) => {
            crate::guest::write_ptr(ctx, ppv, ptr.into());
            S_OK
        }
        None => E_NOINTERFACE,
    }
}

fn addref_common(this: u32) -> u32 {
    state(|s| {
        let Some(&id) = s.ptr_to_id.get(&this) else {
            return 0;
        };
        let Some(obj) = s.objects.get_mut(&id) else {
            return 0;
        };
        obj.refs = obj.refs.saturating_add(1);
        obj.refs
    })
}

fn release_common(ctx: &mut Context, this: u32) -> u32 {
    let freed = state(|s| {
        let Some(&id) = s.ptr_to_id.get(&this) else {
            return (0, None);
        };
        let Some(obj) = s.objects.get_mut(&id) else {
            return (0, None);
        };
        obj.refs = obj.refs.saturating_sub(1);
        let left = obj.refs;
        if left == 0 {
            if let Some(dead) = s.objects.remove(&id) {
                s.ptr_to_id.remove(&dead.err_ptr);
                s.ptr_to_id.remove(&dead.create_ptr);
                s.ptr_to_id.remove(&dead.support_ptr);
                return (0, Some([dead.err_ptr, dead.create_ptr, dead.support_ptr]));
            }
        }
        (left, None)
    });
    if let Some(ptrs) = freed.1 {
        let k = crate::kernel32::lock();
        for p in ptrs {
            if p != 0 {
                k.process_heap.free(&mut ctx.memory, p);
            }
        }
    }
    freed.0
}

fn is_ours(ptr: u32) -> bool {
    state(|s| s.ptr_to_id.contains_key(&ptr))
}

/// CreateErrorInfo (ordinal 202): creates a new OLE error info COM object and returns its
/// `ICreateErrorInfo` interface pointer in `*pperrinfo`.
// provenance: wine-informed dlls/combase/errorinfo.c CreateErrorInfo
// Wine: dlls/combase/errorinfo.c CreateErrorInfo
#[win32_derive::dllexport]
pub fn CreateErrorInfo(ctx: &mut Context, pperrinfo: u32) -> u32 {
    if pperrinfo == 0 {
        return E_INVALIDARG;
    }
    let (mut err_vt, mut create_vt, mut support_vt) =
        state(|s| (s.err_vtable, s.create_vtable, s.support_vtable));
    // A 64-bit program's tables are kept by the slot's address: statics', not the copies'.
    static mut ERR_TABLE64: u32 = 0;
    static mut CREATE_TABLE64: u32 = 0;
    static mut SUPPORT_TABLE64: u32 = 0;
    let (err_slot, create_slot, support_slot) = if ctx.cpu.long_mode() {
        (
            std::ptr::addr_of_mut!(ERR_TABLE64),
            std::ptr::addr_of_mut!(CREATE_TABLE64),
            std::ptr::addr_of_mut!(SUPPORT_TABLE64),
        )
    } else {
        (
            std::ptr::addr_of_mut!(err_vt),
            std::ptr::addr_of_mut!(create_vt),
            std::ptr::addr_of_mut!(support_vt),
        )
    };
    // SAFETY: a static, or (32-bit) a local of this call.
    let err_ptr =
        match unsafe { com::try_new_object_at(ctx, "oleaut32", err_slot, IErrorInfo::EXPORTS) } {
            Ok(p) => p,
            Err(hr) => {
                crate::guest::write_ptr(ctx, pperrinfo, 0);
                return hr;
            }
        };
    // SAFETY: a static, or (32-bit) a local of this call.
    let create_ptr = match unsafe {
        com::try_new_object_at(ctx, "oleaut32", create_slot, ICreateErrorInfo::EXPORTS)
    } {
        Ok(p) => p,
        Err(hr) => {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, err_ptr);
            crate::guest::write_ptr(ctx, pperrinfo, 0);
            return hr;
        }
    };
    // SAFETY: a static, or (32-bit) a local of this call.
    let support_ptr = match unsafe {
        com::try_new_object_at(ctx, "oleaut32", support_slot, ISupportErrorInfo::EXPORTS)
    } {
        Ok(p) => p,
        Err(hr) => {
            let k = crate::kernel32::lock();
            k.process_heap.free(&mut ctx.memory, err_ptr);
            k.process_heap.free(&mut ctx.memory, create_ptr);
            drop(k);
            crate::guest::write_ptr(ctx, pperrinfo, 0);
            return hr;
        }
    };
    if !crate::guest::write_ptr(ctx, pperrinfo, create_ptr.into()) {
        let k = crate::kernel32::lock();
        k.process_heap.free(&mut ctx.memory, err_ptr);
        k.process_heap.free(&mut ctx.memory, create_ptr);
        k.process_heap.free(&mut ctx.memory, support_ptr);
        drop(k);
        crate::guest::bad_pointer("CreateErrorInfo", pperrinfo);
        return E_INVALIDARG;
    }
    state(|s| {
        s.err_vtable = err_vt;
        s.create_vtable = create_vt;
        s.support_vtable = support_vt;
        s.next_id = s.next_id.wrapping_add(1);
        let id = s.next_id;
        s.ptr_to_id.insert(err_ptr, id);
        s.ptr_to_id.insert(create_ptr, id);
        s.ptr_to_id.insert(support_ptr, id);
        s.objects.insert(
            id,
            ErrorInfoData {
                refs: 1,
                err_ptr,
                create_ptr,
                support_ptr,
                guid: [0; 16],
                source: None,
                description: None,
                help_file: None,
                help_context: 0,
            },
        );
    });
    S_OK
}

/// CreateErrorInfo by ordinal (202).
// Wine: dlls/oleaut32/oleaut32.spec 202 CreateErrorInfo
#[win32_derive::dllexport]
pub fn ordinal202(ctx: &mut Context, pperrinfo: u32) -> u32 {
    CreateErrorInfo(ctx, pperrinfo)
}

/// Release and clear the exiting thread's active `IErrorInfo` slot, invoked from
/// `ole32::thread_exiting` (Wine: `com_cleanup_tlsdata`).
pub(super) fn thread_exiting(ctx: &mut Context) {
    let old = state(|s| s.thread_slots.remove(&ctx.thread_id)).unwrap_or(0);
    if old != 0 {
        if is_ours(old) {
            release_common(ctx, old);
        } else {
            crate::ole32::guest_method(ctx, old, 2, &[]);
        }
    }
}

/// SetErrorInfo (ordinal 201): sets the calling thread's error object (`perrinfo` AddRef'd;
/// previous error object Released; NULL clears the slot).
// provenance: wine-informed dlls/combase/errorinfo.c SetErrorInfo
// Wine: dlls/combase/errorinfo.c SetErrorInfo
#[win32_derive::dllexport]
pub fn SetErrorInfo(ctx: &mut Context, dwReserved: u32, perrinfo: u32) -> u32 {
    if dwReserved != 0 {
        return E_INVALIDARG;
    }
    if perrinfo != 0 {
        crate::ole32::register_errorinfo_thread_exit(thread_exiting);
    }
    // AddRef new before releasing old so re-setting the same object stays alive.
    if perrinfo != 0 {
        if is_ours(perrinfo) {
            addref_common(perrinfo);
        } else {
            crate::ole32::guest_method(ctx, perrinfo, 1, &[]);
        }
    }
    let old = state(|s| {
        if perrinfo != 0 {
            s.thread_slots.insert(ctx.thread_id, perrinfo)
        } else {
            s.thread_slots.remove(&ctx.thread_id)
        }
    })
    .unwrap_or(0);
    if old != 0 {
        if is_ours(old) {
            release_common(ctx, old);
        } else {
            crate::ole32::guest_method(ctx, old, 2, &[]);
        }
    }
    S_OK
}

/// SetErrorInfo by ordinal (201).
// Wine: dlls/oleaut32/oleaut32.spec 201 SetErrorInfo
#[win32_derive::dllexport]
pub fn ordinal201(ctx: &mut Context, dwReserved: u32, perrinfo: u32) -> u32 {
    SetErrorInfo(ctx, dwReserved, perrinfo)
}

/// GetErrorInfo (ordinal 200): returns and clears the calling thread's error object (`S_OK`
/// transferring ownership when set; `*pperrinfo = NULL` and `S_FALSE` when none is set).
// provenance: wine-informed dlls/combase/errorinfo.c GetErrorInfo
// Wine: dlls/combase/errorinfo.c GetErrorInfo
#[win32_derive::dllexport]
pub fn GetErrorInfo(ctx: &mut Context, dwReserved: u32, pperrinfo: u32) -> u32 {
    if dwReserved != 0 || pperrinfo == 0 {
        return E_INVALIDARG;
    }
    let cur = state(|s| s.thread_slots.remove(&ctx.thread_id)).unwrap_or(0);
    if !crate::guest::write_ptr(ctx, pperrinfo, cur.into()) {
        if cur != 0 {
            state(|s| {
                s.thread_slots.insert(ctx.thread_id, cur);
            });
        }
        crate::guest::bad_pointer("GetErrorInfo", pperrinfo);
        return E_INVALIDARG;
    }
    if cur == 0 { S_FALSE } else { S_OK }
}

/// GetErrorInfo by ordinal (200).
// Wine: dlls/oleaut32/oleaut32.spec 200 GetErrorInfo
#[win32_derive::dllexport]
pub fn ordinal200(ctx: &mut Context, dwReserved: u32, pperrinfo: u32) -> u32 {
    GetErrorInfo(ctx, dwReserved, pperrinfo)
}

pub mod IErrorInfo {
    use super::*;

    com_methods!(
        "IErrorInfo",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetGUID",
            "GetSource",
            "GetDescription",
            "GetHelpFile",
            "GetHelpContext",
        ]
    );

    // Wine: dlls/combase/errorinfo.c errorinfo_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        qi_common(ctx, this, riid, ppv)
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        addref_common(this)
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release_common(ctx, this)
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_GetGUID
    #[win32_derive::dllexport]
    pub fn GetGUID(ctx: &mut Context, this: u32, pGUID: u32) -> u32 {
        if pGUID == 0 {
            return E_INVALIDARG;
        }
        let Some(guid) = state(|s| {
            let &id = s.ptr_to_id.get(&this)?;
            s.objects.get(&id).map(|o| o.guid)
        }) else {
            return E_INVALIDARG;
        };
        if !crate::guest::write_user(&mut ctx.memory, pGUID, &guid) {
            return E_INVALIDARG;
        }
        S_OK
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_GetSource
    #[win32_derive::dllexport]
    pub fn GetSource(ctx: &mut Context, this: u32, pBstrSource: u32) -> u32 {
        get_bstr_field(ctx, this, pBstrSource, |o| o.source.clone())
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_GetDescription
    #[win32_derive::dllexport]
    pub fn GetDescription(ctx: &mut Context, this: u32, pBstrDescription: u32) -> u32 {
        get_bstr_field(ctx, this, pBstrDescription, |o| o.description.clone())
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_GetHelpFile
    #[win32_derive::dllexport]
    pub fn GetHelpFile(ctx: &mut Context, this: u32, pBstrHelpFile: u32) -> u32 {
        get_bstr_field(ctx, this, pBstrHelpFile, |o| o.help_file.clone())
    }

    // Wine: dlls/combase/errorinfo.c errorinfo_GetHelpContext
    #[win32_derive::dllexport]
    pub fn GetHelpContext(ctx: &mut Context, this: u32, pdwHelpContext: u32) -> u32 {
        if pdwHelpContext == 0 {
            return E_INVALIDARG;
        }
        let Some(hc) = state(|s| {
            let &id = s.ptr_to_id.get(&this)?;
            s.objects.get(&id).map(|o| o.help_context)
        }) else {
            return E_INVALIDARG;
        };
        if !crate::guest::write_user(&mut ctx.memory, pdwHelpContext, &hc.to_le_bytes()) {
            return E_INVALIDARG;
        }
        S_OK
    }
}

pub mod ICreateErrorInfo {
    use super::*;

    com_methods!(
        "ICreateErrorInfo",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetGUID",
            "SetSource",
            "SetDescription",
            "SetHelpFile",
            "SetHelpContext",
        ]
    );

    // Wine: dlls/combase/errorinfo.c create_errorinfo_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        qi_common(ctx, this, riid, ppv)
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        addref_common(this)
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release_common(ctx, this)
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_SetGUID
    #[win32_derive::dllexport]
    pub fn SetGUID(ctx: &mut Context, this: u32, rguid: u32) -> u32 {
        let Some(guid) = crate::guest::user_bytes(&ctx.memory, rguid, 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            return E_INVALIDARG;
        };
        state(|s| {
            if let Some(&id) = s.ptr_to_id.get(&this)
                && let Some(obj) = s.objects.get_mut(&id)
            {
                obj.guid = guid;
            }
        });
        S_OK
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_SetSource
    #[win32_derive::dllexport]
    pub fn SetSource(ctx: &mut Context, this: u32, szSource: u32) -> u32 {
        let text = match read_wstr_opt(ctx, "ICreateErrorInfo::SetSource", szSource) {
            Ok(t) => t,
            Err(hr) => return hr,
        };
        state(|s| {
            if let Some(&id) = s.ptr_to_id.get(&this)
                && let Some(obj) = s.objects.get_mut(&id)
            {
                obj.source = text;
            }
        });
        S_OK
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_SetDescription
    #[win32_derive::dllexport]
    pub fn SetDescription(ctx: &mut Context, this: u32, szDescription: u32) -> u32 {
        let text = match read_wstr_opt(ctx, "ICreateErrorInfo::SetDescription", szDescription) {
            Ok(t) => t,
            Err(hr) => return hr,
        };
        state(|s| {
            if let Some(&id) = s.ptr_to_id.get(&this)
                && let Some(obj) = s.objects.get_mut(&id)
            {
                obj.description = text;
            }
        });
        S_OK
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_SetHelpFile
    #[win32_derive::dllexport]
    pub fn SetHelpFile(ctx: &mut Context, this: u32, szHelpFile: u32) -> u32 {
        let text = match read_wstr_opt(ctx, "ICreateErrorInfo::SetHelpFile", szHelpFile) {
            Ok(t) => t,
            Err(hr) => return hr,
        };
        state(|s| {
            if let Some(&id) = s.ptr_to_id.get(&this)
                && let Some(obj) = s.objects.get_mut(&id)
            {
                obj.help_file = text;
            }
        });
        S_OK
    }

    // Wine: dlls/combase/errorinfo.c create_errorinfo_SetHelpContext
    #[win32_derive::dllexport]
    pub fn SetHelpContext(_ctx: &mut Context, this: u32, dwHelpContext: u32) -> u32 {
        state(|s| {
            if let Some(&id) = s.ptr_to_id.get(&this)
                && let Some(obj) = s.objects.get_mut(&id)
            {
                obj.help_context = dwHelpContext;
            }
        });
        S_OK
    }
}

pub mod ISupportErrorInfo {
    use super::*;

    com_methods!(
        "ISupportErrorInfo",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "InterfaceSupportsErrorInfo",
        ]
    );

    // Wine: dlls/combase/errorinfo.c support_errorinfo_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        qi_common(ctx, this, riid, ppv)
    }

    // Wine: dlls/combase/errorinfo.c support_errorinfo_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        addref_common(this)
    }

    // Wine: dlls/combase/errorinfo.c support_errorinfo_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release_common(ctx, this)
    }

    // Wine: dlls/combase/errorinfo.c support_errorinfo_InterfaceSupportsErrorInfo
    #[win32_derive::dllexport]
    pub fn InterfaceSupportsErrorInfo(ctx: &mut Context, this: u32, riid: u32) -> u32 {
        let Some(iid) = crate::guest::user_bytes(&ctx.memory, riid, 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            return S_FALSE;
        };
        let matches = state(|s| {
            let &id = s.ptr_to_id.get(&this)?;
            s.objects.get(&id).map(|o| o.guid == iid)
        })
        .unwrap_or(false);
        if matches { S_OK } else { S_FALSE }
    }
}
