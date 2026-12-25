//! The direction flag a compiled function is entered with (tcir.rs `enter`,
//! `enter_with_flags`): clear at its own entry, as Windows' calling convention has it at every
//! call, and the program's where the function goes on in its middle, after a jump between parts
//! of a split function or an interpreter step. The arithmetic flags go in there too, and at the
//! own entry only by `enter_with_flags`.

use crate::tcir::{TFn, enter, enter_with_flags};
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
    let cleared = Flags::from_bits_retain(Flags::FIXED_1);
    let cases: [(&str, Enter, u32, Flags); 4] = [
        ("enter, own entry", enter, FUNC, cleared),
        ("enter, middle", enter, MIDDLE, given),
        ("with flags, own entry", enter_with_flags, FUNC, arith),
        ("with flags, middle", enter_with_flags, MIDDLE, given),
    ];
    for (name, by, entry, want) in cases {
        let mut ctx = crate::test_context();
        ctx.cpu.flags = given;
        assert_eq!(by(&mut ctx, entry, FUNC, body), PC, "{name}");
        assert_eq!(ctx.cpu.flags, want, "{name}");
    }
}
