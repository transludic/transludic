// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// SetOrientation, UNSERVED_CLASSES follow Wine (found by the provenance review, issue 628 follow-
// up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dsound/sound3d.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Rob Riggs
//   Copyright 2000-2001 TransGaming Technologies, Inc.
//   Copyright 2002-2003 Rok Mandeljc <rok.mandeljc@gimb.org>
// Wine 12.0-rc1 dlls/dsound/dsound_main.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Rob Riggs
//   Copyright 2000-2002 TransGaming Technologies, Inc.
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! DirectSound 8 (DirectSoundCreate8, dsound ordinal 11): IDirectSound8 and IDirectSoundBuffer8
//! over dsound.rs's objects. An object is made by dsound.rs and gets the version-8 vtable; its
//! methods go to dsound.rs's with the same `this`. The 3D buffer and listener interfaces a buffer
//! hands out position its sound (dsound.rs `gains_3d`); the notification interface's events are
//! signalled by the mixer as it passes their positions, and by Stop or a one-shot's end.
//!
//! A separate DLL name ("dsound8") for the new interfaces' dynamic exports keeps the builtin
//! numbering of programs that use dsound.rs (Deus Ex, UT) as it was; a layout that needs these
//! says "dynamic dsound8".
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use std::sync::Mutex;

use crate::{
    com::{self, com_methods, note},
    dsound,
    fxhash::FxHashMap as HashMap,
};

pub const DLL: &str = "dsound8";

const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;

/// The vtable of `iface` (built on first use through its `new`).
fn vtable(
    ctx: &mut Context,
    vtable: *mut u32,
    methods: &[&str],
    new: fn(&mut Context) -> u32,
) -> u32 {
    let vt = com::built(ctx, vtable, DLL, methods);
    if vt != 0 {
        return vt;
    }
    new(ctx);
    com::built(ctx, vtable, DLL, methods)
}

/// Give the dsound.rs object at `obj` the IDirectSoundBuffer8 vtable.
fn upgrade_buffer(ctx: &mut Context, obj: u32) {
    let vt = vtable(
        ctx,
        std::ptr::addr_of_mut!(IDirectSoundBuffer8::VTABLE),
        IDirectSoundBuffer8::EXPORTS,
        IDirectSoundBuffer8::new,
    );
    ctx.memory.write::<u32>(obj, vt);
}

/// A new IDirectSound8.
pub fn create(ctx: &mut Context) -> u32 {
    let ds = dsound::create(ctx);
    upgrade_device(ctx, ds)
}

/// The DirectSound object `ds` given IDirectSound8's vtable.
pub(crate) fn upgrade_device(ctx: &mut Context, ds: u32) -> u32 {
    let vt = vtable(
        ctx,
        std::ptr::addr_of_mut!(IDirectSound8::VTABLE),
        IDirectSound8::EXPORTS,
        IDirectSound8::new,
    );
    ctx.memory.write::<u32>(ds, vt);
    ds
}

/// QueryInterface of a buffer: IDirectSoundBuffer8 is the buffer itself; every other IID (by
/// its whole GUID) as dsound.rs's buffer QueryInterface answers it: IUnknown,
/// IDirectSoundBuffer, IKsPropertySet (EAX detection), the 3D and notification interfaces.
/// Issue 0932: IKsPropertySet was refused here, and IIDs were told apart by their first dword
/// (any GUID with Data1 0 was taken for IUnknown).
// Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface (one QueryInterface for
// both vtables)
// provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
fn buffer_query(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    const IID_IDIRECTSOUNDBUFFER8: u128 = 0x6825a449_7524_4d82_920f_50e36ab3ab1e;
    // Wine: primary.c PrimaryBufferImpl_QueryInterface: not the primary buffer (dsound.rs).
    if ppv != 0
        && riid != 0
        && guid(ctx, riid) == IID_IDIRECTSOUNDBUFFER8
        && dsound::is_buffer(this)
        && !dsound::is_primary(this)
    {
        dsound::IDirectSoundBuffer::AddRef(ctx, this);
        ctx.memory.write::<u32>(ppv, this);
        return S_OK;
    }
    dsound::IDirectSoundBuffer::QueryInterface(ctx, this, riid, ppv)
}

/// QueryInterface of an interface a buffer handed out (3D, notify, IKsPropertySet): as that
/// buffer's own, by the vtable it has: a DirectSoundCreate8 buffer's (IDirectSoundBuffer8
/// granted), else a DirectSoundCreate one's (IDirectSoundBuffer8 refused: its vtable has 21
/// slots). Those interfaces keep their buffer alive while referenced; a destroyed buffer gets no
/// IDirectSoundBuffer8 (buffer_query checks it is live). Issue 0933: the 3D interface always
/// answered as DS8, the notify interface always as DS1; issue 1984: IKsPropertySet as DS1.
// Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_QueryInterface, buffer.c
// IDirectSoundNotifyImpl_QueryInterface (both the buffer's QueryInterface)
// provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_QueryInterface
pub(crate) fn query_as_buffer(ctx: &mut Context, buffer: u32, riid: u32, ppv: u32) -> u32 {
    let ds8 = com::built(
        ctx,
        std::ptr::addr_of!(IDirectSoundBuffer8::VTABLE),
        DLL,
        IDirectSoundBuffer8::EXPORTS,
    );
    let is_ds8 = ds8 != 0 && crate::Ptr::<u32>::new(buffer).read(&ctx.memory) == Some(ds8);
    if is_ds8 {
        buffer_query(ctx, buffer, riid, ppv)
    } else {
        dsound::IDirectSoundBuffer::QueryInterface(ctx, buffer, riid, ppv)
    }
}

const DSERR_INVALIDPARAM: u32 = 0x8007_0057;
/// dwApply: the change waits for the listener's CommitDeferredSettings.
const DS3D_DEFERRED: u32 = 1;

fn vec(x: u32, y: u32, z: u32) -> [f32; 3] {
    [f32::from_bits(x), f32::from_bits(y), f32::from_bits(z)]
}

fn put(ctx: &mut Context, at: u32, v: u32) {
    if at != 0 {
        ctx.memory.write::<u32>(at, v);
    }
}

/// `at` + `offset` in guest memory (an address the guest gave: wraps, as the guest's own would).
fn off(at: u32, offset: u32) -> u32 {
    at.wrapping_add(offset)
}

fn read_vec(ctx: &Context, at: u32) -> [f32; 3] {
    [0, 4, 8].map(|o| f32::from_bits(ctx.memory.read::<u32>(off(at, o))))
}

fn write_vec(ctx: &mut Context, at: u32, v: [f32; 3]) {
    for (o, c) in [0, 4, 8].into_iter().zip(v) {
        ctx.memory.write::<u32>(off(at, o), c.to_bits());
    }
}

// Argument checks follow Wine's sound3d.c: a DS3DBUFFER's or DS3DLISTENER's dwSize (GetAll*,
// the buffer's SetAllParameters), a null GetAllParameters/SetAllParameters pointer, and a
// listener orientation whose front and top are parallel. The single-value setters take any
// value, as Wine's do (cone angles, outside volume, mode, the factors are stored as given;
// dsound.rs gains_3d copes with any of them). Where Wine would dereference a null out-pointer
// (the single-value getters, the listener's SetAllParameters), we return DSERR_INVALIDPARAM:
// what native dsound does, and the guest sees an error instead of a fault.

/// sizeof(DS3DBUFFER) and sizeof(DS3DLISTENER), which their dwSize must be (as Wine checks).
const DS3DBUFFER_SIZE: u32 = 64;
const DS3DLISTENER_SIZE: u32 = 64;

/// DS3DBUFFER: dwSize, vPosition, vVelocity, dwInsideConeAngle, dwOutsideConeAngle,
/// vConeOrientation, lConeOutsideVolume, flMinDistance, flMaxDistance, dwMode (64 bytes).
fn read_params(ctx: &Context, at: u32) -> dsound::Params3d {
    let m = &ctx.memory;
    dsound::Params3d {
        position: read_vec(ctx, off(at, 4)),
        velocity: read_vec(ctx, off(at, 16)),
        inside_cone: m.read::<u32>(off(at, 28)),
        outside_cone: m.read::<u32>(off(at, 32)),
        cone_orientation: read_vec(ctx, off(at, 36)),
        cone_outside_volume: m.read::<u32>(off(at, 48)) as i32,
        min_distance: f32::from_bits(m.read::<u32>(off(at, 52))),
        max_distance: f32::from_bits(m.read::<u32>(off(at, 56))),
        mode: m.read::<u32>(off(at, 60)),
    }
}

fn write_params(ctx: &mut Context, at: u32, p: &dsound::Params3d) {
    write_vec(ctx, off(at, 4), p.position);
    write_vec(ctx, off(at, 16), p.velocity);
    ctx.memory.write::<u32>(off(at, 28), p.inside_cone);
    ctx.memory.write::<u32>(off(at, 32), p.outside_cone);
    write_vec(ctx, off(at, 36), p.cone_orientation);
    ctx.memory
        .write::<u32>(off(at, 48), p.cone_outside_volume as u32);
    ctx.memory
        .write::<u32>(off(at, 52), p.min_distance.to_bits());
    ctx.memory
        .write::<u32>(off(at, 56), p.max_distance.to_bits());
    ctx.memory.write::<u32>(off(at, 60), p.mode);
}

/// DS3DLISTENER: dwSize, vPosition, vVelocity, vOrientFront, vOrientTop, flDistanceFactor,
/// flRolloffFactor, flDopplerFactor (64 bytes).
fn read_listener(ctx: &Context, at: u32) -> dsound::Listener3d {
    let f = |o: u32| f32::from_bits(ctx.memory.read::<u32>(off(at, o)));
    dsound::Listener3d {
        position: read_vec(ctx, off(at, 4)),
        velocity: read_vec(ctx, off(at, 16)),
        front: read_vec(ctx, off(at, 28)),
        top: read_vec(ctx, off(at, 40)),
        distance_factor: f(52),
        rolloff_factor: f(56),
        doppler_factor: f(60),
    }
}

fn write_listener(ctx: &mut Context, at: u32, l: &dsound::Listener3d) {
    write_vec(ctx, off(at, 4), l.position);
    write_vec(ctx, off(at, 16), l.velocity);
    write_vec(ctx, off(at, 28), l.front);
    write_vec(ctx, off(at, 40), l.top);
    ctx.memory
        .write::<u32>(off(at, 52), l.distance_factor.to_bits());
    ctx.memory
        .write::<u32>(off(at, 56), l.rolloff_factor.to_bits());
    ctx.memory
        .write::<u32>(off(at, 60), l.doppler_factor.to_bits());
}

/// THESEUS_DSOUND_3D=1: log the 3D settings a program makes (the first 400).
fn trace_3d(line: impl FnOnce() -> String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if *ON.get_or_init(|| host::env_var("THESEUS_DSOUND_3D").as_deref() == Some("1"))
        && COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 400
    {
        log::info!("dsound 3d {}", line());
    }
}

// Interfaces: generated by deusex-web hitmanbm/gen_com.py from Wine's include/dsound.h.

// provenance: wine-data/fact include/dsound.h
/// IDirectSound8: 12 methods.
pub mod IDirectSound8 {
    use super::*;

    com_methods!(
        "IDirectSound8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateSoundBuffer",
            "GetCaps",
            "DuplicateSoundBuffer",
            "SetCooperativeLevel",
            "Compact",
            "GetSpeakerConfig",
            "SetSpeakerConfig",
            "Initialize",
            "VerifyCertification",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectSound8::QueryInterface");
        dsound::IDirectSound::QueryInterface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound8::AddRef");
        dsound::IDirectSound::AddRef(ctx, this)
    }

    /// ULONG ()
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound8::Release");
        dsound::IDirectSound::Release(ctx, this)
    }

    /// HRESULT (LPCDSBUFFERDESC lpcDSBufferDesc; LPLPDIRECTSOUNDBUFFER lplpDirectSoundBuffer; IUnknown *pUnkOuter)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_CreateSoundBuffer
    #[win32_derive::dllexport(nolock)]
    pub fn CreateSoundBuffer(
        ctx: &mut Context,
        this: u32,
        lpcDSBufferDesc: u32,
        lplpDirectSoundBuffer: u32,
        pUnkOuter: u32,
    ) -> u32 {
        note("IDirectSound8::CreateSoundBuffer");
        let hr = dsound::IDirectSound::CreateSoundBuffer(
            ctx,
            this,
            lpcDSBufferDesc,
            lplpDirectSoundBuffer,
            pUnkOuter,
        );
        if hr == S_OK {
            let buffer = ctx.memory.read::<u32>(lplpDirectSoundBuffer);
            upgrade_buffer(ctx, buffer);
        }
        hr
    }

    /// HRESULT (LPDSCAPS lpDSCaps)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDSCaps: u32) -> u32 {
        note("IDirectSound8::GetCaps");
        dsound::IDirectSound::GetCaps(ctx, this, lpDSCaps)
    }

    /// HRESULT (LPDIRECTSOUNDBUFFER lpDsbOriginal; LPLPDIRECTSOUNDBUFFER lplpDsbDuplicate)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_DuplicateSoundBuffer
    #[win32_derive::dllexport(nolock)]
    pub fn DuplicateSoundBuffer(
        ctx: &mut Context,
        this: u32,
        lpDsbOriginal: u32,
        lplpDsbDuplicate: u32,
    ) -> u32 {
        note("IDirectSound8::DuplicateSoundBuffer");
        let hr =
            dsound::IDirectSound::DuplicateSoundBuffer(ctx, this, lpDsbOriginal, lplpDsbDuplicate);
        if hr == S_OK {
            let buffer = ctx.memory.read::<u32>(lplpDsbDuplicate);
            upgrade_buffer(ctx, buffer);
        }
        hr
    }

    /// HRESULT (HWND hwnd; DWORD dwLevel)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_SetCooperativeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn SetCooperativeLevel(ctx: &mut Context, this: u32, hwnd: u32, dwLevel: u32) -> u32 {
        note("IDirectSound8::SetCooperativeLevel");
        dsound::IDirectSound::SetCooperativeLevel(ctx, this, hwnd, dwLevel)
    }

    /// HRESULT ()
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_Compact
    #[win32_derive::dllexport(nolock)]
    pub fn Compact(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound8::Compact");
        dsound::IDirectSound::Compact(ctx, this)
    }

    /// HRESULT (LPDWORD lpdwSpeakerConfig)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_GetSpeakerConfig
    #[win32_derive::dllexport(nolock)]
    pub fn GetSpeakerConfig(ctx: &mut Context, this: u32, lpdwSpeakerConfig: u32) -> u32 {
        note("IDirectSound8::GetSpeakerConfig");
        dsound::IDirectSound::GetSpeakerConfig(ctx, this, lpdwSpeakerConfig)
    }

    /// HRESULT (DWORD dwSpeakerConfig)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_SetSpeakerConfig
    #[win32_derive::dllexport(nolock)]
    pub fn SetSpeakerConfig(ctx: &mut Context, this: u32, dwSpeakerConfig: u32) -> u32 {
        note("IDirectSound8::SetSpeakerConfig");
        dsound::IDirectSound::SetSpeakerConfig(ctx, this, dwSpeakerConfig)
    }

    /// HRESULT (LPCGUID lpcGuid)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(ctx: &mut Context, this: u32, lpcGuid: u32) -> u32 {
        note("IDirectSound8::Initialize");
        dsound::IDirectSound::Initialize(ctx, this, lpcGuid)
    }

    /// HRESULT (LPDWORD pdwCertified)
    #[win32_derive::dllexport(nolock)]
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_VerifyCertification (no device:
    // DSERR_UNINITIALIZED)
    pub fn VerifyCertification(ctx: &mut Context, this: u32, pdwCertified: u32) -> u32 {
        note("IDirectSound8::VerifyCertification");
        if !dsound::device::initialized(this) {
            return 0x8878_00aa; // DSERR_UNINITIALIZED
        }
        // DS_CERTIFIED.
        ctx.memory.write::<u32>(pdwCertified, 0);
        S_OK
    }
}

/// IDirectSoundBuffer8: 24 methods.
pub mod IDirectSoundBuffer8 {
    use super::*;

    com_methods!(
        "IDirectSoundBuffer8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetCaps",
            "GetCurrentPosition",
            "GetFormat",
            "GetVolume",
            "GetPan",
            "GetFrequency",
            "GetStatus",
            "Initialize",
            "Lock",
            "Play",
            "SetCurrentPosition",
            "SetFormat",
            "SetVolume",
            "SetPan",
            "SetFrequency",
            "Stop",
            "Unlock",
            "Restore",
            "SetFX",
            "AcquireResources",
            "GetObjectInPath",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectSoundBuffer8::QueryInterface");
        buffer_query(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSoundBuffer8::AddRef");
        dsound::IDirectSoundBuffer::AddRef(ctx, this)
    }

    /// ULONG ()
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSoundBuffer8::Release");
        dsound::IDirectSoundBuffer::Release(ctx, this)
    }

    /// HRESULT (LPDSBCAPS lpDSBufferCaps)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDSBufferCaps: u32) -> u32 {
        note("IDirectSoundBuffer8::GetCaps");
        dsound::IDirectSoundBuffer::GetCaps(ctx, this, lpDSBufferCaps)
    }

    /// HRESULT (LPDWORD lpdwCurrentPlayCursor; LPDWORD lpdwCurrentWriteCursor)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCurrentPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetCurrentPosition(
        ctx: &mut Context,
        this: u32,
        lpdwCurrentPlayCursor: u32,
        lpdwCurrentWriteCursor: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::GetCurrentPosition");
        dsound::IDirectSoundBuffer::GetCurrentPosition(
            ctx,
            this,
            lpdwCurrentPlayCursor,
            lpdwCurrentWriteCursor,
        )
    }

    /// HRESULT (LPWAVEFORMATEX lpwfxFormat; DWORD dwSizeAllocated; LPDWORD lpdwSizeWritten)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetFormat(
        ctx: &mut Context,
        this: u32,
        lpwfxFormat: u32,
        dwSizeAllocated: u32,
        lpdwSizeWritten: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::GetFormat");
        dsound::IDirectSoundBuffer::GetFormat(
            ctx,
            this,
            lpwfxFormat,
            dwSizeAllocated,
            lpdwSizeWritten,
        )
    }

    /// HRESULT (LPLONG lplVolume)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetVolume
    #[win32_derive::dllexport(nolock)]
    pub fn GetVolume(ctx: &mut Context, this: u32, lplVolume: u32) -> u32 {
        note("IDirectSoundBuffer8::GetVolume");
        dsound::IDirectSoundBuffer::GetVolume(ctx, this, lplVolume)
    }

    /// HRESULT (LPLONG lplpan)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetPan
    #[win32_derive::dllexport(nolock)]
    pub fn GetPan(ctx: &mut Context, this: u32, lplpan: u32) -> u32 {
        note("IDirectSoundBuffer8::GetPan");
        dsound::IDirectSoundBuffer::GetPan(ctx, this, lplpan)
    }

    /// HRESULT (LPDWORD lpdwFrequency)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetFrequency
    #[win32_derive::dllexport(nolock)]
    pub fn GetFrequency(ctx: &mut Context, this: u32, lpdwFrequency: u32) -> u32 {
        note("IDirectSoundBuffer8::GetFrequency");
        dsound::IDirectSoundBuffer::GetFrequency(ctx, this, lpdwFrequency)
    }

    /// HRESULT (LPDWORD lpdwStatus)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetStatus(ctx: &mut Context, this: u32, lpdwStatus: u32) -> u32 {
        note("IDirectSoundBuffer8::GetStatus");
        dsound::IDirectSoundBuffer::GetStatus(ctx, this, lpdwStatus)
    }

    /// HRESULT (LPDIRECTSOUND lpDirectSound; LPCDSBUFFERDESC lpcDSBufferDesc)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(
        ctx: &mut Context,
        this: u32,
        lpDirectSound: u32,
        lpcDSBufferDesc: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::Initialize");
        dsound::IDirectSoundBuffer::Initialize(ctx, this, lpDirectSound, lpcDSBufferDesc)
    }

    /// HRESULT (DWORD dwOffset; DWORD dwBytes; LPVOID *ppvAudioPtr1; LPDWORD pdwAudioBytes1; LPVOID *ppvAudioPtr2; LPDWORD pdwAudioBytes2; DWORD dwFlags)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Lock
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        dwOffset: u32,
        dwBytes: u32,
        ppvAudioPtr1: u32,
        pdwAudioBytes1: u32,
        ppvAudioPtr2: u32,
        pdwAudioBytes2: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::Lock");
        dsound::IDirectSoundBuffer::Lock(
            ctx,
            this,
            dwOffset,
            dwBytes,
            ppvAudioPtr1,
            pdwAudioBytes1,
            ppvAudioPtr2,
            pdwAudioBytes2,
            dsound::DSBLOCK::from_bits_retain(dwFlags),
        )
    }

    /// HRESULT (DWORD dwReserved1; DWORD dwReserved2; DWORD dwFlags)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Play
    #[win32_derive::dllexport(nolock)]
    pub fn Play(
        ctx: &mut Context,
        this: u32,
        dwReserved1: u32,
        dwReserved2: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::Play");
        dsound::IDirectSoundBuffer::Play(ctx, this, dwReserved1, dwReserved2, dwFlags)
    }

    /// HRESULT (DWORD dwNewPosition)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetCurrentPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetCurrentPosition(ctx: &mut Context, this: u32, dwNewPosition: u32) -> u32 {
        note("IDirectSoundBuffer8::SetCurrentPosition");
        dsound::IDirectSoundBuffer::SetCurrentPosition(ctx, this, dwNewPosition)
    }

    /// HRESULT (LPCWAVEFORMATEX lpcfxFormat)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFormat
    #[win32_derive::dllexport(nolock)]
    pub fn SetFormat(ctx: &mut Context, this: u32, lpcfxFormat: u32) -> u32 {
        note("IDirectSoundBuffer8::SetFormat");
        dsound::IDirectSoundBuffer::SetFormat(ctx, this, lpcfxFormat)
    }

    /// HRESULT (LONG lVolume)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetVolume
    #[win32_derive::dllexport(nolock)]
    pub fn SetVolume(ctx: &mut Context, this: u32, lVolume: u32) -> u32 {
        note("IDirectSoundBuffer8::SetVolume");
        dsound::IDirectSoundBuffer::SetVolume(ctx, this, lVolume as i32)
    }

    /// HRESULT (LONG lPan)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetPan
    #[win32_derive::dllexport(nolock)]
    pub fn SetPan(ctx: &mut Context, this: u32, lPan: u32) -> u32 {
        note("IDirectSoundBuffer8::SetPan");
        dsound::IDirectSoundBuffer::SetPan(ctx, this, lPan as i32)
    }

    /// HRESULT (DWORD dwFrequency)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFrequency
    #[win32_derive::dllexport(nolock)]
    pub fn SetFrequency(ctx: &mut Context, this: u32, dwFrequency: u32) -> u32 {
        note("IDirectSoundBuffer8::SetFrequency");
        dsound::IDirectSoundBuffer::SetFrequency(ctx, this, dwFrequency)
    }

    /// HRESULT ()
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Stop
    #[win32_derive::dllexport(nolock)]
    pub fn Stop(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSoundBuffer8::Stop");
        dsound::IDirectSoundBuffer::Stop(ctx, this)
    }

    /// HRESULT (LPVOID pvAudioPtr1; DWORD dwAudioBytes1; LPVOID pvAudioPtr2; DWORD dwAudioPtr2)
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(
        ctx: &mut Context,
        this: u32,
        pvAudioPtr1: u32,
        dwAudioBytes1: u32,
        pvAudioPtr2: u32,
        dwAudioPtr2: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::Unlock");
        dsound::IDirectSoundBuffer::Unlock(
            ctx,
            this,
            pvAudioPtr1,
            dwAudioBytes1,
            pvAudioPtr2,
            dwAudioPtr2,
        )
    }

    /// HRESULT ()
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSoundBuffer8::Restore");
        dsound::IDirectSoundBuffer::Restore(ctx, this)
    }

    /// HRESULT (DWORD dwEffectsCount; LPDSEFFECTDESC pDSFXDesc; LPDWORD pdwResultCodes)
    ///
    /// Each effect is the DMO CoCreateInstance makes of its class (one the program registered
    /// with CoRegisterClassObject, or an in-process server), told the buffer's format as both
    /// its input and output type. All made: DS_OK, each code DSFXR_LOCSOFTWARE, and they replace
    /// the buffer's effects (issue 1252). One failing: its HRESULT (the first), its code
    /// DSFXR_UNKNOWN for an unregistered class or a rejected type and DSFXR_FAILED otherwise,
    /// those made DSFXR_PRESENT, and the buffer is left with no effects. The standard effects
    /// (GUID_DSFX_STANDARD_*, GUID_DSFX_WAVES_REVERB) are dsdmo.rs's objects.
    /// Removing every effect (no count, no descriptions, no result codes) is DS_OK. A count
    /// without descriptions, or descriptions or codes without a count, is E_INVALIDARG; a buffer
    /// made without DSBCAPS_CTRLFX DSERR_CONTROLUNAVAIL; a playing or locked one
    /// DSERR_INVALIDCALL, the codes left as they were. The mixer doesn't run the effects yet
    /// (faked).
    // Microsoft: IDirectSoundBuffer8::SetFX ("To remove all effects, set dwEffectsCount to 0 and
    // pDSFXDesc and pdwResultCodes to NULL"; DSERR_INVALIDCALL while playing or locked;
    // DSERR_CONTROLUNAVAIL without DSBCAPS_CTRLFX). Wine: dlls/dsound/buffer.c
    // IDirectSoundBufferImpl_SetFX: CoCreateInstance(guidDSFXClass, CLSCTX_INPROC_SERVER,
    // IID_IMediaObject), SetInputType then SetOutputType with the buffer's format. Where Wine's
    // test_effects marks Windows todo_wine, Windows is followed: codes untouched on
    // DSERR_INVALIDCALL (dsound8.c:1643, 1652), DSFXR_UNKNOWN for a rejected type (1836), and a
    // failed SetFX leaves no effects (1708).
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFX
    // Stays GIL-protected: calls `ole32::CoCreateInstance`, which may instantiate arbitrary COM
    // classes (including GIL-protected subsystems).
    #[win32_derive::dllexport]
    pub fn SetFX(
        ctx: &mut Context,
        this: u32,
        dwEffectsCount: u32,
        pDSFXDesc: u32,
        pdwResultCodes: u32,
    ) -> u32 {
        const E_INVALIDARG: u32 = 0x8007_0057;
        const DSERR_CONTROLUNAVAIL: u32 = 0x8878_001e;
        const DSERR_INVALIDCALL: u32 = 0x8878_0032;
        note("IDirectSoundBuffer8::SetFX");
        let remove_all = dwEffectsCount == 0;
        let well_formed = if remove_all {
            pDSFXDesc == 0 && pdwResultCodes == 0
        } else {
            pDSFXDesc != 0
        };
        if !well_formed {
            return E_INVALIDARG;
        }
        if !dsound::has_caps(this, dsound::DSBCAPS_FLAGS::CTRLFX) {
            return DSERR_CONTROLUNAVAIL;
        }
        if dsound::is_playing(this) || dsound::is_locked(this) {
            return DSERR_INVALIDCALL;
        }
        if remove_all {
            release_fx(ctx, this);
            return S_OK;
        }
        super::set_fx(ctx, this, dwEffectsCount, pDSFXDesc, pdwResultCodes)
    }

    /// HRESULT (DWORD dwFlags; DWORD dwEffectsCount; LPDWORD pdwResultCodes)
    #[win32_derive::dllexport(nolock)]
    pub fn AcquireResources(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _dwEffectsCount: u32,
        _pdwResultCodes: u32,
    ) -> u32 {
        note("IDirectSoundBuffer8::AcquireResources");
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_AcquireResources (DS_OK). A deferred
        // buffer is in software from here on (dsound8.c test_AcquireResources 1904-1910).
        dsound::place(this);
        S_OK
    }

    /// HRESULT (REFGUID rguidObject; DWORD dwIndex; REFGUID rguidInterface; LPVOID *ppObject)
    ///
    /// The dwIndex'th of the buffer's effects of class rguidObject (GUID_All_Objects: any), as
    /// rguidInterface (its QueryInterface). No out-pointer: E_INVALIDARG; no such effect:
    /// DSERR_OBJECTNOTFOUND, *ppObject untouched.
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetObjectInPath; dsound8.c test_effects
    // 1669-1700.
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_GetObjectInPath
    #[win32_derive::dllexport(nolock)]
    pub fn GetObjectInPath(
        ctx: &mut Context,
        this: u32,
        rguidObject: u32,
        dwIndex: u32,
        rguidInterface: u32,
        ppObject: u32,
    ) -> u32 {
        const E_INVALIDARG: u32 = 0x8007_0057;
        note("IDirectSoundBuffer8::GetObjectInPath");
        if ppObject == 0 {
            return E_INVALIDARG;
        }
        let Some(clsid) = super::read_guid(ctx, rguidObject) else {
            crate::guest::bad_pointer("IDirectSoundBuffer8::GetObjectInPath", rguidObject);
            return E_INVALIDARG;
        };
        let pinned = super::pin_fx_filter(this, clsid, dwIndex);
        match pinned {
            Some((id, obj)) => {
                #[cfg(any(test, feature = "test-util"))]
                super::test_fx_get_object_hook(this, obj);
                let hr = super::call_method(ctx, obj, 0, &[rguidInterface, ppObject])
                    .unwrap_or(super::E_UNEXPECTED);
                super::unpin_fx(ctx, id);
                hr
            }
            None => super::DSERR_OBJECTNOTFOUND,
        }
    }
}

const E_UNEXPECTED: u32 = 0x8000_ffff;
const DSERR_OBJECTNOTFOUND: u32 = 0x8878_1161;
/// GUID_All_Objects {aa114de5-c262-4169-a1c8-23d698cc73b5} (dsound.h).
const GUID_ALL_OBJECTS: [u8; 16] = [
    0xe5, 0x4d, 0x11, 0xaa, 0x62, 0xc2, 0x69, 0x41, 0xa1, 0xc8, 0x23, 0xd6, 0x98, 0xcc, 0x73, 0xb5,
];
/// IID_IMediaObject {d8ad0f58-5494-4102-97c5-ec798e59bcf4} (mediaobj.h).
const IID_IMEDIAOBJECT: [u8; 16] = [
    0x58, 0x0f, 0xad, 0xd8, 0x94, 0x54, 0x02, 0x41, 0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4,
];
/// MEDIATYPE_Audio, KSDATAFORMAT_TYPE_AUDIO {73647561-0000-0010-8000-00aa00389b71}.
const MEDIATYPE_AUDIO: [u8; 16] = [
    0x61, 0x75, 0x64, 0x73, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
];
/// MEDIASUBTYPE_PCM, KSDATAFORMAT_SUBTYPE_PCM {00000001-0000-0010-8000-00aa00389b71}.
const MEDIASUBTYPE_PCM: [u8; 16] = [
    1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
];
/// FORMAT_WaveFormatEx {05589f81-c356-11ce-bf01-00aa0055595a} (uuids.h).
const FORMAT_WAVEFORMATEX: [u8; 16] = [
    0x81, 0x9f, 0x58, 0x05, 0x56, 0xc3, 0xce, 0x11, 0xbf, 0x01, 0x00, 0xaa, 0x00, 0x55, 0x59, 0x5a,
];
/// sizeof(DSEFFECTDESC): dwSize, dwFlags, guidDSFXClass (at 8), dwReserved1, dwReserved2.
const DSEFFECTDESC_SIZE: u32 = 32;
/// IMediaObject's vtable slots (mediaobj.h): SetInputType, SetOutputType, Discontinuity.
const SLOT_SET_INPUT_TYPE: u32 = 8;
const SLOT_SET_OUTPUT_TYPE: u32 = 9;
const SLOT_DISCONTINUITY: u32 = 17;
/// IMediaObjectInPlace's vtable slot for Process (mediaobj.h: QI=0, AddRef=1, Release=2, Process=3).
const SLOT_INPLACE_PROCESS: u32 = 3;
/// IID_IMediaObjectInPlace {651b9ad0-0fc7-4aa9-9538-d89931010741} (mediaobj.idl).
const IID_IMEDIAOBJECTINPLACE: [u8; 16] = [
    0xd0, 0x9a, 0x1b, 0x65, 0xc7, 0x0f, 0xa9, 0x4a, 0x95, 0x38, 0xd8, 0x99, 0x31, 0x01, 0x07, 0x41,
];
/// Codes SetFX reports per effect (dsound.h DSFXR_*).
const DSFXR_PRESENT: u32 = 0;
const DSFXR_LOCSOFTWARE: u32 = 2;
const DSFXR_FAILED: u32 = 4;
const DSFXR_UNKNOWN: u32 = 5;

/// More effects than any chain needs: E_OUTOFMEMORY, as Wine's malloc of the filter array
/// failing would answer (a guest count is otherwise unbounded).
const MAX_EFFECTS: u32 = 4096;

/// One of a buffer's effects: its class and the DMO (an IMediaObject the buffer holds a
/// reference to).
struct Filter {
    clsid: [u8; 16],
    obj: u32,
}

struct FxEntry {
    id: u64,
    buffer: u32,
    filters: Vec<Filter>,
    /// Active unlocked callers (`GetObjectInPath`, `fx_discontinuity`) holding a pin on this
    /// filter set so `release_fx` / `SetFX` cannot Release the DMOs mid-call.
    in_use: usize,
    retired: bool,
}

#[derive(Default)]
struct FxTable {
    next_id: u64,
    entries: Vec<FxEntry>,
}

/// Each buffer's effects, in SetFX's order (Wine: the buffer's filters array).
static FX: Mutex<FxTable> = Mutex::new(FxTable {
    next_id: 0,
    entries: Vec::new(),
});

fn lock_fx() -> crate::gil::lock_audit::RankedMutexGuard<FxTable> {
    let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsound8::FX");
    crate::gil::lock_audit::RankedMutexGuard::new(
        FX.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
        audit,
    )
}

#[cfg(any(test, feature = "test-util"))]
pub static TEST_IN_GET_OBJECT_IN_PATH: Mutex<Option<Box<dyn Fn(u32, u32) + Send + Sync>>> =
    Mutex::new(None);

#[cfg(any(test, feature = "test-util"))]
fn test_fx_get_object_hook(buffer: u32, obj: u32) {
    let hook = TEST_IN_GET_OBJECT_IN_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(f) = hook.as_ref() {
        f(buffer, obj);
    }
}

fn pin_fx_filter(buffer: u32, clsid: [u8; 16], index: u32) -> Option<(u64, u32)> {
    let mut fx = lock_fx();
    let entry = fx
        .entries
        .iter_mut()
        .find(|e| !e.retired && e.buffer == buffer)?;
    let obj = entry
        .filters
        .iter()
        .filter(|f| clsid == GUID_ALL_OBJECTS || f.clsid == clsid)
        .nth(index as usize)?
        .obj;
    entry.in_use = entry.in_use.saturating_add(1);
    Some((entry.id, obj))
}

fn pin_fx_all(buffer: u32) -> Option<(u64, Vec<u32>)> {
    let mut fx = lock_fx();
    let entry = fx
        .entries
        .iter_mut()
        .find(|e| !e.retired && e.buffer == buffer)?;
    if entry.filters.is_empty() {
        return None;
    }
    let objs = entry.filters.iter().map(|f| f.obj).collect();
    entry.in_use = entry.in_use.saturating_add(1);
    Some((entry.id, objs))
}

fn unpin_fx(ctx: &mut Context, id: u64) {
    let taken = {
        let mut fx = lock_fx();
        let mut taken = Vec::new();
        fx.entries.retain_mut(|e| {
            if e.id == id {
                e.in_use = e.in_use.saturating_sub(1);
                if e.retired && e.in_use == 0 {
                    taken = std::mem::take(&mut e.filters);
                    return false;
                }
            }
            true
        });
        taken
    };
    for f in taken {
        call_method(ctx, f.obj, 2, &[]);
    }
}

/// Mark `buffer`'s active effects retired and return any whose `in_use` pin count is already 0.
fn retire_fx_locked(fx: &mut FxTable, buffer: u32) -> Vec<Filter> {
    let mut taken = Vec::new();
    fx.entries.retain_mut(|e| {
        if e.buffer == buffer && !e.retired {
            e.retired = true;
        }
        if e.retired && e.in_use == 0 {
            taken.append(&mut e.filters);
            return false;
        }
        true
    });
    taken
}

/// The 16 bytes of a guest GUID; None when unreadable (or in the null page).
fn read_guid(ctx: &Context, addr: u32) -> Option<[u8; 16]> {
    crate::Ptr::<[u8; 16]>::new(addr).read(&ctx.memory)
}

/// Call method `slot` of the guest COM object `obj` with `args` after `this`; None if its vtable
/// entry isn't code.
fn call_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    // A standard effect (dsdmo.rs) is called directly.
    if let Some(hr) = crate::dsdmo::call_media_object(ctx, obj, slot, args) {
        return Some(hr);
    }
    let method = crate::com::program_method(ctx, obj, slot)?;
    let f = ctx.try_indirect32(method)?;
    let all: Vec<u32> = std::iter::once(obj).chain(args.iter().copied()).collect();
    Some(ctx.call_guest(f, &all))
}

/// Release `buffer`'s effects (SetFX removing them, or the buffer going). Called without
/// dsound's lock: Release is the program's code. If an unlocked caller (`GetObjectInPath` or
/// `fx_discontinuity`) currently pins the effects, release is deferred until the last pin drops.
// Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFX (dwEffectsCount 0) and
// secondarybuffer_destroy: IMediaObject_Release of each filter.
pub fn release_fx(ctx: &mut Context, buffer: u32) {
    let taken = {
        let mut fx = lock_fx();
        retire_fx_locked(&mut fx, buffer)
    };
    for f in taken {
        call_method(ctx, f.obj, 2, &[]);
    }
}

/// Play: IMediaObject::Discontinuity(0) on each of `buffer`'s effects, followed by
/// IMediaObjectInPlace::Process on a scratch copy of the buffer's PCM data (Wine:
/// dlls/dsound/buffer.c IDirectSoundBufferImpl_Play, dlls/dsound/mixer.c DSOUND_MixInBuffer).
pub(crate) fn fx_discontinuity(ctx: &mut Context, buffer: u32) {
    let Some((id, objs)) = pin_fx_all(buffer) else {
        return;
    };
    for &obj in &objs {
        call_method(ctx, obj, SLOT_DISCONTINUITY, &[0]);
    }
    if let Some((pcm_addr, pcm_size)) = dsound::buffer_pcm(buffer) {
        let chunk_len = pcm_size.min(65536);
        let total = 24u32.saturating_add(chunk_len);
        // Bind outside `if let` so `kernel32::STATE` is dropped before invoking guest DMO methods
        // and before freeing `scratch` (H140).
        let scratch = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, total);
        if let Some(scratch) = scratch {
            let (iid, out, data_ptr) =
                (scratch, scratch.wrapping_add(16), scratch.wrapping_add(24));
            ctx.memory.write(iid, IID_IMEDIAOBJECTINPLACE);
            if crate::guest::copy(&mut ctx.memory, data_ptr, pcm_addr, chunk_len as usize) {
                for &obj in &objs {
                    ctx.memory.write::<u32>(out, 0);
                    let hr = call_method(ctx, obj, 0, &[iid, out]).unwrap_or(E_NOINTERFACE);
                    let inplace = ctx.memory.read::<u32>(out);
                    if hr & 0x8000_0000 == 0 && inplace != 0 {
                        // REFERENCE_TIME start = 0 (two u32s on x86 stdcall), dwFlags = 0.
                        call_method(
                            ctx,
                            inplace,
                            SLOT_INPLACE_PROCESS,
                            &[chunk_len, data_ptr, 0, 0, 0],
                        );
                        call_method(ctx, inplace, 2, &[]);
                    }
                }
            }
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, scratch);
        }
    }
    unpin_fx(ctx, id);
}

/// SetFX's work once its arguments are checked (`count` > 0, `descs` non-NULL): see
/// IDirectSoundBuffer8::SetFX.
// provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFX
fn set_fx(ctx: &mut Context, this: u32, count: u32, descs: u32, codes: u32) -> u32 {
    const E_INVALIDARG: u32 = 0x8007_0057;
    const E_OUTOFMEMORY: u32 = 0x8007_000e;
    const CLSCTX_INPROC_SERVER: u32 = 1;
    /// sizeof(DMO_MEDIA_TYPE) on x86 (mediaobj.h).
    const DMT_SIZE: u32 = 72;
    if count > MAX_EFFECTS {
        return E_OUTOFMEMORY;
    }
    let Some(format) = dsound::buffer_format(this) else {
        return E_INVALIDARG;
    };
    // Guest scratch: IID_IMediaObject at 0, CoCreateInstance's out-pointer at 16, the
    // DMO_MEDIA_TYPE at 24, the format after it.
    let format_len = format.len() as u32;
    let Some(scratch) = crate::kernel32::lock().process_heap.try_alloc(
        &mut ctx.memory,
        DMT_SIZE.saturating_add(24).saturating_add(format_len),
    ) else {
        return E_OUTOFMEMORY;
    };
    let (iid, out, dmt) = (scratch, scratch.wrapping_add(16), scratch.wrapping_add(24));
    let pb_format = dmt.wrapping_add(DMT_SIZE);
    // nBlockAlign is at offset 12 of the WAVEFORMATEX.
    let block_align = format
        .get(12..14)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, |b| u32::from(u16::from_le_bytes(b)));
    ctx.memory.write(iid, IID_IMEDIAOBJECT);
    ctx.memory.write(dmt, MEDIATYPE_AUDIO);
    ctx.memory.write(dmt.wrapping_add(16), MEDIASUBTYPE_PCM);
    ctx.memory.write::<u32>(dmt.wrapping_add(32), 1); // bFixedSizeSamples
    ctx.memory.write::<u32>(dmt.wrapping_add(36), 0); // bTemporalCompression
    ctx.memory.write::<u32>(dmt.wrapping_add(40), block_align); // lSampleSize
    ctx.memory.write(dmt.wrapping_add(44), FORMAT_WAVEFORMATEX);
    ctx.memory.write::<u32>(dmt.wrapping_add(60), 0); // pUnk
    ctx.memory.write::<u32>(dmt.wrapping_add(64), format_len); // cbFormat
    ctx.memory.write::<u32>(dmt.wrapping_add(68), pb_format);
    if let Some(dst) = crate::guest::bytes_mut(&mut ctx.memory, pb_format, format.len()) {
        for (d, s) in dst.iter_mut().zip(&format) {
            *d = *s;
        }
    }

    let mut hr = S_OK;
    let mut made: Vec<Filter> = Vec::new();
    let mut results: Vec<u32> = Vec::new();
    for i in 0..count {
        let rclsid = descs
            .wrapping_add(i.wrapping_mul(DSEFFECTDESC_SIZE))
            .wrapping_add(8);
        let Some(clsid) = read_guid(ctx, rclsid) else {
            crate::guest::bad_pointer("IDirectSoundBuffer8::SetFX", rclsid);
            if hr == S_OK {
                hr = E_INVALIDARG;
            }
            results.push(DSFXR_UNKNOWN);
            continue;
        };
        ctx.memory.write::<u32>(out, 0);
        crate::register_hooks();
        let mut hr2 =
            crate::ole32::CoCreateInstance(ctx, rclsid, 0, CLSCTX_INPROC_SERVER, iid, out);
        let obj = ctx.memory.read::<u32>(out);
        // The code for a failure: DSFXR_UNKNOWN for an unregistered class (Wine: buffer.c
        // IDirectSoundBufferImpl_SetFX) or a rejected media type (dsound8.c:1836, Windows),
        // DSFXR_FAILED for any other (Wine).
        let mut failed_code = DSFXR_FAILED;
        if hr2 & 0x8000_0000 == 0 && obj != 0 {
            hr2 = call_method(ctx, obj, SLOT_SET_INPUT_TYPE, &[0, dmt, 0]).unwrap_or(E_UNEXPECTED);
            if hr2 & 0x8000_0000 == 0 {
                hr2 = call_method(ctx, obj, SLOT_SET_OUTPUT_TYPE, &[0, dmt, 0])
                    .unwrap_or(E_UNEXPECTED);
            }
            if hr2 & 0x8000_0000 != 0 {
                failed_code = DSFXR_UNKNOWN;
                call_method(ctx, obj, 2, &[]);
            }
        } else if hr2 & 0x8000_0000 == 0 {
            hr2 = E_UNEXPECTED;
        } else if hr2 == REGDB_E_CLASSNOTREG {
            failed_code = DSFXR_UNKNOWN;
        }
        if hr2 & 0x8000_0000 != 0 {
            if hr == S_OK {
                hr = hr2;
            }
            results.push(failed_code);
        } else {
            made.push(Filter { clsid, obj });
            results.push(DSFXR_LOCSOFTWARE);
        }
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);

    // The old effects go either way: a failed SetFX leaves none (dsound8.c:1708, Windows).
    if hr != S_OK {
        release_fx(ctx, this);
        for f in made {
            call_method(ctx, f.obj, 2, &[]);
        }
        for r in &mut results {
            if *r == DSFXR_LOCSOFTWARE {
                *r = DSFXR_PRESENT;
            }
        }
    } else {
        crate::faked::faked!(
            "dsound",
            "IDirectSoundBuffer8::SetFX: effects accepted but the mixer doesn't run them"
        );
        let old = {
            let mut fx = lock_fx();
            let old = retire_fx_locked(&mut fx, this);
            fx.next_id = fx.next_id.wrapping_add(1);
            let id = fx.next_id;
            fx.entries.push(FxEntry {
                id,
                buffer: this,
                filters: made,
                in_use: 0,
                retired: false,
            });
            old
        };
        for f in old {
            call_method(ctx, f.obj, 2, &[]);
        }
    }
    if codes != 0 {
        for (i, r) in results.iter().enumerate() {
            let at = codes.wrapping_add((i as u32).wrapping_mul(4));
            if crate::Ptr::<u32>::new(at)
                .write(&mut ctx.memory, *r)
                .is_none()
            {
                crate::guest::bad_pointer("IDirectSoundBuffer8::SetFX", at);
                break;
            }
        }
    }
    hr
}

/// IDirectSound3DBuffer: 21 methods. Each object stands for the buffer it was asked of
/// (`BUFFER_OF`); its parameters live with that buffer in dsound.rs (`dsound::set_3d`).
pub mod IDirectSound3DBuffer {
    use super::*;

    com_methods!(
        "IDirectSound3DBuffer",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetAllParameters",
            "GetConeAngles",
            "GetConeOrientation",
            "GetConeOutsideVolume",
            "GetMaxDistance",
            "GetMinDistance",
            "GetMode",
            "GetPosition",
            "GetVelocity",
            "SetAllParameters",
            "SetConeAngles",
            "SetConeOrientation",
            "SetConeOutsideVolume",
            "SetMaxDistance",
            "SetMinDistance",
            "SetMode",
            "SetPosition",
            "SetVelocity",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// 3D interface object -> its buffer and the interface's own reference count (Wine's
    /// `ref3D`). The entry lives as long as its buffer: the buffer is destroyed only when both its
    /// own count and this one are 0 (Wine's `numIfaces`), and then `forget` drops the entry.
    static BUFFER_OF: Mutex<Option<HashMap<u32, (u32, u32)>>> = Mutex::new(None);

    fn with_map<R>(f: impl FnOnce(&mut HashMap<u32, (u32, u32)>) -> R) -> R {
        let _audit =
            crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsound8::BUFFER_OF");
        f(BUFFER_OF
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(Default::default))
    }

    /// Whether `buffer`'s 3D interface still has references (the buffer then outlives its own
    /// final Release). Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Release (numIfaces).
    pub fn holds(buffer: u32) -> bool {
        with_map(|m| m.values().any(|&(b, refs)| b == buffer && refs > 0))
    }

    /// `buffer` was destroyed: its 3D interface goes with it.
    pub fn forget(buffer: u32) {
        with_map(|m| m.retain(|_, (b, _)| *b != buffer));
    }

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// The 3D interface of `buffer`, with one more reference: one object per buffer, handed out
    /// again on each query. Wine: dlls/dsound/buffer.c:920-923 (QueryInterface AddRefs it).
    pub fn of_buffer(ctx: &mut Context, buffer: u32) -> u32 {
        let have = with_map(|m| {
            m.iter_mut().find_map(|(o, (b, refs))| {
                (*b == buffer).then(|| {
                    *refs = refs.saturating_add(1);
                    *o
                })
            })
        });
        if let Some(obj) = have {
            return obj;
        }
        let obj = new(ctx);
        let (res, duplicate) = with_map(|m| {
            if let Some((&o, (_, refs))) = m.iter_mut().find(|(_, (b, _))| *b == buffer) {
                *refs = refs.saturating_add(1);
                (o, true)
            } else {
                m.insert(obj, (buffer, 1));
                (obj, false)
            }
        });
        if duplicate {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, obj);
        }
        res
    }

    /// Make `obj` stand for `buffer`, with one reference (tests: `of_buffer` makes a COM object).
    #[cfg(test)]
    pub(crate) fn bind(obj: u32, buffer: u32) {
        with_map(|m| m.insert(obj, (buffer, 1)));
    }

    fn buffer(this: u32) -> u32 {
        with_map(|m| m.get(&this).map_or(0, |e| e.0))
    }

    fn get(this: u32) -> Option<dsound::Params3d> {
        dsound::get_3d(buffer(this))
    }

    fn set(this: u32, apply: u32, f: impl FnOnce(&mut dsound::Params3d)) -> u32 {
        if dsound::set_3d(buffer(this), apply & DS3D_DEFERRED != 0, f) {
            S_OK
        } else {
            DSERR_INVALIDPARAM
        }
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectSound3DBuffer::QueryInterface");
        query_as_buffer(ctx, buffer(this), riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_AddRef
    // provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3DBufferImpl_AddRef/Release (LGPL-2.1-or-later)
    // (sound3d.c:406-417: its own count, ref3D.)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound3DBuffer::AddRef");
        with_map(|m| {
            m.get_mut(&this).map_or(0, |(_, refs)| {
                *refs = refs.saturating_add(1);
                *refs
            })
        })
    }

    /// ULONG ()
    // Wine: dlls/dsound/sound3d.c:419-430 IDirectSound3DBufferImpl_Release: at 0, the buffer is
    // destroyed if its own interfaces are released too (numIfaces).
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound3DBuffer::Release");
        let Some((buffer, refs)) = with_map(|m| {
            m.get_mut(&this).map(|(b, refs)| {
                *refs = refs.saturating_sub(1);
                (*b, *refs)
            })
        }) else {
            return 0;
        };
        if refs == 0 {
            dsound::IDirectSoundBuffer::destroy_if_released(ctx, buffer);
        }
        refs
    }

    /// HRESULT (LPDS3DBUFFER lpDs3dBuffer)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetAllParameters
    #[win32_derive::dllexport(nolock)]
    pub fn GetAllParameters(ctx: &mut Context, this: u32, lpDs3dBuffer: u32) -> u32 {
        note("IDirectSound3DBuffer::GetAllParameters");
        if lpDs3dBuffer == 0 || ctx.memory.read::<u32>(lpDs3dBuffer) < DS3DBUFFER_SIZE {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        write_params(ctx, lpDs3dBuffer, &p);
        S_OK
    }

    /// HRESULT (LPDWORD lpdwInsideConeAngle; LPDWORD lpdwOutsideConeAngle)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetConeAngles
    #[win32_derive::dllexport(nolock)]
    pub fn GetConeAngles(
        ctx: &mut Context,
        this: u32,
        lpdwInsideConeAngle: u32,
        lpdwOutsideConeAngle: u32,
    ) -> u32 {
        note("IDirectSound3DBuffer::GetConeAngles");
        if lpdwInsideConeAngle == 0 || lpdwOutsideConeAngle == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        put(ctx, lpdwInsideConeAngle, p.inside_cone);
        put(ctx, lpdwOutsideConeAngle, p.outside_cone);
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvOrientation)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetConeOrientation
    #[win32_derive::dllexport(nolock)]
    pub fn GetConeOrientation(ctx: &mut Context, this: u32, lpvOrientation: u32) -> u32 {
        note("IDirectSound3DBuffer::GetConeOrientation");
        if lpvOrientation == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        write_vec(ctx, lpvOrientation, p.cone_orientation);
        S_OK
    }

    /// HRESULT (LPLONG lplConeOutsideVolume)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetConeOutsideVolume
    #[win32_derive::dllexport(nolock)]
    pub fn GetConeOutsideVolume(ctx: &mut Context, this: u32, lplConeOutsideVolume: u32) -> u32 {
        note("IDirectSound3DBuffer::GetConeOutsideVolume");
        if lplConeOutsideVolume == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        put(ctx, lplConeOutsideVolume, p.cone_outside_volume as u32);
        S_OK
    }

    /// HRESULT (D3DVALUE* lpflMaxDistance)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetMaxDistance
    #[win32_derive::dllexport(nolock)]
    pub fn GetMaxDistance(ctx: &mut Context, this: u32, lpflMaxDistance: u32) -> u32 {
        note("IDirectSound3DBuffer::GetMaxDistance");
        if lpflMaxDistance == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        put(ctx, lpflMaxDistance, p.max_distance.to_bits());
        S_OK
    }

    /// HRESULT (D3DVALUE* lpflMinDistance)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetMinDistance
    #[win32_derive::dllexport(nolock)]
    pub fn GetMinDistance(ctx: &mut Context, this: u32, lpflMinDistance: u32) -> u32 {
        note("IDirectSound3DBuffer::GetMinDistance");
        if lpflMinDistance == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        put(ctx, lpflMinDistance, p.min_distance.to_bits());
        S_OK
    }

    /// HRESULT (LPDWORD lpwdMode)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetMode(ctx: &mut Context, this: u32, lpwdMode: u32) -> u32 {
        note("IDirectSound3DBuffer::GetMode");
        if lpwdMode == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        put(ctx, lpwdMode, p.mode);
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvPosition)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetPosition(ctx: &mut Context, this: u32, lpvPosition: u32) -> u32 {
        note("IDirectSound3DBuffer::GetPosition");
        if lpvPosition == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        write_vec(ctx, lpvPosition, p.position);
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvVelocity)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_GetVelocity
    #[win32_derive::dllexport(nolock)]
    pub fn GetVelocity(ctx: &mut Context, this: u32, lpvVelocity: u32) -> u32 {
        note("IDirectSound3DBuffer::GetVelocity");
        if lpvVelocity == 0 {
            return DSERR_INVALIDPARAM;
        }
        let Some(p) = get(this) else {
            return DSERR_INVALIDPARAM;
        };
        write_vec(ctx, lpvVelocity, p.velocity);
        S_OK
    }

    /// HRESULT (LPCDS3DBUFFER lpcDs3dBuffer; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetAllParameters
    #[win32_derive::dllexport(nolock)]
    pub fn SetAllParameters(ctx: &mut Context, this: u32, lpcDs3dBuffer: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetAllParameters");
        if lpcDs3dBuffer == 0 || ctx.memory.read::<u32>(lpcDs3dBuffer) != DS3DBUFFER_SIZE {
            return DSERR_INVALIDPARAM;
        }
        let new = read_params(ctx, lpcDs3dBuffer);
        trace_3d(|| format!("buffer {:#x}: {new:?} apply {dwApply}", buffer(this)));
        set(this, dwApply, |p| *p = new)
    }

    /// HRESULT (DWORD dwInsideConeAngle; DWORD dwOutsideConeAngle; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetConeAngles
    #[win32_derive::dllexport(nolock)]
    pub fn SetConeAngles(
        _ctx: &mut Context,
        this: u32,
        dwInsideConeAngle: u32,
        dwOutsideConeAngle: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DBuffer::SetConeAngles");
        set(this, dwApply, |p| {
            p.inside_cone = dwInsideConeAngle;
            p.outside_cone = dwOutsideConeAngle;
        })
    }

    /// HRESULT (D3DVALUE x; D3DVALUE y; D3DVALUE z; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetConeOrientation
    #[win32_derive::dllexport(nolock)]
    pub fn SetConeOrientation(
        _ctx: &mut Context,
        this: u32,
        x: u32,
        y: u32,
        z: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DBuffer::SetConeOrientation");
        set(this, dwApply, |p| p.cone_orientation = vec(x, y, z))
    }

    /// HRESULT (LONG lConeOutsideVolume; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetConeOutsideVolume
    #[win32_derive::dllexport(nolock)]
    pub fn SetConeOutsideVolume(
        _ctx: &mut Context,
        this: u32,
        lConeOutsideVolume: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DBuffer::SetConeOutsideVolume");
        set(this, dwApply, |p| {
            p.cone_outside_volume = lConeOutsideVolume as i32
        })
    }

    /// HRESULT (D3DVALUE flMaxDistance; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetMaxDistance
    #[win32_derive::dllexport(nolock)]
    pub fn SetMaxDistance(_ctx: &mut Context, this: u32, flMaxDistance: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetMaxDistance");
        set(this, dwApply, |p| {
            p.max_distance = f32::from_bits(flMaxDistance)
        })
    }

    /// HRESULT (D3DVALUE flMinDistance; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetMinDistance
    #[win32_derive::dllexport(nolock)]
    pub fn SetMinDistance(_ctx: &mut Context, this: u32, flMinDistance: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetMinDistance");
        set(this, dwApply, |p| {
            p.min_distance = f32::from_bits(flMinDistance)
        })
    }

    /// HRESULT (DWORD dwMode; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetMode
    #[win32_derive::dllexport(nolock)]
    pub fn SetMode(_ctx: &mut Context, this: u32, dwMode: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetMode");
        set(this, dwApply, |p| p.mode = dwMode)
    }

    /// HRESULT (D3DVALUE x; D3DVALUE y; D3DVALUE z; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetPosition(_ctx: &mut Context, this: u32, x: u32, y: u32, z: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetPosition");
        set(this, dwApply, |p| p.position = vec(x, y, z))
    }

    /// HRESULT (D3DVALUE x; D3DVALUE y; D3DVALUE z; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetVelocity
    #[win32_derive::dllexport(nolock)]
    pub fn SetVelocity(_ctx: &mut Context, this: u32, x: u32, y: u32, z: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DBuffer::SetVelocity");
        set(this, dwApply, |p| p.velocity = vec(x, y, z))
    }
}

/// IDirectSound3DListener: 18 methods. One listener per device (dsound.rs `set_listener`).
pub mod IDirectSound3DListener {
    use super::*;

    com_methods!(
        "IDirectSound3DListener",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetAllParameters",
            "GetDistanceFactor",
            "GetDopplerFactor",
            "GetOrientation",
            "GetPosition",
            "GetRolloffFactor",
            "GetVelocity",
            "SetAllParameters",
            "SetDistanceFactor",
            "SetDopplerFactor",
            "SetOrientation",
            "SetPosition",
            "SetRolloffFactor",
            "SetVelocity",
            "CommitDeferredSettings",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// The device's listener object (0: none yet): every query hands out the same one, as the
    /// primary buffer has one listener.
    static LISTENER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    /// The primary buffer it belongs to (its QueryInterface is the buffer's), and its own
    /// reference count (Wine's `ref3D` on the primary buffer).
    static PRIMARY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static REFS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// The listener of `primary`, with one more reference (Wine: dlls/dsound/primary.c:1134-1136).
    pub fn new(ctx: &mut Context, primary: u32) -> u32 {
        use std::sync::atomic::Ordering;
        PRIMARY.store(primary, Ordering::Release);
        REFS.fetch_add(1, Ordering::AcqRel);
        let have = LISTENER.load(Ordering::Acquire);
        if have != 0 {
            return have;
        }
        let obj = com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS);
        match LISTENER.compare_exchange(0, obj, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => obj,
            Err(existing) => {
                crate::kernel32::lock()
                    .process_heap
                    .free(&mut ctx.memory, obj);
                existing
            }
        }
    }

    /// Whether `this` is the listener object handed out.
    fn is_listener(this: u32) -> bool {
        this != 0 && this == LISTENER.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Make `obj` the listener (tests: `new` makes a COM object).
    #[cfg(test)]
    pub(crate) fn bind(obj: u32) {
        LISTENER.store(obj, std::sync::atomic::Ordering::Release);
    }

    fn set(apply: u32, f: impl FnOnce(&mut dsound::Listener3d)) -> u32 {
        dsound::set_listener(apply & DS3D_DEFERRED != 0, f);
        S_OK
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_QueryInterface
    // provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3DListenerImpl_QueryInterface/AddRef/Release (LGPL-2.1-or-later)
    // (sound3d.c:797-805: the primary buffer's QueryInterface: the buffer for IUnknown and
    // IDirectSoundBuffer, the listener again, E_NOINTERFACE (logged) for anything else.)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectSound3DListener::QueryInterface");
        let primary = PRIMARY.load(std::sync::atomic::Ordering::Acquire);
        dsound::IDirectSoundBuffer::QueryInterface(ctx, primary, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/dsound/sound3d.c:807-818 IDirectSound3DListenerImpl_AddRef (its own ref3D)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirectSound3DListener::AddRef");
        REFS.fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1)
    }

    /// ULONG ()
    // Wine: dlls/dsound/sound3d.c:820-832 IDirectSound3DListenerImpl_Release (capped at 0; the
    // primary buffer is the device's and stays)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        use std::sync::atomic::Ordering;
        note("IDirectSound3DListener::Release");
        let old = REFS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |r| {
                Some(r.saturating_sub(1))
            })
            .unwrap_or(0);
        old.saturating_sub(1)
    }

    /// HRESULT (LPDS3DLISTENER lpListener)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetAllParameter
    #[win32_derive::dllexport(nolock)]
    pub fn GetAllParameters(ctx: &mut Context, _this: u32, lpListener: u32) -> u32 {
        note("IDirectSound3DListener::GetAllParameters");
        if lpListener == 0 || ctx.memory.read::<u32>(lpListener) < DS3DLISTENER_SIZE {
            return DSERR_INVALIDPARAM;
        }
        let l = dsound::get_listener();
        write_listener(ctx, lpListener, &l);
        S_OK
    }

    /// HRESULT (D3DVALUE* lpflDistanceFactor)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetDistanceFactor
    #[win32_derive::dllexport(nolock)]
    pub fn GetDistanceFactor(ctx: &mut Context, _this: u32, lpflDistanceFactor: u32) -> u32 {
        note("IDirectSound3DListener::GetDistanceFactor");
        if lpflDistanceFactor == 0 {
            return DSERR_INVALIDPARAM;
        }
        put(
            ctx,
            lpflDistanceFactor,
            dsound::get_listener().distance_factor.to_bits(),
        );
        S_OK
    }

    /// HRESULT (D3DVALUE* lpflDopplerFactor)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetDopplerFactor
    #[win32_derive::dllexport(nolock)]
    pub fn GetDopplerFactor(ctx: &mut Context, _this: u32, lpflDopplerFactor: u32) -> u32 {
        note("IDirectSound3DListener::GetDopplerFactor");
        if lpflDopplerFactor == 0 {
            return DSERR_INVALIDPARAM;
        }
        put(
            ctx,
            lpflDopplerFactor,
            dsound::get_listener().doppler_factor.to_bits(),
        );
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvOrientFront; D3DVECTOR* lpvOrientTop)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetOrientation
    #[win32_derive::dllexport(nolock)]
    pub fn GetOrientation(
        ctx: &mut Context,
        _this: u32,
        lpvOrientFront: u32,
        lpvOrientTop: u32,
    ) -> u32 {
        note("IDirectSound3DListener::GetOrientation");
        if lpvOrientFront == 0 || lpvOrientTop == 0 {
            return DSERR_INVALIDPARAM;
        }
        let l = dsound::get_listener();
        write_vec(ctx, lpvOrientFront, l.front);
        write_vec(ctx, lpvOrientTop, l.top);
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvPosition)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetPosition(ctx: &mut Context, _this: u32, lpvPosition: u32) -> u32 {
        note("IDirectSound3DListener::GetPosition");
        if lpvPosition == 0 {
            return DSERR_INVALIDPARAM;
        }
        write_vec(ctx, lpvPosition, dsound::get_listener().position);
        S_OK
    }

    /// HRESULT (D3DVALUE* lpflRolloffFactor)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetRolloffFactor
    #[win32_derive::dllexport(nolock)]
    pub fn GetRolloffFactor(ctx: &mut Context, _this: u32, lpflRolloffFactor: u32) -> u32 {
        note("IDirectSound3DListener::GetRolloffFactor");
        if lpflRolloffFactor == 0 {
            return DSERR_INVALIDPARAM;
        }
        put(
            ctx,
            lpflRolloffFactor,
            dsound::get_listener().rolloff_factor.to_bits(),
        );
        S_OK
    }

    /// HRESULT (D3DVECTOR* lpvVelocity)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_GetVelocity
    #[win32_derive::dllexport(nolock)]
    pub fn GetVelocity(ctx: &mut Context, _this: u32, lpvVelocity: u32) -> u32 {
        note("IDirectSound3DListener::GetVelocity");
        if lpvVelocity == 0 {
            return DSERR_INVALIDPARAM;
        }
        write_vec(ctx, lpvVelocity, dsound::get_listener().velocity);
        S_OK
    }

    /// HRESULT (LPCDS3DLISTENER lpcListener; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetAllParameters
    #[win32_derive::dllexport(nolock)]
    pub fn SetAllParameters(ctx: &mut Context, _this: u32, lpcListener: u32, dwApply: u32) -> u32 {
        note("IDirectSound3DListener::SetAllParameters");
        if lpcListener == 0 {
            return DSERR_INVALIDPARAM;
        }
        let new = read_listener(ctx, lpcListener);
        trace_3d(|| format!("listener: {new:?} apply {dwApply}"));
        set(dwApply, |l| *l = new)
    }

    /// HRESULT (D3DVALUE flDistanceFactor; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetDistanceFactor
    #[win32_derive::dllexport(nolock)]
    pub fn SetDistanceFactor(
        _ctx: &mut Context,
        _this: u32,
        flDistanceFactor: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetDistanceFactor");
        set(dwApply, |l| {
            l.distance_factor = f32::from_bits(flDistanceFactor)
        })
    }

    /// HRESULT (D3DVALUE flDopplerFactor; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetDopplerFactor
    #[win32_derive::dllexport(nolock)]
    pub fn SetDopplerFactor(
        _ctx: &mut Context,
        _this: u32,
        flDopplerFactor: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetDopplerFactor");
        set(dwApply, |l| {
            l.doppler_factor = f32::from_bits(flDopplerFactor)
        })
    }

    // provenance: wine-port dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetOrientation (lines 968-995), AngleBetweenVectorsDeg (lines 108-134) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// HRESULT (D3DVALUE xFront; D3DVALUE yFront; D3DVALUE zFront; D3DVALUE xTop; D3DVALUE yTop; D3DVALUE zTop; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetOrientation
    #[win32_derive::dllexport(nolock)]
    pub fn SetOrientation(
        _ctx: &mut Context,
        _this: u32,
        xFront: u32,
        yFront: u32,
        zFront: u32,
        xTop: u32,
        yTop: u32,
        zTop: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetOrientation");
        // Front and top at 0 degrees (parallel) are refused. Wine's AngleBetweenVectorsRad
        // answers 0 for a zero-length vector, so that is refused too (ds3d.c:1378-1388). A NaN
        // length is refused as well: Wine's tests expect DSERR_INVALIDPARAM for (0,0,NaN)/(0,NaN,0)
        // and all-NaN (ds3d.c:1390-1392), and the listener keeps its orientation (1398-1403).
        let (front, top) = (vec(xFront, yFront, zFront), vec(xTop, yTop, zTop));
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (lf, lt) = (dot(front, front).sqrt(), dot(top, top).sqrt());
        if lf == 0.0 || lt == 0.0 || lf.is_nan() || lt.is_nan() {
            return DSERR_INVALIDPARAM;
        }
        let cos = dot(front, top) / (lf * lt);
        if cos.clamp(-1.0, 1.0).acos().to_degrees() == 0.0 {
            return DSERR_INVALIDPARAM;
        }
        set(dwApply, |l| {
            l.front = vec(xFront, yFront, zFront);
            l.top = vec(xTop, yTop, zTop);
        })
    }

    /// HRESULT (D3DVALUE x; D3DVALUE y; D3DVALUE z; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetPosition(
        _ctx: &mut Context,
        _this: u32,
        x: u32,
        y: u32,
        z: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetPosition");
        set(dwApply, |l| l.position = vec(x, y, z))
    }

    /// HRESULT (D3DVALUE flRolloffFactor; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetRolloffFactor
    #[win32_derive::dllexport(nolock)]
    pub fn SetRolloffFactor(
        _ctx: &mut Context,
        _this: u32,
        flRolloffFactor: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetRolloffFactor");
        set(dwApply, |l| {
            l.rolloff_factor = f32::from_bits(flRolloffFactor)
        })
    }

    /// HRESULT (D3DVALUE x; D3DVALUE y; D3DVALUE z; DWORD dwApply)
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetVelocity
    #[win32_derive::dllexport(nolock)]
    pub fn SetVelocity(
        _ctx: &mut Context,
        _this: u32,
        x: u32,
        y: u32,
        z: u32,
        dwApply: u32,
    ) -> u32 {
        note("IDirectSound3DListener::SetVelocity");
        set(dwApply, |l| l.velocity = vec(x, y, z))
    }

    /// HRESULT ()
    // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_CommitDeferredSettings
    #[win32_derive::dllexport(nolock)]
    pub fn CommitDeferredSettings(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectSound3DListener::CommitDeferredSettings");
        if !is_listener(this) {
            return DSERR_INVALIDPARAM;
        }
        dsound::commit_3d();
        S_OK
    }
}

/// IDirectSoundNotify: a CTRLPOSITIONNOTIFY buffer's position events.
pub mod IDirectSoundNotify {
    use super::*;

    com_methods!(
        "IDirectSoundNotify",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetNotificationPositions",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Notify interface object -> its buffer and the interface's own reference count (Wine's
    /// `refn`): the buffer lives on while it is above 0 (Wine's `numIfaces`).
    static BUFFER_OF: Mutex<Option<HashMap<u32, (u32, u32)>>> = Mutex::new(None);

    fn with_map<R>(f: impl FnOnce(&mut HashMap<u32, (u32, u32)>) -> R) -> R {
        let _audit =
            crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsound8::BUFFER_OF");
        f(BUFFER_OF
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(Default::default))
    }

    /// Whether `buffer`'s notify interface still has references.
    pub fn holds(buffer: u32) -> bool {
        with_map(|m| m.values().any(|&(b, refs)| b == buffer && refs > 0))
    }

    /// `buffer` was destroyed: its notify interface goes with it.
    pub fn forget(buffer: u32) {
        with_map(|m| m.retain(|_, (b, _)| *b != buffer));
    }

    fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
    /// The notify interface of `buffer`, with one more reference: one object per buffer.
    // Wine: buffer.c:909-913 (the buffer's embedded IDirectSoundNotify_iface, AddRef'd)
    pub fn of_buffer(ctx: &mut Context, buffer: u32) -> u32 {
        let have = with_map(|m| {
            m.iter_mut().find_map(|(o, (b, refs))| {
                (*b == buffer).then(|| {
                    *refs = refs.saturating_add(1);
                    *o
                })
            })
        });
        if let Some(obj) = have {
            return obj;
        }
        let obj = new(ctx);
        let (res, duplicate) = with_map(|m| {
            if let Some((&o, (_, refs))) = m.iter_mut().find(|(_, (b, _))| *b == buffer) {
                *refs = refs.saturating_add(1);
                (o, true)
            } else {
                m.insert(obj, (buffer, 1));
                (obj, false)
            }
        });
        if duplicate {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, obj);
        }
        res
    }

    fn buffer(this: u32) -> u32 {
        with_map(|m| m.get(&this).map_or(0, |e| e.0))
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_QueryInterface
    // Wine: dlls/dsound/buffer.c IDirectSoundNotifyImpl_QueryInterface (the buffer's)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_as_buffer(ctx, buffer(this), riid, ppvObject)
    }

    /// ULONG ()
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_AddRef
    // Wine: dlls/dsound/buffer.c IDirectSoundNotifyImpl_AddRef (its own count, refn)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        with_map(|m| {
            m.get_mut(&this).map_or(0, |(_, refs)| {
                *refs = refs.saturating_add(1);
                *refs
            })
        })
    }

    /// ULONG ()
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_Release
    // Wine: dlls/dsound/buffer.c IDirectSoundNotifyImpl_Release (at 0 the buffer goes if its
    // other interfaces are released too: numIfaces)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let Some((buffer, refs)) = with_map(|m| {
            m.get_mut(&this).map(|(b, refs)| {
                *refs = refs.saturating_sub(1);
                (*b, *refs)
            })
        }) else {
            return 0;
        };
        if refs == 0 {
            dsound::IDirectSoundBuffer::destroy_if_released(ctx, buffer);
        }
        refs
    }

    /// HRESULT (DWORD cPositionNotifies; LPCDSBPOSITIONNOTIFY lpcPositionNotifies)
    // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_SetNotificationPositions
    // Wine: dlls/dsound/buffer.c IDirectSoundNotifyImpl_SetNotificationPositions (positions but
    // no array: DSERR_INVALIDPARAM; the array copied and sorted; none clears)
    #[win32_derive::dllexport(nolock)]
    pub fn SetNotificationPositions(
        ctx: &mut Context,
        this: u32,
        cPositionNotifies: u32,
        lpcPositionNotifies: u32,
    ) -> u32 {
        if cPositionNotifies > 0 && lpcPositionNotifies == 0 {
            return DSERR_INVALIDPARAM;
        }
        let n = usize::try_from(cPositionNotifies).unwrap_or(usize::MAX);
        let Some(bytes) =
            crate::guest::bytes(&ctx.memory, lpcPositionNotifies, n.saturating_mul(8))
        else {
            // Windows would fault reading the array.
            crate::guest::bad_pointer(
                "IDirectSoundNotify::SetNotificationPositions",
                lpcPositionNotifies,
            );
            return DSERR_INVALIDPARAM;
        };
        let positions = bytes
            .chunks_exact(8)
            .map(|c| {
                let mut words = c
                    .chunks_exact(4)
                    .map(|w| <[u8; 4]>::try_from(w).map_or(0, u32::from_le_bytes));
                (words.next().unwrap_or(0), words.next().unwrap_or(0))
            })
            .collect();
        if dsound::set_notifies(buffer(this), positions) {
            S_OK
        } else {
            DSERR_INVALIDPARAM
        }
    }
}

// ---- Class objects: dsound's DllGetClassObject (dsound.rs) hands these out.

const CLSID_DIRECTSOUND: u128 = 0x47d4d946_62e8_11cf_93bc_444553540000;
const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
pub(crate) const CLSID_DIRECTSOUNDFULLDUPLEX: u128 = 0xfea4300c_7959_4147_b26a_2377b9e7a91d;
// provenance: wine-data/fact dlls/dsound/dsound_main.c DSOUND_CF (lines 702-710)
/// The classes Wine's dsound also serves, which winapi has no class object for.
const UNSERVED_CLASSES: [(u128, &str); 1] = [(
    0x11ab3ec0_25ec_11d1_a4d8_00c04fc28aca,
    "CLSID_DirectSoundPrivate",
)];
const CLSID_DIRECTSOUNDCAPTURE: u128 = 0xb0210780_89cd_11d0_af08_00a0c925cd16;
const CLSID_DIRECTSOUNDCAPTURE8: u128 = 0xe4bcac13_7f99_4908_9a8e_74e3bf24b6e1;
const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_ICLASSFACTORY: u128 = 0x00000001_0000_0000_c000_000000000046;
const IID_IDIRECTSOUND: u128 = 0x279afa83_4981_11ce_a521_0020af0be560;
const IID_IDIRECTSOUND8: u128 = 0xc50a7e93_f395_4834_9ef6_7fa99de50966;
const E_POINTER: u32 = 0x8000_4003;
const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

/// A GUID as the number its text form spells (Data1-Data2-Data3-Data4).
fn guid(ctx: &Context, addr: u32) -> u128 {
    let b: [u8; 16] = ctx.memory.read(addr);
    let data1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u128;
    let data2 = u16::from_le_bytes([b[4], b[5]]) as u128;
    let data3 = u16::from_le_bytes([b[6], b[7]]) as u128;
    let data4 = u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

/// The class objects, made on first use: DirectSound's, DirectSound8's, DirectSoundFullDuplex's,
/// DirectSoundCapture's and DirectSoundCapture8's. Static, as Wine's DSOUND_CF array: AddRef and
/// Release don't count.
static FACTORIES: Mutex<[u32; 5]> = Mutex::new([0; 5]);

// provenance: wine-informed dlls/dsound/dsound_main.c DllGetClassObject (lines 729-759), DSOUND_CF (lines 702-710) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// DllGetClassObject: the class object of DirectSound or DirectSound8, as IClassFactory or
/// IUnknown, and full duplex's and capture's. The private property set has none here (Wine has):
/// CLASS_E_CLASSNOTAVAILABLE, faked.
// Wine: dlls/dsound/dsound_main.c DllGetClassObject
pub fn get_class_object(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    if ppv == 0 {
        return DSERR_INVALIDPARAM; // E_INVALIDARG
    }
    ctx.memory.write::<u32>(ppv, 0);
    let iid = guid(ctx, riid);
    if iid != IID_ICLASSFACTORY && iid != IID_IUNKNOWN {
        return E_NOINTERFACE;
    }
    let clsid = guid(ctx, rclsid);
    let slot = match clsid {
        CLSID_DIRECTSOUND => 0,
        CLSID_DIRECTSOUND8 => 1,
        CLSID_DIRECTSOUNDFULLDUPLEX => 2,
        CLSID_DIRECTSOUNDCAPTURE => 3,
        CLSID_DIRECTSOUNDCAPTURE8 => 4,
        _ => {
            if let Some((_, name)) = UNSERVED_CLASSES.iter().find(|(c, _)| *c == clsid) {
                crate::faked::hit_dyn(
                    "class",
                    "dsound",
                    &format!("DllGetClassObject({name}) refused (CLASS_E_CLASSNOTAVAILABLE)"),
                );
            }
            return CLASS_E_CLASSNOTAVAILABLE;
        }
    };
    let made = {
        let _audit =
            crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsound8::FACTORIES");
        *FACTORIES.lock().unwrap_or_else(|e| e.into_inner())
    };
    let have = made.get(slot).copied().unwrap_or(0);
    let obj = if have != 0 {
        have
    } else {
        let f = IClassFactory::new(ctx);
        let (res, duplicate) = {
            let _audit = crate::gil::lock_audit::push(
                crate::gil::lock_audit::DSOUND_AUX,
                "dsound8::FACTORIES",
            );
            let mut made = FACTORIES.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = made.get_mut(slot) {
                if *s != 0 {
                    (*s, true)
                } else {
                    *s = f;
                    (f, false)
                }
            } else {
                (f, false)
            }
        };
        if duplicate {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, f);
        }
        res
    };
    ctx.memory.write::<u32>(ppv, obj);
    S_OK
}

/// dsound's class factory (DllGetClassObject).
// Wine: dlls/dsound/dsound_main.c DSCF_*
pub mod IClassFactory {
    use super::*;

    com_methods!(
        "IClassFactory",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateInstance",
            "LockServer",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dsound/dsound_main.c DSCF_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        if ppvObject == 0 {
            return E_POINTER;
        }
        let iid = guid(ctx, riid);
        if iid == IID_IUNKNOWN || iid == IID_ICLASSFACTORY {
            ctx.memory.write::<u32>(ppvObject, this);
            return S_OK;
        }
        ctx.memory.write::<u32>(ppvObject, 0);
        E_NOINTERFACE
    }

    /// A static object: Wine's DSCF_AddRef answers 2.
    // Wine: dlls/dsound/dsound_main.c DSCF_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        2
    }

    /// A static object, never freed: Wine's DSCF_Release answers 1.
    // Wine: dlls/dsound/dsound_main.c DSCF_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    /// A new DirectSound (8) object, asked for as IUnknown, IDirectSound or (DirectSound8's
    /// class only) IDirectSound8, not initialized until its Initialize (as Wine's).
    // Wine: dlls/dsound/dsound_main.c DSCF_CreateInstance, dsound.c IDirectSoundImpl_Create,
    // IDirectSound8Impl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn CreateInstance(
        ctx: &mut Context,
        this: u32,
        pUnkOuter: u32,
        riid: u32,
        ppvObject: u32,
    ) -> u32 {
        if pUnkOuter != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        if ppvObject == 0 {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write::<u32>(ppvObject, 0);
        let made = {
            let _audit = crate::gil::lock_audit::push(
                crate::gil::lock_audit::DSOUND_AUX,
                "dsound8::FACTORIES",
            );
            *FACTORIES.lock().unwrap_or_else(|e| e.into_inner())
        };
        if made[2] == this {
            return FullDuplex::create(ctx, riid, ppvObject);
        }
        let iid = guid(ctx, riid);
        if made[3] == this || made[4] == this {
            // Wine: DSOUND_CaptureCreate(8) makes an uninitialized capture object for
            // IUnknown or IDirectSoundCapture(8), E_NOINTERFACE for anything else
            // (tests/propset.c:211-214). winapi has no capture object: the class answers
            // REGDB_E_CLASSNOTREG, which Wine's tests/capture.c:198 also takes.
            if iid != IID_IUNKNOWN && iid != IID_IDIRECTSOUNDCAPTURE {
                return E_NOINTERFACE;
            }
            crate::faked::faked!(
                "dsound",
                "DirectSoundCapture class: no capture object (REGDB_E_CLASSNOTREG)"
            );
            return REGDB_E_CLASSNOTREG;
        }
        let ds8 = made[1] == this;
        let ok =
            iid == IID_IUNKNOWN || iid == IID_IDIRECTSOUND || (ds8 && iid == IID_IDIRECTSOUND8);
        if !ok {
            return E_NOINTERFACE;
        }
        // Not initialized until its Initialize, as Wine's.
        let obj = if ds8 {
            create(ctx)
        } else {
            dsound::create(ctx)
        };
        let obj = dsound::uninitialized(obj);
        ctx.memory.write::<u32>(ppvObject, obj);
        S_OK
    }

    // Wine: dlls/dsound/dsound_main.c DSCF_LockServer (a stub that succeeds there too: nothing
    // to keep loaded)
    #[win32_derive::dllexport(nolock)]
    pub fn LockServer(_ctx: &mut Context, _this: u32, _fLock: u32) -> u32 {
        S_OK
    }
}

#[cfg(test)]
mod class_object_tests {
    use super::*;

    fn write_guid(ctx: &mut Context, at: u32, g: u128) {
        let b = g.to_be_bytes();
        ctx.memory
            .write::<u32>(at, u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        ctx.memory
            .write::<u16>(at + 4, u16::from_be_bytes([b[4], b[5]]));
        ctx.memory
            .write::<u16>(at + 6, u16::from_be_bytes([b[6], b[7]]));
        for (i, x) in b[8..].iter().enumerate() {
            ctx.memory.write::<u8>(at + 8 + i as u32, *x);
        }
    }

    /// Wine's dlls/dsound/tests/propset.c: no out pointer is DSERR_INVALIDPARAM, an interface
    /// other than IClassFactory/IUnknown E_NOINTERFACE (before the class is looked at), and a
    /// class without an object CLASS_E_CLASSNOTAVAILABLE.
    #[test]
    fn get_class_object_refusals() {
        let mut ctx = crate::test_util::context();
        let (clsid, iid, out) = (0x2000, 0x2010, 0x2020);
        write_guid(&mut ctx, clsid, CLSID_DIRECTSOUND);
        write_guid(&mut ctx, iid, IID_ICLASSFACTORY);
        assert_eq!(
            get_class_object(&mut ctx, clsid, iid, 0),
            DSERR_INVALIDPARAM
        );
        write_guid(&mut ctx, iid, IID_IDIRECTSOUND);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(get_class_object(&mut ctx, clsid, iid, out), E_NOINTERFACE);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        write_guid(&mut ctx, iid, IID_IUNKNOWN);
        write_guid(&mut ctx, clsid, UNSERVED_CLASSES[0].0);
        assert_eq!(
            get_class_object(&mut ctx, clsid, iid, out),
            CLASS_E_CLASSNOTAVAILABLE
        );
        // The GUID reader against a known layout: IID_IUnknown's bytes.
        assert_eq!(
            ctx.memory.read::<[u8; 16]>(iid),
            [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]
        );
        assert_eq!(guid(&ctx, iid), IID_IUNKNOWN);
    }
}

// ---- DirectSoundFullDuplex (CLSID_DirectSoundFullDuplex): its IUnknown and
// IDirectSoundFullDuplex, each with its own count, the object going when both are 0.

const E_INVALIDARG: u32 = 0x8007_0057;
const IID_IDIRECTSOUNDFULLDUPLEX: u128 = 0xedcb4c7a_daab_4216_a42e_6c50596ddc1d;
const IID_IDIRECTSOUNDCAPTURE: u128 = 0xb0210781_89cd_11d0_af08_00a0c925cd16;
const DSERR_ALREADYINITIALIZED: u32 = 0x8878_0082;

/// A full-duplex object: its two interface objects and counts (Wine's ref, refdsfd, numIfaces),
/// and the render device once Initialize has made one (Wine's ds8_unk; never here, as
/// Initialize can't make the capture device).
struct Duplex {
    unk: u32,
    dsfd: u32,
    ref_unk: u32,
    ref_dsfd: u32,
    ifaces: u32,
    ds8: u32,
}

static DUPLEX: Mutex<Vec<Duplex>> = Mutex::new(Vec::new());

fn lock_duplex() -> crate::gil::lock_audit::RankedMutexGuard<Vec<Duplex>> {
    let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsound8::DUPLEX");
    crate::gil::lock_audit::RankedMutexGuard::new(
        DUPLEX.lock().unwrap_or_else(|e| e.into_inner()),
        audit,
    )
}

fn with_duplex<R>(obj: u32, f: impl FnOnce(&mut Duplex) -> R) -> Option<R> {
    let mut all = lock_duplex();
    all.iter_mut()
        .find(|d| d.unk == obj || d.dsfd == obj)
        .map(f)
}

// provenance: wine-informed dlls/dsound/duplex.c IUnknownImpl_QueryInterface
/// QueryInterface of either interface: IUnknown and IDirectSoundFullDuplex (AddRef'd); the
/// render and capture interfaces once initialized (never here); else E_NOINTERFACE.
// Wine: dlls/dsound/duplex.c IUnknownImpl_QueryInterface (NULL ppv E_INVALIDARG; ds8_unk and
// dsc8_unk only after Initialize)
fn duplex_query(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    if ppv == 0 {
        return E_INVALIDARG;
    }
    let iid = guid(ctx, riid);
    let obj = with_duplex(this, |d| {
        if iid == IID_IUNKNOWN {
            d.ref_unk = d.ref_unk.saturating_add(1);
            if d.ref_unk == 1 {
                d.ifaces = d.ifaces.saturating_add(1);
            }
            d.unk
        } else if iid == IID_IDIRECTSOUNDFULLDUPLEX {
            d.ref_dsfd = d.ref_dsfd.saturating_add(1);
            if d.ref_dsfd == 1 {
                d.ifaces = d.ifaces.saturating_add(1);
            }
            d.dsfd
        } else {
            let _ = (IID_IDIRECTSOUND, IID_IDIRECTSOUND8, IID_IDIRECTSOUNDCAPTURE);
            0
        }
    })
    .unwrap_or(0);
    ctx.memory.write::<u32>(ppv, obj);
    if obj == 0 { E_NOINTERFACE } else { S_OK }
}

/// Its IUnknown.
pub mod FullDuplexUnknown {
    use super::*;

    com_methods!("FullDuplexUnknown", ["QueryInterface", "AddRef", "Release"]);

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IUnknownImpl_QueryInterface
    // Wine: dlls/dsound/duplex.c IUnknownImpl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        duplex_query(ctx, this, riid, ppvObject)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IUnknownImpl_AddRef
    // Wine: dlls/dsound/duplex.c IUnknownImpl_AddRef (ref; at 1, numIfaces + 1)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        with_duplex(this, |d| {
            d.ref_unk = d.ref_unk.saturating_add(1);
            if d.ref_unk == 1 {
                d.ifaces = d.ifaces.saturating_add(1);
            }
            d.ref_unk
        })
        .unwrap_or(0)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IUnknownImpl_Release
    // Wine: dlls/dsound/duplex.c IUnknownImpl_Release (at 0, numIfaces - 1; at 0 too, destroyed)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        let mut all = lock_duplex();
        let Some(pos) = all.iter().position(|d| d.unk == this || d.dsfd == this) else {
            return 0;
        };
        let d = &mut all[pos];
        d.ref_unk = d.ref_unk.saturating_sub(1);
        let refs = d.ref_unk;
        if refs == 0 {
            d.ifaces = d.ifaces.saturating_sub(1);
            if d.ifaces == 0 {
                all.remove(pos);
            }
        }
        refs
    }
}

/// IDirectSoundFullDuplex.
pub mod IDirectSoundFullDuplex {
    use super::*;

    com_methods!(
        "IDirectSoundFullDuplex",
        ["QueryInterface", "AddRef", "Release", "Initialize"]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_QueryInterface
    // Wine: dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_QueryInterface (the IUnknown's)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        duplex_query(ctx, this, riid, ppvObject)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_AddRef
    // Wine: dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_AddRef (refdsfd)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        with_duplex(this, |d| {
            d.ref_dsfd = d.ref_dsfd.saturating_add(1);
            if d.ref_dsfd == 1 {
                d.ifaces = d.ifaces.saturating_add(1);
            }
            d.ref_dsfd
        })
        .unwrap_or(0)
    }

    // provenance: wine-informed dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_Release
    // Wine: dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        let mut all = lock_duplex();
        let Some(pos) = all.iter().position(|d| d.unk == this || d.dsfd == this) else {
            return 0;
        };
        let d = &mut all[pos];
        d.ref_dsfd = d.ref_dsfd.saturating_sub(1);
        let refs = d.ref_dsfd;
        if refs == 0 {
            d.ifaces = d.ifaces.saturating_sub(1);
            if d.ifaces == 0 {
                all.remove(pos);
            }
        }
        refs
    }

    // provenance: wine-informed dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_Initialize
    /// Initialize: no buffer out-pointers E_INVALIDARG (both NULLed first otherwise); already
    /// initialized DSERR_ALREADYINITIALIZED; then the render device and buffer are made and the
    /// capture device is opened, which fails here (no capture device: DSERR_NODRIVER for the
    /// default device), so what was made is released and that error returned.
    // Wine: dlls/dsound/duplex.c IDirectSoundFullDuplexImpl_Initialize (render first:
    // IDirectSound8 Initialize, SetCooperativeLevel, CreateSoundBuffer; then capture Initialize;
    // on any failure the made objects released, *dsb8 and *dscb8 NULL)
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(
        ctx: &mut Context,
        this: u32,
        pCaptureGuid: u32,
        pRendererGuid: u32,
        lpDscBufferDesc: u32,
        lpDsBufferDesc: u32,
        hWnd: u32,
        dwLevel: u32,
        lplpDirectSoundCaptureBuffer8: u32,
        lplpDirectSoundBuffer8: u32,
    ) -> u32 {
        let _ = lpDscBufferDesc;
        let (pdscb8, pdsb8) = (lplpDirectSoundCaptureBuffer8, lplpDirectSoundBuffer8);
        if pdscb8 == 0 || pdsb8 == 0 {
            return E_INVALIDARG;
        }
        ctx.memory.write::<u32>(pdscb8, 0);
        ctx.memory.write::<u32>(pdsb8, 0);
        if with_duplex(this, |d| d.ds8 != 0).unwrap_or(false) {
            return DSERR_ALREADYINITIALIZED;
        }
        // The render side.
        let ds8 = dsound::uninitialized(create(ctx));
        let mut hr = dsound::IDirectSound::Initialize(ctx, ds8, pRendererGuid);
        if hr == S_OK {
            dsound::IDirectSound::SetCooperativeLevel(ctx, ds8, hWnd, dwLevel);
            hr = dsound::IDirectSound::CreateSoundBuffer(ctx, ds8, lpDsBufferDesc, pdsb8, 0);
        }
        if hr == S_OK {
            // The capture side: no capture device.
            crate::faked::faked!(
                "dsound",
                "no capture device: IDirectSoundFullDuplex::Initialize fails"
            );
            hr = dsound::capture_device_error(ctx, pCaptureGuid);
        }
        let buffer = ctx.memory.read::<u32>(pdsb8);
        if buffer != 0 {
            dsound::IDirectSoundBuffer::Release(ctx, buffer);
            ctx.memory.write::<u32>(pdsb8, 0);
        }
        dsound::IDirectSound::Release(ctx, ds8);
        hr
    }
}

// provenance: wine-informed dlls/dsound/duplex.c DSOUND_FullDuplexCreate
/// A new full-duplex object asked for as `riid`: made with its IUnknown counted once, queried,
/// then that count released (so a failed query leaves nothing).
// Wine: dlls/dsound/duplex.c DSOUND_FullDuplexCreate (ref 1, refdsfd 0, numIfaces 1; QI; Release)
pub(crate) fn full_duplex_create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
    let unk = FullDuplexUnknown::new(ctx);
    let dsfd = IDirectSoundFullDuplex::new(ctx);
    lock_duplex().push(Duplex {
        unk,
        dsfd,
        ref_unk: 1,
        ref_dsfd: 0,
        ifaces: 1,
        ds8: 0,
    });
    let hr = duplex_query(ctx, unk, riid, ppv);
    FullDuplexUnknown::Release(ctx, unk);
    hr
}

// provenance: wine-informed dlls/dsound/duplex.c DSOUND_FullDuplexCreate
/// A new full-duplex object as its IDirectSoundFullDuplex (counted once), for
/// DirectSoundFullDuplexCreate: what full_duplex_create leaves after querying that interface.
// Wine: dlls/dsound/duplex.c DSOUND_FullDuplexCreate with IID_IDirectSoundFullDuplex (ref 0,
// refdsfd 1, numIfaces 1)
pub(crate) fn full_duplex_new(ctx: &mut Context) -> u32 {
    let unk = FullDuplexUnknown::new(ctx);
    let dsfd = IDirectSoundFullDuplex::new(ctx);
    lock_duplex().push(Duplex {
        unk,
        dsfd,
        ref_unk: 0,
        ref_dsfd: 1,
        ifaces: 1,
        ds8: 0,
    });
    dsfd
}

pub mod FullDuplex {
    use super::*;

    /// The class factory's CreateInstance for CLSID_DirectSoundFullDuplex.
    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        full_duplex_create(ctx, riid, ppv)
    }
}

#[cfg(test)]
#[path = "dsound8_fix_tests.rs"]
mod dsound8_fix_tests;

#[cfg(test)]
#[path = "dsound8_orient_tests.rs"]
mod dsound8_orient_tests;

#[cfg(test)]
#[path = "dsound8_capture_cf_tests.rs"]
mod dsound8_capture_cf_tests;

#[cfg(test)]
#[path = "dsound8_primary_qi_tests.rs"]
mod dsound8_primary_qi_tests;

#[cfg(test)]
#[path = "dsound8_acquire_tests.rs"]
mod dsound8_acquire_tests;

#[cfg(test)]
#[path = "dsound8_crysis_tests.rs"]
mod dsound8_crysis_tests;

#[cfg(test)]
#[path = "dsound8_dmo_process_tests.rs"]
mod dsound8_dmo_process_tests;
