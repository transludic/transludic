//! tc IR translation of femms (0f 0e, AMD 3DNow!; deusex-web issue 2968): translated identically
//! to emms (0f 77).

use super::CodeGen;
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule};

/// `<op>; inc eax; ret` at 0x1000 (the two bytes of `op`, 40, c3), discovered as tc does: its
/// IR as text.
fn translated(op: [u8; 2]) -> String {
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
        Err(e) => panic!("{op:x?}: refused: {e:?}"),
    };
    format!("{region:?}")
}

#[test]
fn femms_is_translated_as_emms() {
    assert_eq!(translated([0x0f, 0x0e]), translated([0x0f, 0x77]));
}
