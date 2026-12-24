//! A spin-wait whose condition a called function tests gets a spin check (func.rs calling_spin;
//! deusex-web issue 2820): Hitman: Blood Money's main thread polls `loop { mov eax,[esi+14h];
//! mov ecx,[esi+0Ch]; push eax; call 4679A0h; test al,al; je }`, and under deterministic turns
//! the thread that would end it never ran. Rust mode and IR mode (tcir.rs) both take their
//! checks from spin_heads.

use super::CodeGen;
use super::tests_x87p::state;
use std::collections::HashMap;

/// The polling loop at 0x1000, its callee at 0x1100 (`callee`).
fn poll(callee: &[u8]) -> crate::State {
    let head = [
        &[0x8b, 0x46, 0x14][..],         // mov eax,[esi+14h]
        &[0x8b, 0x4e, 0x0c],             // mov ecx,[esi+0Ch]
        &[0x50],                         // push eax
        &[0xe8, 0xf4, 0x00, 0x00, 0x00], // call 1100h
    ]
    .concat();
    let test = [0x84, 0xc0, 0x74, 0xf0]; // test al,al; je 1000h
    state(
        false,
        &[
            (0x1000, &head),
            (0x100c, &test),
            (0x1010, &[0xc3]),
            (0x1100, callee),
        ],
    )
}

/// spin_heads of the function at 0x1000, and its Rust-mode text.
fn spins_of(state: &crate::State) -> (HashMap<u32, bool>, String) {
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    assert!(
        part.funcs.iter().any(|g| g.entry == 0x1100),
        "the callee isn't a function"
    );
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let heads = super::func::spin_heads(&state.module, f, &part, &state.blocks);
    let mut cg = CodeGen::new(state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    (heads, cg.buf.clone())
}

const COUNT: &str =
    "spins = spins.wrapping_add(1); if spins & 0xfff == 0 { runtime::spin_wait(); }";

#[test]
fn a_loop_polling_a_reading_leaf_gets_a_spin_check() {
    // mov eax,[ecx+18h]; cmp eax,[esp+4]; sete al; ret 4
    let leaf = [
        0x8b, 0x41, 0x18, 0x3b, 0x44, 0x24, 0x04, 0x0f, 0x94, 0xc0, 0xc2, 0x04, 0x00,
    ];
    let (heads, text) = spins_of(&poll(&leaf));
    assert_eq!(heads.get(&0x1000), Some(&false), "{heads:?}");
    assert!(text.contains(COUNT), "no spin check:\n{text}");
}

#[test]
fn a_callee_that_stores_or_calls_isnt_a_spin() {
    // mov [ecx+18h],eax; ret 4 (the loop changes what it waits for)
    let stores = [0x89, 0x41, 0x18, 0xc2, 0x04, 0x00];
    let (heads, text) = spins_of(&poll(&stores));
    assert!(heads.is_empty(), "{heads:?}");
    assert!(!text.contains(COUNT), "{text}");
    // call 1200h; ret 4 (not a leaf)
    let calls = [0xe8, 0xfb, 0x00, 0x00, 0x00, 0xc2, 0x04, 0x00];
    let s = poll(&calls);
    let mut s2 = s;
    s2.blocks.insert(
        0x1200,
        state(false, &[(0x1200, &[0xc3])])
            .blocks
            .remove(&0x1200)
            .unwrap(),
    );
    let (heads, _) = spins_of(&s2);
    assert!(heads.is_empty(), "{heads:?}");
}

/// IR mode (tcir.rs try_ir) gives the polling loop's head the same check: an Op::Spin heading
/// its block at 0x1000, and none for a callee that stores.
#[test]
fn the_ir_of_a_loop_polling_a_reading_leaf_has_a_spin_check() {
    use crate::ir::Op;
    let spin_at_head = |state: &crate::State| {
        let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
        let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
        let r = CodeGen::new(state, false, false, false)
            .try_ir(f, &part, &state.blocks)
            .map_err(|e| e.0)
            .expect("lowered");
        r.blocks
            .iter()
            .any(|b| b.pc == 0x1000 && b.ops.iter().any(|op| matches!(op, Op::Spin(false))))
    };
    let leaf = [
        0x8b, 0x41, 0x18, 0x3b, 0x44, 0x24, 0x04, 0x0f, 0x94, 0xc0, 0xc2, 0x04, 0x00,
    ];
    assert!(spin_at_head(&poll(&leaf)), "no Op::Spin at the loop head");
    let stores = [0x89, 0x41, 0x18, 0xc2, 0x04, 0x00];
    assert!(
        !spin_at_head(&poll(&stores)),
        "a storing callee got Op::Spin"
    );
}
