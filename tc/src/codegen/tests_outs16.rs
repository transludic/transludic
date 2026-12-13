//! Port string I/O in real-mode code calls the dos crate by its absolute path (`::dos::`):
//! generated modules glob-import `runtime::*`, whose `dos` module shadows the dos crate, so a
//! bare `dos::out` does not compile there (issue 1520).

use super::CodeGen;
use crate::{Instr, Module, State};

/// The text for one 16-bit instruction in a real-mode (DOS) module.
fn gen_real(bytes: &[u8]) -> String {
    let state = State {
        module: Module::DOS(crate::DOSModule::default()),
        ..Default::default()
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    let iced =
        iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(iced.len(), bytes.len(), "{bytes:02x?} decodes as {iced}");
    let instr = Instr {
        ip: state.module.local_addr(0x100),
        iced,
        hint: None,
    };
    cg.gen_instr(&instr).unwrap();
    cg.buf
}

/// The four calls with the absolute path, and no bare `dos::` call left.
fn assert_absolute(s: &str, call: &str) {
    assert!(s.contains(&format!("::dos::{call}(ctx, port")), "{s}");
    let bare = s.replace("::dos::", "").replace("runtime::dos::", "");
    assert!(!bare.contains("dos::"), "a bare dos:: call: {s}");
}

#[test]
fn real_mode_rep_outs_ins_name_the_dos_crate() {
    // rep outsb (the Fate of Atlantis demo's 0823:F402h is repne outsb)
    assert_absolute(&gen_real(&[0xf3, 0x6e]), "out");
    assert_absolute(&gen_real(&[0xf2, 0x6e]), "out");
    // rep outsw
    assert_absolute(&gen_real(&[0xf3, 0x6f]), "out16");
    // rep insb, rep insw
    assert_absolute(&gen_real(&[0xf3, 0x6c]), "in_");
    assert_absolute(&gen_real(&[0xf3, 0x6d]), "in16");
}
