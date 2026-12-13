//! The real-mode word stack (push16/pop16): SP wraps within SS, as a 16-bit stack does
//! (Intel SDM PUSH, POP: StackAddrSize 16), so a program whose stack starts at SS:0000 pushes
//! its first word at SS:FFFEh; ESP's high half is untouched (issue 1536).

use crate::test_context as context;

#[test]
fn push16_pop16_wrap_sp_within_ss() {
    let mut ctx = context();
    ctx.cpu.regs.ss = 0;
    ctx.cpu.regs.esp = 0xdead_0000;
    ctx.push16(0xbeef);
    assert_eq!(ctx.cpu.regs.esp, 0xdead_fffe);
    assert_eq!(ctx.memory.read::<u16>(0xfffe), 0xbeef);
    assert_eq!(ctx.pop16(), 0xbeef);
    assert_eq!(ctx.cpu.regs.esp, 0xdead_0000);
}
