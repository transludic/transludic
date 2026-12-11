//! GetFormat hands back the format as it was given (issue 1340). Ported from Wine's
//! dlls/dsound/tests/dsound.c perform_invalid_fmt_tests (lines 1376-1546, attribution only): the
//! primary buffer after SetFormat, and a secondary buffer after CreateSoundBuffer, report the byte
//! rate, tag and WAVEFORMATEXTENSIBLE tail they got (Wine: primary.c DSOUND_CopyFormat,
//! PrimaryBufferImpl_GetFormat, buffer.c IDirectSoundBufferImpl_GetFormat).

use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context, in_own_process};

const PRIMARY: u32 = 0x7200_0001;
const FMT: u32 = 0x2400;
const OUT: u32 = 0x2600;
const WRITTEN: u32 = 0x2800;
const WAVE_FORMAT_ALAW: u16 = 6;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
/// KSDATAFORMAT_SUBTYPE_PCM, {00000001-0000-0010-8000-00aa00389b71}.
const SUBTYPE_PCM: [u8; 16] = [
    1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
];

/// A WAVEFORMATEX (or, with `ext` = Some((valid bits, mask)), a WAVEFORMATEXTENSIBLE) as bytes.
fn wfx(tag: u16, ch: u16, bits: u16, avg_delta: i32, ext: Option<(u16, u32)>) -> Vec<u8> {
    let align = ch * bits / 8;
    let avg = (44100 * u32::from(align)).wrapping_add_signed(avg_delta);
    let mut v = Vec::new();
    v.extend(tag.to_le_bytes());
    v.extend(ch.to_le_bytes());
    v.extend(44100u32.to_le_bytes());
    v.extend(avg.to_le_bytes());
    v.extend(align.to_le_bytes());
    v.extend(bits.to_le_bytes());
    v.extend(u16::from(ext.is_some()).wrapping_mul(22).to_le_bytes());
    if let Some((valid, mask)) = ext {
        v.extend(valid.to_le_bytes());
        v.extend(mask.to_le_bytes());
        v.extend(SUBTYPE_PCM);
    }
    v
}

fn get_format(ctx: &mut Context, this: u32, cap: u32) -> (u32, Vec<u8>, u32) {
    for i in 0..64 {
        ctx.memory.write::<u8>(OUT + i, 0xcc);
    }
    ctx.memory.write::<u32>(WRITTEN, 0xdead);
    let hr = IDirectSoundBuffer::GetFormat(ctx, this, OUT, cap, WRITTEN);
    let bytes = (0..cap.min(64))
        .map(|i| ctx.memory.read::<u8>(OUT + i))
        .collect();
    (hr, bytes, ctx.memory.read::<u32>(WRITTEN))
}

fn put(ctx: &mut Context, bytes: &[u8]) {
    for (i, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(FMT + i as u32, *b);
    }
}

/// dsound.c:1376-1546, primary: what SetFormat took comes back from GetFormat byte for byte.
#[test]
fn primary_get_format_echoes_set_format() {
    in_own_process(
        concat!(module_path!(), "::primary_get_format_echoes_set_format"),
        || {
            let mut ctx = context();
            init();
            let mut p = buffer(0, 2, 16);
            p.primary = true;
            p.addr = 0;
            lock().buffers.insert(PRIMARY, p);
            for f in [
                wfx(WAVE_FORMAT_PCM, 2, 16, 1, None),
                wfx(WAVE_FORMAT_PCM, 2, 16, -1, None),
                wfx(WAVE_FORMAT_ALAW, 2, 16, 0, None),
                wfx(WAVE_FORMAT_EXTENSIBLE, 2, 16, 0, Some((0, 3))),
                wfx(WAVE_FORMAT_EXTENSIBLE, 2, 24, 0, Some((20, 3))),
            ] {
                put(&mut ctx, &f);
                assert_eq!(IDirectSoundBuffer::SetFormat(&mut ctx, PRIMARY, FMT), DS_OK);
                let n = f.len() as u32;
                let (hr, got, written) = get_format(&mut ctx, PRIMARY, 40);
                assert_eq!(hr, DS_OK);
                assert_eq!(written, n);
                assert_eq!(&got[..f.len()], &f[..], "format {:x?}", &f[..2]);
            }
        },
    );
}

/// PCM is copied as a PCMWAVEFORMAT with cbSize 0 and the block size worked out (Wine:
/// primary.c DSOUND_CopyFormat); GetFormat's size checks are Wine's: a NULL format reports the
/// size, which needs the written pointer; too small a buffer is DSERR_INVALIDPARAM, the primary
/// writing 0 (PrimaryBufferImpl_GetFormat), a secondary copying what fits
/// (IDirectSoundBufferImpl_GetFormat).
#[test]
fn get_format_sizes_as_wine() {
    in_own_process(
        concat!(module_path!(), "::get_format_sizes_as_wine"),
        || {
            let mut ctx = context();
            init();
            let mut p = buffer(0, 2, 16);
            p.primary = true;
            p.addr = 0;
            lock().buffers.insert(PRIMARY, p);
            let mut f = wfx(WAVE_FORMAT_PCM, 2, 16, 0, None);
            f[16] = 9; // cbSize ignored for PCM
            put(&mut ctx, &f);
            assert_eq!(IDirectSoundBuffer::SetFormat(&mut ctx, PRIMARY, FMT), DS_OK);
            let (hr, got, written) = get_format(&mut ctx, PRIMARY, 18);
            assert_eq!((hr, written), (DS_OK, 18));
            assert_eq!(&got[16..18], &[0, 0]);
            let (hr, _, written) = get_format(&mut ctx, PRIMARY, 17);
            assert_eq!((hr, written), (DSERR_INVALIDPARAM, 0));
            ctx.memory.write::<u32>(WRITTEN, 0);
            assert_eq!(
                IDirectSoundBuffer::GetFormat(&mut ctx, PRIMARY, 0, 0, WRITTEN),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(WRITTEN), 18);
            assert_eq!(
                IDirectSoundBuffer::GetFormat(&mut ctx, PRIMARY, 0, 0, 0),
                DSERR_INVALIDPARAM
            );

            // A secondary buffer: too small a buffer gets what fits.
            let sec = PRIMARY + 0x10;
            let mut s = buffer(64, 2, 16);
            s.raw_format = wfx(WAVE_FORMAT_EXTENSIBLE, 2, 16, 0, Some((16, 3)));
            let want = s.raw_format.clone();
            lock().buffers.insert(sec, s);
            let (hr, got, written) = get_format(&mut ctx, sec, 20);
            assert_eq!((hr, written), (DSERR_INVALIDPARAM, 20));
            assert_eq!(&got[..20], &want[..20]);
            let (hr, got, written) = get_format(&mut ctx, sec, 40);
            assert_eq!((hr, written), (DS_OK, 40));
            assert_eq!(got, want);
        },
    );
}
