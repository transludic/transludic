//! The mixer thread's block accounting (wave.rs Blocks): issue 0941, a block written after a
//! waveOutReset isn't done until the bytes left in the stream and then its own have played
//! (Wine: dlls/winmm/waveform.c WINMM_Reset resets the client, so nothing old plays on and a
//! new header is done only when its own frames have been rendered: WOD_PushData).
//!
//! The positions asserted here are invariants of our own model (Blocks: queued bytes, the
//! leftover after a reset, retired as played), not values taken from Wine: what Wine fixes is
//! the ordering they encode (nothing old done late, a new block done after its own frames).

use super::*;

#[test]
fn a_block_after_a_reset_waits_for_the_leftover() {
    let mut b = Blocks::default();
    b.push(0x100, 8192, 8192);
    // Reset with 8 KB still in the stream; then a 4 KB block.
    assert_eq!(b.reset(8192), vec![0x100]);
    b.push(0x200, 4096, 4096);
    // 4 KB of the old tail played: nothing of the new block yet.
    assert_eq!(b.retire(8192), (vec![], 0));
    // The tail and half the new block played.
    assert_eq!(b.retire(2048), (vec![], 2048));
    assert_eq!(b.retire(0), (vec![0x200], 4096));
}

/// 8-bit blocks: twice the stream bytes (issue 0785).
#[test]
fn eight_bit_blocks_count_their_stream_bytes() {
    let mut b = Blocks::default();
    b.push(0x100, 1000, 2000);
    b.push(0x200, 1000, 2000);
    assert_eq!(b.retire(3000), (vec![], 500));
    assert_eq!(b.retire(2000), (vec![0x100], 1000));
    assert_eq!(b.retire(0), (vec![0x200], 2000));
}
