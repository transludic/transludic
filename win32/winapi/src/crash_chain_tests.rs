//! The crash report's call chain: the words on the guest stack that are both the start of
//! translated code and the address after a call.

use super::write_chain;
use crate::test_util::context;

#[test]
fn chain_lists_known_return_addresses() {
    fn code(_: &mut runtime::Context, pc: u32) -> u32 {
        pc
    }
    let mut ctx = context();
    ctx.funcs = &[(0x1005, code), (0x1006, code)];
    // `call` (e8 rel32) before 0x1005 and 0x2005; 0x1006 is code, but follows no call.
    for at in [0x1000, 0x2000] {
        ctx.memory.write(at, [0xe8u8, 0, 0, 0, 0]);
    }
    ctx.cpu.regs.esp = 0x8000;
    for (at, v) in (0x8000..).step_by(4).zip([0x2005u32, 0x1005, 0x1006, 4]) {
        ctx.memory.write::<u32>(at, v);
    }
    let mut chain = String::new();
    write_chain(&ctx, &mut chain).unwrap();
    assert_eq!(chain, "[\"0x1005\"]");
}
