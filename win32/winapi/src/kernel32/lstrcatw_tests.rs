//! lstrcatW. The expected values come from Microsoft's lstrcat docs (the source appended, the
//! destination returned) and Wine's dlls/kernel32/virtual.c lstrcatW (a fault is NULL with
//! ERROR_INVALID_PARAMETER).

use crate::{
    Ptr,
    kernel32::{last_error, lstrcatW, set_last_error},
    test_util::context_of,
};

fn put_w(ctx: &mut runtime::Context, at: u32, s: &str) {
    for (i, c) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
}

fn get_w(ctx: &runtime::Context, at: u32) -> String {
    let mut v = Vec::new();
    for i in 0.. {
        let c = ctx.memory.read::<u16>(at + 2 * i);
        if c == 0 {
            break;
        }
        v.push(c);
    }
    String::from_utf16_lossy(&v)
}

#[test]
fn lstrcatw() {
    let mut ctx = context_of(0x10000);
    let ctx = &mut ctx;
    put_w(ctx, 0x1000, "Halo ");
    put_w(ctx, 0x2000, "Trial");
    assert_eq!(lstrcatW(ctx, Ptr::new(0x1000), Ptr::new(0x2000)), 0x1000);
    assert_eq!(get_w(ctx, 0x1000), "Halo Trial");
    put_w(ctx, 0x2000, "");
    assert_eq!(lstrcatW(ctx, Ptr::new(0x1000), Ptr::new(0x2000)), 0x1000);
    assert_eq!(get_w(ctx, 0x1000), "Halo Trial");
    for (d, s) in [(0, 0x2000), (0x1000, 0)] {
        set_last_error(0);
        assert_eq!(lstrcatW(ctx, Ptr::new(d), Ptr::new(s)), 0);
        assert_eq!(last_error(), 87);
    }
}
