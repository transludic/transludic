//! Tests for BuildCommDCBA/W, BuildCommDCBAndTimeoutsA/W, and GetDefaultCommConfigA (A1-35).

use super::*;
use crate::test_util::context;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + (i as u32) * 2, u);
    }
}

#[test]
fn build_comm_dcb_new_and_old_style_and_errors() {
    let mut ctx = context();
    let def = 0x2000;
    let dcb = 0x2200;
    let to = 0x2300;

    // New style with all parameters and timeouts.
    for i in 0..28u32 {
        ctx.memory.write::<u8>(dcb + i, 0);
    }
    for i in 0..20u32 {
        ctx.memory.write::<u8>(to + i, 0xff);
    }
    put_a(
        &mut ctx,
        def,
        "baud=9600 parity=e data=5 stop=1 xon=on odsr=off octs=off dtr=on rts=on idsr=on to=on",
    );
    assert!(BuildCommDCBAndTimeoutsA(&mut ctx, def, dcb, to));
    assert_eq!(ctx.memory.read::<u32>(dcb), 0); // DCBlength untouched on NT
    assert_eq!(ctx.memory.read::<u32>(dcb + 4), 9600);
    let flags = ctx.memory.read::<u32>(dcb + 8);
    assert_eq!((flags >> 8) & 3, 3); // fOutX | fInX
    assert_eq!((flags >> 4) & 3, 1); // fDtrControl = ENABLE
    assert_eq!((flags >> 12) & 3, 1); // fRtsControl = ENABLE
    assert_eq!((flags >> 6) & 1, 1); // fDsrSensitivity
    assert_eq!(ctx.memory.read::<u8>(dcb + 18), 5); // ByteSize
    assert_eq!(ctx.memory.read::<u8>(dcb + 19), 2); // EVENPARITY
    assert_eq!(ctx.memory.read::<u8>(dcb + 20), 0); // ONESTOPBIT
    assert_eq!(ctx.memory.read::<u32>(to + 16), 60000);

    // Old style: "96,n,8,1,p" (shorthand 96 -> 9600, p -> hardware handshake).
    put_w(&mut ctx, def, "96,n,8,1,p");
    assert!(BuildCommDCBW(&mut ctx, def, dcb));
    assert_eq!(ctx.memory.read::<u32>(dcb + 4), 9600);
    let flags = ctx.memory.read::<u32>(dcb + 8);
    assert_eq!((flags >> 2) & 3, 3); // fOutxCtsFlow | fOutxDsrFlow
    assert_eq!((flags >> 4) & 3, 2); // DTR_CONTROL_HANDSHAKE
    assert_eq!((flags >> 12) & 3, 2); // RTS_CONTROL_HANDSHAKE
    assert_eq!(ctx.memory.read::<u8>(dcb + 18), 8);
    assert_eq!(ctx.memory.read::<u8>(dcb + 19), 0); // NOPARITY
    assert_eq!(ctx.memory.read::<u8>(dcb + 20), 0); // ONESTOPBIT

    // COM port prefix, baud=110 default TWOSTOPBITS, and rts=tg / dtr=hs.
    put_a(&mut ctx, def, "COM1: baud=110 dtr=hs rts=tg");
    assert!(BuildCommDCBA(&mut ctx, def, dcb));
    assert_eq!(ctx.memory.read::<u32>(dcb + 4), 110);
    assert_eq!(ctx.memory.read::<u8>(dcb + 20), 2); // TWOSTOPBITS
    let flags = ctx.memory.read::<u32>(dcb + 8);
    assert_eq!((flags >> 4) & 3, 2); // DTR_CONTROL_HANDSHAKE
    assert_eq!((flags >> 12) & 3, 3); // RTS_CONTROL_TOGGLE

    // Rejects invalid COM0 prefix, leading space, or signed baud.
    for bad in ["COM0:9600,n,8,1", " 9600,n,8,1", "baud=+9600", "dtr=tg"] {
        put_a(&mut ctx, def, bad);
        set_last_error(0);
        assert!(!BuildCommDCBA(&mut ctx, def, dcb), "should reject {bad:?}");
        assert_eq!(last_error(), 87);
    }

    // Invalid string leaves DCB unchanged and returns FALSE with ERROR_INVALID_PARAMETER.
    put_a(&mut ctx, def, "data=4");
    set_last_error(0);
    assert!(!BuildCommDCBA(&mut ctx, def, dcb));
    assert_eq!(last_error(), 87);
    assert_eq!(ctx.memory.read::<u8>(dcb + 18), 8);

    // GetDefaultCommConfigA fails cleanly when no COM ports exist.
    put_a(&mut ctx, def, "COM1");
    set_last_error(0);
    assert!(!GetDefaultCommConfigA(&mut ctx, def, dcb, to));
    assert_eq!(last_error(), 87);
}
