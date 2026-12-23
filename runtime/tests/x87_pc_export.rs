//! The x87 precision control force (fpu_pc.rs PC_FORCE) is exported as `tcir_x87_pc_force`,
//! which tc IR mode's compiled functions read before their inline test of the control word
//! (theseus-jit llvm.rs x87_pc): 0x200 by default (PC = 24 ignored), 0 once PC = 24 is on
//! (THESEUS_X87_PC=1, `set_x87_pc(true)`), as `x87_pc_force` reads it.
//!
//! An integration test, so its own process: the setting is global.

use std::sync::atomic::{AtomicU16, Ordering};

unsafe extern "C" {
    static tcir_x87_pc_force: AtomicU16;
    #[cfg(target_arch = "x86_64")]
    static tcir_has_fma: std::sync::atomic::AtomicU8;
}

fn exported() -> u16 {
    unsafe { tcir_x87_pc_force.load(Ordering::Relaxed) }
}

#[test]
fn pc_force_is_exported_for_compiled_code() {
    assert_eq!(exported(), 0x200, "PC = 24 ignored by default");
    assert_eq!(exported(), runtime::x87_pc_force());
    #[cfg(target_arch = "x86_64")]
    assert_eq!(unsafe { tcir_has_fma.load(Ordering::Relaxed) }, 0);
    let _pc = runtime::x87_pc_scope(true);
    #[cfg(target_arch = "x86_64")]
    assert_eq!(
        unsafe { tcir_has_fma.load(Ordering::Relaxed) },
        u8::from(std::is_x86_feature_detected!("avx") && std::is_x86_feature_detected!("fma"))
    );
    assert_eq!(exported(), 0, "THESEUS_X87_PC=1");
    assert_eq!(exported(), runtime::x87_pc_force());
}
