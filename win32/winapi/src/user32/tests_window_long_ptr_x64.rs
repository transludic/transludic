//! Get/SetWindowLongPtrA/W and Get/SetClassLongPtrA/W as a 64-bit program calls them, through
//! the Win64 wrappers. Indices, the old value and 0 with a last error on failure: Microsoft's
//! pages "SetWindowLongPtrA function" and "SetClassLongPtrA function". That the extra bytes are
//! one array of bytes, read 4 at a time by GetWindowLong: the same pages' offsets are byte
//! offsets. Offsets that don't leave 8 bytes, GetWindowLong's view of userdata, the upper half
//! of a style: probe/longptr_x64.c.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_1, CALLBACK_4, ON_CALLBACK, call_win64, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const HINSTANCE: u64 = 0x40_0000;

const GWLP_WNDPROC: i32 = -4;
const GWLP_HINSTANCE: i32 = -6;
const GWLP_HWNDPARENT: i32 = -8;
const GWLP_ID: i32 = -12;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GWLP_USERDATA: i32 = -21;
const GCLP_MENUNAME: i32 = -8;
const GCLP_HBRBACKGROUND: i32 = -10;
const GCLP_HCURSOR: i32 = -12;
const GCLP_HMODULE: i32 = -16;
const GCL_CBWNDEXTRA: i32 = -18;
const GCL_CBCLSEXTRA: i32 = -20;
const GCLP_WNDPROC: i32 = -24;
const GCW_ATOM: i32 = -32;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_INVALID_INDEX: u32 = 1413;

/// Two values a 32-bit store would spoil: a full 8-byte one, and one whose low half alone would
/// be sign-extended on its way back.
const BIG: u64 = 0x1122_3344_5566_7788;
const HIGH: u64 = 0x0000_0000_ffff_f123;

type Win64 = fn(&mut Context) -> runtime::Cont;

/// The A and W entries, each row below being tried with both.
const GET: [Win64; 2] = [GetWindowLongPtrA_win64, GetWindowLongPtrW_win64];
const SET: [Win64; 2] = [SetWindowLongPtrA_win64, SetWindowLongPtrW_win64];
const CLASS_GET: [Win64; 2] = [GetClassLongPtrA_win64, GetClassLongPtrW_win64];
const CLASS_SET: [Win64; 2] = [SetClassLongPtrA_win64, SetClassLongPtrW_win64];

fn index(i: i32) -> u64 {
    i as i64 as u64
}

fn get(ctx: &mut Context, f: Win64, hwnd: u64, i: i32) -> u64 {
    call_win64(ctx, f, &[hwnd, index(i)])
}

fn set(ctx: &mut Context, f: Win64, hwnd: u64, i: i32, value: u64) -> u64 {
    call_win64(ctx, f, &[hwnd, index(i), value])
}

/// The call's result and last error, the error preset to 0xdeadbeef.
fn with_error(ctx: &mut Context, f: impl FnOnce(&mut Context) -> u64) -> (u64, u32) {
    crate::kernel32::set_last_error(0xdead_beef);
    let r = f(ctx);
    (r, crate::kernel32::last_error())
}

/// A WS_POPUP window of a class with 16 extra class bytes and 16 extra window bytes, and the
/// class's atom.
fn window() -> (Context, u64, u16) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"LongPtrTest\0");
    let wcx: [u32; 12] = [
        48,
        0,
        CALLBACK_4,
        16,
        16,
        HINSTANCE as u32,
        0,
        0,
        0,
        0,
        name,
        0,
    ];
    ctx.memory.write(WCX, wcx);
    let atom = RegisterClassExA(&mut ctx, WCX);
    assert_ne!(atom, 0);
    let hwnd = CreateWindowExA(
        &mut ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        HWND::null(),
        0,
        HINSTANCE as u32,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    (ctx, u64::from(hwnd.to_raw()), atom)
}

#[test]
fn userdata_holds_eight_bytes() {
    in_own_process(
        concat!(module_path!(), "::userdata_holds_eight_bytes"),
        || {
            let (mut ctx, h, _) = window();
            let ctx = &mut ctx;
            for f in 0..2 {
                let (g, s) = (GET[f], SET[f]);
                set(ctx, s, h, GWLP_USERDATA, 0);
                assert_eq!(get(ctx, g, h, GWLP_USERDATA), 0);
                assert_eq!(set(ctx, s, h, GWLP_USERDATA, BIG), 0);
                assert_eq!(get(ctx, g, h, GWLP_USERDATA), BIG);
                assert_eq!(set(ctx, s, h, GWLP_USERDATA, HIGH), BIG);
                assert_eq!(get(ctx, g, h, GWLP_USERDATA), HIGH);
                assert_eq!(set(ctx, s, h, GWLP_USERDATA, u64::MAX), HIGH);
                assert_eq!(get(ctx, g, h, GWLP_USERDATA), u64::MAX);
            }

            // GetWindowLong reads the low half; SetWindowLong sign-extends its LONG into all 8.
            set(ctx, SET[0], h, GWLP_USERDATA, BIG);
            assert_eq!(
                get(ctx, GetWindowLongA_win64, h, GWLP_USERDATA),
                0x5566_7788
            );
            assert_eq!(
                set(ctx, SetWindowLongA_win64, h, GWLP_USERDATA, 0x99aa_bbcc),
                0x5566_7788
            );
            assert_eq!(get(ctx, GET[0], h, GWLP_USERDATA), 0xffff_ffff_99aa_bbcc);
            set(ctx, SetWindowLongW_win64, h, GWLP_USERDATA, 7);
            assert_eq!(get(ctx, GET[0], h, GWLP_USERDATA), 7);
        },
    );
}

#[test]
fn window_extra_bytes_are_one_array() {
    in_own_process(
        concat!(module_path!(), "::window_extra_bytes_are_one_array"),
        || {
            let (mut ctx, h, _) = window();
            let ctx = &mut ctx;
            for f in 0..2 {
                let (g, s) = (GET[f], SET[f]);
                set(ctx, s, h, 0, 0);
                set(ctx, s, h, 8, 0);
                assert_eq!(set(ctx, s, h, 0, BIG), 0);
                assert_eq!(get(ctx, g, h, 0), BIG);
                assert_eq!(set(ctx, s, h, 8, HIGH), 0);
                assert_eq!(get(ctx, g, h, 8), HIGH);
                assert_eq!(set(ctx, s, h, 8, 2), HIGH);
                assert_eq!(get(ctx, g, h, 0), BIG, "8 didn't touch 0");
            }
            assert_eq!(get(ctx, GetWindowLongA_win64, h, 0), 0x5566_7788);
            assert_eq!(get(ctx, GetWindowLongW_win64, h, 4), 0x1122_3344);
            assert_eq!(get(ctx, GetWindowLongA_win64, h, 2), 0x3344_5566);
            assert_eq!(
                set(ctx, SetWindowLongA_win64, h, 4, 0xaabb_ccdd),
                0x1122_3344
            );
            assert_eq!(get(ctx, GET[0], h, 0), 0xaabb_ccdd_5566_7788);
            // An offset needn't be aligned.
            set(ctx, SET[0], h, 3, BIG);
            assert_eq!(get(ctx, GET[0], h, 3), BIG);
            assert_eq!(get(ctx, GET[0], h, 0), 0x4455_6677_8866_7788);
        },
    );
}

#[test]
fn offsets_without_eight_bytes_are_invalid() {
    in_own_process(
        concat!(module_path!(), "::offsets_without_eight_bytes_are_invalid"),
        || {
            let (mut ctx, h, _) = window();
            let ctx = &mut ctx;
            set(ctx, SET[0], h, 8, BIG);
            set(ctx, CLASS_SET[0], h, 8, BIG);
            let invalid = (0, ERROR_INVALID_INDEX);
            for i in [9, 12, 16, i32::MAX, -1, -2] {
                // GetWindowLongPtr of an unknown negative index leaves the last error.
                let window_get = if i < 0 { (0, 0xdead_beef) } else { invalid };
                for f in GET {
                    assert_eq!(with_error(ctx, |c| get(c, f, h, i)), window_get, "get {i}");
                }
                for f in CLASS_GET {
                    assert_eq!(with_error(ctx, |c| get(c, f, h, i)), invalid, "get {i}");
                }
                for f in [SET[0], SET[1], CLASS_SET[0], CLASS_SET[1]] {
                    assert_eq!(with_error(ctx, |c| set(c, f, h, i, 7)), invalid, "set {i}");
                }
            }
            assert_eq!(get(ctx, GET[0], h, 8), BIG, "a refused set writes nothing");
            assert_eq!(get(ctx, CLASS_GET[0], h, 8), BIG);
        },
    );
}

#[test]
fn window_values_below_4gb() {
    in_own_process(concat!(module_path!(), "::window_values_below_4gb"), || {
        let (mut ctx, h, _) = window();
        let ctx = &mut ctx;
        let wndproc = u64::from(CALLBACK_4);
        let other = u64::from(CALLBACK_1);
        let hwnd = HWND::from_raw(h as u32);

        // The procedure; A and W as in SetWindowLong.
        assert_eq!(get(ctx, GET[0], h, GWLP_WNDPROC), wndproc);
        assert_eq!(set(ctx, SET[1], h, GWLP_WNDPROC, other), wndproc);
        assert!(IsWindowUnicode(ctx, hwnd));
        assert_eq!(get(ctx, GET[1], h, GWLP_WNDPROC), other);
        assert_eq!(set(ctx, SET[0], h, GWLP_WNDPROC, wndproc), other);
        assert!(!IsWindowUnicode(ctx, hwnd));

        assert_eq!(get(ctx, GET[0], h, GWLP_HINSTANCE), HINSTANCE);
        assert_eq!(set(ctx, SET[0], h, GWLP_HINSTANCE, 0x50_0000), HINSTANCE);
        assert_eq!(get(ctx, GET[1], h, GWLP_HINSTANCE), 0x50_0000);
        assert_eq!(set(ctx, SET[1], h, GWLP_ID, 7), 0);
        assert_eq!(get(ctx, GET[0], h, GWLP_ID), 7);
        assert_eq!(get(ctx, GET[0], h, GWLP_HWNDPARENT), 0);

        // The ID holds all 8 bytes: -1 (IDC_STATIC) comes back whole.
        assert_eq!(set(ctx, SET[0], h, GWLP_ID, u64::MAX), 7);
        assert_eq!(get(ctx, GET[0], h, GWLP_ID), u64::MAX);
        // (A LONG: the upper half of rax is nobody's.)
        let low = get(ctx, GetWindowLongA_win64, h, GWLP_ID) as u32;
        assert_eq!(low, 0xffff_ffff);
        assert_eq!(set(ctx, SET[1], h, GWLP_ID, BIG), u64::MAX);
        assert_eq!(get(ctx, GET[1], h, GWLP_ID), BIG);
        set(ctx, SetWindowLongA_win64, h, GWLP_ID, 3);
        assert_eq!(get(ctx, GET[0], h, GWLP_ID), 3);

        // A marked difference: what is kept in 32 bits keeps the low half of a larger value.
        set(ctx, SET[0], h, GWLP_HINSTANCE, 0x1_0000_0009);
        assert_eq!(get(ctx, GET[0], h, GWLP_HINSTANCE), 9);
    });
}

#[test]
fn styles_as_in_set_window_long() {
    in_own_process(
        concat!(module_path!(), "::styles_as_in_set_window_long"),
        || {
            let (mut ctx, h, _) = window();
            let ctx = &mut ctx;
            // (WS_CLIPSIBLINGS: a top-level window has it.)
            assert_eq!(get(ctx, GET[0], h, GWL_STYLE), 0x8400_0000);
            // WS_POPUP | WS_DISABLED, sign-extended as from a LONG.
            assert_eq!(
                set(ctx, SET[0], h, GWL_STYLE, 0xffff_ffff_8800_0000),
                0x8400_0000
            );
            assert_eq!(get(ctx, GetWindowLongA_win64, h, GWL_STYLE), 0x8c00_0000);
            assert_eq!(get(ctx, GET[1], h, GWL_STYLE), 0x8c00_0000);
            // WS_EX_TOPMOST only changes through SetWindowPos; WS_EX_TOOLWINDOW is kept.
            set(ctx, SET[1], h, GWL_EXSTYLE, 0x88);
            let ex = get(ctx, GET[0], h, GWL_EXSTYLE);
            assert_eq!(ex, get(ctx, GetWindowLongW_win64, h, GWL_EXSTYLE));
            assert_eq!(ex & 0x88, 0x80);
        },
    );
}

#[test]
fn class_longs() {
    in_own_process(concat!(module_path!(), "::class_longs"), || {
        let (mut ctx, h, atom) = window();
        let ctx = &mut ctx;
        for f in 0..2 {
            let (g, s) = (CLASS_GET[f], CLASS_SET[f]);
            set(ctx, s, h, 0, 0);
            set(ctx, s, h, 8, 0);
            assert_eq!(set(ctx, s, h, 0, BIG), 0);
            assert_eq!(get(ctx, g, h, 0), BIG);
            assert_eq!(set(ctx, s, h, 8, HIGH), 0);
            assert_eq!(get(ctx, g, h, 8), HIGH);
            assert_eq!(set(ctx, s, h, 8, 2), HIGH);

            assert_eq!(get(ctx, g, h, GCW_ATOM), u64::from(atom));
            assert_eq!(get(ctx, g, h, GCLP_HMODULE), HINSTANCE);
            assert_eq!(get(ctx, g, h, GCLP_WNDPROC), u64::from(CALLBACK_4));
            assert_eq!(get(ctx, g, h, GCL_CBWNDEXTRA), 16);
            assert_eq!(get(ctx, g, h, GCL_CBCLSEXTRA), 16);
            assert_eq!(get(ctx, g, h, GCLP_MENUNAME), 0);
            assert_eq!(
                with_error(ctx, |c| set(c, s, h, GCL_CBCLSEXTRA, 1)),
                (0, ERROR_INVALID_PARAMETER)
            );
            set(ctx, s, h, GCLP_HBRBACKGROUND, 0);
            assert_eq!(set(ctx, s, h, GCLP_HBRBACKGROUND, 6), 0);
            assert_eq!(get(ctx, g, h, GCLP_HBRBACKGROUND), 6);
        }
        assert_eq!(get(ctx, GetClassLongA_win64, h, 0), 0x5566_7788);
        assert_eq!(get(ctx, GetClassLongW_win64, h, 4), 0x1122_3344);
        assert_eq!(get(ctx, GetClassLongA_win64, h, GCLP_HBRBACKGROUND), 6);
        // A marked difference, as for the window's.
        set(ctx, CLASS_SET[0], h, GCLP_HCURSOR, 0x1_0000_0005);
        assert_eq!(get(ctx, CLASS_GET[0], h, GCLP_HCURSOR), 5);
    });
}

/// The desktop window: no value of it can be set (ERROR_ACCESS_DENIED), and it has no extra
/// bytes. Wine 12.0-rc1 as a 64-bit program, probe/winlong_review_x64.c, "desktop".
#[test]
fn desktop_window() {
    in_own_process(concat!(module_path!(), "::desktop_window"), || {
        let (mut ctx, _, _) = window();
        let ctx = &mut ctx;
        let desktop = u64::from(GetDesktopWindow(ctx).to_raw());
        for i in [GWLP_USERDATA, GWLP_ID, 0, GWLP_HINSTANCE, GWL_STYLE] {
            let got = with_error(ctx, |c| set(c, SET[0], desktop, i, 1));
            assert_eq!(got, (0, 5), "set {i}");
        }
        let got = with_error(ctx, |c| get(c, GET[0], desktop, 0));
        assert_eq!(got, (0, ERROR_INVALID_INDEX));
        assert_eq!(get(ctx, GET[0], desktop, GWL_STYLE), 0x9600_0000);
        assert_eq!(get(ctx, GET[0], desktop, GWLP_USERDATA), 0);
    });
}

#[test]
fn no_such_window() {
    in_own_process(concat!(module_path!(), "::no_such_window"), || {
        let (mut ctx, _, _) = window();
        let ctx = &mut ctx;
        let invalid = (0, ERROR_INVALID_WINDOW_HANDLE);
        for h in [0, 0x1234_5678] {
            for i in [GWLP_USERDATA, GWLP_ID, 0] {
                assert_eq!(with_error(ctx, |c| get(c, GET[0], h, i)), invalid);
                assert_eq!(with_error(ctx, |c| set(c, SET[0], h, i, 1)), invalid);
            }
            for i in [GCLP_HMODULE, 0] {
                assert_eq!(with_error(ctx, |c| get(c, CLASS_GET[0], h, i)), invalid);
                assert_eq!(with_error(ctx, |c| set(c, CLASS_SET[0], h, i, 1)), invalid);
            }
        }
    });
}
