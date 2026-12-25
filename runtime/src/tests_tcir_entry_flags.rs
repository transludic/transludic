//! The direction flag a compiled function is entered with (tcir.rs `enter`,
//! `enter_with_flags`, `enter_dos`): clear at its own entry under Windows' calling convention,
//! preserved in the middle (after a jump between parts of a split function or an interpreter
//! step), and always preserved in flat DOS (`enter_dos`). The arithmetic flags go in at the
//! own entry by `enter_with_flags` and `enter_dos`.

use crate::tcir::{TFn, enter, enter_dos, enter_with_flags};
use crate::{Context, Flags};

const FUNC: u32 = 0x1000;
const MIDDLE: u32 = 0x1010;
const PC: u32 = 0x2000;

/// An ordinary return, the flags as they were found.
unsafe extern "C-unwind" fn body(_: *mut u8, _: *mut u8, _: u32) -> u64 {
    crate::exit_kind::pack(crate::exit_kind::EXIT_RET, PC)
}

#[test]
fn the_direction_flag_is_cleared_only_at_a_functions_own_entry() {
    let given = Flags::DF | Flags::CF | Flags::ZF;
    let arith = Flags::CF | Flags::ZF;
    type Enter = fn(&mut Context, u32, u32, TFn) -> u32;
    let cases: [(&str, Enter, u32, Flags); 6] = [
        ("enter, own entry", enter, FUNC, Flags::empty()),
        ("enter, middle", enter, MIDDLE, given),
        ("with flags, own entry", enter_with_flags, FUNC, arith),
        ("with flags, middle", enter_with_flags, MIDDLE, given),
        ("dos, own entry", enter_dos, FUNC, given),
        ("dos, middle", enter_dos, MIDDLE, given),
    ];
    for (name, by, entry, want) in cases {
        let mut ctx = crate::test_context();
        ctx.cpu.flags = given;
        assert_eq!(by(&mut ctx, entry, FUNC, body), PC, "{name}");
        assert_eq!(ctx.cpu.flags, want, "{name}");
    }
}
