//! tc IR mode's x87 helper (tcir.rs `tcir_x87`) reads PC with the runtime's force ORed in
//! (fpu_pc.rs `x87_pc_force`, as round_cw does): its PC = 24 short cut for directed rounding
//! (codex/tcir-native 426092654) is taken only once PC = 24 is on (THESEUS_X87_PC=1,
//! `set_x87_pc(true)`); by default a PC = 24 control word gets 53-bit results.
//!
//! Expected values: 1/3 under IEEE 754 directed rounding at the precision PC selects (Intel SDM
//! vol. 1 8.1.5.2, 4.8.4). 1/3 = 0x1.5555...p-2, its bits past any precision 0101...: chopped,
//! 0x3fd5555555555555 at 53 bits and 0x3fd5555540000000 at 24; rounded up, one unit more,
//! 0x3fd5555555555556 and 0x3fd5555560000000.
//!
//! An integration test, so its own process: the setting is global. tcir exists only where tc IR
//! runs (lib.rs: not with guest-fold or null_page_check).
#![cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]

use runtime::tcir::tcir_x87;

/// fdiv's helper op (tcir.rs `tcir_x87`: 0 add, 1 sub, 2 mul, 3 div).
const DIV: u32 = 3;

#[test]
fn helper_pc24_short_cut_only_when_pc_on() {
    let third = |cw: u32| tcir_x87(DIV, cw, 1.0, 3.0).to_bits();
    assert_eq!(
        third(0x0c7f),
        0x3fd5_5555_5555_5555,
        "default, PC = 24, chop"
    );
    assert_eq!(third(0x087f), 0x3fd5_5555_5555_5556, "default, PC = 24, up");
    let _pc = runtime::x87_pc_scope(true);
    assert_eq!(third(0x0c7f), 0x3fd5_5555_4000_0000, "PC = 24 on, chop");
    assert_eq!(third(0x087f), 0x3fd5_5555_6000_0000, "PC = 24 on, up");
}
