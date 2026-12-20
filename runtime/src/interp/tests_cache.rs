//! The block cache's byte budget (interp.rs CACHE_BUDGET, deusex-web issue 2134): past it the
//! cache empties and refills, and code still runs as before.

use super::tests::{context, run_code, serial};
use super::{CACHE_BUDGET, cache_budget_stats};

/// 100 blocks in a chain, `add ebx, 1; jmp $+2` each, then ret.
fn chain() -> Vec<u8> {
    let mut code = vec![0x31, 0xdb]; // xor ebx, ebx
    for _ in 0..100 {
        code.extend_from_slice(&[0x83, 0xc3, 0x01, 0xeb, 0x00]);
    }
    code.push(0xc3);
    code
}

#[test]
fn budget_bounds_the_cache() {
    let _serial = serial();
    let (_, before) = cache_budget_stats(2000);
    let mut ctx = context(&chain());
    run_code(&mut ctx);
    let (bytes, flushes) = cache_budget_stats(CACHE_BUDGET);
    assert_eq!(ctx.cpu.regs.ebx, 100);
    assert!(bytes <= 2000, "{bytes} bytes cached");
    assert!(flushes > before, "the budget never emptied the cache");
    // Within the budget, the same run empties nothing.
    let mut ctx = context(&chain());
    run_code(&mut ctx);
    let (_, after) = cache_budget_stats(CACHE_BUDGET);
    assert_eq!(ctx.cpu.regs.ebx, 100);
    assert_eq!(after, flushes);
}
