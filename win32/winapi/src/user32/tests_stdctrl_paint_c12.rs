//! Regression tests for C12: Button and Static controls draw their face and text,
//! and owner-drawn buttons/statics (BS_OWNERDRAW / SS_OWNERDRAW) send WM_DRAWITEM
//! with a populated DRAWITEMSTRUCT to their parent.
//! Wine: dlls/user32/button.c PB_Paint / CB_Paint / GB_Paint / OB_Paint,
//! dlls/user32/static.c STATIC_PaintTextfn / STATIC_PaintOwnerDrawfn.

use std::cell::RefCell;

use crate::{
    FromABIParam, HANDLE, Ptr, gdi32,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_POPUP: u32 = 0x8000_0000;

const WM_DRAWITEM: u32 = 0x002b;
const WM_SETFOCUS: u32 = 0x0007;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_PRINTCLIENT: u32 = 0x0318;
const BM_SETCHECK: u32 = 0x00f1;
const BM_GETSTATE: u32 = 0x00f2;
const BM_SETSTATE: u32 = 0x00f3;
const MK_LBUTTON: u32 = 0x0001;

const ODT_BUTTON: u32 = 4;
const ODT_STATIC: u32 = 5;
const ODA_DRAWENTIRE: u32 = 1;
const ODA_SELECT: u32 = 2;
const ODA_FOCUS: u32 = 4;
const ODS_SELECTED: u32 = 0x0001;
const ODS_DISABLED: u32 = 0x0004;
const ODS_FOCUS: u32 = 0x0010;

const BS_PUSHBUTTON: u32 = 0x0;
const BS_CHECKBOX: u32 = 0x2;
const BS_RADIOBUTTON: u32 = 0x4;
const BS_OWNERDRAW: u32 = 0xb;
const BST_CHECKED: u32 = 0x0001;
const BST_PUSHED: u32 = 0x0004;
const SS_LEFT: u32 = 0x0;
const SS_OWNERDRAW: u32 = 0xd;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    ctx.cpu.regs.esp = 0x3f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn register_parent_class(ctx: &mut runtime::Context, name: &[u8], wndproc: u32) {
    let cls_name = 0x1_0000;
    write_cstr(ctx, cls_name, name);
    let wc = 0x1_0100;
    ctx.memory.write::<[u32; 12]>(
        wc,
        [48, 0, wndproc, 0, 0, 0x40_0000, 0, 0, 0, 0, cls_name, 0],
    );
    assert_ne!(RegisterClassExA(ctx, wc), 0);
}

fn create_win(
    ctx: &mut runtime::Context,
    class: &[u8],
    title: &[u8],
    style: u32,
    w: i32,
    h: i32,
    parent: HWND,
    id: u32,
) -> HWND {
    let cls = 0x1_0200;
    let ttl = 0x1_0300;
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
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        parent,
        id,
        0x40_0000,
        Ptr::new(0),
    )
}

fn make_mem_dc(
    ctx: &mut runtime::Context,
    w: i32,
    h: i32,
    fill_color: u32,
) -> (gdi32::HDC, HANDLE) {
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    assert!(!dc.is_null());
    let bmp = gdi32::CreateBitmap(ctx, w, h, 1, 32, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    let brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_abi(fill_color));
    let rc = 0x1_0400;
    ctx.memory.write::<[i32; 4]>(rc, [0, 0, w, h]);
    FillRect(ctx, dc, Ptr::new(rc), brush.to_raw());
    gdi32::DeleteObject(ctx, brush);
    (dc, bmp)
}

fn read_pixels(ctx: &mut runtime::Context, dc: gdi32::HDC, w: i32, h: i32) -> Vec<u32> {
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.push(gdi32::GetPixel(ctx, dc, x, y));
        }
    }
    pixels
}

fn count_distinct_pixels(ctx: &mut runtime::Context, dc: gdi32::HDC, w: i32, h: i32) -> Vec<u32> {
    let mut colors = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let px = gdi32::GetPixel(ctx, dc, x, y);
            if !colors.contains(&px) {
                colors.push(px);
            }
        }
    }
    colors
}

#[test]
fn ownerdraw_button_and_static_send_wm_drawitem() {
    in_own_process(
        concat!(
            module_path!(),
            "::ownerdraw_button_and_static_send_wm_drawitem"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            thread_local! {
                static DRAWN: RefCell<Vec<(u32, [u32; 12])>> = const { RefCell::new(Vec::new()) };
            }
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, args| {
                    let hwnd = args[0];
                    let msg = args[1];
                    let w = args[2];
                    let l = args[3];
                    if msg == WM_DRAWITEM && l != 0 {
                        let dis: [u32; 12] = ctx.memory.read(l);
                        DRAWN.with(|d| d.borrow_mut().push((w, dis)));
                        ctx.cpu.regs.eax = 1;
                        return;
                    }
                    ctx.cpu.regs.eax =
                        DefWindowProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l);
                }));
            });

            register_parent_class(ctx, b"OdParent", CALLBACK_4);
            let parent = create_win(
                ctx,
                b"OdParent",
                b"p",
                WS_POPUP | WS_VISIBLE,
                200,
                100,
                HWND::null(),
                0,
            );
            assert!(!parent.is_null());

            let btn = create_win(
                ctx,
                b"Button",
                b"Play",
                WS_CHILD | WS_VISIBLE | BS_OWNERDRAW,
                80,
                30,
                parent,
                77,
            );
            let st = create_win(
                ctx,
                b"Static",
                b"Label",
                WS_CHILD | WS_VISIBLE | WS_DISABLED | SS_OWNERDRAW,
                60,
                20,
                parent,
                88,
            );

            let (dc, bmp) = make_mem_dc(ctx, 100, 40, 0x00ff_00ff);
            DRAWN.with(|d| d.borrow_mut().clear());

            SendMessageA(ctx, btn, WM_PRINTCLIENT, dc.to_raw(), 0);
            SendMessageA(ctx, st, WM_PRINTCLIENT, dc.to_raw(), 0);

            let items = DRAWN.with(|d| d.borrow().clone());
            assert_eq!(items.len(), 2, "expected WM_DRAWITEM for button and static");

            // Button DRAWITEMSTRUCT
            let (bw, bdis) = items[0];
            assert_eq!(bw, 77);
            assert_eq!(bdis[0], ODT_BUTTON);
            assert_eq!(bdis[1], 77);
            assert_eq!(bdis[3], ODA_DRAWENTIRE);
            assert_eq!(bdis[4], 0);
            assert_eq!(bdis[5], btn.to_raw());
            assert_eq!(bdis[6], dc.to_raw());
            assert_eq!([bdis[7], bdis[8], bdis[9], bdis[10]], [0, 0, 80, 30]);

            // Static DRAWITEMSTRUCT (disabled)
            let (sw, sdis) = items[1];
            assert_eq!(sw, 88);
            assert_eq!(sdis[0], ODT_STATIC);
            assert_eq!(sdis[1], 88);
            assert_eq!(sdis[3], ODA_DRAWENTIRE);
            assert_eq!(sdis[4], ODS_DISABLED);
            assert_eq!(sdis[5], st.to_raw());
            assert_eq!(sdis[6], dc.to_raw());
            assert_eq!([sdis[7], sdis[8], sdis[9], sdis[10]], [0, 0, 60, 20]);

            // R5: BM_SETSTATE(1) on a visible BS_OWNERDRAW button must deliver WM_DRAWITEM with
            // ODA_SELECT and ODS_SELECTED, and WM_SETFOCUS must deliver ODA_FOCUS | ODS_FOCUS.
            DRAWN.with(|d| d.borrow_mut().clear());
            SendMessageA(ctx, btn, BM_SETSTATE, 1, 0);
            let sel_items = DRAWN.with(|d| d.borrow().clone());
            assert!(
                sel_items
                    .iter()
                    .any(|(_, dis)| dis[3] == ODA_SELECT && (dis[4] & ODS_SELECTED) != 0),
                "BM_SETSTATE(1) must send WM_DRAWITEM with ODA_SELECT | ODS_SELECTED: {sel_items:x?}"
            );

            DRAWN.with(|d| d.borrow_mut().clear());
            SendMessageA(ctx, btn, WM_SETFOCUS, 0, 0);
            let foc_items = DRAWN.with(|d| d.borrow().clone());
            assert!(
                foc_items
                    .iter()
                    .any(|(_, dis)| dis[3] == ODA_FOCUS && (dis[4] & ODS_FOCUS) != 0),
                "WM_SETFOCUS must send WM_DRAWITEM with ODA_FOCUS | ODS_FOCUS: {foc_items:x?}"
            );

            // R5: WM_MOUSEMOVE while captured toggles BST_PUSHED when leaving/re-entering client.
            SendMessageA(ctx, btn, WM_LBUTTONDOWN, MK_LBUTTON, 0x0005_0005);
            assert_ne!(SendMessageA(ctx, btn, BM_GETSTATE, 0, 0) & BST_PUSHED, 0);
            SendMessageA(ctx, btn, WM_MOUSEMOVE, MK_LBUTTON, 0x0200_0200);
            assert_eq!(
                SendMessageA(ctx, btn, BM_GETSTATE, 0, 0) & BST_PUSHED,
                0,
                "dragging pointer outside captured button must clear BST_PUSHED"
            );
            SendMessageA(ctx, btn, WM_MOUSEMOVE, MK_LBUTTON, 0x0005_0005);
            assert_ne!(
                SendMessageA(ctx, btn, BM_GETSTATE, 0, 0) & BST_PUSHED,
                0,
                "dragging pointer back inside captured button must restore BST_PUSHED"
            );

            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, bmp);
            DestroyWindow(ctx, parent);
        },
    );
}

#[test]
fn standard_button_and_static_paint_face_and_text() {
    in_own_process(
        concat!(
            module_path!(),
            "::standard_button_and_static_paint_face_and_text"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let parent = create_win(
                ctx,
                b"Static",
                b"p",
                WS_POPUP | WS_VISIBLE,
                200,
                100,
                HWND::null(),
                0,
            );
            let btn = create_win(
                ctx,
                b"Button",
                b"Play",
                WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                80,
                28,
                parent,
                1,
            );
            let st = create_win(
                ctx,
                b"Static",
                b"Hello",
                WS_CHILD | WS_VISIBLE | SS_LEFT,
                80,
                24,
                parent,
                2,
            );

            // Load a real TTF font not in gdi32's builtin table so DrawTextW rasterizes glyphs.
            let font_paths = [(
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                &b"DejaVu Sans"[..],
            )];
            let mut hfont = 0u32;
            for (path, face) in font_paths {
                if let Ok(bytes) = std::fs::read(path)
                    && bytes.len() <= 0x10_0000
                {
                    let buf = crate::kernel32::lock()
                        .process_heap
                        .alloc(&mut ctx.memory, bytes.len() as u32);
                    crate::guest::write_bytes(&mut ctx.memory, buf, &bytes);
                    let cnt = 0x1_0500;
                    let added = gdi32::AddFontMemResourceEx(ctx, buf, bytes.len() as u32, 0, cnt);
                    if added != 0 {
                        let face_ptr = 0x1_0510;
                        write_cstr(ctx, face_ptr, face);
                        hfont = gdi32::CreateFontA(
                            ctx, -14, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, face_ptr,
                        )
                        .to_raw();
                        break;
                    }
                }
            }
            if hfont != 0 {
                SendMessageA(ctx, btn, 0x0030, hfont, 0); // WM_SETFONT
                SendMessageA(ctx, st, 0x0030, hfont, 0);
            }

            // Push button: cleared to magenta, after WM_PRINTCLIENT must have face + border + text.
            let magenta = 0x00ff_00ff;
            let (bdc, bbmp) = make_mem_dc(ctx, 80, 28, magenta);
            SendMessageA(ctx, btn, WM_PRINTCLIENT, bdc.to_raw(), 0);
            let bcolors = count_distinct_pixels(ctx, bdc, 80, 28);
            assert!(
                !bcolors.contains(&magenta),
                "button face did not paint over client area: {bcolors:x?}"
            );
            assert!(
                bcolors.len() >= 3,
                "button should draw face, border, and text pixels: {bcolors:x?}"
            );
            // R33: compare pixels against an identical button with empty text so the test fails
            // if DrawTextW is removed.
            let btn_pixels = read_pixels(ctx, bdc, 80, 28);
            let empty_btn = create_win(
                ctx,
                b"Button",
                b"",
                WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                80,
                28,
                parent,
                3,
            );
            if hfont != 0 {
                SendMessageA(ctx, empty_btn, 0x0030, hfont, 0);
            }
            let (ebdc, ebbmp) = make_mem_dc(ctx, 80, 28, magenta);
            SendMessageA(ctx, empty_btn, WM_PRINTCLIENT, ebdc.to_raw(), 0);
            let empty_btn_pixels = read_pixels(ctx, ebdc, 80, 28);
            assert_ne!(
                btn_pixels, empty_btn_pixels,
                "button with text 'Play' must render differently from empty-text button"
            );

            // R25: focused push button draws a focus rectangle distinct from unfocused.
            SendMessageA(ctx, empty_btn, WM_SETFOCUS, 0, 0);
            let (fbdc, fbbmp) = make_mem_dc(ctx, 80, 28, magenta);
            SendMessageA(ctx, empty_btn, WM_PRINTCLIENT, fbdc.to_raw(), 0);
            let focused_btn_pixels = read_pixels(ctx, fbdc, 80, 28);
            assert_ne!(
                empty_btn_pixels, focused_btn_pixels,
                "focused button must draw a visible focus rectangle"
            );
            gdi32::DeleteDC(ctx, fbdc);
            gdi32::DeleteObject(ctx, fbbmp);
            gdi32::DeleteDC(ctx, ebdc);
            gdi32::DeleteObject(ctx, ebbmp);

            // Static text: cleared to magenta, after WM_PRINTCLIENT must differ from empty text.
            let (sdc, sbmp) = make_mem_dc(ctx, 80, 24, magenta);
            SendMessageA(ctx, st, WM_PRINTCLIENT, sdc.to_raw(), 0);
            let scolors = count_distinct_pixels(ctx, sdc, 80, 24);
            assert!(
                !scolors.contains(&magenta),
                "static background did not paint over client area: {scolors:x?}"
            );
            let st_pixels = read_pixels(ctx, sdc, 80, 24);
            let empty_st = create_win(
                ctx,
                b"Static",
                b"",
                WS_CHILD | WS_VISIBLE | SS_LEFT,
                80,
                24,
                parent,
                4,
            );
            if hfont != 0 {
                SendMessageA(ctx, empty_st, 0x0030, hfont, 0);
            }
            let (esdc, esbmp) = make_mem_dc(ctx, 80, 24, magenta);
            SendMessageA(ctx, empty_st, WM_PRINTCLIENT, esdc.to_raw(), 0);
            let empty_st_pixels = read_pixels(ctx, esdc, 80, 24);
            assert_ne!(
                st_pixels, empty_st_pixels,
                "static with text 'Hello' must render differently from empty-text static"
            );
            gdi32::DeleteDC(ctx, esdc);
            gdi32::DeleteObject(ctx, esbmp);

            // R25 + R5: radio button indicator is visually distinct from checkbox, and BM_SETCHECK
            // invalidates the control so repaint loops see the change.
            let chk = create_win(
                ctx,
                b"Button",
                b"Opt",
                WS_CHILD | WS_VISIBLE | BS_CHECKBOX,
                80,
                24,
                parent,
                5,
            );
            let rad = create_win(
                ctx,
                b"Button",
                b"Opt",
                WS_CHILD | WS_VISIBLE | BS_RADIOBUTTON,
                80,
                24,
                parent,
                6,
            );
            ValidateRect(ctx, chk, Ptr::new(0));
            SendMessageA(ctx, chk, BM_SETCHECK, BST_CHECKED, 0);
            assert!(
                GetUpdateRect(ctx, chk, Ptr::new(0), false),
                "BM_SETCHECK must invalidate the checkbox"
            );
            SendMessageA(ctx, rad, BM_SETCHECK, BST_CHECKED, 0);
            let (cdc, cbmp) = make_mem_dc(ctx, 80, 24, magenta);
            let (rdc, rbmp) = make_mem_dc(ctx, 80, 24, magenta);
            SendMessageA(ctx, chk, WM_PRINTCLIENT, cdc.to_raw(), 0);
            SendMessageA(ctx, rad, WM_PRINTCLIENT, rdc.to_raw(), 0);
            assert_ne!(
                read_pixels(ctx, cdc, 80, 24),
                read_pixels(ctx, rdc, 80, 24),
                "radio button indicator must look distinct from square checkbox"
            );
            gdi32::DeleteDC(ctx, cdc);
            gdi32::DeleteObject(ctx, cbmp);
            gdi32::DeleteDC(ctx, rdc);
            gdi32::DeleteObject(ctx, rbmp);

            if hfont != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(hfont));
            }

            gdi32::DeleteDC(ctx, bdc);
            gdi32::DeleteObject(ctx, bbmp);
            gdi32::DeleteDC(ctx, sdc);
            gdi32::DeleteObject(ctx, sbmp);
            DestroyWindow(ctx, parent);
        },
    );
}

#[test]
fn dialog_canvas_checkbox_renders_stdctrl_check_state() {
    in_own_process(
        concat!(
            module_path!(),
            "::dialog_canvas_checkbox_renders_stdctrl_check_state"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let parent = create_win(
                ctx,
                b"Static",
                b"",
                WS_POPUP | WS_VISIBLE,
                160,
                100,
                HWND::null(),
                0,
            );
            let chk = create_win(
                ctx,
                b"Button",
                b"Check",
                WS_CHILD | WS_VISIBLE | BS_CHECKBOX,
                80,
                24,
                parent,
                10,
            );
            let magenta = 0x00ff_00ff;
            let (udc, ubmp) = make_mem_dc(ctx, 80, 24, magenta);
            super::dialog_canvas::draw_control_for_test(ctx, udc, chk.to_raw(), 80, 24);
            let unchecked_px = read_pixels(ctx, udc, 80, 24);

            SendMessageA(ctx, chk, BM_SETCHECK, BST_CHECKED, 0);
            let (cdc, cbmp) = make_mem_dc(ctx, 80, 24, magenta);
            super::dialog_canvas::draw_control_for_test(ctx, cdc, chk.to_raw(), 80, 24);
            let checked_px = read_pixels(ctx, cdc, 80, 24);

            assert_ne!(
                unchecked_px, checked_px,
                "dialog_canvas checkbox must reflect stdctrl BM_SETCHECK state"
            );
            gdi32::DeleteDC(ctx, udc);
            gdi32::DeleteObject(ctx, ubmp);
            gdi32::DeleteDC(ctx, cdc);
            gdi32::DeleteObject(ctx, cbmp);
            DestroyWindow(ctx, parent);
        },
    );
}

#[test]
fn canvas_dialog_controls_do_not_paint_into_host_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::canvas_dialog_controls_do_not_paint_into_host_window"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Create the program's own top-level window so it owns the host pixel buffer,
            // and fill its pixels with a known sentinel color.
            let app = create_win(
                ctx,
                b"Static",
                b"App",
                WS_POPUP | WS_VISIBLE,
                120,
                80,
                HWND::null(),
                0,
            );
            let canvas = super::lock()
                .window
                .as_mut()
                .and_then(|w| w.try_ensure_pixels(ctx));
            let Some(pixels_addr) = canvas else {
                panic!("no canvas");
            };
            let sentinel = 0x1122_3344u32;
            let count = 120usize * 80usize;
            for i in 0..count {
                ctx.memory
                    .write::<u32>(pixels_addr.wrapping_add((i * 4) as u32), sentinel);
            }
            let before =
                ctx.memory.bytes[pixels_addr as usize..pixels_addr as usize + count * 4].to_vec();

            let dlg = create_win(
                ctx,
                b"Static",
                b"Dialog",
                WS_POPUP | WS_VISIBLE,
                100,
                60,
                app,
                0,
            );
            let btn = create_win(
                ctx,
                b"Button",
                b"OK",
                WS_CHILD | WS_VISIBLE | BS_CHECKBOX,
                80,
                24,
                dlg,
                1,
            );
            let st = create_win(
                ctx,
                b"Static",
                b"Label",
                WS_CHILD | WS_VISIBLE | SS_LEFT,
                80,
                20,
                dlg,
                2,
            );

            // Show the dialog via dialog_canvas, then trigger button/static state & paint msgs.
            super::dialog_canvas::begin(ctx, dlg.to_raw());
            assert_eq!(
                super::lock().window.as_ref().unwrap().pixels,
                Some(pixels_addr),
                "dialog_canvas::begin must keep the program's host pixel buffer intact"
            );
            assert!(
                !super::dialog_canvas::is_dirty_for_test(),
                "dialog_canvas::begin should have painted and cleared the dirty flag"
            );
            SendMessageA(ctx, btn, BM_SETCHECK, BST_CHECKED, 0);
            SendMessageA(ctx, btn, BM_SETSTATE, 1, 0);
            SendMessageA(ctx, btn, WM_SETFOCUS, 0, 0);
            let txt = 0x1_2000;
            write_cstr(ctx, txt, b"Updated");
            SendMessageA(ctx, btn, 0x000c, 0, txt); // WM_SETTEXT
            SendMessageA(ctx, btn, 0x000a, 0, 0); // WM_ENABLE
            SendMessageA(ctx, btn, 0x000f, 0, 0); // WM_PAINT (wParam = 0)
            SendMessageA(ctx, st, 0x000c, 0, txt); // WM_SETTEXT
            SendMessageA(ctx, st, 0x000f, 0, 0); // WM_PAINT (wParam = 0)

            let after = &ctx.memory.bytes[pixels_addr as usize..pixels_addr as usize + count * 4];
            assert_eq!(
                after,
                before.as_slice(),
                "controls in a dialog_canvas dialog must not paint into the program's host window pixels"
            );
            assert!(
                super::dialog_canvas::is_dirty_for_test(),
                "control state/paint updates in a dialog_canvas dialog must mark the canvas dirty"
            );

            super::dialog_canvas::end(ctx, dlg.to_raw());
            DestroyWindow(ctx, dlg);
            DestroyWindow(ctx, app);
        },
    );
}

#[test]
fn shrunk_canvas_dialog_controls_clear_repaint_on_wm_paint() {
    in_own_process(
        concat!(
            module_path!(),
            "::shrunk_canvas_dialog_controls_clear_repaint_on_wm_paint"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let app = create_win(
                ctx,
                b"Static",
                b"App",
                WS_POPUP | WS_VISIBLE,
                120,
                80,
                HWND::null(),
                0,
            );
            let dlg = create_win(
                ctx,
                b"Static",
                b"Dialog",
                WS_POPUP | WS_VISIBLE,
                100,
                60,
                app,
                0,
            );
            let btn = create_win(
                ctx,
                b"Button",
                b"OK",
                WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                80,
                24,
                dlg,
                1,
            );
            let st = create_win(
                ctx,
                b"Static",
                b"Label",
                WS_CHILD | WS_VISIBLE | SS_LEFT,
                80,
                20,
                dlg,
                2,
            );

            super::dialog_canvas::begin(ctx, dlg.to_raw());
            super::paint::forget(app.to_raw());
            super::paint::forget(dlg.to_raw());
            super::paint::forget(btn.to_raw());
            super::paint::forget(st.to_raw());
            assert!(!super::paint::has_window_to_repaint());

            // Invalidate while large, then shrink both controls before WM_PAINT arrives.
            const SWP_NOMOVE: u32 = 0x0002;
            const SWP_NOZORDER: u32 = 0x0004;
            const SWP_NOACTIVATE: u32 = 0x0010;
            InvalidateRect(ctx, btn, Ptr::new(0), true);
            InvalidateRect(ctx, st, Ptr::new(0), true);
            SetWindowPos(
                ctx,
                btn,
                0,
                0,
                0,
                40,
                12,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SetWindowPos(
                ctx,
                st,
                0,
                0,
                0,
                40,
                10,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            assert!(super::paint::has_window_to_repaint());

            // A single WM_PAINT must drop the entire update region so the modal loop does not spin.
            SendMessageA(ctx, btn, 0x000f, 0, 0);
            SendMessageA(ctx, st, 0x000f, 0, 0);
            assert!(
                !super::paint::has_window_to_repaint(),
                "WM_PAINT on a shrunk canvas-dialog control must clear its entire update region"
            );

            super::dialog_canvas::end(ctx, dlg.to_raw());
            DestroyWindow(ctx, dlg);
            DestroyWindow(ctx, app);
        },
    );
}

/// H141: Painting a `STATIC` control whose text exceeds 0x1000 UTF-16 bytes (>2,040 chars) takes
/// the process-heap scratch path in `with_window_text_rect`; `kernel32::STATE` must be dropped
/// before running `DrawTextW` and before freeing the scratch block.
#[test]
fn h141_static_long_text_paint_releases_kernel32_lock() {
    in_own_process(
        concat!(
            module_path!(),
            "::h141_static_long_text_paint_releases_kernel32_lock"
        ),
        || {
            let mut ctx_val = context_of(0x40_0000);
            let ctx = &mut ctx_val;
            setup(ctx);
            let parent = create_win(
                ctx,
                b"Static",
                b"Parent",
                WS_POPUP | WS_VISIBLE,
                200,
                100,
                HWND::null(),
                0,
            );
            let st = create_win(
                ctx,
                b"Static",
                b"short",
                WS_CHILD | WS_VISIBLE | SS_LEFT,
                180,
                80,
                parent,
                1,
            );
            // 2,500 chars -> 16 + 5,000 = 5,016 bytes > 0x1000 -> forces process_heap scratch.
            let long_addr = 0x2_0000u32;
            let long_text = vec![b'A'; 2500];
            write_cstr(ctx, long_addr, &long_text);
            assert!(SetWindowTextA(ctx, st, Ptr::new(long_addr)));

            let (dc, bmp) = make_mem_dc(ctx, 180, 80, 0x00ff_ffff);
            let _ = SendMessageA(ctx, st, WM_PRINTCLIENT, dc.to_raw(), 0);
            gdi32::DeleteObject(ctx, bmp);
            gdi32::DeleteDC(ctx, dc);
            DestroyWindow(ctx, st);
            DestroyWindow(ctx, parent);
        },
    );
}
