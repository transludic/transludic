//! dsdmo: DirectSound's standard effects (DSFX), the DMOs IDirectSoundBuffer8::SetFX makes for
//! GUID_DSFX_STANDARD_* and GUID_DSFX_WAVES_REVERB.
//!
//! Each is one object with three interfaces: IMediaObject (also its IUnknown),
//! IMediaObjectInPlace and the class's IDirectSoundFX* interface. The parameters are validated
//! against the documented ranges and stored; the audio isn't changed (Process passes it through,
//! logged with faked!).
//!
//! Written from Microsoft's documentation of the IDirectSoundFX* interfaces and the DSFX*
//! structures, and dsound.h's DSFX*_MIN/_MAX constants (ABI facts). Behaviour where the
//! documentation is silent follows Wine's dlls/dsdmo/tests/dsdmo.c (test expectations; Windows'
//! where it marks todo_wine), never Wine's implementation.
//!
//! The methods are dynamic exports of the pseudo-DLL "dsdmo" (lib.rs DYNAMIC_EXPORTS; a layout
//! opts in with "dynamic dsdmo"). Without them CoCreateInstance refuses the classes
//! (REGDB_E_CLASSNOTREG, logged).
// provenance: clean (Microsoft: IDirectSoundFX* and DSFX* documentation, dsound.h constants;
// Wine dlls/dsdmo/tests/dsdmo.c expectations only)

#![allow(non_snake_case)]

use runtime::Context;
use std::sync::Mutex;

use crate::com::com_methods;

pub const DLL: &str = "dsdmo";

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_POINTER: u32 = 0x8000_4003;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
const DMO_E_INVALIDSTREAMINDEX: u32 = 0x8004_0201;
const DMO_E_TYPE_NOT_SET: u32 = 0x8004_0203;
const DMO_E_TYPE_NOT_ACCEPTED: u32 = 0x8004_0205;
/// mediaobj.idl DMO_SET_TYPE_FLAGS.
const DMO_SET_TYPEF_TEST_ONLY: u32 = 1;
const DMO_SET_TYPEF_CLEAR: u32 = 2;
/// sizeof(DMO_MEDIA_TYPE) on x86 (mediaobj.h): majortype, subtype, bFixedSizeSamples,
/// bTemporalCompression, lSampleSize, formattype (44), pUnk, cbFormat (64), pbFormat (68).
const DMT_SIZE: usize = 72;

/// A GUID's in-memory bytes.
pub const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (d1.to_le_bytes(), d2.to_le_bytes(), d3.to_le_bytes());
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

const IID_IUNKNOWN: [u8; 16] = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
/// IID_IMediaObject {d8ad0f58-5494-4102-97c5-ec798e59bcf4} (mediaobj.h).
const IID_IMEDIAOBJECT: [u8; 16] = guid(
    0xd8ad0f58,
    0x5494,
    0x4102,
    [0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4],
);
/// IID_IMediaObjectInPlace {651b9ad0-0fc7-4aa9-9538-d89931010741} (mediaobj.h).
const IID_IMEDIAOBJECTINPLACE: [u8; 16] = guid(
    0x651b9ad0,
    0x0fc7,
    0x4aa9,
    [0x95, 0x38, 0xd8, 0x99, 0x31, 0x01, 0x07, 0x41],
);
/// MEDIATYPE_Audio, MEDIASUBTYPE_PCM, MEDIASUBTYPE_IEEE_FLOAT, FORMAT_WaveFormatEx (uuids.h).
const MEDIATYPE_AUDIO: [u8; 16] =
    guid(0x73647561, 0, 0x10, [0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
const MEDIASUBTYPE_PCM: [u8; 16] = guid(1, 0, 0x10, [0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
const MEDIASUBTYPE_IEEE_FLOAT: [u8; 16] = guid(3, 0, 0x10, [0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
const FORMAT_WAVEFORMATEX: [u8; 16] = guid(
    0x05589f81,
    0xc356,
    0x11ce,
    [0xbf, 0x01, 0x00, 0xaa, 0x00, 0x55, 0x59, 0x5a],
);

/// One field of a DSFX* parameter structure (each 4 bytes, in order): a float or a LONG/DWORD,
/// its documented range (dsound.h DSFX*_MIN, _MAX) and default (Microsoft's DSFX* pages).
#[derive(Clone, Copy)]
enum Field {
    F(f32, f32, f32),
    I(i32, i32, i32),
}
use Field::{F, I};

impl Field {
    fn default_bits(self) -> u32 {
        match self {
            F(_, _, d) => d.to_bits(),
            I(_, _, d) => d as u32,
        }
    }
    /// Whether `bits` is in range (a NaN never is).
    fn accepts(self, bits: u32) -> bool {
        match self {
            F(lo, hi, _) => {
                let v = f32::from_bits(bits);
                v >= lo && v <= hi
            }
            I(lo, hi, _) => {
                let v = bits as i32;
                v >= lo && v <= hi
            }
        }
    }
}

/// A standard effect class: its CLSID, its IDirectSoundFX* IID, the parameter structure's
/// fields, and whether it takes 8-bit PCM (Waves reverb doesn't, documented).
pub struct Class {
    pub name: &'static str,
    pub clsid: [u8; 16],
    iid: [u8; 16],
    fields: &'static [Field],
    eight_bit: bool,
}

/// The classes (dsound.h GUID_DSFX_STANDARD_*, GUID_DSFX_WAVES_REVERB, IID_IDirectSoundFX*).
pub static CLASSES: [Class; 9] = [
    // DSFXGargle: dwRateHz, dwWaveShape (TRIANGLE 0, SQUARE 1).
    Class {
        name: "Gargle",
        clsid: guid(
            0xdafd8210,
            0x5711,
            0x4b91,
            [0x9f, 0xe3, 0xf7, 0x5b, 0x7a, 0xe2, 0x79, 0xbf],
        ),
        iid: guid(
            0xd616f352,
            0xd622,
            0x11ce,
            [0xaa, 0xc5, 0x00, 0x20, 0xaf, 0x0b, 0x99, 0xa3],
        ),
        fields: &[I(1, 1000, 20), I(0, 1, 0)],
        eight_bit: true,
    },
    // DSFXChorus: fWetDryMix, fDepth, fFeedback, fFrequency, lWaveform, fDelay, lPhase.
    Class {
        name: "Chorus",
        clsid: guid(
            0xefe6629c,
            0x81f7,
            0x4281,
            [0xbd, 0x91, 0xc9, 0xd6, 0x04, 0xa9, 0x5a, 0xf6],
        ),
        iid: guid(
            0x880842e3,
            0x145f,
            0x43e6,
            [0xa9, 0x34, 0xa7, 0x18, 0x06, 0xe5, 0x05, 0x47],
        ),
        fields: &[
            F(0.0, 100.0, 50.0),
            F(0.0, 100.0, 10.0),
            F(-99.0, 99.0, 25.0),
            F(0.0, 10.0, 1.1),
            I(0, 1, 1),
            F(0.0, 20.0, 16.0),
            I(0, 4, 3),
        ],
        eight_bit: true,
    },
    // DSFXFlanger: as DSFXChorus (fDelay 0-4); fFrequency's default 0.25 (Microsoft).
    Class {
        name: "Flanger",
        clsid: guid(
            0xefca3d92,
            0xdfd8,
            0x4672,
            [0xa6, 0x03, 0x74, 0x20, 0x89, 0x4b, 0xad, 0x98],
        ),
        iid: guid(
            0x903e9878,
            0x2c92,
            0x4072,
            [0x9b, 0x2c, 0xea, 0x68, 0xf5, 0x39, 0x67, 0x83],
        ),
        fields: &[
            F(0.0, 100.0, 50.0),
            F(0.0, 100.0, 100.0),
            F(-99.0, 99.0, -50.0),
            F(0.0, 10.0, 0.25),
            I(0, 1, 1),
            F(0.0, 4.0, 2.0),
            I(0, 4, 2),
        ],
        eight_bit: true,
    },
    // DSFXEcho: fWetDryMix, fFeedback, fLeftDelay, fRightDelay, lPanDelay.
    Class {
        name: "Echo",
        clsid: guid(
            0xef3e932c,
            0xd40b,
            0x4f51,
            [0x8c, 0xcf, 0x3f, 0x98, 0xf1, 0xb2, 0x9d, 0x5d],
        ),
        iid: guid(
            0x8bd28edf,
            0x50db,
            0x4e92,
            [0xa2, 0xbd, 0x44, 0x54, 0x88, 0xd1, 0xed, 0x42],
        ),
        fields: &[
            F(0.0, 100.0, 50.0),
            F(0.0, 100.0, 50.0),
            F(1.0, 2000.0, 500.0),
            F(1.0, 2000.0, 500.0),
            I(0, 1, 0),
        ],
        eight_bit: true,
    },
    // DSFXDistortion: fGain, fEdge, fPostEQCenterFrequency, fPostEQBandwidth, fPreLowpassCutoff.
    Class {
        name: "Distortion",
        clsid: guid(
            0xef114c90,
            0xcd1d,
            0x484e,
            [0x96, 0xe5, 0x09, 0xcf, 0xaf, 0x91, 0x2a, 0x21],
        ),
        iid: guid(
            0x8ecf4326,
            0x455f,
            0x4d8b,
            [0xbd, 0xa9, 0x8d, 0x5d, 0x3e, 0x9e, 0x3e, 0x0b],
        ),
        fields: &[
            F(-60.0, 0.0, -18.0),
            F(0.0, 100.0, 15.0),
            F(100.0, 8000.0, 2400.0),
            F(100.0, 8000.0, 2400.0),
            F(100.0, 8000.0, 8000.0),
        ],
        eight_bit: true,
    },
    // DSFXCompressor: fGain, fAttack, fRelease (default 200, Microsoft), fThreshold, fRatio,
    // fPredelay.
    Class {
        name: "Compressor",
        clsid: guid(
            0xef011f79,
            0x4000,
            0x406d,
            [0x87, 0xaf, 0xbf, 0xfb, 0x3f, 0xc3, 0x9d, 0x57],
        ),
        iid: guid(
            0x4bbd1154,
            0x62f6,
            0x4e2c,
            [0xa1, 0x5c, 0xd3, 0xb6, 0xc4, 0x17, 0xf7, 0xa0],
        ),
        fields: &[
            F(-60.0, 60.0, 0.0),
            F(0.01, 500.0, 10.0),
            F(50.0, 3000.0, 200.0),
            F(-60.0, 0.0, -20.0),
            F(1.0, 100.0, 3.0),
            F(0.0, 4.0, 4.0),
        ],
        eight_bit: true,
    },
    // DSFXParamEq: fCenter, fBandwidth, fGain.
    Class {
        name: "ParamEq",
        clsid: guid(
            0x120ced89,
            0x3bf4,
            0x4173,
            [0xa1, 0x32, 0x3c, 0xb4, 0x06, 0xcf, 0x32, 0x31],
        ),
        iid: guid(
            0xc03ca9fe,
            0xfe90,
            0x4204,
            [0x80, 0x78, 0x82, 0x33, 0x4c, 0xd1, 0x77, 0xda],
        ),
        fields: &[
            F(80.0, 16000.0, 8000.0),
            F(1.0, 36.0, 12.0),
            F(-15.0, 15.0, 0.0),
        ],
        eight_bit: true,
    },
    // DSFXI3DL2Reverb: lRoom, lRoomHF, flRoomRolloffFactor, flDecayTime, flDecayHFRatio,
    // lReflections, flReflectionsDelay, lReverb, flReverbDelay, flDiffusion, flDensity,
    // flHFReference.
    Class {
        name: "I3DL2Reverb",
        clsid: guid(
            0xef985e71,
            0xd5c7,
            0x42d4,
            [0xba, 0x4d, 0x2d, 0x07, 0x3e, 0x2e, 0x96, 0xf4],
        ),
        iid: guid(
            0x4b166a6a,
            0x0d66,
            0x43f3,
            [0x80, 0xe3, 0xee, 0x62, 0x80, 0xde, 0xe1, 0xa4],
        ),
        fields: &[
            I(-10000, 0, -1000),
            I(-10000, 0, -100),
            F(0.0, 10.0, 0.0),
            F(0.1, 20.0, 1.49),
            F(0.1, 2.0, 0.83),
            I(-10000, 1000, -2602),
            F(0.0, 0.3, 0.007),
            I(-10000, 2000, 200),
            F(0.0, 0.1, 0.011),
            F(0.0, 100.0, 100.0),
            F(0.0, 100.0, 100.0),
            F(20.0, 20000.0, 5000.0),
        ],
        eight_bit: true,
    },
    // DSFXWavesReverb: fInGain, fReverbMix, fReverbTime, fHighFreqRTRatio (dsound.h _DEFAULT).
    Class {
        name: "WavesReverb",
        clsid: guid(
            0x87fc0268,
            0x9a55,
            0x4360,
            [0x95, 0xaa, 0x00, 0x4a, 0x1d, 0x9d, 0xe2, 0x6c],
        ),
        iid: guid(
            0x46858c3a,
            0x0dc6,
            0x45e3,
            [0xb7, 0x60, 0xd4, 0xee, 0xf1, 0x6c, 0xb3, 0x25],
        ),
        fields: &[
            F(-96.0, 0.0, 0.0),
            F(-96.0, 0.0, 0.0),
            F(0.001, 3000.0, 1000.0),
            F(0.001, 0.999, 0.001),
        ],
        eight_bit: false,
    },
];
/// CLASSES' index of I3DL2 reverb, whose interface has its own vtable (presets, quality).
const I3DL2: usize = 7;
/// dsound.h DSFX_I3DL2REVERB_QUALITY_MIN/MAX/DEFAULT; the preset enumeration's last value
/// (DSFX_I3DL2_ENVIRONMENT_PRESET_PLATE).
const QUALITY_MAX: u32 = 3;
const QUALITY_DEFAULT: u32 = 2;
const PRESET_MAX: u32 = 29;

/// The standard class `clsid` is, if it is one.
pub fn class_index(clsid: &[u8; 16]) -> Option<usize> {
    CLASSES.iter().position(|c| &c.clsid == clsid)
}

/// Whether the guest GUID at `rclsid` is a standard effect class.
pub fn is_class(ctx: &Context, rclsid: u32) -> bool {
    crate::Ptr::<[u8; 16]>::new(rclsid)
        .read(&ctx.memory)
        .and_then(|c| class_index(&c))
        .is_some()
}

/// One effect object: its three interface pointers (IMediaObject, IMediaObjectInPlace, the
/// IDirectSoundFX* one), its class, one reference count for all, the parameter structure, and
/// the media types set (the DMO_MEDIA_TYPE's 72 bytes, then its format block).
struct Obj {
    ifaces: [u32; 3],
    class: usize,
    refs: u32,
    params: Vec<u32>,
    input: Option<Vec<u8>>,
    output: Option<Vec<u8>>,
    quality: u32,
    preset: u32,
}

static OBJS: Mutex<Vec<Obj>> = Mutex::new(Vec::new());

fn objs() -> crate::gil::lock_audit::RankedMutexGuard<Vec<Obj>> {
    let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::DSOUND_AUX, "dsdmo::OBJS");
    crate::gil::lock_audit::RankedMutexGuard::new(
        OBJS.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        audit,
    )
}

/// `f` on the object `this` is an interface of.
fn with<R>(this: u32, f: impl FnOnce(&mut Obj) -> R) -> Option<R> {
    objs()
        .iter_mut()
        .find(|o| this != 0 && o.ifaces.contains(&this))
        .map(f)
}

/// Whether `this` is one of the effect objects.
pub fn is_ours(this: u32) -> bool {
    with(this, |_| ()).is_some()
}

/// A new object of class `class` (one reference), as `fx`'s interface pointers; or
/// REGDB_E_CLASSNOTREG when this layout has no "dynamic dsdmo" (logged by com::can_make's
/// caller, com::try_new_object's message).
fn new_obj(ctx: &mut Context, class: usize, from: Option<&Obj>) -> Result<[u32; 3], u32> {
    let (vm, vp, vf) = (
        std::ptr::addr_of_mut!(IMediaObject::VTABLE),
        std::ptr::addr_of_mut!(IMediaObjectInPlace::VTABLE),
        if class == I3DL2 {
            std::ptr::addr_of_mut!(IDirectSoundFXI3DL2Reverb::VTABLE)
        } else {
            std::ptr::addr_of_mut!(IDirectSoundFX::VTABLE)
        },
    );
    let fx_methods = if class == I3DL2 {
        IDirectSoundFXI3DL2Reverb::EXPORTS
    } else {
        IDirectSoundFX::EXPORTS
    };
    let all = [
        (
            crate::com::built(ctx, vm, DLL, IMediaObject::EXPORTS),
            IMediaObject::EXPORTS,
        ),
        (
            crate::com::built(ctx, vp, DLL, IMediaObjectInPlace::EXPORTS),
            IMediaObjectInPlace::EXPORTS,
        ),
        (crate::com::built(ctx, vf, DLL, fx_methods), fx_methods),
    ];
    if !all.iter().all(|&(vt, m)| crate::com::can_make(DLL, vt, m)) {
        crate::faked::faked!(
            kind: "class",
            "com",
            "dsdmo: the standard DirectSound effects' DLL isn't in this game's layout (add \"dynamic dsdmo\")"
        );
        return Err(crate::com::REGDB_E_CLASSNOTREG);
    }
    // SAFETY: `vm`, `vp`, and `vf` are `&raw mut` pointers to static `u32` vtable slots.
    let tables = unsafe {
        [
            crate::com::ensure_vtable_ptr_optional(ctx, DLL, vm, IMediaObject::EXPORTS),
            crate::com::ensure_vtable_ptr_optional(ctx, DLL, vp, IMediaObjectInPlace::EXPORTS),
            crate::com::ensure_vtable_ptr_optional(ctx, DLL, vf, fx_methods),
        ]
    };
    let size = crate::guest::ptr_size(ctx);
    let Some(base) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size.wrapping_mul(3))
    else {
        return Err(E_OUTOFMEMORY);
    };
    let ifaces = [
        base,
        base.wrapping_add(size),
        base.wrapping_add(size.wrapping_mul(2)),
    ];
    for (i, t) in ifaces.iter().zip(tables) {
        crate::guest::write_ptr(ctx, *i, t.into());
    }
    let fields = class_at(class).fields;
    objs().push(Obj {
        ifaces,
        class,
        refs: 1,
        params: from.map_or_else(
            || fields.iter().map(|f| f.default_bits()).collect(),
            |o| o.params.clone(),
        ),
        input: from.and_then(|o| o.input.clone()),
        output: from.and_then(|o| o.output.clone()),
        quality: from.map_or(QUALITY_DEFAULT, |o| o.quality),
        preset: from.map_or(0, |o| o.preset),
    });
    Ok(ifaces)
}

/// CoCreateInstance of a standard effect class (`is_class`): the object as `riid`.
/// Aggregation isn't supported (logged): CLASS_E_NOAGGREGATION.
// Microsoft: IDirectSoundBuffer8::SetFX creates each through CoCreateInstance; DMOs are
// in-process COM servers.
pub fn create_instance(ctx: &mut Context, rclsid: u32, outer: u32, riid: u32, ppv: u32) -> u32 {
    let Some(class) = crate::Ptr::<[u8; 16]>::new(rclsid)
        .read(&ctx.memory)
        .and_then(|c| class_index(&c))
    else {
        return crate::com::REGDB_E_CLASSNOTREG;
    };
    ctx.memory.write::<u32>(ppv, 0);
    if outer != 0 {
        // Wine's dsdmo.c test_aggregation expects aggregation to work.
        crate::faked::faked!(
            kind: "differs",
            "dsdmo",
            "standard DirectSound effect with an outer unknown: CLASS_E_NOAGGREGATION (Windows aggregates)"
        );
        return CLASS_E_NOAGGREGATION;
    }
    let ifaces = match new_obj(ctx, class, None) {
        Ok(i) => i,
        Err(hr) => return hr,
    };
    let hr = query(ctx, ifaces[0], riid, ppv);
    release(ctx, ifaces[0]);
    hr
}

/// CoCreateInstance handler registered in `crate::com_classes`: DirectSound's standard effects,
/// the DMOs IDirectSoundBuffer8::SetFX makes.
// Wine: dlls/dsdmo/tests/dsdmo.c makes each through CoCreateInstance (in-process servers).
pub fn com_create_instance(
    ctx: &mut Context,
    rclsid: u32,
    _clsid: u128,
    pUnkOuter: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    if !is_class(ctx, rclsid) {
        return None;
    }
    Some(create_instance(ctx, rclsid, pUnkOuter, riid, ppv))
}

/// QueryInterface on any of an object's interfaces.
fn query(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    if ppv == 0 {
        return E_POINTER;
    }
    let Some(iid) = crate::Ptr::<[u8; 16]>::new(riid).read(&ctx.memory) else {
        crate::guest::bad_pointer("dsdmo QueryInterface", riid);
        return E_POINTER;
    };
    let got = with(this, |o| {
        let i = if iid == IID_IUNKNOWN || iid == IID_IMEDIAOBJECT {
            Some(0)
        } else if iid == IID_IMEDIAOBJECTINPLACE {
            Some(1)
        } else if iid == class_at(o.class).iid {
            Some(2)
        } else {
            None
        };
        let iface = i.and_then(|i| o.ifaces.get(i).copied());
        if iface.is_some() {
            o.refs = o.refs.saturating_add(1);
        }
        iface
    })
    .flatten();
    if crate::Ptr::<u32>::new(ppv)
        .write(&mut ctx.memory, got.unwrap_or(0))
        .is_none()
    {
        crate::guest::bad_pointer("dsdmo QueryInterface", ppv);
    }
    match got {
        Some(_) => S_OK,
        None => {
            // IMediaParams and IMediaParamInfo (Wine's dsdmo.c test_interfaces) among them.
            crate::faked::hit_dyn(
                "faked",
                "dsdmo",
                &format!(
                    "standard DirectSound effect: QueryInterface({}) refused (E_NOINTERFACE)",
                    crate::faked::guid_text(&iid)
                ),
            );
            E_NOINTERFACE
        }
    }
}

fn add_ref(this: u32) -> u32 {
    with(this, |o| {
        o.refs = o.refs.saturating_add(1);
        o.refs
    })
    .unwrap_or(0)
}

/// Release; at 0 the object goes.
fn release(ctx: &mut Context, this: u32) -> u32 {
    let (refs, gone) = {
        let mut all = objs();
        let Some(at) = all
            .iter()
            .position(|o| this != 0 && o.ifaces.contains(&this))
        else {
            return 0;
        };
        let Some(o) = all.get_mut(at) else {
            return 0;
        };
        o.refs = o.refs.saturating_sub(1);
        if o.refs == 0 {
            let ifaces = o.ifaces;
            all.retain(|o| o.ifaces != ifaces);
            let [base, ..] = ifaces;
            (0, Some(base))
        } else {
            (o.refs, None)
        }
    };
    if let Some(base) = gone {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, base);
    }
    refs
}

/// CLASSES[i], or the first class for an index past them (never: objects hold valid ones).
fn class_at(i: usize) -> &'static Class {
    let [first, ..] = &CLASSES;
    CLASSES.get(i).unwrap_or(first)
}

/// The little-endian u16 at `o` in `b`, 0 past its end.
fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o.wrapping_add(2))
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_le_bytes)
}

/// The little-endian u32 at `o` in `b`, 0 past its end.
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o.wrapping_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

/// Stores `v` little-endian at `o` in `b` (nothing past its end).
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    for (d, s) in b.iter_mut().skip(o).zip(v.to_le_bytes()) {
        *d = s;
    }
}

/// A guest DMO_MEDIA_TYPE's 72 bytes and its format block, if they're readable.
fn read_media_type(ctx: &Context, at: u32) -> Option<Vec<u8>> {
    let head = crate::Ptr::<[u8; DMT_SIZE]>::new(at).read(&ctx.memory)?;
    let (cb, pb) = (u32_at(&head, 64), u32_at(&head, 68));
    let mut v = head.to_vec();
    if cb >= 16 {
        let format = crate::guest::bytes(&ctx.memory, pb, cb.min(0x1000) as usize)?;
        v.extend_from_slice(format);
    }
    Some(v)
}

/// Whether the effect `class` takes the media type `mt` (read_media_type): audio, PCM or float
/// subtype, a WAVEFORMATEX of 8- or 16-bit PCM or 32-bit float, mono or stereo (dsdmo.c
/// test_media_types; Waves reverb not 8-bit, documented).
fn accepts(class: usize, mt: &[u8]) -> bool {
    let g = |o: usize| {
        mt.get(o..o.wrapping_add(16))
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
    };
    if g(0) != Some(MEDIATYPE_AUDIO)
        || !matches!(g(16), Some(MEDIASUBTYPE_PCM | MEDIASUBTYPE_IEEE_FLOAT))
        || g(44) != Some(FORMAT_WAVEFORMATEX)
        || mt.len() < DMT_SIZE + 16
    {
        return false;
    }
    let w = mt.get(DMT_SIZE..).unwrap_or(&[]);
    let (tag, channels, rate, bits) = (u16_at(w, 0), u16_at(w, 2), u32_at(w, 4), u16_at(w, 14));
    let sample = matches!((tag, bits), (1, 16) | (3, 32))
        || (tag == 1 && bits == 8 && class_at(class).eight_bit);
    sample && (1..=2).contains(&channels) && rate != 0
}

/// The fields of a format that must agree between input and output: tag, channels, rate and
/// bits per sample.
fn same_format(a: &[u8], b: &[u8]) -> bool {
    fn key(m: &[u8]) -> (Option<&[u8]>, Option<&[u8]>) {
        let w = m.get(DMT_SIZE..).unwrap_or(&[]);
        (w.get(0..8), w.get(14..16))
    }
    key(a) == key(b)
}

/// SetInputType / SetOutputType.
fn set_type(ctx: &mut Context, this: u32, output: bool, stream: u32, pmt: u32, flags: u32) -> u32 {
    if stream != 0 {
        return DMO_E_INVALIDSTREAMINDEX;
    }
    let Some(class) = with(this, |o| o.class) else {
        return E_POINTER;
    };
    if flags & DMO_SET_TYPEF_CLEAR != 0 {
        with(this, |o| {
            if output {
                o.output = None;
            } else {
                o.input = None;
            }
        });
        return S_OK;
    }
    if pmt == 0 {
        return E_POINTER;
    }
    let Some(mt) = read_media_type(ctx, pmt) else {
        crate::guest::bad_pointer("dsdmo IMediaObject::SetInputType", pmt);
        return E_POINTER;
    };
    if !accepts(class, &mt) {
        return DMO_E_TYPE_NOT_ACCEPTED;
    }
    with(this, |o| {
        // The output type must match the input type (dsdmo.c test_media_types).
        let other = if output { &o.input } else { &o.output };
        if other.as_ref().is_some_and(|t| !same_format(t, &mt)) {
            return DMO_E_TYPE_NOT_ACCEPTED;
        }
        if flags & DMO_SET_TYPEF_TEST_ONLY == 0 {
            if output {
                o.output = Some(mt);
            } else {
                o.input = Some(mt);
            }
        }
        S_OK
    })
    .unwrap_or(E_POINTER)
}

/// GetInputCurrentType / GetOutputCurrentType: a copy of the type set, its format block from
/// CoTaskMemAlloc (the caller's MoFreeMediaType frees it).
fn current_type(ctx: &mut Context, this: u32, output: bool, stream: u32, pmt: u32) -> u32 {
    if stream != 0 {
        return DMO_E_INVALIDSTREAMINDEX;
    }
    if pmt == 0 {
        return E_POINTER;
    }
    let Some(t) = with(this, |o| {
        if output {
            o.output.clone()
        } else {
            o.input.clone()
        }
    }) else {
        return E_POINTER;
    };
    let Some(t) = t else {
        return DMO_E_TYPE_NOT_SET;
    };
    let (head, format) = t.split_at_checked(DMT_SIZE).unwrap_or((&[], &[]));
    let pb = if format.is_empty() {
        0
    } else {
        let pb = crate::ole32::CoTaskMemAlloc(ctx, format.len() as u32);
        if pb == 0 {
            return E_OUTOFMEMORY;
        }
        if let Some(dst) = crate::guest::bytes_mut(&mut ctx.memory, pb, format.len()) {
            for (d, s) in dst.iter_mut().zip(format) {
                *d = *s;
            }
        }
        pb
    };
    let mut head: [u8; DMT_SIZE] = head.try_into().unwrap_or([0; DMT_SIZE]);
    put_u32(&mut head, 60, 0); // pUnk: not kept
    put_u32(&mut head, 68, pb);
    if crate::Ptr::<[u8; DMT_SIZE]>::new(pmt)
        .write(&mut ctx.memory, head)
        .is_none()
    {
        crate::guest::bad_pointer("dsdmo IMediaObject::GetCurrentType", pmt);
        return E_POINTER;
    }
    S_OK
}

/// An IMediaObject method this object doesn't provide: E_NOTIMPL, logged.
fn not_provided(method: &str) -> u32 {
    crate::faked::hit_dyn(
        "faked",
        "dsdmo",
        &format!("standard DirectSound effect: IMediaObject::{method} not provided (E_NOTIMPL)"),
    );
    E_NOTIMPL
}

/// Set/GetAllParameters: the class's whole parameter structure, validated against the ranges
/// on the way in (E_INVALIDARG: Windows, where dsdmo.c marks Wine todo_wine).
fn set_params(ctx: &mut Context, this: u32, p: u32) -> u32 {
    let Some(fields) = with(this, |o| class_at(o.class).fields) else {
        return E_POINTER;
    };
    let mut v = Vec::with_capacity(fields.len());
    for (i, f) in fields.iter().enumerate() {
        let Some(bits) =
            crate::Ptr::<u32>::new(p.wrapping_add((i as u32).wrapping_mul(4))).read(&ctx.memory)
        else {
            return E_POINTER;
        };
        if !f.accepts(bits) {
            return E_INVALIDARG;
        }
        v.push(bits);
    }
    with(this, |o| o.params = v);
    S_OK
}

fn get_params(ctx: &mut Context, this: u32, p: u32) -> u32 {
    let Some(params) = with(this, |o| o.params.clone()) else {
        return E_POINTER;
    };
    if p == 0 {
        return E_POINTER;
    }
    for (i, bits) in params.iter().enumerate() {
        if crate::Ptr::<u32>::new(p.wrapping_add((i as u32).wrapping_mul(4)))
            .write(&mut ctx.memory, *bits)
            .is_none()
        {
            crate::guest::bad_pointer("IDirectSoundFX::GetAllParameters", p);
            return E_POINTER;
        }
    }
    S_OK
}

/// A host call of IMediaObject method `slot` on `obj` (dsound8.rs SetFX, GetObjectInPath and
/// the buffer's Play and Release reach its effects this way): None when `obj` isn't one of
/// these objects or the slot isn't one they call.
pub fn call_media_object(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    if !is_ours(obj) {
        return None;
    }
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    Some(match slot {
        0 => query(ctx, obj, a(0), a(1)),
        1 => add_ref(obj),
        2 => release(ctx, obj),
        8 => set_type(ctx, obj, false, a(0), a(1), a(2)),
        9 => set_type(ctx, obj, true, a(0), a(1), a(2)),
        17 => IMediaObject::Discontinuity(ctx, obj, a(0)),
        _ => return None,
    })
}

/// IMediaObject (mediaobj.h), the objects' IUnknown too.
pub mod IMediaObject {
    use super::*;

    com_methods!(
        "IMediaObject",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetStreamCount",
            "GetInputStreamInfo",
            "GetOutputStreamInfo",
            "GetInputType",
            "GetOutputType",
            "SetInputType",
            "SetOutputType",
            "GetInputCurrentType",
            "GetOutputCurrentType",
            "GetInputSizeInfo",
            "GetOutputSizeInfo",
            "GetInputMaxLatency",
            "SetInputMaxLatency",
            "Flush",
            "Discontinuity",
            "AllocateStreamingResources",
            "FreeStreamingResources",
            "GetInputStatus",
            "ProcessInput",
            "ProcessOutput",
            "Lock",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: clean (Microsoft: IUnknown::QueryInterface)
    // Wine: include/mediaobj.idl IMediaObject::QueryInterface (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query(ctx, this, riid, ppvObject)
    }
    // provenance: clean (Microsoft: IUnknown::AddRef)
    // Wine: include/mediaobj.idl IMediaObject::AddRef (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }
    // provenance: clean (Microsoft: IUnknown::Release)
    // Wine: include/mediaobj.idl IMediaObject::Release (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }
    /// One input stream, one output stream.
    // provenance: clean (Microsoft: IMediaObject::GetStreamCount)
    // Wine: include/mediaobj.idl IMediaObject::GetStreamCount (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetStreamCount(
        ctx: &mut Context,
        this: u32,
        pcInputStreams: u32,
        pcOutputStreams: u32,
    ) -> u32 {
        if !is_ours(this) || pcInputStreams == 0 || pcOutputStreams == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<u32>(pcInputStreams, 1);
        ctx.memory.write::<u32>(pcOutputStreams, 1);
        S_OK
    }
    // Wine: include/mediaobj.idl IMediaObject::GetInputStreamInfo; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputStreamInfo(_ctx: &mut Context, _this: u32, _i: u32, _pdwFlags: u32) -> u32 {
        not_provided("GetInputStreamInfo")
    }
    // Wine: include/mediaobj.idl IMediaObject::GetOutputStreamInfo; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetOutputStreamInfo(_ctx: &mut Context, _this: u32, _i: u32, _pdwFlags: u32) -> u32 {
        not_provided("GetOutputStreamInfo")
    }
    // Wine: include/mediaobj.idl IMediaObject::GetInputType; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputType(_ctx: &mut Context, _this: u32, _i: u32, _t: u32, _pmt: u32) -> u32 {
        not_provided("GetInputType")
    }
    // Wine: include/mediaobj.idl IMediaObject::GetOutputType; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetOutputType(_ctx: &mut Context, _this: u32, _i: u32, _t: u32, _pmt: u32) -> u32 {
        not_provided("GetOutputType")
    }
    /// Validated (`accepts`), and for the output, the same format as the input.
    // provenance: clean (Microsoft: IMediaObject::SetInputType; dsdmo.c test_media_types)
    // Wine: include/mediaobj.idl IMediaObject::SetInputType (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn SetInputType(
        ctx: &mut Context,
        this: u32,
        dwInputStreamIndex: u32,
        pmt: u32,
        dwFlags: u32,
    ) -> u32 {
        set_type(ctx, this, false, dwInputStreamIndex, pmt, dwFlags)
    }
    // provenance: clean (Microsoft: IMediaObject::SetOutputType; dsdmo.c test_media_types)
    // Wine: include/mediaobj.idl IMediaObject::SetOutputType (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn SetOutputType(
        ctx: &mut Context,
        this: u32,
        dwOutputStreamIndex: u32,
        pmt: u32,
        dwFlags: u32,
    ) -> u32 {
        set_type(ctx, this, true, dwOutputStreamIndex, pmt, dwFlags)
    }
    // provenance: clean (Microsoft: IMediaObject::GetInputCurrentType)
    // Wine: include/mediaobj.idl IMediaObject::GetInputCurrentType (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputCurrentType(
        ctx: &mut Context,
        this: u32,
        dwInputStreamIndex: u32,
        pmt: u32,
    ) -> u32 {
        current_type(ctx, this, false, dwInputStreamIndex, pmt)
    }
    // provenance: clean (Microsoft: IMediaObject::GetOutputCurrentType)
    // Wine: include/mediaobj.idl IMediaObject::GetOutputCurrentType (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetOutputCurrentType(
        ctx: &mut Context,
        this: u32,
        dwOutputStreamIndex: u32,
        pmt: u32,
    ) -> u32 {
        current_type(ctx, this, true, dwOutputStreamIndex, pmt)
    }
    // Wine: include/mediaobj.idl IMediaObject::GetInputSizeInfo; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputSizeInfo(
        _ctx: &mut Context,
        _this: u32,
        _i: u32,
        _pcbSize: u32,
        _pcbMaxLookahead: u32,
        _pcbAlignment: u32,
    ) -> u32 {
        not_provided("GetInputSizeInfo")
    }
    // Wine: include/mediaobj.idl IMediaObject::GetOutputSizeInfo; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetOutputSizeInfo(
        _ctx: &mut Context,
        _this: u32,
        _i: u32,
        _pcbSize: u32,
        _pcbAlignment: u32,
    ) -> u32 {
        not_provided("GetOutputSizeInfo")
    }
    // Wine: include/mediaobj.idl IMediaObject::GetInputMaxLatency; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputMaxLatency(_ctx: &mut Context, _this: u32, _i: u32, _prt: u32) -> u32 {
        not_provided("GetInputMaxLatency")
    }
    // Wine: include/mediaobj.idl IMediaObject::SetInputMaxLatency; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn SetInputMaxLatency(_ctx: &mut Context, _this: u32, _i: u32, _rtMaxLatency: u64) -> u32 {
        not_provided("SetInputMaxLatency")
    }
    /// Nothing is buffered (in place only): nothing to drop.
    // provenance: clean (Microsoft: IMediaObject::Flush)
    // Wine: include/mediaobj.idl IMediaObject::Flush (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn Flush(_ctx: &mut Context, this: u32) -> u32 {
        if is_ours(this) { S_OK } else { E_POINTER }
    }
    /// The pass-through keeps no state between buffers: nothing to reset.
    // provenance: clean (Microsoft: IMediaObject::Discontinuity)
    // Wine: include/mediaobj.idl IMediaObject::Discontinuity (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn Discontinuity(_ctx: &mut Context, this: u32, dwInputStreamIndex: u32) -> u32 {
        if dwInputStreamIndex != 0 {
            DMO_E_INVALIDSTREAMINDEX
        } else if is_ours(this) {
            S_OK
        } else {
            E_POINTER
        }
    }
    /// Needs the types set (DMO_E_TYPE_NOT_SET); the pass-through needs no resources.
    // provenance: clean (Microsoft: IMediaObject::AllocateStreamingResources)
    // Wine: include/mediaobj.idl IMediaObject::AllocateStreamingResources (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn AllocateStreamingResources(_ctx: &mut Context, this: u32) -> u32 {
        with(this, |o| {
            if o.input.is_some() && o.output.is_some() {
                S_OK
            } else {
                DMO_E_TYPE_NOT_SET
            }
        })
        .unwrap_or(E_POINTER)
    }
    // provenance: clean (Microsoft: IMediaObject::FreeStreamingResources)
    // Wine: include/mediaobj.idl IMediaObject::FreeStreamingResources (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn FreeStreamingResources(_ctx: &mut Context, this: u32) -> u32 {
        if is_ours(this) { S_OK } else { E_POINTER }
    }
    // Wine: include/mediaobj.idl IMediaObject::GetInputStatus; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn GetInputStatus(_ctx: &mut Context, _this: u32, _i: u32, _pdwFlags: u32) -> u32 {
        not_provided("GetInputStatus")
    }
    // Wine: include/mediaobj.idl IMediaObject::ProcessInput; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn ProcessInput(
        _ctx: &mut Context,
        _this: u32,
        _i: u32,
        _pBuffer: u32,
        _dwFlags: u32,
        _rtTimestamp: u64,
        _rtTimelength: u64,
    ) -> u32 {
        not_provided("ProcessInput")
    }
    // Wine: include/mediaobj.idl IMediaObject::ProcessOutput; not provided here: E_NOTIMPL, logged (faked)
    #[win32_derive::dllexport(nolock)]
    pub fn ProcessOutput(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _cOutputBufferCount: u32,
        _pOutputBuffers: u32,
        _pdwStatus: u32,
    ) -> u32 {
        not_provided("ProcessOutput")
    }
    /// The object's state is under OBJS' lock on every call: nothing more to hold.
    // provenance: clean (Microsoft: IMediaObject::Lock)
    // Wine: include/mediaobj.idl IMediaObject::Lock (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(_ctx: &mut Context, this: u32, _bLock: u32) -> u32 {
        if is_ours(this) { S_OK } else { E_POINTER }
    }
}

/// IMediaObjectInPlace (mediaobj.h).
pub mod IMediaObjectInPlace {
    use super::*;

    com_methods!(
        "IMediaObjectInPlace",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Process",
            "Clone",
            "GetLatency"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: clean (Microsoft: IUnknown::QueryInterface)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::QueryInterface (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query(ctx, this, riid, ppvObject)
    }
    // provenance: clean (Microsoft: IUnknown::AddRef)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::AddRef (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }
    // provenance: clean (Microsoft: IUnknown::Release)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::Release (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }
    /// HRESULT (ULONG ulSize; BYTE *pData; REFERENCE_TIME refTimeStart; DWORD dwFlags)
    ///
    /// The samples are left as they are (the effect isn't applied, logged); the types must be
    /// set (DMO_E_TYPE_NOT_SET).
    // provenance: clean (Microsoft: IMediaObjectInPlace::Process)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::Process (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn Process(
        _ctx: &mut Context,
        this: u32,
        ulSize: u32,
        pData: u32,
        _refTimeStart: u64,
        _dwFlags: u32,
    ) -> u32 {
        let Some(ready) = with(this, |o| o.input.is_some() && o.output.is_some()) else {
            return E_POINTER;
        };
        if !ready {
            return DMO_E_TYPE_NOT_SET;
        }
        if ulSize != 0 && pData == 0 {
            return E_POINTER;
        }
        crate::faked::faked!(
            "dsdmo",
            "standard DirectSound effect: Process passes the samples through (effect not applied)"
        );
        S_OK
    }
    /// A new object of the same class with the same parameters and types.
    // provenance: clean (Microsoft: IMediaObjectInPlace::Clone)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::Clone (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn Clone(ctx: &mut Context, this: u32, ppMediaObject: u32) -> u32 {
        if ppMediaObject == 0 {
            return E_POINTER;
        }
        let snapshot = with(this, |o| Obj {
            ifaces: [0; 3],
            class: o.class,
            refs: 0,
            params: o.params.clone(),
            input: o.input.clone(),
            output: o.output.clone(),
            quality: o.quality,
            preset: o.preset,
        });
        let Some(src) = snapshot else {
            return E_POINTER;
        };
        match new_obj(ctx, src.class, Some(&src)) {
            Ok(ifaces) => {
                ctx.memory.write::<u32>(ppMediaObject, ifaces[1]);
                S_OK
            }
            Err(hr) => hr,
        }
    }
    /// No latency (nothing is held back).
    // provenance: clean (Microsoft: IMediaObjectInPlace::GetLatency)
    // Wine: include/mediaobj.idl IMediaObjectInPlace::GetLatency (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetLatency(ctx: &mut Context, this: u32, pLatencyTime: u32) -> u32 {
        if !is_ours(this) || pLatencyTime == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<u64>(pLatencyTime, 0);
        S_OK
    }
}

/// The IDirectSoundFX* interfaces of all classes but I3DL2 reverb: SetAllParameters and
/// GetAllParameters of the class's DSFX* structure (the same vtable shape for each).
pub mod IDirectSoundFX {
    use super::*;

    com_methods!(
        "IDirectSoundFX",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetAllParameters",
            "GetAllParameters"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: clean (Microsoft: IUnknown::QueryInterface)
    // Wine: include/dsound.h IDirectSoundFX::QueryInterface (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query(ctx, this, riid, ppvObject)
    }
    // provenance: clean (Microsoft: IUnknown::AddRef)
    // Wine: include/dsound.h IDirectSoundFX::AddRef (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }
    // provenance: clean (Microsoft: IUnknown::Release)
    // Wine: include/dsound.h IDirectSoundFX::Release (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }
    /// Each field in its documented range, else E_INVALIDARG and nothing changes.
    // provenance: clean (Microsoft: IDirectSoundFXParamEq8::SetAllParameters and the others)
    // Wine: include/dsound.h IDirectSoundFX::SetAllParameters (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn SetAllParameters(ctx: &mut Context, this: u32, pcParams: u32) -> u32 {
        set_params(ctx, this, pcParams)
    }
    // provenance: clean (Microsoft: IDirectSoundFXParamEq8::GetAllParameters and the others)
    // Wine: include/dsound.h IDirectSoundFX::GetAllParameters (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn GetAllParameters(ctx: &mut Context, this: u32, pParams: u32) -> u32 {
        get_params(ctx, this, pParams)
    }
}

/// IDirectSoundFXI3DL2Reverb: the parameters, an environment preset and a quality.
pub mod IDirectSoundFXI3DL2Reverb {
    use super::*;

    com_methods!(
        "IDirectSoundFXI3DL2Reverb",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "SetAllParameters",
            "GetAllParameters",
            "SetPreset",
            "GetPreset",
            "SetQuality",
            "GetQuality"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: clean (Microsoft: IUnknown::QueryInterface)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::QueryInterface (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query(ctx, this, riid, ppvObject)
    }
    // provenance: clean (Microsoft: IUnknown::AddRef)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::AddRef (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }
    // provenance: clean (Microsoft: IUnknown::Release)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::Release (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::SetAllParameters)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::SetAllParameters (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn SetAllParameters(ctx: &mut Context, this: u32, pcDsFxI3DL2Reverb: u32) -> u32 {
        set_params(ctx, this, pcDsFxI3DL2Reverb)
    }
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::GetAllParameters)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::GetAllParameters (the interface) (dlls/dsdmo/tests/dsdmo.c checks)
    #[win32_derive::dllexport(nolock)]
    pub fn GetAllParameters(ctx: &mut Context, this: u32, pDsFxI3DL2Reverb: u32) -> u32 {
        get_params(ctx, this, pDsFxI3DL2Reverb)
    }
    /// A DSFX_I3DL2_ENVIRONMENT_PRESET_* value, remembered for GetPreset. Windows also loads
    /// the preset's parameters; the preset table isn't provided, so they stay (logged).
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::SetPreset)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::SetPreset (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn SetPreset(_ctx: &mut Context, this: u32, dwPreset: u32) -> u32 {
        if dwPreset > PRESET_MAX {
            return E_INVALIDARG;
        }
        if with(this, |o| o.preset = dwPreset).is_none() {
            return E_POINTER;
        }
        crate::faked::faked!(
            kind: "differs",
            "dsdmo",
            "IDirectSoundFXI3DL2Reverb::SetPreset: the preset's parameters aren't loaded (no preset table)"
        );
        S_OK
    }
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::GetPreset)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::GetPreset (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetPreset(ctx: &mut Context, this: u32, pdwPreset: u32) -> u32 {
        let Some(p) = with(this, |o| o.preset) else {
            return E_POINTER;
        };
        if crate::Ptr::<u32>::new(pdwPreset)
            .write(&mut ctx.memory, p)
            .is_none()
        {
            return E_POINTER;
        }
        S_OK
    }
    /// DSFX_I3DL2REVERB_QUALITY_MIN..MAX, else E_INVALIDARG.
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::SetQuality)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::SetQuality (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn SetQuality(_ctx: &mut Context, this: u32, lQuality: u32) -> u32 {
        if lQuality as i32 > QUALITY_MAX as i32 || (lQuality as i32) < 0 {
            return E_INVALIDARG;
        }
        with(this, |o| o.quality = lQuality).map_or(E_POINTER, |()| S_OK)
    }
    // provenance: clean (Microsoft: IDirectSoundFXI3DL2Reverb8::GetQuality)
    // Wine: include/dsound.h IDirectSoundFXI3DL2Reverb::GetQuality (the interface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetQuality(ctx: &mut Context, this: u32, plQuality: u32) -> u32 {
        let Some(q) = with(this, |o| o.quality) else {
            return E_POINTER;
        };
        if crate::Ptr::<u32>::new(plQuality)
            .write(&mut ctx.memory, q)
            .is_none()
        {
            return E_POINTER;
        }
        S_OK
    }
}

const _: u32 = S_FALSE;

#[cfg(test)]
#[path = "dsdmo_tests.rs"]
mod dsdmo_tests;
