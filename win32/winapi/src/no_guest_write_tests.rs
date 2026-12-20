//! winapi::NO_GUEST_WRITE: each listed builtin writes no guest memory (theseus_jit skips its
//! region code check after one).

use crate::test_util::{STACK, context};

/// Each `NO_GUEST_WRITE` builtin is in BUILTIN_TABLE, and a call leaves guest memory as it
/// was, byte for byte (the return slot already holds the marker the call pushes), and esp too.
#[test]
fn no_guest_write_builtins() {
    for name in super::NO_GUEST_WRITE {
        let Some(&(_, f)) = crate::BUILTIN_TABLE.iter().find(|(n, _)| n == name) else {
            panic!("{name}: not a builtin");
        };
        let mut ctx = context();
        let len = ctx.memory.bytes.len() & !3;
        for a in (0..len).step_by(4) {
            ctx.memory.write::<u32>(a as u32, 0x5a5a_0000 ^ a as u32);
        }
        ctx.memory
            .write::<u32>(STACK - 4, runtime::RETURN_FROM_X86_ADDR32);
        let before = ctx.memory.bytes.to_vec();
        let yields = runtime::yields();
        ctx.call_builtin(0x1234, f);
        assert_eq!(ctx.cpu.regs.esp, STACK, "{name}: esp");
        assert_eq!(runtime::yields(), yields, "{name}: let other threads run");
        let after = &ctx.memory.bytes;
        let diff = (0..before.len()).find(|&i| before[i] != after[i]);
        assert_eq!(diff, None, "{name}: wrote guest memory");
    }
}
