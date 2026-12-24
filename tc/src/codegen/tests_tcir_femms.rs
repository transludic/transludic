//! tc's two translations of femms (0f 0e, AMD 3DNow!; deusex-web issue 2968). AMD's 3DNow!
//! Technology Manual defines it by emms: it empties the x87 tag word as emms does, and differs
//! only in leaving the contents of the MMX/x87 registers undefined. So tc translates it as it
//! translates emms (0f 77, two bytes as well), in Rust mode and in the IR; it used to be a
//! translation gap in Rust mode, and a function with one was refused by the IR.

use super::CodeGen;
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule};
use std::collections::HashMap;

/// `<op>; inc eax; ret` at 0x1000 (the two bytes of `op`, 40, c3), discovered as tc does: the
/// function's Rust text and its IR as text.
fn translated(op: [u8; 2]) -> (String, String) {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    state.mem.write_bytes(0x1000, &[op[0], op[1], 0x40, 0xc3]);
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(0x1000))],
        ..Default::default()
    });
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f = part
        .funcs
        .iter()
        .find(|f| f.entry == 0x1000)
        .expect("the function at 0x1000");
    let cg = CodeGen::new(&state, false, false, false);
    let region = match cg.try_ir(f, &part, &state.blocks) {
        Ok(region) => region,
        Err(e) => panic!("{op:x?}: the function stays Rust: {e:?}"),
    };
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    (cg.buf, format!("{region:?}"))
}

/// The function with femms is taken by the IR, has no translation gap in Rust mode, and both
/// translations are those of the same function with emms (but for the instruction's name,
/// where the Rust text quotes it).
#[test]
fn femms_is_translated_as_emms() {
    let (rust, ir) = translated([0x0f, 0x0e]);
    let (rust_emms, ir_emms) = translated([0x0f, 0x77]);
    assert!(!rust.contains("translation_gap"), "{rust}");
    assert_eq!(rust.replace("femms", "emms"), rust_emms);
    assert_eq!(ir, ir_emms);
}
