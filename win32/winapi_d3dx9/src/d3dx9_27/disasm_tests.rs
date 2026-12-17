// SPDX-License-Identifier: Apache-2.0

//! D3DXDisassembleShader (issue 1945) against Microsoft's own d3dx9_34 (Crysis's JUN2007 redist,
//! source=native-ms, deusex-web tools/wineprobe/d3dx9_disasm.c): the whole text, byte for byte,
//! for vs_1_1, vs_2_0, vs_2_x, vs_3_0, ps_2_0, ps_2_x and ps_3_0 shaders, assembled and
//! HLSL-compiled (CTAB header), and the "approximately N instruction slots used" line for every
//! one-instruction shader of the probe's table (Crysis parses that count).

use super::disasm_test_data::{CASES, SLOTS};
use super::image::D3DXERR_INVALIDDATA;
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

/// How often a faked! site whose text contains `what` has been hit in this process.
fn faked_hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|s| s.2.contains(what))
        .map(|s| s.3)
        .sum()
}

/// colorcode (Microsoft writes HTML) is refused to plain text with faked!: the same text as
/// colorcode FALSE. ps_1_x, whose modifiers and texture ops this disassembler doesn't decode, and a
/// word that isn't a shader version are refused with E_NOTIMPL and faked! before the shader is
/// walked; so is an operand of a register type D3DSHADER_PARAM_REGISTER_TYPE doesn't have. None
/// is what Crysis asks for (colorcode FALSE, vs/ps 2.0+).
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
        let versions = "only vs_1_0-3_0 and ps_2_0-3_0";
        // ps_1_4: mov r0, c0.
        let ps14 = [0xffff0104, 0x00000001, 0x800f0000, 0xa0e40000, 0x0000ffff];
        assert_eq!(disasm(c, &ps14, 0, 0).0, E_NOTIMPL);
        // ps_1_1 ending in "tex t0": one operand, where vs_1_x's count for tex is three; walked
        // first, it read past END to MAX_TOKENS (D3DXERR_INVALIDDATA, no faked!).
        let before = faked_hits(versions);
        let ps11 = [0xffff0101, 0x00000042, 0xb00f0000, 0x0000ffff];
        assert_eq!(disasm(c, &ps11, 0, 0).0, E_NOTIMPL);
        assert!(faked_hits(versions) > before, "ps_1_1 refusal is faked!");
        // Not a shader version token (not probed against Microsoft).
        let before = faked_hits(versions);
        assert_eq!(disasm(c, &[0x1234_5678, 0x0000ffff], 0, 0).0, E_NOTIMPL);
        assert!(
            faked_hits(versions) > before,
            "bad version refusal is faked!"
        );
        // vs_2_0 mov to a register of type 20 (none such): refused, not "?20:0" text.
        let regs = "register type outside";
        let before = faked_hits(regs);
        let bad_reg = [0xfffe0200, 0x02000001, 0xc00f1000, 0xa0e40000, 0x0000ffff];
        assert_eq!(disasm(c, &bad_reg, 0, 0).0, E_NOTIMPL);
        assert!(faked_hits(regs) > before, "unknown register type is faked!");
    });
}

/// A vs_2_0 shader of just a CTAB comment declaring one struct constant whose `members` members
/// all point back at the struct's own type info.
fn self_referential_ctab(members: u32) -> Vec<u32> {
    // D3DXSHADER_CONSTANTTABLE at 0, its one D3DXSHADER_CONSTANTINFO at 28, the
    // D3DXSHADER_TYPEINFO at 48, the member infos at 64, then the name "s".
    let name = 64 + 8 * members;
    let mut w = vec![
        28,
        name,
        0xfffe0200,
        1,
        28,
        0,
        0, // header: size, creator, version, constants, info
        name,
        2,
        1,
        48,
        0, // constant: name, set c / index 0, count 1 / reserved, type info, default
        5 | 3 << 16,
        1 | 1 << 16,
        1 | members << 16,
        64, // struct, float, 1x1, 1 element, members
    ];
    for _ in 0..members {
        w.extend([name, 48]);
    }
    w.push(u32::from_le_bytes(*b"s\0\0\0"));
    let mut shader = vec![0xfffe0200, 0xfffe | (w.len() as u32 + 1) << 16];
    shader.push(u32::from_le_bytes(*b"CTAB"));
    shader.extend(w);
    shader.push(0x0000ffff);
    shader
}

/// A constant table whose struct type is its own member: the declarations nest to depth 9 of
/// `members` each (256 members: ~256^9 lines). Refused with D3DXERR_INVALIDDATA and faked! once
/// the header passes its budget, and quickly (not probed against Microsoft).
#[test]
fn disassemble_self_referential_ctab() {
    in_own_process(
        concat!(module_path!(), "::disassemble_self_referential_ctab"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            // One member: a nest 9 deep, a few dozen lines: still text.
            let (hr, b) = disasm(c, &self_referential_ctab(1), 0, 0);
            assert_eq!(hr, S_OK);
            assert!(text(&b).contains("struct"));
            let what = "constant table header over";
            let before = faked_hits(what);
            let start = std::time::Instant::now();
            // Four members: 4^9 declarations (finite, but megabytes of text): over budget.
            assert_eq!(
                disasm(c, &self_referential_ctab(4), 0, 0).0,
                D3DXERR_INVALIDDATA
            );
            // 256: ~256^9 without the budget.
            assert_eq!(
                disasm(c, &self_referential_ctab(256), 0, 0).0,
                D3DXERR_INVALIDDATA
            );
            assert!(faked_hits(what) > before);
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
        },
    );
}

/// A vs_2_0 shader of one 0x7fff-word CTAB comment with no NUL byte in it: every header word
/// is NUL-free (creator out of range, count 0xffffffff, so capped at 4096), and `info` points
/// past the table, so each constant's name offset reads as 0 and its name is the whole ~131 KB
/// body (~393 KB after from_utf8_lossy turns each 0x81/0xff byte into U+FFFD).
fn nul_free_ctab() -> Vec<u32> {
    let len = 0x7fffu32;
    let mut shader = vec![0xfffe0200, 0xfffe | len << 16];
    shader.push(u32::from_le_bytes(*b"CTAB"));
    // size, creator, version, constants, info: no zero byte anywhere.
    shader.extend([
        0xffff_ffff,
        0xffff_ffff,
        0xffff_ffff,
        0xffff_ffff,
        0x8181_8181,
    ]);
    shader.resize((len as usize) + 2, 0xffff_ffff);
    shader.push(0x0000ffff);
    shader
}

/// The process's peak resident set (VmHWM), in KB.
fn peak_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Issue 2121: a NUL-free constant table of 4096 constants whose names are each the whole body
/// (~1.6 GB of names, an OOM on wasm) is refused with D3DXERR_INVALIDDATA and faked! once the
/// names pass the header budget, quickly and without the gigabytes (not probed against Microsoft).
#[test]
fn disassemble_nul_free_ctab_names() {
    in_own_process(
        concat!(module_path!(), "::disassemble_nul_free_ctab_names"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let shader = nul_free_ctab();
            let what = "constant table header over";
            let before = faked_hits(what);
            let rss = peak_rss_kb();
            let start = std::time::Instant::now();
            assert_eq!(disasm(c, &shader, 0, 0).0, D3DXERR_INVALIDDATA);
            let took = start.elapsed();
            assert!(faked_hits(what) > before, "over-budget names are faked!");
            assert!(took < std::time::Duration::from_secs(2), "took {took:?}");
            if let (Some(a), Some(b)) = (rss, peak_rss_kb()) {
                assert!(
                    b.saturating_sub(a) < 64 * 1024,
                    "peak RSS grew {} KB",
                    b.saturating_sub(a)
                );
            }
        },
    );
}
