//! F30: `replay.rs` collapses interpreter x87 state (`ring`, `occupied`, `mmx_mode`) to plain
//! form before recording and clears extra fields when restoring, and preserves `mxcsr` while
//! still parsing old recordings that omit `mxcsr`.

use super::*;
use runtime::{CPU, Context, Memory};

fn ctx() -> Context {
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10000),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    )
}

#[test]
fn replay_collapses_x87_ring_and_mmx_and_preserves_mxcsr() {
    // 1. Ring mode with an empty freed top slot: fld 1.5; fld 2.5; ffree st(0) -> only 1.5 live.
    let mut c = ctx();
    c.cpu.fpu.push(1.5);
    c.cpu.fpu.push(2.5);
    c.cpu.fpu.free(0);
    c.cpu.mxcsr = 0x7f80;
    let s = state_of(&mut c);
    assert_eq!(s.st_top, 7, "empty freed slot collapsed out");
    assert_eq!(f64::from_bits(s.st[7]), 1.5);
    assert_eq!(s.mxcsr, 0x7f80);

    // 2. Round-trip Entry with non-default MXCSR through text.
    let mut e = Entry::default();
    e.input = s.clone();
    e.output = s.clone();
    let text = e.to_text();
    assert!(text.contains(" mxcsr 7f80\n"), "{text}");
    assert_eq!(Entry::parse(&text), Some(e));

    // 3. Old recordings without `mxcsr` still parse cleanly and default mxcsr to 0x1f80.
    let legacy = text.replace(" mxcsr 7f80\n", "\n");
    let parsed = Entry::parse(&legacy).expect("legacy recording must still parse");
    assert_eq!(parsed.input.mxcsr, 0x1f80);
    assert_eq!(parsed.output.mxcsr, 0x1f80);

    // 4. Restoring state clears any pre-existing ring/mmx_mode and restores mxcsr.
    let mut dst = ctx();
    dst.cpu.fpu.enter_mmx(Some(0));
    set_state(&mut dst, &s);
    assert_eq!(dst.cpu.mxcsr, 0x7f80);
    assert_eq!(dst.cpu.fpu.st_top, 7);
    assert_eq!(*dst.cpu.fpu.st0(), 1.5);
    // Pushing after restore must work cleanly without MMX overflow to NaN.
    dst.cpu.fpu.push(3.25);
    assert_eq!(*dst.cpu.fpu.st0(), 3.25);
    assert_eq!(dst.cpu.fpu.get(1), 1.5);
}
