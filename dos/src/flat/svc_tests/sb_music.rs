//! The FM chip's music keeps playing whatever the DSP's digital transfer is doing (issue 1662:
//! Gabriel Knight's music went silent after its first speech sample, which the driver ended by
//! pausing the DSP and left there). On the card the OPL's output reaches the mixer on its own
//! path (Creative's SB16 hardware reference: the FM synthesizer is one of the mixer's inputs,
//! next to the DSP's voice output), so no DSP state silences it.

use super::*;
use crate::flat::sb;

/// An audible FM note on channel 0 (Yamaha YMF262 datasheet register map): the modulator muted
/// (total level 3Fh), the carrier at full level, attack rate 15, sustained, both outputs on,
/// keyed on at block 4.
fn fm_note(c: &mut Context) {
    let out = |c: &mut Context, reg: u8, v: u8| {
        crate::out(c, 0x388, reg);
        crate::out(c, 0x389, v);
    };
    for (reg, v) in [
        (0x20, 0x21), // modulator: sustaining, multiple 1
        (0x23, 0x21), // carrier
        (0x40, 0x3f), // modulator total level: off
        (0x43, 0x00), // carrier total level: loudest
        (0x60, 0xf0), // attack 15, decay 0
        (0x63, 0xf0),
        (0x80, 0x00), // sustain level 0, release 0
        (0x83, 0x00),
        (0xc0, 0x31), // left and right, additive
        (0xa0, 0x44), // F-number low byte
        (0xb0, 0x32), // key on, block 4, F-number bits 9-8
    ] {
        out(c, reg, v);
    }
}

/// DMA channel 1 at 64 KB, 256 bytes, auto-initialised, unmasked unless `mask`; then the DSP at
/// 22050 Hz (40h) told to play 8-bit auto-init blocks of 128 (48h, 1Ch).
fn start_digital(c: &mut Context, mask: bool) {
    let out = |c: &mut Context, port: u16, v: u8| crate::out(c, port, v);
    out(c, 0x0a, 0x05); // mask channel 1
    out(c, 0x0c, 0x00);
    out(c, 0x02, 0x00);
    out(c, 0x02, 0x00);
    out(c, 0x03, 0xff);
    out(c, 0x03, 0x00);
    out(c, 0x83, 0x01);
    out(c, 0x0b, 0x59); // single, auto-init, read, channel 1
    if !mask {
        out(c, 0x0a, 0x01);
    }
    out(c, 0x226, 1);
    out(c, 0x226, 0);
    out(c, 0x22c, 0x40);
    out(c, 0x22c, 0xd3);
    out(c, 0x22c, 0x48);
    out(c, 0x22c, 0x7f);
    out(c, 0x22c, 0x00);
    out(c, 0x22c, 0x1c);
}

/// Pump the card a few times and say whether the music came out (any sample sent loud).
fn music_heard(c: &Context) -> bool {
    let st = &mut *state();
    let sb: &mut sb::SoundBlaster = &mut st.sb;
    let mut peak = 0i32;
    for i in 1..=4u64 {
        sb.pump(&c.memory, i * 11_932);
        peak = peak.max(
            sb.last_sent()
                .iter()
                .map(|f| (f.0 as i32).abs().max((f.1 as i32).abs()))
                .max()
                .unwrap_or(0),
        );
    }
    peak > 1000
}

fn ctx_with_silence() -> Context {
    let mem = Memory::leak_new(crate::REAL_MEMORY);
    // The DMA buffer holds 8-bit unsigned silence (80h).
    mem.bytes[0x10000..0x10100].fill(0x80);
    Context::new(
        CPU::default(),
        0,
        1,
        mem,
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    )
}

/// No digital transfer: the music alone (the path that always worked).
#[test]
fn fm_music_without_digital() {
    run(|| {
        let mut c = ctx_with_silence();
        fm_note(&mut c);
        assert!(music_heard(&c));
    });
}

/// The transfer paused (DSP D0h) and left there.
#[test]
fn fm_music_while_dsp_paused() {
    run(|| {
        let mut c = ctx_with_silence();
        fm_note(&mut c);
        start_digital(&mut c, false);
        crate::out(&mut c, 0x22c, 0xd0);
        assert!(music_heard(&c), "music while the DSP is paused");
    });
}

/// The transfer's DMA channel masked (the driver stopped the DMA, not the DSP).
#[test]
fn fm_music_while_dma_masked() {
    run(|| {
        let mut c = ctx_with_silence();
        fm_note(&mut c);
        start_digital(&mut c, true);
        assert!(music_heard(&c), "music while the DMA channel is masked");
    });
}

/// A block's interrupt never acknowledged (the driver stopped serving it) while the host's
/// stream has run dry: the music goes on.
#[test]
fn fm_music_while_interrupt_unacknowledged() {
    run(|| {
        let mut c = ctx_with_silence();
        fm_note(&mut c);
        start_digital(&mut c, false);
        crate::out(&mut c, 0x22c, 0xf2); // an 8-bit interrupt, never acknowledged
        assert!(music_heard(&c), "music while an interrupt waits");
    });
}

/// Forcing an SB IRQ (`0xF2`), starting a DMA transfer (`0x14`), or unmasking a pending SB IRQ
/// in the PIC requests an immediate runtime interrupt so IR-compiled poll loops (`Op::DosDue`)
/// deliver the IRQ without waiting for the host ticker.
#[test]
fn sb_irq_and_transfer_request_runtime_interrupt() {
    run(|| {
        let mut c = ctx_with_silence();
        let reset_req = |c: &mut Context| {
            runtime::interrupt::serve(c);
            assert!(runtime::max_depth() > 0);
        };

        // Unmask SB IRQ on master PIC; DSP F2h immediately requests a runtime interrupt.
        crate::out(&mut c, 0x21, 0x00);
        reset_req(&mut c);
        crate::out(&mut c, 0x22c, 0xf2);
        assert_eq!(runtime::max_depth(), 0, "DSP F2h must request interrupt");
        // Acknowledge and clear the IRQ edge.
        let _ = crate::in_(&mut c, 0x22e);

        // Starting a 1-byte single-cycle DMA transfer (DSP 14h) also requests a pump/IRQ.
        reset_req(&mut c);
        crate::out(&mut c, 0x22c, 0x14);
        crate::out(&mut c, 0x22c, 0x00);
        crate::out(&mut c, 0x22c, 0x00);
        assert_eq!(
            runtime::max_depth(),
            0,
            "DSP 14h start must request interrupt"
        );

        // Reset DSP, mask SB IRQ in PIC, raise F2h (must not request yet), then unmask PIC.
        crate::out(&mut c, 0x226, 1);
        crate::out(&mut c, 0x226, 0);
        crate::out(&mut c, 0x21, 0xff);
        reset_req(&mut c);
        crate::out(&mut c, 0x22c, 0xf2);
        assert!(runtime::max_depth() > 0, "masked SB IRQ must not request");
        crate::out(&mut c, 0x21, 0x00);
        assert_eq!(
            runtime::max_depth(),
            0,
            "unmasking PIC with pending SB IRQ must request interrupt"
        );

        let _ = crate::in_(&mut c, 0x22e);
        reset_req(&mut c);
    });
}
