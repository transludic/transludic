// SPDX-License-Identifier: Zlib
// provenance: other-Zlib FAudio src/F3DAudio.c include/F3DAudio.h (Zlib)
// An altered source version of FAudio's F3DAudio (the notice below).
// See NOTICE and doc/LICENSING.md.

/* FAudio - XAudio Reimplementation for FNA
 *
 * Copyright (c) 2011-2024 Ethan Lee, Luigi Auriemma, and the MonoGame Team
 *
 * This software is provided 'as-is', without any express or implied warranty.
 * In no event will the authors be held liable for any damages arising from
 * the use of this software.
 *
 * Permission is granted to anyone to use this software for any purpose,
 * including commercial applications, and to alter it and redistribute it
 * freely, subject to the following restrictions:
 *
 * 1. The origin of this software must not be misrepresented; you must not
 * claim that you wrote the original software. If you use this software in a
 * product, an acknowledgment in the product documentation would be
 * appreciated but is not required.
 *
 * 2. Altered source versions must be plainly marked as such, and must not be
 * misrepresented as being the original software.
 *
 * 3. This notice may not be removed or altered from any source distribution.
 *
 * Ethan "flibitijibibo" Lee <flibitijibibo@flibitijibibo.com>
 *
 */

//! x3daudio1_1.dll: X3DAudioInitialize and X3DAudioCalculate.
//!
//! **This is an altered source version**: a Rust port of FAudio's F3DAudio
//! (third_party/wine/wine-12.0-rc1/libs/faudio/src/F3DAudio.c and include/F3DAudio.h, as Wine
//! 12.0-rc1 ships them), not the original software. The port reads FAudio's structures from
//! guest memory and writes its results back there; the arithmetic is FAudio's, in its f32
//! operation order (including its macros' unparenthesised expansions), so that results match
//! FAudio bit for bit where the same libm is used (sqrt is exact; acos/atan2/sin/cos come from
//! the host's libm, which may differ from Wine's msvcrt in the last bit).
//!
//! Wine: dlls/x3daudio1_1/x3daudio1_1.spec, dlls/xaudio2_7/x3daudio.c (built with
//! X3DAUDIO1_VER=1): `_X3DAudioInitialize@12` and `_X3DAudioCalculate@20` (stdcall, i386), and
//! `X3DAudioInitialize`/`X3DAudioCalculate` on other architectures, are LEGACY_X3DAudioInitialize
//! and LEGACY_X3DAudioCalculate: WINAPI, returning nothing, forwarding to F3DAudioInitialize and
//! F3DAudioCalculate. tc binds the decorated names to the identifier names below
//! (`_X3DAudioCalculate_20`: each character outside [A-Za-z0-9_:] as '_').
//!
//! **Parameter checks.** FAudio checks its parameters with FAudio_assert (F3DAudioCheckInitParams,
//! F3DAudioCheckCalculateParams). Wine builds libs/faudio with -DFAUDIO_WIN32_PLATFORM -DNDEBUG
//! (libs/faudio/Makefile.in), where FAudio_assert is assert (FAudio_internal.h), so Wine's
//! shipped x3daudio1_1 checks nothing: any mask and speed of sound initialize a handle, and
//! Calculate computes from whatever it is given. This port does the same, with these exceptions,
//! where release FAudio's behaviour is undefined (a fault or a write outside the arrays):
//! - a required pointer (handle, listener, emitter, DSP settings, a matrix or delay array the
//!   flags ask for) that is NULL or not guest memory, or a curve, cone or azimuth array the
//!   calculation follows that isn't: the call stops at that access, logged (Windows would fault
//!   there). Pointers the flags don't make it follow are never checked, as in Wine. Results already
//!   written stay written, as they would before a fault.
//! - a matrix element FAudio would write outside the matrix because the speaker configuration has
//!   no LFE speaker (an emitter channel at azimuth 2PI, or X3DAUDIO_CALCULATE_REDIRECT_TO_LFE,
//!   into a format without one: FAudio indexes with LFSpeakerIdx -1, which on i386 writes before
//!   the matrix): skipped, reported as a deliberate difference (faked.rs, kind "differs").
//! - an azimuth that falls between no pair of speakers (NaN, from a NaN or infinite position):
//!   FAudio reads past its speaker table; the port skips that contribution, reported likewise.
//!
//! **What FAudio (and so Wine) leaves out**, which this port leaves out the same way:
//! InnerRadiusAngle is ignored (F3DAudio.c "TODO: Handle InnerRadiusAngle"), and
//! X3DAUDIO_CALCULATE_DELAY only zeroes the delays, and only for SPEAKER_STEREO ("DELAY not
//! implemented!"). Both are logged on first use (never silently).

use crate::guest;
use runtime::{Context, Memory};
use std::sync::atomic::{AtomicBool, Ordering};

// Wine: libs/faudio/include/F3DAudio.h (speaker positions and configurations)
pub const SPEAKER_FRONT_LEFT: u32 = 0x0000_0001;
pub const SPEAKER_FRONT_RIGHT: u32 = 0x0000_0002;
pub const SPEAKER_FRONT_CENTER: u32 = 0x0000_0004;
pub const SPEAKER_LOW_FREQUENCY: u32 = 0x0000_0008;
pub const SPEAKER_BACK_LEFT: u32 = 0x0000_0010;
pub const SPEAKER_BACK_RIGHT: u32 = 0x0000_0020;
pub const SPEAKER_FRONT_LEFT_OF_CENTER: u32 = 0x0000_0040;
pub const SPEAKER_FRONT_RIGHT_OF_CENTER: u32 = 0x0000_0080;
pub const SPEAKER_BACK_CENTER: u32 = 0x0000_0100;
pub const SPEAKER_SIDE_LEFT: u32 = 0x0000_0200;
pub const SPEAKER_SIDE_RIGHT: u32 = 0x0000_0400;

pub const SPEAKER_MONO: u32 = SPEAKER_FRONT_CENTER;
pub const SPEAKER_STEREO: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
pub const SPEAKER_2POINT1: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_LOW_FREQUENCY;
pub const SPEAKER_SURROUND: u32 =
    SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER | SPEAKER_BACK_CENTER;
pub const SPEAKER_QUAD: u32 =
    SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
pub const SPEAKER_4POINT1: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT;
pub const SPEAKER_5POINT1: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT;
pub const SPEAKER_7POINT1: u32 =
    SPEAKER_5POINT1 | SPEAKER_FRONT_LEFT_OF_CENTER | SPEAKER_FRONT_RIGHT_OF_CENTER;
pub const SPEAKER_5POINT1_SURROUND: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_SIDE_LEFT
    | SPEAKER_SIDE_RIGHT;
pub const SPEAKER_7POINT1_SURROUND: u32 = SPEAKER_5POINT1 | SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;

// x3daudio.h: 3.141592654f and 6.283185307f, the same f32s as these (tests::header_pi): games compare
// cone angles against X3DAUDIO_2PI exactly.
pub const X3DAUDIO_PI: f32 = std::f32::consts::PI;
pub const X3DAUDIO_2PI: f32 = std::f32::consts::TAU;

pub const X3DAUDIO_CALCULATE_MATRIX: u32 = 0x0000_0001;
pub const X3DAUDIO_CALCULATE_DELAY: u32 = 0x0000_0002;
pub const X3DAUDIO_CALCULATE_LPF_DIRECT: u32 = 0x0000_0004;
pub const X3DAUDIO_CALCULATE_LPF_REVERB: u32 = 0x0000_0008;
pub const X3DAUDIO_CALCULATE_REVERB: u32 = 0x0000_0010;
pub const X3DAUDIO_CALCULATE_DOPPLER: u32 = 0x0000_0020;
pub const X3DAUDIO_CALCULATE_EMITTER_ANGLE: u32 = 0x0000_0040;
pub const X3DAUDIO_CALCULATE_ZEROCENTER: u32 = 0x0001_0000;
pub const X3DAUDIO_CALCULATE_REDIRECT_TO_LFE: u32 = 0x0002_0000;

/// F3DAUDIO_HANDLE_BYTESIZE.
pub const X3DAUDIO_HANDLE_BYTESIZE: usize = 20;

// <float.h>, as F3DAudio.c uses them.
const FLT_EPSILON: f32 = f32::EPSILON;

/// The structures' pointer size: 4 on i386, 8 for the x64 exports. F3DAudio.h declares them
/// `#pragma pack(push, 1)`, so a pointer is 4 or 8 bytes with no padding either way.
#[derive(Clone, Copy)]
struct Abi {
    ptr: u32,
}
const I386: Abi = Abi { ptr: 4 };
const X64: Abi = Abi { ptr: 8 };

/// A guest access that failed: which one (for the log).
#[derive(Debug, PartialEq)]
struct Fault(&'static str);
type R<T> = Result<T, Fault>;

fn rd_u32(mem: &Memory, addr: u32, what: &'static str) -> R<u32> {
    let b = guest::bytes(mem, addr, 4).ok_or(Fault(what))?;
    let a: [u8; 4] = b.try_into().map_err(|_| Fault(what))?;
    Ok(u32::from_le_bytes(a))
}

fn rd_f32(mem: &Memory, addr: u32, what: &'static str) -> R<f32> {
    rd_u32(mem, addr, what).map(f32::from_bits)
}

/// A pointer field (4 or 8 bytes). Guest memory is below 4 GB, so an x64 pointer with any of
/// its high 32 bits set is not guest memory.
fn rd_ptr(mem: &Memory, abi: Abi, addr: u32, what: &'static str) -> R<u32> {
    let lo = rd_u32(mem, addr, what)?;
    if abi.ptr == 8 && rd_u32(mem, addr.wrapping_add(4), what)? != 0 {
        return Err(Fault(what));
    }
    Ok(lo)
}

/// A pointer field of the listener or emitter, as stored (4 or 8 bytes), checked only where
/// F3DAudioCalculate dereferences it: a pointer the call never follows (a curve whose flag
/// isn't set) never stops it, whatever its value, as in Wine's release build.
#[derive(Clone, Copy, PartialEq)]
struct GuestPtr(u64);

impl GuestPtr {
    fn is_null(self) -> bool {
        self.0 == 0
    }
    /// The guest address, for a dereference: one above 4 GB (an x64 pointer) isn't guest memory.
    fn addr(self, what: &'static str) -> R<u32> {
        u32::try_from(self.0).map_err(|_| Fault(what))
    }
}

fn rd_guest_ptr(mem: &Memory, abi: Abi, addr: u32, what: &'static str) -> R<GuestPtr> {
    let lo = u64::from(rd_u32(mem, addr, what)?);
    let hi = if abi.ptr == 8 {
        u64::from(rd_u32(mem, addr.wrapping_add(4), what)?)
    } else {
        0
    };
    Ok(GuestPtr(hi << 32 | lo))
}

fn wr_f32(mem: &mut Memory, addr: u32, v: f32, what: &'static str) -> R<()> {
    if guest::write_bytes(mem, addr, &v.to_bits().to_le_bytes()) {
        Ok(())
    } else {
        Err(Fault(what))
    }
}

/// A pointer the function dereferences unconditionally: NULL faults.
fn required(p: u32, what: &'static str) -> R<u32> {
    if p == 0 { Err(Fault(what)) } else { Ok(p) }
}

/// Log a feature FAudio (and Wine) doesn't implement, once per process.
fn note_once(flag: &AtomicBool, what: &str) {
    if !flag.swap(true, Ordering::Relaxed) {
        log::warn!(target: "x3daudio1_1", "{what} (as Wine's FAudio: not implemented there either)");
    }
}

/*************************************
 * F3DAudioInitialize Implementation *
 *************************************/

/// The F3DAUDIO_HANDLE contents: SPEAKERMASK [0], SPEAKERCOUNT [4], SPEAKER_LF_INDEX [8],
/// SPEEDOFSOUND [12], SPEEDOFSOUNDEPSILON [16].
// Wine: libs/faudio/src/F3DAudio.c F3DAudioInitialize8 (release: F3DAudioCheckInitParams's
// FAudio_asserts are compiled out, so its result is always PARAM_CHECK_OK)
fn initialize_handle(
    speaker_channel_mask: u32,
    speed_of_sound: f32,
) -> [u8; X3DAUDIO_HANDLE_BYTESIZE] {
    // "Convert" raw float to int, subtract epsilon value, convert back to float.
    let epsilon = f32::from_bits(speed_of_sound.to_bits().wrapping_sub(1));
    let lf_index: u32 = if speaker_channel_mask & SPEAKER_LOW_FREQUENCY != 0 {
        if speaker_channel_mask & SPEAKER_FRONT_CENTER != 0 {
            3
        } else {
            2
        }
    } else {
        0xFFFF_FFFF
    };
    let speaker_count = speaker_channel_mask.count_ones();
    let mut h = [0u8; X3DAUDIO_HANDLE_BYTESIZE];
    let fields = [
        speaker_channel_mask,
        speaker_count,
        lf_index,
        speed_of_sound.to_bits(),
        epsilon.to_bits(),
    ];
    for (dst, b) in h
        .iter_mut()
        .zip(fields.iter().flat_map(|v| v.to_le_bytes()))
    {
        *dst = b;
    }
    h
}

// Wine: libs/faudio/src/F3DAudio.c F3DAudioInitialize -> F3DAudioInitialize8
fn initialize(ctx: &mut Context, speaker_channel_mask: u32, speed_of_sound: f32, instance: u32) {
    let h = initialize_handle(speaker_channel_mask, speed_of_sound);
    if instance == 0 || !guest::write_bytes(&mut ctx.memory, instance, &h) {
        log::warn!(
            target: "x3daudio1_1",
            "X3DAudioInitialize: handle {instance:#x} isn't writable guest memory; nothing written (Windows would fault)"
        );
    }
}

/// X3DAudioInitialize (x3daudio1_1, i386: `_X3DAudioInitialize@12`, stdcall).
// Wine: dlls/xaudio2_7/x3daudio.c LEGACY_X3DAudioInitialize (X3DAUDIO1_VER <= 2: WINAPI, void)
// -> libs/faudio/src/F3DAudio.c F3DAudioInitialize
#[win32_derive::dllexport]
pub fn _X3DAudioInitialize_12(
    ctx: &mut Context,
    SpeakerChannelMask: u32,
    SpeedOfSound: f32,
    Instance: u32,
) {
    initialize(ctx, SpeakerChannelMask, SpeedOfSound, Instance)
}

/// X3DAudioInitialize (x3daudio1_1 on x64: the spec's -arch=!i386 name).
// Wine: dlls/x3daudio1_1/x3daudio1_1.spec X3DAudioInitialize -> LEGACY_X3DAudioInitialize
#[win32_derive::dllexport]
pub fn X3DAudioInitialize(
    ctx: &mut Context,
    SpeakerChannelMask: u32,
    SpeedOfSound: f32,
    Instance: u32,
) {
    initialize(ctx, SpeakerChannelMask, SpeedOfSound, Instance)
}

/************************************
 * F3DAudioCalculate Implementation *
 ************************************/

/* VECTOR UTILITIES */

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Vector {
    x: f32,
    y: f32,
    z: f32,
}

fn vec(x: f32, y: f32, z: f32) -> Vector {
    Vector { x, y, z }
}

// Wine: libs/faudio/src/F3DAudio.c VectorAdd/VectorSub/VectorScale/VectorCross/VectorLength/
// VectorDot (macros). VectorScale(u, s) expands to `u.x * s`: where FAudio passes an expression
// `a * b` as s, the product is `(u.x * a) * b`, which callers below spell out.
fn vector_add(u: Vector, v: Vector) -> Vector {
    vec(u.x + v.x, u.y + v.y, u.z + v.z)
}
fn vector_sub(u: Vector, v: Vector) -> Vector {
    vec(u.x - v.x, u.y - v.y, u.z - v.z)
}
fn vector_scale(u: Vector, s: f32) -> Vector {
    vec(u.x * s, u.y * s, u.z * s)
}
fn vector_cross(u: Vector, v: Vector) -> Vector {
    vec(
        (u.y * v.z) - (u.z * v.y),
        (u.z * v.x) - (u.x * v.z),
        (u.x * v.y) - (u.y * v.x),
    )
}
fn vector_length(v: Vector) -> f32 {
    ((v.x * v.x) + (v.y * v.y) + (v.z * v.z)).sqrt()
}
fn vector_dot(u: Vector, v: Vector) -> f32 {
    (u.x * v.x) + (u.y * v.y) + (u.z * v.z)
}

/// LERP(a, x, y): `((1.0f - a) * x + a * y)`.
fn lerp(a: f32, x: f32, y: f32) -> f32 {
    (1.0 - a) * x + a * y
}

/// FAudio_max: `(val1 > val2 ? val1 : val2)`.
fn faudio_max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// FAudio_clamp: `(val > max ? max : (val < min ? min : val))` (never panics, unlike
/// f32::clamp, on NaN or min > max: the bounds come from guest data).
fn faudio_clamp(val: f32, min: f32, max: f32) -> f32 {
    if val > max {
        max
    } else if val < min {
        min
    } else {
        val
    }
}

/* GUEST STRUCTURES (F3DAudio.h, #pragma pack(1)) */

fn rd_vector(mem: &Memory, addr: u32, what: &'static str) -> R<Vector> {
    Ok(vec(
        rd_f32(mem, addr, what)?,
        rd_f32(mem, addr.wrapping_add(4), what)?,
        rd_f32(mem, addr.wrapping_add(8), what)?,
    ))
}

/// F3DAUDIO_CONE: 8 floats.
#[derive(Clone, Copy)]
struct Cone {
    inner_angle: f32,
    outer_angle: f32,
    inner_volume: f32,
    outer_volume: f32,
}

fn rd_cone(mem: &Memory, addr: u32, what: &'static str) -> R<Cone> {
    // (InnerLPF, OuterLPF, InnerReverb, OuterReverb at 16..32 are read by nothing in
    // F3DAudioCalculate but its parameter check.)
    Ok(Cone {
        inner_angle: rd_f32(mem, addr, what)?,
        outer_angle: rd_f32(mem, addr.wrapping_add(4), what)?,
        inner_volume: rd_f32(mem, addr.wrapping_add(8), what)?,
        outer_volume: rd_f32(mem, addr.wrapping_add(12), what)?,
    })
}

/// F3DAUDIO_DISTANCE_CURVE: pPoints, PointCount; each F3DAUDIO_DISTANCE_CURVE_POINT is
/// { Distance, DSPSetting }. The points stay in guest memory, read as FAudio reads them.
#[derive(Clone, Copy)]
enum Curve {
    Guest {
        points: u32,
        count: u32,
    },
    /// F3DAudioCalculate's DEFAULT_POINTS curves: two points.
    Default([(f32, f32); 2]),
}

/// The F3DAUDIO_DISTANCE_CURVE at `p`, read where the calculation uses it; NULL is no curve.
fn rd_curve(mem: &Memory, abi: Abi, p: GuestPtr) -> R<Option<Curve>> {
    let what = "distance curve";
    if p.is_null() {
        return Ok(None);
    }
    let addr = p.addr(what)?;
    Ok(Some(Curve::Guest {
        points: rd_ptr(mem, abi, addr, what)?,
        count: rd_u32(mem, addr.wrapping_add(abi.ptr), what)?,
    }))
}

impl Curve {
    fn count(&self) -> u32 {
        match self {
            Curve::Guest { count, .. } => *count,
            Curve::Default(_) => 2,
        }
    }
    /// Point i's (Distance, DSPSetting). FAudio indexes without a bound (points[1] of a
    /// zero-point curve, in release); the guest's memory bounds it here.
    fn point(&self, mem: &Memory, i: u32) -> R<(f32, f32)> {
        match self {
            Curve::Guest { points, .. } => {
                let at = points.wrapping_add(i.wrapping_mul(8));
                Ok((
                    rd_f32(mem, at, "curve point")?,
                    rd_f32(mem, at.wrapping_add(4), "curve point")?,
                ))
            }
            Curve::Default(p) => p.get(i as usize).copied().ok_or(Fault("curve point")),
        }
    }
}

/// F3DAUDIO_LISTENER: OrientFront, OrientTop, Position, Velocity, pCone.
struct Listener {
    orient_front: Vector,
    orient_top: Vector,
    position: Vector,
    velocity: Vector,
    cone: GuestPtr,
}

fn rd_listener(mem: &Memory, abi: Abi, at: u32) -> R<Listener> {
    let w = "listener";
    Ok(Listener {
        orient_front: rd_vector(mem, at, w)?,
        orient_top: rd_vector(mem, at.wrapping_add(12), w)?,
        position: rd_vector(mem, at.wrapping_add(24), w)?,
        velocity: rd_vector(mem, at.wrapping_add(36), w)?,
        cone: rd_guest_ptr(mem, abi, at.wrapping_add(48), w)?,
    })
}

/// F3DAUDIO_EMITTER.
struct Emitter {
    cone: GuestPtr,
    orient_front: Vector,
    orient_top: Vector,
    position: Vector,
    velocity: Vector,
    inner_radius: f32,
    inner_radius_angle: f32,
    channel_count: u32,
    channel_radius: f32,
    channel_azimuths: GuestPtr,
    volume_curve: GuestPtr,
    lfe_curve: GuestPtr,
    lpf_direct_curve: GuestPtr,
    lpf_reverb_curve: GuestPtr,
    reverb_curve: GuestPtr,
    curve_distance_scaler: f32,
    doppler_scaler: f32,
}

fn rd_emitter(mem: &Memory, abi: Abi, at: u32) -> R<Emitter> {
    let w = "emitter";
    let p = abi.ptr;
    let f = |o: u32| rd_f32(mem, at.wrapping_add(o), w);
    // pChannelAzimuths, then the five curve pointers.
    let ptrs = p.wrapping_add(64);
    let curve = |k: u32| {
        rd_guest_ptr(
            mem,
            abi,
            at.wrapping_add(ptrs).wrapping_add(p.wrapping_mul(k)),
            w,
        )
    };
    let scalers = ptrs.wrapping_add(p.wrapping_mul(6));
    Ok(Emitter {
        cone: rd_guest_ptr(mem, abi, at, w)?,
        orient_front: rd_vector(mem, at.wrapping_add(p), w)?,
        orient_top: rd_vector(mem, at.wrapping_add(p).wrapping_add(12), w)?,
        position: rd_vector(mem, at.wrapping_add(p).wrapping_add(24), w)?,
        velocity: rd_vector(mem, at.wrapping_add(p).wrapping_add(36), w)?,
        inner_radius: f(p.wrapping_add(48))?,
        inner_radius_angle: f(p.wrapping_add(52))?,
        channel_count: rd_u32(mem, at.wrapping_add(p).wrapping_add(56), w)?,
        channel_radius: f(p.wrapping_add(60))?,
        channel_azimuths: rd_guest_ptr(mem, abi, at.wrapping_add(ptrs), w)?,
        volume_curve: curve(1)?,
        lfe_curve: curve(2)?,
        lpf_direct_curve: curve(3)?,
        lpf_reverb_curve: curve(4)?,
        reverb_curve: curve(5)?,
        curve_distance_scaler: f(scalers)?,
        doppler_scaler: f(scalers.wrapping_add(4))?,
    })
}

/// F3DAUDIO_DSP_SETTINGS field offsets: pMatrixCoefficients 0, pDelayTimes p,
/// SrcChannelCount 2p, DstChannelCount 2p+4, then ten floats.
struct DspOffsets {
    delay_times: u32,
    src_channel_count: u32,
    dst_channel_count: u32,
    lpf_direct: u32,
    lpf_reverb: u32,
    reverb_level: u32,
    doppler_factor: u32,
    emitter_to_listener_angle: u32,
    emitter_to_listener_distance: u32,
    emitter_velocity_component: u32,
    listener_velocity_component: u32,
}

fn dsp_offsets(abi: Abi, at: u32) -> DspOffsets {
    let f = at.wrapping_add(abi.ptr.wrapping_mul(2));
    let o = |k: u32| f.wrapping_add(k.wrapping_mul(4));
    DspOffsets {
        delay_times: at.wrapping_add(abi.ptr),
        src_channel_count: o(0),
        dst_channel_count: o(1),
        lpf_direct: o(2),
        lpf_reverb: o(3),
        reverb_level: o(4),
        doppler_factor: o(5),
        emitter_to_listener_angle: o(6),
        emitter_to_listener_distance: o(7),
        emitter_velocity_component: o(8),
        listener_velocity_component: o(9),
    }
}

/*
 * MATRIX CALCULATION
 */

/// The distance attenuation along a curve, or by the inverse distance law 1/d without one.
// Wine: libs/faudio/src/F3DAudio.c ComputeDistanceAttenuation
fn compute_distance_attenuation(
    mem: &Memory,
    normalized_distance: f32,
    curve: Option<Curve>,
) -> R<f32> {
    let Some(curve) = curve else {
        let mut res = 1.0f32;
        if normalized_distance >= 1.0 {
            res /= normalized_distance;
        }
        return Ok(res);
    };
    let n_points = curve.count();
    // Advance i up until normalizedDistance lies between points i-1 and i, or the last point.
    let mut i: u32 = 1;
    while i < n_points && normalized_distance >= curve.point(mem, i)?.0 {
        i = i.wrapping_add(1);
    }
    if i == n_points {
        // Beyond the last point: its value.
        Ok(curve.point(mem, n_points.wrapping_sub(1))?.1)
    } else {
        let (di, si) = curve.point(mem, i)?;
        let (dp, sp) = curve.point(mem, i.wrapping_sub(1))?;
        let alpha = (di - normalized_distance) / (di - dp);
        Ok(lerp(alpha, si, sp))
    }
}

/// CONE_NULL_DISTANCE_TOLERANCE: `1e-7`, a double, so FAudio compares in double.
const CONE_NULL_DISTANCE_TOLERANCE: f64 = 1e-7;

// Wine: libs/faudio/src/F3DAudio.c ComputeConeParameter
fn compute_cone_parameter(
    distance: f32,
    angle: f32,
    inner_angle: f32,
    outer_angle: f32,
    inner_param: f32,
    outer_param: f32,
) -> f32 {
    // "Set both cone angles to 0 or X3DAUDIO_2PI for omnidirectionality using only the outer or
    // inner values respectively."
    if inner_angle == 0.0 && outer_angle == 0.0 {
        return outer_param;
    }
    if inner_angle == X3DAUDIO_2PI && outer_angle == X3DAUDIO_2PI {
        return inner_param;
    }
    let half_inner_angle = inner_angle / 2.0;
    if f64::from(distance) <= CONE_NULL_DISTANCE_TOLERANCE || angle <= half_inner_angle {
        return inner_param;
    }
    let half_outer_angle = outer_angle / 2.0;
    if angle <= half_outer_angle {
        let alpha = (angle - half_inner_angle) / (half_outer_angle - half_inner_angle);
        return lerp(alpha, inner_param, outer_param);
    }
    outer_param
}

/// A speaker's azimuth (radians clockwise from the listener's front, in [0, 2PI)) and its row in
/// the matrix.
#[derive(Clone, Copy)]
struct SpeakerInfo {
    azimuth: f32,
    matrix_idx: u32,
}

struct ConfigInfo {
    config_mask: u32,
    /// In increasing azimuth order; LF speakers aren't listed (lf_speaker_idx).
    speakers: &'static [SpeakerInfo],
    lf_speaker_idx: i32,
}

// Wine: libs/faudio/src/F3DAudio.c SPEAKER_AZIMUTH_* (each `(F3DAUDIO_PI * k / d)`, evaluated
// left to right in f32)
const SPEAKER_AZIMUTH_CENTER: f32 = 0.0;
const SPEAKER_AZIMUTH_FRONT_RIGHT_OF_CENTER: f32 = X3DAUDIO_PI * 1.0 / 8.0;
const SPEAKER_AZIMUTH_FRONT_RIGHT: f32 = X3DAUDIO_PI * 1.0 / 4.0;
const SPEAKER_AZIMUTH_SIDE_RIGHT: f32 = X3DAUDIO_PI * 1.0 / 2.0;
const SPEAKER_AZIMUTH_BACK_RIGHT: f32 = X3DAUDIO_PI * 3.0 / 4.0;
const SPEAKER_AZIMUTH_BACK_CENTER: f32 = X3DAUDIO_PI;
const SPEAKER_AZIMUTH_BACK_LEFT: f32 = X3DAUDIO_PI * 5.0 / 4.0;
const SPEAKER_AZIMUTH_SIDE_LEFT: f32 = X3DAUDIO_PI * 3.0 / 2.0;
const SPEAKER_AZIMUTH_FRONT_LEFT: f32 = X3DAUDIO_PI * 7.0 / 4.0;
const SPEAKER_AZIMUTH_FRONT_LEFT_OF_CENTER: f32 = X3DAUDIO_PI * 15.0 / 8.0;

const fn sp(azimuth: f32, matrix_idx: u32) -> SpeakerInfo {
    SpeakerInfo {
        azimuth,
        matrix_idx,
    }
}

// Wine: libs/faudio/src/F3DAudio.c k*ConfigSpeakers. (SPEAKER_STEREO's speakers are at the
// sides, as FAudio found X3DAudio's results to be.)
const MONO_SPEAKERS: &[SpeakerInfo] = &[sp(SPEAKER_AZIMUTH_CENTER, 0)];
const STEREO_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_SIDE_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_SIDE_LEFT, 0),
];
const TWO_POINT1_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_SIDE_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_SIDE_LEFT, 0),
];
const SURROUND_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_CENTER, 2),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_BACK_CENTER, 3),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];
const QUAD_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_BACK_RIGHT, 3),
    sp(SPEAKER_AZIMUTH_BACK_LEFT, 2),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];
const FOUR_POINT1_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_BACK_RIGHT, 4),
    sp(SPEAKER_AZIMUTH_BACK_LEFT, 3),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];
const FIVE_POINT1_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_CENTER, 2),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_BACK_RIGHT, 5),
    sp(SPEAKER_AZIMUTH_BACK_LEFT, 4),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];
const SEVEN_POINT1_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_CENTER, 2),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT_OF_CENTER, 7),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_BACK_RIGHT, 5),
    sp(SPEAKER_AZIMUTH_BACK_LEFT, 4),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT_OF_CENTER, 6),
];
const FIVE_POINT1_SURROUND_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_CENTER, 2),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_SIDE_RIGHT, 5),
    sp(SPEAKER_AZIMUTH_SIDE_LEFT, 4),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];
const SEVEN_POINT1_SURROUND_SPEAKERS: &[SpeakerInfo] = &[
    sp(SPEAKER_AZIMUTH_CENTER, 2),
    sp(SPEAKER_AZIMUTH_FRONT_RIGHT, 1),
    sp(SPEAKER_AZIMUTH_SIDE_RIGHT, 7),
    sp(SPEAKER_AZIMUTH_BACK_RIGHT, 5),
    sp(SPEAKER_AZIMUTH_BACK_LEFT, 4),
    sp(SPEAKER_AZIMUTH_SIDE_LEFT, 6),
    sp(SPEAKER_AZIMUTH_FRONT_LEFT, 0),
];

// Wine: libs/faudio/src/F3DAudio.c kSpeakersConfigInfo
const SPEAKERS_CONFIG_INFO: &[ConfigInfo] = &[
    ConfigInfo {
        config_mask: SPEAKER_MONO,
        speakers: MONO_SPEAKERS,
        lf_speaker_idx: -1,
    },
    ConfigInfo {
        config_mask: SPEAKER_STEREO,
        speakers: STEREO_SPEAKERS,
        lf_speaker_idx: -1,
    },
    ConfigInfo {
        config_mask: SPEAKER_2POINT1,
        speakers: TWO_POINT1_SPEAKERS,
        lf_speaker_idx: 2,
    },
    ConfigInfo {
        config_mask: SPEAKER_SURROUND,
        speakers: SURROUND_SPEAKERS,
        lf_speaker_idx: -1,
    },
    ConfigInfo {
        config_mask: SPEAKER_QUAD,
        speakers: QUAD_SPEAKERS,
        lf_speaker_idx: -1,
    },
    ConfigInfo {
        config_mask: SPEAKER_4POINT1,
        speakers: FOUR_POINT1_SPEAKERS,
        lf_speaker_idx: 2,
    },
    ConfigInfo {
        config_mask: SPEAKER_5POINT1,
        speakers: FIVE_POINT1_SPEAKERS,
        lf_speaker_idx: 3,
    },
    ConfigInfo {
        config_mask: SPEAKER_7POINT1,
        speakers: SEVEN_POINT1_SPEAKERS,
        lf_speaker_idx: 3,
    },
    ConfigInfo {
        config_mask: SPEAKER_5POINT1_SURROUND,
        speakers: FIVE_POINT1_SURROUND_SPEAKERS,
        lf_speaker_idx: 3,
    },
    ConfigInfo {
        config_mask: SPEAKER_7POINT1_SURROUND,
        speakers: SEVEN_POINT1_SURROUND_SPEAKERS,
        lf_speaker_idx: 3,
    },
];

// Wine: libs/faudio/src/F3DAudio.c GetConfigInfo (NULL, after a compiled-out assert, for a mask
// that isn't one of the ten)
fn get_config_info(speaker_config_mask: u32) -> Option<&'static ConfigInfo> {
    SPEAKERS_CONFIG_INFO
        .iter()
        .find(|c| c.config_mask == speaker_config_mask)
}

/// The two speakers (by azimuth, relative to the listener) between which the emitter lies.
/// None where FAudio would read past the table: an azimuth no pair encloses (NaN).
// Wine: libs/faudio/src/F3DAudio.c FindSpeakerAzimuths
fn find_speaker_azimuths(
    config: &ConfigInfo,
    emitter_azimuth: f32,
    skip_center: bool,
) -> Option<(SpeakerInfo, SpeakerInfo)> {
    let n = config.speakers.len();
    let az = |k: usize| config.speakers.get(k).map_or(0.0, |s| s.azimuth);
    let (mut i, mut nexti) = (0usize, 0usize);
    let (mut a0, mut a1) = (0.0f32, 0.0f32);
    while i < n {
        a0 = az(i);
        nexti = if i.wrapping_add(1) >= n {
            0
        } else {
            i.wrapping_add(1)
        };
        a1 = az(nexti);
        let hit = if a0 < a1 {
            emitter_azimuth >= a0 && emitter_azimuth < a1
        } else {
            // A pair enclosing the 0 == 2PI singularity (quad's front left at 7PI/4 and front
            // right at PI/4).
            emitter_azimuth >= a0 || emitter_azimuth < a1
        };
        if hit {
            break;
        }
        i = i.wrapping_add(1);
    }
    // skipCenter: replace a center speaker (azimuth 0) with the previous or next one.
    if skip_center {
        if a0 == 0.0 {
            i = if i == 0 {
                n.wrapping_sub(1)
            } else {
                i.wrapping_sub(1)
            };
        } else if a1 == 0.0 {
            nexti = nexti.wrapping_add(1);
            if nexti >= n {
                nexti = nexti.wrapping_sub(n);
            }
        }
    }
    Some((*config.speakers.get(i)?, *config.speakers.get(nexti)?))
}

/// DIFFUSION_SPEAKERS_ALL, _MATCHING, _OPPOSITE: the energy for all speakers, the two closest
/// to the emitter, and the two opposite it.
struct DiffusionFactors {
    all: f32,
    matching: f32,
    opposite: f32,
}

// Wine: libs/faudio/src/F3DAudio.c ComputeInnerRadiusDiffusionFactors
fn compute_inner_radius_diffusion_factors(
    radial_distance: f32,
    inner_radius: f32,
) -> DiffusionFactors {
    #[allow(clippy::approx_constant)] // FAudio's literal, not 1/sqrt(2) (0.70710677): kept bit-exact
    const DIFFUSION_LERP_MIDPOINT_VALUE: f32 = 0.707107;
    const DIFFUSION_DISTANCE_MINIMUM_INNER_RADIUS: f32 = 4e-7;
    const DIFFUSION_DISTANCE_EQUAL_ENERGY: f32 = 1e-7;
    let actual_inner_radius = faudio_max(inner_radius, DIFFUSION_DISTANCE_MINIMUM_INNER_RADIUS);
    let normalized_radial_dist = radial_distance / actual_inner_radius;
    let (a, ms, os);
    if radial_distance <= DIFFUSION_DISTANCE_EQUAL_ENERGY {
        a = 1.0;
        ms = 0.0;
        os = 0.0;
    } else if normalized_radial_dist <= 0.5 {
        a = 1.0 - 2.0 * normalized_radial_dist;
        ms = lerp(
            2.0 * normalized_radial_dist,
            0.0,
            DIFFUSION_LERP_MIDPOINT_VALUE,
        );
        os = 1.0 - a - ms;
    } else if normalized_radial_dist <= 1.0 {
        a = 0.0;
        ms = lerp(
            2.0 * (normalized_radial_dist - 0.5),
            DIFFUSION_LERP_MIDPOINT_VALUE,
            1.0,
        );
        os = 1.0 - a - ms;
    } else {
        a = 0.0;
        ms = 1.0;
        os = 0.0;
    }
    DiffusionFactors {
        all: a,
        matching: ms,
        opposite: os,
    }
}

/// The listener's left-handed basis: front, right, top.
struct Basis {
    front: Vector,
    right: Vector,
    top: Vector,
}

/// The guest's matrix (pMatrixCoefficients): element k at matrix + 4k, with FAudio's 32-bit
/// index arithmetic (wrapping, as i386 pointer arithmetic does).
#[derive(Clone, Copy)]
struct Matrix(u32);

impl Matrix {
    fn at(self, index: u32) -> u32 {
        self.0.wrapping_add(index.wrapping_mul(4))
    }
    fn add(self, mem: &mut Memory, index: u32, v: f32) -> R<()> {
        let at = self.at(index);
        let old = rd_f32(mem, at, "matrix coefficients")?;
        wr_f32(mem, at, old + v, "matrix coefficients")
    }
    fn set(self, mem: &mut Memory, index: u32, v: f32) -> R<()> {
        wr_f32(mem, self.at(index), v, "matrix coefficients")
    }
}

/// An LFE row FAudio would index with LFSpeakerIdx -1 (a format without an LFE speaker): on
/// i386 that writes before the matrix. Skipped, and reported.
fn lfe_row(config: &ConfigInfo) -> Option<u32> {
    if config.lf_speaker_idx < 0 {
        crate::faked::faked!(
            kind: "differs",
            "x3daudio1_1",
            "X3DAudioCalculate: LFE coefficient for a speaker format without an LFE speaker skipped (FAudio writes it before the matrix)"
        );
        return None;
    }
    Some(config.lf_speaker_idx as u32)
}

/// One column of the matrix: the coefficients of one emitter channel.
// Wine: libs/faudio/src/F3DAudio.c ComputeEmitterChannelCoefficients
#[allow(clippy::too_many_arguments)]
fn compute_emitter_channel_coefficients(
    mem: &mut Memory,
    cur_config: &ConfigInfo,
    listener_basis: &Basis,
    inner_radius: f32,
    channel_position: Vector,
    attenuation: f32,
    lfe_attenuation: f32,
    flags: u32,
    current_channel: u32,
    num_src_channels: u32,
    matrix: Matrix,
) -> R<()> {
    let skip_center = flags & X3DAUDIO_CALCULATE_ZEROCENTER != 0;
    let idx = |speaker: u32| {
        speaker
            .wrapping_mul(num_src_channels)
            .wrapping_add(current_channel)
    };
    let num_non_lf_speakers = cur_config.speakers.len() as u32;

    // The elevation against the listener's top; the projection on the front-right plane, and
    // its length, the radial distance.
    let elevation = vector_dot(listener_basis.top, channel_position);
    let proj_top_vec = vector_scale(listener_basis.top, elevation);
    let proj_plane = vector_sub(channel_position, proj_top_vec);
    let radial_distance = vector_length(proj_plane);

    let diffusion = compute_inner_radius_diffusion_factors(radial_distance, inner_radius);

    // DIFFUSION_SPEAKERS_ALL: to all speakers equally.
    if diffusion.all > 0.0 {
        let mut n_channels_to_diffuse_to = num_non_lf_speakers;
        let total_energy = diffusion.all * attenuation;
        let mut center_channel_idx = u32::MAX;
        if skip_center {
            n_channels_to_diffuse_to = n_channels_to_diffuse_to.wrapping_sub(1);
            // (FAudio asserts that speakers[0] is the center; the release build takes
            // speakers[0]'s row whatever it is.)
            center_channel_idx = cur_config
                .speakers
                .first()
                .map_or(u32::MAX, |s| s.matrix_idx);
        }
        let energy_per_channel = total_energy / n_channels_to_diffuse_to as f32;
        for s in cur_config.speakers {
            if skip_center && s.matrix_idx == center_channel_idx {
                continue;
            }
            matrix.add(mem, idx(s.matrix_idx), energy_per_channel)?;
        }
    }

    // DIFFUSION_SPEAKERS_MATCHING: to the two speakers closest (by azimuth) to the emitter.
    if diffusion.matching > 0.0 {
        let total_energy = diffusion.matching * attenuation;
        let x = vector_dot(listener_basis.front, proj_plane);
        let y = vector_dot(listener_basis.right, proj_plane);
        // atan2 returns [-PI, PI], but we want [0, 2PI].
        let mut emitter_azimuth = y.atan2(x);
        if emitter_azimuth < 0.0 {
            emitter_azimuth += X3DAUDIO_2PI;
        }
        pan_between(
            mem,
            cur_config,
            emitter_azimuth,
            skip_center,
            total_energy,
            matrix,
            idx,
        )?;
    }

    // DIFFUSION_SPEAKERS_OPPOSITE: to the two speakers closest to the emitter's azimuth + PI.
    if diffusion.opposite > 0.0 {
        let total_energy = diffusion.opposite * attenuation;
        let x = vector_dot(listener_basis.front, proj_plane);
        let y = vector_dot(listener_basis.right, proj_plane);
        let mut emitter_azimuth = y.atan2(x);
        emitter_azimuth += X3DAUDIO_PI;
        // Normalize to [0; 2PI).
        if emitter_azimuth < 0.0 {
            emitter_azimuth += X3DAUDIO_2PI;
        } else if emitter_azimuth > X3DAUDIO_2PI {
            emitter_azimuth -= X3DAUDIO_2PI;
        }
        pan_between(
            mem,
            cur_config,
            emitter_azimuth,
            skip_center,
            total_energy,
            matrix,
            idx,
        )?;
    }

    if flags & X3DAUDIO_CALCULATE_REDIRECT_TO_LFE != 0 {
        if let Some(row) = lfe_row(cur_config) {
            matrix.add(mem, idx(row), lfe_attenuation / num_src_channels as f32)?;
        }
    }
    Ok(())
}

/// The MATCHING and OPPOSITE cases' shared tail: find the speaker pair, then give each a linear
/// share of the energy by angular distance.
// Wine: libs/faudio/src/F3DAudio.c ComputeEmitterChannelCoefficients (the code after each
// FindSpeakerAzimuths call)
fn pan_between(
    mem: &mut Memory,
    cur_config: &ConfigInfo,
    mut emitter_azimuth: f32,
    skip_center: bool,
    total_energy: f32,
    matrix: Matrix,
    idx: impl Fn(u32) -> u32,
) -> R<()> {
    let Some((info0, info1)) = find_speaker_azimuths(cur_config, emitter_azimuth, skip_center)
    else {
        crate::faked::faked!(
            kind: "differs",
            "x3daudio1_1",
            "X3DAudioCalculate: emitter azimuth between no speakers (NaN position) skipped (FAudio reads past its speaker table)"
        );
        return Ok(());
    };
    let a0_raw = info0.azimuth;
    let a1 = info1.azimuth;
    let mut a0 = a0_raw;
    // The singularity at 0 == 2PI: a well-ordered interval.
    if a0 > a1 {
        if emitter_azimuth >= a0 {
            emitter_azimuth -= X3DAUDIO_2PI;
        }
        a0 -= X3DAUDIO_2PI;
    }
    let val = (emitter_azimuth - a0) / (a1 - a0);
    matrix.add(mem, idx(info0.matrix_idx), (1.0 - val) * total_energy)?;
    matrix.add(mem, idx(info1.matrix_idx), val * total_energy)?;
    Ok(())
}

static INNER_RADIUS_ANGLE_NOTED: AtomicBool = AtomicBool::new(false);

/// The output matrix: distance attenuation, cones, then each emitter channel's coefficients.
// Wine: libs/faudio/src/F3DAudio.c CalculateMatrix
#[allow(clippy::too_many_arguments)]
fn calculate_matrix(
    mem: &mut Memory,
    channel_mask: u32,
    flags: u32,
    listener: &Listener,
    emitter: &Emitter,
    src_channel_count: u32,
    dst_channel_count: u32,
    emitter_to_listener: Vector,
    e_to_l_distance: f32,
    normalized_distance: f32,
    matrix: Matrix,
    abi: Abi,
) -> R<()> {
    let cur_config = get_config_info(channel_mask);
    let mut attenuation = compute_distance_attenuation(
        mem,
        normalized_distance,
        rd_curve(mem, abi, emitter.volume_curve)?,
    )?;
    let mut lfe_attenuation = compute_distance_attenuation(
        mem,
        normalized_distance,
        rd_curve(mem, abi, emitter.lfe_curve)?,
    )?;

    if emitter.inner_radius_angle != 0.0 {
        note_once(
            &INNER_RADIUS_ANGLE_NOTED,
            "X3DAudioCalculate: emitter InnerRadiusAngle ignored",
        );
    }

    // (For both cones the angle may be NaN at distance 0; ComputeConeParameter checks that.)
    if !listener.cone.is_null() {
        let cone = rd_cone(mem, listener.cone.addr("listener cone")?, "listener cone")?;
        // Negated (FAudio: "because we need listenerToEmitter in this case"), so the angle is
        // never above half the inner angle and the listener cone always gives InnerVolume
        // unless it is omnidirectional: FAudio's behaviour, kept.
        let angle =
            -(vector_dot(listener.orient_front, emitter_to_listener) / e_to_l_distance).acos();
        let listener_cone_param = compute_cone_parameter(
            e_to_l_distance,
            angle,
            cone.inner_angle,
            cone.outer_angle,
            cone.inner_volume,
            cone.outer_volume,
        );
        attenuation *= listener_cone_param;
        lfe_attenuation *= listener_cone_param;
    }

    if !emitter.cone.is_null() && emitter.channel_count == 1 {
        let cone = rd_cone(mem, emitter.cone.addr("emitter cone")?, "emitter cone")?;
        let angle =
            (vector_dot(emitter.orient_front, emitter_to_listener) / e_to_l_distance).acos();
        let emitter_cone_param = compute_cone_parameter(
            e_to_l_distance,
            angle,
            cone.inner_angle,
            cone.outer_angle,
            cone.inner_volume,
            cone.outer_volume,
        );
        attenuation *= emitter_cone_param;
    }

    // FAudio_zero(MatrixCoefficients, sizeof(float) * SrcChannelCount * DstChannelCount): a
    // size_t product, 32 bits (wrapping) on i386.
    let bytes = 4u64
        .wrapping_mul(u64::from(src_channel_count))
        .wrapping_mul(u64::from(dst_channel_count));
    let bytes = if abi.ptr == 4 {
        bytes & 0xFFFF_FFFF
    } else {
        bytes
    };
    let len = usize::try_from(bytes).map_err(|_| Fault("matrix coefficients"))?;
    if len > 0 {
        guest::bytes_mut(mem, matrix.0, len)
            .ok_or(Fault("matrix coefficients"))?
            .fill(0);
    }

    if dst_channel_count == 1 {
        // SPEAKER_MONO: no energy diffusion; every channel but an LFE (azimuth 2PI) gets the
        // attenuation.
        let mut iec: u32 = 0;
        while iec < emitter.channel_count {
            let mut cur_em_azimuth = 0.0f32;
            if !emitter.channel_azimuths.is_null() {
                cur_em_azimuth = rd_f32(
                    mem,
                    emitter
                        .channel_azimuths
                        .addr("channel azimuths")?
                        .wrapping_add(iec.wrapping_mul(4)),
                    "channel azimuths",
                )?;
            }
            if cur_em_azimuth != X3DAUDIO_2PI {
                matrix.set(mem, iec, attenuation)?;
            }
            iec = iec.wrapping_add(1);
        }
    } else if let Some(cur_config) = cur_config {
        let listener_to_emitter = vector_scale(emitter_to_listener, -1.0);
        // The coordinate system is left-handed.
        let listener_basis = Basis {
            front: listener.orient_front,
            right: vector_cross(listener.orient_top, listener.orient_front),
            top: listener.orient_top,
        };
        if emitter.channel_count == 1 {
            // A mono emitter ignores its azimuths, radius and orientation, even if set.
            compute_emitter_channel_coefficients(
                mem,
                cur_config,
                &listener_basis,
                emitter.inner_radius,
                listener_to_emitter,
                attenuation,
                lfe_attenuation,
                flags,
                0,
                1,
                matrix,
            )?;
        } else {
            let emitter_right = vector_cross(emitter.orient_top, emitter.orient_front);
            let mut iec: u32 = 0;
            while iec < emitter.channel_count {
                // (Multi-channel emitters dereference pChannelAzimuths unconditionally.)
                let em_ch_azimuth = rd_f32(
                    mem,
                    required(
                        emitter.channel_azimuths.addr("channel azimuths")?,
                        "channel azimuths",
                    )?
                    .wrapping_add(iec.wrapping_mul(4)),
                    "channel azimuths",
                )?;
                if em_ch_azimuth == X3DAUDIO_2PI {
                    // An LFE channel.
                    if let Some(row) = lfe_row(cur_config) {
                        matrix.set(
                            mem,
                            row.wrapping_mul(emitter.channel_count).wrapping_add(iec),
                            lfe_attenuation,
                        )?;
                    }
                } else {
                    // The channel relative to the emitter, then translated. VectorScale's
                    // expansion: (OrientFront.x * ChannelRadius) * cosf(azimuth).
                    let r = emitter.channel_radius;
                    let (c, s) = (em_ch_azimuth.cos(), em_ch_azimuth.sin());
                    let f = emitter.orient_front;
                    let rt = emitter_right;
                    let emitter_base_to_channel = vector_add(
                        vec(f.x * r * c, f.y * r * c, f.z * r * c),
                        vec(rt.x * r * s, rt.y * r * s, rt.z * r * s),
                    );
                    let listener_to_em_channel =
                        vector_add(listener_to_emitter, emitter_base_to_channel);
                    compute_emitter_channel_coefficients(
                        mem,
                        cur_config,
                        &listener_basis,
                        emitter.inner_radius,
                        listener_to_em_channel,
                        attenuation,
                        lfe_attenuation,
                        flags,
                        iec,
                        emitter.channel_count,
                        matrix,
                    )?;
                }
                iec = iec.wrapping_add(1);
            }
        }
    }
    // (No config for the mask: the matrix stays zeroed, after FAudio's compiled-out assert.)
    Ok(())
}

/*
 * OTHER CALCULATIONS
 */

struct Doppler {
    listener_velocity_component: f32,
    emitter_velocity_component: f32,
    doppler_factor: f32,
}

/// The pitch scalar, from the Web Audio specification's algorithm (FAudio: "-Chad").
// Wine: libs/faudio/src/F3DAudio.c CalculateDoppler
fn calculate_doppler(
    speed_of_sound: f32,
    speed_of_sound_epsilon: f32,
    listener: &Listener,
    emitter: &Emitter,
    emitter_to_listener: Vector,
    e_to_l_distance: f32,
) -> Doppler {
    let mut doppler_factor = 1.0f32;
    if e_to_l_distance > FLT_EPSILON {
        let listener_velocity_component =
            vector_dot(emitter_to_listener, listener.velocity) / e_to_l_distance;
        let emitter_velocity_component =
            vector_dot(emitter_to_listener, emitter.velocity) / e_to_l_distance;
        if emitter.doppler_scaler > 0.0 {
            let scaled_listener = listener_velocity_component * emitter.doppler_scaler;
            let scaled_emitter = emitter_velocity_component * emitter.doppler_scaler;
            doppler_factor = (speed_of_sound
                - faudio_clamp(
                    scaled_listener,
                    -speed_of_sound_epsilon,
                    speed_of_sound_epsilon,
                ))
                / (speed_of_sound
                    - faudio_clamp(
                        scaled_emitter,
                        -speed_of_sound_epsilon,
                        speed_of_sound_epsilon,
                    ));
            // Limit the pitch shifting to 2 octaves up and 1 octave down.
            doppler_factor = faudio_clamp(doppler_factor, 0.5, 4.0);
        }
        Doppler {
            listener_velocity_component,
            emitter_velocity_component,
            doppler_factor,
        }
    } else {
        Doppler {
            listener_velocity_component: 0.0,
            emitter_velocity_component: 0.0,
            doppler_factor,
        }
    }
}

static DELAY_NOTED: AtomicBool = AtomicBool::new(false);

// Wine: libs/faudio/src/F3DAudio.c F3DAudioCalculate (DEFAULT_POINTS)
const LPF_DIRECT_DEFAULT: Curve = Curve::Default([(0.0, 1.0), (1.0, 0.75)]);
const LPF_REVERB_DEFAULT: Curve = Curve::Default([(0.0, 0.75), (1.0, 0.75)]);
const REVERB_DEFAULT: Curve = Curve::Default([(0.0, 1.0), (1.0, 0.0)]);

// Wine: libs/faudio/src/F3DAudio.c F3DAudioCalculate (F3DAudioCheckCalculateParams' asserts
// compiled out in Wine's -DNDEBUG build)
fn calculate(
    mem: &mut Memory,
    abi: Abi,
    instance: u32,
    listener: u32,
    emitter: u32,
    flags: u32,
    dsp: u32,
) -> R<()> {
    // The handle: SPEAKERMASK [0], SPEEDOFSOUND [12], SPEEDOFSOUNDEPSILON [16].
    let instance = required(instance, "handle")?;
    let speaker_mask = rd_u32(mem, instance, "handle")?;
    let speed_of_sound = rd_f32(mem, instance.wrapping_add(12), "handle")?;
    let speed_of_sound_epsilon = rd_f32(mem, instance.wrapping_add(16), "handle")?;
    let listener = rd_listener(mem, abi, required(listener, "listener")?)?;
    let emitter = rd_emitter(mem, abi, required(emitter, "emitter")?)?;
    let dsp = required(dsp, "DSP settings")?;
    let o = dsp_offsets(abi, dsp);

    // For XACT, this calculates "Distance".
    let emitter_to_listener = vector_sub(listener.position, emitter.position);
    let e_to_l_distance = vector_length(emitter_to_listener);
    wr_f32(
        mem,
        o.emitter_to_listener_distance,
        e_to_l_distance,
        "DSP settings",
    )?;

    // Used by MATRIX, LPF and REVERB.
    let normalized_distance = e_to_l_distance / emitter.curve_distance_scaler;

    if flags & X3DAUDIO_CALCULATE_MATRIX != 0 {
        let matrix = required(
            rd_ptr(mem, abi, dsp, "DSP settings")?,
            "matrix coefficients",
        )?;
        let src = rd_u32(mem, o.src_channel_count, "DSP settings")?;
        let dst = rd_u32(mem, o.dst_channel_count, "DSP settings")?;
        calculate_matrix(
            mem,
            speaker_mask,
            flags,
            &listener,
            &emitter,
            src,
            dst,
            emitter_to_listener,
            e_to_l_distance,
            normalized_distance,
            Matrix(matrix),
            abi,
        )?;
    }

    if flags & X3DAUDIO_CALCULATE_LPF_DIRECT != 0 {
        let curve = rd_curve(mem, abi, emitter.lpf_direct_curve)?.unwrap_or(LPF_DIRECT_DEFAULT);
        let v = compute_distance_attenuation(mem, normalized_distance, Some(curve))?;
        wr_f32(mem, o.lpf_direct, v, "DSP settings")?;
    }
    if flags & X3DAUDIO_CALCULATE_LPF_REVERB != 0 {
        let curve = rd_curve(mem, abi, emitter.lpf_reverb_curve)?.unwrap_or(LPF_REVERB_DEFAULT);
        let v = compute_distance_attenuation(mem, normalized_distance, Some(curve))?;
        wr_f32(mem, o.lpf_reverb, v, "DSP settings")?;
    }
    if flags & X3DAUDIO_CALCULATE_REVERB != 0 {
        let curve = rd_curve(mem, abi, emitter.reverb_curve)?.unwrap_or(REVERB_DEFAULT);
        let v = compute_distance_attenuation(mem, normalized_distance, Some(curve))?;
        wr_f32(mem, o.reverb_level, v, "DSP settings")?;
    }

    // For XACT, this calculates "DopplerPitchScalar".
    if flags & X3DAUDIO_CALCULATE_DOPPLER != 0 {
        let d = calculate_doppler(
            speed_of_sound,
            speed_of_sound_epsilon,
            &listener,
            &emitter,
            emitter_to_listener,
            e_to_l_distance,
        );
        wr_f32(
            mem,
            o.listener_velocity_component,
            d.listener_velocity_component,
            "DSP settings",
        )?;
        wr_f32(
            mem,
            o.emitter_velocity_component,
            d.emitter_velocity_component,
            "DSP settings",
        )?;
        wr_f32(mem, o.doppler_factor, d.doppler_factor, "DSP settings")?;
    }

    // For XACT, this calculates "OrientationAngle".
    if flags & X3DAUDIO_CALCULATE_EMITTER_ANGLE != 0 {
        // Below FLT_EPSILON the emitter angle is considered to be PI/2.
        let angle = if e_to_l_distance < FLT_EPSILON {
            X3DAUDIO_PI / 2.0
        } else {
            let dp = vector_dot(emitter_to_listener, emitter.orient_front) / e_to_l_distance;
            dp.acos()
        };
        wr_f32(mem, o.emitter_to_listener_angle, angle, "DSP settings")?;
    }

    // FAudio leaves DELAY unimplemented: zeroes for stereo, nothing otherwise.
    if flags & X3DAUDIO_CALCULATE_DELAY != 0 {
        note_once(
            &DELAY_NOTED,
            "X3DAudioCalculate: X3DAUDIO_CALCULATE_DELAY not computed",
        );
        if speaker_mask == SPEAKER_STEREO {
            let delays = rd_ptr(mem, abi, o.delay_times, "DSP settings")?;
            let delays = required(delays, "delay times")?;
            let dst = rd_u32(mem, o.dst_channel_count, "DSP settings")?;
            let mut i: u32 = 0;
            while i < dst {
                wr_f32(
                    mem,
                    delays.wrapping_add(i.wrapping_mul(4)),
                    0.0,
                    "delay times",
                )?;
                i = i.wrapping_add(1);
            }
        }
    }
    Ok(())
}

fn calculate_logged(
    ctx: &mut Context,
    abi: Abi,
    instance: u32,
    listener: u32,
    emitter: u32,
    flags: u32,
    dsp: u32,
) {
    if let Err(Fault(what)) = calculate(
        &mut ctx.memory,
        abi,
        instance,
        listener,
        emitter,
        flags,
        dsp,
    ) {
        log::warn!(
            target: "x3daudio1_1",
            "X3DAudioCalculate(handle {instance:#x}, listener {listener:#x}, emitter {emitter:#x}, flags {flags:#x}, dsp {dsp:#x}): {what} isn't guest memory; stopped there (Windows would fault)"
        );
    }
}

/// X3DAudioCalculate (x3daudio1_1, i386: `_X3DAudioCalculate@20`, stdcall).
// Wine: dlls/xaudio2_7/x3daudio.c LEGACY_X3DAudioCalculate (X3DAUDIO1_VER <= 2: WINAPI, void)
// -> libs/faudio/src/F3DAudio.c F3DAudioCalculate
#[win32_derive::dllexport]
pub fn _X3DAudioCalculate_20(
    ctx: &mut Context,
    Instance: u32,
    pListener: u32,
    pEmitter: u32,
    Flags: u32,
    pDSPSettings: u32,
) {
    calculate_logged(
        ctx,
        I386,
        Instance,
        pListener,
        pEmitter,
        Flags,
        pDSPSettings,
    )
}

/// X3DAudioCalculate (x3daudio1_1 on x64: the spec's -arch=!i386 name; 8-byte pointers in the
/// packed structures).
// Wine: dlls/x3daudio1_1/x3daudio1_1.spec X3DAudioCalculate -> LEGACY_X3DAudioCalculate
#[win32_derive::dllexport]
pub fn X3DAudioCalculate(
    ctx: &mut Context,
    Instance: u32,
    pListener: u32,
    pEmitter: u32,
    Flags: u32,
    pDSPSettings: u32,
) {
    // (A 64-bit program's code runs in long mode; a 32-bit one never imports this name.)
    let abi = if ctx.cpu.long_mode() { X64 } else { I386 };
    calculate_logged(ctx, abi, Instance, pListener, pEmitter, Flags, pDSPSettings)
}

/// Expected values: FAudio's own F3DAudio.c (Wine 12.0-rc1's libs/faudio), compiled natively
/// with gcc -O2 -DNDEBUG -ffp-contract=off (Wine's release configuration: asserts out) against a
/// shim FAudio_internal.h mapping FAudio_sqrtf/acosf/atan2f/sinf/cosf to the C library's, and
/// run on the same scenes on x86-64 glibc; its outputs are the hex constants below. Each test
/// also says how the value follows from FAudio's formulas by hand. The scenes use FAudio's
/// left-handed frame: listener at the origin facing +z, top +y, so its right is +x.
/// On x86-64 glibc every value here matches the oracle bit for bit (checked with ULPS = 0).
/// Values that pass through atan2f/acosf/sinf/cosf are still compared within a few ulps
/// (`ULPS`): the oracle built for i386 glibc differs from the x86-64 one by up to 11 ulps on a
/// small coefficient (cancellation after atan2f), so bit equality there depends on the libm.
/// Values that don't (sqrt and + - * / only) are compared bit for bit.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    const HANDLE: u32 = 0x9000;
    const LISTENER: u32 = 0x9100;
    const EMITTER: u32 = 0x9200;
    const DSP: u32 = 0x9300;

    // x3daudio.h's decimal constants (parsed, so clippy's approx_constant doesn't object) are
    // exactly the std consts the module uses.
    #[test]
    fn header_pi() {
        assert_eq!(
            X3DAUDIO_PI.to_bits(),
            "3.141592654".parse::<f32>().unwrap().to_bits()
        );
        assert_eq!(
            X3DAUDIO_2PI.to_bits(),
            "6.283185307".parse::<f32>().unwrap().to_bits()
        );
    }
    const MATRIX: u32 = 0x9400;
    const DELAYS: u32 = 0x9600;
    const CURVE: u32 = 0x9700;
    const POINTS: u32 = 0x9740;
    const CONE: u32 = 0x9800;
    const AZIMUTHS: u32 = 0x9900;
    /// Beyond the test context's 64 KB of guest memory.
    const NOWHERE: u32 = 0x00F0_0000;
    const ULPS: u32 = 16;
    const SPEED: f32 = 343.5;

    fn put(ctx: &mut Context, at: u32, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(guest::write_bytes(&mut ctx.memory, at, &bytes));
    }
    fn putf(ctx: &mut Context, at: u32, v: &[f32]) {
        let w: Vec<u32> = v.iter().map(|f| f.to_bits()).collect();
        put(ctx, at, &w);
    }
    fn get(ctx: &Context, at: u32) -> u32 {
        rd_u32(&ctx.memory, at, "test").unwrap_or(0xDEAD_BEEF)
    }
    fn getf(ctx: &Context, at: u32) -> f32 {
        f32::from_bits(get(ctx, at))
    }
    fn ulps(a: u32, b: u32) -> u32 {
        (a as i32).wrapping_sub(b as i32).unsigned_abs()
    }

    /// One scene: the C oracle's reset() defaults (listener and emitter facing +z, top +y, a
    /// mono emitter, CurveDistanceScaler 1, DopplerScaler 1) unless changed.
    #[derive(Clone)]
    struct Scene {
        listener_front: [f32; 3],
        listener_top: [f32; 3],
        listener_position: [f32; 3],
        listener_velocity: [f32; 3],
        listener_cone: u32,
        emitter_cone: u32,
        emitter_front: [f32; 3],
        emitter_top: [f32; 3],
        emitter_position: [f32; 3],
        emitter_velocity: [f32; 3],
        inner_radius: f32,
        inner_radius_angle: f32,
        channel_count: u32,
        channel_radius: f32,
        azimuths: u32,
        /// Volume, LFE, LPF direct, LPF reverb, reverb.
        curves: [u32; 5],
        curve_distance_scaler: f32,
        doppler_scaler: f32,
    }

    impl Default for Scene {
        fn default() -> Scene {
            Scene {
                listener_front: [0.0, 0.0, 1.0],
                listener_top: [0.0, 1.0, 0.0],
                listener_position: [0.0; 3],
                listener_velocity: [0.0; 3],
                listener_cone: 0,
                emitter_cone: 0,
                emitter_front: [0.0, 0.0, 1.0],
                emitter_top: [0.0, 1.0, 0.0],
                emitter_position: [0.0; 3],
                emitter_velocity: [0.0; 3],
                inner_radius: 0.0,
                inner_radius_angle: 0.0,
                channel_count: 1,
                channel_radius: 0.0,
                azimuths: 0,
                curves: [0; 5],
                curve_distance_scaler: 1.0,
                doppler_scaler: 1.0,
            }
        }
    }

    fn at(p: [f32; 3]) -> Scene {
        Scene {
            emitter_position: p,
            ..Scene::default()
        }
    }

    /// Pointer fields as the ABI lays them out (an x64 pointer's high half is zero).
    fn ptr(abi: Abi, p: u32) -> Vec<u32> {
        if abi.ptr == 8 { vec![p, 0] } else { vec![p] }
    }

    impl Scene {
        fn write(&self, ctx: &mut Context, abi: Abi) {
            let f = |v: [f32; 3]| v.map(f32::to_bits).to_vec();
            let mut l = Vec::new();
            for v in [
                self.listener_front,
                self.listener_top,
                self.listener_position,
                self.listener_velocity,
            ] {
                l.extend(f(v));
            }
            l.extend(ptr(abi, self.listener_cone));
            put(ctx, LISTENER, &l);
            let mut e = ptr(abi, self.emitter_cone);
            for v in [
                self.emitter_front,
                self.emitter_top,
                self.emitter_position,
                self.emitter_velocity,
            ] {
                e.extend(f(v));
            }
            e.extend([
                self.inner_radius.to_bits(),
                self.inner_radius_angle.to_bits(),
                self.channel_count,
                self.channel_radius.to_bits(),
            ]);
            e.extend(ptr(abi, self.azimuths));
            for c in self.curves {
                e.extend(ptr(abi, c));
            }
            e.extend([
                self.curve_distance_scaler.to_bits(),
                self.doppler_scaler.to_bits(),
            ]);
            put(ctx, EMITTER, &e);
        }
    }

    struct Out {
        matrix: Vec<u32>,
        lpf_direct: u32,
        lpf_reverb: u32,
        reverb: u32,
        doppler: u32,
        angle: u32,
        distance: u32,
        emitter_velocity: u32,
        listener_velocity: u32,
        delay0: u32,
    }

    /// The DSP settings for `scene` into `mask` (Src = the emitter's channels, Dst = the mask's
    /// speakers), the matrix and delays pre-filled with -7 (as the oracle does) so that what
    /// FAudio leaves alone shows.
    fn setup(ctx: &mut Context, abi: Abi, scene: &Scene, mask: u32) -> u32 {
        X3DAudioInitialize(ctx, mask, SPEED, HANDLE);
        scene.write(ctx, abi);
        let fill = vec![(-7.0f32).to_bits(); 64];
        put(ctx, MATRIX, &fill);
        put(ctx, DELAYS, &fill);
        let mut d = ptr(abi, MATRIX);
        d.extend(ptr(abi, DELAYS));
        d.extend([scene.channel_count, mask.count_ones()]);
        d.extend([0u32; 10]);
        put(ctx, DSP, &d);
        scene.channel_count.wrapping_mul(mask.count_ones())
    }

    fn read_out(ctx: &Context, abi: Abi, n: u32) -> Out {
        let o = dsp_offsets(abi, DSP);
        Out {
            matrix: (0..n)
                .map(|k| get(ctx, MATRIX.wrapping_add(k.wrapping_mul(4))))
                .collect(),
            lpf_direct: get(ctx, o.lpf_direct),
            lpf_reverb: get(ctx, o.lpf_reverb),
            reverb: get(ctx, o.reverb_level),
            doppler: get(ctx, o.doppler_factor),
            angle: get(ctx, o.emitter_to_listener_angle),
            distance: get(ctx, o.emitter_to_listener_distance),
            emitter_velocity: get(ctx, o.emitter_velocity_component),
            listener_velocity: get(ctx, o.listener_velocity_component),
            delay0: get(ctx, DELAYS),
        }
    }

    /// `_X3DAudioCalculate@20` on `scene` into `mask`.
    fn run(ctx: &mut Context, scene: &Scene, mask: u32, flags: u32) -> Out {
        let n = setup(ctx, I386, scene, mask);
        _X3DAudioCalculate_20(ctx, HANDLE, LISTENER, EMITTER, flags, DSP);
        read_out(ctx, I386, n)
    }

    fn assert_matrix(got: &[u32], want: &[u32], tol: u32, what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: matrix size");
        for (k, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(
                ulps(*g, *w) <= tol,
                "{what}: matrix[{k}] = {} ({g:#010x}), FAudio {} ({w:#010x})",
                f32::from_bits(*g),
                f32::from_bits(*w)
            );
        }
    }

    const M: u32 = X3DAUDIO_CALCULATE_MATRIX;

    /// Initialize's handle: mask, speaker count, LF index, speed of sound, and the speed of
    /// sound's bits minus one. Oracle: "init stereo: 03 00 00 00 02 00 00 00 ff ff ff ff 00 c0
    /// ab 43 ff bf ab 43" and "init 5.1: 3f 00 00 00 06 00 00 00 03 00 00 00 ...". By hand:
    /// 343.5 = 0x43abc000; stereo has no LFE (index 0xFFFFFFFF), 5.1 has LFE and center (3).
    #[test]
    fn initialize_handles() {
        let mut ctx = context();
        let cases: [(u32, [u32; 5]); 4] = [
            (SPEAKER_STEREO, [3, 2, u32::MAX, 0x43ab_c000, 0x43ab_bfff]),
            (SPEAKER_5POINT1, [0x3f, 6, 3, 0x43ab_c000, 0x43ab_bfff]),
            // 2.1: LFE without a center: index 2. 7.1 surround: 8 speakers.
            (SPEAKER_2POINT1, [0xb, 3, 2, 0x43ab_c000, 0x43ab_bfff]),
            (
                SPEAKER_7POINT1_SURROUND,
                [0x63f, 8, 3, 0x43ab_c000, 0x43ab_bfff],
            ),
        ];
        for (mask, want) in cases {
            _X3DAudioInitialize_12(&mut ctx, mask, SPEED, HANDLE);
            let got: Vec<u32> = (0..5u32)
                .map(|k| get(&ctx, HANDLE.wrapping_add(k.wrapping_mul(4))))
                .collect();
            assert_eq!(got, want, "mask {mask:#x}");
        }
        // Release FAudio checks nothing: an invalid mask and a zero speed still initialize
        // (0 - 1 ulp wraps to the bits 0xFFFFFFFF, a NaN, as FAudio's union does).
        _X3DAudioInitialize_12(&mut ctx, 0x7, 0.0, HANDLE);
        let got: Vec<u32> = (0..5u32)
            .map(|k| get(&ctx, HANDLE.wrapping_add(k.wrapping_mul(4))))
            .collect();
        assert_eq!(got, [7, 3, u32::MAX, 0, u32::MAX]);
        // No handle: nothing written, no panic.
        _X3DAudioInitialize_12(&mut ctx, SPEAKER_STEREO, SPEED, 0);
        _X3DAudioInitialize_12(&mut ctx, SPEAKER_STEREO, SPEED, NOWHERE);
    }

    /// A mono emitter at 10 m into stereo. By hand: no curve, so attenuation 1/d = 0.1; the
    /// radial distance (10) is beyond the minimum inner radius, so all energy goes to the two
    /// matching speakers. Stereo's speakers are at the sides (PI/2 right, row 1; 3PI/2 left,
    /// row 0). Front (azimuth 0): halfway between them, 0.05 each. Left (azimuth -PI/2 ->
    /// 3PI/2): all on the left, 0.1. Behind (azimuth PI): halfway again, 0.05 each, give or take
    /// an ulp from the float PI constants (oracle: 0x3d4ccccf, 0x3d4ccccb). Front-right at
    /// (3, 0, 4): d = 5, 0.2 in all; azimuth atan2(3, 4) = 0.6435 rad, so the right speaker
    /// gets (0.6435 + PI/2) / PI = 0.7048 of it.
    #[test]
    fn matrix_mono_emitter_stereo() {
        let mut ctx = context();
        let cases: [(&str, [f32; 3], [u32; 2]); 4] = [
            ("front", [0.0, 0.0, 10.0], [0x3d4c_cccd, 0x3d4c_cccd]),
            ("left", [-10.0, 0.0, 0.0], [0x3dcc_cccd, 0]),
            ("behind", [0.0, 0.0, -10.0], [0x3d4c_cccf, 0x3d4c_cccb]),
            ("front-right", [3.0, 0.0, 4.0], [0x3d71_cd10, 0x3e10_5989]),
        ];
        for (what, p, want) in cases {
            let out = run(&mut ctx, &at(p), SPEAKER_STEREO, M);
            assert_matrix(&out.matrix, &want, ULPS, what);
        }
        // Exactly: front is atan2(0, 10) = 0, no rounding from libm.
        let out = run(&mut ctx, &at([0.0, 0.0, 10.0]), SPEAKER_STEREO, M);
        assert_eq!(out.matrix, [0x3d4c_cccd, 0x3d4c_cccd]);
        assert_eq!(out.distance, 10f32.to_bits());
    }

    /// The same emitter into 5.1 (rows FL 0, FR 1, C 2, LFE 3, BL 4, BR 5). By hand: front is
    /// the center speaker alone (0.1); left (3PI/2) lies between back left (5PI/4) and front
    /// left (7PI/4), halfway: 0.05 to rows 0 and 4; behind (PI) lies halfway between back right
    /// (3PI/4) and back left (5PI/4): 0.05 to rows 4 and 5. At 0.5 m (inside the unit distance
    /// the 1/d law starts at) the attenuation is 1, all to the center.
    #[test]
    fn matrix_mono_emitter_5point1() {
        let mut ctx = context();
        let z = 0u32;
        let cases: [(&str, [f32; 3], [u32; 6]); 4] = [
            ("front", [0.0, 0.0, 10.0], [z, z, 0x3dcc_cccd, z, z, z]),
            (
                "left",
                [-10.0, 0.0, 0.0],
                [0x3d4c_ccc9, z, z, z, 0x3d4c_ccd0, z],
            ),
            (
                "behind",
                [0.0, 0.0, -10.0],
                [z, z, z, z, 0x3d4c_cccd, 0x3d4c_cccd],
            ),
            ("front 0.5 m", [0.0, 0.0, 0.5], [z, z, 0x3f80_0000, z, z, z]),
        ];
        for (what, p, want) in cases {
            let out = run(&mut ctx, &at(p), SPEAKER_5POINT1, M);
            assert_matrix(&out.matrix, &want, ULPS, what);
        }
        // 7.1 and an elevated emitter into quad (the projection on the listener's plane).
        let out = run(&mut ctx, &at([3.0, 0.0, 4.0]), SPEAKER_7POINT1, M);
        assert_matrix(
            &out.matrix,
            &[z, 0x3e02_cc49, z, z, z, z, z, 0x3d94_0108],
            ULPS,
            "7.1",
        );
        let out = run(&mut ctx, &at([-3.0, 2.0, -4.0]), SPEAKER_QUAD, M);
        assert_matrix(
            &out.matrix,
            &[z, z, 0x3e2c_f988, 0x3c89_6b19],
            ULPS,
            "quad elevated",
        );
    }

    /// InnerRadius diffusion into 5.1. By hand, InnerRadius 2: at 0.5 m (normalized 0.25)
    /// a = 1 - 2 * 0.25 = 0.5 to all five non-LFE speakers (0.1 each), ms = 0.5 * 0.707107 =
    /// 0.3535535 to the center and os = 1 - a - ms = 0.1464465 split between the back pair
    /// (0.0732232 each, plus the 0.1): 0.4535535 and 0.1732233. At 1.5 m (normalized 0.75):
    /// a = 0, ms = lerp(0.5, 0.707107, 1) = 0.8535535 / 1.5 = 0.5690357 to the center, os =
    /// 0.1464465 / 1.5 split to the back pair: 0.0488155 each. Co-located (distance 0): equal
    /// energy, 1/5 = 0.2 to each non-LFE speaker.
    #[test]
    fn matrix_inner_radius() {
        let mut ctx = context();
        let z = 0u32;
        let s = Scene {
            inner_radius: 2.0,
            ..at([0.0, 0.0, 0.5])
        };
        let out = run(&mut ctx, &s, SPEAKER_5POINT1, M);
        assert_matrix(
            &out.matrix,
            &[
                0x3dcc_cccd,
                0x3dcc_cccd,
                0x3ee8_382a,
                z,
                0x3e31_6170,
                0x3e31_6170,
            ],
            ULPS,
            "quarter",
        );
        let s = Scene {
            inner_radius: 2.0,
            ..at([0.0, 0.0, 1.5])
        };
        let out = run(&mut ctx, &s, SPEAKER_5POINT1, M);
        assert_matrix(
            &out.matrix,
            &[z, z, 0x3f11_ac53, z, 0x3d47_f2c0, 0x3d47_f2c0],
            ULPS,
            "3/4",
        );
        // Co-located, every flag: no libm on the matrix path, so bit for bit.
        let out = run(&mut ctx, &Scene::default(), SPEAKER_5POINT1, 0x7f);
        let fifth = 0x3e4c_cccd;
        assert_eq!(out.matrix, [fifth, fifth, fifth, z, fifth, fifth]);
        assert_eq!(out.lpf_direct, 1f32.to_bits());
        assert_eq!(out.lpf_reverb, 0.75f32.to_bits());
        assert_eq!(out.reverb, 1f32.to_bits());
        assert_eq!(out.doppler, 1f32.to_bits());
        // Below FLT_EPSILON the emitter angle is PI/2.
        assert_eq!(out.angle, 0x3fc9_0fdb);
        assert_eq!(out.distance, 0);
        assert_eq!((out.emitter_velocity, out.listener_velocity), (0, 0));
        // DELAY into 5.1: FAudio writes nothing.
        assert_eq!(out.delay0, (-7f32).to_bits());
    }

    /// ZEROCENTER and REDIRECT_TO_LFE into 5.1. By hand: at (0, 0, 4), 1/4 = 0.25 to the
    /// center, and REDIRECT_TO_LFE adds the LFE attenuation (also 0.25, no LFE curve) / 1
    /// source channel to row 3. With ZEROCENTER an emitter slightly right of front pans between
    /// front left and front right instead of using the center.
    #[test]
    fn matrix_zero_center_and_redirect_to_lfe() {
        let mut ctx = context();
        let z = 0u32;
        let flags = M | X3DAUDIO_CALCULATE_REDIRECT_TO_LFE;
        let out = run(&mut ctx, &at([0.0, 0.0, 4.0]), SPEAKER_5POINT1, flags);
        assert_eq!(out.matrix, [z, z, 0x3e80_0000, 0x3e80_0000, z, z]);
        let flags = M | X3DAUDIO_CALCULATE_ZEROCENTER;
        let out = run(&mut ctx, &at([1.0, 0.0, 10.0]), SPEAKER_5POINT1, flags);
        assert_matrix(
            &out.matrix,
            &[0x3d31_ec51, 0x3d65_a4e7, z, z, z, z],
            ULPS,
            "zero center",
        );
        assert_eq!(out.distance, 0x4120_cc4a);
        // REDIRECT_TO_LFE into stereo (no LFE speaker): FAudio would write before the matrix;
        // the port skips that coefficient, the rest as without the flag.
        let before = get(&ctx, MATRIX.wrapping_sub(4));
        let flags = M | X3DAUDIO_CALCULATE_REDIRECT_TO_LFE;
        let out = run(&mut ctx, &at([0.0, 0.0, 10.0]), SPEAKER_STEREO, flags);
        assert_eq!(out.matrix, [0x3d4c_cccd, 0x3d4c_cccd]);
        assert_eq!(get(&ctx, MATRIX.wrapping_sub(4)), before);
    }

    /// Doppler. By hand: emitter at 10 m in front. Approaching at 10 m/s: the emitter's
    /// velocity component along emitter->listener is +10, factor 343.5 / (343.5 - 10) =
    /// 1.029985. Receding: 343.5 / 353.5 = 0.9717115. The listener approaching at 20 m/s with
    /// DopplerScaler 2: its component is -20, scaled -40, factor 383.5 / 343.5 = 1.116448.
    /// Faster than sound: the component clamps to the speed of sound less an ulp, then the
    /// factor to 4 (two octaves up).
    #[test]
    fn doppler() {
        let mut ctx = context();
        let d = X3DAUDIO_CALCULATE_DOPPLER;
        let p = [0.0, 0.0, 10.0];
        let cases: [(&str, Scene, u32, u32, u32); 4] = [
            (
                "approach",
                Scene {
                    emitter_velocity: [0.0, 0.0, -10.0],
                    ..at(p)
                },
                0x3f83_d68c,
                0x4120_0000,
                0,
            ),
            (
                "recede",
                Scene {
                    emitter_velocity: [0.0, 0.0, 10.0],
                    ..at(p)
                },
                0x3f78_c215,
                0xc120_0000,
                0,
            ),
            (
                "listener approach, scaled",
                Scene {
                    listener_velocity: [0.0, 0.0, 20.0],
                    doppler_scaler: 2.0,
                    ..at(p)
                },
                0x3f8e_e7c7,
                0,
                0xc1a0_0000,
            ),
            (
                "supersonic",
                Scene {
                    emitter_velocity: [0.0, 0.0, -1000.0],
                    ..at(p)
                },
                0x4080_0000,
                0x447a_0000,
                0,
            ),
        ];
        for (what, s, factor, ev, lv) in cases {
            let out = run(&mut ctx, &s, SPEAKER_STEREO, d);
            assert_eq!(out.doppler, factor, "{what}");
            assert_eq!(out.emitter_velocity, ev, "{what}");
            assert_eq!(out.listener_velocity, lv, "{what}");
            // DOPPLER alone leaves the matrix alone.
            assert_eq!(out.matrix, [(-7f32).to_bits(); 2], "{what}");
        }
        // DopplerScaler 0: the factor stays 1, the components are still written.
        let s = Scene {
            emitter_velocity: [0.0, 0.0, -10.0],
            doppler_scaler: 0.0,
            ..at(p)
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, d);
        assert_eq!(
            (out.doppler, out.emitter_velocity),
            (1f32.to_bits(), 0x4120_0000)
        );
    }

    /// The default curves, the volume law and the emitter angle. By hand, CurveDistanceScaler
    /// 10: at 5 m (normalized 0.5) the volume is 1 (the 1/d law starts at 1), split 0.5/0.5;
    /// the default LPF direct curve (0,1)-(1,0.75) gives 0.875, LPF reverb (0,0.75)-(1,0.75)
    /// 0.75, reverb (0,1)-(1,0) 0.5; the emitter faces away from the listener, angle PI. At
    /// 20 m (normalized 2): volume 1/2 split 0.25/0.25, beyond the curves' last points: 0.75,
    /// 0.75, 0.
    #[test]
    fn default_curves_and_angle() {
        let mut ctx = context();
        let flags = M
            | X3DAUDIO_CALCULATE_LPF_DIRECT
            | X3DAUDIO_CALCULATE_LPF_REVERB
            | X3DAUDIO_CALCULATE_REVERB
            | X3DAUDIO_CALCULATE_EMITTER_ANGLE;
        let s = Scene {
            curve_distance_scaler: 10.0,
            ..at([0.0, 0.0, 5.0])
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, flags);
        assert_eq!(out.matrix, [0x3f00_0000, 0x3f00_0000]);
        assert_eq!(out.lpf_direct, 0.875f32.to_bits());
        assert_eq!(out.lpf_reverb, 0.75f32.to_bits());
        assert_eq!(out.reverb, 0.5f32.to_bits());
        assert!(
            ulps(out.angle, 0x4049_0fdb) <= 2,
            "angle {}",
            f32::from_bits(out.angle)
        );
        let s = Scene {
            curve_distance_scaler: 10.0,
            ..at([0.0, 0.0, 20.0])
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, flags);
        assert_eq!(out.matrix, [0x3e80_0000, 0x3e80_0000]);
        assert_eq!(out.lpf_direct, 0.75f32.to_bits());
        assert_eq!(out.lpf_reverb, 0.75f32.to_bits());
        assert_eq!(out.reverb, 0);
    }

    /// Guest curves: (0,1), (0.25,0.5), (1,0.125) for every curve, the emitter at normalized
    /// distance 0.4. By hand: between points 1 and 2, alpha = (1 - 0.4) / (1 - 0.25) = 0.8,
    /// value (1 - 0.8) * 0.125 + 0.8 * 0.5 = 0.425 for volume, LFE, both LPFs and reverb; the
    /// volume goes to the center and REDIRECT_TO_LFE puts the LFE value on row 3.
    #[test]
    fn guest_curves() {
        let mut ctx = context();
        putf(&mut ctx, POINTS, &[0.0, 1.0, 0.25, 0.5, 1.0, 0.125]);
        put(&mut ctx, CURVE, &[POINTS, 3]);
        let s = Scene {
            curve_distance_scaler: 10.0,
            curves: [CURVE; 5],
            ..at([0.0, 0.0, 4.0])
        };
        let flags = 0x1f | X3DAUDIO_CALCULATE_REDIRECT_TO_LFE;
        let out = run(
            &mut ctx,
            &s,
            SPEAKER_5POINT1,
            flags & !X3DAUDIO_CALCULATE_DELAY,
        );
        let v = 0x3ed9_999a;
        assert_eq!(out.matrix, [0, 0, v, v, 0, 0]);
        assert_eq!((out.lpf_direct, out.lpf_reverb, out.reverb), (v, v, v));
        // A one-point curve gives its only value (FAudio: i == n_points at once).
        put(&mut ctx, CURVE, &[POINTS, 1]);
        let out = run(&mut ctx, &s, SPEAKER_STEREO, X3DAUDIO_CALCULATE_REVERB);
        assert_eq!(out.reverb, 1f32.to_bits());
    }

    /// Cones (inner 1 rad, outer 3 rad, volumes 1 and 0.25). By hand, emitter at 10 m in front
    /// (0.1): facing the listener (angle 0, inside) 0.05 each; facing sideways (angle PI/2,
    /// beyond half the outer angle, 1.5) the outer volume, 0.025 split 0.0125; facing away the
    /// same. A listener cone always gives the inner volume (FAudio negates its angle), so an
    /// emitter behind a listener with this cone is as without one.
    #[test]
    fn cones() {
        let mut ctx = context();
        putf(&mut ctx, CONE, &[1.0, 3.0, 1.0, 0.25, 1.0, 0.5, 1.0, 0.5]);
        let flags = M | X3DAUDIO_CALCULATE_EMITTER_ANGLE;
        let p = [0.0, 0.0, 10.0];
        let cases: [(&str, [f32; 3], u32, u32); 3] = [
            ("side", [1.0, 0.0, 0.0], 0x3c4c_cccd, 0x3fc9_0fdb),
            ("away", [0.0, 0.0, 1.0], 0x3c4c_cccd, 0x4049_0fdb),
            ("facing", [0.0, 0.0, -1.0], 0x3d4c_cccd, 0),
        ];
        for (what, front, m, angle) in cases {
            let s = Scene {
                emitter_cone: CONE,
                emitter_front: front,
                ..at(p)
            };
            let out = run(&mut ctx, &s, SPEAKER_STEREO, flags);
            assert_matrix(&out.matrix, &[m, m], ULPS, what);
            assert!(
                ulps(out.angle, angle) <= 2,
                "{what}: angle {}",
                f32::from_bits(out.angle)
            );
        }
        let s = Scene {
            listener_cone: CONE,
            ..at([0.0, 0.0, -10.0])
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, M);
        assert_matrix(
            &out.matrix,
            &[0x3d4c_cccf, 0x3d4c_cccb],
            ULPS,
            "listener cone",
        );
    }

    /// Multi-channel emitters (the matrix is Dst rows of Src columns). A 5.1 emitter (channel
    /// azimuths FL, FR, C, LFE = 2PI, BL, BR; radius 1) 5 m in front, into 5.1. By hand: the
    /// distance attenuation is computed once, at the emitter's centre (1/5 = 0.2); the LFE
    /// column gets the LFE attenuation (also 0.2) on row 3 alone; the center channel, straight
    /// ahead at 6 m, gets 0.2 on the center row. A stereo emitter rotated by OrientFront
    /// (0.6, 0, 0.8), radius 1.5, exercises VectorScale's (front.x * radius) * cos order; into a
    /// mono format every channel gets the attenuation alone.
    #[test]
    #[allow(clippy::approx_constant)] // 6-digit azimuths: the inputs the oracle's expected values were computed from
    fn matrix_multichannel_emitters() {
        let mut ctx = context();
        putf(
            &mut ctx,
            AZIMUTHS,
            &[5.497787, 0.785398, 0.0, X3DAUDIO_2PI, 3.926991, 2.356194],
        );
        let s = Scene {
            channel_count: 6,
            channel_radius: 1.0,
            azimuths: AZIMUTHS,
            ..at([0.0, 0.0, 5.0])
        };
        let out = run(&mut ctx, &s, SPEAKER_5POINT1, M);
        let want = [
            0x3d00938a, 0x00000000, 0x00000000, 0x00000000, 0x3d2a46a3, 0x00000000, 0x00000000,
            0x3d009390, 0x00000000, 0x00000000, 0x00000000, 0x3d2a469b, 0x3e2ca7eb, 0x3e2ca7e9,
            0x3e4ccccd, 0x00000000, 0x3e223b24, 0x3e223b27, 0x00000000, 0x00000000, 0x00000000,
            0x3e4ccccd, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
            0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
            0x00000000,
        ];
        assert_matrix(&out.matrix, &want, ULPS, "5.1 emitter into 5.1");
        // Row 3 (LFE), column 3 (the LFE channel): exactly the LFE attenuation.
        assert_eq!(out.matrix.get(3 * 6 + 3).copied(), Some(0.2f32.to_bits()));

        putf(&mut ctx, AZIMUTHS, &[4.712389, 1.570796]);
        let s = Scene {
            channel_count: 2,
            channel_radius: 1.5,
            azimuths: AZIMUTHS,
            emitter_front: [0.6, 0.0, 0.8],
            ..at([2.0, 0.0, 5.0])
        };
        let out = run(&mut ctx, &s, SPEAKER_5POINT1, M);
        let want = [
            0, 0, 0x3d028474, 0x3e2073ec, 0x3e1d85ce, 0x3ced97f9, 0, 0, 0, 0, 0, 0,
        ];
        assert_matrix(&out.matrix, &want, ULPS, "stereo emitter into 5.1");
        let s = Scene {
            emitter_front: [0.0, 0.0, 1.0],
            ..s
        };
        let out = run(&mut ctx, &s, SPEAKER_MONO, M);
        // 1 / |(2, 0, 5)| = 1 / sqrt(29), bit for bit.
        assert_eq!(out.matrix, [0x3e3e_26eb, 0x3e3e_26eb]);
    }

    /// DELAY: FAudio zeroes the delays for stereo only (and computes nothing).
    #[test]
    fn delay_stereo_only() {
        let mut ctx = context();
        let out = run(
            &mut ctx,
            &at([0.0, 0.0, 10.0]),
            SPEAKER_STEREO,
            X3DAUDIO_CALCULATE_DELAY,
        );
        assert_eq!(out.delay0, 0);
        assert_eq!(get(&ctx, DELAYS.wrapping_add(4)), 0);
        assert_eq!(get(&ctx, DELAYS.wrapping_add(8)), (-7f32).to_bits());
        assert_eq!(out.matrix, [(-7f32).to_bits(); 2]);
        let out = run(
            &mut ctx,
            &at([0.0, 0.0, 10.0]),
            SPEAKER_QUAD,
            X3DAUDIO_CALCULATE_DELAY,
        );
        assert_eq!(out.delay0, (-7f32).to_bits());
    }

    /// The x64 export's layout (8-byte pointers in the packed structures) gives the i386 one's
    /// results for the same scene.
    #[test]
    #[allow(clippy::approx_constant)] // 6-digit azimuths: the inputs the oracle's expected values were computed from
    fn x64_layout() {
        let mut ctx = context();
        putf(&mut ctx, CONE, &[1.0, 3.0, 1.0, 0.25, 1.0, 0.5, 1.0, 0.5]);
        putf(&mut ctx, POINTS, &[0.0, 1.0, 0.25, 0.5, 1.0, 0.125]);
        putf(&mut ctx, AZIMUTHS, &[4.712389, 1.570796]);
        let s = Scene {
            channel_count: 2,
            channel_radius: 1.5,
            azimuths: AZIMUTHS,
            emitter_cone: CONE,
            curve_distance_scaler: 10.0,
            emitter_velocity: [0.0, 0.0, -10.0],
            ..at([2.0, 0.0, 5.0])
        };
        let flags = 0x7d;
        // The curve struct differs too: pPoints 8 bytes, then PointCount.
        put(&mut ctx, CURVE, &[POINTS, 3]);
        let s32 = Scene {
            curves: [CURVE, 0, CURVE, 0, CURVE],
            ..s.clone()
        };
        let want = run(&mut ctx, &s32, SPEAKER_5POINT1, flags);
        put(&mut ctx, CURVE, &[POINTS, 0, 3]);
        let n = setup(&mut ctx, X64, &s32, SPEAKER_5POINT1);
        assert_eq!(
            calculate(&mut ctx.memory, X64, HANDLE, LISTENER, EMITTER, flags, DSP),
            Ok(())
        );
        let got = read_out(&ctx, X64, n);
        assert_eq!(got.matrix, want.matrix);
        assert_eq!(
            [
                got.lpf_direct,
                got.reverb,
                got.doppler,
                got.distance,
                got.emitter_velocity
            ],
            [
                want.lpf_direct,
                want.reverb,
                want.doppler,
                want.distance,
                want.emitter_velocity
            ]
        );
        // An x64 pointer above 4 GB isn't guest memory: the listener cone, followed under MATRIX.
        put(&mut ctx, LISTENER.wrapping_add(48), &[LISTENER, 1]);
        assert_eq!(
            calculate(&mut ctx.memory, X64, HANDLE, LISTENER, EMITTER, flags, DSP),
            Err(Fault("listener cone"))
        );
    }

    /// Bad guest data never panics: NULL and unmapped pointers stop the call (logged), an
    /// unknown mask leaves a zeroed matrix (release FAudio), NaN positions, zero-point curves,
    /// a huge channel count and Src/Dst counts that disagree with the handle all run.
    #[test]
    fn bad_guest_data() {
        let mut ctx = context();
        let s = at([0.0, 0.0, 10.0]);
        setup(&mut ctx, I386, &s, SPEAKER_STEREO);
        for (h, l, e, d) in [
            (0, LISTENER, EMITTER, DSP),
            (HANDLE, 0, EMITTER, DSP),
            (HANDLE, LISTENER, 0, DSP),
            (HANDLE, LISTENER, EMITTER, 0),
            (NOWHERE, LISTENER, EMITTER, DSP),
            (HANDLE, NOWHERE, EMITTER, DSP),
            (HANDLE, LISTENER, u32::MAX, DSP),
            (HANDLE, LISTENER, EMITTER, 0xFFFF_FFF0),
        ] {
            _X3DAudioCalculate_20(&mut ctx, h, l, e, 0xff_ffff, d);
            assert!(calculate(&mut ctx.memory, I386, h, l, e, 0x7f, d).is_err());
        }
        // A NULL matrix with MATRIX: stopped after the distance.
        put(&mut ctx, DSP, &[0]);
        assert_eq!(
            calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP),
            Err(Fault("matrix coefficients"))
        );
        assert_eq!(
            getf(&ctx, dsp_offsets(I386, DSP).emitter_to_listener_distance),
            10.0
        );

        // Unknown mask (Dst 3): the matrix is only zeroed.
        let n = setup(&mut ctx, I386, &s, SPEAKER_STEREO);
        put(&mut ctx, HANDLE, &[0x7]);
        put(&mut ctx, dsp_offsets(I386, DSP).dst_channel_count, &[3]);
        assert_eq!(
            calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP),
            Ok(())
        );
        assert_eq!(read_out(&ctx, I386, n.wrapping_add(1)).matrix, [0, 0, 0]);

        // NaN and infinite positions: whatever FAudio's arithmetic gives, no panic.
        for p in [
            [f32::NAN; 3],
            [f32::INFINITY, 0.0, 0.0],
            [f32::NEG_INFINITY, f32::NAN, 1.0],
        ] {
            for mask in [
                SPEAKER_STEREO,
                SPEAKER_5POINT1,
                SPEAKER_7POINT1_SURROUND,
                SPEAKER_MONO,
            ] {
                let flags =
                    0x7f | X3DAUDIO_CALCULATE_ZEROCENTER | X3DAUDIO_CALCULATE_REDIRECT_TO_LFE;
                let _ = run(&mut ctx, &at(p), mask, flags);
            }
        }

        // A zero-point curve: FAudio reads points[1] and points[0] regardless.
        putf(&mut ctx, POINTS, &[0.0, 1.0, 1.0, 0.5]);
        put(&mut ctx, CURVE, &[POINTS, 0]);
        let c = Scene {
            curves: [CURVE; 5],
            ..s.clone()
        };
        let _ = run(&mut ctx, &c, SPEAKER_5POINT1, 0x7f);
        // Points that aren't guest memory: stopped.
        put(&mut ctx, CURVE, &[NOWHERE, 2]);
        setup(&mut ctx, I386, &c, SPEAKER_5POINT1);
        assert_eq!(
            calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP),
            Err(Fault("curve point"))
        );
        // A huge point count with ascending distances runs off guest memory: stopped.
        put(&mut ctx, CURVE, &[0xF000, u32::MAX]);
        let far = at([0.0, 0.0, 1.0e30]);
        setup(
            &mut ctx,
            I386,
            &Scene {
                curves: [CURVE; 5],
                ..far
            },
            SPEAKER_STEREO,
        );
        let _ = calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP);

        // A huge channel count: the matrix (Src * Dst) isn't guest memory, stopped; into mono
        // with no azimuths it writes until the guest memory ends, then stops.
        let huge = Scene {
            channel_count: u32::MAX,
            azimuths: 0,
            ..s.clone()
        };
        setup(&mut ctx, I386, &huge, SPEAKER_STEREO);
        assert!(calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP).is_err());
        let huge = Scene {
            channel_count: 0x10_0000,
            azimuths: AZIMUTHS,
            ..s.clone()
        };
        setup(&mut ctx, I386, &huge, SPEAKER_STEREO);
        put(&mut ctx, dsp_offsets(I386, DSP).src_channel_count, &[1]);
        assert!(calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP).is_err());

        // An LFE emitter channel into stereo: skipped (FAudio writes before the matrix).
        putf(&mut ctx, AZIMUTHS, &[X3DAUDIO_2PI, 0.0]);
        let lfe = Scene {
            channel_count: 2,
            azimuths: AZIMUTHS,
            ..s.clone()
        };
        let before = get(&ctx, MATRIX.wrapping_sub(8));
        let out = run(&mut ctx, &lfe, SPEAKER_STEREO, M);
        assert_eq!(get(&ctx, MATRIX.wrapping_sub(8)), before);
        // Column 1 (azimuth 0, ahead): 0.05 to each side; column 0 (LFE) nothing.
        assert_eq!(out.matrix, [0, 0x3d4c_cccd, 0, 0x3d4c_cccd]);
        // Src/Dst disagreeing with the emitter and handle: FAudio's indexing, within memory.
        setup(&mut ctx, I386, &lfe, SPEAKER_5POINT1);
        put(&mut ctx, dsp_offsets(I386, DSP).src_channel_count, &[1]);
        assert_eq!(
            calculate(&mut ctx.memory, I386, HANDLE, LISTENER, EMITTER, M, DSP),
            Ok(())
        );
    }

    /// Pointers the flags don't make FAudio follow are never checked (Wine's release build
    /// doesn't dereference them): unmapped curves with DOPPLER alone, and unmapped LPF and
    /// reverb curves under MATRIX | DOPPLER, still compute.
    #[test]
    #[allow(clippy::approx_constant)] // 6-digit azimuths: the inputs the oracle's expected values were computed from
    fn unused_pointers_unchecked() {
        let mut ctx = context();
        let p = [0.0, 0.0, 10.0];
        let s = Scene {
            curves: [NOWHERE; 5],
            emitter_velocity: [0.0, 0.0, -10.0],
            ..at(p)
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, X3DAUDIO_CALCULATE_DOPPLER);
        assert_eq!(out.doppler, 0x3f83_d68c);
        let s = Scene {
            curves: [0, 0, NOWHERE, NOWHERE, NOWHERE],
            ..s
        };
        let out = run(&mut ctx, &s, SPEAKER_STEREO, M | X3DAUDIO_CALCULATE_DOPPLER);
        assert_eq!(out.matrix, [0x3d4c_cccd, 0x3d4c_cccd]);
        assert_eq!(out.doppler, 0x3f83_d68c);
        // ... but a curve the flags use stops the call there.
        setup(&mut ctx, I386, &s, SPEAKER_STEREO);
        assert_eq!(
            calculate(
                &mut ctx.memory,
                I386,
                HANDLE,
                LISTENER,
                EMITTER,
                X3DAUDIO_CALCULATE_REVERB,
                DSP
            ),
            Err(Fault("distance curve"))
        );
        // An x64 cone pointer above 4 GB, unused by a multi-channel emitter: not checked.
        putf(&mut ctx, AZIMUTHS, &[4.712389, 1.570796]);
        let m = Scene {
            channel_count: 2,
            channel_radius: 1.0,
            azimuths: AZIMUTHS,
            ..at(p)
        };
        setup(&mut ctx, X64, &m, SPEAKER_STEREO);
        put(&mut ctx, EMITTER, &[CONE, 1]);
        assert_eq!(
            calculate(&mut ctx.memory, X64, HANDLE, LISTENER, EMITTER, M, DSP),
            Ok(())
        );
    }

    /// The x64-named exports outside long mode (a 32-bit program never imports them) take the
    /// i386 layout: the same results as the decorated names.
    #[test]
    fn x64_names_outside_long_mode() {
        let mut ctx = context();
        let s = at([3.0, 0.0, 4.0]);
        let want = run(&mut ctx, &s, SPEAKER_STEREO, M);
        let n = setup(&mut ctx, I386, &s, SPEAKER_STEREO);
        X3DAudioInitialize(&mut ctx, SPEAKER_STEREO, SPEED, HANDLE);
        X3DAudioCalculate(&mut ctx, HANDLE, LISTENER, EMITTER, M, DSP);
        assert_eq!(read_out(&ctx, I386, n).matrix, want.matrix);
    }
}
