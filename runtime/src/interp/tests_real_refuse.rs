//! A program running in real mode gets no interpreter fallback: `run` decodes 32-bit code at a
//! linear address, so 16-bit code there would run as other instructions. It stops with a message
//! that says so, and nothing is run (deusex-web issue 3073).

use super::tests::{context, serial};
use super::{accepts, entry, translation_gap};

/// tests.rs's code and return addresses.
const CODE: u32 = 0x10000;
const DONE: u32 = 0xdead_0000;

/// Two readings of the same bytes (Intel SDM vol. 2A, MOV: B8+rw iw with a 16-bit operand size,
/// B8+rd id with a 32-bit one). 16-bit code: mov ax, 1234h; inc ax; ret; ret. 32-bit code:
/// mov eax, 0C3401234h; ret.
const TWO_READINGS: &[u8] = &[0xb8, 0x34, 0x12, 0x40, 0xc3, 0xc3];

#[test]
fn real_mode_gap_stops_and_runs_nothing() {
    let _serial = serial();
    // Flat 32-bit code: the fallback takes it, and reads the bytes as 32-bit code.
    let mut ctx = context(TWO_READINGS);
    ctx.push32(DONE);
    assert!(accepts(&ctx, CODE));
    assert_eq!(translation_gap(&mut ctx, CODE, "test"), DONE);
    assert_eq!(ctx.cpu.regs.eax, 0xc340_1234);

    // Real mode: refused by every way in (a gap, a dispatch to an untranslated address).
    let mut ctx = context(TWO_READINGS);
    ctx.push32(DONE);
    ctx.cpu.regs.eax = 0x5555_5555;
    ctx.cpu.real_mode = true;
    assert!(!accepts(&ctx, CODE));
    assert!(entry(&ctx, CODE).is_none());
    crate::take_failure();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        translation_gap(&mut ctx, CODE, "test")
    }));
    let msg = *stopped
        .expect_err("ran real-mode code as 32-bit code")
        .downcast::<String>()
        .expect("a message");
    assert!(msg.contains("real-mode (16-bit) code"), "{msg}");
    assert!(msg.contains(&format!("{CODE:#x}")), "{msg}");
    assert_eq!(crate::take_failure(), Some(("translation-gap", CODE)));
    assert_eq!(ctx.cpu.regs.eax, 0x5555_5555);
}
