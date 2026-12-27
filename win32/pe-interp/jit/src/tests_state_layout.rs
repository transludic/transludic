//! The state struct's fields (every ir.rs S_*): none overlaps another, and all fit in STATE_SIZE. Two
//! lines' fields once shared offsets after a merge (the x87 operands over the chain's words), so a
//! host x87 operation overwrote the running region's index (S_CUR).

use crate::ir::*;

#[test]
fn the_state_fields_do_not_overlap() {
    // (name, offset, bytes)
    let fields = [
        ("regs", 0, 32),
        ("TC_SREGS", TC_SREGS, 12),
        ("S_FS", S_FS, 4),
        ("S_FLAGS", S_FLAGS, 4),
        ("S_KIND", S_KIND, 4),
        ("S_AT", S_AT, 4),
        ("S_COUNT", S_COUNT, 4),
        ("S_FRAME", S_FRAME, 4),
        ("S_NEXT", S_NEXT, 4),
        ("S_POLL", S_POLL, 4),
        ("S_RES", S_RES, 4),
        ("S_CW", S_CW, 4),
        ("S_EPOCH", S_EPOCH, 8),
        ("S_HAVE", S_HAVE, 4),
        ("S_LEFT", S_LEFT, 4),
        ("S_SP", S_SP, 4),
        ("S_CUR", S_CUR, 4),
        ("S_X87A", S_X87A, 8),
        ("S_X87B", S_X87B, 8),
        ("S_XMM", S_XMM, 16 * 8),
        ("S_MM", S_MM, 8 * 8),
        ("S_FTOP", S_FTOP, 4),
        ("S_FCC", S_FCC, 4),
        ("S_ST", S_ST, 8 * 8),
        ("S_FCW", S_FCW, 4),
        ("S_FCWNOTE", S_FCWNOTE, 4),
        ("S_RETS", S_RETS, 4 * RETS),
        ("S_MXCSR", S_MXCSR, 4),
    ];
    // The x87 operands (8 bytes each, f64 bits) after the chain's words, before the vector registers.
    assert_eq!(S_X87B, S_X87A + 8, "S_X87A is 8 bytes");
    assert!(S_X87A >= S_CUR + 4, "S_X87A after S_CUR");
    assert!(S_X87B + 8 <= S_XMM, "S_X87B ends at or before S_XMM");
    // Every S_* word ir.rs declares is in the list: a new one can't slip past the check.
    // (Any visibility or indentation: `pub(crate) const S_..`, `const S_..` in a block.)
    for line in include_str!("ir.rs").lines().map(str::trim) {
        if line.starts_with("//") {
            continue;
        }
        if let Some(at) = line.find("const S_") {
            let name = line[at + "const ".len()..]
                .split(':')
                .next()
                .unwrap()
                .trim();
            assert!(
                fields.iter().any(|f| f.0 == name),
                "{name} isn't in the_state_fields_do_not_overlap's list"
            );
        }
    }
    for (i, &(a, ao, an)) in fields.iter().enumerate() {
        assert!(ao + an <= STATE_SIZE, "{a} ends past STATE_SIZE");
        for &(b, bo, bn) in &fields[i + 1..] {
            assert!(
                ao + an <= bo || bo + bn <= ao,
                "{a} ({ao}..{}) overlaps {b} ({bo}..{})",
                ao + an,
                bo + bn
            );
        }
    }
}
