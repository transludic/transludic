//! F24: in an `x64` build translated without `tc --sse` (`!crate::exe::has_sse()`), interpreted
//! SSE instructions run as at 64f95f635 with a one-time warning per address instead of raising
//! `#UD`.

use std::sync::atomic::Ordering;

use iced_x86::{Decoder, DecoderOptions};

use super::isa::{Flow, step};
use crate::{CPU, Context, Memory};

#[test]
fn sse_runs_without_tc_sse_flag_in_x64_build() {
    let _serial = super::tests::serial();
    let prev = crate::exe::NO_SSE.swap(true, Ordering::Relaxed);
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            crate::exe::NO_SSE.store(self.0, Ordering::Relaxed);
        }
    }
    let _restore = Restore(prev);
    assert!(!crate::exe::has_sse());

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    ctx.cpu64.xmm[0] = (1.5f32.to_bits() as u128) | ((2.25f32.to_bits() as u128) << 32);
    ctx.cpu64.xmm[1] = (3.5f32.to_bits() as u128) | ((4.75f32.to_bits() as u128) << 32);
    // addps xmm0, xmm1 (0f 58 c1)
    let i = Decoder::with_ip(32, &[0x0f, 0x58, 0xc1], 0x2000, DecoderOptions::NONE).decode();
    assert!(matches!(step(&mut ctx, &i), Flow::Next));
    let lo = f32::from_bits(ctx.cpu64.xmm[0] as u32);
    let hi = f32::from_bits((ctx.cpu64.xmm[0] >> 32) as u32);
    assert_eq!(lo, 5.0);
    assert_eq!(hi, 7.0);
}
