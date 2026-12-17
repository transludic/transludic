// SPDX-License-Identifier: Apache-2.0

//! D3DXDisassembleShader (issue 1945) against Microsoft's own d3dx9_34 (Crysis's JUN2007 redist,
//! source=native-ms, deusex-web tools/wineprobe/d3dx9_disasm.c): the whole text, byte for byte,
//! for vs_1_1, vs_2_0, vs_2_x, vs_3_0, ps_2_0, ps_2_x and ps_3_0 shaders, assembled and
//! HLSL-compiled (CTAB header), and the "approximately N instruction slots used" line for every
//! one-instruction shader of the probe's table (Crysis parses that count).

use super::disasm_test_data::{CASES, SLOTS};
use super::image_tests::big_context;
use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const CODE: u32 = 0x40_0000;
const COMMENTS: u32 = 0x3f_f000;
const OUT: u32 = 0x3000;

fn put_words(ctx: &mut Context, addr: u32, w: &[u32]) {
    let b: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &b));
}

/// D3DXDisassembleShader of `words`: (hr, the buffer's bytes).
fn disasm(ctx: &mut Context, words: &[u32], color: u32, comments: u32) -> (u32, Vec<u8>) {
    put_words(ctx, CODE, words);
    ctx.memory.write::<u32>(OUT, 0);
    let hr = D3DXDisassembleShader(ctx, CODE, color, comments, OUT);
    let buf: u32 = ctx.memory.read(OUT);
    if hr != S_OK {
        return (hr, Vec::new());
    }
    let p = ID3DXBuffer::GetBufferPointer(ctx, buf);
    let n = ID3DXBuffer::GetBufferSize(ctx, buf);
    let b = crate::guest::bytes(&ctx.memory, p, n as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    ID3DXBuffer::Release(ctx, buf);
    (hr, b)
}

/// The text without its NUL (asserting the buffer holds exactly one, at the end, as Microsoft's
/// does: size = strlen + 1).
fn text(b: &[u8]) -> String {
    assert_eq!(b.last(), Some(&0), "buffer ends with NUL");
    let t = &b[..b.len() - 1];
    assert!(!t.contains(&0));
    String::from_utf8_lossy(t).into_owned()
}

#[test]
fn disassemble_matches_microsoft() {
    in_own_process(
        concat!(module_path!(), "::disassemble_matches_microsoft"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            // NULL shader: D3DERR_INVALIDCALL (d3dx9_34: 0x8876086c).
            assert_eq!(D3DXDisassembleShader(c, 0, 0, 0, OUT), D3DERR_INVALIDCALL);
            let mut bad = Vec::new();
            for (name, words, want) in CASES {
                // d3dx9_34 ignores the comments string ("hello\nworld" in the probe).
                let comments = if *name == "comments_hello" {
                    assert!(crate::guest::write_bytes(
                        &mut c.memory,
                        COMMENTS,
                        b"hello\nworld\0"
                    ));
                    COMMENTS
                } else {
                    0
                };
                let (hr, b) = disasm(c, words, 0, comments);
                assert_eq!(hr, S_OK, "{name}");
                let got = text(&b);
                if got != *want {
                    bad.push(format!("--- {name}: got\n{got}--- want\n{want}"));
                }
            }
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        },
    );
}

#[test]
fn slot_counts_match_microsoft() {
    in_own_process(
        concat!(module_path!(), "::slot_counts_match_microsoft"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let mut bad = Vec::new();
            for (ver, op, words, want) in SLOTS {
                let (hr, b) = disasm(c, words, 0, 0);
                assert_eq!(hr, S_OK, "{ver} {op}");
                let got = text(&b);
                let line = got.lines().find(|l| l.starts_with("// approximately"));
                if line != Some(*want) {
                    bad.push(format!("{ver} | {op}: got {line:?}, want {want:?}"));
                }
            }
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        },
    );
}

/// colorcode (Microsoft writes HTML) is refused to plain text with faked!: the same text as
/// colorcode FALSE. ps_1_x, whose modifiers and texture ops this disassembler doesn't decode, is
/// refused with E_NOTIMPL and faked!. Neither is what Crysis asks for (colorcode FALSE, vs/ps 2.0+).
#[test]
fn disassemble_refusals() {
    in_own_process(concat!(module_path!(), "::disassemble_refusals"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        // vs_2_0: mov oPos, c0.
        let vs = [0xfffe0200, 0x02000001, 0xc00f0000, 0xa0e40000, 0x0000ffff];
        let (hr, plain) = disasm(c, &vs, 0, 0);
        assert_eq!(hr, S_OK);
        let (hr, color) = disasm(c, &vs, 1, 0);
        assert_eq!(hr, S_OK);
        assert_eq!(color, plain);
        // ps_1_4: mov r0, c0.
        let ps14 = [0xffff0104, 0x00000001, 0x800f0000, 0xa0e40000, 0x0000ffff];
        assert_eq!(disasm(c, &ps14, 0, 0).0, E_NOTIMPL);
        // Not a shader version token: a failure, never text (not probed against Microsoft).
        assert_ne!(disasm(c, &[0x1234_5678, 0x0000ffff], 0, 0).0, S_OK);
    });
}
