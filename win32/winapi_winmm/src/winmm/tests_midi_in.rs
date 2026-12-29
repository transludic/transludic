use crate::winmm::*;

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_BADDEVICEID: u32 = 2;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_BADERRNUM: u32 = 9;
const MMSYSERR_INVALPARAM: u32 = 11;

#[test]
fn midi_in_and_wide_error_text_and_mci_error_string() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // midiInGetDevCapsA / W and midiOutGetDevCapsW
    assert_eq!(midiInGetDevCapsA(ctx, 0, 0, 44), MMSYSERR_INVALPARAM);
    assert_eq!(midiInGetDevCapsA(ctx, 0, 0x2000, 44), MMSYSERR_BADDEVICEID);
    assert_eq!(midiInGetDevCapsW(ctx, 0, 0, 76), MMSYSERR_INVALPARAM);
    assert_eq!(midiInGetDevCapsW(ctx, 0, 0x2000, 76), MMSYSERR_BADDEVICEID);
    assert_eq!(midiOutGetDevCapsW(ctx, 0, 0, 84), MMSYSERR_INVALPARAM);
    assert_eq!(midiOutGetDevCapsW(ctx, 0, 0x2000, 84), MMSYSERR_BADDEVICEID);

    // midiIn handle operations all reject handles when no MIDI input device is open.
    assert_eq!(midiInStart(ctx, 0x1234), MMSYSERR_INVALHANDLE);
    assert_eq!(midiInStop(ctx, 0x1234), MMSYSERR_INVALHANDLE);
    assert_eq!(midiInReset(ctx, 0x1234), MMSYSERR_INVALHANDLE);
    assert_eq!(
        midiInPrepareHeader(ctx, 0x1234, 0x2000, 64),
        MMSYSERR_INVALHANDLE
    );
    assert_eq!(
        midiInUnprepareHeader(ctx, 0x1234, 0x2000, 64),
        MMSYSERR_INVALHANDLE
    );
    assert_eq!(
        midiInAddBuffer(ctx, 0x1234, 0x2000, 64),
        MMSYSERR_INVALHANDLE
    );
    assert_eq!(midiInMessage(ctx, 0x1234, 0, 0, 0), MMSYSERR_INVALHANDLE);
    assert_eq!(midiInGetID(ctx, 0x1234, 0), MMSYSERR_INVALPARAM);
    assert_eq!(midiInGetID(ctx, 0x1234, 0x2000), MMSYSERR_INVALHANDLE);

    // Wide error texts (waveOutGetErrorTextW, waveInGetErrorTextW, midiOutGetErrorTextW, midiInGetErrorTextA/W)
    let buf = 0x3000;
    assert_eq!(waveOutGetErrorTextW(ctx, 0, 0, 64), MMSYSERR_INVALPARAM);
    assert_eq!(waveOutGetErrorTextW(ctx, 0, buf, 0), MMSYSERR_NOERROR);
    assert_eq!(waveOutGetErrorTextW(ctx, 999, buf, 64), MMSYSERR_BADERRNUM);
    assert_eq!(waveOutGetErrorTextW(ctx, 2, buf, 64), MMSYSERR_NOERROR);
    assert_ne!(ctx.memory.read::<u16>(buf), 0);

    // Truncation to size 4 writes 3 UTF-16 units + NUL.
    assert_eq!(waveInGetErrorTextW(ctx, 33, buf, 4), MMSYSERR_NOERROR);
    assert_ne!(ctx.memory.read::<u16>(buf), 0);
    assert_eq!(ctx.memory.read::<u16>(buf + 6), 0);

    assert_eq!(midiInGetErrorTextA(ctx, 64, buf, 64), MMSYSERR_NOERROR);
    assert_ne!(ctx.memory.read::<u8>(buf), 0);
    assert_eq!(midiInGetErrorTextW(ctx, 64, buf, 64), MMSYSERR_NOERROR);
    assert_ne!(ctx.memory.read::<u16>(buf), 0);
    assert_eq!(midiOutGetErrorTextW(ctx, 65, buf, 64), MMSYSERR_NOERROR);
    assert_ne!(ctx.memory.read::<u16>(buf), 0);

    // mciGetErrorStringA / W
    assert!(!mciGetErrorStringA(ctx, 257, 0, 64));
    assert!(!mciGetErrorStringA(ctx, 257, buf, 0));
    assert!(!mciGetErrorStringA(ctx, 0, buf, 64));
    assert!(!mciGetErrorStringA(ctx, 999, buf, 64));
    assert!(mciGetErrorStringA(ctx, 257, buf, 64));
    assert_ne!(ctx.memory.read::<u8>(buf), 0);

    // Truncation for mciGetErrorStringA / W
    assert!(mciGetErrorStringA(ctx, 263, buf, 5));
    assert_eq!(ctx.memory.read::<u8>(buf + 4), 0);
    assert!(mciGetErrorStringW(ctx, 263, buf, 5));
    assert_ne!(ctx.memory.read::<u16>(buf), 0);
    assert_eq!(ctx.memory.read::<u16>(buf + 8), 0);
}
