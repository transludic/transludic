//! A window DC's right-to-left layout: the mirror width is the whole client area's, whatever
//! part of it the DCE shows. Expected values from Wine's implementation: dlls/win32u/dc.c
//! construct_window_to_viewport (x' = vis_rect.right - vis_rect.left - 1 - x) with the DC's
//! vis_rect set by dlls/win32u/dce.c update_visible_region (set_visible_region's win_rect: the
//! whole client rectangle; BeginPaint's update area only cuts the visible region).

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
const PT: u32 = 0x1_0c00;
const WS_OVERLAPPED_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x81;
const CS_OWNDC: u32 = 0x20;
const LAYOUT_RTL: u32 = 1;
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

fn class(ctx: &mut Context, name: &[u8], style: u32) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, STR, name);
    let wcx: [u32; 12] = [48, style, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    STR
}

fn client_width(ctx: &mut Context, hwnd: HWND) -> i32 {
    assert!(GetClientRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    let [l, _, r, _] = ctx.memory.read::<[i32; 4]>(RC);
    r - l
}

fn lp_to_dp(ctx: &mut Context, hdc: HDC, x: i32) -> i32 {
    ctx.memory.write::<[i32; 2]>(PT, [x, 0]);
    assert!(gdi32::LPtoDP(ctx, hdc, PT, 1));
    ctx.memory.read::<[i32; 2]>(PT)[0]
}

/// BeginPaint over x 50..60 of the client, then SetLayout(LAYOUT_RTL): logical x 0 is the
/// client's last column, not the update box's.
#[test]
fn begin_paint_rtl_mirrors_across_the_client() {
    in_own_process(
        concat!(
            module_path!(),
            "::begin_paint_rtl_mirrors_across_the_client"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"rtl_owndc\0", CS_OWNDC);
            let hwnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(own),
                Ptr::new(0),
                WS_OVERLAPPED_VISIBLE,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(100),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let w = client_width(ctx, hwnd);
            assert!(w > 60, "client width {w}");
            RedrawWindow(ctx, hwnd, 0, 0, RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE);
            ctx.memory.write::<[i32; 4]>(RC, [50, 10, 60, 20]);
            RedrawWindow(ctx, hwnd, RC, 0, RDW_INVALIDATE);
            let hdc = BeginPaint(ctx, hwnd, Ptr::new(PS));
            assert!(!hdc.is_null());
            assert_eq!(gdi32::SetLayout(ctx, hdc, LAYOUT_RTL), 0);
            assert_eq!(lp_to_dp(ctx, hdc, 0), w - 1);
            assert_eq!(lp_to_dp(ctx, hdc, w - 1), 0);
            EndPaint(ctx, hwnd, Ptr::new(PS));
        },
    );
}

/// A 200-wide CS_OWNDC child under LAYOUT_RTL mirrors across its own client (logical 0 is
/// device 199), and after MoveWindow of the child alone to 100 wide, its DC (GetDC again)
/// mirrors across 100. Wine: dlls/win32u/dce.c update_visible_region sets the DC's vis_rect to
/// that window's client rectangle each time its DCE is dirty (a move or resize of the window
/// invalidates it: invalidate_dce), and dc.c construct_window_to_viewport mirrors across it.
#[test]
fn own_dc_child_rtl_follows_its_client() {
    in_own_process(
        concat!(module_path!(), "::own_dc_child_rtl_follows_its_client"),
        || {
            const WS_CHILD_VISIBLE: u32 = 0x5000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            let own = class(ctx, b"rtl_owndc_child\0", CS_OWNDC);
            let top = CreateWindowExA(
                ctx,
                0,
                Ptr::new(own),
                Ptr::new(0),
                WS_OVERLAPPED_VISIBLE,
                0,
                0,
                CW::from_abi(300),
                CW::from_abi(100),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let child = CreateWindowExA(
                ctx,
                0,
                Ptr::new(own),
                Ptr::new(0),
                WS_CHILD_VISIBLE,
                10,
                10,
                CW::from_abi(200),
                CW::from_abi(50),
                top,
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert_eq!(client_width(ctx, child), 200);
            let hdc = GetDC(ctx, child);
            assert!(!hdc.is_null());
            assert_eq!(gdi32::SetLayout(ctx, hdc, LAYOUT_RTL), 0);
            assert_eq!(lp_to_dp(ctx, hdc, 0), 199);
            ReleaseDC(ctx, child, hdc);

            assert!(MoveWindow(ctx, child, 10, 10, 100, 50, false));
            assert_eq!(client_width(ctx, child), 100);
            let again = GetDC(ctx, child);
            assert_eq!(again, hdc);
            assert_eq!(lp_to_dp(ctx, again, 0), 99);
            ReleaseDC(ctx, child, again);
        },
    );
}
