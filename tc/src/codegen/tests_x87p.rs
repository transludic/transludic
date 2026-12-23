//! Function mode's x87 arithmetic tests the function's `x87p` (func.rs X87P_REFRESH; runtime
//! fpu_pc.rs x87_add_p; deusex-web issue 2620) instead of reloading the control word after every
//! store. `x87p` is set at every entry into the function body and again after anything that may
//! have changed the control word, so the next operation sees the change: a callee (fldcw in
//! _controlfp), a fault handler that rewrites the context and resumes, a flat DOS interrupt
//! handler served at a loop head, an instruction run on the real CPU state (a DOS extender
//! call), and the function's own fldcw and fninit. A segment of two or more operations with no
//! such point inside tests it once (func.rs version_x87_segment).

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::HashMap;

const DECL: &str = "let mut x87p = x87_cw_plain(ctx.cpu.fpu.control);";
/// The declaration in a function nothing may change the control word in (func.rs x87p_generic).
const GENERIC: &str = "let x87p = P;";
const REFRESH: &str = "x87p = x87_cw_plain(ctx.cpu.fpu.control);";
const MUL: &str = "x87_mul_p(x87p, &ctx.cpu.fpu.control, ";
const SEGMENT: &str = "if x87p {";
const PLAIN_MUL: &str = "x87_mul_p(true, &ctx.cpu.fpu.control, ";
const OTHER_MUL: &str = "x87_mul_p(false, &ctx.cpu.fpu.control, ";

/// A 32-bit module (flat DOS if `dos`) whose blocks are `blocks`: (address, code), one block each.
pub(super) fn state(dos: bool, blocks: &[(u32, &[u8])]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: dos,
            ..Default::default()
        }),
        ..Default::default()
    };
    for &(addr, code) in blocks {
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(32, code, addr as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: crate::IP::Flat(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        state.blocks.insert(
            addr,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state
}

/// The function-mode text of the function at 0x1000.
fn function_text(state: &State) -> String {
    function_text_regs(state, false)
}

/// function_text, keeping the registers in locals (regmask) if `regs`, as the translation
/// does by default (mod.rs reg_writes).
fn function_text_regs(state: &State, regs: bool) -> String {
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(state, false, true, false);
    if regs {
        cg.reg_writes = super::regmask::writes(&part, &state.blocks);
    }
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    cg.buf.clone()
}

/// Where `what` occurs in `text`, in order.
pub(super) fn all(text: &str, what: &str) -> Vec<usize> {
    text.match_indices(what).map(|(at, _)| at).collect()
}

/// `text` has two multiplies with `event` between them, and a refresh (not the declaration)
/// after `event` and before the second.
fn refreshed_between(text: &str, event: &str) {
    let muls = all(text, MUL);
    assert_eq!(muls.len(), 2, "{text}");
    let at = text
        .find(event)
        .unwrap_or_else(|| panic!("{event:?} not in:\n{text}"));
    assert!(
        muls[0] < at && at < muls[1],
        "{event:?} not between the multiplies:\n{text}"
    );
    assert!(
        all(text, REFRESH)
            .iter()
            .any(|&r| at < r && r < muls[1] && !text[..r].ends_with("let mut ")),
        "no x87p refresh after {event:?} before the next multiply:\n{text}"
    );
}

const FLD1: [u8; 2] = [0xd9, 0xe8];
const FMUL: [u8; 2] = [0xd8, 0xc8]; // fmul st(0), st(0)
const FSTP: [u8; 2] = [0xdd, 0xd8]; // fstp st(0)
const RET: [u8; 1] = [0xc3];

#[test]
fn every_entry_sets_x87p_and_arithmetic_tests_it() {
    let c = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    assert_eq!(all(&text, MUL).len(), 1, "{text}");
    assert!(!text.contains("x87_mul(ctx.cpu.fpu.control"), "{text}");
    // Each entry into the body (gen_prologue, which resumed return addresses and the structured
    // form's entries also go through) sets it before any block runs.
    let decls = all(&text, DECL);
    assert!(!decls.is_empty(), "{text}");
    assert_eq!(
        decls.len(),
        all(&text, "let mut pc = entry;").len(),
        "{text}"
    );
    assert!(decls[0] < all(&text, MUL)[0], "{text}");
    // So does each entry before a segment's one test: here, in a function nothing changes the
    // control word in, to the wrapper's test (x87p_generic).
    let c = [&FLD1[..], &FMUL, &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    let decls = all(&text, GENERIC);
    assert_eq!(
        decls.len(),
        all(&text, "let mut pc = entry;").len(),
        "{text}"
    );
    assert!(decls[0] < all(&text, SEGMENT)[0], "{text}");
    // A function with a refresh point declares it from the control word at each entry.
    let c = [&FLD1[..], &FMUL, &[0xd9, 0x28], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    let decls = all(&text, DECL);
    assert!(!decls.is_empty(), "{text}");
    assert_eq!(
        decls.len(),
        all(&text, "let mut pc = entry;").len(),
        "{text}"
    );
    assert!(decls[0] < all(&text, MUL)[0], "{text}");
    // A function without x87 arithmetic has none.
    let text = function_text(&state(false, &[(0x1000, &[0x90, 0xc3])]));
    assert!(!text.contains("x87p"), "{text}");
}

#[test]
fn a_callee_control_word_change_is_seen_by_the_next_op() {
    // fld1; fmul; call 0x1100; fmul; fstp; ret (the callee: ret).
    let call: [u8; 5] = [0xe8, 0xf7, 0x00, 0x00, 0x00]; // 0x1004 + 5 + 0xf7 = 0x1100
    let c = [&FLD1[..], &FMUL, &call].concat();
    let after = [&FMUL[..], &FSTP, &RET].concat();
    let s = state(false, &[(0x1000, &c), (0x1009, &after), (0x1100, &RET)]);
    // Registers kept in ctx (reload) and in locals (reload_after's partial reload).
    refreshed_between(&function_text(&s), "let ret = ");
    let text = function_text_regs(&s, true);
    assert!(text.contains("regs.reload_m::<"), "{text}");
    refreshed_between(&text, "let ret = ");
}

#[test]
fn a_handler_resume_control_word_change_is_seen_by_the_next_op() {
    // fld1; fmul; idiv ebp (a divide error the handler may resume after, having changed the
    // context's control word); fmul; fstp; ret.
    let c = [&FLD1[..], &FMUL, &[0xf7, 0xfd], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(true, &[(0x1000, &c)]));
    let resume = text.find("Some(to) if to == 0x1006 =>").expect(&text);
    let brk = resume + text[resume..].find("break 'de").expect(&text);
    assert!(
        text[resume..brk].contains(REFRESH),
        "the resume arm doesn't refresh x87p:\n{text}"
    );
    refreshed_between(&text, "Some(to) if to == 0x1006 =>");
}

#[test]
fn fldcw_and_fninit_are_seen_by_the_next_op() {
    // fld1; fmul; fldcw [eax]; fmul; fstp; ret.
    let c = [&FLD1[..], &FMUL, &[0xd9, 0x28], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    refreshed_between(&text, "ctx.cpu.fpu.set_control(cw);");
    // fld1; fmul; fstp; fninit; fld1; fmul; fstp; ret.
    let c = [
        &FLD1[..],
        &FMUL,
        &FSTP,
        &[0xdb, 0xe3],
        &FLD1,
        &FMUL,
        &FSTP,
        &RET,
    ]
    .concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    refreshed_between(&text, "ctx.cpu.fpu.set_control(0x037f);");
}

#[test]
fn a_dos_interrupt_control_word_change_is_seen_by_the_next_op() {
    // A flat DOS loop (fld1; fmul; fstp; dec ecx; jnz back; then fld1; fmul; fstp; ret): its
    // head serves interrupts, whose handlers may change the control word.
    let body = [&FLD1[..], &FMUL, &FSTP, &[0x49, 0x75, 0xf7]].concat();
    let tail = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(true, &[(0x1000, &body), (0x1009, &tail)]));
    let serve = text
        .find("runtime::interrupt::serve(ctx);")
        .unwrap_or_else(|| panic!("no interrupt serve:\n{text}"));
    let end = serve + text[serve..].find('}').unwrap();
    assert!(
        text[serve..end].contains(REFRESH),
        "the interrupt serve doesn't refresh x87p:\n{text}"
    );
    assert!(all(&text, MUL).iter().any(|&m| m > end), "{text}");
}

#[test]
fn a_dos_extender_call_control_word_change_is_seen_by_the_next_op() {
    // fld1; fmul; int 0x31 (into the DOS extender, run on the real CPU state: localize's sync,
    // which may run the program's own handlers); fmul; fstp; ret.
    let c = [&FLD1[..], &FMUL, &[0xcd, 0x31], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(true, &[(0x1000, &c)]));
    refreshed_between(&text, "runtime::dos::int(ctx, ");
}

/// The segment test at `at` (SEGMENT): its plain version, then the other, each with `n`
/// multiplies; the text after the segment.
fn segment(text: &str, at: usize, n: usize) -> &str {
    let rest = &text[at + SEGMENT.len()..];
    let split = rest.find("} else {").expect(text);
    let plain = &rest[..split];
    assert_eq!(all(plain, PLAIN_MUL).len(), n, "{text}");
    assert!(!plain.contains(OTHER_MUL) && !plain.contains(MUL), "{text}");
    // The other version ends at the brace that closes the else.
    let rest = &rest[split + "} else {".len()..];
    let mut depth = 1;
    let end = rest
        .char_indices()
        .find(|&(_, c)| {
            depth += i32::from(c == '{') - i32::from(c == '}');
            depth == 0
        })
        .map(|(i, _)| i)
        .expect(text);
    let other = &rest[..end];
    assert_eq!(all(other, OTHER_MUL).len(), n, "{text}");
    assert!(!other.contains(PLAIN_MUL) && !other.contains(MUL), "{text}");
    &rest[end..]
}

#[test]
fn a_segment_of_operations_tests_x87p_once() {
    // fld1; fmul; fmul; fmul; fstp; ret: one test, then three bare multiplies or three that
    // test the control word.
    let c = [&FLD1[..], &FMUL, &FMUL, &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    let tests = all(&text, SEGMENT);
    assert_eq!(tests.len(), 1, "{text}");
    assert_eq!(all(&text, MUL).len(), 0, "{text}");
    segment(&text, tests[0], 3);
}

#[test]
fn a_refresh_point_ends_a_segment() {
    // fld1; fmul; fmul; fldcw [eax]; fmul; fmul; fstp; ret: the fldcw (and its refresh) lies
    // between two segments, in neither, so the second tests the new control word.
    let c = [
        &FLD1[..],
        &FMUL,
        &FMUL,
        &[0xd9, 0x28],
        &FMUL,
        &FMUL,
        &FSTP,
        &RET,
    ]
    .concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    let tests = all(&text, SEGMENT);
    assert_eq!(tests.len(), 2, "{text}");
    let after = segment(&text, tests[0], 2);
    let between = &after[..after.find(SEGMENT).expect(&text)];
    assert_eq!(
        all(between, "ctx.cpu.fpu.set_control(cw);").len(),
        1,
        "{text}"
    );
    assert_eq!(
        all(&text, "ctx.cpu.fpu.set_control(cw);").len(),
        1,
        "{text}"
    );
    let set = between.find("ctx.cpu.fpu.set_control(cw);").unwrap();
    assert!(between[set..].contains(REFRESH), "{text}");
    segment(&text, tests[1], 2);
}

#[test]
fn a_function_nothing_changes_the_control_word_in_is_generic_over_x87p() {
    // fld1; fmul; fmul; fstp; ret: no refresh point. The wrapper tests the control word once and
    // runs the body's plain instance; the other is a cold function of its own.
    let c = [&FLD1[..], &FMUL, &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    for want in [
        "if x87_cw_plain(ctx.cpu.fpu.control) { f_1000_b::<true>(ctx, entry) } else { f_1000_s(ctx, entry) }",
        "fn f_1000_b<const P: bool>(ctx: &mut Context, entry: u32) -> u32 {",
        "#[cold]\n#[inline(never)]\nfn f_1000_s(ctx: &mut Context, entry: u32) -> u32 { f_1000_b::<false>(ctx, entry) }",
    ] {
        assert!(text.contains(want), "{want:?} not in:\n{text}");
    }
    assert!(!text.contains(REFRESH), "{text}");
    assert_eq!(all(&text, SEGMENT).len(), 1, "{text}");
    // A function with single operations only keeps one body: fld1; fmul; fstp; ret.
    let c = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let text = function_text(&state(false, &[(0x1000, &c)]));
    assert!(text.contains(DECL), "{text}");
    assert!(
        !text.contains("const P") && !text.contains("f_1000_s"),
        "{text}"
    );
    // Each refresh point between two segments keeps x87p a variable of the one function:
    // fldcw, a callee (0x1006 + 5 + 0xf5 = 0x1100), a resumable divide error.
    let call: [u8; 5] = [0xe8, 0xf5, 0x00, 0x00, 0x00];
    let two = [&FLD1[..], &FMUL, &FMUL].concat();
    let tail = [&FMUL[..], &FMUL, &FSTP, &RET].concat();
    for (dos, blocks) in [
        (
            false,
            vec![(0x1000, [&two[..], &[0xd9, 0x28], &tail].concat())],
        ),
        (
            false,
            vec![
                (0x1000, [&two[..], &call].concat()),
                (0x100b, tail.clone()),
                (0x1100, RET.to_vec()),
            ],
        ),
        (
            true,
            vec![(0x1000, [&two[..], &[0xf7, 0xfd], &tail].concat())],
        ),
    ] {
        let blocks: Vec<(u32, &[u8])> = blocks.iter().map(|(a, c)| (*a, &c[..])).collect();
        let text = function_text(&state(dos, &blocks));
        assert_eq!(all(&text, SEGMENT).len(), 2, "{text}");
        assert!(text.contains(DECL), "{text}");
        assert!(
            !text.contains("const P") && !text.contains("f_1000_s"),
            "{text}"
        );
    }
}
