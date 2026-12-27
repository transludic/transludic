//! x87cw's rules beyond the callee's own instructions (deusex-web issue 2753): a call to a
//! system call (builtin, by its hint), a block that falls through into another function, and
//! a flat DOS program's loop, whose head serves the program's interrupt handlers.

use super::tests::state;
use super::tests_x87cw::{FLD1, FLDCW, FMUL, FSTP, RET, caller_of, keeps, rel};
use crate::{BlockType, State};

/// call dword [0x2000]: a system call once hinted.
const CALL_MEM: [u8; 6] = [0xff, 0x15, 0x00, 0x20, 0x00, 0x00];

/// `s` with the instruction at `at` (`call [IAT]` or `jmp [IAT]`) hinted as the builtin
/// `hint`, as gather does (block.rs control_flow_indirect).
fn hinted(mut s: State, at: u32, hint: &str) -> State {
    let i = s
        .blocks
        .values_mut()
        .filter_map(|b| match &mut b.ty {
            BlockType::Instrs(is) => Some(is),
            _ => None,
        })
        .flatten()
        .find(|i| i.iced.ip32() == at)
        .expect("the instruction");
    i.hint = Some(hint.to_string());
    s
}

#[test]
fn a_builtin_that_may_change_the_control_word_is_not_kept() {
    // The callee at 0x1100: call [0x2000] hinted as `hint`; ret.
    for (hint, kept) in [
        ("msvcrt::_controlfp", false),
        ("msvcrt::_control87", false),
        ("msvcrt::_fpreset", false),
        ("msvcrt::sqrt", true),
        ("msvcrt::memset", true),
        ("msvcrt::_ftol", true),
    ] {
        let s = hinted(caller_of(&CALL_MEM, &[(0x1106, &RET)]), 0x1100, hint);
        let k = keeps(&s);
        assert_eq!(k.contains(&0x1100), kept, "{hint}: {k:x?}");
        assert_eq!(k.contains(&0x1000), kept, "{hint}: caller: {k:x?}");
    }
}

#[test]
fn a_call_to_a_builtin_thunk_is_not_kept_unless_it_keeps_it() {
    // The callee at 0x1100: call 0x1200; ret, 0x1200 being the thunk `jmp [0x2000]`, hinted
    // as `hint` (func.rs resolve_call: CallTarget::Builtin).
    let call = rel(0xe8, 0x1100, 0x1200);
    let thunk = [0xff, 0x25, 0x00, 0x20, 0x00, 0x00];
    for (hint, kept) in [("msvcrt::_controlfp", false), ("msvcrt::floor", true)] {
        let s = hinted(
            caller_of(&call, &[(0x1105, &RET), (0x1200, &thunk)]),
            0x1200,
            hint,
        );
        let k = keeps(&s);
        assert_eq!(k.contains(&0x1100), kept, "{hint}: {k:x?}");
        assert_eq!(k.contains(&0x1000), kept, "{hint}: caller: {k:x?}");
    }
}

#[test]
fn a_fall_through_into_a_function_that_loads_it_doesnt_keep_it() {
    // 0x1000: call 0x1104; call 0x1100; fld1; fmul; fstp; ret. 0x1100: fld1; fstp, falling
    // through into the function at 0x1104 (`callee`).
    let head = rel(0xe8, 0x1000, 0x1104);
    let second = rel(0xe8, 0x1005, 0x1100);
    let tail = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let falls = [&FLD1[..], &FSTP].concat();
    let writer = [&FLDCW[..], &RET].concat();
    for (what, callee, kept) in [("fldcw", &writer[..], false), ("a leaf", &RET[..], true)] {
        let s = state(
            false,
            &[
                (0x1000, &head),
                (0x1005, &second),
                (0x100a, &tail),
                (0x1100, &falls),
                (0x1104, callee),
            ],
        );
        // 0x1104 is a function of its own, not a block of 0x1100's.
        let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
        assert_eq!(part.owner.get(&0x1104), Some(&0x1104), "{what}");
        assert_eq!(part.owner.get(&0x1100), Some(&0x1100), "{what}");
        let k = keeps(&s);
        assert_eq!(k.contains(&0x1104), kept, "{what}: {k:x?}");
        assert_eq!(k.contains(&0x1100), kept, "{what}: falls through: {k:x?}");
    }
}

#[test]
fn a_flat_dos_loop_serves_interrupts_so_doesnt_keep_it() {
    // The callee at 0x1100: a loop (fld1; fstp; dec ecx; jnz 0x1100), then ret. In a flat DOS
    // program its head serves the interrupt handlers, which may load the control word.
    let lp = [&FLD1[..], &FSTP, &[0x49, 0x75, 0xf9]].concat();
    for dos in [false, true] {
        let head = [&FLD1[..], &FMUL, &FMUL, &rel(0xe8, 0x1006, 0x1100)].concat();
        let tail = [&FMUL[..], &FMUL, &FSTP, &RET].concat();
        let s = state(
            dos,
            &[
                (0x1000, &head),
                (0x100b, &tail),
                (0x1100, &lp),
                (0x1107, &RET),
            ],
        );
        let k = keeps(&s);
        assert_eq!(k.contains(&0x1100), !dos, "dos {dos}: {k:x?}");
        assert_eq!(k.contains(&0x1000), !dos, "dos {dos}: caller: {k:x?}");
    }
}

#[test]
fn a_fall_through_into_unknown_code_doesnt_keep_it() {
    // 0x1000: call 0x1100; fld1; fmul; fstp; ret. 0x1100: fld1; fstp, falling through to 0x1104,
    // where gather found no code (data, or code it couldn't decode): no function's, so nothing
    // is known about what it does to the control word. With a ret there it keeps it.
    let head = rel(0xe8, 0x1000, 0x1100);
    let tail = [&FLD1[..], &FMUL, &FSTP, &RET].concat();
    let falls = [&FLD1[..], &FSTP].concat();
    for (what, more, kept) in [("no code", None, false), ("a ret", Some(&RET[..]), true)] {
        let mut code: Vec<(u32, &[u8])> = vec![(0x1000, &head), (0x1005, &tail), (0x1100, &falls)];
        code.extend(more.map(|m| (0x1104, m)));
        let s = state(false, &code);
        let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1000, &[]);
        assert_eq!(!part.owner.contains_key(&0x1104), more.is_none(), "{what}");
        let k = keeps(&s);
        assert_eq!(k.contains(&0x1100), kept, "{what}: {k:x?}");
    }
}
