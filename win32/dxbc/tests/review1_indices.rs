//! Tokens built by hand for the review of ticket 3511, with the text D3DCompiler_43.dll printed for them
//! (tests/data/review1/recording.txt). No HLSL we tried makes the compiler write such an index.

mod common;

use common::decode_unverified;
use dxbc::text::disassemble;

/// A container with nothing but this ps_5_0 program.
fn container(tokens: &[u32]) -> Vec<u8> {
    let chunk = [[0x50, tokens.len() as u32 + 2].as_slice(), tokens].concat();
    let bytes = chunk.len() as u32 * 4;
    let mut words = vec![u32::from_le_bytes(*b"DXBC"), 0, 0, 0, 0, 1];
    words.extend([44 + bytes, 1, 36, u32::from_le_bytes(*b"SHEX"), bytes]);
    words.extend(chunk);
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The number beside an index register is a signed one.
#[test]
fn offset_of_a_relative_index() {
    let x = [0x0800_0036, 0x0010_00f2, 0, 0x0620_3e46, 0];
    let cb = [0x0800_0036, 0x0010_00f2, 0, 0x0620_8e46, 3];
    let icb = [0x0700_0036, 0x0010_00f2, 0, 0x00d0_9e46];
    let rows = [
        (x.as_slice(), 0xffff_ffff, "x0[r1.x + -1]"),
        (cb.as_slice(), 0xffff_fffe, "cb3[r1.x + -2]"),
        (cb.as_slice(), 0x7fff_ffff, "cb3[r1.x + 2147483647]"),
        (icb.as_slice(), 0x8000_0000, "icb[r1.x + -2147483648]"),
    ];
    let mut wrong = Vec::new();
    for (tokens, offset, source) in rows {
        let tokens = [tokens, &[offset, 0x0010_000a, 1, 0x0100_003e]].concat();
        let bytes = container(&tokens);
        let shader = decode_unverified(&bytes).unwrap();
        let text = disassemble(&shader.program.unwrap());
        let expected = format!("mov r0.xyzw, {source}.xyzw");
        if !text.lines().any(|line| line.trim() == expected) {
            wrong.push(format!("{expected}: ours\n{text}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
