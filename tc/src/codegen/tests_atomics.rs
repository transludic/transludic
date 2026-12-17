//! cmpxchg8b (parallel2-fixes review): without TC_ATOMICS, the default, tc leaves it to the
//! interpreter as before parallel threads; with it, plain cmpxchg8b translates as a compare and
//! store, and the locked form as a 64-bit CAS (gen_locked).

use super::tests_tcdos::instrs32;

/// The generated code for one instruction, or Err when it's left to the interpreter.
fn translate(bytes: &[u8], atomics: bool) -> Result<String, String> {
    super::ATOMICS_TEST.set(Some(atomics));
    let (mut state, i) = instrs32(bytes);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    let r = cg.gen_instr_caught(&i[0]).map(|_| cg.buf.clone());
    super::ATOMICS_TEST.set(None);
    r
}

/// 0F C7 08: cmpxchg8b [eax]. F0 0F C7 08: lock cmpxchg8b [eax].
const PLAIN: &[u8] = &[0x0f, 0xc7, 0x08];
const LOCKED: &[u8] = &[0xf0, 0x0f, 0xc7, 0x08];

#[test]
fn cmpxchg8b_goes_to_the_interpreter_without_tc_atomics() {
    for bytes in [PLAIN, LOCKED] {
        assert!(translate(bytes, false).is_err(), "{bytes:02x?}");
    }
}

#[test]
fn cmpxchg8b_translates_with_tc_atomics() {
    let plain = translate(PLAIN, true).unwrap();
    assert!(plain.contains("ctx.memory.read::<u64>"), "{plain}");
    assert!(!plain.contains("atomic_"), "{plain}");
    let locked = translate(LOCKED, true).unwrap();
    assert!(locked.contains("atomic_"), "{locked}");
}
