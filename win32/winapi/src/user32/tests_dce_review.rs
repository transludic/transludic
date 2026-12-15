//! The DC entries (dce.rs), review round 1: DefWindowProc's WM_PAINT gives its DC back to the
//! entries, DeleteDC of window DCs, GetDC(NULL), reused entries, ReleaseDC's reset, CS_PARENTDC
//! clipping and a destroyed window's GetDCEx region. Expected values from Wine's
//! dlls/user32/tests/dce.c (test_dc_attributes, test_parameters, test_begin_paint; attribution
//! only) and dlls/win32u/dce.c (delete_dce refuses an owned DC).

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
const WS_OVERLAPPED_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x81;
const CS_OWNDC: u32 = 0x20;
const CS_CLASSDC: u32 = 0x40;
const R2_WHITE: u32 = 16;
const WM_PAINT: u32 = 0xf;
const WS_CHILD: u32 = 0x4000_0000;
const CS_PARENTDC: u32 = 0x80;
const DCX_CACHE: u32 = 0x2;
const DCX_INTERSECTRGN: u32 = 0x80;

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

fn child(ctx: &mut Context, class: u32, parent: HWND, x: i32, y: i32, w: i32, h: i32) -> HWND {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        WS_CHILD | WS_OVERLAPPED_VISIBLE,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// DefWindowProc's WM_PAINT ends its painting through the entries: a CS_OWNDC window's DC is
/// still its DC afterwards (Wine test_dc_attributes: the same DC each GetDC), and a cache
/// window's WM_PAINTs reuse one cache DC.
#[test]
fn def_window_proc_paint_gives_the_dc_back() {
    in_own_process(
        concat!(module_path!(), "::def_window_proc_paint_gives_the_dc_back"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"own_paint\0", CS_OWNDC, 0);
            let cache = class(ctx, b"cache_paint\0", 0, 0x40);
            let hwnd = create(ctx, own);
            let hdc = GetDC(ctx, hwnd);
            set_rop2(ctx, hdc, R2_WHITE);
            ReleaseDC(ctx, hwnd, hdc);
            InvalidateRect(ctx, hwnd, Ptr::new(0), false);
            DefWindowProcA(ctx, hwnd, Err(WM_PAINT), 0, 0);
            assert_eq!(GetDC(ctx, hwnd), hdc);
            assert_eq!(gdi32::GetROP2(ctx, hdc), R2_WHITE as i32);

            let w = create(ctx, cache);
            let before = super::dce::dce_count();
            for _ in 0..5 {
                InvalidateRect(ctx, w, Ptr::new(0), false);
                DefWindowProcA(ctx, w, Err(WM_PAINT), 0, 0);
            }
            assert!(super::dce::dce_count() <= before + 1);
        },
    );
}

/// Wine dlls/win32u/dce.c delete_dce: DeleteDC of an own DC fails and the DC stays the
/// window's; DeleteDC of a cache DC frees it, and the next GetDC gives a working DC.
#[test]
fn delete_dc_of_window_dcs() {
    in_own_process(concat!(module_path!(), "::delete_dc_of_window_dcs"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let own = class(ctx, b"own_del\0", CS_OWNDC, 0);
        let cache = class(ctx, b"cache_del\0", 0, 0x40);
        let hwnd = create(ctx, own);
        let hdc = GetDC(ctx, hwnd);
        assert!(!gdi32::DeleteDC(ctx, hdc));
        assert_eq!(GetDC(ctx, hwnd), hdc);
        assert_ne!(gdi32::GetROP2(ctx, hdc), 0);

        let w = create(ctx, cache);
        let hdc = GetDC(ctx, w);
        assert!(gdi32::DeleteDC(ctx, hdc));
        let again = GetDC(ctx, w);
        assert_ne!(again, HDC::null());
        assert_ne!(gdi32::GetROP2(ctx, again), 0, "a live DC");
        assert_eq!(WindowFromDC(ctx, again), w);
    });
}

/// GetDC(NULL) is a screen DC: WindowFromDC gives the desktop window (Wine
/// NtUserWindowFromDC), gdi32 sees no window behind it; a window's released cache entry,
/// emptied by the window's destruction, isn't handed out for the screen.
#[test]
fn screen_dc_is_no_windows() {
    in_own_process(concat!(module_path!(), "::screen_dc_is_no_windows"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let cache = class(ctx, b"cache_scr\0", 0, 0);
        let w = create(ctx, cache);
        let wdc = GetDC(ctx, w);
        ReleaseDC(ctx, w, wdc);
        DestroyWindow(ctx, w);
        let hdc = GetDC(ctx, HWND::null());
        assert_ne!(hdc, wdc);
        assert_eq!(WindowFromDC(ctx, hdc), GetDesktopWindow(ctx));
        let gdi = gdi32::lock();
        let dc = gdi.dcs.get(hdc).expect("a live DC");
        assert_eq!(dc.hwnd, 0);
        assert!(dc.display);
    });
}

/// ReleaseDC resets a cache DC as a new one: no SaveDC levels left (a new DC's first SaveDC is
/// level 1; Wine test_dc_attributes: attributes reset without DCX_NORESETATTRS).
#[test]
fn release_resets_save_levels() {
    in_own_process(
        concat!(module_path!(), "::release_resets_save_levels"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let cache = class(ctx, b"cache_lvl\0", 0, 0);
            let w = create(ctx, cache);
            let hdc = GetDC(ctx, w);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 1);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 2);
            ReleaseDC(ctx, w, hdc);
            let again = GetDC(ctx, w);
            assert_eq!(again, hdc);
            assert_eq!(gdi32::SaveDC(ctx, again), 1);
        },
    );
}

/// CS_PARENTDC (Wine test_parameters/test_begin_paint): the DC shows the parent's client area,
/// also on the next GetDC after a ReleaseDC, and BeginPaint's DC is cut to the update area. A
/// destroyed window's GetDCEx region doesn't carry over to its entry's next window.
#[test]
fn parent_dc_clip_and_region_carry_over() {
    in_own_process(
        concat!(module_path!(), "::parent_dc_clip_and_region_carry_over"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let top = class(ctx, b"top_pdc\0", 0, 0);
            let pdc = class(ctx, b"pdc\0", CS_PARENTDC, 0x40);
            let parent = create(ctx, top);
            let c = child(ctx, pdc, parent, 10, 10, 20, 20);
            let pc = super::client_rect_of(parent);
            let want = [pc.left - 10, pc.top - 10, pc.right - 10, pc.bottom - 10];
            let hdc = GetDC(ctx, c);
            assert_eq!(clip_box(ctx, hdc), want);
            ReleaseDC(ctx, c, hdc);
            let hdc = GetDC(ctx, c);
            assert_eq!(clip_box(ctx, hdc), want, "after a ReleaseDC");
            ReleaseDC(ctx, c, hdc);

            let r = rect_at(ctx, [5, 5, 8, 8]);
            ValidateRect(ctx, c, Ptr::new(0));
            InvalidateRect(ctx, c, Ptr::new(r), false);
            ctx.memory.write(STR + 0x800, [0u32; 16]);
            let hdc = BeginPaint(ctx, c, Ptr::new(STR + 0x800));
            assert_eq!(clip_box(ctx, hdc), [5, 5, 8, 8]);
            EndPaint(ctx, c, Ptr::new(STR + 0x800));

            let cache = class(ctx, b"cache_rgn\0", 0, 0x80);
            let w1 = create(ctx, cache);
            // (The region is in screen coordinates: Wine's test maps the client rectangle
            // with MapWindowPoints(hwnd, 0).)
            let (ox, oy) = super::wnd::client_offset(w1.to_raw()).unwrap();
            let rgn = gdi32::CreateRectRgn(ctx, ox, oy, ox + 5, oy + 5);
            let hdc = GetDCEx(ctx, w1, rgn.to_raw(), DCX_CACHE | DCX_INTERSECTRGN);
            assert_eq!(clip_box(ctx, hdc), [0, 0, 5, 5]);
            DestroyWindow(ctx, w1);
            let w2 = create(ctx, cache);
            let hdc = GetDC(ctx, w2);
            let c2 = super::client_rect_of(w2);
            assert_eq!(clip_box(ctx, hdc), [c2.left, c2.top, c2.right, c2.bottom]);
        },
    );
}

/// ScrollWindowEx moves the client area's pixels by (dx, dy) (MSDN ScrollWindowEx: "scrolls the
/// contents of the specified window's client area"; Wine dlls/win32u/dce.c NtUserScrollWindowEx
/// through NtUserScrollDC's BitBlt), and what the scroll uncovers keeps its old pixels when
/// neither SW_INVALIDATE nor SW_ERASE is given. The host window has pixels (a popup made visible).
#[test]
fn scroll_window_ex_moves_pixels() {
    in_own_process(
        concat!(module_path!(), "::scroll_window_ex_moves_pixels"),
        || {
            const WS_POPUP_VISIBLE: u32 = 0x9000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            let cls = class(ctx, b"scroll_px\0", 0, 0);
            let hwnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP_VISIBLE,
                0,
                0,
                CW::from_abi(16),
                CW::from_abi(16),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!hwnd.is_null() && state().window.borrow().is_some());
            let red = gdi32::COLORREF::from_rgb(0xff, 0, 0);
            let blue = gdi32::COLORREF::from_rgb(0, 0, 0xff);
            let hdc = GetDC(ctx, hwnd);
            gdi32::SetPixel(ctx, hdc, 2, 2, red);
            gdi32::SetPixel(ctx, hdc, 7, 9, blue);
            let uncovered = gdi32::GetPixel(ctx, hdc, 1, 0);
            ReleaseDC(ctx, hwnd, hdc);

            ScrollWindowEx(ctx, hwnd, 3, 1, Ptr::new(0), Ptr::new(0), 0, Ptr::new(0), 0);

            let hdc = GetDC(ctx, hwnd);
            assert_eq!(gdi32::GetPixel(ctx, hdc, 5, 3), red.as_win32());
            assert_eq!(gdi32::GetPixel(ctx, hdc, 10, 10), blue.as_win32());
            // Uncovered (left column and top row): not repainted, the old pixels stay.
            assert_eq!(gdi32::GetPixel(ctx, hdc, 2, 2), red.as_win32());
            assert_eq!(gdi32::GetPixel(ctx, hdc, 1, 0), uncovered);
            ReleaseDC(ctx, hwnd, hdc);
        },
    );
}
