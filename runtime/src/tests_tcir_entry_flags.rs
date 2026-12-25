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

/// A real-mode IR wrapper with the same depth check `tc` emits: if `Context::enter_real` did
/// not serve a pending `interrupt::request()` (`MAX_DEPTH == 0`), this wrapper would return
/// `entry` unchanged and loop forever.
fn real_wrapper(ctx: &mut Context, entry: u32) -> u32 {
    if ctx.depth >= crate::max_depth() {
        return entry;
    }
    ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(1);
    crate::tcir_real::enter(ctx, entry, FUNC, body)
}

#[test]
fn enter_real_serves_pending_interrupt_and_preserves_df() {
    #[cfg(feature = "interp")]
    let _serial = crate::interp::tests::serial();
    let given = Flags::DF | Flags::CF | Flags::ZF;
    let mut ctx = crate::test_context();
    ctx.cpu.flags = given;
    assert_eq!(crate::tcir_real::enter(&mut ctx, FUNC, FUNC, body), PC);
    assert_eq!(ctx.cpu.flags, given, "tcir_real::enter must preserve DF");

    // Register `real_wrapper` in `funcs`, request an interrupt (`MAX_DEPTH = 0`), and verify
    // `Context::enter_real` serves it so `real_wrapper` runs instead of bouncing on `MAX_DEPTH`.
    static FUNCS: [(u32, crate::FuncFn); 2] = [(FUNC, real_wrapper), (PC, real_wrapper)];
    let mut ctx = Context::new(
        crate::CPU::default(),
        0,
        0,
        crate::Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(&FUNCS),
    );
    ctx.cpu.flags = given;
    ctx.cont_pc = FUNC;
    crate::interrupt::request();
    assert_eq!(crate::max_depth(), 0);
    let cont = ctx.enter_real();
    assert_eq!(ctx.cpu.regs.eax, 1, "wrapper ran once MAX_DEPTH was served");
    assert_eq!(cont.1, PC);
    assert_eq!(ctx.cpu.flags, given);
    assert!(crate::max_depth() > 0);
}
