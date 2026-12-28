//! A window moved with the messages Windows sends (WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED,
//! and DefWindowProc's WM_MOVE and WM_SIZE), for the windows DirectDraw puts over the display
//! mode (ddmode: scratchpad ddc5/ddmode-design.md). A program's own SetWindowPos still sends
//! none of them (window.rs SetWindowPos).
// provenance-default: wine-informed (Wine cites per function)

use runtime::Context;

use crate::{RECT, user32::HWND};

const WM_MOVE: u32 = 0x0003;
const WM_SIZE: u32 = 0x0005;
const WM_WINDOWPOSCHANGING: u32 = 0x0046;
const WM_WINDOWPOSCHANGED: u32 = 0x0047;
pub const SWP_NOSIZE: u32 = 0x0001;
pub const SWP_NOMOVE: u32 = 0x0002;
pub const SWP_NOZORDER: u32 = 0x0004;
pub const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_FRAMECHANGED: u32 = 0x0020;
const SWP_NOCLIENTSIZE: u32 = 0x0800;
const SWP_NOCLIENTMOVE: u32 = 0x1000;
const SWP_STATECHANGED: u32 = 0x8000;
const SIZE_RESTORED: u32 = 0;
const SIZE_MINIMIZED: u32 = 1;
const SIZE_MAXIMIZED: u32 = 2;

/// A window's rect: a table window's, or the legacy host window's (its position and size).
pub fn window_rect(hwnd: u32) -> Option<RECT> {
    if let Some(r) = super::get_rect(HWND::from_raw(hwnd)) {
        return Some(r);
    }
    let st = super::lock();
    let w = st.window.as_ref()?;
    if w.hwnd.to_raw() != hwnd {
        return None;
    }
    let (cw, ch) = w.guest_size.unwrap_or((w.width, w.height));
    Some(RECT {
        left: w.x,
        top: w.y,
        right: w.x.wrapping_add(cw as i32),
        bottom: w.y.wrapping_add(ch as i32),
    })
}

thread_local! {
    static COVERING_MODE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether DirectDraw's exclusive window is being fit to the display mode (the
/// set_window_pos_notified calls: SetCooperativeLevel's, SetDisplayMode's and the restored
/// mode's): the host canvas then takes the window's size, the mode's, not its client area, as
/// the screen shows the primary there (window::canvas_size; review r1 (3)).
pub(crate) fn covering_mode() -> bool {
    COVERING_MODE.get()
}

/// SetWindowPos with its messages: WM_WINDOWPOSCHANGING (the procedure may change the WINDOWPOS
/// it points at; its position and size are used), the move, then WM_WINDOWPOSCHANGED (with
/// SWP_NOCLIENTMOVE/NOCLIENTSIZE when the position/size stayed, as DefWindowProc's WM_MOVE and
/// WM_SIZE read them). The WINDOWPOS lives on the guest stack; no user32 or host borrow is held
/// while a procedure runs, so it may call back into user32 or DirectDraw.
// Wine: dlls/win32u/window.c NtUserSetWindowPos -> set_window_pos: WM_WINDOWPOSCHANGING
// (SWP_NOSENDCHANGING not given), the move, WM_WINDOWPOSCHANGED.
#[allow(clippy::too_many_arguments)]
pub fn set_window_pos_notified(
    ctx: &mut Context,
    hwnd: u32,
    insert_after: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> bool {
    set_window_pos_messages(ctx, hwnd, insert_after, [x, y, cx, cy], flags, true)
}

/// set_window_pos_notified's messages and move; `covering`: DirectDraw's fit of its exclusive
/// window to the mode (covering_mode), else an ordinary SetWindowPos with its messages (e.g.
/// CreateWindowEx's maximize, wnd.rs maximize_created).
pub(crate) fn set_window_pos_messages(
    ctx: &mut Context,
    hwnd: u32,
    insert_after: u32,
    rect_args: [i32; 4],
    flags: u32,
    covering: bool,
) -> bool {
    window_pos_with_messages(ctx, hwnd, insert_after, rect_args, flags, covering, false).is_some()
}

/// ShowWindow's minimize, maximize or restore (issue 1644): set_window_pos_messages with the
/// WINDOWPOS flags Wine's show_window gives (SWP_STATECHANGED, SWP_SHOWWINDOW...), while
/// ShowWindow itself keeps showing the window: the move here doesn't show it. It activates it
/// between WM_WINDOWPOSCHANGING and WM_WINDOWPOSCHANGED unless the flags, as the procedure left
/// them, have SWP_NOACTIVATE (issue 1664). None: no such window; else whether the host window
/// was activated quietly (activate::activate_shown).
pub(crate) fn show_window_state_messages(
    ctx: &mut Context,
    hwnd: u32,
    rect: [i32; 4],
    flags: u32,
) -> Option<bool> {
    let rect = super::vulkan::state_rect(ctx, hwnd, rect);
    window_pos_with_messages(ctx, hwnd, 0, rect, flags, false, true)
}

/// The WINDOWPOS at `at`, as the seven dwords of a 32-bit program's (hwnd, hwndInsertAfter, x, y,
/// cx, cy, flags). A 64-bit program's is 40 bytes, its two handles 8 each, so x is at 16 and
/// flags at 32 (testdata/user32_64_layout.w64.wine.txt).
fn read_window_pos(ctx: &Context, at: u32) -> Option<[u32; 7]> {
    if ctx.cpu.long_mode() {
        let [hwnd, _, after, _, x, y, cx, cy, flags, _] =
            crate::Ptr::<[u32; 10]>::new(at).read(&ctx.memory)?;
        return Some([hwnd, after, x, y, cx, cy, flags]);
    }
    crate::Ptr::<[u32; 7]>::new(at).read(&ctx.memory)
}

/// Write `v` (as read_window_pos gives it) at `at` in the program's layout.
fn write_window_pos(ctx: &mut Context, at: u32, v: [u32; 7]) -> Option<()> {
    if !ctx.cpu.long_mode() {
        return crate::Ptr::<[u32; 7]>::new(at).write(&mut ctx.memory, v);
    }
    let [hwnd, after, x, y, cx, cy, flags] = v;
    let (hwnd, after) = (crate::guest::handle64(hwnd), crate::guest::handle64(after));
    let wide: [u32; 10] = [
        hwnd as u32,
        (hwnd >> 32) as u32,
        after as u32,
        (after >> 32) as u32,
        x,
        y,
        cx,
        cy,
        flags,
        0,
    ];
    crate::Ptr::<[u32; 10]>::new(at).write(&mut ctx.memory, wide)
}

fn window_pos_with_messages(
    ctx: &mut Context,
    hwnd: u32,
    insert_after: u32,
    [x, y, cx, cy]: [i32; 4],
    flags: u32,
    covering: bool,
    shown_by_caller: bool,
) -> Option<bool> {
    const SWP_SHOWWINDOW: u32 = 0x40;
    let old = window_rect(hwnd)?;
    let old_client = client_rect(hwnd).unwrap_or(old);
    let saved_esp = ctx.cpu.regs.esp;
    let wp = (saved_esp.wrapping_sub(0x40)) & !0xf;
    ctx.cpu.regs.esp = wp;
    // (The 0x40 bytes hold either layout.)
    write_window_pos(
        ctx,
        wp,
        [
            hwnd,
            insert_after,
            x as u32,
            y as u32,
            cx as u32,
            cy as u32,
            flags,
        ],
    );
    super::wnd::send_to_window(ctx, hwnd, WM_WINDOWPOSCHANGING, 0, wp);
    // (What the procedure left there; the call's own values if the stack can't be read.)
    let [_, after, nx, ny, ncx, ncy, nflags] = read_window_pos(ctx, wp).unwrap_or([
        hwnd,
        insert_after,
        x as u32,
        y as u32,
        cx as u32,
        cy as u32,
        flags,
    ]);
    let (nx, ny, ncx, ncy) = (nx as i32, ny as i32, ncx as i32, ncy as i32);
    let (px, py) = if nflags & SWP_NOMOVE != 0 {
        (old.left, old.top)
    } else {
        (nx, ny)
    };
    let (pw, ph) = if nflags & SWP_NOSIZE != 0 {
        rect_size(old)
    } else {
        (ncx, ncy)
    };
    let inner = if shown_by_caller {
        (nflags & !SWP_SHOWWINDOW) | SWP_NOACTIVATE
    } else {
        nflags
    };
    COVERING_MODE.set(covering);
    super::SetWindowPos(ctx, HWND::from_raw(hwnd), after, px, py, pw, ph, inner);
    COVERING_MODE.set(false);
    let now = window_rect(hwnd).unwrap_or(old);
    let client = client_rect(hwnd).unwrap_or(now);
    // Wine: dlls/win32u/window.c calc_ncsize: SWP_NOCLIENTMOVE/NOCLIENTSIZE unless the client
    // rect's origin/size changed; with neither a size nor SWP_FRAMECHANGED only a move's client
    // origin is compared (the client size stays). Issue 1645: the window rect was compared, so
    // a frame change (same window rect, new client rect) sent no WM_SIZE/WM_MOVE.
    let mut changed = nflags | SWP_NOCLIENTMOVE | SWP_NOCLIENTSIZE;
    let moved = (client.left, client.top) != (old_client.left, old_client.top);
    if nflags & (SWP_FRAMECHANGED | SWP_NOSIZE) != SWP_NOSIZE {
        if moved {
            changed &= !SWP_NOCLIENTMOVE;
        }
        if rect_size(client) != rect_size(old_client) {
            changed &= !SWP_NOCLIENTSIZE;
        }
    } else if nflags & SWP_NOMOVE == 0 && moved {
        changed &= !SWP_NOCLIENTMOVE;
    }
    // ShowWindow's move activates here, after the move and before WM_WINDOWPOSCHANGED (Wine:
    // dlls/win32u/window.c set_window_pos: set_foreground_window unless SWP_NOACTIVATE, a
    // child or a minimized window; issue 1664: ShowWindow activated after WM_SIZE).
    let activated = shown_by_caller
        && nflags & SWP_NOACTIVATE == 0
        && super::activate::activate_shown(ctx, hwnd, true);
    write_window_pos(
        ctx,
        wp,
        [
            hwnd,
            after,
            now.left as u32,
            now.top as u32,
            rect_size(now).0 as u32,
            rect_size(now).1 as u32,
            changed,
        ],
    );
    super::wnd::send_to_window(ctx, hwnd, WM_WINDOWPOSCHANGED, 0, wp);
    ctx.cpu.regs.esp = saved_esp;
    Some(activated)
}

/// DefWindowProc's WM_WINDOWPOSCHANGING: unless SWP_NOSIZE, a resizable (WS_THICKFRAME) or
/// overlapped window asks WM_GETMINMAXINFO (wnd::min_max_info) and its new size is held to
/// ptMaxTrackSize and, unless it's minimized, at least ptMinTrackSize (issue 1664). Wine:
/// dlls/win32u/defwnd.c handle_window_pos_changing.
pub fn window_pos_changing(ctx: &mut Context, hwnd: u32, winpos: u32) {
    const WS_THICKFRAME: u32 = 0x0004_0000;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_MINIMIZE: u32 = 0x2000_0000;
    let Some(v) = read_window_pos(ctx, winpos) else {
        crate::guest::bad_pointer("DefWindowProc(WM_WINDOWPOSCHANGING)", winpos);
        return;
    };
    if v[6] & SWP_NOSIZE != 0 {
        return;
    }
    // (The legacy host window has no window record and isn't held.)
    let Some(style) = super::wnd::with_window(HWND::from_raw(hwnd), |w| w.style) else {
        return;
    };
    if style & WS_THICKFRAME == 0 && style & (WS_POPUP | WS_CHILD) != 0 {
        return;
    }
    let [.., min_x, min_y, max_x, max_y] = super::wnd::min_max_info(ctx, hwnd);
    let (mut cx, mut cy) = ((v[4] as i32).min(max_x), (v[5] as i32).min(max_y));
    if style & WS_MINIMIZE == 0 {
        cx = cx.max(min_x);
        cy = cy.max(min_y);
    }
    // (Only cx and cy are stored: the handles stay as the program has them.)
    let size_at = winpos.wrapping_add(if ctx.cpu.long_mode() { 24 } else { 16 });
    let size = crate::Ptr::<[u32; 2]>::new(size_at);
    if size
        .write(&mut ctx.memory, [cx as u32, cy as u32])
        .is_none()
    {
        crate::guest::bad_pointer("DefWindowProc(WM_WINDOWPOSCHANGING)", winpos);
    }
}

/// DefWindowProc's WM_WINDOWPOSCHANGED: WM_MOVE unless SWP_NOCLIENTMOVE, WM_SIZE (the
/// state's SIZE_x, the client size) unless SWP_NOCLIENTSIZE, or on SWP_STATECHANGED. Wine: dlls/win32u/defwnd.c handle_window_pos_changed.
pub fn window_pos_changed(ctx: &mut Context, hwnd: u32, winpos: u32) {
    let Some(v) = read_window_pos(ctx, winpos) else {
        crate::guest::bad_pointer("DefWindowProc(WM_WINDOWPOSCHANGED)", winpos);
        return;
    };
    let Some(r) = window_rect(hwnd) else {
        return;
    };
    let flags = v[6];
    if flags & SWP_NOCLIENTMOVE == 0 {
        // The client area's origin in the parent's coordinates (Wine: handle_window_pos_changed's
        // get_client_rect_rel(COORDS_PARENT); issue 1646: the window's origin was sent); the
        // legacy host window's is its window rect's.
        let c = super::wnd::client_rect_in_parent(hwnd).unwrap_or(r);
        let l = ((c.top as u32) & 0xffff) << 16 | ((c.left as u32) & 0xffff);
        super::wnd::send_to_window(ctx, hwnd, WM_MOVE, 0, l);
    }
    // Also on a minimize/maximize/restore (SWP_STATECHANGED) that kept the size, with the
    // new state: SIZE_MINIMIZED (lParam 0), SIZE_MAXIMIZED or SIZE_RESTORED.
    if flags & SWP_NOCLIENTSIZE == 0 || flags & SWP_STATECHANGED != 0 {
        if super::IsIconic(ctx, HWND::from_raw(hwnd)) {
            super::wnd::send_to_window(ctx, hwnd, WM_SIZE, SIZE_MINIMIZED, 0);
        } else {
            let wp = if super::IsZoomed(ctx, HWND::from_raw(hwnd)) {
                SIZE_MAXIMIZED
            } else {
                SIZE_RESTORED
            };
            // The client area's size (the window less its frame; the legacy host's whole window).
            let (w, h) = super::wnd::client_size(hwnd).unwrap_or(rect_size(r));
            let (w, h) = (w as u32, h as u32);
            super::wnd::send_to_window(ctx, hwnd, WM_SIZE, wp, (h & 0xffff) << 16 | (w & 0xffff));
        }
    }
}

/// A window's client rect in its parent's coordinates (None: not a table window; the legacy
/// host window's is its window rect).
fn client_rect(hwnd: u32) -> Option<RECT> {
    super::wnd::client_rect_in_parent(hwnd)
}

/// A rectangle's width and height (wrapping, as Win32's LONG arithmetic on a bad rectangle).
fn rect_size(r: crate::RECT) -> (i32, i32) {
    (r.right.wrapping_sub(r.left), r.bottom.wrapping_sub(r.top))
}
