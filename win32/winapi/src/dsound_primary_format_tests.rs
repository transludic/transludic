//! The primary buffer's SetFormat refusals, ported from Wine's dlls/dsound/tests/dsound.c
//! perform_invalid_fmt_tests (lines 1297-1546): E_INVALIDARG for inconsistent formats,
//! DSERR_ALLOCATED for 4 or 6 channels of plain PCM, S_OK for a byte rate that is off by one;
//! and DSERR_PRIOLEVELNEEDED at DSSCL_NORMAL (Wine: primary.c primarybuffer_SetFormat).

use super::*;
use crate::test_util::{context, in_own_process};

fn wfx(tag: u16, ch: u16, bits: u16, avg_delta: i32) -> WAVEFORMATEX {
    let align = ch * bits / 8;
    WAVEFORMATEX {
        wFormatTag: tag,
        nChannels: ch,
        nSamplesPerSec: 44100,
        nAvgBytesPerSec: (44100 * u32::from(align)).wrapping_add_signed(avg_delta),
        nBlockAlign: align,
        wBitsPerSample: bits,
        cbSize: 0,
    }
}

#[test]
fn primary_format_refusals_as_wine() {
    in_own_process(
        concat!(module_path!(), "::primary_format_refusals_as_wine"),
        || {
            let ctx = context();
            let (at, buf) = (0x2400, 0x2500);
            const E_INVALIDARG: u32 = 0x8007_0057;
            const DSERR_ALLOCATED: u32 = 0x8878_000a;
            let check = |f: WAVEFORMATEX| check_primary_format(&ctx, buf, at, &f);
            assert_eq!(check(wfx(1, 0, 16, 0)), Err(E_INVALIDARG));
            assert_eq!(check(wfx(1, 2, 0, 0)), Err(E_INVALIDARG));
            assert_eq!(check(wfx(1, 2, 12, 0)), Err(E_INVALIDARG));
            let mut f = wfx(1, 2, 16, 0);
            f.nSamplesPerSec = 0;
            assert_eq!(check(f), Err(E_INVALIDARG));
            let mut f = wfx(1, 2, 16, 0);
            f.nBlockAlign = 5;
            assert_eq!(check(f), Err(E_INVALIDARG));
            assert_eq!(check(wfx(1, 2, 16, 1)), Ok(()));
            assert_eq!(check(wfx(1, 2, 16, -1)), Ok(()));
            assert_eq!(check(wfx(6, 2, 16, 0)), Ok(())); // WAVE_FORMAT_ALAW
            assert_eq!(check(wfx(1, 4, 16, 0)), Err(DSERR_ALLOCATED));
            assert_eq!(check(wfx(1, 6, 16, 0)), Err(DSERR_ALLOCATED));
            // The device's level: DSSCL_NORMAL refuses, DSSCL_PRIORITY takes it.
            device::register(0x2100, true);
            device::set_primary(0x2100, buf);
            assert_eq!(check(wfx(1, 2, 16, 0)), Err(DSERR_PRIOLEVELNEEDED));
            device::set_priolevel(0x2100, device::DSSCL_PRIORITY);
            assert_eq!(check(wfx(1, 2, 16, 0)), Ok(()));
        },
    );
}
