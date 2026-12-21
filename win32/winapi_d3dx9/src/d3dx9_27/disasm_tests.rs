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
        // vs_3_0 breakp p0 with bit 13 (relative addressing) set: a one-operand instruction, so
        // no address token follows; refused, not "break p0[r0.x]" from the END token (unprobed).
        let rel = "breakp operand with relative addressing";
        let before = faked_hits(rel);
        let breakp = [0xfffe0300, 0x01000060, 0xb0003000, 0x0000ffff];
        assert_eq!(disasm(c, &breakp, 0, 0).0, E_NOTIMPL);
        assert!(faked_hits(rel) > before, "relative breakp is faked!");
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
            // CPU time, not wall time: the declarations would be work on this thread, and a
            // loaded machine stretches the wall clock alone (issue 2569).
            let cpu = crate::test_util::thread_cpu_time();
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
            let cpu = crate::test_util::thread_cpu_time() - cpu;
            assert!(cpu < std::time::Duration::from_secs(10), "{cpu:?} CPU");
        },
    );
}

/// A vs_2_0 shader of one 0x7fff-word CTAB comment with no NUL byte in it: every header word
/// is NUL-free (creator out of range, count 0xffffffff), and `info` points past the table, so
/// each constant's name offset reads as 0 and its name is the whole ~131 KB body (~262 KB of
/// UTF-8 once each 0x81/0xff byte is its Latin-1 char).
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

/// Issue 2121: a NUL-free constant table of 0xffffffff constants whose names are each the whole
/// body (an OOM on wasm if collected) is refused with D3DXERR_INVALIDDATA and faked! once the
/// names pass the header budget, quickly and without the memory (not probed against Microsoft).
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
            // CPU time, not wall time: collecting the names would be work on this thread, and
            // a loaded machine stretches the wall clock alone (issue 2569).
            let cpu = crate::test_util::thread_cpu_time();
            assert_eq!(disasm(c, &shader, 0, 0).0, D3DXERR_INVALIDDATA);
            let took = crate::test_util::thread_cpu_time() - cpu;
            assert!(faked_hits(what) > before, "over-budget names are faked!");
            assert!(
                took < std::time::Duration::from_secs(2),
                "took {took:?} CPU"
            );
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

/// A vs_2_0 shader of one CTAB comment holding `table` (zero-padded to whole words).
fn ctab_shader(mut table: Vec<u8>) -> Vec<u32> {
    table.resize(table.len().next_multiple_of(4), 0);
    let w: Vec<u32> = table
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut shader = vec![0xfffe0200, 0xfffe | (w.len() as u32 + 1) << 16];
    shader.push(u32::from_le_bytes(*b"CTAB"));
    shader.extend(w);
    shader.push(0x0000ffff);
    shader
}

/// A constant table (creator "c") of `count` one-register constants c0, c1, ..., the i-th named
/// `names[name_of(i)]`, all of the type `type_info(offset, name offsets)` writes at `offset`.
/// Each name is stored once, so thousands of constants fit one 0x7fff-word comment.
fn ctab_table(
    names: &[Vec<u8>],
    count: u32,
    name_of: impl Fn(u32) -> usize,
    type_info: impl Fn(u32, &[u32]) -> Vec<u32>,
) -> Vec<u8> {
    let mut strings = b"c\0".to_vec();
    let mut offs = Vec::new();
    for n in names {
        offs.push(28 + strings.len() as u32);
        strings.extend(n);
        strings.push(0);
    }
    strings.resize(strings.len().next_multiple_of(4), 0);
    let info = 28 + strings.len() as u32;
    let ti = info + 20 * count;
    let mut t = Vec::new();
    // size, creator, version, constants, info, flags, target
    for w in [28, 28, 0xfffe0200, count, info, 0, 0] {
        t.extend(w.to_le_bytes());
    }
    t.extend(strings);
    for i in 0..count {
        // name, set c / index i, count 1, type info, default
        for w in [offs[name_of(i)], 2 | i << 16, 1, ti, 0] {
            t.extend(w.to_le_bytes());
        }
    }
    for w in type_info(ti, &offs) {
        t.extend(w.to_le_bytes());
    }
    t
}

/// D3DXSHADER_TYPEINFO of a float4: vector, float, 1x4, 1 element, no members.
const FLOAT4: [u32; 4] = [1 | 3 << 16, 1 | 4 << 16, 1, 0];

/// The header d3dx9_34's format gives a constant table of float4 constants c0, c1, ... named
/// `names` (each byte written as itself), built from the format rather than the disassembler.
fn float4_header(names: &[&[u8]]) -> Vec<u8> {
    let width = names.iter().map(|n| n.len()).max().unwrap_or(0).max(12);
    let mut h = b"//\n// Generated by c\n//\n// Parameters:\n//\n".to_vec();
    for n in names {
        h.extend(b"//   float4 ");
        h.extend(*n);
        h.extend(b";\n");
    }
    h.extend(b"//\n//\n// Registers:\n//\n");
    h.extend(format!("//   {:<width$} Reg   Size\n", "Name").bytes());
    h.extend(format!("//   {} ----- ----\n", "-".repeat(width)).bytes());
    for (i, n) in names.iter().enumerate() {
        h.extend(b"//   ");
        h.extend(*n);
        h.extend(std::iter::repeat_n(b' ', width - n.len()));
        h.extend(format!(" {:<5}    1\n", format!("c{i}")).bytes());
    }
    h.extend(b"//\n\n");
    h
}

/// Asserts `out` (the buffer) is `header` then the vs_2_0 body: the header's length is exact.
fn assert_header(out: &[u8], header: &[u8]) {
    assert!(
        out.len() > header.len(),
        "{} <= {}",
        out.len(),
        header.len()
    );
    assert!(out[..header.len()] == *header, "header differs");
    assert!(out[header.len()..].starts_with(b"    vs_2_0\n"));
}

/// Issue 2124: 2500 constants with 5-byte names and one with a 300-byte name: an ~840 KB header,
/// within the budget once each register row is charged its own length (width + 17), not
/// 2 * width + 16 (~1.54 MB, refused). Written in full, as d3dx9_34 writes such a table.
#[test]
fn disassemble_wide_registers_table() {
    in_own_process(
        concat!(module_path!(), "::disassemble_wide_registers_table"),
        || {
            let mut ctx = big_context();
            let mut names: Vec<Vec<u8>> =
                (0..2500).map(|i| format!("n{i:04}").into_bytes()).collect();
            names.push(vec![b'L'; 300]);
            let shader = ctab_shader(ctab_table(
                &names,
                2501,
                |i| i as usize,
                |_, _| FLOAT4.to_vec(),
            ));
            let (hr, out) = disasm(&mut ctx, &shader, 0, 0);
            assert_eq!(hr, S_OK);
            let order: Vec<&[u8]> = names.iter().map(Vec::as_slice).collect();
            let header = float4_header(&order);
            assert!(
                header.len() > 800_000 && header.len() < 1 << 20,
                "{}",
                header.len()
            );
            assert_header(&out, &header);
        },
    );
}

/// Issue 2124: names of bytes past 0x7f (one output byte each, two in UTF-8) count as their
/// output bytes against the budget: 2000 constants sharing one 200-byte 0xe9 name (~862 KB
/// written, ~1.66 MB in UTF-8), and a struct of 4000 members sharing a 190-byte 0xe9 name (~830
/// KB written, ~1.6 MB in UTF-8), are written in full.
#[test]
fn disassemble_high_byte_names_budget() {
    in_own_process(
        concat!(module_path!(), "::disassemble_high_byte_names_budget"),
        || {
            let mut ctx = big_context();
            let name = vec![0xe9u8; 200];
            let shader = ctab_shader(ctab_table(
                std::slice::from_ref(&name),
                2000,
                |_| 0,
                |_, _| FLOAT4.to_vec(),
            ));
            let (hr, out) = disasm(&mut ctx, &shader, 0, 0);
            assert_eq!(hr, S_OK);
            let header = float4_header(&vec![name.as_slice(); 2000]);
            assert_header(&out, &header);
            // One struct constant "s" of 4000 float4 members, each named the 190-byte name.
            let members = 4000u32;
            let names = vec![b"s".to_vec(), vec![0xe9u8; 190]];
            let shader = ctab_shader(ctab_table(
                &names,
                1,
                |_| 0,
                |ti, offs| {
                    let mut w = vec![5, 1 | 1 << 16, 1 | members << 16, ti + 16];
                    let member_ti = ti + 16 + 8 * members;
                    for _ in 0..members {
                        w.extend([offs[1], member_ti]);
                    }
                    w.extend(FLOAT4);
                    w
                },
            ));
            let (hr, out) = disasm(&mut ctx, &shader, 0, 0);
            assert_eq!(hr, S_OK);
            let high = out.iter().filter(|b| **b == 0xe9).count();
            assert_eq!(high, 190 * members as usize);
        },
    );
}
