// SPDX-License-Identifier: Apache-2.0
// The expected values restate Wine's test data and the answers of Wine's implementation (cited
// per test); the code is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dsound/tests/ds3d8.c, ds3d.c, propset.c:
//   Copyright (c) 2002-2004 Francois Gouget
//   Copyright (c) 2007 Maarten Lankhorst
// Wine 12.0-rc1 dlls/dsound/buffer.c, sound3d.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Rob Riggs
//   Copyright 2000-2002 TransGaming Technologies, Inc.
//! The DirectSound 8 interfaces Crysis's FMOD Ex reaches (crysis lane, 2026-12-16): the
//! IDirectSoundBuffer8 methods, the 3D buffer's QueryInterface, the listener's reference count and
//! the buffer's IKsPropertySet (FMOD's EAX probe), each called through its own export.

use super::*;
use crate::dsound_propset::IKsPropertySet as Ks;
use crate::test_util::{context, in_own_process};

const DS_OK: u32 = 0;
const DSERR_INVALIDPARAM: u32 = 0x8007_0057;
const DSERR_CONTROLUNAVAIL: u32 = 0x8878_001e;
const DSERR_INVALIDCALL: u32 = 0x8878_0032;
const DSERR_ALREADYINITIALIZED: u32 = 0x8878_0082;
const E_PROP_ID_UNSUPPORTED: u32 = 0x8007_0490;
const DSBCAPS_LOCSOFTWARE: u32 = 0x8;

const RIID: u32 = 0x3000;
const OUT: u32 = 0x3020;
const OUT2: u32 = 0x3024;
/// A DSBCAPS (20 bytes) or a WAVEFORMATEX (18).
const STRUCT: u32 = 0x3040;
const BUF8_VTABLE: u32 = 0x5100;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    unsafe {
        *std::ptr::addr_of_mut!(IDirectSoundBuffer8::VTABLE) = BUF8_VTABLE;
        *std::ptr::addr_of_mut!(IDirectSound3DBuffer::VTABLE) = 0x5200;
        *std::ptr::addr_of_mut!(IDirectSound3DListener::VTABLE) = 0x5300;
        *std::ptr::addr_of_mut!(crate::dsound_propset::IKsPropertySet::VTABLE) = 0x5400;
    }
    ctx
}

/// A DirectSoundCreate8 secondary buffer at `at` (its vtable IDirectSoundBuffer8's), 64 bytes of
/// 22050 Hz 16-bit mono, with `caps`.
fn ds8_buffer(ctx: &mut Context, at: u32, caps: dsound::DSBCAPS_FLAGS) {
    dsound::insert_test_buffer_with(at, caps, false);
    ctx.memory.write::<u32>(at, BUF8_VTABLE);
}

fn iid(ctx: &mut Context, name: &str) -> u32 {
    let g = crate::iids::KNOWN
        .iter()
        .find(|k| k.0 == name)
        .map(|k| k.1)
        .unwrap_or_else(|| panic!("{name} not in iids::KNOWN"));
    ctx.memory.write::<[u8; 16]>(RIID, g);
    RIID
}

/// Wine's tests/ds3d8.c test_buffer8 (lines 186-245) on a secondary buffer, and the rows of
/// tests/dsound.c 960-966 for the cursors and ds3d8.c 715-725 for the controls; Initialize, Restore and a
/// secondary buffer's SetFormat as Wine's buffer.c answers them (no test row: buffer.c:850-857
/// DSERR_ALREADYINITIALIZED, IDirectSoundBufferImpl_Restore DS_OK, buffer.c:174-178
/// DSERR_INVALIDCALL), all through the IDirectSoundBuffer8 exports.
#[test]
fn buffer8_methods_as_wine() {
    in_own_process(concat!(module_path!(), "::buffer8_methods_as_wine"), || {
        use IDirectSoundBuffer8 as B;
        use dsound::DSBCAPS_FLAGS as F;
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (plain, ctrl) = (0x3100, 0x3200);
        ds8_buffer(ctx, plain, F::empty());
        ds8_buffer(ctx, ctrl, F::CTRLVOLUME | F::CTRLPAN | F::CTRLFREQUENCY);

        // GetCaps: NULL and dwSize 0 are DSERR_INVALIDPARAM (ds3d8.c:186-193); then DS_OK.
        assert_eq!(B::GetCaps(ctx, plain, 0), DSERR_INVALIDPARAM);
        ctx.memory.write::<[u32; 5]>(STRUCT, [0; 5]);
        assert_eq!(B::GetCaps(ctx, plain, STRUCT), DSERR_INVALIDPARAM);
        ctx.memory.write::<[u32; 5]>(STRUCT, [20, 0, 0, 0, 0]);
        assert_eq!(B::GetCaps(ctx, plain, STRUCT), DS_OK);
        let caps = ctx.memory.read::<[u32; 5]>(STRUCT);
        assert_eq!(caps[2], 64, "dwBufferBytes");
        assert_ne!(caps[1] & DSBCAPS_LOCSOFTWARE, 0, "dwFlags");

        // GetFormat: the size needed (a WAVEFORMATEX's, ds3d8.c:200-206), then the format.
        ctx.memory.write::<u32>(OUT, 0);
        assert_eq!(B::GetFormat(ctx, plain, 0, 0, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 18);
        assert_eq!(B::GetFormat(ctx, plain, STRUCT, 18, 0), DS_OK);
        assert_eq!(ctx.memory.read::<u16>(STRUCT), 1, "wFormatTag PCM");
        let rate = ctx.memory.read::<u32>(STRUCT + 4);
        assert_eq!(rate, 22050);

        // GetFrequency: NULL DSERR_INVALIDPARAM; a secondary buffer's is its format's rate
        // (ds3d8.c:224-235).
        assert_eq!(B::GetFrequency(ctx, plain, 0), DSERR_INVALIDPARAM);
        ctx.memory.write::<u32>(OUT, 0);
        assert_eq!(B::GetFrequency(ctx, plain, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), rate);

        // SetFormat is the primary buffer's only (buffer.c:174-178).
        assert_eq!(B::SetFormat(ctx, plain, STRUCT), DSERR_INVALIDCALL);
        // Initialize: a created buffer is initialized (buffer.c:850-857); Restore: DS_OK.
        assert_eq!(
            B::Initialize(ctx, plain, 0x2000, 0x2100),
            DSERR_ALREADYINITIALIZED
        );
        assert_eq!(B::Restore(ctx, plain), DS_OK);

        // The cursors: a new buffer's play cursor is 0; SetCurrentPosition moves it, and a
        // position at or past the end is DSERR_INVALIDPARAM (dsound.c:960-966).
        ctx.memory.write::<[u32; 2]>(OUT, [0xdead, 0xdead]);
        assert_eq!(B::GetCurrentPosition(ctx, plain, OUT, OUT2), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(B::SetCurrentPosition(ctx, plain, 64), DSERR_INVALIDPARAM);
        assert_eq!(B::SetCurrentPosition(ctx, plain, 32), DS_OK);
        assert_eq!(B::GetCurrentPosition(ctx, plain, OUT, 0), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 32);

        // Volume, pan, frequency need their DSBCAPS_CTRL* flag (ds3d8.c:715-725).
        assert_eq!(B::GetVolume(ctx, plain, OUT), DSERR_CONTROLUNAVAIL);
        assert_eq!(B::SetVolume(ctx, plain, 0), DSERR_CONTROLUNAVAIL);
        assert_eq!(B::GetPan(ctx, plain, OUT), DSERR_CONTROLUNAVAIL);
        assert_eq!(B::SetPan(ctx, plain, 0), DSERR_CONTROLUNAVAIL);
        assert_eq!(B::SetFrequency(ctx, plain, 11025), DSERR_CONTROLUNAVAIL);
        assert_eq!(B::SetVolume(ctx, ctrl, (-300i32) as u32), DS_OK);
        assert_eq!(B::GetVolume(ctx, ctrl, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), -300);
        assert_eq!(B::SetVolume(ctx, ctrl, 1), DSERR_INVALIDPARAM);
        assert_eq!(B::SetPan(ctx, ctrl, (-500i32) as u32), DS_OK);
        assert_eq!(B::GetPan(ctx, ctrl, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), -500);
        assert_eq!(B::SetPan(ctx, ctrl, 10001), DSERR_INVALIDPARAM);
        // SetFrequency: 100..=200000 Hz, 0 (DSBFREQUENCY_ORIGINAL) the created rate
        // (buffer.c IDirectSoundBufferImpl_SetFrequency).
        assert_eq!(B::SetFrequency(ctx, ctrl, 11025), DS_OK);
        assert_eq!(B::GetFrequency(ctx, ctrl, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 11025);
        assert_eq!(B::SetFrequency(ctx, ctrl, 99), DSERR_INVALIDPARAM);
        assert_eq!(B::SetFrequency(ctx, ctrl, 0), DS_OK);
        assert_eq!(B::GetFrequency(ctx, ctrl, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 22050);
    });
}

/// IKsPropertySet on a DirectSound 8 buffer, as Wine's buffer.c:1236-1302: its QueryInterface is
/// the buffer's IDirectSoundBuffer8 QueryInterface (so IDirectSoundBuffer8 is the buffer), its
/// AddRef counts its own references (refiks: 1 once handed out, propset.c:666-669 releases it to
/// 0), and Set supports no property (E_PROP_ID_UNSUPPORTED), which is how FMOD learns there is
/// no EAX.
#[test]
fn ks_property_set_as_wine() {
    in_own_process(concat!(module_path!(), "::ks_property_set_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let buf = 0x3100;
        ds8_buffer(ctx, buf, dsound::DSBCAPS_FLAGS::empty());
        let riid = iid(ctx, "IID_IKsPropertySet");
        assert_eq!(
            IDirectSoundBuffer8::QueryInterface(ctx, buf, riid, OUT),
            DS_OK
        );
        let ks = ctx.memory.read::<u32>(OUT);
        assert!(ks != 0 && ks != buf);
        assert_eq!(Ks::AddRef(ctx, ks), 2);
        assert_eq!(Ks::Release(ctx, ks), 1);

        // Its QueryInterface: itself again, and the buffer for both buffer interfaces.
        assert_eq!(Ks::QueryInterface(ctx, ks, riid, OUT), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), ks);
        assert_eq!(Ks::Release(ctx, ks), 1);
        for name in [
            "IID_IDirectSoundBuffer8",
            "IID_IDirectSoundBuffer",
            "IID_IUnknown",
        ] {
            let riid = iid(ctx, name);
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(Ks::QueryInterface(ctx, ks, riid, OUT), DS_OK, "{name}");
            assert_eq!(ctx.memory.read::<u32>(OUT), buf, "{name}");
        }
        // A NULL out pointer: E_INVALIDARG (buffer.c:894-897).
        assert_eq!(Ks::QueryInterface(ctx, ks, riid, 0), 0x8007_0057);

        // Each buffer QueryInterface took a buffer reference: 1 + 3.
        for refs in [3, 2, 1] {
            assert_eq!(IDirectSoundBuffer8::Release(ctx, buf), refs);
        }

        // Set: no property set is supported (DSPROPSETID_EAX20_ListenerProperties,
        // {0306a6a8-b224-11d2-99e5-0000e8d8c722}: tests/propset.c:41-42).
        let eax20 = 0x3060;
        ctx.memory.write::<[u8; 16]>(
            eax20,
            [
                0xa8, 0xa6, 0x06, 0x03, 0x24, 0xb2, 0xd2, 0x11, 0x99, 0xe5, 0x00, 0x00, 0xe8, 0xd8,
                0xc7, 0x22,
            ],
        );
        ctx.memory.write::<u32>(OUT, 0);
        assert_eq!(
            Ks::Set(ctx, ks, eax20, 1, 0, 0, OUT, 4),
            E_PROP_ID_UNSUPPORTED
        );
        assert_eq!(Ks::Release(ctx, ks), 0);
    });
}

/// The buffer lives on while its IKsPropertySet is referenced (Wine: buffer.c
/// IKsPropertySetImpl_AddRef counts refiks in numIfaces, IKsPropertySetImpl_Release destroys the
/// buffer when the last interface goes; the tests/ds3d.c and propset.c pattern of releasing the
/// buffer before its property set): released to 0, the property set's
/// QueryInterface(IID_IDirectSoundBuffer8) still gives the working buffer, and the buffer is freed
/// once both are released, whichever goes last.
#[test]
fn ks_property_set_keeps_buffer() {
    in_own_process(
        concat!(module_path!(), "::ks_property_set_keeps_buffer"),
        || {
            use IDirectSoundBuffer8 as B;
            use dsound::DSBCAPS_FLAGS as F;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let live = |b: u32| dsound::has_caps(b, F::empty());

            // The property set released last.
            let buf = 0x3100;
            ds8_buffer(ctx, buf, F::empty());
            let riid = iid(ctx, "IID_IKsPropertySet");
            assert_eq!(B::QueryInterface(ctx, buf, riid, OUT), DS_OK);
            let ks = ctx.memory.read::<u32>(OUT);
            assert_eq!(B::Release(ctx, buf), 0);
            let riid = iid(ctx, "IID_IDirectSoundBuffer8");
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(Ks::QueryInterface(ctx, ks, riid, OUT), DS_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), buf);
            assert!(live(buf), "the property set keeps the buffer");
            assert_eq!(B::SetCurrentPosition(ctx, buf, 32), DS_OK);
            assert_eq!(B::GetCurrentPosition(ctx, buf, OUT, 0), DS_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), 32);
            assert_eq!(Ks::Release(ctx, ks), 0);
            assert!(live(buf), "the QueryInterface reference keeps it");
            assert_eq!(B::Release(ctx, buf), 0);
            assert!(!live(buf), "freed with its last interface");
            assert_eq!(Ks::AddRef(ctx, ks), 0, "the property set went with it");
            // Not a property set (any more): refused, never the dead buffer.
            for this in [ks, 0xbad0] {
                ctx.memory.write::<u32>(OUT, 0xdead);
                assert_eq!(Ks::QueryInterface(ctx, this, riid, OUT), E_NOINTERFACE);
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            }

            // The buffer released first: the property set's Release frees it.
            let buf = 0x3200;
            ds8_buffer(ctx, buf, F::empty());
            let riid = iid(ctx, "IID_IKsPropertySet");
            assert_eq!(B::QueryInterface(ctx, buf, riid, OUT), DS_OK);
            let ks = ctx.memory.read::<u32>(OUT);
            assert_eq!(B::Release(ctx, buf), 0);
            assert!(live(buf));
            assert_eq!(Ks::Release(ctx, ks), 0);
            assert!(!live(buf), "freed with its property set");
        },
    );
}

/// The 3D buffer's QueryInterface is its buffer's (Wine: sound3d.c
/// IDirectSound3DBufferImpl_QueryInterface; tests/ds3d.c:537-541 gets the buffer back), and the
/// listener counts its own references (sound3d.c:807-832; ds3d.c:1227-1228 releases it to 0).
#[test]
fn ds3d_buffer_query_and_listener_refs() {
    in_own_process(
        concat!(module_path!(), "::ds3d_buffer_query_and_listener_refs"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (buf, primary) = (0x3100, 0x3200);
            ds8_buffer(ctx, buf, dsound::DSBCAPS_FLAGS::CTRL3D);
            let b3d = IDirectSound3DBuffer::of_buffer(ctx, buf);
            for name in ["IID_IDirectSoundBuffer", "IID_IDirectSoundBuffer8"] {
                let riid = iid(ctx, name);
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(
                    IDirectSound3DBuffer::QueryInterface(ctx, b3d, riid, OUT),
                    DS_OK,
                    "{name}"
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), buf, "{name}");
            }
            let riid = iid(ctx, "IID_IDirectSound3DBuffer");
            assert_eq!(
                IDirectSound3DBuffer::QueryInterface(ctx, b3d, riid, OUT),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), b3d);
            // A secondary buffer has no listener (buffer.c:930-933).
            let riid = iid(ctx, "IID_IDirectSound3DListener");
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                IDirectSound3DBuffer::QueryInterface(ctx, b3d, riid, OUT),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            dsound::insert_test_buffer(primary);
            dsound::set_test_primary(primary);
            let listener = IDirectSound3DListener::new(ctx, primary);
            assert_eq!(IDirectSound3DListener::AddRef(ctx, listener), 2);
            assert_eq!(IDirectSound3DListener::AddRef(ctx, listener), 3);
            assert_eq!(IDirectSound3DListener::Release(ctx, listener), 2);
            assert_eq!(IDirectSound3DListener::Release(ctx, listener), 1);
            assert_eq!(IDirectSound3DListener::Release(ctx, listener), 0);
        },
    );
}

/// Refusals that are Wine's own answers aren't logged as fakes (buffer.c:920-933: the 3D buffer
/// of a buffer without DSBCAPS_CTRL3D, the listener of a secondary buffer: E_NOINTERFACE). Wine's
/// tests/ds3d.c asks both of every buffer it makes; our log showed them as 8 "qi" fakes.
#[test]
fn wine_refusals_are_not_fakes() {
    in_own_process(
        concat!(module_path!(), "::wine_refusals_are_not_fakes"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let buf = 0x3100;
            ds8_buffer(ctx, buf, dsound::DSBCAPS_FLAGS::empty());
            for name in ["IID_IDirectSound3DBuffer", "IID_IDirectSound3DListener"] {
                let riid = iid(ctx, name);
                ctx.memory.write::<u32>(OUT, 0xdead);
                assert_eq!(
                    IDirectSoundBuffer8::QueryInterface(ctx, buf, riid, OUT),
                    E_NOINTERFACE,
                    "{name}"
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0, "{name}");
            }
            let logged: Vec<_> = crate::faked::snapshot()
                .into_iter()
                .filter(|s| s.2.contains("QueryInterface"))
                .collect();
            assert!(logged.is_empty(), "logged as fakes: {logged:?}");
        },
    );
}
