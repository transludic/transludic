//! IDirectSoundBuffer8::SetFX and GetObjectInPath with a DMO the program registered (issue 1252).
//!
//! Adapted from Wine's dlls/dsound/tests/dsound8.c test_effects and its testdmo (LGPL,
//! attribution only: these are test expectations). Where test_effects marks Windows todo_wine,
//! the expected values are Windows': result codes untouched on DSERR_INVALIDCALL, DSFXR_UNKNOWN
//! for a rejected media type, and no effects left after a failed SetFX.

use super::edge_tests::buffer;
use super::*;
use crate::dsound8::IDirectSoundBuffer8::{GetObjectInPath, SetFX};
use crate::ole32::{CoInitializeEx, CoRegisterClassObject};
use crate::test_util::{
    CALLBACK_1, CALLBACK_2, CALLBACK_3, CALLBACK_4, ON_CALLBACK, context, in_own_process,
};
use std::cell::RefCell;
use std::rc::Rc;

const THIS: u32 = 0x7100_0001;
const FACTORY: u32 = 0x5000;
const FACTORY_VT: u32 = 0x5010;
const DMO: u32 = 0x5100;
const DMO_VT: u32 = 0x5110;
/// The test DMO's class, and one nobody registered.
const TEST_CLSID: u32 = 0x5200;
const NULL_CLSID: u32 = 0x5210;
const ALL_OBJECTS: u32 = 0x5220;
const IID_MEDIAOBJECT: u32 = 0x5230;
const IID_OTHER: u32 = 0x5240;
const COOKIE: u32 = 0x5250;
const ECHO_CLSID: u32 = 0x5260;
/// Two DSEFFECTDESCs (32 bytes each), the result codes, GetObjectInPath's out-pointer.
const DESCS: u32 = 0x5300;
const CODES: u32 = 0x5340;
const PPV: u32 = 0x5350;

const OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_NOINTERFACE: u32 = 0x8000_4002;
const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const DMO_E_TYPE_NOT_ACCEPTED: u32 = 0x8004_0205;
const DSERR_INVALIDCALL: u32 = 0x8878_0032;
const DSERR_CONTROLUNAVAIL: u32 = 0x8878_001e;
const DSERR_OBJECTNOTFOUND: u32 = 0x8878_1161;
const DSFXR_PRESENT: u32 = 0;
const DSFXR_LOCSOFTWARE: u32 = 2;
const DSFXR_FAILED: u32 = 4;
const DSFXR_UNKNOWN: u32 = 5;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const GUID_ALL_OBJECTS: [u8; 16] = [
    0xe5, 0x4d, 0x11, 0xaa, 0x62, 0xc2, 0x69, 0x41, 0xa1, 0xc8, 0x23, 0xd6, 0x98, 0xcc, 0x73, 0xb5,
];
const IID_IMEDIAOBJECT: [u8; 16] = [
    0x58, 0x0f, 0xad, 0xd8, 0x94, 0x54, 0x02, 0x41, 0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4,
];
const MEDIATYPE_AUDIO: [u8; 16] = [
    0x61, 0x75, 0x64, 0x73, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
];
const MEDIASUBTYPE_PCM: [u8; 16] = [
    1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
];
const FORMAT_WAVEFORMATEX: [u8; 16] = [
    0x81, 0x9f, 0x58, 0x05, 0x56, 0xc3, 0xce, 0x11, 0xbf, 0x01, 0x00, 0xaa, 0x00, 0x55, 0x59, 0x5a,
];

/// What the test DMO saw: its reference count (CreateInstance and QueryInterface add one, each
/// Release takes one), the media types SetInputType and SetOutputType got (the DMO_MEDIA_TYPE's
/// 72 bytes, then pbFormat's cbFormat bytes), Discontinuity calls, and whether it rejects 16-bit
/// input as testdmo does.
#[derive(Default)]
struct Dmo {
    refs: i32,
    input: Option<Vec<u8>>,
    output: Option<Vec<u8>>,
    discontinuities: u32,
    /// Set: CreateInstance fails with this HRESULT (or, with S_OK, hands back NULL).
    create: Option<u32>,
}

fn media_type(ctx: &Context, at: u32) -> Vec<u8> {
    let mut v = ctx.memory[at..][..72].to_vec();
    let cb = ctx.memory.read::<u32>(at + 64);
    let pb = ctx.memory.read::<u32>(at + 68);
    v.extend_from_slice(&ctx.memory[pb..][..cb as usize]);
    v
}

/// A buffer of `bits`-bit mono with `caps`, the test DMO's class registered (as dsound8.c's
/// main does before test_effects), then `f`.
fn with_dmo(
    name: &str,
    bits: u32,
    caps: DSBCAPS_FLAGS,
    f: impl FnOnce(&mut Context, &Rc<RefCell<Dmo>>),
) {
    in_own_process(name, || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        init();
        let mut b = buffer(64, 1, bits);
        b.caps_flags = caps;
        // No samples: Release would free them from dsound's heap.
        b.addr = 0;
        lock().buffers.insert(THIS, b);
        ctx.memory.write(
            FACTORY_VT,
            [CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_4, 0],
        );
        ctx.memory.write(FACTORY, FACTORY_VT);
        let mut vt = [0u32; 24];
        vt[0] = CALLBACK_3;
        vt[1] = CALLBACK_1;
        vt[2] = CALLBACK_1;
        vt[8] = CALLBACK_4;
        vt[9] = CALLBACK_4;
        vt[17] = CALLBACK_2;
        ctx.memory.write(DMO_VT, vt);
        ctx.memory.write(DMO, DMO_VT);
        ctx.memory.write(
            TEST_CLSID,
            [0x34u8, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        ctx.memory.write(NULL_CLSID, [0u8; 16]);
        // GUID_DSFX_STANDARD_ECHO {EF3E932C-D40B-4F51-8CCF-3F98F1B29D5D} (dsound.h).
        ctx.memory.write(
            ECHO_CLSID,
            [
                0x2c, 0x93, 0x3e, 0xef, 0x0b, 0xd4, 0x51, 0x4f, 0x8c, 0xcf, 0x3f, 0x98, 0xf1, 0xb2,
                0x9d, 0x5du8,
            ],
        );
        ctx.memory.write(ALL_OBJECTS, GUID_ALL_OBJECTS);
        ctx.memory.write(IID_MEDIAOBJECT, IID_IMEDIAOBJECT);
        ctx.memory.write(IID_OTHER, [0x66u8; 16]);
        let dmo: Rc<RefCell<Dmo>> = Default::default();
        let d = dmo.clone();
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, args| {
                let mut d = d.borrow_mut();
                let this = args[0];
                ctx.cpu.regs.eax = match (this, addr) {
                    // The factory: QueryInterface hands back itself, AddRef/Release don't count,
                    // CreateInstance makes the DMO (testdmo_cf).
                    (FACTORY, CALLBACK_3) => {
                        ctx.memory.write::<u32>(args[2], FACTORY);
                        OK
                    }
                    (FACTORY, CALLBACK_4) if d.create.is_some() => {
                        ctx.memory.write::<u32>(args[3], 0);
                        d.create.unwrap_or(OK)
                    }
                    (FACTORY, CALLBACK_4) => {
                        assert_eq!(args[1], 0, "outer");
                        assert_eq!(ctx.memory.read::<[u8; 16]>(args[2]), IID_IMEDIAOBJECT);
                        d.refs += 1;
                        ctx.memory.write::<u32>(args[3], DMO);
                        OK
                    }
                    (FACTORY, _) => 1,
                    // The DMO: IMediaObject only.
                    (DMO, CALLBACK_3) => {
                        if ctx.memory.read::<[u8; 16]>(args[1]) == IID_IMEDIAOBJECT {
                            d.refs += 1;
                            ctx.memory.write::<u32>(args[2], DMO);
                            OK
                        } else {
                            ctx.memory.write::<u32>(args[2], 0);
                            E_NOINTERFACE
                        }
                    }
                    (DMO, CALLBACK_1) => {
                        d.refs -= 1;
                        d.refs as u32
                    }
                    (DMO, CALLBACK_4) => {
                        assert_eq!((args[1], args[3]), (0, 0), "index, flags");
                        let t = media_type(ctx, args[2]);
                        if d.input.is_none() || d.output.is_some() {
                            // testdmo's SetInputType: 8-bit only.
                            let bits = u16::from_le_bytes([t[72 + 14], t[72 + 15]]);
                            if bits != 8 {
                                DMO_E_TYPE_NOT_ACCEPTED
                            } else {
                                d.input = Some(t);
                                d.output = None;
                                OK
                            }
                        } else {
                            d.output = Some(t);
                            OK
                        }
                    }
                    (DMO, CALLBACK_2) => {
                        assert_eq!(args[1], 0, "stream index");
                        d.discontinuities += 1;
                        OK
                    }
                    other => panic!("unexpected call {other:x?}"),
                };
            }))
        });
        assert_eq!(CoInitializeEx(&mut ctx, 0, 2), OK);
        assert_eq!(
            CoRegisterClassObject(&mut ctx, TEST_CLSID, FACTORY, 1, 1, COOKIE),
            OK
        );
        f(&mut ctx, &dmo);
    });
}

fn effects(ctx: &mut Context, classes: &[u32]) {
    for (i, &c) in classes.iter().enumerate() {
        let at = DESCS + 32 * i as u32;
        ctx.memory.write::<u32>(at, 32);
        ctx.memory.write::<u32>(at + 4, 0);
        let g: [u8; 16] = ctx.memory.read(c);
        ctx.memory.write(at + 8, g);
    }
}

fn set_fx(ctx: &mut Context, classes: &[u32]) -> (u32, [u32; 2]) {
    effects(ctx, classes);
    ctx.memory.write(CODES, [0xdead_beefu32; 2]);
    let hr = SetFX(ctx, THIS, classes.len() as u32, DESCS, CODES);
    (hr, ctx.memory.read(CODES))
}

fn object(ctx: &mut Context, class: u32, index: u32, iid: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(PPV, 0xdead_beef);
    let hr = GetObjectInPath(ctx, THIS, class, index, iid, PPV);
    (hr, ctx.memory.read(PPV))
}

const FX: DSBCAPS_FLAGS = DSBCAPS_FLAGS::CTRLFX;

/// dsound8.c:1790-1793 and testdmo's SetInputType/SetOutputType: the registered DMO is made,
/// told the buffer's format both ways, and SetFX answers DS_OK, DSFXR_LOCSOFTWARE.
#[test]
fn registered_dmo_gets_the_buffer_format() {
    with_dmo(
        concat!(module_path!(), "::registered_dmo_gets_the_buffer_format"),
        8,
        FX,
        |ctx, dmo| {
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID]),
                (OK, [DSFXR_LOCSOFTWARE, 0xdead_beef])
            );
            let d = dmo.borrow();
            let format = buffer_format(THIS).unwrap();
            let input = d.input.as_ref().expect("SetInputType");
            assert_eq!(input[0..16], MEDIATYPE_AUDIO);
            assert_eq!(input[16..32], MEDIASUBTYPE_PCM);
            assert_eq!(input[32..36], 1u32.to_le_bytes(), "bFixedSizeSamples");
            assert_eq!(input[36..40], 0u32.to_le_bytes(), "bTemporalCompression");
            assert_eq!(
                input[40..44],
                1u32.to_le_bytes(),
                "lSampleSize = nBlockAlign"
            );
            assert_eq!(input[44..60], FORMAT_WAVEFORMATEX);
            assert_eq!(input[60..64], 0u32.to_le_bytes(), "pUnk");
            assert_eq!(input[64..68], 18u32.to_le_bytes(), "cbFormat");
            assert_eq!(input[72..], format[..]);
            assert_eq!(d.output.as_ref().expect("SetOutputType")[72..], format[..]);
            assert_eq!(d.refs, 1, "the buffer holds the DMO");
        },
    );
}

/// dsound8.c:1669-1697: GetObjectInPath finds the effect by class or GUID_All_Objects and index,
/// as the interface asked for.
#[test]
fn get_object_in_path() {
    with_dmo(
        concat!(module_path!(), "::get_object_in_path"),
        8,
        FX,
        |ctx, dmo| {
            assert_eq!(
                object(ctx, ALL_OBJECTS, 0, IID_MEDIAOBJECT),
                (DSERR_OBJECTNOTFOUND, 0xdead_beef)
            );
            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, OK);
            assert_eq!(
                GetObjectInPath(ctx, THIS, ALL_OBJECTS, 0, IID_MEDIAOBJECT, 0),
                E_INVALIDARG
            );
            assert_eq!(object(ctx, ALL_OBJECTS, 0, IID_OTHER), (E_NOINTERFACE, 0));
            assert_eq!(
                object(ctx, NULL_CLSID, 0, IID_MEDIAOBJECT),
                (DSERR_OBJECTNOTFOUND, 0xdead_beef)
            );
            assert_eq!(object(ctx, ALL_OBJECTS, 0, IID_MEDIAOBJECT), (OK, DMO));
            assert_eq!(object(ctx, TEST_CLSID, 0, IID_MEDIAOBJECT), (OK, DMO));
            assert_eq!(
                object(ctx, ALL_OBJECTS, 1, IID_MEDIAOBJECT),
                (DSERR_OBJECTNOTFOUND, 0xdead_beef)
            );
            assert_eq!(dmo.borrow().refs, 3, "each object found is a reference");
        },
    );
}

/// dsound8.c:1657-1661, 1699-1708: an unregistered class is REGDB_E_CLASSNOTREG, DSFXR_UNKNOWN;
/// with a good one before it, that one is DSFXR_PRESENT and released, and the buffer is left
/// with no effects (Windows; Wine keeps the old ones).
#[test]
fn unregistered_class_fails_the_whole_call() {
    with_dmo(
        concat!(module_path!(), "::unregistered_class_fails_the_whole_call"),
        8,
        FX,
        |ctx, dmo| {
            assert_eq!(
                set_fx(ctx, &[NULL_CLSID]),
                (REGDB_E_CLASSNOTREG, [DSFXR_UNKNOWN, 0xdead_beef])
            );
            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, OK);
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID, NULL_CLSID]),
                (REGDB_E_CLASSNOTREG, [DSFXR_PRESENT, DSFXR_UNKNOWN])
            );
            assert_eq!(dmo.borrow().refs, 0, "every DMO made is released");
            assert_eq!(
                object(ctx, ALL_OBJECTS, 0, IID_MEDIAOBJECT).0,
                DSERR_OBJECTNOTFOUND
            );
        },
    );
}

/// dsound8.c:1831-1836: a DMO rejecting the format: its HRESULT, DSFXR_UNKNOWN (Windows; Wine
/// DSFXR_PRESENT), the DMO released.
#[test]
fn rejected_type_is_unknown() {
    with_dmo(
        concat!(module_path!(), "::rejected_type_is_unknown"),
        16,
        FX,
        |ctx, dmo| {
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID]),
                (DMO_E_TYPE_NOT_ACCEPTED, [DSFXR_UNKNOWN, 0xdead_beef])
            );
            assert_eq!(dmo.borrow().refs, 0);
            assert!(
                dmo.borrow().output.is_none(),
                "no SetOutputType after a rejected input"
            );
        },
    );
}

/// dsound8.c:1795-1822: each Play calls Discontinuity on the effects; SetFX(0) releases them.
#[test]
fn play_discontinuity_and_removal() {
    with_dmo(
        concat!(module_path!(), "::play_discontinuity_and_removal"),
        8,
        FX,
        |ctx, dmo| {
            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, OK);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(dmo.borrow().discontinuities, 1);
            assert_eq!(IDirectSoundBuffer::Stop(ctx, THIS), DS_OK);
            assert_eq!(dmo.borrow().discontinuities, 1);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(dmo.borrow().discontinuities, 2);
            assert_eq!(IDirectSoundBuffer::Stop(ctx, THIS), DS_OK);
            assert_eq!(SetFX(ctx, THIS, 0, 0, 0), OK);
            assert_eq!(dmo.borrow().refs, 0);
            assert_eq!(
                object(ctx, ALL_OBJECTS, 0, IID_MEDIAOBJECT).0,
                DSERR_OBJECTNOTFOUND
            );
        },
    );
}

/// H140: `fx_discontinuity` must drop `kernel32::STATE` before invoking guest DMO methods or
/// freeing scratch on a buffer that has PCM data.
#[test]
fn h140_setfx_and_play_with_buffer_data_releases_kernel32_lock() {
    with_dmo(
        concat!(
            module_path!(),
            "::h140_setfx_and_play_with_buffer_data_releases_kernel32_lock"
        ),
        8,
        FX,
        |ctx, dmo| {
            // Give the buffer live PCM bytes so `fx_discontinuity` allocates scratch and queries
            // each effect's `IMediaObjectInPlace` interface.
            let pcm_addr = 0x5800;
            ctx.memory[pcm_addr..][..64].fill(0x80);
            lock().buffers.get_mut(&THIS).unwrap().addr = pcm_addr;

            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, OK);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(dmo.borrow().discontinuities, 1);
            assert_eq!(IDirectSoundBuffer::Stop(ctx, THIS), DS_OK);
            assert_eq!(SetFX(ctx, THIS, 0, 0, 0), OK);
            assert_eq!(dmo.borrow().refs, 0);
        },
    );
}

/// dsound8.c:1638-1653: a locked or playing buffer is DSERR_INVALIDCALL with the result codes
/// left as they were (Windows; Wine writes DSFXR_UNKNOWN).
#[test]
fn locked_or_playing_leaves_codes() {
    with_dmo(
        concat!(module_path!(), "::locked_or_playing_leaves_codes"),
        8,
        FX,
        |ctx, dmo| {
            lock().buffers.get_mut(&THIS).unwrap().locks.push((0, 64));
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID]),
                (DSERR_INVALIDCALL, [0xdead_beef; 2])
            );
            lock().buffers.get_mut(&THIS).unwrap().locks.clear();
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID]),
                (DSERR_INVALIDCALL, [0xdead_beef; 2])
            );
            assert_eq!(dmo.borrow().refs, 0, "nothing made");
        },
    );
}

/// dsound8.c:1607-1630: without DSBCAPS_CTRLFX, DSERR_CONTROLUNAVAIL; malformed arguments
/// E_INVALIDARG (DSERR_INVALIDPARAM).
#[test]
fn caps_and_arguments() {
    with_dmo(
        concat!(module_path!(), "::caps_and_arguments"),
        8,
        DSBCAPS_FLAGS::empty(),
        |ctx, _| {
            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, DSERR_CONTROLUNAVAIL);
            lock().buffers.get_mut(&THIS).unwrap().caps_flags = FX;
            assert_eq!(SetFX(ctx, THIS, 1, 0, 0), E_INVALIDARG);
            assert_eq!(SetFX(ctx, THIS, 0, DESCS, 0), E_INVALIDARG);
            assert_eq!(SetFX(ctx, THIS, 0, 0, CODES), E_INVALIDARG);
        },
    );
}

/// The buffer's last Release releases its effects (Wine: secondarybuffer_destroy).
#[test]
fn release_releases_effects() {
    with_dmo(
        concat!(module_path!(), "::release_releases_effects"),
        8,
        FX,
        |ctx, dmo| {
            assert_eq!(set_fx(ctx, &[TEST_CLSID]).0, OK);
            assert_eq!(dmo.borrow().refs, 1);
            assert_eq!(IDirectSoundBuffer::Release(ctx, THIS), 0);
            assert_eq!(dmo.borrow().refs, 0);
        },
    );
}

/// GUID_DSFX_STANDARD_PARAMEQ (dsound8.c:1664-1700): SetFX makes dsdmo's object (DS_OK,
/// DSFXR_LOCSOFTWARE); GetObjectInPath hands it out as IMediaObject, by GUID_All_Objects or its
/// class, not as GUID_NULL (E_NOINTERFACE, NULL); index 1 isn't there. Removing the effects
/// releases it.
#[test]
fn standard_param_eq_is_made() {
    with_dmo(
        concat!(module_path!(), "::standard_param_eq_is_made"),
        8,
        FX,
        |ctx, _dmo| {
            // SAFETY: test setup, before any object is made ("dynamic dsdmo").
            unsafe {
                *std::ptr::addr_of_mut!(crate::dsdmo::IMediaObject::VTABLE) = 0x8000;
                *std::ptr::addr_of_mut!(crate::dsdmo::IMediaObjectInPlace::VTABLE) = 0x8100;
                *std::ptr::addr_of_mut!(crate::dsdmo::IDirectSoundFX::VTABLE) = 0x8200;
                *std::ptr::addr_of_mut!(crate::dsdmo::IDirectSoundFXI3DL2Reverb::VTABLE) = 0x8300;
            }
            ctx.memory.write(ECHO_CLSID, crate::dsdmo::CLASSES[6].clsid);
            assert_eq!(
                set_fx(ctx, &[ECHO_CLSID]),
                (OK, [DSFXR_LOCSOFTWARE, 0xdead_beef])
            );
            assert_eq!(object(ctx, ALL_OBJECTS, 0, NULL_CLSID), (E_NOINTERFACE, 0));
            let (hr, dmo) = object(ctx, ALL_OBJECTS, 0, IID_MEDIAOBJECT);
            assert_eq!(hr, OK);
            assert!(crate::dsdmo::is_ours(dmo));
            assert_eq!(crate::dsdmo::IMediaObject::Release(ctx, dmo), 1);
            let (hr, dmo2) = object(ctx, ECHO_CLSID, 0, IID_MEDIAOBJECT);
            assert_eq!((hr, dmo2), (OK, dmo));
            assert_eq!(crate::dsdmo::IMediaObject::Release(ctx, dmo2), 1);
            assert_eq!(
                object(ctx, ALL_OBJECTS, 1, IID_MEDIAOBJECT),
                (DSERR_OBJECTNOTFOUND, 0xdead_beef)
            );
            assert_eq!(SetFX(ctx, THIS, 0, 0, 0), OK);
            assert!(!crate::dsdmo::is_ours(dmo));
        },
    );
}

/// A layout without "dynamic dsdmo" can't make the standard effects: REGDB_E_CLASSNOTREG,
/// DSFXR_UNKNOWN, logged (com::can_make, issue 302).
#[test]
fn standard_effect_without_layout_is_logged() {
    with_dmo(
        concat!(module_path!(), "::standard_effect_without_layout_is_logged"),
        8,
        FX,
        |ctx, _dmo| {
            assert_eq!(
                set_fx(ctx, &[ECHO_CLSID]),
                (REGDB_E_CLASSNOTREG, [DSFXR_UNKNOWN, 0xdead_beef])
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.2.contains("dynamic dsdmo")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

/// A class that is registered but fails to make its object: DSFXR_FAILED (Wine: dlls/dsound/
/// buffer.c IDirectSoundBufferImpl_SetFX keeps DSFXR_UNKNOWN for REGDB_E_CLASSNOTREG only).
#[test]
fn failed_creation_is_failed() {
    with_dmo(
        concat!(module_path!(), "::failed_creation_is_failed"),
        8,
        FX,
        |ctx, dmo| {
            dmo.borrow_mut().create = Some(E_OUTOFMEMORY);
            assert_eq!(
                set_fx(ctx, &[TEST_CLSID]),
                (E_OUTOFMEMORY, [DSFXR_FAILED, 0xdead_beef])
            );
            // No object for a success: a failure too, and FAILED.
            dmo.borrow_mut().create = Some(OK);
            let (hr, codes) = set_fx(ctx, &[TEST_CLSID]);
            assert_ne!(hr & 0x8000_0000, 0, "{hr:#x}");
            assert_eq!(codes, [DSFXR_FAILED, 0xdead_beef]);
        },
    );
}
