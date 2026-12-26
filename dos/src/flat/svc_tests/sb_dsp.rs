//! DSP commands' argument bytes and timing (issues 1787, 1788). Sources: Creative's "Sound
//! Blaster Series Hardware Programming Guide" (DSP command table: 80h takes the silence length
//! - 1 as two bytes and ends with an 8-bit interrupt; time constant = 256 - 1000000 /
//! (channels * rate)) and Creative's SB16 ASP notes (04h: 1 byte, 05h: 2, 0Eh: 2, 0Fh: 1).

use super::*;
use crate::flat::sb;

fn dsp(c: &mut Context, bytes: &[u8]) {
    for &b in bytes {
        crate::out(c, 0x22c, b);
    }
}

fn ctx() -> Context {
    let mem = Memory::leak_new(crate::REAL_MEMORY);
    let mut c = Context::new(
        CPU::default(),
        0,
        1,
        mem,
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    crate::out(&mut c, 0x226, 1);
    crate::out(&mut c, 0x226, 0);
    let _ = crate::in_(&mut c, 0x22a); // the reset's AAh
    c
}

/// 80h with its two length bytes: the bytes aren't run as commands (here a 40h high byte would
/// take the following E1h as its time constant), and the silence block ends with an 8-bit
/// interrupt.
#[test]
fn silence_block_takes_its_length_and_raises_irq() {
    run(|| {
        let mut c = ctx();
        // Length - 1 = 401Fh: low byte 1Fh, high 40h (the time constant command).
        dsp(&mut c, &[0x80, 0x1f, 0x40]);
        // E1h now is a command of its own: version 4.05.
        dsp(&mut c, &[0xe1]);
        assert_eq!(
            crate::in_(&mut c, 0x22a),
            4,
            "E1h answered (40h ate it otherwise)"
        );
        assert_eq!(crate::in_(&mut c, 0x22a), 5);
        let st = &mut *state();
        let sb: &mut sb::SoundBlaster = &mut st.sb;
        assert!(!sb.irq_pending(), "no interrupt before the silence played");
        sb.pump(&c.memory, 11_932);
        assert_eq!(sb.last_sent().len(), 0x4020, "the silence's frames");
        assert!(sb.last_sent().iter().all(|f| *f == (0, 0)));
        assert!(
            sb.take_irq(),
            "the silence block's end raised the interrupt"
        );
        assert!(sb.irq_pending());
    });
}

/// ASP commands 04h (1 byte), 05h (2), 0Eh (2), 0Fh (1): their arguments aren't commands.
#[test]
fn asp_command_arguments_consumed() {
    run(|| {
        let mut c = ctx();
        // Each argument is E1h: run as a command it would queue 04h 05h.
        dsp(
            &mut c,
            &[0x04, 0xe1, 0x05, 0xe1, 0xe1, 0x0e, 0xe1, 0xe1, 0x0f, 0xe1],
        );
        let st = &mut *state();
        let sb: &mut sb::SoundBlaster = &mut st.sb;
        assert!(!sb.dsp_output_pending(), "an argument byte ran as E1h");
    });
}

/// SB Pro stereo through the time constant: 40h's rate counts both channels' samples, so
/// tc E9h (233: 43478 samples/s) is 21739 frames/s.
#[test]
fn time_constant_stereo_rate_is_per_frame() {
    run(|| {
        let mut c = ctx();
        crate::out(&mut c, 0x224, 0x0e);
        crate::out(&mut c, 0x225, 0x02); // SB Pro mixer: stereo
        dsp(&mut c, &[0x40, 233, 0x48, 0xff, 0x00, 0x1c]);
        assert_eq!(state().sb.play_rate(), Some(1_000_000 / 23 / 2));
        // 41h gives the frame rate itself.
        dsp(&mut c, &[0x41, 0x56, 0x22, 0x1c]);
        assert_eq!(state().sb.play_rate(), Some(22050));
    });
}
