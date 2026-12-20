// SPDX-License-Identifier: LGPL-2.1-or-later
//! CreateSoundBuffer's checks of a buffer description, ported from Wine 12's
//! dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer (Copyright the Wine project authors;
//! LGPL-2.1-or-later): the same checks in the same order, so the same error for a description
//! with more than one fault. Kept in this file so it can be replaced as a unit.
// provenance-file: wine-port dlls/dsound/dsound.c (LGPL-2.1-or-later)

use super::*;

/// The buffer description's rules before a buffer is made: a primary buffer takes no format and
/// no DSBCAPS_CTRLFX; a secondary one needs a format we can mix (PCM, IEEE float, or
/// WAVE_FORMAT_EXTENSIBLE of either), consistent (whole bytes per sample, channels, a rate, a
/// byte rate, nBlockAlign = channels * bytes), two channels at most unless extensible, and an
/// extensible one with the 22 extra bytes (more only as a full WAVEFORMATEXTENSIBLE of PCM or
/// float: DSERR_CONTROLUNAVAIL otherwise), a PCM or float SubFormat, and wValidBitsPerSample
/// no more than wBitsPerSample.
// Wine: dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer (its checks, in this order)
pub(super) fn check_desc(ctx: &Context, desc: &DSBUFFERDESC) -> Result<(), u32> {
    const E_NOTIMPL: u32 = 0x8000_4001;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
    // KSDATAFORMAT_SUBTYPE_PCM and _IEEE_FLOAT: {0000000n-0000-0010-8000-00aa00389b71}.
    const SUBTYPE_TAIL: [u8; 12] = [0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    if !desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER)
        && desc.dwFlags.contains(DSBCAPS_FLAGS::LOCHARDWARE)
    {
        return Ok(()); // refused below (DSERR_UNSUPPORTED), as Wine's next check
    }
    if desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER) {
        if desc.lpwfxFormat != 0 || desc.dwFlags.contains(DSBCAPS_FLAGS::CTRLFX) {
            // A format, or DSBCAPS_CTRLFX.
            return Err(DSERR_INVALIDPARAM);
        }
        return Ok(());
    }
    if desc.lpwfxFormat == 0 {
        return Err(DSERR_INVALIDPARAM);
    }
    let Some(fmt) = crate::Ptr::<WAVEFORMATEX>::new(desc.lpwfxFormat).read(&ctx.memory) else {
        crate::guest::bad_pointer("IDirectSound::CreateSoundBuffer", desc.lpwfxFormat);
        return Err(DSERR_INVALIDPARAM);
    };
    let (tag, channels, rate, avg, align, bits, cb) = (
        fmt.wFormatTag,
        fmt.nChannels,
        fmt.nSamplesPerSec,
        fmt.nAvgBytesPerSec,
        fmt.nBlockAlign,
        fmt.wBitsPerSample,
        fmt.cbSize,
    );
    if tag != WAVE_FORMAT_PCM && tag != WAVE_FORMAT_IEEE_FLOAT && tag != WAVE_FORMAT_EXTENSIBLE {
        return Err(E_NOTIMPL);
    }
    if bits < 8
        || bits % 8 != 0
        || channels == 0
        || rate == 0
        || avg == 0
        || u32::from(align) != u32::from(channels).saturating_mul(u32::from(bits >> 3))
    {
        return Err(DSERR_INVALIDPARAM);
    }
    if channels > 2 && tag != WAVE_FORMAT_EXTENSIBLE {
        return Err(DSERR_INVALIDPARAM);
    }
    if tag == WAVE_FORMAT_EXTENSIBLE {
        // WAVEFORMATEXTENSIBLE: 22 bytes after the WAVEFORMATEX (40 in all).
        if cb < 22 {
            return Err(DSERR_INVALIDPARAM);
        }
        let ext = crate::guest::bytes(&ctx.memory, desc.lpwfxFormat.wrapping_add(18), 22)
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        let valid_bits = ext.get(..2).map_or(0, |b| {
            b.iter().rev().fold(0u16, |a, &x| (a << 8) | u16::from(x))
        });
        let sub = ext.get(6..22).unwrap_or_default();
        let known = sub.get(4..) == Some(&SUBTYPE_TAIL[..])
            && sub.get(1..4) == Some(&[0, 0, 0][..])
            && matches!(sub.first(), Some(1 | 3));
        if cb > 22 && !(known && cb == 40) {
            return Err(DSERR_CONTROLUNAVAIL);
        }
        if !known {
            if sub.iter().any(|&b| b != 0) {
                crate::faked::faked!(
                    "dsound",
                    "CreateSoundBuffer: a WAVE_FORMAT_EXTENSIBLE SubFormat other than PCM/float: DSERR_INVALIDPARAM (as Wine)"
                );
            }
            return Err(DSERR_INVALIDPARAM);
        }
        if valid_bits > bits {
            return Err(DSERR_INVALIDPARAM);
        }
    }
    Ok(())
}
