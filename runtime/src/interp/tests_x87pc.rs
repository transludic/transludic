//! x87 precision and rounding control (runtime fpu_pc.rs, deusex-web issue 2463) against the
//! host CPU's x87: every vector in tests_x87pc_vectors.rs (deusex-web tools/x87pc/gen_vectors.py
//! runs tools/x87pc/x87oracle.c) is one instruction under one control word, PC 24 and 53 by the
//! four RC modes, from fadd/fsub/fsubr/fmul/fdiv/fdivr st(1), their m32/m64 forms and fsqrt to
//! fld m64, fild m32, fist m32 and fst m32 (which PC doesn't touch; fist and fst m32 round by RC,
//! PC 64 too).
//! Each runs in the interpreter, and through the helpers tc Rust mode emits (codegen/fpu.rs: the
//! same operand order, tests_x87pc.rs there checks the text).

use super::isa::step;
use super::tests_x87pc_vectors::VECTORS;
use crate::{CPU, Context, Memory};

const M: u32 = 0x2000;

fn bytes(op: &str) -> Vec<u8> {
    let d = M.to_le_bytes();
    let mem = |a: u8, b: u8| [a, b, d[0], d[1], d[2], d[3]].to_vec();
    match op {
        "fadd" => vec![0xd8, 0xc1],
        "fsub" => vec![0xd8, 0xe1],
        "fsubr" => vec![0xd8, 0xe9],
        "fmul" => vec![0xd8, 0xc9],
        "fdiv" => vec![0xd8, 0xf1],
        "fdivr" => vec![0xd8, 0xf9],
        "fsqrt" => vec![0xd9, 0xfa],
        "fadd_m64" => mem(0xdc, 0x05),
        "fsub_m64" => mem(0xdc, 0x25),
        "fmul_m32" => mem(0xd8, 0x0d),
        "fdivr_m32" => mem(0xd8, 0x3d),
        "fst_m32" => mem(0xd9, 0x15),
        "fist32" => mem(0xdb, 0x15),
        "fld_m64" => mem(0xdd, 0x05),
        "fild32" => mem(0xdb, 0x05),
        _ => panic!("op {op}"),
    }
}

fn decode(b: &[u8]) -> iced_x86::Instruction {
    let i = iced_x86::Decoder::with_ip(32, b, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(i.len(), b.len(), "{b:02x?}");
    i
}

/// The interpreter's result: st0's bits, or the single fst m32 stored.
fn interp(op: &str, cw: u16, a: u64, b: u64) -> u64 {
    let mut c = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    c.cpu.fpu.control = cw;
    match op {
        "fld_m64" => c.memory.write::<u64>(M, a),
        "fild32" => c.memory.write::<u32>(M, a as u32),
        _ => {
            if !matches!(op, "fsqrt" | "fst_m32" | "fist32") && !op.contains("_m") {
                c.cpu.fpu.push(f64::from_bits(b));
            }
            c.cpu.fpu.push(f64::from_bits(a));
            if op.ends_with("_m64") {
                c.memory.write::<u64>(M, b);
            } else if op.ends_with("_m32") {
                c.memory.write::<u32>(M, b as u32);
            }
        }
    }
    step(&mut c, &decode(&bytes(op)));
    if matches!(op, "fst_m32" | "fist32") {
        c.memory.read::<u32>(M) as u64
    } else {
        c.cpu.fpu.get(0).to_bits()
    }
}

/// The helpers tc Rust mode emits for the same instruction, None where it emits none. `form`:
/// 0 the block-mode helper (x87_mul(cw, ..)); 1 the function-mode one with the function's `x87p`
/// as tc sets it (x87_mul_p(x87_cw_plain(cw), &cw, ..)); 2 the function-mode one with a stale
/// false `x87p` (the control word was plain when last checked and may not be now).
fn helpers(op: &str, form: u8, cw: u16, a: u64, b: u64) -> Option<u64> {
    let (x, y) = (f64::from_bits(a), f64::from_bits(b));
    let y32 = f32::from_bits(b as u32) as f64;
    match form {
        1 => return helpers_p(op, crate::x87_cw_plain(cw), cw, x, y, y32),
        2 => return helpers_p(op, false, cw, x, y, y32),
        _ => {}
    }
    Some(
        match op {
            "fadd" | "fadd_m64" => crate::x87_add(cw, x, y),
            "fsub" | "fsub_m64" => crate::x87_sub(cw, x, y),
            "fsubr" => crate::x87_sub(cw, y, x),
            "fmul" => crate::x87_mul(cw, x, y),
            "fdiv" => crate::x87_div(cw, x, y),
            "fdivr" => crate::x87_div(cw, y, x),
            "fsqrt" => crate::x87_sqrt(cw, x),
            "fmul_m32" => crate::x87_mul(cw, x, y32),
            "fdivr_m32" => crate::x87_div(cw, y32, x),
            "fst_m32" => return Some(crate::x87_to_f32(cw, x).to_bits() as u64),
            _ => return None,
        }
        .to_bits(),
    )
}

/// helpers' forms 1 and 2: the function-mode helpers given `p`, the function's x87p.
fn helpers_p(op: &str, p: bool, cw: u16, x: f64, y: f64, y32: f64) -> Option<u64> {
    Some(
        match op {
            "fadd" | "fadd_m64" => crate::x87_add_p(p, &cw, x, y),
            "fsub" | "fsub_m64" => crate::x87_sub_p(p, &cw, x, y),
            "fsubr" => crate::x87_sub_p(p, &cw, y, x),
            "fmul" => crate::x87_mul_p(p, &cw, x, y),
            "fdiv" => crate::x87_div_p(p, &cw, x, y),
            "fdivr" => crate::x87_div_p(p, &cw, y, x),
            "fsqrt" => crate::x87_sqrt_p(p, &cw, x),
            "fmul_m32" => crate::x87_mul_p(p, &cw, x, y32),
            "fdivr_m32" => crate::x87_div_p(p, &cw, y32, x),
            "fst_m32" => return Some(crate::x87_to_f32_p(p, &cw, x).to_bits() as u64),
            _ => return None,
        }
        .to_bits(),
    )
}

#[test]
fn x87_precision_and_rounding_control_match_the_hardware() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1); the vectors are the hardware's with it.
    let _pc = crate::x87_pc_scope(true);
    let mut bad = Vec::new();
    for &(op, cw, a, b, want) in VECTORS {
        let got = interp(op, cw, a, b);
        if got != want {
            bad.push(format!(
                "interp {op} cw={cw:#05x} {a:016x} {b:016x}: {got:016x} want {want:016x}"
            ));
        }
        for form in 0..3 {
            if let Some(got) = helpers(op, form, cw, a, b)
                && got != want
            {
                bad.push(format!(
                    "tc form {form} {op} cw={cw:#05x} {a:016x} {b:016x}: {got:016x} want {want:016x}"
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} differ:\n{}",
        bad.len(),
        VECTORS.len(),
        bad[..bad.len().min(40)].join("\n")
    );
}

#[test]
fn vectors_cover_every_mode() {
    // PC 24 and 53 by RC 0-3 for the arithmetic, and PC 64 for the stores.
    for pc in [0u16, 2] {
        for rc in 0..4u16 {
            let cw = 0x07f | pc << 8 | rc << 10;
            for op in [
                "fadd", "fsub", "fsubr", "fmul", "fdiv", "fdivr", "fsqrt", "fst_m32",
            ] {
                assert!(
                    VECTORS.iter().any(|v| v.0 == op && v.1 == cw),
                    "{op} {cw:#x}"
                );
            }
        }
    }
}
