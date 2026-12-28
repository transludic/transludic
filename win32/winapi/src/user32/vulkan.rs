//! The window side of Vulkan (deusex-web plans/VULKAN.md 4): which programs it concerns, the native
//! window for a surface, and what a program's window does when the user sizes or minimizes the
//! host's. All of it only in a program that loaded vulkan-1; others get none of these messages.
// provenance-default: clean (Microsoft: WM_SIZE, "DPI awareness"; the Vulkan specification)

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use runtime::Context;

use super::{HWND, lock};

/// WM_SIZE's wParam, and what a host size marker holds.
pub(super) const RESTORED: u32 = 0;
pub(super) const MINIMIZED: u32 = 1;
pub(super) const MAXIMIZED: u32 = 2;
/// Only a new size.
pub(super) const SIZED: u32 = 3;

/// The program loaded vulkan-1.
pub fn uses_vulkan() -> bool {
    #[cfg(not(target_family = "wasm"))]
    return host::uses_vulkan();
    #[cfg(target_family = "wasm")]
    false
}

/// vulkan-1 is being loaded: with the program, or by LoadLibrary.
#[cfg(not(target_family = "wasm"))]
pub fn vulkan_loaded(ctx: &Context) {
    super::declared_dpi_awareness(ctx);
    if ctx.thread_id == super::message::MAIN_THREAD_ID {
        // SDL has to be up to know the display, whose size the program may ask for next.
        host::host();
    } else {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "vulkan-1 loaded on a thread that isn't the first: the screen's size and DPI are the ones of a program without it until that thread looks for messages"
        );
    }
    host::use_vulkan();
    super::dpi::apply_dpi_units();
}

/// A surface's native window, and what to `release` when the surface is destroyed. The error is
/// what to say in the log.
#[cfg(not(target_family = "wasm"))]
pub fn vulkan_window(hwnd: HWND) -> Result<(host::NativeWindow, host::VulkanWindow), String> {
    // SDL's thread may be waiting for this one, so not for ever.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(2);
    let raw = hwnd.to_raw();
    let window = {
        let st = lock();
        let host = st.window.as_ref().filter(|w| w.hwnd == hwnd);
        host.map(|w| w.host.vulkan())
    };
    let Some(window) = window else {
        return Err(format!("window {raw:#x} isn't the one the host shows"));
    };
    // (Without user32's lock: SDL's thread may be in user32.)
    let native = crate::gil::blocking(|| window.acquire(WAIT)).map_err(|e| {
        use host::NoNative::*;
        match e {
            Headless => format!("window {raw:#x}: no display (THESEUS_HEADLESS)"),
            Busy => format!(
                "window {raw:#x} has a 2D picture, and SDL's thread didn't take it down in {WAIT:?}"
            ),
            Driver => format!("window {raw:#x}: Vulkan has no surface for SDL's video driver"),
        }
    })?;
    Ok((native, window))
}

/// The client size of `hwnd`, its surface's smallest, largest and current extent (the
/// specification, VkSurfaceCapabilitiesKHR: on Win32 all three are the window's size): empty while
/// it is minimized. None: the window is gone, which is VK_ERROR_SURFACE_LOST_KHR.
// Mesa: src/vulkan/wsi/wsi_common_win32.cpp wsi_win32_surface_get_capabilities (the lost surface).
pub fn vulkan_extent(hwnd: HWND) -> Option<(u32, u32)> {
    const WS_MINIMIZE: u32 = 0x2000_0000;
    // (The host's window outlives the program's.)
    if !super::is_window(hwnd.to_raw()) {
        return None;
    }
    {
        let st = lock();
        match st.windows.windows.get(&hwnd.to_raw()) {
            Some(w) if w.style & WS_MINIMIZE != 0 => return Some((0, 0)),
            Some(_) => {}
            // (The single window of a RegisterClass class.)
            None => {
                st.window.as_ref().filter(|w| w.hwnd == hwnd)?;
            }
        }
    }
    let r = super::window::client_rect_of(hwnd);
    let size = (
        r.right.wrapping_sub(r.left).max(0) as u32,
        r.bottom.wrapping_sub(r.top).max(0) as u32,
    );
    // (The specification: both greater than 0, or both 0.)
    Some(match size {
        (0, _) | (_, 0) => (0, 0),
        size => size,
    })
}

/// The window that was maximized when the user minimized it, until its next state (Microsoft,
/// WINDOWPLACEMENT: WPF_RESTORETOMAXIMIZED).
static BACK_TO_MAXIMIZED: AtomicU32 = AtomicU32::new(0);

/// The host window's size or state changed; told to the program on its window's thread, in
/// PeekMessage or GetMessage (message.rs deliver_host_focus).
pub(super) fn host_size(ctx: &mut Context, what: u32) {
    const SW_SHOWMAXIMIZED: u32 = 3;
    const SW_MINIMIZE: u32 = 6;
    const SW_RESTORE: u32 = 9;
    /// The host's window is maximized or was when it was minimized.
    static HOST_MAXIMIZED: AtomicBool = AtomicBool::new(false);
    let Some(hwnd) = super::window::host_window_hwnd() else {
        return;
    };
    let Some(users) = by_user(what) else {
        return;
    };
    let host_maximized = match what {
        MAXIMIZED | RESTORED => HOST_MAXIMIZED.swap(what == MAXIMIZED, Relaxed),
        _ => HOST_MAXIMIZED.load(Relaxed),
    };
    let (minimized, maximized) = (super::IsIconic(ctx, hwnd), super::IsZoomed(ctx, hwnd));
    if super::get_rect(hwnd).is_none() {
        // The single window of a RegisterClass class: it has no state to keep.
        return host_size_of_single_window(ctx, hwnd, what);
    }
    if !users && super::get_rect(hwnd).is_some() {
        // The program knows of its own doing, but not what size the window manager made of it.
        if !super::IsIconic(ctx, hwnd) {
            sized_by_user(ctx, hwnd);
        }
        return;
    }
    // (Only the program maximized it: the host's window may have that size, but not that state.)
    let back = minimized && !host_maximized && BACK_TO_MAXIMIZED.load(Relaxed) == hwnd.to_raw();
    let show = match what {
        MINIMIZED if !minimized => SW_MINIMIZE,
        MAXIMIZED if minimized || !maximized => SW_SHOWMAXIMIZED,
        RESTORED if back => SW_SHOWMAXIMIZED,
        RESTORED if minimized || maximized => SW_RESTORE,
        // (While minimized its client area is empty, whatever the host's window measures.)
        _ if minimized || what == MINIMIZED => return,
        // The state is the program's already, but the size may have come with it.
        _ => return sized_by_user(ctx, hwnd),
    };
    if !super::IsWindowVisible(ctx, hwnd) {
        // ShowWindow would show it.
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "the user minimizes, maximizes or restores the host's window while the program's is hidden: the program isn't told"
        );
        if what != MINIMIZED && !minimized {
            sized_by_user(ctx, hwnd);
        }
        return;
    }
    let back_to = match what {
        MINIMIZED if maximized => hwnd.to_raw(),
        _ => 0,
    };
    BACK_TO_MAXIMIZED.store(back_to, Relaxed);
    let size = match what {
        MINIMIZED => None,
        // Under a display mode the picture has the mode's size.
        _ if lock().window.as_ref().is_some_and(|w| w.mode_pinned()) => None,
        _ => host_client_size(),
    };
    BY_HOST.set(Some((hwnd.to_raw(), size)));
    super::ShowWindow(ctx, hwnd, show);
    BY_HOST.set(None);
    // (If its procedure, or the time it took, made it another.)
    if what != MINIMIZED {
        sized_by_user(ctx, hwnd);
    }
}

/// Whether the user (or the window manager) did what the host's window tells of, not the program.
/// None: it is past, and what came after it follows.
fn by_user(what: u32) -> Option<bool> {
    #[cfg(not(target_family = "wasm"))]
    {
        let state = match what {
            RESTORED => host::WindowState::Normal,
            MINIMIZED => host::WindowState::Minimized,
            MAXIMIZED => host::WindowState::Maximized,
            _ => return Some(true),
        };
        // (Without user32's lock: SDL may see to its events meanwhile.)
        let host = lock().window.as_ref()?.host.vulkan();
        match host.heard(state) {
            host::StateChange::Past => None,
            host::StateChange::Programs => Some(false),
            host::StateChange::Users => Some(true),
        }
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = what;
        Some(true)
    }
}

thread_local! {
    /// The window whose state `host_size` is changing, and the client size the host gives it.
    static BY_HOST: std::cell::Cell<Option<(u32, Option<(u32, u32)>)>> =
        const { std::cell::Cell::new(None) };
}

/// The rect that ShowWindow gives a window with its new state, which it has already
/// (fullscreen.rs). The host's window gets the state, too, if it isn't the user who gave it that;
/// and the program's the size it has with it, so that the program hears of both in one WM_SIZE.
pub(super) fn state_rect(ctx: &mut Context, hwnd: u32, rect: [i32; 4]) -> [i32; 4] {
    if !uses_vulkan() {
        return rect;
    }
    // (Once: what the window's procedure does meanwhile is the program's own.)
    let h = HWND::from_raw(hwnd);
    let size = match BY_HOST.get().filter(|b| b.0 == hwnd) {
        Some((_, size)) => {
            BY_HOST.set(None);
            size
        }
        None => state_to_host(ctx, h),
    };
    let menu = super::GetMenu(ctx, h) != 0;
    let Some((style, ex_style)) = super::wnd::with_window(h, |w| (w.style, w.ex_style)) else {
        return rect;
    };
    let outer = |(width, height): (u32, u32)| {
        let client = crate::RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        super::wnd::adjust_window_rect(client, style, menu, ex_style)
    };
    let Some(size) = size else {
        // Not known yet: SDL tells of it.
        #[cfg(not(target_family = "wasm"))]
        if super::IsZoomed(ctx, h) {
            let frame = outer((0, 0));
            let client = |size: i32, low: i32, high: i32| {
                size.wrapping_sub(high.wrapping_sub(low)).max(1) as u32
            };
            if let Some(w) = lock().window.as_ref().filter(|w| w.hwnd == h) {
                w.host.vulkan().maximized_as(
                    client(rect[2], frame.left, frame.right),
                    client(rect[3], frame.top, frame.bottom),
                );
            }
        }
        return rect;
    };
    let outer = outer(size);
    [
        rect[0],
        rect[1],
        outer.right.wrapping_sub(outer.left),
        outer.bottom.wrapping_sub(outer.top),
    ]
}

/// The program gave its window a state: so does the host's, if it is that window. The client size
/// it has maximized: what the window manager leaves it, not what the program's screen measures.
fn state_to_host(ctx: &mut Context, hwnd: HWND) -> Option<(u32, u32)> {
    #[cfg(not(target_family = "wasm"))]
    {
        let host = {
            let st = lock();
            let w = st.window.as_ref().filter(|w| w.hwnd == hwnd)?;
            // Under a display mode the picture has the mode's size.
            (w.host.vulkan(), w.mode_pinned())
        };
        BACK_TO_MAXIMIZED.store(0, Relaxed);
        let (host, mode) = host;
        let state = if super::IsIconic(ctx, hwnd) {
            host::WindowState::Minimized
        } else if super::IsZoomed(ctx, hwnd) {
            host::WindowState::Maximized
        } else {
            host::WindowState::Normal
        };
        // (Without user32's lock: SDL may see to its events meanwhile.)
        if state == host::WindowState::Maximized
            && let Some((caption, sizing_border)) =
                super::wnd::with_window(hwnd, |w| frame_of(w.style))
        {
            // One whose style just got a caption can be maximized, and one that lost it covers the
            // display: the frame is told of before the size, which comes after this.
            host.set_frame(caption, sizing_border);
        }
        host.set_state(state);
        // (Another thread's window is sized when SDL tells of it.)
        if state != host::WindowState::Maximized
            || mode
            || ctx.thread_id != super::message::MAIN_THREAD_ID
        {
            return None;
        }
        let size = host.client_size();
        (host.state() == Some(state)).then_some(size)?
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (ctx, hwnd);
        None
    }
}

/// The client size the host's window has now: one from the time of the change could undo a newer
/// one of the program's.
fn host_client_size() -> Option<(u32, u32)> {
    #[cfg(not(target_family = "wasm"))]
    {
        // (Without user32's lock: SDL may see to its events meanwhile.)
        let host = lock().window.as_ref()?.host.vulkan();
        return host.client_size();
    }
    #[cfg(target_family = "wasm")]
    None
}

/// The window gets the client size the host's has, as SetWindowPos with its messages; or the host's
/// gets the program's, if the program doesn't allow that one.
fn sized_by_user(ctx: &mut Context, hwnd: HWND) {
    let Some((width, height)) = host_client_size() else {
        return;
    };
    let raw = hwnd.to_raw();
    let mode = lock().window.as_ref().is_some_and(|w| w.mode_pinned());
    let (Some(r), Some((cw, ch))) = (super::get_rect(hwnd), super::wnd::client_size(raw)) else {
        return;
    };
    let (dw, dh) = (
        (width as i32).wrapping_sub(cw),
        (height as i32).wrapping_sub(ch),
    );
    // Under a display mode the picture has the mode's size.
    if mode || (dw, dh) == (0, 0) {
        return;
    }
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "the user sizes the window: WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED and WM_SIZE, but no WM_ENTERSIZEMOVE, WM_SIZING, WM_EXITSIZEMOVE"
    );
    use super::fullscreen::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
    let size = [
        r.left,
        r.top,
        r.right.wrapping_sub(r.left).wrapping_add(dw),
        r.bottom.wrapping_sub(r.top).wrapping_add(dh),
    ];
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    super::fullscreen::set_window_pos_messages(ctx, raw, 0, size, flags, false);
    if let Some((cw, ch)) = super::wnd::client_size(raw)
        && !super::IsIconic(ctx, hwnd)
        && (cw, ch) != (width as i32, height as i32)
    {
        if let Some(w) = lock().window.as_mut().filter(|w| w.hwnd == hwnd)
            && !w.mode_pinned()
        {
            // (A side the host can't make is cut: window.rs CANVAS_SIDE.)
            w.host
                .resize(cw.max(1).min(16384) as u32, ch.max(1).min(16384) as u32);
        }
    }
}

fn host_size_of_single_window(ctx: &mut Context, hwnd: HWND, what: u32) {
    const WM_SIZE: u32 = 0x0005;
    let Some(size) = host_client_size() else {
        return;
    };
    let (state, (w, h)) = match what {
        SIZED => {
            match lock().window.as_mut() {
                Some(win) if !win.mode_pinned() && (win.width, win.height) != size => {
                    win.fit(ctx, size.0.max(1), size.1.max(1));
                }
                _ => return,
            }
            (RESTORED, size)
        }
        MINIMIZED => {
            crate::faked::faked!(
                "user32",
                "a RegisterClass window minimized by the user: WM_SIZE(SIZE_MINIMIZED), but IsIconic is FALSE and its client area keeps its size (THESEUS_CLASS_WINDOWS=1 keeps the state)"
            );
            (MINIMIZED, (0, 0))
        }
        state => (state, super::window::host_window_size().unwrap_or(size)),
    };
    let lparam = (h & 0xffff) << 16 | (w & 0xffff);
    super::wnd::send_to_window(ctx, hwnd.to_raw(), WM_SIZE, state, lparam);
}

/// Whether a window of this style has a caption, and a frame the user can size it by.
#[cfg(not(target_family = "wasm"))]
fn frame_of(style: u32) -> (bool, bool) {
    const WS_THICKFRAME: u32 = 0x0004_0000;
    const WS_CAPTION: u32 = 0x00c0_0000;
    (style & WS_CAPTION == WS_CAPTION, style & WS_THICKFRAME != 0)
}

/// The host's window can be sized by the user if the program's has WS_THICKFRAME, and has a frame
/// if it has a caption (Microsoft, "Window Styles"); without one it covers the display if it has the
/// screen's size.
pub(super) fn frame_in(window: &mut super::Window, windows: &super::Windows) {
    #[cfg(not(target_family = "wasm"))]
    if uses_vulkan()
        && let Some(w) = windows.windows.get(&window.hwnd.to_raw())
    {
        let (caption, sizing_border) = frame_of(w.style);
        window.host.set_frame(caption, sizing_border);
    }
    #[cfg(target_family = "wasm")]
    let _ = (window, windows);
}

/// Something was drawn in 2D: said if it wasn't shown because Vulkan draws in the window.
/// `what`: a dialog's text.
pub(super) fn note_2d(window: &super::Window, what: Option<&str>) {
    #[cfg(not(target_family = "wasm"))]
    if window.host.take_hidden() {
        crate::faked::faked!(
            "user32",
            "2D drawing (GDI, DirectDraw, Direct3D, OpenGL, a dialog) in a window that has a Vulkan surface: not shown"
        );
        if let Some(text) = what {
            log::warn!("dialog not shown over Vulkan's picture: {text}");
        }
    }
    #[cfg(target_family = "wasm")]
    let _ = (window, what);
}

/// A surface for tests: SDL's dummy display has no window that Vulkan could draw in.
#[cfg(test)]
pub(super) static TEST_SURFACE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether Vulkan draws in the host window now (a surface on it is alive).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn surface_in_use() -> bool {
    #[cfg(test)]
    if TEST_SURFACE.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    lock()
        .window
        .as_ref()
        .is_some_and(|w| w.host.vulkan().in_use())
}

/// What the queue's marker for this host message says.
#[cfg(not(target_family = "wasm"))]
pub(super) fn size_change(msg: &host::Message) -> u32 {
    match msg {
        host::Message::Minimized => MINIMIZED,
        host::Message::Restored { maximized: true } => MAXIMIZED,
        host::Message::Restored { maximized: false } => RESTORED,
        _ => SIZED,
    }
}
