//! IKsPropertySet on DirectSound buffers (IDirectSoundBuffer::QueryInterface(IID_IKsPropertySet))
//! as Wine's: no property set is supported (EAX, ZoomFX...: E_PROP_ID_UNSUPPORTED), which is how
//! a program learns there is no hardware extension. Its own pseudo-DLL, "dsound_propset", so
//! dsound's importers keep their builtin numbering; a program translated whole opts in with
//! "dynamic dsound_propset", and without it the interface is refused as before (logged).
// Wine: dlls/dsound/buffer.c IKsPropertySetImpl_*
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
};

pub const DLL: &str = "dsound_propset";

const E_PROP_ID_UNSUPPORTED: u32 = 0x8007_0490;

/// Each property-set object: its buffer and its own reference count (Wine's refiks).
static OBJECTS: std::sync::Mutex<Option<HashMap<u32, (u32, u32)>>> = std::sync::Mutex::new(None);

fn objects<R>(f: impl FnOnce(&mut HashMap<u32, (u32, u32)>) -> R) -> R {
    let mut g = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

/// The buffer's IKsPropertySet, with one more reference; None when its methods aren't
/// registered (a compiled program that didn't opt in).
pub fn for_buffer(ctx: &mut Context, buffer: u32) -> Option<u32> {
    let existing = objects(|o| {
        o.iter_mut().find(|(_, v)| v.0 == buffer).map(|(&k, v)| {
            v.1 = v.1.saturating_add(1);
            k
        })
    });
    if existing.is_some() {
        return existing;
    }
    let built = unsafe { *std::ptr::addr_of!(IKsPropertySet::VTABLE) } != 0;
    let registered = built
        || IKsPropertySet::EXPORTS
            .iter()
            .all(|m| crate::kernel32::lookup_export(DLL, m).is_some());
    if !registered {
        return None;
    }
    let obj = IKsPropertySet::new(ctx);
    objects(|o| o.insert(obj, (buffer, 1)));
    Some(obj)
}

pub mod IKsPropertySet {
    use super::*;

    com_methods!(
        "IKsPropertySet",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Get",
            "Set",
            "QuerySupport"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// The buffer's QueryInterface, as the buffer's own vtable answers it: a DirectSoundCreate8
    /// buffer's grants IDirectSoundBuffer8 (issue 1984: the DS1 one refused it).
    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_QueryInterface (IDirectSoundBuffer8_QueryInterface)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        let buffer = objects(|o| o.get(&this).map(|v| v.0)).unwrap_or(0);
        crate::dsound8::query_as_buffer(ctx, buffer, riid, ppv)
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        objects(|o| {
            o.get_mut(&this).map_or(0, |v| {
                v.1 = v.1.saturating_add(1);
                v.1
            })
        })
    }

    /// The count drops; the object stays with its buffer (Wine's frees a secondary buffer when
    /// all its interfaces are released; the buffer's own Release does that here).
    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        objects(|o| {
            o.get_mut(&this).map_or(0, |v| {
                v.1 = v.1.saturating_sub(1);
                v.1
            })
        })
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_Get
    #[win32_derive::dllexport]
    pub fn Get(
        _ctx: &mut Context,
        _this: u32,
        _guidPropSet: u32,
        _dwPropID: u32,
        _pInstanceData: u32,
        _cbInstanceData: u32,
        _pPropData: u32,
        _cbPropData: u32,
        _pcbReturned: u32,
    ) -> u32 {
        E_PROP_ID_UNSUPPORTED
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_Set
    #[win32_derive::dllexport]
    pub fn Set(
        _ctx: &mut Context,
        _this: u32,
        _guidPropSet: u32,
        _dwPropID: u32,
        _pInstanceData: u32,
        _cbInstanceData: u32,
        _pPropData: u32,
        _cbPropData: u32,
    ) -> u32 {
        E_PROP_ID_UNSUPPORTED
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_QuerySupport
    #[win32_derive::dllexport]
    pub fn QuerySupport(
        _ctx: &mut Context,
        _this: u32,
        _guidPropSet: u32,
        _dwPropID: u32,
        _pTypeSupport: u32,
    ) -> u32 {
        E_PROP_ID_UNSUPPORTED
    }
}
