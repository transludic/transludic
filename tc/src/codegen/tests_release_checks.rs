//! What stops tc in a release build, the one that translates games. `cargo test --release -p tc`
//! runs these with the profile tc is built with; the check of a written module has its own tests
//! (llvm_check.rs), which run in a release build too.

use crate::ir;
use std::hint::black_box;

/// Cargo.toml's `[profile.release.package.*]` turns overflow checks on for the crate that holds
/// the code generator. `param_off` is one of its functions: a crate that takes these files needs
/// the profile line as well.
#[test]
#[should_panic(expected = "attempt to multiply with overflow")]
fn an_overflow_in_the_code_generator_stops_tc() {
    black_box(ir::param_off(black_box(u32::MAX)));
}

/// The error names the function and what is wrong with it.
#[test]
#[should_panic(
    expected = "tc IR: a copy of the function at 0x401000 is wrong: block 0 doesn't end in a terminator"
)]
fn a_copy_that_breaks_an_invariant_stops_tc() {
    ir::verified(ir::Region {
        pc: 0x40_1000,
        blocks: vec![ir::Block {
            pc: 0x40_1000,
            ops: vec![ir::Op::Const(1)],
        }],
        ..Default::default()
    });
}
