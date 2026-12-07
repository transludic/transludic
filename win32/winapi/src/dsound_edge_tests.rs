//! DirectSound buffers of degenerate sizes: 0 to 3 bytes (no whole frame), 1 frame, and Lock,
//! Unlock, Play and the cursors on them, with offsets and lengths past the end.

use super::*;
use crate::test_util::{context, in_own_process};

const DATA: u32 = 0x4000;

fn buffer(size: u32, channels: u32, bits: u32) -> Buffer {
    Buffer {
        refs: 1,
        addr: DATA,
        size,
        format: WaveFormat {
            channels,
            bits,
            rate: 22050,
        },
        primary: false,
        caps_flags: DSBCAPS_FLAGS::empty(),
        playing: false,
        looping: false,
        cursor: 0.0,
        mixed: 0.0,
        volume: 0,
        pan: 0,
        refills: 0,
        ahead: 0.0,
        trace: Trace::default(),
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
    let mut ctx = context();
    let (desc_at, out) = (0x2000, 0x2100);
    for bytes in [0, 1, 3, 0x1000_0000, u32::MAX] {
        ctx.memory.write(
            desc_at,
            DSBUFFERDESC {
                dwSize: 20,
                dwFlags: DSBCAPS_FLAGS::empty(),
                dwBufferBytes: bytes,
                dwReserved: 0,
                lpwfxFormat: 0,
            },
        );
        assert_eq!(
            IDirectSound::CreateSoundBuffer(&mut ctx, 0, desc_at, out, 0),
            DSERR_INVALIDPARAM,
            "{bytes} bytes"
        );
    }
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
                            assert_eq!(hr, DS_OK);
                            let (a1, n1) = (ctx.memory.read::<u32>(p1), ctx.memory.read::<u32>(b1));
                            let (a2, n2) = (ctx.memory.read::<u32>(p2), ctx.memory.read::<u32>(b2));
                            let what = format!("{size} B, Lock({offset}, {bytes}, {flags:?})");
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

/// With tracing (or the bots) on, Unlock reads the regions it's handed: pointers and lengths
/// past the guest memory, or adding up past 4 GB, are skipped instead of panicking; Play's and
/// Release's counters saturate.
#[test]
fn unlock_traced_garbage_regions() {
    in_own_process(
        concat!(module_path!(), "::unlock_traced_garbage_regions"),
        || {
            unsafe { std::env::set_var("THESEUS_DSOUND_TRACE", "1") };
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
