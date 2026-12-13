//! ds with a non-zero base in a flat DOS function that loads it (samdemo: Watcom's startup
//! scans the environment with `mov ds,es:[envsel]` ... `cmp byte ptr [esi],0`, so argv[0]
//! read as empty and the game looked for ".000"; issue 1504).

use super::func::{Func, loads_ds};
use super::tests::blocks32;
use super::tests_tcdos::instrs32;

fn gen_ds(bytes: &[u8], ds_moves: bool) -> String {
    let (mut state, i) = instrs32(bytes);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.ds_moves.set(ds_moves);
    cg.gen_instr(&i[0]).unwrap();
    cg.buf
}

#[test]
fn ds_access_adds_the_base_only_where_ds_moves() {
    // 80 3E 00: cmp byte ptr [esi],0.
    assert!(gen_ds(&[0x80, 0x3e, 0x00], true).contains("ctx.seg_base(3)"));
    assert!(!gen_ds(&[0x80, 0x3e, 0x00], false).contains("seg_base"));
    // [ebp] defaults to ss: no ds base even where ds moves.
    assert!(!gen_ds(&[0x80, 0x7d, 0x00, 0x00], true).contains("seg_base(3)"));
}

#[test]
fn loads_ds_finds_mov_pop_lds() {
    let f = |bytes: &'static [u8]| {
        let blocks = blocks32(&[(0x1000, bytes)]);
        loads_ds(
            &Func {
                entry: 0x1000,
                blocks: [0x1000].into_iter().collect(),
            },
            &blocks,
        )
    };
    // 26 8E 1D 00 10 00 00: mov ds,es:[1000h]; C3: ret.
    assert!(f(&[0x26, 0x8e, 0x1d, 0x00, 0x10, 0x00, 0x00, 0xc3]));
    assert!(f(&[0x1f, 0xc3])); // pop ds
    assert!(f(&[0xc5, 0x06, 0xc3])); // lds eax,[esi]
    assert!(!f(&[0x8e, 0xc0, 0xc3])); // mov es,eax
    assert!(!f(&[0x8c, 0xd8, 0xc3])); // mov eax,ds (a read)
}
