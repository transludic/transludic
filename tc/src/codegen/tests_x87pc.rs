//! x87 arithmetic and fst m32 go through runtime fpu_pc.rs's helpers with the live control word
//! (deusex-web issue 2463: PC and RC), in the operand order the interpreter uses (runtime
//! interp/tests_x87pc.rs runs both against the host x87); fldcw and fninit through
//! FPU::set_control, which reports what stays approximate.

use super::tests::{gen32, gen32_fpu};

fn has(text: &str, want: &str) {
    assert!(text.contains(want), "{want:?} not in:\n{text}");
}

#[test]
fn arithmetic_uses_the_control_word() {
    let cw = "ctx.cpu.fpu.control";
    let st = |i| format!("ctx.cpu.fpu.get({i})");
    has(
        &gen32(&[0xd8, 0xc1]),
        &format!("x87_add({cw}, {}, {})", st(0), st(1)),
    );
    has(
        &gen32(&[0xd8, 0xe1]),
        &format!("x87_sub({cw}, {}, {})", st(0), st(1)),
    );
    // fsubr/fdivr st(0), st(1): st(1) - st(0)
    has(
        &gen32(&[0xd8, 0xe9]),
        &format!("x87_sub({cw}, {}, {})", st(1), st(0)),
    );
    has(
        &gen32(&[0xd8, 0xc9]),
        &format!("x87_mul({cw}, {}, {})", st(0), st(1)),
    );
    has(
        &gen32(&[0xd8, 0xf9]),
        &format!("x87_div({cw}, {}, {})", st(1), st(0)),
    );
    // fdivp st(1), st(0): st(1) / st(0) into st(1)
    has(
        &gen32(&[0xde, 0xf9]),
        &format!("x87_div({cw}, {}, {})", st(1), st(0)),
    );
    has(&gen32(&[0xd9, 0xfa]), &format!("x87_sqrt({cw}, {})", st(0)));
    // fiadd/fisubr dword [eax]
    has(
        &gen32(&[0xda, 0x00]),
        &format!("x87_add({cw}, {}, (", st(0)),
    );
    has(&gen32(&[0xda, 0x28]), "x87_sub(ctx.cpu.fpu.control, (");
    // a static stack: the locals
    has(
        &gen32_fpu(&[0xd8, 0xc1], Some(2)),
        &format!("f1 = x87_add({cw}, f1, f0)"),
    );
}

#[test]
fn single_stores_round_by_the_control_word() {
    has(
        &gen32(&[0xd9, 0x18]),
        "x87_to_f32(ctx.cpu.fpu.control, ctx.cpu.fpu.get(0))",
    );
    // a double store is exact
    let t = gen32(&[0xdd, 0x18]);
    assert!(!t.contains("x87_to_f32"), "{t}");
}

#[test]
fn control_word_loads_report() {
    has(&gen32(&[0xd9, 0x28]), "ctx.cpu.fpu.set_control(cw);");
    has(&gen32(&[0xdb, 0xe3]), "ctx.cpu.fpu.set_control(0x037f);");
}
