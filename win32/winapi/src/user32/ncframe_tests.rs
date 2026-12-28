//! The non-client frame (issue 1337): AdjustWindowRect(Ex), GetClientRect, DefWindowProc's
//! WM_NCCALCSIZE and the host canvas. Expected values: Wine's conformance tests
//! (dlls/user32/tests/win.c test_nonclient_area and its wine_AdjustWindowRectEx, ported below
//! with attribution) and Wine's implementation where no test covers a case
//! (dlls/win32u/window.c calc_ncsize for when the client area is recomputed). Each test runs in
//! a process of its own (user32's state is the process's).
// Test code ported from Wine (dlls/user32/tests/win.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_DLGFRAME: u32 = 0x0040_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_EX_DLGMODALFRAME: u32 = 0x1;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const WS_EX_CLIENTEDGE: u32 = 0x200;
const WS_EX_STATICEDGE: u32 = 0x2_0000;
const WM_SIZE: u32 = 0x0005;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCCALCSIZE: u32 = 0x0083;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_FRAMECHANGED: u32 = 0x20;

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const R: u32 = 0x1_0a00;

/// SPI_GETNONCLIENTMETRICS as Windows 2000 (whose GetSystemMetrics table user32 has) reports
/// it: iBorderWidth 1, iCaptionHeight 18, iSmCaptionHeight 15, iMenuHeight 18. Constants.
const BORDER_WIDTH: i32 = 1;
const CAPTION_HEIGHT: i32 = 18;
const SM_CAPTION_HEIGHT: i32 = 15;
const MENU_HEIGHT: i32 = 18;
const CXEDGE: i32 = 2;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn register(ctx: &mut Context, name: &str) {
    let name = cstr(ctx, STR + 0x400, name);
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 8, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
}

fn create(ctx: &mut Context, ex_style: u32, style: u32, rect: [i32; 4], parent: u32) -> u32 {
    let class = cstr(ctx, STR + 0x500, "NcFrameTest");
    let [x, y, w, h] = rect;
    CreateWindowExA(
        ctx,
        ex_style,
        Ptr::new(class),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        HWND::from_raw(parent),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

/// Wine: dlls/user32/tests/win.c wine_AdjustWindowRectEx (without its scroll bars, which
/// AdjustWindowRectEx doesn't add: win.c FixedAdjustWindowRectEx).
fn wine_adjust(rect: [i32; 4], style: u32, menu: bool, ex_style: u32) -> [i32; 4] {
    let [mut l, mut t, mut r, mut b] = rect;
    let mut adjust = 0;
    if ex_style & (WS_EX_STATICEDGE | WS_EX_DLGMODALFRAME) == WS_EX_STATICEDGE {
        adjust = 1;
    } else if ex_style & WS_EX_DLGMODALFRAME != 0 || style & (WS_THICKFRAME | WS_DLGFRAME) != 0 {
        adjust = 2;
    }
    if style & WS_THICKFRAME != 0 {
        adjust += BORDER_WIDTH;
    }
    if style & (WS_BORDER | WS_DLGFRAME) != 0 || ex_style & WS_EX_DLGMODALFRAME != 0 {
        adjust += 1;
    }
    (l, t, r, b) = (l - adjust, t - adjust, r + adjust, b + adjust);
    if style & WS_CAPTION == WS_CAPTION {
        t -= if ex_style & WS_EX_TOOLWINDOW != 0 {
            SM_CAPTION_HEIGHT + 1
        } else {
            CAPTION_HEIGHT + 1
        };
    }
    if menu {
        t -= MENU_HEIGHT + 1;
    }
    if ex_style & WS_EX_CLIENTEDGE != 0 {
        (l, t, r, b) = (l - CXEDGE, t - CXEDGE, r + CXEDGE, b + CXEDGE);
    }
    [l, t, r, b]
}

const STYLES: [u32; 9] = [
    0,
    WS_POPUP,
    WS_POPUP | WS_BORDER,
    WS_POPUP | WS_THICKFRAME,
    WS_POPUP | WS_DLGFRAME,
    WS_CAPTION,
    WS_CAPTION | WS_SYSMENU,
    WS_OVERLAPPEDWINDOW,
    WS_CHILD | WS_BORDER,
];
const EX_STYLES: [u32; 6] = [
    0,
    WS_EX_DLGMODALFRAME,
    WS_EX_TOOLWINDOW,
    WS_EX_CLIENTEDGE,
    WS_EX_STATICEDGE,
    WS_EX_STATICEDGE | WS_EX_DLGMODALFRAME,
];

fn adjust_ex(ctx: &mut Context, rect: [i32; 4], style: u32, menu: bool, ex: u32) -> [i32; 4] {
    ctx.memory.write(R, rect);
    assert!(AdjustWindowRectEx(ctx, R, style, menu, ex));
    ctx.memory.read::<[i32; 4]>(R)
}

/// win.c test_nonclient_area: AdjustWindowRectEx is Wine's algorithm, for each frame style,
/// extended style and menu; AdjustWindowRect is AdjustWindowRectEx with no extended style.
#[test]
fn adjust_window_rect_is_wines_algorithm() {
    in_own_process(
        concat!(module_path!(), "::adjust_window_rect_is_wines_algorithm"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let rect = [10, 20, 260, 170];
            for style in STYLES {
                for ex in EX_STYLES {
                    for menu in [false, true] {
                        assert_eq!(
                            adjust_ex(ctx, rect, style, menu, ex),
                            wine_adjust(rect, style, menu, ex),
                            "style {style:#x} ex {ex:#x} menu {menu}"
                        );
                    }
                }
                for menu in [false, true] {
                    ctx.memory.write(R, rect);
                    assert!(AdjustWindowRect(ctx, R, style, menu));
                    assert_eq!(
                        ctx.memory.read::<[i32; 4]>(R),
                        wine_adjust(rect, style, menu, 0)
                    );
                }
            }
            // A 640x480 client area of WS_OVERLAPPEDWINDOW: a 648x507 window.
            assert_eq!(
                adjust_ex(ctx, [0, 0, 640, 480], WS_OVERLAPPEDWINDOW, false, 0),
                [-4, -23, 644, 484]
            );
            // A popup has no frame.
            assert_eq!(
                adjust_ex(ctx, [0, 0, 640, 480], WS_POPUP, false, 0),
                [0, 0, 640, 480]
            );
        },
    );
}

/// The window's rect less its frame: what GetClientRect reports (win.c test_nonclient_area's
/// "window rect does not match"), in client coordinates.
fn expected_client(window: [i32; 4], style: u32, ex: u32) -> [i32; 4] {
    let frame = wine_adjust([0, 0, 0, 0], style, false, ex);
    let w = (window[2] - window[0]) - (frame[2] - frame[0]);
    let h = (window[3] - window[1]) - (frame[3] - frame[1]);
    [0, 0, w.max(0), h.max(0)]
}

/// win.c test_nonclient_area: GetClientRect is the window rect less the frame
/// AdjustWindowRectEx adds; DefWindowProc's WM_NCCALCSIZE (wParam FALSE) turns the window rect
/// into the client rect and returns 0, the synthetic 250x150 one too; a NULL rect returns 0.
#[test]
fn client_rect_and_nccalcsize_follow_the_frame() {
    in_own_process(
        concat!(
            module_path!(),
            "::client_rect_and_nccalcsize_follow_the_frame"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let parent = create(ctx, 0, WS_POPUP, [0, 0, 400, 400], 0);
            for style in STYLES {
                for ex in [0, WS_EX_TOOLWINDOW, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME] {
                    let p = if style & WS_CHILD != 0 { parent } else { 0 };
                    let h = create(ctx, ex, style, [10, 20, 200, 150], p);
                    assert_ne!(h, 0);
                    let hwnd = HWND::from_raw(h);
                    // The window's own styles, as win.c test_nonclient_area reads them: a
                    // top-level window's have the WS_CAPTION and WS_EX_WINDOWEDGE CreateWindowEx
                    // adds (issue 1448).
                    let (style, ex) = (
                        GetWindowLongA(ctx, hwnd, -16),
                        GetWindowLongA(ctx, hwnd, -20),
                    );
                    assert!(GetWindowRect(ctx, hwnd, Ptr::new(R)));
                    let window = ctx.memory.read::<[i32; 4]>(R);
                    assert!(GetClientRect(ctx, hwnd, Ptr::new(R)));
                    assert_eq!(
                        ctx.memory.read::<[i32; 4]>(R),
                        expected_client(window, style, ex),
                        "style {style:#x} ex {ex:#x}"
                    );
                    // WM_NCCALCSIZE on the window rect: the client rect, at the window's place.
                    let frame = wine_adjust([0, 0, 0, 0], style, false, ex);
                    ctx.memory.write(R, window);
                    assert_eq!(DefWindowProcA(ctx, hwnd, Err(WM_NCCALCSIZE), 0, R), 0);
                    assert_eq!(
                        ctx.memory.read::<[i32; 4]>(R),
                        [
                            window[0] - frame[0],
                            window[1] - frame[1],
                            window[2] - frame[2],
                            window[3] - frame[3]
                        ],
                        "style {style:#x} ex {ex:#x}"
                    );
                    // The synthetic data: a 250x150 client area's window.
                    let synth = wine_adjust([0, 0, 250, 150], style, false, ex);
                    ctx.memory.write(R, synth);
                    assert_eq!(DefWindowProcA(ctx, hwnd, Err(WM_NCCALCSIZE), 0, R), 0);
                    assert_eq!(ctx.memory.read::<[i32; 4]>(R), [0, 0, 250, 150]);
                    // NULL rectangle shouldn't crash.
                    assert_eq!(DefWindowProcA(ctx, hwnd, Err(WM_NCCALCSIZE), 0, 0), 0);
                }
            }
        },
    );
}

/// Wine: dlls/win32u/window.c create_window sends WM_SIZE with the client area's size; the
/// first top-level window is the host's canvas, which is that client area too.
#[test]
fn creation_reports_the_client_size() {
    in_own_process(
        concat!(module_path!(), "::creation_reports_the_client_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(
                ctx,
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [0, 0, 648, 507],
                0,
            );
            let size = calls
                .borrow()
                .iter()
                .find(|c| c[0] == h && c[1] == WM_SIZE)
                .map(|c| c[3]);
            assert_eq!(size, Some(480 << 16 | 640));
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            // MoveWindow to another size: the canvas follows the client area.
            assert!(MoveWindow(ctx, HWND::from_raw(h), 0, 0, 808, 627, false));
            assert_eq!(crate::user32::host_window_size(), Some((800, 600)));
        },
    );
}

/// Wine: dlls/win32u/window.c calc_ncsize: the client area is recomputed (WM_NCCALCSIZE) only
/// by a SetWindowPos that sizes the window or has SWP_FRAMECHANGED, so a style change alone
/// (SetWindowLong(GWL_STYLE)) keeps the client rect, and a move keeps it too.
#[test]
fn style_change_waits_for_framechanged() {
    in_own_process(
        concat!(module_path!(), "::style_change_waits_for_framechanged"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(ctx, 0, WS_POPUP, [0, 0, 320, 240], 0);
            let hwnd = HWND::from_raw(h);
            let client = |ctx: &mut Context| {
                assert!(GetClientRect(ctx, hwnd, Ptr::new(R)));
                ctx.memory.read::<[i32; 4]>(R)
            };
            assert_eq!(client(ctx), [0, 0, 320, 240]);
            SetWindowLongA(ctx, hwnd, -16, WS_CAPTION | WS_VISIBLE);
            assert_eq!(client(ctx), [0, 0, 320, 240]);
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                5,
                5,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER
            ));
            assert_eq!(client(ctx), [0, 0, 320, 240]);
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED
            ));
            assert_eq!(client(ctx), [0, 0, 314, 215]);
            // A size change recomputes it as well.
            SetWindowLongA(ctx, hwnd, -16, WS_POPUP | WS_VISIBLE);
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 300, 200, SWP_NOZORDER));
            assert_eq!(client(ctx), [0, 0, 300, 200]);
        },
    );
}

/// While a display mode's canvas is up (a DirectDraw mode or primary), the host canvas stays the
/// window's size, not its client area (faked, differs: the hosted canvas shows the game's
/// surface); GetClientRect still reports the client area. Once the mode is restored the canvas
/// follows the client area again.
#[test]
fn mode_canvas_keeps_the_window_size() {
    in_own_process(
        concat!(module_path!(), "::mode_canvas_keeps_the_window_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(ctx, 0, WS_CAPTION | WS_VISIBLE, [0, 0, 320, 240], 0);
            let hwnd = HWND::from_raw(h);
            assert_eq!(crate::user32::host_window_size(), Some((314, 215)));
            crate::user32::resize_host_window(ctx, 640, 480);
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 640, 480, SWP_NOZORDER));
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            assert!(GetClientRect(ctx, hwnd, Ptr::new(R)));
            assert_eq!(ctx.memory.read::<RECT>(R), RECT::from_size(634, 455));
            // The mode restored: the canvas is the client area again at the next sizing.
            crate::user32::set_mode(None);
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 646, 505, SWP_NOZORDER));
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
        },
    );
}

fn window_rect(ctx: &mut Context, h: u32) -> [i32; 4] {
    assert!(GetWindowRect(ctx, HWND::from_raw(h), Ptr::new(R)));
    ctx.memory.read::<[i32; 4]>(R)
}

fn client_rect(ctx: &mut Context, h: u32) -> [i32; 4] {
    assert!(GetClientRect(ctx, HWND::from_raw(h), Ptr::new(R)));
    ctx.memory.read::<[i32; 4]>(R)
}

/// Review r1 (1): a move-only SetWindowPos (SWP_NOSIZE) of the framed host window keeps the
/// window's size (Wine: dlls/win32u/window.c NtUserSetWindowPos: SWP_NOSIZE keeps the old
/// rect's size), so its rect keeps the frame, and the client area and canvas keep theirs, with
/// SWP_FRAMECHANGED (a recalc) too, move after move.
#[test]
fn move_only_keeps_the_window_size() {
    in_own_process(
        concat!(module_path!(), "::move_only_keeps_the_window_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(
                ctx,
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [0, 0, 648, 507],
                0,
            );
            let hwnd = HWND::from_raw(h);
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                10,
                20,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER
            ));
            assert_eq!(window_rect(ctx, h), [10, 20, 658, 527]);
            assert_eq!(client_rect(ctx, h), [0, 0, 640, 480]);
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            for (x, y) in [(30, 40), (50, 60)] {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
                assert!(SetWindowPos(ctx, hwnd, 0, x, y, 0, 0, flags));
                assert_eq!(window_rect(ctx, h), [x, y, x + 648, y + 507]);
                assert_eq!(client_rect(ctx, h), [0, 0, 640, 480]);
                assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            }
        },
    );
}

/// Review r1 (2): the legacy RegisterClass host (no class windows: Red Alert, StarCraft) has no
/// frame (its client area is the whole window, as before issue 1337), so AdjustWindowRect(Ex)
/// leaves the rect unchanged there (faked, differs: Wine grows it): a 640x480 client asked for
/// is a 640x480 window, canvas and GetClientRect.
#[test]
fn legacy_host_has_no_frame() {
    in_own_process(
        concat!(module_path!(), "::legacy_host_has_no_frame"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let name = cstr(ctx, STR + 0x400, "Legacy");
            let wc: [u32; 10] = [0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name];
            ctx.memory.write(WCX, wc);
            RegisterClassA(ctx, Ptr::new(WCX));
            ctx.memory.write(R, [0i32, 0, 640, 480]);
            assert!(AdjustWindowRect(ctx, R, WS_OVERLAPPEDWINDOW, false));
            assert_eq!(ctx.memory.read::<[i32; 4]>(R), [0, 0, 640, 480]);
            assert!(AdjustWindowRectEx(
                ctx,
                R,
                WS_OVERLAPPEDWINDOW,
                false,
                WS_EX_CLIENTEDGE
            ));
            assert_eq!(ctx.memory.read::<[i32; 4]>(R), [0, 0, 640, 480]);
            let h = CreateWindowExA(
                ctx,
                0,
                Ptr::new(name),
                Ptr::new(0),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                CW::from_abi(640),
                CW::from_abi(480),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            )
            .to_raw();
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            assert_eq!(client_rect(ctx, h), [0, 0, 640, 480]);
            // Still unchanged once the legacy host is up.
            ctx.memory.write(R, [0i32, 0, 320, 240]);
            assert!(AdjustWindowRect(ctx, R, WS_OVERLAPPEDWINDOW, true));
            assert_eq!(ctx.memory.read::<[i32; 4]>(R), [0, 0, 320, 240]);
        },
    );
}

/// Review r1 (3): exclusive DirectDraw on a captioned host window: the window covers the mode
/// (Wine's ddraw1.c test_coop_level_mode_set: the window rect is the mode's; the client rect
/// isn't, ddraw1.c:2718), and the canvas shows the mode, the screen (not the client area, the
/// mode less the frame), before and after the primary is made.
#[test]
fn exclusive_ddraw_canvas_is_the_mode() {
    in_own_process(
        concat!(module_path!(), "::exclusive_ddraw_canvas_is_the_mode"),
        || {
            use crate::ddraw::{DD, IDirectDraw, IDirectDrawSurface};
            const OUT: u32 = 0x2010;
            const DESC: u32 = 0x2100;
            let mut ctx = context();
            let ctx = &mut ctx;
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
            }
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(
                ctx,
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [0, 0, 100, 100],
                0,
            );
            // 100 wide is grown to SM_CXMINTRACK, 112, at creation (issue 1447; Wine:
            // dlls/win32u/window.c NtUserCreateWindowEx keeps cx within get_min_max_info's
            // track sizes): a 104x73 client area.
            assert_eq!(crate::user32::host_window_size(), Some((104, 73)));
            let (mw, mh, _) = crate::user32::registry_mode();
            assert_eq!(crate::ddraw::DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, h, 0x11), DD::OK);
            assert_eq!(window_rect(ctx, h), [0, 0, mw as i32, mh as i32]);
            assert_eq!(client_rect(ctx, h), [0, 0, mw as i32 - 8, mh as i32 - 27]);
            assert_eq!(crate::user32::host_window_size(), Some((mw, mh)));
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<[u32; 2]>(DESC, [108, 0x1]); // dwSize, DDSD_CAPS
            ctx.memory.write::<u32>(DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            assert_eq!(crate::user32::host_window_size(), Some((mw, mh)));
        },
    );
}

/// Review r1 (3): a display mode the canvas already has still pins it (Direct3D's
/// SetDisplayMode through resize_host_window): a later frame change keeps the canvas the
/// window's size.
#[test]
fn unchanged_mode_size_still_pins_the_canvas() {
    in_own_process(
        concat!(
            module_path!(),
            "::unchanged_mode_size_still_pins_the_canvas"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(ctx, 0, WS_POPUP | WS_VISIBLE, [0, 0, 640, 480], 0);
            let hwnd = HWND::from_raw(h);
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
            crate::user32::resize_host_window(ctx, 640, 480);
            SetWindowLongA(ctx, hwnd, -16, WS_CAPTION | WS_VISIBLE);
            let flags = SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED;
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 0, 0, flags));
            assert_eq!(client_rect(ctx, h), [0, 0, 634, 455]);
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
        },
    );
}

/// Review r1 (4): ShowWindow's minimize and restore recompute the client area (Wine:
/// dlls/win32u/window.c NtUserMinMaximize -> set_window_pos with SWP_FRAMECHANGED): a restored
/// window has its client area back, and the canvas with it. A size asked for while minimized
/// is not the restored one (recorded: "top minimized setwindowpos" and the restore after it,
/// testdata/user32_64_windows.wine.txt).
#[test]
fn restore_recomputes_the_client_area() {
    in_own_process(
        concat!(module_path!(), "::restore_recomputes_the_client_area"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(
                ctx,
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [0, 0, 648, 507],
                0,
            );
            let hwnd = HWND::from_raw(h);
            ShowWindow(ctx, hwnd, 6); // SW_MINIMIZE
            assert_eq!(client_rect(ctx, h), [0, 0, 0, 0]);
            let flags = SWP_NOMOVE | SWP_NOZORDER;
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 808, 627, flags));
            ShowWindow(ctx, hwnd, 9); // SW_RESTORE
            assert_eq!(client_rect(ctx, h), [0, 0, 640, 480]);
            assert_eq!(crate::user32::host_window_size(), Some((640, 480)));
        },
    );
}

/// ClientToScreen and ScreenToClient of a framed window are each other's inverse.
#[test]
fn client_to_screen_round_trip() {
    in_own_process(
        concat!(module_path!(), "::client_to_screen_round_trip"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let top = create(ctx, 0, WS_OVERLAPPEDWINDOW, [30, 40, 300, 200], 0);
            let child = create(ctx, 0, WS_CHILD | WS_BORDER, [7, 9, 100, 80], top);
            for h in [top, child] {
                ctx.memory.write(R, [17i32, 23]);
                assert!(ClientToScreen(ctx, HWND::from_raw(h), R));
                assert!(ScreenToClient(ctx, HWND::from_raw(h), R));
                assert_eq!(ctx.memory.read::<[i32; 2]>(R), [17, 23]);
            }
        },
    );
}

/// Smoke (dxt, after review r2): Deus Ex validated its client rect each WM_PAINT while the
/// update region was kept in window-rect size, so a hole was left, never emptied, and WM_PAINT
/// repeated forever. Wine: dlls/win32u/dce.c NtUserRedrawWindow / server/window.c
/// redraw_window: the update region of the client is in client coordinates, clipped to the
/// client area; the frame is non-client (WM_NCPAINT), so validating the client rect empties it.
#[test]
fn update_region_is_the_client_area() {
    in_own_process(
        concat!(module_path!(), "::update_region_is_the_client_area"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "NcFrameTest");
            let h = create(
                ctx,
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [0, 0, 648, 507],
                0,
            );
            let hwnd = HWND::from_raw(h);
            let client = client_rect(ctx, h);
            assert_eq!(client, [0, 0, 640, 480]);
            assert!(InvalidateRect(ctx, hwnd, Ptr::new(0), false));
            assert!(GetUpdateRect(ctx, hwnd, Ptr::new(R), false));
            assert_eq!(ctx.memory.read::<[i32; 4]>(R), client);
            ctx.memory.write::<[i32; 4]>(R, client);
            assert!(ValidateRect(ctx, hwnd, Ptr::new(R)));
            assert!(
                !GetUpdateRect(ctx, hwnd, Ptr::new(0), false),
                "validating the client rect leaves no update region"
            );
        },
    );
}
