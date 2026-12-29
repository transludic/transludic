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
    let _audit = crate::gil::lock_audit::push(
        crate::gil::lock_audit::DSOUND_AUX,
        "dsound_propset::OBJECTS",
    );
    let mut g = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

/// Whether `buffer`'s property set still has references: the buffer lives on while it does
/// (Wine: buffer.c IKsPropertySetImpl_AddRef counts refiks in numIfaces).
pub fn holds(buffer: u32) -> bool {
    objects(|o| o.values().any(|&(b, refs)| b == buffer && refs > 0))
}

/// `buffer` was destroyed: its property set goes with it (Wine: buffer.c secondarybuffer_destroy
/// frees the buffer with its embedded IKsPropertySet).
pub fn forget(buffer: u32) {
    objects(|o| o.retain(|_, (b, _)| *b != buffer));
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
    let table = std::ptr::addr_of!(IKsPropertySet::VTABLE);
    let built = com::built(ctx, table, DLL, IKsPropertySet::EXPORTS) != 0;
    let registered = built
        || IKsPropertySet::EXPORTS
            .iter()
            .all(|m| crate::kernel32::lookup_export(DLL, m).is_some());
    if !registered {
        return None;
    }
    let obj = IKsPropertySet::new(ctx);
    let (res, duplicate) = objects(|o| {
        if let Some((&k, v)) = o.iter_mut().find(|(_, v)| v.0 == buffer) {
            v.1 = v.1.saturating_add(1);
            (k, true)
        } else {
            o.insert(obj, (buffer, 1));
            (obj, false)
        }
    });
    if duplicate {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, obj);
    }
    Some(res)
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
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// The buffer's QueryInterface, as the buffer's own vtable answers it: a DirectSoundCreate8
    /// buffer's grants IDirectSoundBuffer8 (issue 1984: the DS1 one refused it). A `this` that
    /// isn't a property set we handed out is refused (logged): Wine would read through it.
    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_QueryInterface (IDirectSoundBuffer8_QueryInterface)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        let Some(buffer) = objects(|o| o.get(&this).map(|v| v.0)) else {
            crate::faked::qi_refused(&ctx.memory, "dsound", "IKsPropertySet", riid);
            if ppv != 0 {
                ctx.memory.write::<u32>(ppv, 0);
            }
            return 0x8000_4002; // E_NOINTERFACE
        };
        crate::dsound8::query_as_buffer(ctx, buffer, riid, ppv)
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        objects(|o| {
            o.get_mut(&this).map_or(0, |v| {
                v.1 = v.1.saturating_add(1);
                v.1
            })
        })
    }

    /// The count drops; at 0 the buffer goes too if its own and its other interfaces' counts are
    /// 0 (Wine's numIfaces), the property set with it.
    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_Release (refiks 0 and numIfaces 0:
    // secondarybuffer_destroy; the primary buffer's stays)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let Some((buffer, refs)) = objects(|o| {
            o.get_mut(&this).map(|v| {
                v.1 = v.1.saturating_sub(1);
                (v.0, v.1)
            })
        }) else {
            return 0;
        };
        if refs == 0 {
            crate::dsound::IDirectSoundBuffer::destroy_if_released(ctx, buffer);
        }
        refs
    }

    // Wine: dlls/dsound/buffer.c IKsPropertySetImpl_Get
    #[win32_derive::dllexport(nolock)]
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
    #[win32_derive::dllexport(nolock)]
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
    #[win32_derive::dllexport(nolock)]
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
