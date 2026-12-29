//! OLE task allocator COM singleton (`CoGetMalloc` and `IMalloc`), backed by the process heap
//! (`CoTaskMemAlloc` / `CoTaskMemRealloc` / `CoTaskMemFree`).
// provenance-default: wine-informed (dlls/combase/malloc.c behaviour; own structure)

#![allow(non_snake_case)]

use std::sync::Mutex;

use runtime::Context;

use crate::com::{self, com_methods};

const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const E_INVALIDARG: u32 = 0x8007_0057;
const MEMCTX_TASK: u32 = 1;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IMALLOC: [u8; 16] = [2, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

struct MallocSingleton {
    vtable: u32,
    obj: u32,
}

static SINGLETON: Mutex<MallocSingleton> = Mutex::new(MallocSingleton { vtable: 0, obj: 0 });

/// CoGetMalloc: returns the singleton `IMalloc` task allocator when `dwMemContext == MEMCTX_TASK` (1).
// provenance: wine-informed dlls/combase/malloc.c CoGetMalloc
// Wine: dlls/combase/malloc.c CoGetMalloc (dwMemContext != MEMCTX_TASK -> *ppMalloc = NULL, E_INVALIDARG)
#[win32_derive::dllexport]
pub fn CoGetMalloc(ctx: &mut Context, dwMemContext: u32, ppMalloc: u32) -> u32 {
    if ppMalloc == 0 {
        return E_INVALIDARG;
    }
    if dwMemContext != MEMCTX_TASK {
        crate::guest::write_user(&mut ctx.memory, ppMalloc, &0u32.to_le_bytes());
        return E_INVALIDARG;
    }
    let existing = {
        let g = SINGLETON.lock().unwrap_or_else(|e| e.into_inner());
        g.obj
    };
    let obj = if existing != 0 {
        existing
    } else {
        let mut vtable = {
            let g = SINGLETON.lock().unwrap_or_else(|e| e.into_inner());
            g.vtable
        };
        // A 64-bit program's table is kept by the slot's address: a static's, not the copy's.
        static mut TABLE64: u32 = 0;
        let slot = if ctx.cpu.long_mode() {
            std::ptr::addr_of_mut!(TABLE64)
        } else {
            std::ptr::addr_of_mut!(vtable)
        };
        let made = match com::try_new_object_ptr(ctx, "ole32", slot, IMalloc::EXPORTS) {
            Ok(p) => p,
            Err(hr) => {
                crate::guest::write_user(&mut ctx.memory, ppMalloc, &0u32.to_le_bytes());
                return hr;
            }
        };
        let mut g = SINGLETON.lock().unwrap_or_else(|e| e.into_inner());
        g.vtable = vtable;
        if g.obj == 0 {
            g.obj = made;
        }
        g.obj
    };
    if !crate::guest::write_user(&mut ctx.memory, ppMalloc, &obj.to_le_bytes()) {
        crate::guest::bad_pointer("CoGetMalloc", ppMalloc);
        return E_INVALIDARG;
    }
    S_OK
}

pub mod IMalloc {
    use super::*;

    com_methods!(
        "IMalloc",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Alloc",
            "Realloc",
            "Free",
            "GetSize",
            "DidAlloc",
            "HeapMinimize",
        ]
    );

    // Wine: dlls/combase/malloc.c allocator_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        if ppvObject == 0 {
            return E_POINTER;
        }
        let Some(iid) = crate::guest::user_bytes(&ctx.memory, riid, 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            crate::guest::write_user(&mut ctx.memory, ppvObject, &0u32.to_le_bytes());
            return E_NOINTERFACE;
        };
        if iid == IID_IUNKNOWN || iid == IID_IMALLOC {
            crate::guest::write_user(&mut ctx.memory, ppvObject, &this.to_le_bytes());
            S_OK
        } else {
            crate::guest::write_user(&mut ctx.memory, ppvObject, &0u32.to_le_bytes());
            E_NOINTERFACE
        }
    }

    // Wine: dlls/combase/malloc.c allocator_AddRef (singleton returns 2)
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        2
    }

    // Wine: dlls/combase/malloc.c allocator_Release (singleton returns 1)
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    // Wine: dlls/combase/malloc.c allocator_Alloc
    #[win32_derive::dllexport]
    pub fn Alloc(ctx: &mut Context, _this: u32, #[size_t] cb: u32) -> u32 {
        crate::ole32::CoTaskMemAlloc(ctx, cb)
    }

    // Wine: dlls/combase/malloc.c allocator_Realloc
    #[win32_derive::dllexport]
    pub fn Realloc(ctx: &mut Context, _this: u32, pv: u32, #[size_t] cb: u32) -> u32 {
        crate::ole32::CoTaskMemRealloc(ctx, pv, cb)
    }

    // Wine: dlls/combase/malloc.c allocator_Free
    #[win32_derive::dllexport]
    pub fn Free(ctx: &mut Context, _this: u32, pv: u32) {
        crate::ole32::CoTaskMemFree(ctx, pv);
    }

    // Wine: dlls/combase/malloc.c allocator_GetSize (NULL -> (SIZE_T)-1; else HeapSize)
    #[win32_derive::dllexport]
    pub fn GetSize(ctx: &mut Context, _this: u32, pv: u32) -> u32 {
        if pv == 0 {
            return u32::MAX;
        }
        let heap = crate::kernel32::GetProcessHeap(ctx);
        crate::kernel32::HeapSize(ctx, heap, 0, crate::Ptr::new(pv))
    }

    // Wine: dlls/combase/malloc.c allocator_DidAlloc (NULL -> -1; live -> 1; else 0)
    #[win32_derive::dllexport]
    pub fn DidAlloc(ctx: &mut Context, _this: u32, pv: u32) -> i32 {
        if pv == 0 {
            return -1;
        }
        if crate::kernel32::lock()
            .process_heap
            .is_live(&ctx.memory, pv)
        {
            1
        } else {
            0
        }
    }

    // Wine: dlls/combase/malloc.c allocator_HeapMinimize
    #[win32_derive::dllexport]
    pub fn HeapMinimize(_ctx: &mut Context, _this: u32) {}
}
