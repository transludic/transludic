//! user32's MFC-support functions (mfc.rs), flagged by the strict import gate for Hitman: Blood
//! Money's encvag.dll. Expected values from Wine (dlls/win32u/scroll.c, window.c; dlls/user32
//! menu.c, dde_misc.c), cited per check.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

fn window(ctx: &mut Context) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, STR, b"mfc\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        0x8000_0000,
        0,
        0,
        CW::from_abi(32),
        CW::from_abi(32),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// Wine: dlls/win32u/scroll.c: a scroll bar starts at 0..100, page 0, pos 0; SetScrollPos
/// returns the previous position and clamps the new one; SetScrollInfo's page makes the top
/// position max - (page - 1). Begin/Defer/EndDeferWindowPos move the window (window.c);
/// GetMenuCheckMarkDimensions is MAKELONG(SM_CXMENUCHECK, SM_CYMENUCHECK); the DDE words of an
/// unpacked lParam (dde_misc.c). The rest are faked and logged.
#[test]
fn scroll_defer_dde_as_wine() {
    in_own_process(
        concat!(module_path!(), "::scroll_defer_dde_as_wine"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            let h = window(ctx);
            const SB_VERT: i32 = 1;
            assert_eq!(GetScrollPos(ctx, h, SB_VERT), 0);
            assert_eq!(SetScrollPos(ctx, h, SB_VERT, 150, false), 0);
            assert_eq!(GetScrollPos(ctx, h, SB_VERT), 100, "clamped to the range");
            assert!(SetScrollRange(ctx, h, SB_VERT, 0, 50, false));
            assert_eq!(GetScrollPos(ctx, h, SB_VERT), 50);
            let si = STR + 0x200;
            ctx.memory
                .write::<[i32; 7]>(si, [28, 2 | 4, 0, 0, 11, 1000, 0]); // SIF_PAGE | SIF_POS
            assert_eq!(SetScrollInfo(ctx, h, SB_VERT, si, false), 40);
            assert_eq!(GetScrollPos(ctx, HWND::from_raw(0x7777), SB_VERT), 0);
            assert!(ShowScrollBar(ctx, h, SB_VERT, true));
            assert!(ScrollWindow(ctx, h, 0, 4, Ptr::new(0), Ptr::new(0)));

            let dwp = BeginDeferWindowPos(ctx, 1);
            assert_ne!(dwp, 0);
            assert_eq!(BeginDeferWindowPos(ctx, -1), 0);
            const SWP_NOSIZE: u32 = 1;
            const SWP_NOZORDER: u32 = 4;
            assert_eq!(
                DeferWindowPos(ctx, dwp, h, 0, 5, 6, 0, 0, SWP_NOSIZE | SWP_NOZORDER),
                dwp
            );
            assert!(EndDeferWindowPos(ctx, dwp));
            let r = STR + 0x300;
            assert!(GetWindowRect(ctx, h, Ptr::new(r)));
            assert_eq!(ctx.memory.read::<[i32; 2]>(r), [5, 6]);
            assert_eq!(
                DeferWindowPos(ctx, dwp, HWND::from_raw(0x7777), 0, 0, 0, 0, 0, 0),
                0
            );

            assert_eq!(GetMenuCheckMarkDimensions(ctx), 13 | 13 << 16);
            let (lo, hi) = (STR + 0x400, STR + 0x404);
            assert!(UnpackDDElParam(ctx, 0x3e0, 0x0002_0001, lo, hi)); // WM_DDE_INITIATE
            assert_eq!(ctx.memory.read::<[u32; 2]>(lo), [1, 2]);
            assert!(!UnpackDDElParam(ctx, 0x3e4, 0x0002_0001, lo, hi)); // WM_DDE_ACK: packed
            assert_eq!(ReuseDDElParam(ctx, 0, 0x3e0, 0x3e6, 3, 4), 0x0004_0003);

            assert!(GetNextDlgTabItem(ctx, h, HWND::null(), false).is_null());
            assert!(!GrayStringA(ctx, 0, 0, 0, 0, 0, 0, 0, 0, 0));
            assert!(ShowOwnedPopups(ctx, h, true));
        },
    );
}
