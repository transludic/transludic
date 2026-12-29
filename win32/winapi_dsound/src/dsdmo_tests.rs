//! The standard DirectSound effects (dsdmo.rs).
//!
//! Expected values from Wine's dlls/dsdmo/tests/dsdmo.c (attribution only: test expectations;
//! Windows' where it marks Wine todo_wine) and Microsoft's DSFX* documentation.

use super::*;
use crate::test_util::{context, in_own_process};

const CLSID: u32 = 0x1000;
const IID: u32 = 0x1010;
const PPV: u32 = 0x1020;
const PPV2: u32 = 0x1024;
const PARAMS: u32 = 0x2000;
const MT: u32 = 0x3000;
const WFX: u32 = 0x3100;
const CUR: u32 = 0x3200;

/// A fresh process with a heap and the dsdmo vtables made (as a layout with "dynamic dsdmo"
/// has them), then `f`.
fn run(name: &str, f: impl FnOnce(&mut Context)) {
    in_own_process(name, || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        // SAFETY: test setup, before any object is made.
        unsafe {
            *std::ptr::addr_of_mut!(IMediaObject::VTABLE) = 0x8000;
            *std::ptr::addr_of_mut!(IMediaObjectInPlace::VTABLE) = 0x8100;
            *std::ptr::addr_of_mut!(IDirectSoundFX::VTABLE) = 0x8200;
            *std::ptr::addr_of_mut!(IDirectSoundFXI3DL2Reverb::VTABLE) = 0x8300;
        }
        f(&mut ctx);
    });
}

/// CoCreateInstance(class, iid) through dsdmo: (hr, object).
fn create(ctx: &mut Context, class: usize, iid: [u8; 16]) -> (u32, u32) {
    crate::register_hooks();
    ctx.memory.write(CLSID, CLASSES[class].clsid);
    ctx.memory.write(IID, iid);
    ctx.memory.write::<u32>(PPV, 0xdead_beef);
    let hr = crate::ole32::CoCreateInstance(ctx, CLSID, 0, 1, IID, PPV);
    (hr, ctx.memory.read(PPV))
}

fn qi(ctx: &mut Context, obj: u32, iid: [u8; 16]) -> (u32, u32) {
    ctx.memory.write(IID, iid);
    ctx.memory.write::<u32>(PPV2, 0xdead_beef);
    let hr = IMediaObject::QueryInterface(ctx, obj, IID, PPV2);
    (hr, ctx.memory.read(PPV2))
}

fn fx_iid(class: usize) -> [u8; 16] {
    CLASSES[class].iid
}

fn idx(name: &str) -> usize {
    CLASSES.iter().position(|c| c.name == name).unwrap()
}

/// The parameters an object of `name` starts with, as 4-byte words.
fn defaults(ctx: &mut Context, name: &str) -> Vec<u32> {
    let class = idx(name);
    let (hr, fx) = create(ctx, class, fx_iid(class));
    assert_eq!(hr, S_OK, "{name}");
    let n = CLASSES[class].fields.len();
    ctx.memory.write(PARAMS, [0xccu8; 64]);
    assert_eq!(IDirectSoundFX::GetAllParameters(ctx, fx, PARAMS), S_OK);
    let v = (0..n as u32)
        .map(|i| ctx.memory.read::<u32>(PARAMS + 4 * i))
        .collect();
    assert_eq!(IDirectSoundFX::Release(ctx, fx), 0);
    v
}

fn f(v: f32) -> u32 {
    v.to_bits()
}

/// dsdmo.c test_*_parameters (302-540): each class's defaults. Compressor's fRelease and
/// Flanger's fFrequency (not checked there) and Waves reverb's are Microsoft's documented defaults
/// (dsound.h DSFX_WAVESREVERB_*_DEFAULT).
#[test]
fn defaults_are_documented() {
    run(
        concat!(module_path!(), "::defaults_are_documented"),
        |ctx| {
            assert_eq!(defaults(ctx, "Gargle"), [20, 0]);
            assert_eq!(
                defaults(ctx, "Chorus"),
                [f(50.0), f(10.0), f(25.0), f(1.1), 1, f(16.0), 3]
            );
            assert_eq!(
                defaults(ctx, "Flanger"),
                [f(50.0), f(100.0), f(-50.0), f(0.25), 1, f(2.0), 2]
            );
            assert_eq!(
                defaults(ctx, "Echo"),
                [f(50.0), f(50.0), f(500.0), f(500.0), 0]
            );
            assert_eq!(
                defaults(ctx, "Distortion"),
                [f(-18.0), f(15.0), f(2400.0), f(2400.0), f(8000.0)]
            );
            assert_eq!(
                defaults(ctx, "Compressor"),
                [f(0.0), f(10.0), f(200.0), f(-20.0), f(3.0), f(4.0)]
            );
            assert_eq!(defaults(ctx, "ParamEq"), [f(8000.0), f(12.0), f(0.0)]);
            assert_eq!(
                defaults(ctx, "I3DL2Reverb"),
                [
                    -1000i32 as u32,
                    -100i32 as u32,
                    f(0.0),
                    f(1.49),
                    f(0.83),
                    -2602i32 as u32,
                    f(0.007),
                    200,
                    f(0.011),
                    f(100.0),
                    f(100.0),
                    f(5000.0)
                ]
            );
            assert_eq!(
                defaults(ctx, "WavesReverb"),
                [f(0.0), f(0.0), f(1000.0), f(0.001)]
            );
        },
    );
}

/// dsdmo.c test_eq_parameters: fCenter 79 and 16001 are out of range (E_INVALIDARG, Windows;
/// Wine todo_wine), 738 is kept. A NaN is out of range too.
#[test]
fn param_eq_ranges() {
    run(concat!(module_path!(), "::param_eq_ranges"), |ctx| {
        let class = idx("ParamEq");
        let (_, eq) = create(ctx, class, fx_iid(class));
        for bad in [79.0f32, 16001.0, f32::NAN] {
            ctx.memory.write(PARAMS, [f(bad), f(12.0), f(0.0)]);
            assert_eq!(
                IDirectSoundFX::SetAllParameters(ctx, eq, PARAMS),
                E_INVALIDARG,
                "{bad}"
            );
        }
        ctx.memory.write(PARAMS, [f(738.0), f(12.0), f(0.0)]);
        assert_eq!(IDirectSoundFX::SetAllParameters(ctx, eq, PARAMS), S_OK);
        ctx.memory.write(PARAMS, [0u32; 3]);
        assert_eq!(IDirectSoundFX::GetAllParameters(ctx, eq, PARAMS), S_OK);
        assert_eq!(
            ctx.memory.read::<[u32; 3]>(PARAMS),
            [f(738.0), f(12.0), f(0.0)]
        );
        assert_eq!(IDirectSoundFX::GetAllParameters(ctx, eq, 0), E_POINTER);
        assert_eq!(IDirectSoundFX::Release(ctx, eq), 0);
    });
}

/// dsdmo.c test_reverb_parameters: lRoom -10001 and 1 are out of range, -900 is kept; quality
/// 0-3 (default 2).
#[test]
fn i3dl2_ranges_and_quality() {
    run(
        concat!(module_path!(), "::i3dl2_ranges_and_quality"),
        |ctx| {
            let class = idx("I3DL2Reverb");
            let (_, rv) = create(ctx, class, fx_iid(class));
            assert_eq!(
                IDirectSoundFXI3DL2Reverb::GetAllParameters(ctx, rv, PARAMS),
                S_OK
            );
            for (room, want) in [(-10001i32, E_INVALIDARG), (1, E_INVALIDARG), (-900, S_OK)] {
                ctx.memory.write::<i32>(PARAMS, room);
                assert_eq!(
                    IDirectSoundFXI3DL2Reverb::SetAllParameters(ctx, rv, PARAMS),
                    want,
                    "{room}"
                );
            }
            ctx.memory.write::<u32>(PARAMS, 0);
            IDirectSoundFXI3DL2Reverb::GetAllParameters(ctx, rv, PARAMS);
            assert_eq!(ctx.memory.read::<i32>(PARAMS), -900);
            assert_eq!(IDirectSoundFXI3DL2Reverb::GetQuality(ctx, rv, PPV2), S_OK);
            assert_eq!(ctx.memory.read::<u32>(PPV2), 2);
            assert_eq!(
                IDirectSoundFXI3DL2Reverb::SetQuality(ctx, rv, 4),
                E_INVALIDARG
            );
            assert_eq!(IDirectSoundFXI3DL2Reverb::SetQuality(ctx, rv, 3), S_OK);
            IDirectSoundFXI3DL2Reverb::GetQuality(ctx, rv, PPV2);
            assert_eq!(ctx.memory.read::<u32>(PPV2), 3);
            assert_eq!(IDirectSoundFXI3DL2Reverb::Release(ctx, rv), 0);
        },
    );
}

/// dsdmo.c test_interfaces: IMediaObject, IMediaObjectInPlace and the class's FX interface are
/// one object (QueryInterface back gives the same pointer); the last Release frees it.
/// IMediaParams and IMediaParamInfo aren't provided: E_NOINTERFACE, logged.
#[test]
fn interfaces_are_one_object() {
    run(
        concat!(module_path!(), "::interfaces_are_one_object"),
        |ctx| {
            for class in 0..CLASSES.len() {
                let (hr, unk) = create(ctx, class, fx_iid(class));
                assert_eq!(hr, S_OK, "{}", CLASSES[class].name);
                for iid in [IID_IMEDIAOBJECT, IID_IMEDIAOBJECTINPLACE, fx_iid(class)] {
                    let (hr, other) = qi(ctx, unk, iid);
                    assert_eq!(hr, S_OK);
                    let (hr, back) = qi(ctx, other, fx_iid(class));
                    assert_eq!((hr, back), (S_OK, unk));
                    IMediaObject::Release(ctx, back);
                    IMediaObject::Release(ctx, other);
                }
                let (hr, none) = qi(ctx, unk, [0x33; 16]);
                assert_eq!((hr, none), (E_NOINTERFACE, 0));
                assert_eq!(IMediaObject::Release(ctx, unk), 0);
                assert!(!is_ours(unk));
            }
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "dsdmo" && s.2.contains("QueryInterface")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

/// An outer unknown: CLASS_E_NOAGGREGATION, *ppv NULL, logged (Windows aggregates: dsdmo.c
/// test_aggregation).
#[test]
fn aggregation_is_refused_and_logged() {
    run(
        concat!(module_path!(), "::aggregation_is_refused_and_logged"),
        |ctx| {
            crate::register_hooks();
            ctx.memory.write(CLSID, CLASSES[0].clsid);
            ctx.memory.write(IID, IID_IUNKNOWN);
            ctx.memory.write::<u32>(PPV, 0xdead_beef);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, CLSID, 0x7777, 1, IID, PPV),
                CLASS_E_NOAGGREGATION
            );
            assert_eq!(ctx.memory.read::<u32>(PPV), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "dsdmo" && s.2.contains("outer unknown"))
            );
        },
    );
}

/// A DMO_MEDIA_TYPE at MT: `major`, `sub`, FORMAT_WaveFormatEx, a WAVEFORMATEX at WFX.
fn media_type(
    ctx: &mut Context,
    major: [u8; 16],
    sub: [u8; 16],
    tag: u16,
    bits: u16,
    rate: u32,
    ch: u16,
) {
    ctx.memory.write(MT, [0u8; DMT_SIZE]);
    ctx.memory.write(MT, major);
    ctx.memory.write(MT + 16, sub);
    ctx.memory.write(MT + 44, FORMAT_WAVEFORMATEX);
    ctx.memory.write::<u32>(MT + 64, 18);
    ctx.memory.write::<u32>(MT + 68, WFX);
    let align = ch.wrapping_mul(bits) / 8;
    ctx.memory.write::<u16>(WFX, tag);
    ctx.memory.write::<u16>(WFX + 2, ch);
    ctx.memory.write::<u32>(WFX + 4, rate);
    ctx.memory
        .write::<u32>(WFX + 8, rate.wrapping_mul(u32::from(align)));
    ctx.memory.write::<u16>(WFX + 12, align);
    ctx.memory.write::<u16>(WFX + 14, bits);
    ctx.memory.write::<u16>(WFX + 16, 0);
}

/// dsdmo.c test_media_types: audio only, PCM or float subtype, WaveFormatEx; 8/16-bit PCM and
/// 32-bit float, mono or stereo; the output type must equal the input type; clearing with no
/// type is S_OK, also twice. Waves reverb takes no 8-bit PCM.
#[test]
fn media_types() {
    run(concat!(module_path!(), "::media_types"), |ctx| {
        let class = idx("ParamEq");
        let (_, dmo) = create(ctx, class, IID_IMEDIAOBJECT);
        let set_in = |ctx: &mut Context| IMediaObject::SetInputType(ctx, dmo, 0, MT, 0);
        let set_out = |ctx: &mut Context| IMediaObject::SetOutputType(ctx, dmo, 0, MT, 0);
        let video = guid(0x73646976, 0, 0x10, [0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
        media_type(ctx, video, MEDIASUBTYPE_PCM, 1, 16, 44100, 2);
        assert_eq!(set_in(ctx), DMO_E_TYPE_NOT_ACCEPTED);
        media_type(ctx, [0; 16], MEDIASUBTYPE_PCM, 1, 16, 44100, 2);
        assert_eq!(set_in(ctx), DMO_E_TYPE_NOT_ACCEPTED);
        media_type(ctx, MEDIATYPE_AUDIO, [0; 16], 1, 16, 44100, 2);
        assert_eq!(set_in(ctx), DMO_E_TYPE_NOT_ACCEPTED);
        media_type(
            ctx,
            MEDIATYPE_AUDIO,
            MEDIASUBTYPE_IEEE_FLOAT,
            1,
            16,
            44100,
            2,
        );
        assert_eq!(set_in(ctx), S_OK);
        media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, 1, 16, 44100, 2);
        ctx.memory.write(MT + 44, [0u8; 16]);
        assert_eq!(set_in(ctx), DMO_E_TYPE_NOT_ACCEPTED);
        assert_eq!(
            IMediaObject::SetInputType(ctx, dmo, 1, MT, 0),
            DMO_E_INVALIDSTREAMINDEX
        );

        for (tag, bits) in [(1u16, 8u16), (1, 16), (3, 32)] {
            for ch in 1..=2u16 {
                media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, tag, bits, 22050, ch);
                assert_eq!(set_in(ctx), S_OK, "{tag} {bits} {ch}");
                media_type(
                    ctx,
                    MEDIATYPE_AUDIO,
                    MEDIASUBTYPE_PCM,
                    tag,
                    bits,
                    22050,
                    3 - ch,
                );
                assert_eq!(set_out(ctx), DMO_E_TYPE_NOT_ACCEPTED);
                media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, tag, bits, 44100, ch);
                assert_eq!(set_out(ctx), DMO_E_TYPE_NOT_ACCEPTED);
                media_type(
                    ctx,
                    MEDIATYPE_AUDIO,
                    MEDIASUBTYPE_PCM,
                    tag,
                    24u16.wrapping_sub(bits),
                    22050,
                    ch,
                );
                assert_eq!(set_out(ctx), DMO_E_TYPE_NOT_ACCEPTED);
                media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, tag, bits, 22050, ch);
                assert_eq!(set_out(ctx), S_OK);
                for _ in 0..2 {
                    assert_eq!(IMediaObject::SetInputType(ctx, dmo, 0, 0, 2), S_OK);
                }
                assert_eq!(IMediaObject::SetOutputType(ctx, dmo, 0, 0, 2), S_OK);
            }
        }
        assert_eq!(IMediaObject::Release(ctx, dmo), 0);

        let waves = idx("WavesReverb");
        let (_, w) = create(ctx, waves, IID_IMEDIAOBJECT);
        media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, 1, 8, 22050, 1);
        assert_eq!(
            IMediaObject::SetInputType(ctx, w, 0, MT, 0),
            DMO_E_TYPE_NOT_ACCEPTED
        );
        assert_eq!(IMediaObject::Release(ctx, w), 0);
    });
}

/// IMediaObjectInPlace::Process needs both types (DMO_E_TYPE_NOT_SET); then the samples pass
/// through unchanged, logged as faked ("effect not applied"). GetInputCurrentType copies the
/// type back.
#[test]
fn process_passes_through_and_is_logged() {
    run(
        concat!(module_path!(), "::process_passes_through_and_is_logged"),
        |ctx| {
            let class = idx("Echo");
            let (_, dmo) = create(ctx, class, IID_IMEDIAOBJECT);
            let (_, inplace) = qi(ctx, dmo, IID_IMEDIAOBJECTINPLACE);
            ctx.memory.write(PARAMS, [1u8, 2, 3, 4]);
            assert_eq!(
                IMediaObjectInPlace::Process(ctx, inplace, 4, PARAMS, 0, 0, 0),
                DMO_E_TYPE_NOT_SET
            );
            assert_eq!(
                IMediaObject::GetInputCurrentType(ctx, dmo, 0, CUR),
                DMO_E_TYPE_NOT_SET
            );
            media_type(ctx, MEDIATYPE_AUDIO, MEDIASUBTYPE_PCM, 1, 16, 22050, 2);
            assert_eq!(IMediaObject::SetInputType(ctx, dmo, 0, MT, 0), S_OK);
            assert_eq!(IMediaObject::SetOutputType(ctx, dmo, 0, MT, 0), S_OK);
            assert_eq!(
                IMediaObjectInPlace::Process(ctx, inplace, 4, PARAMS, 0, 0, 0),
                S_OK
            );
            assert_eq!(ctx.memory.read::<[u8; 4]>(PARAMS), [1, 2, 3, 4]);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "dsdmo" && s.2.contains("effect not applied"))
            );
            assert_eq!(IMediaObject::GetInputCurrentType(ctx, dmo, 0, CUR), S_OK);
            assert_eq!(
                ctx.memory.read::<[u8; 32]>(CUR),
                ctx.memory.read::<[u8; 32]>(MT)
            );
            assert_eq!(ctx.memory.read::<u32>(CUR + 64), 18);
            let pb = ctx.memory.read::<u32>(CUR + 68);
            assert_ne!(pb, 0);
            assert_eq!(
                ctx.memory.read::<[u8; 16]>(pb),
                ctx.memory.read::<[u8; 16]>(WFX)
            );
            IMediaObjectInPlace::Release(ctx, inplace);
            assert_eq!(IMediaObject::Release(ctx, dmo), 0);
        },
    );
}

/// A layout without "dynamic dsdmo" (no vtables, no method addresses): REGDB_E_CLASSNOTREG,
/// logged, as for any class whose DLL isn't in the layout.
#[test]
fn no_layout_is_classnotreg() {
    in_own_process(
        concat!(module_path!(), "::no_layout_is_classnotreg"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let (hr, obj) = create(&mut ctx, 6, IID_IMEDIAOBJECT);
            assert_eq!((hr, obj), (crate::com::REGDB_E_CLASSNOTREG, 0));
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.2.contains("dynamic dsdmo"))
            );
        },
    );
}
