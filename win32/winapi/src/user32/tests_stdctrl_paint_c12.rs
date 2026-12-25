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
const WM_PRINTCLIENT: u32 = 0x0318;

const ODT_BUTTON: u32 = 4;
const ODT_STATIC: u32 = 5;
const ODA_DRAWENTIRE: u32 = 1;
const ODS_DISABLED: u32 = 0x0004;

const BS_PUSHBUTTON: u32 = 0x0;
const BS_OWNERDRAW: u32 = 0xb;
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

            // Static text: cleared to magenta, after WM_PRINTCLIENT must have background (+ glyphs if font loaded).
            let (sdc, sbmp) = make_mem_dc(ctx, 80, 24, magenta);
            SendMessageA(ctx, st, WM_PRINTCLIENT, sdc.to_raw(), 0);
            let scolors = count_distinct_pixels(ctx, sdc, 80, 24);
            assert!(
                !scolors.contains(&magenta),
                "static background did not paint over client area: {scolors:x?}"
            );
            if hfont != 0 {
                assert!(
                    scolors.len() >= 2,
                    "static text should draw glyphs on top of background: {scolors:x?}"
                );
            }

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
