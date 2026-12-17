// SPDX-License-Identifier: Apache-2.0

//! D3DXDisassembleShader's constant table header and the forms issue 1945 left unprobed, against
//! Microsoft's own d3dx9_34 (Crysis's JUN2007 redist, source=native-ms, deusex-web
//! tools/wineprobe/d3dx9_disasm.c, its "ctab" cases in d3dx9_disasm.ms-d3dx9_34.txt; the NaN
//! case from d3dx9_disasm.native.txt, where msvcrt is Microsoft's too, 6.10.9359: Wine's msvcrt
//! writes every negative NaN as "-1.#IND"). Issue 2124: Latin-1 names are written as their bytes
//! and padded in bytes; 4100 constants and a 300-member struct are all written (no 4096 or 256
//! cut); a struct gets one separator line from its neighbours, none before the first or after
//! the last. Issue 1945: a NaN's sign and #IND form, and breakp's operand (Microsoft decodes it
//! as a destination: shift, result modifiers, write mask).

use super::image_tests::big_context;
use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const CODE: u32 = 0x40_0000;
const OUT: u32 = 0x3000;

/// D3DXDisassembleShader of `words`: (hr, the text's bytes without the NUL, which must end the
/// buffer and be its only one).
fn disasm(ctx: &mut Context, words: &[u32]) -> (u32, Vec<u8>) {
    let b: Vec<u8> = words.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, CODE, &b));
    ctx.memory.write::<u32>(OUT, 0);
    let hr = D3DXDisassembleShader(ctx, CODE, 0, 0, OUT);
    if hr != S_OK {
        return (hr, Vec::new());
    }
    let buf: u32 = ctx.memory.read(OUT);
    let p = ID3DXBuffer::GetBufferPointer(ctx, buf);
    let n = ID3DXBuffer::GetBufferSize(ctx, buf);
    let mut t = crate::guest::bytes(&ctx.memory, p, n as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    ID3DXBuffer::Release(ctx, buf);
    assert_eq!(t.pop(), Some(0), "buffer ends with NUL");
    assert!(!t.contains(&0));
    (hr, t)
}

/// The probe's constant table builder (ct_* in d3dx9_disasm.c), byte for byte.
struct Ct(Vec<u8>);

impl Ct {
    fn alloc(&mut self, n: usize) -> u32 {
        let at = self.0.len();
        self.0.resize(at + n, 0);
        at as u32
    }
    fn put16(&mut self, at: u32, v: u32) {
        let at = at as usize;
        self.0[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
    }
    fn put32(&mut self, at: u32, v: u32) {
        let at = at as usize;
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &[u8]) -> u32 {
        let at = self.alloc(s.len() + 1);
        let a = at as usize;
        self.0[a..a + s.len()].copy_from_slice(s);
        at
    }
    /// A D3DXSHADER_TYPEINFO.
    fn ty(&mut self, class: u32, ty: u32, rows: u32, cols: u32, members: u32, info: u32) -> u32 {
        let at = self.alloc(16);
        for (i, v) in [class, ty, rows, cols, 1, members].into_iter().enumerate() {
            self.put16(at + 2 * i as u32, v);
        }
        self.put32(at + 12, info);
        at
    }
    /// The D3DXSHADER_CONSTANTTABLE header and `count` constant infos (their offset).
    fn begin(creator: &[u8], count: u32) -> (Ct, u32) {
        let mut c = Ct(Vec::new());
        c.alloc(28);
        let info = c.alloc(20 * count as usize);
        let creator = c.str(creator);
        let target = c.str(b"vs_2_0");
        for (i, v) in [28, creator, 0xfffe0200, count, info, 0, target]
            .into_iter()
            .enumerate()
        {
            c.put32(4 * i as u32, v);
        }
        (c, info)
    }
    /// Constant `i`: `name` at c`index`, `count` registers.
    fn konst(&mut self, info: u32, i: u32, name: &[u8], index: u32, count: u32, ty: u32) {
        let at = info + 20 * i;
        let n = self.str(name);
        self.put32(at, n);
        self.put16(at + 4, 2);
        self.put16(at + 6, index);
        self.put16(at + 8, count);
        self.put32(at + 12, ty);
    }
    /// A member info array of (name, type) pairs.
    fn members(&mut self, m: &[(&[u8], u32)]) -> u32 {
        let at = self.alloc(8 * m.len());
        for (i, (name, ty)) in m.iter().enumerate() {
            let n = self.str(name);
            self.put32(at + 8 * i as u32, n);
            self.put32(at + 8 * i as u32 + 4, *ty);
        }
        at
    }
    /// vs_2_0: this table as its CTAB comment, then "mov oPos, c0".
    fn shader(mut self) -> Vec<u32> {
        let dw = self.0.len().div_ceil(4);
        self.0.resize(dw * 4, 0);
        let mut w = vec![0xfffe0200, 0xfffe | ((dw as u32 + 1) << 16), 0x42415443];
        w.extend(
            self.0
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
        );
        w.extend([0x02000001, 0xc00f0000, 0xa0e40000, 0x0000ffff]);
        w
    }
}

fn latin1_shader() -> Vec<u32> {
    let (mut c, info) = Ct::begin(b"Cr\xe9ateur", 3);
    let f4 = c.ty(1, 3, 1, 4, 0, 0);
    c.konst(info, 0, b"\xe9clat", 0, 1, f4);
    c.konst(
        info,
        1,
        b"\xe9\xe8\xea\xeb\xe0\xe2\xe4\xf4\xf6\xfb\xfc\xe7\xef\xee",
        1,
        1,
        f4,
    );
    c.konst(info, 2, b"b", 2, 1, f4);
    c.shader()
}

fn latin1_struct_shader() -> Vec<u32> {
    let (mut c, info) = Ct::begin(b"probe", 1);
    let f1 = c.ty(0, 3, 1, 1, 0, 0);
    let mi = c.members(&[(b"\xe9t\xe9", f1), (b"na\xefve", f1)]);
    let s = c.ty(5, 0, 1, 2, 2, mi);
    c.konst(info, 0, b"St\xe9", 0, 1, s);
    c.shader()
}

fn struct_pair_shader() -> Vec<u32> {
    let (mut c, info) = Ct::begin(b"probe", 4);
    let f1 = c.ty(0, 3, 1, 1, 0, 0);
    let f4 = c.ty(1, 3, 1, 4, 0, 0);
    let a_mi = c.members(&[(b"x", f1)]);
    let inner_mi = c.members(&[(b"y", f1)]);
    let inner = c.ty(5, 0, 1, 1, 1, inner_mi);
    let outer_mi = c.members(&[(b"n", inner), (b"z", f1), (b"m", inner)]);
    let a = c.ty(5, 0, 1, 1, 1, a_mi);
    c.konst(info, 0, b"A", 0, 1, a);
    let b = c.ty(5, 0, 1, 3, 3, outer_mi);
    c.konst(info, 1, b"B", 1, 1, b);
    c.konst(info, 2, b"C", 2, 1, f4);
    let d = c.ty(5, 0, 1, 1, 1, a_mi);
    c.konst(info, 3, b"D", 3, 1, d);
    c.shader()
}

/// The text's lines (Microsoft's separators are "\n").
fn lines(t: &[u8]) -> Vec<&[u8]> {
    t.split(|c| *c == b'\n').collect()
}

/// Issue 2124: Latin-1 names and creator are written as their bytes (not U+FFFD), and the
/// Registers column is 14 bytes wide for a 14-byte name, padded in bytes.
#[test]
fn ctab_latin1_names_are_bytes() {
    in_own_process(
        concat!(module_path!(), "::ctab_latin1_names_are_bytes"),
        || {
            let mut ctx = big_context();
            let w = latin1_shader();
            assert_eq!(w, LATIN1_WORDS, "the probe's bytecode");
            assert_eq!(disasm(&mut ctx, &w), (S_OK, LATIN1.to_vec()));
            let w = latin1_struct_shader();
            assert_eq!(w, LATIN1_STRUCT_WORDS, "the probe's bytecode");
            assert_eq!(disasm(&mut ctx, &w), (S_OK, LATIN1_STRUCT.to_vec()));
        },
    );
}

/// A struct is set off from its neighbours by one "//" + indent line: none before the first
/// declaration or after the last, at either level.
#[test]
fn ctab_struct_separators() {
    in_own_process(concat!(module_path!(), "::ctab_struct_separators"), || {
        let mut ctx = big_context();
        let (hr, t) = disasm(&mut ctx, &struct_pair_shader());
        assert_eq!(hr, S_OK);
        assert_eq!(
            String::from_utf8_lossy(&t),
            String::from_utf8_lossy(STRUCT_PAIR)
        );
    });
}

/// Issue 2124: 4100 constants are all declared and listed (Microsoft has no 4096 cut).
#[test]
fn ctab_4100_constants() {
    in_own_process(concat!(module_path!(), "::ctab_4100_constants"), || {
        let mut ctx = big_context();
        let (mut c, info) = Ct::begin(b"probe", 4100);
        let f4 = c.ty(1, 3, 1, 4, 0, 0);
        for i in 0..4100 {
            c.konst(info, i, format!("a{i}").as_bytes(), i, 1, f4);
        }
        let w = c.shader();
        assert_eq!(w.len(), 26394, "the probe's word count");
        let (hr, t) = disasm(&mut ctx, &w);
        assert_eq!(hr, S_OK);
        // Microsoft: buffer 195892, strlen 195891, 8217 lines.
        assert_eq!(t.len(), 195891);
        let l = lines(&t);
        assert_eq!(l.len(), 8218, "8217 lines, then the final newline");
        for (i, want) in [
            (5, &b"//   float4 a0;"[..]),
            (4100, b"//   float4 a4095;"),
            (4101, b"//   float4 a4096;"),
            (4104, b"//   float4 a4099;"),
            (4107, b"// Registers:"),
            (4109, b"//   Name         Reg   Size"),
            (8206, b"//   a4095        c4095    1"),
            (8207, b"//   a4096        c4096    1"),
            (8210, b"//   a4099        c4099    1"),
            (8211, b"//"),
            (8216, b"// approximately 1 instruction slot used"),
        ] {
            assert_eq!(
                String::from_utf8_lossy(l[i]),
                String::from_utf8_lossy(want),
                "line {i}"
            );
        }
    });
}

/// Issue 2124: a 300-member struct is declared whole (Microsoft has no 256 cut).
#[test]
fn ctab_struct_300_members() {
    in_own_process(concat!(module_path!(), "::ctab_struct_300_members"), || {
        let mut ctx = big_context();
        let (mut c, info) = Ct::begin(b"probe", 1);
        let f1 = c.ty(0, 3, 1, 1, 0, 0);
        let names: Vec<Vec<u8>> = (0..300).map(|i| format!("m{i}").into_bytes()).collect();
        let m: Vec<(&[u8], u32)> = names.iter().map(|n| (&n[..], f1)).collect();
        let mi = c.members(&m);
        let s = c.ty(5, 0, 1, 300, 300, mi);
        c.konst(info, 0, b"S", 0, 300, s);
        let w = c.shader();
        assert_eq!(w.len(), 979, "the probe's word count");
        let (hr, t) = disasm(&mut ctx, &w);
        assert_eq!(hr, S_OK);
        // Microsoft: buffer 6453, strlen 6452, 322 lines.
        assert_eq!(t.len(), 6452);
        let l = lines(&t);
        assert_eq!(l.len(), 323, "322 lines, then the final newline");
        for (i, want) in [
            (5, &b"//   struct"[..]),
            (7, b"//       float m0;"),
            (262, b"//       float m255;"),
            (263, b"//       float m256;"),
            (306, b"//       float m299;"),
            (308, b"//   } S;"),
            (315, b"//   S            c0     300"),
        ] {
            assert_eq!(
                String::from_utf8_lossy(l[i]),
                String::from_utf8_lossy(want),
                "line {i}"
            );
        }
    });
}

/// Issue 1945: a NaN def operand as Microsoft's msvcrt writes it: "1.#QNAN" with the sign clear,
/// "-1.#IND" for exactly 0xffc00000, "-1.#QNAN" for any other negative NaN (signalling ones
/// too).
#[test]
fn def_nan_forms() {
    in_own_process(concat!(module_path!(), "::def_nan_forms"), || {
        let mut ctx = big_context();
        assert_eq!(disasm(&mut ctx, NAN_DEF_WORDS), (S_OK, NAN_DEF.to_vec()));
    });
}

/// Issue 1945: breakp's operand, "!" included, is written as Microsoft decodes it: as a
/// destination (shift suffix, then _sat/_pp/_centroid, then the write mask), under every source
/// modifier and four swizzles.
#[test]
fn breakp_operand_forms() {
    in_own_process(concat!(module_path!(), "::breakp_operand_forms"), || {
        let mut ctx = big_context();
        for (name, w, want) in [
            ("vs30 !p0.x", BREAKP_NOT_VS30_WORDS, BREAKP_NOT_VS30),
            ("ps30 !p0.y", BREAKP_NOT_PS30_WORDS, BREAKP_NOT_PS30),
            ("xxxx", BREAKP_MODS_00_WORDS, BREAKP_MODS_00),
            ("xzww", BREAKP_MODS_E4_WORDS, BREAKP_MODS_E4),
            ("zzzz", BREAKP_MODS_AA_WORDS, BREAKP_MODS_AA),
            ("wwww", BREAKP_MODS_FF_WORDS, BREAKP_MODS_FF),
        ] {
            let (hr, t) = disasm(&mut ctx, w);
            assert_eq!(hr, S_OK, "{name}");
            assert_eq!(
                String::from_utf8_lossy(&t),
                String::from_utf8_lossy(want),
                "{name}"
            );
        }
    });
}

// ---- Microsoft d3dx9_34's text and the probe's bytecode (d3dx9_disasm.ms-d3dx9_34.txt) ----

const LATIN1_WORDS: &[u32] = &[
    0xfffe0200, 0x0025fffe, 0x42415443, 0x0000001c, 0x00000058, 0xfffe0200, 0x00000003, 0x0000001c,
    0x00000000, 0x00000061, 0x00000078, 0x00000002, 0x00000001, 0x00000068, 0x00000000, 0x0000007e,
    0x00010002, 0x00000001, 0x00000068, 0x00000000, 0x0000008d, 0x00020002, 0x00000001, 0x00000068,
    0x00000000, 0x61e97243, 0x72756574, 0x5f737600, 0x00305f32, 0x00030001, 0x00040001, 0x00000001,
    0x00000000, 0x616c63e9, 0xe8e90074, 0xe2e0ebea, 0xfbf6f4e4, 0xeeefe7fc, 0x00006200, 0x02000001,
    0xc00f0000, 0xa0e40000, 0x0000ffff,
];
const LATIN1: &[u8] = b"//\n// Generated by Cr\xe9ateur\n//\n// Parameters:\n//\n//   float4 \xe9clat;\n//   float4 \xe9\xe8\xea\xeb\xe0\xe2\xe4\xf4\xf6\xfb\xfc\xe7\xef\xee;\n//   float4 b;\n//\n//\n// Registers:\n//\n//   Name           Reg   Size\n//   -------------- ----- ----\n//   \xe9clat          c0       1\n//   \xe9\xe8\xea\xeb\xe0\xe2\xe4\xf4\xf6\xfb\xfc\xe7\xef\xee c1       1\n//   b              c2       1\n//\n\n    vs_2_0\n    mov oPos, c0\n\n// approximately 1 instruction slot used\n";
const LATIN1_STRUCT_WORDS: &[u32] = &[
    0xfffe0200, 0x0020fffe, 0x42415443, 0x0000001c, 0x00000030, 0xfffe0200, 0x00000001, 0x0000001c,
    0x00000000, 0x00000036, 0x00000077, 0x00000002, 0x00000001, 0x00000067, 0x00000000, 0x626f7270,
    0x73760065, 0x305f325f, 0x03000000, 0x01000100, 0x00000100, 0x00000000, 0x00005d00, 0x00003d00,
    0x00006100, 0x00003d00, 0xe974e900, 0xef616e00, 0x05006576, 0x01000000, 0x01000200, 0x4d000200,
    0x53000000, 0x0000e974, 0x02000001, 0xc00f0000, 0xa0e40000, 0x0000ffff,
];
const LATIN1_STRUCT: &[u8] = b"//\n// Generated by probe\n//\n// Parameters:\n//\n//   struct\n//   {\n//       float \xe9t\xe9;\n//       float na\xefve;\n//\n//   } St\xe9;\n//\n//\n// Registers:\n//\n//   Name         Reg   Size\n//   ------------ ----- ----\n//   St\xe9          c0       1\n//\n\n    vs_2_0\n    mov oPos, c0\n\n// approximately 1 instruction slot used\n";
const STRUCT_PAIR: &[u8] = b"//\n// Generated by probe\n//\n// Parameters:\n//\n//   struct\n//   {\n//       float x;\n//\n//   } A;\n//   \n//   struct\n//   {\n//       struct\n//       {\n//           float y;\n//\n//       } n;\n//       \n//       float z;\n//       \n//       struct\n//       {\n//           float y;\n//\n//       } m;\n//\n//   } B;\n//   \n//   float4 C;\n//   \n//   struct\n//   {\n//       float x;\n//\n//   } D;\n//\n//\n// Registers:\n//\n//   Name         Reg   Size\n//   ------------ ----- ----\n//   A            c0       1\n//   B            c1       1\n//   C            c2       1\n//   D            c3       1\n//\n\n    vs_2_0\n    mov oPos, c0\n\n// approximately 1 instruction slot used\n";
const BREAKP_NOT_VS30_WORDS: &[u32] = &[
    0xfffe0300, 0x0200001f, 0x80000000, 0xe00f0000, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000,
    0x00000000, 0x00000000, 0x0301005e, 0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000,
    0x01000060, 0xbd001000, 0x00000027, 0x02000001, 0xe00f0000, 0xa0e40000, 0x0000ffff,
];
const BREAKP_NOT_VS30: &[u8] = b"    vs_3_0\n    dcl_position o0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break_d8 p0.\n    endrep\n    mov o0, c0\n\n// approximately 10 instruction slots used\n";
const BREAKP_NOT_PS30_WORDS: &[u32] = &[
    0xffff0300, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000, 0x00000000, 0x00000000, 0x0301005e,
    0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000, 0x01000060, 0xbd551000, 0x00000027,
    0x02000001, 0x800f0800, 0xa0e40000, 0x0000ffff,
];
const BREAKP_NOT_PS30: &[u8] = b"    ps_3_0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break_d8_sat_centroid p0.xz\n    endrep\n    mov oC0, c0\n\n// approximately 10 instruction slots used\n";
const BREAKP_MODS_00_WORDS: &[u32] = &[
    0xfffe0300, 0x0200001f, 0x80000000, 0xe00f0000, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000,
    0x00000000, 0x00000000, 0x0301005e, 0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000,
    0x01000060, 0xb0001000, 0x01000060, 0xb1001000, 0x01000060, 0xb2001000, 0x01000060, 0xb3001000,
    0x01000060, 0xb4001000, 0x01000060, 0xb5001000, 0x01000060, 0xb6001000, 0x01000060, 0xb7001000,
    0x01000060, 0xb8001000, 0x01000060, 0xb9001000, 0x01000060, 0xba001000, 0x01000060, 0xbb001000,
    0x01000060, 0xbc001000, 0x01000060, 0xbd001000, 0x01000060, 0xbe001000, 0x01000060, 0xbf001000,
    0x00000027, 0x02000001, 0xe00f0000, 0xa0e40000, 0x0000ffff,
];
const BREAKP_MODS_00: &[u8] = b"    vs_3_0\n    dcl_position o0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break p0.\n      break_x2 p0.\n      break_x4 p0.\n      break_x8 p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break p0.\n      break_d8 p0.\n      break_d4 p0.\n      break_d2 p0.\n    endrep\n    mov o0, c0\n\n// approximately 55 instruction slots used\n";
const BREAKP_MODS_E4_WORDS: &[u32] = &[
    0xfffe0300, 0x0200001f, 0x80000000, 0xe00f0000, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000,
    0x00000000, 0x00000000, 0x0301005e, 0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000,
    0x01000060, 0xb0e41000, 0x01000060, 0xb1e41000, 0x01000060, 0xb2e41000, 0x01000060, 0xb3e41000,
    0x01000060, 0xb4e41000, 0x01000060, 0xb5e41000, 0x01000060, 0xb6e41000, 0x01000060, 0xb7e41000,
    0x01000060, 0xb8e41000, 0x01000060, 0xb9e41000, 0x01000060, 0xbae41000, 0x01000060, 0xbbe41000,
    0x01000060, 0xbce41000, 0x01000060, 0xbde41000, 0x01000060, 0xbee41000, 0x01000060, 0xbfe41000,
    0x00000027, 0x02000001, 0xe00f0000, 0xa0e40000, 0x0000ffff,
];
const BREAKP_MODS_E4: &[u8] = b"    vs_3_0\n    dcl_position o0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break_pp_centroid p0.z\n      break_x2_pp_centroid p0.z\n      break_x4_pp_centroid p0.z\n      break_x8_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_pp_centroid p0.z\n      break_d8_pp_centroid p0.z\n      break_d4_pp_centroid p0.z\n      break_d2_pp_centroid p0.z\n    endrep\n    mov o0, c0\n\n// approximately 55 instruction slots used\n";
const BREAKP_MODS_AA_WORDS: &[u32] = &[
    0xfffe0300, 0x0200001f, 0x80000000, 0xe00f0000, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000,
    0x00000000, 0x00000000, 0x0301005e, 0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000,
    0x01000060, 0xb0aa1000, 0x01000060, 0xb1aa1000, 0x01000060, 0xb2aa1000, 0x01000060, 0xb3aa1000,
    0x01000060, 0xb4aa1000, 0x01000060, 0xb5aa1000, 0x01000060, 0xb6aa1000, 0x01000060, 0xb7aa1000,
    0x01000060, 0xb8aa1000, 0x01000060, 0xb9aa1000, 0x01000060, 0xbaaa1000, 0x01000060, 0xbbaa1000,
    0x01000060, 0xbcaa1000, 0x01000060, 0xbdaa1000, 0x01000060, 0xbeaa1000, 0x01000060, 0xbfaa1000,
    0x00000027, 0x02000001, 0xe00f0000, 0xa0e40000, 0x0000ffff,
];
const BREAKP_MODS_AA: &[u8] = b"    vs_3_0\n    dcl_position o0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break_pp p0.yw\n      break_x2_pp p0.yw\n      break_x4_pp p0.yw\n      break_x8_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_pp p0.yw\n      break_d8_pp p0.yw\n      break_d4_pp p0.yw\n      break_d2_pp p0.yw\n    endrep\n    mov o0, c0\n\n// approximately 55 instruction slots used\n";
const BREAKP_MODS_FF_WORDS: &[u32] = &[
    0xfffe0300, 0x0200001f, 0x80000000, 0xe00f0000, 0x05000030, 0xf00f0000, 0x00000001, 0x00000000,
    0x00000000, 0x00000000, 0x0301005e, 0xb00f1000, 0xa0e40000, 0xa0e40001, 0x01000026, 0xf0e40000,
    0x01000060, 0xb0ff1000, 0x01000060, 0xb1ff1000, 0x01000060, 0xb2ff1000, 0x01000060, 0xb3ff1000,
    0x01000060, 0xb4ff1000, 0x01000060, 0xb5ff1000, 0x01000060, 0xb6ff1000, 0x01000060, 0xb7ff1000,
    0x01000060, 0xb8ff1000, 0x01000060, 0xb9ff1000, 0x01000060, 0xbaff1000, 0x01000060, 0xbbff1000,
    0x01000060, 0xbcff1000, 0x01000060, 0xbdff1000, 0x01000060, 0xbeff1000, 0x01000060, 0xbfff1000,
    0x00000027, 0x02000001, 0xe00f0000, 0xa0e40000, 0x0000ffff,
];
const BREAKP_MODS_FF: &[u8] = b"    vs_3_0\n    dcl_position o0\n    defi i0, 1, 0, 0, 0\n    setp_gt p0, c0, c1\n    rep i0\n      break_sat_pp_centroid p0\n      break_x2_sat_pp_centroid p0\n      break_x4_sat_pp_centroid p0\n      break_x8_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_sat_pp_centroid p0\n      break_d8_sat_pp_centroid p0\n      break_d4_sat_pp_centroid p0\n      break_d2_sat_pp_centroid p0\n    endrep\n    mov o0, c0\n\n// approximately 55 instruction slots used\n";
const NAN_DEF_WORDS: &[u32] = &[
    0xfffe0200, 0x05000051, 0xa00f0001, 0x7fc00000, 0xffc00000, 0x7f800001, 0xff800001, 0x05000051,
    0xa00f0002, 0x7fffffff, 0xffffffff, 0xffc00001, 0x7fc00001, 0x02000001, 0xc00f0000, 0xa0e40001,
    0x0000ffff,
];
const NAN_DEF: &[u8] = b"    vs_2_0\n    def c1, 1.#QNAN, -1.#IND, 1.#QNAN, -1.#QNAN\n    def c2, 1.#QNAN, -1.#QNAN, -1.#QNAN, 1.#QNAN\n    mov oPos, c1\n\n// approximately 1 instruction slot used\n";
