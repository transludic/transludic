//! tcir_trap at a trap (int3, int1, ud2, int n outside a DOS program): the interpreter's report
//! and panic (interp_isa.rs `unimplemented`, THESEUS_FAIL kind `interp-unimplemented`), not a
//! step: the trap isn't run, so TC_IR_COUNT's helper column (runtime ircount, which tcir_trap
//! adds an instruction it does run to) stays as it was (deusex-web issue 2778, mutant "runtime:
//! traps stepped, not reported").

use std::sync::atomic::Ordering;

use runtime::ircount::{HELPER, tcir_count};
use runtime::{CPU, Context, Memory};

use crate::tests_tcexec_fns::CODE;

#[test]
fn tc_trap_not_counted() {
    // tcir_trap's other callers (the compiled tc_trap cases) run under the same lock.
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let traps: [(&str, &[u8]); 4] = [
        ("ud2", &[0x0f, 0x0b]),
        ("int3", &[0xcc]),
        ("int1", &[0xf1]),
        ("int 0x2e", &[0xcd, 0x2e]),
    ];
    for (name, bytes) in traps {
        for (k, b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(CODE + k as u32, *b);
        }
        runtime::take_failure();
        let before = tcir_count[HELPER].load(Ordering::Relaxed);
        // SAFETY: `st` is the context's CPU, as compiled code is entered with.
        let st = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            runtime::tcir::tcir_trap(st, CODE)
        }));
        let p = r.expect_err(name);
        let msg = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        assert!(
            msg.contains(&format!("at {CODE:#x}")) && msg.contains("not implemented"),
            "{name}: {msg}"
        );
        assert_eq!(
            runtime::take_failure(),
            Some(("interp-unimplemented", CODE)),
            "{name}: the report"
        );
        assert_eq!(
            tcir_count[HELPER].load(Ordering::Relaxed),
            before,
            "{name}: counted as a helper's instruction"
        );
    }
}
