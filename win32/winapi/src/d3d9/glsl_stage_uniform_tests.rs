//! GL: each stage's integer and boolean constants are uniforms of their own (issue 1055). GL
//! links a uniform both stages declare as one, so vertex and pixel i#/b# values overwrote each
//! other; Wine names them per stage (dlls/wined3d/glsl_shader.c: vs_i/ps_i, vs_b/ps_b).

use super::glsl::{self, PsKey, VsKey};
use super::shader::asm::*;
use super::shader::{op, parse, reg};

const END: u32 = 0x0000_ffff;

/// rep i0 / endrep / if b0 / endif / mov <out>, c0
fn flow(version: u32, out: u32) -> Vec<u32> {
    vec![
        version,
        ins_len(op::REP, 1),
        src(reg::CONSTINT, 0, "xyzw", 0),
        ins_len(op::ENDREP, 0),
        ins_len(op::IF, 1),
        src(reg::CONSTBOOL, 0, "xyzw", 0),
        ins_len(op::ENDIF, 0),
        ins_len(op::MOV, 2),
        out,
        src(reg::CONST, 0, "xyzw", 0),
        END,
    ]
}

#[test]
fn int_and_bool_uniforms_are_per_stage() {
    let ps = parse(&flow(ps(3, 0), dst(reg::COLOROUT, 0, 0xf))).unwrap();
    let p = glsl::pixel(&ps, PsKey::default()).unwrap().glsl;
    assert!(
        p.contains("uniform ivec4 pi[16]") && p.contains("uniform bool pb[16]"),
        "{p}"
    );
    assert!(p.contains("pi[0].x") && p.contains("if (pb[0])"), "{p}");
    assert!(!p.contains("vi[") && !p.contains("vb["), "{p}");
    let vs = parse(&flow(vs(3, 0), dst(reg::TEXCRDOUT, 0, 0xf))).unwrap();
    let v = glsl::vertex(&vs, VsKey::default()).unwrap().glsl;
    assert!(
        v.contains("uniform ivec4 vi[16]") && v.contains("if (vb[0])"),
        "{v}"
    );
    assert!(!v.contains("pi[") && !v.contains("pb["), "{v}");
}
