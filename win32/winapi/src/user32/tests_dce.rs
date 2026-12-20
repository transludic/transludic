//! The DC entries (dce.rs): own, class and cache DCs, BeginPaint's visible area and
//! ScrollWindowEx's update area. Checks ported from Wine's dlls/user32/tests/dce.c
//! (test_dc_attributes, test_parameters, test_begin_paint, test_scroll_window); attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    gdi32::{self, HDC},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const PS: u32 = 0x1_0b00;
const WS_OVERLAPPED_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x81;
const CS_OWNDC: u32 = 0x20;
const CS_CLASSDC: u32 = 0x40;
const R2_WHITE: u32 = 16;
const RDW_INVALIDATE: u32 = 0x1;
const RDW_VALIDATE: u32 = 0x8;
const RDW_NOERASE: u32 = 0x20;
const RDW_NOFRAME: u32 = 0x800;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    ctx
}

fn class(ctx: &mut Context, name: &[u8], style: u32, at: u32) -> u32 {
    let addr = STR + at;
    crate::guest::write_bytes(&mut ctx.memory, addr, name);
    let wcx: [u32; 12] = [48, style, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, addr, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    addr
}

fn create(ctx: &mut Context, class: u32) -> HWND {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        WS_OVERLAPPED_VISIBLE,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

fn set_rop2(ctx: &mut Context, hdc: HDC, rop: u32) {
    gdi32::SetROP2(ctx, hdc, FromABIParam::from_abi(rop));
}

fn clip_box(ctx: &mut Context, hdc: HDC) -> [i32; 4] {
    ctx.memory.write(RC, [0i32; 4]);
    gdi32::GetClipBox(ctx, hdc, Ptr::<RECT>::new(RC));
    ctx.memory.read(RC)
}

fn rect_at(ctx: &mut Context, r: [i32; 4]) -> u32 {
    ctx.memory.write(RC, r);
    RC
}

/// Wine test_dc_attributes / test_parameters: a CS_OWNDC window's DC is the same each time,
/// keeps its attributes and its window across ReleaseDC, which always succeeds; a CS_CLASSDC
/// DC is shared by the class's windows.
#[test]
fn own_and_class_dcs_are_kept() {
    in_own_process(
        concat!(module_path!(), "::own_and_class_dcs_are_kept"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"owndc_class\0", CS_OWNDC, 0);
            let cls = class(ctx, b"classdc_class\0", CS_CLASSDC, 0x40);
            let hwnd = create(ctx, own);
            let hdc = GetDC(ctx, hwnd);
            set_rop2(ctx, hdc, R2_WHITE);
            assert_eq!(WindowFromDC(ctx, hdc), hwnd);
            assert_eq!(ReleaseDC(ctx, hwnd, hdc), 1);
            assert_eq!(WindowFromDC(ctx, hdc), hwnd);
            assert_eq!(GetDC(ctx, hwnd), hdc);
            assert_eq!(gdi32::GetROP2(ctx, hdc), R2_WHITE as i32);
            assert_eq!(ReleaseDC(ctx, hwnd, hdc), 1);
            assert_eq!(
                ReleaseDC(ctx, hwnd, hdc),
                1,
                "second ReleaseDC of an own DC"
            );

            let c1 = create(ctx, cls);
            let c2 = create(ctx, cls);
            let hdc = GetDC(ctx, c1);
            set_rop2(ctx, hdc, R2_WHITE);
            assert_eq!(GetDC(ctx, c2), hdc);
            assert_eq!(WindowFromDC(ctx, hdc), c2);
            assert_eq!(gdi32::GetROP2(ctx, hdc), R2_WHITE as i32);
        },
    );
}

/// Wine test_dc_attributes / test_parameters: a released cache DC is disabled (its calls fail,
/// it has no window) and a second ReleaseDC fails, as does one of a null DC.
#[test]
fn released_cache_dc_is_disabled() {
    in_own_process(
        concat!(module_path!(), "::released_cache_dc_is_disabled"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let cache = class(ctx, b"cache_class\0", 0, 0);
            let hwnd = create(ctx, cache);
            let hdc = GetDC(ctx, hwnd);
            set_rop2(ctx, hdc, R2_WHITE);
            assert_eq!(WindowFromDC(ctx, hdc), hwnd);
            assert_eq!(ReleaseDC(ctx, hwnd, HDC::null()), 0);
            assert_eq!(ReleaseDC(ctx, hwnd, hdc), 1);
            assert_eq!(
                ReleaseDC(ctx, hwnd, hdc),
                0,
                "second ReleaseDC of a cache DC"
            );
            assert_ne!(WindowFromDC(ctx, hdc), hwnd);
            assert_eq!(gdi32::GetROP2(ctx, hdc), 0);
            // Got again: the same DC, its attributes reset (no DCX_NORESETATTRS).
            let again = GetDC(ctx, hwnd);
            assert_eq!(again, hdc);
            assert_ne!(gdi32::GetROP2(ctx, again), R2_WHITE as i32);
        },
    );
}

/// Wine test_begin_paint: BeginPaint's DC shows only the update area, also through GetDC of
/// an own DC while painting; EndPaint resets it; a resized window's DC is its client area.
#[test]
fn begin_paint_clips_to_the_update_area() {
    in_own_process(
        concat!(module_path!(), "::begin_paint_clips_to_the_update_area"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"owndc_class\0", CS_OWNDC, 0);
            let hwnd = create(ctx, own);
            RedrawWindow(ctx, hwnd, 0, 0, RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE);
            let r = rect_at(ctx, [10, 10, 20, 20]);
            RedrawWindow(ctx, hwnd, r, 0, RDW_INVALIDATE);
            let hdc = BeginPaint(ctx, hwnd, Ptr::new(PS));
            let b = clip_box(ctx, hdc);
            assert!(
                b[0] >= 10 && b[1] >= 10 && b[2] <= 20 && b[3] <= 20,
                "{b:?}"
            );
            ReleaseDC(ctx, hwnd, hdc);
            assert_eq!(GetDC(ctx, hwnd), hdc);
            let b = clip_box(ctx, hdc);
            assert!(
                b[0] >= 10 && b[1] >= 10 && b[2] <= 20 && b[3] <= 20,
                "{b:?}"
            );
            EndPaint(ctx, hwnd, Ptr::new(PS));
            let b = clip_box(ctx, hdc);
            assert!(
                !(b[0] >= 10 && b[1] >= 10 && b[2] <= 20 && b[3] <= 20),
                "{b:?}"
            );
        },
    );
}

/// Wine test_scroll_window: ScrollWindowEx invalidates what it uncovers within the clip
/// rectangle (with dx, dy both set: the clip rectangle's box).
#[test]
fn scroll_window_ex_invalidates_the_clip_area() {
    in_own_process(
        concat!(
            module_path!(),
            "::scroll_window_ex_invalidates_the_clip_area"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"owndc_class\0", CS_OWNDC, 0);
            let hwnd = create(ctx, own);
            RedrawWindow(ctx, hwnd, 0, 0, RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE);
            const CLIP: u32 = 0x1_0c00;
            ctx.memory.write(CLIP, [25i32, 25, 50, 50]);
            ScrollWindowEx(
                ctx,
                hwnd,
                -5,
                -10,
                Ptr::new(0),
                Ptr::new(CLIP),
                0,
                Ptr::new(0),
                0x6,
            );
            let hdc = BeginPaint(ctx, hwnd, Ptr::new(PS));
            let b = clip_box(ctx, hdc);
            assert!(
                b[0] >= 25 && b[1] >= 25 && b[2] <= 50 && b[3] <= 50,
                "{b:?}"
            );
            assert!(b[2] > b[0], "something was invalidated: {b:?}");
            EndPaint(ctx, hwnd, Ptr::new(PS));
        },
    );
}

/// A right-to-left own DC mirrors across its window's current client area: Wine's
/// set_visible_region (dlls/win32u/clipping.c) stores the resized window's vis_rect and redoes
/// the transforms (DC_UpdateXforms; construct_window_to_viewport: eDx = vis width - 1 under
/// LAYOUT_RTL), so after a resize the next GetDC maps x = 0 to the new client width - 1.
#[test]
fn rtl_own_dc_follows_a_resized_window() {
    in_own_process(
        concat!(module_path!(), "::rtl_own_dc_follows_a_resized_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"owndc_rtl\0", CS_OWNDC, 0);
            let hwnd = create(ctx, own);
            let hdc = GetDC(ctx, hwnd);
            assert_eq!(gdi32::SetLayout(ctx, hdc, 1), 0); // LAYOUT_RTL
            let x0 = |ctx: &mut Context| {
                ctx.memory.write::<[i32; 2]>(RC, [0, 0]);
                assert!(gdi32::LPtoDP(ctx, hdc, RC, 1));
                ctx.memory.read::<[i32; 2]>(RC)[0]
            };
            let client_width = |ctx: &mut Context| {
                assert!(GetClientRect(ctx, hwnd, Ptr::new(RC)));
                ctx.memory.read::<[i32; 4]>(RC)[2]
            };
            let before = client_width(ctx);
            assert_eq!(x0(ctx), before - 1);
            ReleaseDC(ctx, hwnd, hdc);
            assert!(MoveWindow(ctx, hwnd, 0, 0, 200, 100, false));
            let after = client_width(ctx);
            assert_ne!(after, before);
            assert_eq!(GetDC(ctx, hwnd), hdc);
            assert_eq!(x0(ctx), after - 1);
        },
    );
}

/// tools/wineprobe/gdi32_delete_selected.c wmf_and_cache_dc() (Wine 12): a pen and font
/// selected into a DCX_NORESETATTRS cache DC and deleted stay alive after ReleaseDC (Wine keeps
/// the disabled DC and its selcount), are still its selections when it is got again, and go when
/// it deselects them.
#[test]
fn released_noresetattrs_cache_dc_keeps_deleted_selections() {
    in_own_process(
        concat!(
            module_path!(),
            "::released_noresetattrs_cache_dc_keeps_deleted_selections"
        ),
        || {
            const DCX_CACHE: u32 = 0x2;
            const DCX_NORESETATTRS: u32 = 0x4;
            const OBJ_PEN: u32 = 1;
            const OBJ_FONT: u32 = 6;
            let mut ctx = context();
            let ctx = &mut ctx;
            let cache = class(ctx, b"noreset_class\0", 0, 0);
            let hwnd = create(ctx, cache);
            let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let pen = gdi32::HGDIOBJ::from_raw(
                gdi32::CreatePen(ctx, 0, 1, gdi32::COLORREF::from_rgb(4, 5, 6)).to_raw(),
            );
            let font = gdi32::CreateFontA(ctx, 12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            let dc = GetDCEx(ctx, hwnd, 0, DCX_CACHE | DCX_NORESETATTRS);
            assert!(!dc.is_null(), "cache GetDCEx");
            gdi32::SelectObject(ctx, dc, pen);
            gdi32::SelectObject(ctx, dc, font);
            assert!(
                gdi32::DeleteObject(ctx, pen),
                "cache pen DeleteObject while selected"
            );
            assert!(
                gdi32::DeleteObject(ctx, font),
                "cache font DeleteObject while selected"
            );
            assert_eq!(ReleaseDC(ctx, hwnd, dc), 1, "cache ReleaseDC");
            // Selections elsewhere run the deferred deletes: the released DC still holds these.
            let white = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::WHITE_PEN));
            gdi32::SelectObject(ctx, mem, white);
            let system = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::SYSTEM_FONT));
            gdi32::SelectObject(ctx, mem, system);
            assert_eq!(
                gdi32::GetObjectType(ctx, pen),
                OBJ_PEN,
                "cache pen type after release"
            );
            assert_eq!(
                gdi32::GetObjectType(ctx, font),
                OBJ_FONT,
                "cache font type after release"
            );
            let dc2 = GetDCEx(ctx, hwnd, 0, DCX_CACHE | DCX_NORESETATTRS);
            assert_eq!(dc2, dc, "cache same dc again");
            assert_eq!(
                gdi32::GetCurrentObject(ctx, dc2, OBJ_PEN),
                pen,
                "cache pen still current"
            );
            assert_eq!(
                gdi32::GetCurrentObject(ctx, dc2, OBJ_FONT),
                font,
                "cache font still current"
            );
            let black = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_PEN));
            gdi32::SelectObject(ctx, dc2, black);
            gdi32::SelectObject(ctx, dc2, system);
            assert_eq!(
                gdi32::GetObjectType(ctx, pen),
                0,
                "cache pen type after deselect"
            );
            assert_eq!(
                gdi32::GetObjectType(ctx, font),
                0,
                "cache font type after deselect"
            );
            ReleaseDC(ctx, hwnd, dc2);
            gdi32::DeleteDC(ctx, mem);
        },
    );
}
