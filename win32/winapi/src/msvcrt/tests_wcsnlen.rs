//! Tests for msvcrt!wcsnlen (A1-30).

use super::wide::wcsnlen;
use crate::test_util::context_of;

#[test]
fn wcsnlen_respects_max_nul_and_bounds() {
    let mut ctx = context_of(0x10000);
    let addr = 0x2000;
    for (i, u) in "hello\0".encode_utf16().enumerate() {
        ctx.memory.write::<u16>(addr + (i as u32) * 2, u);
    }
    assert_eq!(wcsnlen(&mut ctx, addr, 10), 5);
    assert_eq!(wcsnlen(&mut ctx, addr, 5), 5);
    assert_eq!(wcsnlen(&mut ctx, addr, 3), 3);
    assert_eq!(wcsnlen(&mut ctx, addr, 0), 0);
    assert_eq!(wcsnlen(&mut ctx, 0xffff_fffe, 10), 0);
}
