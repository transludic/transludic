// SPDX-License-Identifier: Apache-2.0
// create_hardware_buffer_unsupported, device_caps_match_wine restate Wine's test data (found by
// the provenance review, issue 628 follow-up); the rest is this project's. See NOTICE and
// doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dsound/tests/dsound.c:
//   Copyright (c) 2002-2004 Francois Gouget
//   Copyright (c) 2007 Maarten Lankhorst
// Wine 12.0-rc1 dlls/dsound/dsound.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Rob Riggs
//   Copyright 2000-2002 TransGaming Technologies, Inc.
//   Copyright 2004 Robert Reif
//! DirectSound buffers of degenerate sizes: 0 to 3 bytes (no whole frame), 1 frame, and Lock,
//! Unlock, Play and the cursors on them, with offsets and lengths past the end.

use super::*;
use crate::test_util::{context, in_own_process};

const DATA: u32 = 0x4000;

pub(super) fn buffer(size: u32, channels: u32, bits: u32) -> Buffer {
    Buffer {
        refs: 1,
        addr: DATA,
        size,
        format: WaveFormat {
            channels,
            bits,
            rate: 22050,
            float: false,
        },
        orig_rate: 22050,
        locks: Vec::new(),
        placed: false,
        ending: None,
        raw_format: Vec::new(),
        primary: false,
        notifies: Vec::new(),
        events: Vec::new(),
        caps_flags: DSBCAPS_FLAGS::empty(),
        playing: false,
        looping: false,
        cursor: 0.0,
        mixed: 0.0,
        played: 0.0,
        volume: 0,
        pan: 0,
        refills: 0,
        since_play: 0,
        kept_logged: false,
        ahead: 0.0,
        trace: Trace::default(),
        hist: Hist::default(),
        written: Written::default(),
        plays_total: 0,
        created_ms: 0,
        ds3d: None,
        gains3d: None,
    }
}

/// CreateSoundBuffer refuses a secondary buffer under DSBSIZE_MIN (4 bytes) or over
/// DSBSIZE_MAX, as DirectSound does, before making anything.
#[test]
fn create_buffer_bad_sizes() {
    in_own_process(concat!(module_path!(), "::create_buffer_bad_sizes"), || {
        let mut ctx = context();
        init();
        let (desc_at, fmt_at, out) = (0x2000, 0x2200, 0x2100);
        // A good format, so only the buffer size is wrong.
        ctx.memory.write(
            fmt_at,
            WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM,
                nChannels: 1,
                nSamplesPerSec: 22050,
                nAvgBytesPerSec: 44100,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            },
        );
        // DSBUFFERDESC1 (20 bytes) and DSBUFFERDESC (36).
        for size in [20, 36] {
            for bytes in [0, 1, 3, 0x1000_0000, u32::MAX] {
                ctx.memory.write::<[u32; 9]>(desc_at, [0; 9]);
                ctx.memory.write(
                    desc_at,
                    DSBUFFERDESC {
                        dwSize: size,
                        dwFlags: DSBCAPS_FLAGS::empty(),
                        dwBufferBytes: bytes,
                        dwReserved: 0,
                        lpwfxFormat: fmt_at,
                    },
                );
                assert_eq!(
                    IDirectSound::CreateSoundBuffer(&mut ctx, 0, desc_at, out, 0),
                    DSERR_INVALIDPARAM,
                    "dwSize {size}, {bytes} bytes"
                );
                assert!(lock().buffers.is_empty(), "dwSize {size}, {bytes} bytes");
            }
        }
    });
}

/// The play and write cursors of buffers without a whole frame, or of one frame, playing or not,
/// looping or not: inside the buffer (0 when it has no frame).
#[test]
fn positions_tiny_buffers() {
    for (size, channels, bits) in [
        (0, 2, 16),
        (1, 2, 16),
        (3, 2, 16),
        (4, 2, 16),
        (1, 1, 8),
        (2, 1, 16),
    ] {
        for (playing, looping) in [(false, false), (true, false), (true, true)] {
            for queued in [0, 1, 10_000] {
                let mut b = buffer(size, channels, bits);
                (b.playing, b.looping, b.cursor, b.mixed) = (playing, looping, 0.5, 3.0);
                let (play, write) = b.positions(queued);
                let frames = b.frame_count() as u32;
                let fb = b.format.frame_bytes();
                assert!(
                    play <= frames.saturating_sub(1) * fb && write <= frames.saturating_sub(1) * fb,
                    "{size} B {channels}x{bits}, playing {playing} looping {looping}, {queued} queued: {play} {write}"
                );
            }
        }
    }
}

/// Lock of buffers of every tiny size, at offsets and lengths in, at and past the end: the two
/// regions together are at most the buffer, each inside it; Unlock of what Lock gave, and of
/// lengths past the buffer, is fine; so are Play and SetCurrentPosition past the end.
#[test]
fn lock_tiny_buffers_past_the_end() {
    in_own_process(
        concat!(module_path!(), "::lock_tiny_buffers_past_the_end"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0001;
            let (p1, b1, p2, b2) = (0x2000, 0x2004, 0x2008, 0x200c);
            for size in [0u32, 1, 3, 4, 5, 4096] {
                lock().buffers.insert(this, buffer(size, 2, 16));
                for offset in [0, 1, size.saturating_sub(1), size, size + 1, u32::MAX] {
                    for bytes in [0, 1, size, size + 1, u32::MAX] {
                        for flags in [
                            DSBLOCK::empty(),
                            DSBLOCK::FROMWRITECURSOR,
                            DSBLOCK::ENTIREBUFFER,
                        ] {
                            let hr = IDirectSoundBuffer::Lock(
                                &mut ctx, this, offset, bytes, p1, b1, p2, b2, flags,
                            );
                            let (a1, n1) = (ctx.memory.read::<u32>(p1), ctx.memory.read::<u32>(b1));
                            let (a2, n2) = (ctx.memory.read::<u32>(p2), ctx.memory.read::<u32>(b2));
                            let what = format!("{size} B, Lock({offset}, {bytes}, {flags:?})");
                            // Wine's IDirectSoundBufferImpl_Lock: a cursor past the buffer or
                            // more bytes than it holds is DSERR_INVALIDPARAM, results null/0.
                            let plain = flags == DSBLOCK::empty();
                            if plain && (offset >= size || bytes > size) {
                                assert_eq!(hr, DSERR_INVALIDPARAM, "{what}");
                                assert_eq!((a1, n1, a2, n2), (0, 0, 0, 0), "{what}");
                            }
                            // Windows (tests/dsound.c:1912): zero bytes is DSERR_INVALIDPARAM.
                            if plain && offset < size && bytes == 0 {
                                assert_eq!(hr, DSERR_INVALIDPARAM, "{what}");
                                assert_eq!((a1, n1, a2, n2), (0, 0, 0, 0), "{what}");
                            }
                            if plain && offset < size && bytes <= size && bytes != 0 {
                                assert_eq!(hr, DS_OK, "{what}");
                                assert_eq!(a1, DATA + offset, "{what}");
                                assert_eq!(a2 != 0, n2 != 0, "{what}");
                            }
                            assert!(n1 + n2 <= size, "{what}: {n1} + {n2}");
                            for (a, n) in [(a1, n1), (a2, n2)] {
                                assert!(
                                    n == 0 || (a >= DATA && a + n <= DATA + size),
                                    "{what}: {a:#x}+{n}"
                                );
                            }
                            IDirectSoundBuffer::Unlock(&mut ctx, this, a1, n1, a2, n2);
                        }
                    }
                    IDirectSoundBuffer::Unlock(&mut ctx, this, DATA, u32::MAX, DATA, u32::MAX);
                }
                IDirectSoundBuffer::SetCurrentPosition(&mut ctx, this, size + 7);
                IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 1);
                let (play, write) = lock().buffers[&this].positions(0);
                assert!(play <= size && write <= size, "{size} B: {play} {write}");
                lock().buffers.remove(&this);
            }
        },
    );
}

// provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3D*Impl_* setters/getters (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The DS3D interfaces check what Wine's sound3d.c checks and never panic: null out-pointers and
/// a DS3DBUFFER or DS3DLISTENER of the wrong dwSize get DSERR_INVALIDPARAM, as does a listener
/// orientation with front and top parallel, and an unknown object; values Wine stores unchecked
/// (cone angles over 360, a positive outside volume, an unknown mode, any factor, NaN) are taken,
/// and mixing with them stays finite; structures at the top of the address space wrap.
#[test]
fn ds3d_bad_arguments() {
    in_own_process(concat!(module_path!(), "::ds3d_bad_arguments"), || {
        use crate::dsound8::{IDirectSound3DBuffer as B3, IDirectSound3DListener as L3};
        let mut ctx = context();
        init();
        let (this, obj) = (0x7000_0011, 0x7100_0011);
        let mut b = buffer(4096, 1, 16);
        b.caps_flags = DSBCAPS_FLAGS::CTRL3D;
        b.ds3d = Some(Default::default());
        lock().buffers.insert(this, b);
        B3::bind(obj, this);
        let at = 0x3000;
        let one = 1f32.to_bits();

        for o in [obj, 0x7200_0000] {
            assert_eq!(B3::GetPosition(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetVelocity(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetConeAngles(&mut ctx, o, 0, at), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetConeAngles(&mut ctx, o, at, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetConeOrientation(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetConeOutsideVolume(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetMinDistance(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetMaxDistance(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetMode(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::GetAllParameters(&mut ctx, o, 0), DSERR_INVALIDPARAM);
            assert_eq!(B3::SetAllParameters(&mut ctx, o, 0, 0), DSERR_INVALIDPARAM);
        }
        // Not a 3D buffer's object: refused, not a panic.
        assert_eq!(
            B3::SetPosition(&mut ctx, 0x7200_0000, one, one, one, 0),
            DSERR_INVALIDPARAM
        );

        // Stored as given, as Wine does (sound3d.c's setters don't check them).
        assert_eq!(B3::SetConeAngles(&mut ctx, obj, 361, 360, 0), DS_OK);
        assert_eq!(B3::SetMode(&mut ctx, obj, 3, 0), DS_OK);
        let mode = 0x3200;
        assert_eq!(B3::GetMode(&mut ctx, obj, mode), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(mode), 3);
        assert_eq!(B3::SetMode(&mut ctx, obj, 0, 0), DS_OK);
        assert_eq!(
            B3::SetConeOutsideVolume(&mut ctx, obj, i32::MAX as u32, 0),
            DS_OK
        );
        // Inside wider than outside, and odd distances: accepted, and mixing them stays finite.
        assert_eq!(B3::SetConeAngles(&mut ctx, obj, 360, 10, 0), DS_OK);
        assert_eq!(B3::SetConeOrientation(&mut ctx, obj, one, 0, 0, 0), DS_OK);
        assert_eq!(
            B3::SetMinDistance(&mut ctx, obj, f32::NAN.to_bits(), 0),
            DS_OK
        );
        assert_eq!(
            B3::SetMaxDistance(&mut ctx, obj, (-5f32).to_bits(), 0),
            DS_OK
        );
        assert_eq!(
            B3::SetPosition(&mut ctx, obj, f32::INFINITY.to_bits(), 0, 0, 0),
            DS_OK
        );
        let mut out = vec![(0f32, 0f32); 64];
        let filter = Filter::new(HOST_RATE, HOST_RATE);
        let mut scratch = Default::default();
        lock().buffers.get_mut(&this).unwrap().playing = true;
        let mem = runtime::Memory::leak_new(1 << 20);
        lock()
            .buffers
            .get_mut(&this)
            .unwrap()
            .mix(&mem, &mut out, &filter, &mut scratch);
        assert!(out.iter().all(|(l, r)| l.is_finite() && r.is_finite()));

        // DS3DBUFFER: the wrong size, then values Wine takes, then one that reads back.
        let params = |ctx: &mut Context, at: u32, size: u32, inside: u32, mode: u32| {
            ctx.memory.write::<u32>(at, size);
            for o in (4..64).step_by(4) {
                ctx.memory.write::<u32>(at.wrapping_add(o), 0);
            }
            ctx.memory.write::<u32>(at.wrapping_add(28), inside);
            ctx.memory.write::<u32>(at.wrapping_add(32), 360);
            ctx.memory.write::<u32>(at.wrapping_add(52), one);
            ctx.memory
                .write::<u32>(at.wrapping_add(56), 100f32.to_bits());
            ctx.memory.write::<u32>(at.wrapping_add(60), mode);
        };
        for size in [0, 63, 65, u32::MAX] {
            params(&mut ctx, at, size, 0, 0);
            assert_eq!(
                B3::SetAllParameters(&mut ctx, obj, at, 0),
                DSERR_INVALIDPARAM,
                "{size}"
            );
        }
        params(&mut ctx, at, 64, 361, 7);
        assert_eq!(B3::SetAllParameters(&mut ctx, obj, at, 0), DS_OK);
        // At the top of the address space: its fields wrap round.
        let top = 0xffff_fff0;
        params(&mut ctx, top, 64, 90, 1);
        assert_eq!(B3::SetAllParameters(&mut ctx, obj, top, 0), DS_OK);
        let back = 0x3100;
        ctx.memory.write::<u32>(back, 32);
        assert_eq!(
            B3::GetAllParameters(&mut ctx, obj, back),
            DSERR_INVALIDPARAM
        );
        ctx.memory.write::<u32>(back, 64);
        assert_eq!(B3::GetAllParameters(&mut ctx, obj, top), DS_OK);
        assert_eq!(B3::GetAllParameters(&mut ctx, obj, back), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(back + 28), 90);
        assert_eq!(ctx.memory.read::<u32>(back + 60), 1);

        // DS3DLISTENER.
        let listener = |ctx: &mut Context, at: u32, size: u32, rolloff: f32, distance: f32| {
            ctx.memory.write::<u32>(at, size);
            for o in (4..64).step_by(4) {
                ctx.memory.write::<u32>(at.wrapping_add(o), 0);
            }
            ctx.memory.write::<u32>(at.wrapping_add(36), one); // front z
            ctx.memory.write::<u32>(at.wrapping_add(44), one); // top y
            ctx.memory
                .write::<u32>(at.wrapping_add(52), distance.to_bits());
            ctx.memory
                .write::<u32>(at.wrapping_add(56), rolloff.to_bits());
            ctx.memory.write::<u32>(at.wrapping_add(60), one);
        };
        // Wine copies the structure without looking at dwSize or the values.
        for (size, rolloff, distance) in [(0, 1.0, 1.0), (64, 11.0, 0.0), (64, f32::NAN, f32::NAN)]
        {
            listener(&mut ctx, at, size, rolloff, distance);
            assert_eq!(
                L3::SetAllParameters(&mut ctx, 0, at, 0),
                DS_OK,
                "{size} {rolloff} {distance}"
            );
        }
        lock()
            .buffers
            .get_mut(&this)
            .unwrap()
            .mix(&mem, &mut out, &filter, &mut scratch);
        assert!(out.iter().all(|(l, r)| l.is_finite() && r.is_finite()));
        assert_eq!(L3::SetAllParameters(&mut ctx, 0, 0, 0), DSERR_INVALIDPARAM);
        listener(&mut ctx, top, 64, 2.0, 1.0);
        assert_eq!(L3::SetAllParameters(&mut ctx, 0, top, 1), DS_OK);
        // Commit on something that isn't the listener: refused; on the listener: done.
        assert_eq!(
            L3::CommitDeferredSettings(&mut ctx, 0x7300_0000),
            DSERR_INVALIDPARAM
        );
        L3::bind(0x7300_0000);
        assert_eq!(L3::CommitDeferredSettings(&mut ctx, 0x7300_0000), DS_OK);
        assert_eq!(get_listener().rolloff_factor, 2.0);
        assert_eq!(
            L3::SetRolloffFactor(&mut ctx, 0, 10.5f32.to_bits(), 0),
            DS_OK
        );
        assert_eq!(
            L3::SetDopplerFactor(&mut ctx, 0, f32::NAN.to_bits(), 0),
            DS_OK
        );
        assert_eq!(L3::SetDistanceFactor(&mut ctx, 0, 0, 0), DS_OK);
        // Front and top parallel: refused (Wine: the angle between them is 0).
        assert_eq!(
            L3::SetOrientation(&mut ctx, 0, 0, 0, one, 0, 0, one, 0),
            DSERR_INVALIDPARAM
        );
        assert_eq!(
            L3::SetOrientation(&mut ctx, 0, 0, 0, one, 0, one, 0, 0),
            DS_OK
        );
        for f in [
            L3::GetPosition as fn(&mut Context, u32, u32) -> u32,
            L3::GetVelocity,
            L3::GetRolloffFactor,
            L3::GetDopplerFactor,
            L3::GetDistanceFactor,
            L3::GetAllParameters,
        ] {
            assert_eq!(f(&mut ctx, 0, 0), DSERR_INVALIDPARAM);
        }
        assert_eq!(L3::GetOrientation(&mut ctx, 0, 0, at), DSERR_INVALIDPARAM);
        ctx.memory.write::<u32>(back, 64);
        assert_eq!(L3::GetAllParameters(&mut ctx, 0, back), DS_OK);
        assert_eq!(f32::from_bits(ctx.memory.read::<u32>(back + 56)), 10.5);
        lock().buffers.remove(&this);
    });
}

/// With tracing (or the bots) on, Unlock reads the regions it's handed: pointers and lengths
/// past the guest memory, or adding up past 4 GB, are skipped instead of panicking; Play's and
/// Release's counters saturate.
#[test]
fn unlock_traced_garbage_regions() {
    in_own_process(
        concat!(module_path!(), "::unlock_traced_garbage_regions"),
        || {
            unsafe { envvar::set_var("THESEUS_DSOUND_TRACE", "1") };
            let mut ctx = context();
            init();
            let end = ctx.memory.bytes.len() as u32;
            let this = 0x7000_0001;
            lock().buffers.insert(this, buffer(4096, 2, 16));
            for (p, n) in [(end - 2, 16), (u32::MAX, 2), (DATA, u32::MAX), (0, 5)] {
                IDirectSoundBuffer::Unlock(&mut ctx, this, p, n, p, n);
            }
            lock().buffers.get_mut(&this).unwrap().plays_total = u32::MAX;
            IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 0);
            assert_eq!(lock().buffers[&this].plays_total, u32::MAX);
            IDirectSoundBuffer::Release(&mut ctx, this);
        },
    );
}

/// A 3D buffer (CTRL3D, MUTE3DATMAXDISTANCE) is the mixer's own: CreateSoundBuffer reports no
/// faked flag for it. Effects (CTRLFX) are still faked, and reported; position notifications are
/// implemented (#0938), so CTRLPOSITIONNOTIFY is not.
#[test]
fn ds3d_buffer_is_not_faked() {
    in_own_process(
        concat!(module_path!(), "::ds3d_buffer_is_not_faked"),
        || {
            report_faked_caps(DSBCAPS_FLAGS::CTRL3D | DSBCAPS_FLAGS::MUTE3DATMAXDISTANCE);
            let snap = crate::faked::snapshot_json();
            assert!(!snap.contains("CreateSoundBuffer"), "{snap}");
            report_faked_caps(DSBCAPS_FLAGS::CTRLFX | DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY);
            let snap = crate::faked::snapshot_json();
            assert!(snap.contains("DSBCAPS_CTRLFX"), "{snap}");
            assert!(!snap.contains("DSBCAPS_CTRLPOSITIONNOTIFY"), "{snap}");
        },
    );
}

// provenance: wine-data dlls/dsound/tests/dsound.c test_hw_buffers (lines 2110-2140); dsound8.c (lines 1030-1046) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The game's hardware 3D voice probe (Blood Money: flags 0x300b4, 32 bytes of 22050 Hz mono
/// 16-bit): a secondary DSBCAPS_LOCHARDWARE buffer is refused with DSERR_UNSUPPORTED (E_NOTIMPL),
/// the out pointer set to NULL and no buffer made, as Wine does. Wine: dlls/dsound/tests/dsound.c
/// test_hw_buffers ("hr == E_NOTIMPL /* don't support hw buffers */"), dsound8.c the same.
#[test]
fn create_hardware_buffer_unsupported() {
    in_own_process(
        concat!(module_path!(), "::create_hardware_buffer_unsupported"),
        || {
            let mut ctx = context();
            init();
            let (desc_at, fmt_at, out) = (0x2000, 0x2100, 0x2200);
            ctx.memory.write(
                fmt_at,
                WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM,
                    nChannels: 1,
                    nSamplesPerSec: 22050,
                    nAvgBytesPerSec: 44100,
                    nBlockAlign: 2,
                    wBitsPerSample: 16,
                    cbSize: 0,
                },
            );
            for flags in [
                0x300b4,
                DSBCAPS_FLAGS::LOCHARDWARE.bits(),
                (DSBCAPS_FLAGS::GETCURRENTPOSITION2
                    | DSBCAPS_FLAGS::LOCHARDWARE
                    | DSBCAPS_FLAGS::CTRLVOLUME)
                    .bits(),
            ] {
                ctx.memory.write(
                    desc_at,
                    DSBUFFERDESC {
                        dwSize: 36,
                        dwFlags: DSBCAPS_FLAGS::from_bits_retain(flags),
                        dwBufferBytes: 32,
                        dwReserved: 0,
                        lpwfxFormat: fmt_at,
                    },
                );
                ctx.memory.write::<u32>(out, 0xdead_beef);
                assert_eq!(
                    IDirectSound::CreateSoundBuffer(&mut ctx, 0, desc_at, out, 0),
                    0x8000_4001,
                    "flags {flags:#x}"
                );
                assert_eq!(ctx.memory.read::<u32>(out), 0, "flags {flags:#x}");
                assert!(lock().buffers.is_empty(), "flags {flags:#x}");
            }
        },
    );
}

// provenance: wine-data dlls/dsound/dsound.c DirectSoundDevice_Create (lines 294-313); tests/dsound.c test_hw_buffers (line 2066) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// IDirectSound::GetCaps reports Wine's device: a software mixer (flags 0xf5f, as Wine's trace
/// of Blood Money shows), one primary buffer, one hardware mixing buffer at most and none free,
/// no hardware 3D buffers; and refuses a DSCAPS smaller than its 96 bytes.
/// Wine: dlls/dsound/dsound.c DirectSoundDevice_Create, IDirectSound8Impl_GetCaps;
/// tests/dsound.c test_hw_buffers (dwPrimaryBuffers == 1).
#[test]
fn device_caps_match_wine() {
    let mut ctx = context();
    let at = 0x2000;
    ctx.memory[at..][..96].fill(0xab);
    ctx.memory.write::<u32>(at, 96);
    assert_eq!(IDirectSound::GetCaps(&mut ctx, 0, at), DS_OK);
    let caps = <DSCAPS>::read_from_prefix(&ctx.memory[at..]).unwrap().0;
    assert_eq!(caps.dwSize, 96);
    assert_eq!(caps.dwFlags, 0xf5f);
    assert_eq!(caps.dwMinSecondarySampleRate, 100);
    assert_eq!(caps.dwMaxSecondarySampleRate, 200_000);
    assert_eq!(caps.dwPrimaryBuffers, 1);
    assert_eq!(
        (
            caps.dwMaxHwMixingAllBuffers,
            caps.dwMaxHwMixingStaticBuffers,
            caps.dwMaxHwMixingStreamingBuffers
        ),
        (1, 1, 1)
    );
    assert_eq!(
        (
            caps.dwFreeHwMixingAllBuffers,
            caps.dwFreeHwMixingStaticBuffers,
            caps.dwFreeHwMixingStreamingBuffers
        ),
        (0, 0, 0)
    );
    assert_eq!(
        [
            caps.dwMaxHw3DAllBuffers,
            caps.dwMaxHw3DStaticBuffers,
            caps.dwMaxHw3DStreamingBuffers,
            caps.dwFreeHw3DAllBuffers,
            caps.dwFreeHw3DStaticBuffers,
            caps.dwFreeHw3DStreamingBuffers,
            caps.dwTotalHwMemBytes,
            caps.dwFreeHwMemBytes,
            caps.dwMaxContigFreeHwMemBytes,
            caps.dwUnlockTransferRateHwBuffers,
            caps.dwPlayCpuOverheadSwBuffers,
        ],
        [0; 11]
    );
    // The reserved fields are the caller's.
    assert_eq!(
        (caps.dwReserved1, caps.dwReserved2),
        (0xabab_abab, 0xabab_abab)
    );

    for size in [0, 4, 95] {
        ctx.memory.write::<u32>(at, size);
        assert_eq!(
            IDirectSound::GetCaps(&mut ctx, 0, at),
            DSERR_INVALIDPARAM,
            "{size}"
        );
    }
    assert_eq!(IDirectSound::GetCaps(&mut ctx, 0, 0), DSERR_INVALIDPARAM);
}

// provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCaps/_GetStatus; dsound.c DirectSoundDevice_DuplicateSoundBuffer (borderline: see plans/PROVENANCE_INVENTORY.md)
/// A buffer's GetCaps says it's in software (Wine ORs in DSBCAPS_LOCSOFTWARE), its GetStatus
/// says so for a placed LOCDEFER buffer, and the primary buffer can't be duplicated (DSERR_INVALIDCALL,
/// NULL out). Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCaps and _GetStatus,
/// dsound.c DirectSoundDevice_DuplicateSoundBuffer.
#[test]
fn buffers_are_software() {
    in_own_process(concat!(module_path!(), "::buffers_are_software"), || {
        let mut ctx = context();
        init();
        let (this, primary) = (0x7000_0001, 0x7000_0002);
        let (caps_at, status_at, out) = (0x2000, 0x2100, 0x2200);

        let mut b = buffer(32, 1, 16);
        b.caps_flags = DSBCAPS_FLAGS::from_bits_retain(0x300b0) | DSBCAPS_FLAGS::LOCDEFER;
        // Placed (AcquireResources or Play): before that Windows reports no location (issue
        // 1365, dsound8_acquire_tests).
        b.placed = true;
        lock().buffers.insert(this, b);
        ctx.memory.write::<u32>(caps_at, 20);
        assert_eq!(IDirectSoundBuffer::GetCaps(&mut ctx, this, caps_at), DS_OK);
        let flags = ctx.memory.read::<u32>(caps_at + 4);
        assert_eq!(flags, 0x300b0 | 0x40000 | 0x8, "{flags:#x}");
        assert_eq!(flags & DSBCAPS_FLAGS::LOCHARDWARE.bits(), 0);

        assert_eq!(
            IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
            DS_OK
        );
        assert_eq!(ctx.memory.read::<u32>(status_at), 0x10); // DSBSTATUS_LOCSOFTWARE

        let mut p = buffer(0, 2, 16);
        p.primary = true;
        p.caps_flags = DSBCAPS_FLAGS::PRIMARYBUFFER | DSBCAPS_FLAGS::LOCSOFTWARE;
        lock().buffers.insert(primary, p);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            IDirectSound::DuplicateSoundBuffer(&mut ctx, 0, primary, out),
            DSERR_INVALIDCALL
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert_eq!(lock().buffers.len(), 2);
    });
}

/// GetCurrentPosition pumps the mixer once per host ms: the first call in a ms does, the rest
/// don't, and calls in the same ms give the same cursors.
#[test]
fn position_pumps_once_a_ms() {
    in_own_process(
        concat!(module_path!(), "::position_pumps_once_a_ms"),
        || {
            assert!(position_pump_due(1000));
            assert!(!position_pump_due(1000));
            assert!(!position_pump_due(1000));
            assert!(position_pump_due(1001));
            assert!(position_pump_due(1000));

            let mut ctx = context();
            init();
            let this = 0x7000_0001;
            let mut b = buffer(4096, 2, 16);
            (b.cursor, b.mixed) = (100.0, 100.0);
            lock().buffers.insert(this, b);
            let (p1, w1, p2, w2) = (0x2000, 0x2004, 0x2008, 0x200c);
            assert_eq!(
                IDirectSoundBuffer::GetCurrentPosition(&mut ctx, this, p1, w1),
                DS_OK
            );
            assert_eq!(
                IDirectSoundBuffer::GetCurrentPosition(&mut ctx, this, p2, w2),
                DS_OK
            );
            assert_eq!(
                (ctx.memory.read::<u32>(p1), ctx.memory.read::<u32>(w1)),
                (ctx.memory.read::<u32>(p2), ctx.memory.read::<u32>(w2))
            );
        },
    );
}

// provenance: wine-informed dlls/dsound/tests/ds3d.c test_primary_3d; buffer.c IDirectSoundBufferImpl_QueryInterface, IKsPropertySetImpl_* (borderline: see plans/PROVENANCE_INVENTORY.md)
/// IDirectSoundBuffer::QueryInterface as Wine's (dsound/tests/ds3d.c test_primary_3d's checks):
/// IUnknown and IDirectSoundBuffer give the buffer itself with one more reference;
/// IKsPropertySet gives an object whose Get/Set/QuerySupport are E_PROP_ID_UNSUPPORTED (refused
/// when its methods aren't registered); IDirectSound3DListener is refused on a buffer.
#[test]
fn buffer_query_interface() {
    in_own_process(concat!(module_path!(), "::buffer_query_interface"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        init();
        let this = 0x7000_0001;
        lock().buffers.insert(this, buffer(64, 2, 16));
        let (riid, out) = (0x2000, 0x2010);
        let iid = |ctx: &mut Context, name: &str| {
            let g = crate::iids::KNOWN
                .iter()
                .find(|k| k.0 == name)
                .map(|k| k.1)
                .unwrap_or_default();
            ctx.memory.write::<[u8; 16]>(riid, g);
        };
        iid(&mut ctx, "IID_IDirectSoundBuffer");
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            DS_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), this);
        assert_eq!(lock().buffers.get(&this).map(|b| b.refs), Some(2));
        iid(&mut ctx, "IID_IDirectSound3DListener");
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            0x8000_4002
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        // Not registered (a compiled program without "dynamic dsound_propset"): refused.
        iid(&mut ctx, "IID_IKsPropertySet");
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            0x8000_4002
        );
        for (i, m) in crate::dsound_propset::IKsPropertySet::EXPORTS
            .iter()
            .enumerate()
        {
            crate::kernel32::register_export(crate::dsound_propset::DLL, m, 0x100 + i as u32);
        }
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            DS_OK
        );
        let ps = ctx.memory.read::<u32>(out);
        assert_ne!(ps, 0);
        use crate::dsound_propset::IKsPropertySet as Ks;
        assert_eq!(Ks::QuerySupport(&mut ctx, ps, riid, 0, out), 0x8007_0490);
        assert_eq!(Ks::Get(&mut ctx, ps, riid, 0, 0, 0, 0, 0, 0), 0x8007_0490);
        assert_eq!(Ks::Release(&mut ctx, ps), 0);
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            DS_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), ps, "one object per buffer");
    });
}

/// As Wine's: a CTRL3D secondary buffer has an IDirectSound3DBuffer, the primary buffer an
/// IDirectSound3DListener, not the other way round; refused while dsound8.rs's methods aren't
/// registered.
#[test]
fn buffer_query_3d_interfaces() {
    in_own_process(
        concat!(module_path!(), "::buffer_query_3d_interfaces"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            init();
            let (secondary, primary) = (0x7000_0001, 0x7000_0101);
            let mut b = buffer(64, 2, 16);
            b.caps_flags = DSBCAPS_FLAGS::CTRL3D;
            b.ds3d = Some(Default::default());
            lock().buffers.insert(secondary, b);
            let mut p = buffer(0, 2, 16);
            p.primary = true;
            p.caps_flags = DSBCAPS_FLAGS::PRIMARYBUFFER | DSBCAPS_FLAGS::CTRL3D;
            lock().buffers.insert(primary, p);
            let (riid, out) = (0x2000, 0x2010);
            let iid = |ctx: &mut Context, name: &str| {
                let g = crate::iids::KNOWN
                    .iter()
                    .find(|k| k.0 == name)
                    .map(|k| k.1)
                    .unwrap_or_default();
                ctx.memory.write::<[u8; 16]>(riid, g);
            };
            let query = |ctx: &mut Context, this: u32, name: &str| {
                iid(ctx, name);
                let hr = IDirectSoundBuffer::QueryInterface(ctx, this, riid, out);
                (hr, ctx.memory.read::<u32>(out))
            };
            const E_NOINTERFACE: u32 = 0x8000_4002;
            assert_eq!(
                query(&mut ctx, secondary, "IID_IDirectSound3DBuffer"),
                (E_NOINTERFACE, 0)
            );
            let mut next = 0x100;
            for exports in [
                crate::dsound8::IDirectSound3DBuffer::EXPORTS,
                crate::dsound8::IDirectSound3DListener::EXPORTS,
            ] {
                for m in exports {
                    crate::kernel32::register_export(crate::dsound8::DLL, m, next);
                    next += 1;
                }
            }
            let (hr, b3d) = query(&mut ctx, secondary, "IID_IDirectSound3DBuffer");
            assert_eq!(hr, DS_OK);
            assert_ne!(b3d, 0);
            assert_eq!(
                query(&mut ctx, secondary, "IID_IDirectSound3DBuffer"),
                (DS_OK, b3d),
                "one 3D object per buffer"
            );
            assert_eq!(
                query(&mut ctx, secondary, "IID_IDirectSound3DListener"),
                (E_NOINTERFACE, 0)
            );
            assert_eq!(
                query(&mut ctx, primary, "IID_IDirectSound3DBuffer"),
                (E_NOINTERFACE, 0)
            );
            let (hr, listener) = query(&mut ctx, primary, "IID_IDirectSound3DListener");
            assert_eq!(hr, DS_OK);
            assert_ne!(listener, 0);
        },
    );
}

/// IDirectSoundBuffer (DirectSound 7) Initialize, Restore and Stop, as Wine's buffer.c: a
/// created buffer is initialized already (DSERR_ALREADYINITIALIZED), Restore is DS_OK (nothing
/// is ever lost), and Stop ends play (GetStatus: not playing) and keeps the play cursor, so a
/// second Stop is DS_OK and a Play resumes from there.
#[test]
fn buffer_initialize_restore_stop() {
    in_own_process(
        concat!(module_path!(), "::buffer_initialize_restore_stop"),
        buffer_initialize_restore_stop_body,
    );
}

fn buffer_initialize_restore_stop_body() {
    let mut ctx = context();
    init();
    let this = 0x7000_0101;
    let (status_at, play_at, write_at) = (0x2000, 0x2100, 0x2104);
    lock().buffers.insert(this, buffer(4096, 2, 16));
    assert_eq!(
        IDirectSoundBuffer::Initialize(&mut ctx, this, 0, 0),
        DSERR_ALREADYINITIALIZED
    );
    assert_eq!(IDirectSoundBuffer::Restore(&mut ctx, this), DS_OK);
    assert_eq!(IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 1), DS_OK);
    assert_eq!(
        IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
        DS_OK
    );
    assert_eq!(ctx.memory.read::<u32>(status_at) & 1, 1); // DSBSTATUS_PLAYING
    // The play cursor has been reported at frame 100 (nothing behind it to hold back): Stop
    // leaves both cursors there (Wine: buffer.c IDirectSoundBufferImpl_Stop sets sec_mixpos =
    // sec_playpos; dsound_stop_tests has the case with frames behind it).
    if let Some(b) = lock().buffers.get_mut(&this) {
        (b.cursor, b.mixed, b.played) = (100.0, 100.0, 100.0);
    }
    assert_eq!(IDirectSoundBuffer::Stop(&mut ctx, this), DS_OK);
    assert_eq!(
        IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
        DS_OK
    );
    assert_eq!(ctx.memory.read::<u32>(status_at) & 1, 0);
    assert_eq!(IDirectSoundBuffer::Stop(&mut ctx, this), DS_OK);
    assert_eq!(
        IDirectSoundBuffer::GetCurrentPosition(&mut ctx, this, play_at, write_at),
        DS_OK
    );
    assert_eq!(ctx.memory.read::<u32>(play_at), 400); // 100 frames of 4 bytes
    lock().buffers.remove(&this);
}

// provenance-begin: wine-informed dlls/dsound/tests/dsound.c (lines 949-966), ds3d8.c (lines 715-725); buffer.c Set/GetVolume/Pan/Frequency/SetCurrentPosition (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Volume, pan and frequency need their DSBCAPS_CTRL* flag (DSERR_CONTROLUNAVAIL), values out
/// of range are DSERR_INVALIDPARAM, and a position at or past the end is E_INVALIDARG, as
/// Wine's buffer.c (dsound.c 949-966 and ds3d8.c 722-725 check them).
#[test]
fn buffer_controls_as_wine() {
    in_own_process(
        concat!(module_path!(), "::buffer_controls_as_wine"),
        buffer_controls_as_wine_body,
    );
}

fn buffer_controls_as_wine_body() {
    let mut ctx = context();
    init();
    let (plain, ctrl, out) = (0x7000_0201, 0x7000_0202, 0x2000);
    lock().buffers.insert(plain, buffer(4096, 2, 16));
    let mut b = buffer(4096, 2, 16);
    b.caps_flags =
        DSBCAPS_FLAGS::CTRLVOLUME | DSBCAPS_FLAGS::CTRLPAN | DSBCAPS_FLAGS::CTRLFREQUENCY;
    lock().buffers.insert(ctrl, b);
    use IDirectSoundBuffer as B;
    assert_eq!(B::GetPan(&mut ctx, plain, out), DSERR_CONTROLUNAVAIL);
    assert_eq!(B::SetPan(&mut ctx, plain, 0), DSERR_CONTROLUNAVAIL);
    assert_eq!(B::SetPan(&mut ctx, plain, 20000), DSERR_INVALIDPARAM);
    assert_eq!(B::GetVolume(&mut ctx, plain, out), DSERR_CONTROLUNAVAIL);
    assert_eq!(B::SetVolume(&mut ctx, plain, 0), DSERR_CONTROLUNAVAIL);
    assert_eq!(
        B::SetFrequency(&mut ctx, plain, 22050),
        DSERR_CONTROLUNAVAIL
    );
    assert_eq!(B::SetPan(&mut ctx, ctrl, -500), DS_OK);
    assert_eq!(B::GetPan(&mut ctx, ctrl, out), DS_OK);
    assert_eq!(ctx.memory.read::<i32>(out), -500);
    assert_eq!(B::SetVolume(&mut ctx, ctrl, 1), DSERR_INVALIDPARAM);
    assert_eq!(B::SetVolume(&mut ctx, ctrl, -10001), DSERR_INVALIDPARAM);
    assert_eq!(B::SetVolume(&mut ctx, ctrl, -300), DS_OK);
    assert_eq!(B::GetVolume(&mut ctx, ctrl, 0), DSERR_INVALIDPARAM);
    assert_eq!(B::SetFrequency(&mut ctx, ctrl, 11025), DS_OK);
    assert_eq!(
        B::SetCurrentPosition(&mut ctx, ctrl, 4096),
        DSERR_INVALIDPARAM
    );
    assert_eq!(B::SetCurrentPosition(&mut ctx, ctrl, 4095), DS_OK);
    lock().buffers.remove(&plain);
    lock().buffers.remove(&ctrl);
}
// provenance-end

/// IDirectSound::QueryInterface as Wine's (dsound/tests/dsound.c IDirectSound_test:90-102 and
/// dsound8.c IDirectSound8_test:71-84): IUnknown and IDirectSound give the object on both kinds;
/// IDirectSound8 is E_NOINTERFACE on a DirectSoundCreate object, S_OK on a DirectSoundCreate8 one;
/// a NULL out pointer is E_INVALIDARG (dsound.c:617-620).
// provenance: wine-data dlls/dsound/tests/dsound.c IDirectSound_test
#[test]
fn direct_sound_query_interface() {
    in_own_process(
        concat!(module_path!(), "::direct_sound_query_interface"),
        || {
            let mut ctx = context();
            init();
            let (riid, out, ds, ds8) = (0x2000, 0x2010, 0x2100, 0x2200);
            let ds8_vtable = 0x5000;
            unsafe { *std::ptr::addr_of_mut!(crate::dsound8::IDirectSound8::VTABLE) = ds8_vtable };
            ctx.memory.write::<u32>(ds, 0x5100); // an IDirectSound vtable
            ctx.memory.write::<u32>(ds8, ds8_vtable);
            let iid = |ctx: &mut Context, name: &str| {
                let g = crate::iids::KNOWN
                    .iter()
                    .find(|k| k.0 == name)
                    .map(|k| k.1)
                    .unwrap_or_default();
                ctx.memory.write::<[u8; 16]>(riid, g);
            };
            for (name, on_ds, on_ds8) in [
                ("IID_IUnknown", DS_OK, DS_OK),
                ("IID_IDirectSound", DS_OK, DS_OK),
                ("IID_IDirectSound8", 0x8000_4002, DS_OK),
            ] {
                iid(&mut ctx, name);
                for (this, want) in [(ds, on_ds), (ds8, on_ds8)] {
                    ctx.memory.write::<u32>(out, 0xdead);
                    assert_eq!(
                        IDirectSound::QueryInterface(&mut ctx, this, riid, out),
                        want,
                        "{name} on {this:#x}"
                    );
                    let got = ctx.memory.read::<u32>(out);
                    assert_eq!(got, if want == DS_OK { this } else { 0 }, "{name}");
                }
            }
            assert_eq!(
                IDirectSound::QueryInterface(&mut ctx, ds, riid, 0),
                0x8007_0057
            );
        },
    );
}

/// IDirectSound3DBuffer has its own reference count, and its buffer lives until both counts are 0
/// (Wine: dsound/tests/dsound.c:376-387 — QueryInterface then AddRef is 2, and the buffer's own
/// AddRef is 2 too; ds3d.c:690 — the 3D interface released to 0; sound3d.c:406-430 numIfaces).
/// IDirectSound3DListener: its own count, and QueryInterface is the primary buffer's
/// (ds3d.c:1199-1229: IDirectSoundBuffer gives the primary, released back to 1; the listener
/// released to 0; an unknown IID refused).
// provenance: wine-data dlls/dsound/tests/ds3d.c test_secondary
#[test]
fn ds3d_reference_counts() {
    in_own_process(concat!(module_path!(), "::ds3d_reference_counts"), || {
        use crate::dsound8::{IDirectSound3DBuffer as B3, IDirectSound3DListener as L3};
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        init();
        unsafe {
            *std::ptr::addr_of_mut!(B3::VTABLE) = 0x5000;
            *std::ptr::addr_of_mut!(L3::VTABLE) = 0x5100;
        }
        let (this, primary, riid, out) = (0x7000_0021, 0x7000_0031, 0x2000, 0x2010);
        let mut b = buffer(64, 1, 16);
        b.caps_flags = DSBCAPS_FLAGS::CTRL3D;
        b.ds3d = Some(Default::default());
        lock().buffers.insert(this, b);
        let mut p = buffer(64, 2, 16);
        p.primary = true;
        lock().buffers.insert(primary, p);
        let iid = |ctx: &mut Context, name: &str| {
            let g = crate::iids::KNOWN
                .iter()
                .find(|k| k.0 == name)
                .map(|k| k.1)
                .unwrap_or_default();
            ctx.memory.write::<[u8; 16]>(riid, g);
        };

        iid(&mut ctx, "IID_IDirectSound3DBuffer");
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, this, riid, out),
            DS_OK
        );
        let b3 = ctx.memory.read::<u32>(out);
        assert_ne!(b3, 0);
        assert_eq!(B3::AddRef(&mut ctx, b3), 2, "dsound.c:381");
        assert_eq!(
            IDirectSoundBuffer::AddRef(&mut ctx, this),
            2,
            "dsound.c:385"
        );
        // The buffer's own interfaces released: it stays while its 3D interface is held.
        assert_eq!(IDirectSoundBuffer::Release(&mut ctx, this), 1);
        assert_eq!(IDirectSoundBuffer::Release(&mut ctx, this), 0);
        assert!(
            lock().buffers.contains_key(&this),
            "kept by its 3D interface"
        );
        assert_eq!(B3::Release(&mut ctx, b3), 1);
        assert_eq!(B3::Release(&mut ctx, b3), 0, "ds3d.c:690");
        assert!(
            !lock().buffers.contains_key(&this),
            "both counts 0: destroyed"
        );
        assert_eq!(
            B3::AddRef(&mut ctx, b3),
            0,
            "the 3D object went with its buffer"
        );

        iid(&mut ctx, "IID_IDirectSound3DListener");
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, primary, riid, out),
            DS_OK
        );
        let l3 = ctx.memory.read::<u32>(out);
        assert_ne!(l3, 0);
        iid(&mut ctx, "IID_IDirectSoundBuffer");
        assert_eq!(L3::QueryInterface(&mut ctx, l3, riid, out), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(out), primary, "ds3d.c:1205");
        assert_eq!(
            IDirectSoundBuffer::Release(&mut ctx, primary),
            1,
            "ds3d.c:1210"
        );
        iid(&mut ctx, "IID_IDirectSoundNotify");
        assert_eq!(L3::QueryInterface(&mut ctx, l3, riid, out), 0x8000_4002);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert_eq!(L3::Release(&mut ctx, l3), 0, "ds3d.c:1227");
        // A secondary buffer (through IDirectSoundBuffer8) has no listener (Wine buffer.c:930),
        // and asking doesn't make it the listener's buffer.
        let second = 0x7000_0041;
        lock().buffers.insert(second, buffer(64, 1, 16));
        iid(&mut ctx, "IID_IDirectSound3DListener");
        assert_eq!(
            crate::dsound8::IDirectSoundBuffer8::QueryInterface(&mut ctx, second, riid, out),
            0x8000_4002
        );
        iid(&mut ctx, "IID_IDirectSoundBuffer");
        assert_eq!(L3::QueryInterface(&mut ctx, l3, riid, out), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(out), primary, "still the primary's");
    });
}
