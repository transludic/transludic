//! Unit tests for builtin cbWndExtra sizes and Static / Button control window procedures.

use crate::{
    FromABIParam, Ptr, RECT, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_EX_STATICEDGE: u32 = 0x0002_0000;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

const SS_ICON: u32 = 0x03;
const SS_BITMAP: u32 = 0x0e;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_ETCHEDVERT: u32 = 0x11;
const SS_NOTIFY: u32 = 0x0100;
const SS_SUNKEN: u32 = 0x1000;

const STM_SETICON: u32 = 0x0170;
const STM_GETICON: u32 = 0x0171;
const STM_SETIMAGE: u32 = 0x0172;
const STM_GETIMAGE: u32 = 0x0173;

const BM_GETCHECK: u32 = 0x00f0;
const BM_SETCHECK: u32 = 0x00f1;
const BM_GETSTATE: u32 = 0x00f2;
const BM_SETSTATE: u32 = 0x00f3;
const BM_SETSTYLE: u32 = 0x00f4;
const BM_GETIMAGE: u32 = 0x00f6;
const BM_SETIMAGE: u32 = 0x00f7;

const BS_PUSHBUTTON: u32 = 0x0;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_RADIOBUTTON: u32 = 0x4;
const BS_GROUPBOX: u32 = 0x7;
const BS_ICON: u32 = 0x0040;
const BS_BITMAP: u32 = 0x0080;

const WM_SETFONT: u32 = 0x0030;
const WM_GETFONT: u32 = 0x0031;
const WM_NCHITTEST: u32 = 0x0084;
const WM_GETDLGCODE: u32 = 0x0087;

const IMAGE_BITMAP: u32 = 0;
const IMAGE_ICON: u32 = 1;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn create_win(
    ctx: &mut runtime::Context,
    class: &[u8],
    title: &[u8],
    style: u32,
    parent: HWND,
) -> HWND {
    let cls = 0x1_0000;
    let ttl = 0x1_0100;
    write_cstr(ctx, cls, class);
    write_cstr(ctx, ttl, title);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(cls),
        Ptr::new(ttl),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(40),
        parent,
        if parent.is_null() { 0 } else { 101 },
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn builtin_class_cbwndextra() {
    in_own_process(
        concat!(module_path!(), "::builtin_class_cbwndextra"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let cls = 0x1_0200;
            let wcx = 0x1_0300;
            for (name, expected) in [
                (&b"Edit"[..], 6i32),
                (b"Static", 4),
                (b"Button", 4),
                (b"ScrollBar", 4),
                (b"ListBox", 4),
                (b"ComboBox", 4),
                (b"MDIClient", 8),
                (b"#32770", 30),
            ] {
                write_cstr(ctx, cls, name);
                ctx.memory.write::<u32>(wcx, 48); // cbSize = sizeof(WNDCLASSEXA)
                assert_ne!(
                    GetClassInfoExA(ctx, 0, cls, wcx),
                    0,
                    "GetClassInfoExA failed for {}",
                    String::from_utf8_lossy(name)
                );
                let extra = ctx.memory.read::<i32>(wcx + 16);
                assert_eq!(
                    extra,
                    expected,
                    "cbWndExtra mismatch for {}",
                    String::from_utf8_lossy(name)
                );
            }
        },
    );
}

#[test]
fn static_control_styles_images_and_font() {
    in_own_process(
        concat!(module_path!(), "::static_control_styles_images_and_font"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let parent = create_win(
                ctx,
                b"static",
                b"parent",
                WS_POPUP | WS_VISIBLE,
                HWND::null(),
            );
            assert!(!parent.is_null());

            // SS_SUNKEN / SS_ETCHEDHORZ / SS_ETCHEDVERT set WS_EX_STATICEDGE and zero client edge.
            let sunken = create_win(
                ctx,
                b"static",
                b"s",
                WS_CHILD | WS_VISIBLE | SS_SUNKEN,
                parent,
            );
            assert_eq!(
                GetWindowLongA(ctx, sunken, GWL_EXSTYLE) as u32 & WS_EX_STATICEDGE,
                WS_EX_STATICEDGE
            );

            let horz = create_win(
                ctx,
                b"static",
                b"",
                WS_CHILD | WS_VISIBLE | SS_ETCHEDHORZ,
                parent,
            );
            assert_eq!(
                GetWindowLongA(ctx, horz, GWL_EXSTYLE) as u32 & WS_EX_STATICEDGE,
                WS_EX_STATICEDGE
            );
            let rc_ptr = 0x1_0400;
            assert!(GetClientRect(ctx, horz, Ptr::new(rc_ptr)));
            let rc = ctx.memory.read::<RECT>(rc_ptr);
            assert_eq!(rc.bottom, 0);

            let vert = create_win(
                ctx,
                b"static",
                b"",
                WS_CHILD | WS_VISIBLE | SS_ETCHEDVERT,
                parent,
            );
            assert!(GetClientRect(ctx, vert, Ptr::new(rc_ptr)));
            let rc = ctx.memory.read::<RECT>(rc_ptr);
            assert_eq!(rc.right, 0);

            // Font and WM_GETDLGCODE / WM_NCHITTEST
            SendMessageA(ctx, sunken, WM_SETFONT, 0xcafe, 0);
            assert_eq!(SendMessageA(ctx, sunken, WM_GETFONT, 0, 0), 0xcafe);
            assert_eq!(SendMessageA(ctx, sunken, WM_GETDLGCODE, 0, 0), 0x100);
            assert_eq!(SendMessageA(ctx, sunken, WM_NCHITTEST, 0, 0), u32::MAX);

            let notify_st = create_win(
                ctx,
                b"static",
                b"n",
                WS_CHILD | WS_VISIBLE | SS_NOTIFY,
                parent,
            );
            assert_eq!(SendMessageA(ctx, notify_st, WM_NCHITTEST, 0, 0), 1);

            // SS_BITMAP + STM_SETIMAGE / STM_GETIMAGE
            let bmp_st = create_win(
                ctx,
                b"static",
                b"",
                WS_CHILD | WS_VISIBLE | SS_BITMAP,
                parent,
            );
            let bmp = gdi32::CreateBitmap(ctx, 12, 8, 1, 32, 0).to_raw();
            assert_ne!(bmp, 0);
            assert_eq!(
                SendMessageA(ctx, bmp_st, STM_SETIMAGE, IMAGE_BITMAP, bmp),
                0
            );
            assert_eq!(
                SendMessageA(ctx, bmp_st, STM_GETIMAGE, IMAGE_BITMAP, 0),
                bmp
            );
            assert_eq!(SendMessageA(ctx, bmp_st, STM_GETIMAGE, IMAGE_ICON, 0), 0);
            assert_eq!(
                SendMessageA(ctx, bmp_st, STM_SETIMAGE, IMAGE_BITMAP, bmp),
                bmp
            );

            // SS_ICON + STM_SETICON / STM_GETICON
            let ico_st = create_win(ctx, b"static", b"", WS_CHILD | WS_VISIBLE | SS_ICON, parent);
            let icon = LoadIconW(ctx, 0, Ptr::new(32512));
            assert_ne!(icon, 0);
            assert_eq!(SendMessageA(ctx, ico_st, STM_SETICON, icon, 0), 0);
            assert_eq!(SendMessageA(ctx, ico_st, STM_GETICON, 0, 0), icon);
            assert_eq!(SendMessageA(ctx, ico_st, STM_GETIMAGE, IMAGE_ICON, 0), icon);
            assert_eq!(SendMessageA(ctx, ico_st, STM_SETICON, icon, 0), icon);

            gdi32::DeleteObject(ctx, crate::HANDLE::from_raw(bmp));
            DestroyWindow(ctx, parent);
        },
    );
}

#[test]
fn button_control_messages() {
    in_own_process(concat!(module_path!(), "::button_control_messages"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        setup(ctx);

        let parent = create_win(ctx, b"static", b"p", WS_POPUP | WS_VISIBLE, HWND::null());
        let radio = create_win(
            ctx,
            b"button",
            b"r",
            WS_CHILD | WS_VISIBLE | BS_RADIOBUTTON,
            parent,
        );
        assert_eq!(SendMessageA(ctx, radio, BM_GETCHECK, 0, 0), 0);
        SendMessageA(ctx, radio, BM_SETCHECK, 1, 0);
        assert_eq!(SendMessageA(ctx, radio, BM_GETCHECK, 0, 0), 1);
        assert_ne!(GetWindowLongA(ctx, radio, GWL_STYLE) as u32 & WS_TABSTOP, 0);
        SendMessageA(ctx, radio, BM_SETCHECK, 0, 0);
        assert_eq!(GetWindowLongA(ctx, radio, GWL_STYLE) as u32 & WS_TABSTOP, 0);

        // BM_SETSTATE / BM_GETSTATE / BM_SETSTYLE / WM_GETDLGCODE / WM_SETFONT
        let push = create_win(
            ctx,
            b"button",
            b"ok",
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON | BS_BITMAP,
            parent,
        );
        assert_eq!(SendMessageA(ctx, push, WM_GETDLGCODE, 0, 0), 0x2020);
        SendMessageA(ctx, push, BM_SETSTYLE, BS_DEFPUSHBUTTON, 0);
        assert_eq!(SendMessageA(ctx, push, WM_GETDLGCODE, 0, 0), 0x2010);
        SendMessageA(ctx, push, BM_SETSTATE, 1, 0);
        assert_eq!(SendMessageA(ctx, push, BM_GETSTATE, 0, 0) & 4, 4);
        SendMessageA(ctx, push, WM_SETFONT, 0x1234, 0);
        assert_eq!(SendMessageA(ctx, push, WM_GETFONT, 0, 0), 0x1234);

        // BM_SETIMAGE / BM_GETIMAGE
        assert_eq!(SendMessageA(ctx, push, BM_SETIMAGE, IMAGE_ICON, 0x55), 0);
        assert_eq!(SendMessageA(ctx, push, BM_SETIMAGE, IMAGE_BITMAP, 0x77), 0);
        assert_eq!(SendMessageA(ctx, push, BM_GETIMAGE, 0, 0), 0x77);
        assert_eq!(SendMessageA(ctx, push, BM_SETIMAGE, IMAGE_BITMAP, 0), 0x77);

        // BS_GROUPBOX WM_NCHITTEST -> HTTRANSPARENT, WM_GETDLGCODE -> DLGC_STATIC
        let grp = create_win(
            ctx,
            b"button",
            b"g",
            WS_CHILD | WS_VISIBLE | BS_GROUPBOX,
            parent,
        );
        assert_eq!(SendMessageA(ctx, grp, WM_NCHITTEST, 0, 0), u32::MAX);
        assert_eq!(SendMessageA(ctx, grp, WM_GETDLGCODE, 0, 0), 0x100);

        // BS_AUTOCHECKBOX click toggles check state
        let chk = create_win(
            ctx,
            b"button",
            b"c",
            WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX | BS_ICON,
            parent,
        );
        SendMessageA(ctx, chk, 0x00f5, 0, 0); // BM_CLICK
        assert_eq!(SendMessageA(ctx, chk, BM_GETCHECK, 0, 0), 1);

        DestroyWindow(ctx, parent);
    });
}
