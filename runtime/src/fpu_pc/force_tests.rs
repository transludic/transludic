//! The two values of the precision control force. tc IR mode tells LLVM that it has no other
//! (theseus-jit llvm.rs, `!range` on the load of `tcir_x87_pc_force`).

use std::sync::atomic::Ordering;

use super::{PC_FORCE, set_x87_pc, x87_pc_force, x87_pc_on, x87_pc_scope};

#[test]
fn the_force_is_0_or_0x200() {
    // Holds the other tests off the force, and puts it back.
    let _pc = x87_pc_scope(false);
    // PC = 53 in the control word's bits 8-9 (Intel SDM vol. 1, 8.1.5.2), which hides PC = 24.
    for (on, want) in [(true, 0), (false, 0x200), (true, 0), (false, 0x200)] {
        set_x87_pc(on);
        assert_eq!(PC_FORCE.load(Ordering::Relaxed), want, "set_x87_pc({on})");
        assert_eq!((x87_pc_force(), x87_pc_on()), (want, on));
    }
}
