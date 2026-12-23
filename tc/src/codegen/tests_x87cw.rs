//! x87cw.rs: which functions keep the x87 control word, and no `x87p` refresh after a call to
//! one (deusex-web issue 2620), so a caller with nothing else to refresh for is generic over
//! it (func.rs x87p_generic).

use super::CodeGen;
use super::tests_x87p::{all, state};
use crate::State;
use std::collections::HashMap;

pub(super) const REFRESH: &str = "x87p = x87_cw_plain(ctx.cpu.fpu.control);";
pub(super) const GENERIC: &str = "let x87p = P;";

pub(super) const FLD1: [u8; 2] = [0xd9, 0xe8];
pub(super) const FMUL: [u8; 2] = [0xd8, 0xc8]; // fmul st(0), st(0)
pub(super) const FSTP: [u8; 2] = [0xdd, 0xd8]; // fstp st(0)
pub(super) const RET: [u8; 1] = [0xc3];
pub(super) const FLDCW: [u8; 3] = [0xd9, 0x28, 0x90]; // fldcw [eax]; nop
const IDIV: [u8; 2] = [0xf7, 0xf9]; // idiv ecx
const CALL_EAX: [u8; 2] = [0xff, 0xd0];

/// A rel32 call or jmp (`op` 0xe8 or 0xe9) at `at` to `to`.
pub(super) fn rel(op: u8, at: u32, to: u32) -> [u8; 5] {
    let d = to.wrapping_sub(at + 5).to_le_bytes();
    [op, d[0], d[1], d[2], d[3]]
}

/// x87cw::keeps of the module `blocks`, functions found from 0x1000.
pub(super) fn keeps(s: &State) -> std::collections::HashSet<u32> {
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    super::x87cw::keeps(&part, &s.blocks, s.module.is_flat_dos())
}

/// The text of the function at 0x1000 with x87cw's summary, registers kept in locals if
/// `regs`.
pub(super) fn text(s: &State, regs: bool) -> String {
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(s, false, true, false);
    if regs {
        cg.reg_writes = super::regmask::writes(&part, &s.blocks);
    }
    cg.cw_keeps = super::x87cw::keeps(&part, &s.blocks, s.module.is_flat_dos());
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    cg.gen_function(f, &part, &s.blocks, &HashMap::new());
    cg.buf.clone()
}

/// 0x1000: fld1; fmul; fmul; call 0x1100; fmul; fmul; fstp; ret, the callee at 0x1100 being
/// `callee` (and whatever `more` adds).
pub(super) fn caller_of(callee: &[u8], more: &[(u32, &[u8])]) -> State {
    let head = [&FLD1[..], &FMUL, &FMUL, &rel(0xe8, 0x1006, 0x1100)].concat();
    let tail = [&FMUL[..], &FMUL, &FSTP, &RET].concat();
    let mut blocks: Vec<(u32, &[u8])> = vec![(0x1000, &head), (0x100b, &tail), (0x1100, callee)];
    blocks.extend_from_slice(more);
    state(false, &blocks)
}

#[test]
fn which_functions_keep_the_control_word() {
    // Calls end their block: the return address starts the next.
    let call_1200 = rel(0xe8, 0x1100, 0x1200);
    let back = rel(0xe8, 0x1200, 0x1100);
    let jmp_1200 = rel(0xe9, 0x1100, 0x1200);
    let writer = [&FLDCW[..], &RET].concat();
    let x87 = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let idiv = [&IDIV[..], &RET].concat();
    let ret_1105: (u32, &[u8]) = (0x1105, &RET);
    let ret_1205: (u32, &[u8]) = (0x1205, &RET);
    for (what, callee, more, kept) in [
        ("a leaf", &RET[..], vec![], true),
        ("a leaf with x87 arithmetic", &x87[..], vec![], true),
        ("fldcw", &writer[..], vec![], false),
        (
            "a call to fldcw",
            &call_1200[..],
            vec![ret_1105, (0x1200, &writer[..])],
            false,
        ),
        (
            "a tail jump to fldcw",
            &jmp_1200[..],
            vec![(0x1200, &writer[..])],
            false,
        ),
        (
            "a call to a leaf",
            &call_1200[..],
            vec![ret_1105, (0x1200, &RET[..])],
            true,
        ),
        (
            "a cycle",
            &call_1200[..],
            vec![ret_1105, (0x1200, &back[..]), ret_1205],
            true,
        ),
        ("a divide error's resume", &idiv[..], vec![], false),
        (
            "an indirect call",
            &CALL_EAX[..],
            vec![(0x1102, &RET[..])],
            false,
        ),
    ] {
        let k = keeps(&caller_of(callee, &more));
        assert_eq!(k.contains(&0x1100), kept, "{what}: {k:x?}");
        // The caller keeps it exactly when its callee does.
        assert_eq!(k.contains(&0x1000), kept, "{what}: caller: {k:x?}");
    }
}

#[test]
fn a_call_to_a_function_that_keeps_it_needs_no_refresh() {
    for regs in [false, true] {
        // The callee keeps the control word: no refresh, and the caller is generic over x87p
        // (its only test is the wrapper's).
        let t = text(&caller_of(&RET, &[]), regs);
        assert!(!t.contains(REFRESH), "regs {regs}:\n{t}");
        assert!(t.contains(GENERIC), "regs {regs}:\n{t}");
        // The callee loads the control word: refreshed after the call, before the multiplies.
        let writer = [&FLDCW[..], &RET].concat();
        let t = text(&caller_of(&writer, &[]), regs);
        let at = t.find("let ret = ").expect("the call");
        let after: Vec<usize> = all(&t, REFRESH).into_iter().filter(|&r| r > at).collect();
        assert!(
            !after.is_empty(),
            "regs {regs}: no refresh after the call:\n{t}"
        );
        assert!(!t.contains(GENERIC), "regs {regs}:\n{t}");
    }
}
