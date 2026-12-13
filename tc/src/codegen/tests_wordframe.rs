//! ENTER and LEAVE in real-mode code (issue 1527): operand size 16, so BP moves as a word on
//! SS:SP (Intel SDM ENTER, LEAVE). Microsoft C's real-mode functions open with `enter n,0`
//! and read their arguments at [bp+6]...; a 32-bit push of EBP put them 2 bytes off.

use super::CodeGen;
use super::tests::{gen16, gen32};
use crate::{Instr, Module, State};

#[test]
fn real_mode_enter_leave_are_word_sized() {
    // enter 6,0
    let e = gen16(&[0xc8, 0x06, 0x00, 0x00]);
    assert!(e.contains("ctx.enter16(0x6u16, 0x0);"), "{e}");
    // enter 4,1: the nesting level is kept (the runtime copies the frame pointers)
    let e = gen16(&[0xc8, 0x04, 0x00, 0x01]);
    assert!(e.contains("ctx.enter16(0x4u16, 0x1);"), "{e}");
    // leave
    let l = gen16(&[0xc9]);
    assert!(l.contains("ctx.leave16();"), "{l}");
    // 32-bit code keeps the dword forms.
    let e = gen32(&[0xc8, 0x06, 0x00, 0x00]);
    assert!(e.contains("ctx.enter(0x6u16, 0x0);"), "{e}");
    let l = gen32(&[0xc9]);
    assert!(l.contains("ctx.leave();") && !l.contains("leave16"), "{l}");
}

/// A 66h-prefixed (dword) ENTER or LEAVE in real-mode code has no runtime op: tc refuses it
/// as not implemented rather than emitting the word or the flat form.
#[test]
fn real_mode_dword_enter_leave_refused() {
    for bytes in [&[0x66, 0xc9][..], &[0x66, 0xc8, 0x06, 0x00, 0x00][..]] {
        let state = State {
            module: Module::DOS(crate::DOSModule::default()),
            ..Default::default()
        };
        let mut cg = CodeGen::new(&state, false, false, false);
        let iced =
            iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE).decode();
        let instr = Instr {
            ip: state.module.local_addr(0x100),
            iced,
            hint: None,
        };
        let r = cg.gen_instr(&instr);
        assert!(r.is_err(), "{bytes:02x?}: {}", cg.buf);
    }
}
