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
                            if plain && offset < size && bytes <= size {
                                assert_eq!(hr, DS_OK, "{what}");
                                // The first region is at the cursor even when empty.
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
