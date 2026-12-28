// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! UpdateLayeredWindow against doom30.wine.txt's rows "UpdateLayeredWindow ...".

use runtime::Context;

use crate::gdi32::tests_canvas3625::{Canvas, process};
use crate::gdi32::{self, HDC};
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{DOOM, row};
use crate::test_util::{CALLBACK_4, ON_CALLBACK, in_own_process};
use crate::user32::*;
use crate::{FromABIParam, Ptr, RECT};

const NAME: u32 = 0x3f_0400;
const WCX: u32 = 0x3f_0500;
const PT: u32 = 0x3f_0600;
const SZ: u32 = 0x3f_0610;
const P0: u32 = 0x3f_0620;
const BF: u32 = 0x3f_0630;
const Z: u32 = 0x3f_0640;
const RC: u32 = 0x3f_0650;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP_VISIBLE: u32 = 0x9000_0000;

fn window(ctx: &mut Context) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"ulw\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        WS_POPUP_VISIBLE,
        10,
        10,
        CW::from_abi(50),
        CW::from_abi(40),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// One call of the probe's ULW: (hwnd, screen DC or not, size, source DC, source point, blend,
/// flags) and the recorded row.
fn check(ctx: &mut Context, label: &str, args: (HWND, HDC, u32, HDC, u32, u32, u32)) {
    let (w, screen, size, dc, src, blend, flags) = args;
    let label = format!("UpdateLayeredWindow {label}");
    let recorded = row(DOOM, &label);
    SetLastError(ctx, 0xdead_beef);
    let got = UpdateLayeredWindow(ctx, w, screen, PT, size, dc, src, 0x00ff_ffff, blend, flags);
    let error = GetLastError(ctx);
    let Some((result, their_error)) = recorded.split_once(", error ") else {
        panic!("not a row: {recorded}");
    };
    assert_eq!(u32::from(got).to_string(), result, "{label}");
    // A successful call's error is a leftover of the host's window driver.
    if !got {
        let Ok(their_error) = u32::from_str_radix(their_error, 16) else {
            panic!("not hex: {their_error}");
        };
        assert_eq!(error, their_error, "{label}");
    }
}

#[test]
fn update_layered_window_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::update_layered_window_as_recorded"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            ctx.memory.write::<u32>(c.bits, 0x00ff_0000);
            let w = window(ctx);
            assert!(!w.is_null());
            let screen = GetDC(ctx, HWND::null());
            ctx.memory.write(PT, [5i32, 6]);
            ctx.memory.write(SZ, [24i32, 14]);
            ctx.memory.write(P0, [0i32, 0]);
            ctx.memory.write::<u32>(BF, 0x0080_0000);
            let (dc, no) = (c.dc, HDC::null());

            check(ctx, "not layered", (w, screen, SZ, dc, P0, BF, 2));
            SetWindowLongA(ctx, w, -20, 0x0008_0000);
            check(ctx, "alpha", (w, screen, SZ, dc, P0, BF, 2));
            GetWindowRect(ctx, w, Ptr::<RECT>::new(RC));
            let r: [i32; 4] = ctx.memory.read(RC);
            let rect = format!("  window {},{},{},{}", r[0], r[1], r[2], r[3]);
            assert!(DOOM.lines().any(|l| l == rect), "{rect}");
            let shown = GetDC(ctx, w);
            assert_eq!(gdi32::GetPixel(ctx, shown, 0, 0), 0x0000_00ff);
            assert_eq!(gdi32::GetPixel(ctx, shown, 1, 0), 0x00ff_ffff);
            ReleaseDC(ctx, w, shown);

            check(ctx, "NULL screen dc", (w, no, SZ, dc, P0, BF, 2));
            check(ctx, "opaque", (w, screen, SZ, dc, P0, BF, 4));
            check(ctx, "colorkey", (w, screen, SZ, dc, P0, BF, 1));
            check(ctx, "flags 0", (w, screen, SZ, dc, P0, BF, 0));
            check(ctx, "flags 8", (w, screen, SZ, dc, P0, BF, 8));
            check(ctx, "flags 0x10", (w, screen, SZ, dc, P0, BF, 0x10));
            check(ctx, "no source dc", (w, screen, 0, no, 0, BF, 2));
            // The documentation: "If hdcSrc is NULL, psize must be NULL" (the recording succeeds).
            SetLastError(ctx, 0xdead_beef);
            let got = UpdateLayeredWindow(ctx, w, screen, PT, SZ, no, 0, 0, BF, 2);
            assert_eq!((got, GetLastError(ctx)), (false, 87));
            check(ctx, "source without size", (w, screen, 0, dc, P0, BF, 2));
            check(ctx, "no source point", (w, screen, SZ, dc, 0, BF, 2));
            check(ctx, "no blend", (w, screen, SZ, dc, P0, 0, 2));
            ctx.memory.write(Z, [0i32, 5]);
            check(ctx, "size 0,5", (w, screen, Z, dc, P0, BF, 2));
            ctx.memory.write(Z, [-1i32, 5]);
            check(ctx, "size -1,5", (w, screen, Z, dc, P0, BF, 2));
            SetLayeredWindowAttributes(ctx, w.to_raw(), 0, 100, 2);
            check(
                ctx,
                "after SetLayeredWindowAttributes",
                (w, screen, SZ, dc, P0, BF, 2),
            );
            let bad = HWND::from_raw(0x1234);
            check(ctx, "bad window", (bad, screen, SZ, dc, P0, BF, 2));
        },
    );
}
