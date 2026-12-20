//! cmpxchg8b (parallel2-fixes review): with TC_ATOMICS=0 tc leaves it to the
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

/// Issue 2309: a DOS module keeps plain read-modify-writes under TC_ATOMICS. Memory::atomic_*
/// work on the flat bytes and skip the VGA window, so a Mode X game's xchg (or lock op) on
/// A000 would miss the planes; the plain read and write go through vga_planar. A Windows
/// module's xchg with memory is still atomic.
#[test]
fn dos_xchg_on_the_vga_window_stays_plain() {
    super::ATOMICS_TEST.set(Some(true));
    // Real mode, es = A000h: xchg es:[di], al and lock add es:[di], al.
    let real_xchg = super::tests::gen16(&[0x26, 0x86, 0x05]);
    let real_lock = super::tests::gen16(&[0xf0, 0x26, 0x00, 0x05]);
    // Flat DOS: xchg [0A0000h], al and lock add [0A0000h], al.
    let xchg = [0x86, 0x05, 0x00, 0x00, 0x0a, 0x00];
    let flat_xchg = super::tests_tcdos::gen32_in(&xchg, true);
    let flat_lock = super::tests_tcdos::gen32_in(&[0xf0, 0x00, 0x05, 0x00, 0x00, 0x0a, 0x00], true);
    let win_xchg = super::tests_tcdos::gen32_in(&xchg, false);
    super::ATOMICS_TEST.set(None);
    for (what, text) in [
        ("real xchg", &real_xchg),
        ("real lock add", &real_lock),
        ("flat xchg", &flat_xchg),
        ("flat lock add", &flat_lock),
    ] {
        assert!(!text.contains("atomic_"), "{what}: {text}");
    }
    assert!(win_xchg.contains("atomic_"), "{win_xchg}");
}
