//! Where `body` asks the block hook (the JIT's entry point, deusex-web issue 2139): at an entry,
//! a jump target and a call's return address, never at a block reached by falling through (a
//! jcc not taken, a block cut at MAX_BLOCK). Each ask is a region lookup and an entry the JIT
//! counts towards its HOT threshold, so asking at fall-throughs (as the first merge of
//! interpblk did) made it compile 23% more regions. The programs are hand-assembled at CODE.

use super::tests::{context, run_code, serial};
use super::{BLOCK_HOOK, BlockExit, Context, MAX_BLOCK, set_block_hook};
use std::cell::RefCell;
use std::sync::atomic::Ordering;

const CODE: u32 = 0x10000;

thread_local! {
    static ASKED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// Records where it was asked and runs nothing.
fn record(_: &mut Context, pc: u32) -> Option<BlockExit> {
    ASKED.with(|a| a.borrow_mut().push(pc));
    None
}

/// Runs `code` with `record` as the hook: the addresses asked, in order, and ebx.
fn asked(code: &[u8]) -> (Vec<u32>, u32) {
    let _serial = serial();
    let mut ctx = context(code);
    ASKED.with(|a| a.borrow_mut().clear());
    set_block_hook(record);
    run_code(&mut ctx);
    BLOCK_HOOK.store(std::ptr::null_mut(), Ordering::Relaxed);
    (ASKED.with(|a| a.take()), ctx.cpu.regs.ebx)
}

#[test]
fn hook_asked_at_heads_only() {
    let code = [
        0x31, 0xc0, // 0x00 xor eax, eax
        0x85, 0xc0, // 0x02 test eax, eax
        0x75, 0x01, // 0x04 jne 0x07 (not taken)
        0x43, // 0x06 inc ebx (fall-through: not a head)
        0xeb, 0x00, // 0x07 jmp 0x09 (taken)
        0xe8, 0x01, 0x00, 0x00, 0x00, // 0x09 call 0x0f
        0xc3, // 0x0e ret
        0x43, // 0x0f inc ebx
        0xc3, // 0x10 ret
    ];
    let (pcs, ebx) = asked(&code);
    assert_eq!(ebx, 2);
    assert_eq!(pcs, [CODE, CODE + 0x09, CODE + 0x0f, CODE + 0x0e]);
}

#[test]
fn hook_not_asked_after_max_block_cut() {
    // 2 * MAX_BLOCK + 1 `inc ebx`, then ret: three blocks, one entry.
    let n = 2 * MAX_BLOCK + 1;
    let mut code = vec![0x43; n];
    code.push(0xc3);
    let (pcs, ebx) = asked(&code);
    assert_eq!(ebx as usize, n);
    assert_eq!(pcs, [CODE]);
}
