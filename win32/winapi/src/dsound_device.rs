//! A DirectSound object's own state, as Wine keeps it in IDirectSoundImpl and its
//! DirectSoundDevice: the reference counts (one shared by IDirectSound and IDirectSound8, and
//! one for the separate IUnknown), whether Initialize has made the device (CoCreateInstance and
//! the class factory hand out an object that isn't, DirectSoundCreate(8) one that is), the
//! cooperative level, and the primary buffer (one per device, handed out again by later
//! CreateSoundBuffer calls).
//!
//! An object this table doesn't know (made some other way) behaves as an initialized device that
//! is never released, as every object did before.
// provenance-file: wine-informed dlls/dsound/dsound.c (IDirectSoundImpl, DirectSoundDevice)

use std::sync::Mutex;

use runtime::Context;

/// DSSCL_NORMAL, the level a new device has.
// Wine: dlls/dsound/dsound.c DirectSoundDevice_Create ("device->priolevel = DSSCL_NORMAL")
pub(crate) const DSSCL_NORMAL: u32 = 1;
pub(crate) const DSSCL_PRIORITY: u32 = 2;

struct Device {
    /// The object (IDirectSound or IDirectSound8 vtable).
    obj: u32,
    refs: u32,
    /// Its separate IUnknown (made on the first QueryInterface for it), and that one's count.
    unk: u32,
    unk_refs: u32,
    initialized: bool,
    priolevel: u32,
    primary: u32,
}

static DEVICES: Mutex<Vec<Device>> = Mutex::new(Vec::new());

fn with<R>(obj: u32, f: impl FnOnce(&mut Device, bool) -> R) -> Option<R> {
    let mut all = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    all.iter_mut()
        .find(|d| d.obj == obj || (d.unk != 0 && d.unk == obj))
        .map(|d| {
            let is_unk = d.unk == obj && d.obj != obj;
            f(d, is_unk)
        })
}

/// A new object counted once; `initialized` as DirectSoundCreate leaves it (true) or
/// CoCreateInstance (false).
pub(crate) fn register(obj: u32, initialized: bool) {
    let mut all = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|d| d.obj != obj && d.unk != obj);
    all.push(Device {
        obj,
        refs: 1,
        unk: 0,
        unk_refs: 0,
        initialized,
        priolevel: DSSCL_NORMAL,
        primary: 0,
    });
}

/// The object an IUnknown belongs to (or the object itself).
pub(crate) fn main_object(obj: u32) -> u32 {
    with(obj, |d, _| d.obj).unwrap_or(obj)
}

/// Whether Initialize has made the device (an unknown object: yes).
pub(crate) fn initialized(obj: u32) -> bool {
    with(obj, |d, _| d.initialized).unwrap_or(true)
}

/// Initialize: false if it already was.
pub(crate) fn initialize(obj: u32) -> bool {
    with(obj, |d, _| !std::mem::replace(&mut d.initialized, true)).unwrap_or(false)
}

pub(crate) fn priolevel(obj: u32) -> u32 {
    with(obj, |d, _| d.priolevel).unwrap_or(DSSCL_PRIORITY)
}

pub(crate) fn set_priolevel(obj: u32, level: u32) {
    with(obj, |d, _| d.priolevel = level);
}

/// The device's primary buffer, 0 for none yet.
pub(crate) fn primary(obj: u32) -> u32 {
    with(obj, |d, _| d.primary).unwrap_or(0)
}

pub(crate) fn set_primary(obj: u32, buffer: u32) {
    with(obj, |d, _| d.primary = buffer);
}

/// A buffer gone: no device's primary any more.
pub(crate) fn forget_buffer(buffer: u32) {
    let mut all = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    for d in all.iter_mut().filter(|d| d.primary == buffer) {
        d.primary = 0;
    }
}

/// AddRef: the IUnknown's own count, or the shared one (1 for an unknown object).
// Wine: dlls/dsound/dsound.c IUnknownImpl_AddRef, IDirectSound8Impl_AddRef (ref and refds
// counted apart)
pub(crate) fn add_ref(obj: u32) -> u32 {
    with(obj, |d, is_unk| {
        let r = if is_unk { &mut d.unk_refs } else { &mut d.refs };
        *r = r.saturating_add(1);
        *r
    })
    .unwrap_or(1)
}

/// Release: the count left (0 for an unknown object). The object isn't freed (a program holding
/// a stale pointer keeps working), but once neither count is held its record is dropped, so the
/// table doesn't grow with every DirectSoundCreate; a stale pointer then behaves as an unknown
/// object.
pub(crate) fn release(obj: u32) -> u32 {
    let mut all = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(i) = all
        .iter()
        .position(|d| d.obj == obj || (d.unk != 0 && d.unk == obj))
    else {
        return 0;
    };
    let d = &mut all[i];
    let is_unk = d.unk == obj && d.obj != obj;
    let r = if is_unk { &mut d.unk_refs } else { &mut d.refs };
    *r = r.saturating_sub(1);
    let left = *r;
    if d.refs == 0 && d.unk_refs == 0 {
        all.swap_remove(i);
    }
    left
}

/// How many devices the table holds (tests: it shrinks as they are released).
#[cfg(test)]
pub(crate) fn count() -> usize {
    DEVICES.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// The object's separate IUnknown and whether this call counted the reference handed out: made
/// on first use as another object with the same vtable (its QueryInterface, AddRef and Release
/// are the IUnknown methods), AddRef'd when it already existed. An unknown object is its own
/// IUnknown, not counted here (the caller AddRefs it).
// Wine: dlls/dsound/dsound.c IUnknownImpl_QueryInterface (IID_IUnknown: &This->IUnknown_inner)
pub(crate) fn unknown(ctx: &mut Context, obj: u32) -> (u32, bool) {
    let have = with(obj, |d, _| d.unk);
    match have {
        None => (obj, false),
        Some(0) => {
            let vtable = crate::Ptr::<u32>::new(obj).read(&ctx.memory).unwrap_or(0);
            let unk = super::IDirectSound::new(ctx);
            let _ = crate::Ptr::<u32>::new(unk).write(&mut ctx.memory, vtable);
            with(obj, |d, _| {
                d.unk = unk;
                d.unk_refs = 1;
            });
            (unk, true)
        }
        Some(unk) => {
            add_ref(unk);
            (unk, true)
        }
    }
}
