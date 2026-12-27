//! The window side of Vulkan (deusex-web plans/VULKAN.md 4): which programs it concerns, the native
//! window for a surface, and what a program's window does when the user sizes or minimizes the
//! host's. All of it only in a program that loaded vulkan-1; others get none of these messages.
// provenance-default: clean (Microsoft: WM_SIZE, "DPI awareness"; the Vulkan specification)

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
    Some((
        r.right.wrapping_sub(r.left).max(0) as u32,
        r.bottom.wrapping_sub(r.top).max(0) as u32,
    ))
}

/// The host window's size or state changed; told to the program on its window's thread, in
/// PeekMessage or GetMessage (message.rs deliver_host_focus).
pub(super) fn host_size(ctx: &mut Context, what: u32) {
    const SW_SHOWMAXIMIZED: u32 = 3;
    const SW_MINIMIZE: u32 = 6;
    const SW_RESTORE: u32 = 9;
    let Some(hwnd) = super::window::host_window_hwnd() else {
        return;
    };
    let (minimized, maximized) = (super::IsIconic(ctx, hwnd), super::IsZoomed(ctx, hwnd));
    if super::get_rect(hwnd).is_none() {
        // The single window of a RegisterClass class: it has no state to keep.
        return host_size_of_single_window(ctx, hwnd, what);
    }
    let show = match what {
        MINIMIZED if !minimized => SW_MINIMIZE,
        MAXIMIZED if minimized || !maximized => SW_SHOWMAXIMIZED,
        RESTORED if minimized || maximized => SW_RESTORE,
        // (While minimized its client area is empty, whatever the host's window measures.)
        SIZED if !minimized => return sized_by_user(ctx, hwnd),
        _ => return,
    };
    super::ShowWindow(ctx, hwnd, show);
    // Its size in that state is the host's to say, and SDL may have said it before the state.
    if what != MINIMIZED {
        sized_by_user(ctx, hwnd);
    }
}

/// The client size the host's window has now: one from the time of the change could undo a newer
/// one of the program's.
fn host_client_size() -> Option<(u32, u32)> {
    #[cfg(not(target_family = "wasm"))]
    return lock().window.as_ref()?.host.client_size();
    #[cfg(target_family = "wasm")]
    None
}

/// The window gets the client size the host's has, as SetWindowPos with its messages.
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

/// The host's window can be sized by the user if the program's has WS_THICKFRAME.
pub(super) fn frame_in(window: &mut super::Window, windows: &super::Windows) {
    #[cfg(not(target_family = "wasm"))]
    if uses_vulkan()
        && let Some(w) = windows.windows.get(&window.hwnd.to_raw())
    {
        const WS_THICKFRAME: u32 = 0x0004_0000;
        window.host.set_resizable(w.style & WS_THICKFRAME != 0);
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
