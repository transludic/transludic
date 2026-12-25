//! Bounds safety for msvcrt/string.rs memory and string operations: an oversized length
//! (such as an underflowed size in memcmp/memchr, as in ole32:usrmarshal) or an out-of-bounds
//! pointer must not panic the host.

use super::string::*;
use crate::test_util::context_of;

#[test]
fn memcmp_oversized_length_stops_at_first_difference() {
    let mut ctx = context_of(0x10000);
    let a = 0x2000;
    let b = 0x3000;
    ctx.memory.write::<u8>(a, 1);
    ctx.memory.write::<u8>(a + 1, 2);
    ctx.memory.write::<u8>(b, 1);
    ctx.memory.write::<u8>(b + 1, 5);
    assert_eq!(memcmp(&mut ctx, a, b, 0xff7b_5028), -1);
    assert_eq!(memcmp(&mut ctx, b, a, 0xff7b_5028), 1);
    assert_eq!(memcmp(&mut ctx, a, a, 0xff7b_5028), 0);
    assert_eq!(memcmp(&mut ctx, 0xffff_fffe, 0xffff_fffe, 16), 0);
}

#[test]
fn memchr_and_strnlen_oversized_length_do_not_panic() {
    let mut ctx = context_of(0x10000);
    let s = 0x2000;
    for (i, &b) in b"hello\0".iter().enumerate() {
        ctx.memory.write::<u8>(s + i as u32, b);
    }
    assert_eq!(memchr(&mut ctx, s, b'o' as i32, 0xffff_0000), s + 4);
    assert_eq!(memchr(&mut ctx, s, b'z' as i32, 0xffff_0000), 0);
    assert_eq!(memchr(&mut ctx, 0xffff_ff00, b'a' as i32, 16), 0);
    assert_eq!(strnlen(&mut ctx, s, 0xffff_0000), 5);
    assert_eq!(strnlen(&mut ctx, 0xffff_ff00, 16), 0);
}

#[test]
fn copy_memset_strncpy_and_wcscmp_out_of_bounds_do_not_panic() {
    let mut ctx = context_of(0x10000);
    let dst = 0xfffc;
    assert_eq!(memset(&mut ctx, dst, 0x5a, 0x100), dst);
    assert_eq!(ctx.memory.read::<u8>(0xffff), 0x5a);
    let src = 0x2000;
    for (i, &b) in b"ab\0".iter().enumerate() {
        ctx.memory.write::<u8>(src + i as u32, b);
    }
    assert_eq!(strncpy(&mut ctx, dst, src, 0x100), dst);
    assert_eq!(ctx.memory.read::<u8>(0xfffc), b'a');
    assert_eq!(ctx.memory.read::<u8>(0xfffd), b'b');
    assert_eq!(ctx.memory.read::<u8>(0xfffe), 0);
    assert_eq!(memcpy(&mut ctx, dst, src, 0x100), dst);
    assert_eq!(wcscmp(&mut ctx, 0xffff_fffe, 0xffff_fffe), 0);
    assert_eq!(wcslen(&mut ctx, 0xffff_fffe), 0);
}
