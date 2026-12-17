//! Shader model 2+ instructions whose length leaves out sources the opcode reads (issue 1064):
//! the parser refuses them, so the GLSL/WGSL translators never index a missing operand. The
//! counts are Wine's (dlls/wined3d/shader_sm1.c vs_opcode_table/ps_opcode_table).

use super::shader::asm::*;
use super::shader::{op, parse, reg};

const END: u32 = 0x0000_ffff;

fn r(n: u32) -> u32 {
    src(reg::TEMP, n, "xyzw", 0)
}

#[test]
fn sm2_add_with_one_source_is_refused() {
    // add r0, r1 (length 2: one source).
    let t = [
        ps(2, 0),
        ins_len(op::ADD, 2),
        dst(reg::TEMP, 0, 0xf),
        r(1),
        END,
    ];
    assert!(parse(&t).is_err(), "{:?}", parse(&t));
    // The full form parses.
    let t = [
        ps(2, 0),
        ins_len(op::ADD, 3),
        dst(reg::TEMP, 0, 0xf),
        r(1),
        r(2),
        END,
    ];
    assert!(parse(&t).is_ok());
}

#[test]
fn sm2_texld_without_sampler_is_refused() {
    let t = [
        ps(2, 0),
        ins_len(op::TEX, 2),
        dst(reg::TEMP, 0, 0xf),
        src(reg::TEXTURE, 0, "xyzw", 0),
        END,
    ];
    assert!(parse(&t).is_err());
    let t = [
        ps(2, 0),
        ins_len(op::TEX, 3),
        dst(reg::TEMP, 0, 0xf),
        src(reg::TEXTURE, 0, "xyzw", 0),
        src(reg::SAMPLER, 0, "xyzw", 0),
        END,
    ];
    assert!(parse(&t).is_ok());
}

#[test]
fn sm2_flow_and_mad_short_forms_are_refused() {
    // if with no source, mad with two, texldd with three.
    for (op, n) in [
        (op::IF, 0usize),
        (op::MAD, 2),
        (op::TEXLDD, 3),
        (op::SINCOS, 1),
    ] {
        let has_dst = op != op::IF;
        let mut t = vec![ps(2, 1), ins_len(op, (n + has_dst as usize) as u32)];
        if has_dst {
            t.push(dst(reg::TEMP, 0, 0x3));
        }
        t.extend((0..n as u32).map(r));
        t.push(END);
        assert!(parse(&t).is_err(), "opcode {op} with {n} sources");
    }
}

#[test]
fn sm3_one_source_forms_parse() {
    // vs_3_0/ps_3_0 sincos and sgn take one source (Wine's 3.0 rows).
    for op in [op::SINCOS, op::SGN] {
        let t = [ps(3, 0), ins_len(op, 2), dst(reg::TEMP, 0, 0x3), r(1), END];
        assert!(parse(&t).is_ok(), "opcode {op}: {:?}", parse(&t));
    }
}
