// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// CloseWindow and OpenIcon follow Wine's dlls/user32/win.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/win.c:
//   Copyright 1993, 1994 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::collections::BTreeMap;

use runtime::Context;

use crate::{
    FromABIParam, POINT, Ptr, RECT,
    gdi32::{self, Brush, COLORREF, DC, HBRUSH, HDC},
    kernel32, stub,
    user32::{HCURSOR, HICON, HINSTANCE, HMENU, HWND, State, WM, lock},
};

/// The largest canvas side, and the largest canvas in pixels (8192x8192, THESEUS_SCREEN's
/// largest screen). A larger window has no canvas: what is drawn on it is lost.
const CANVAS_SIDE: u32 = 16384;
const CANVAS_PIXELS: u32 = 8192 * 8192;

/// The bytes of a `width`x`height` canvas; None for one larger than we hold.
fn canvas_bytes(width: u32, height: u32) -> Option<u32> {
    if width > CANVAS_SIDE || height > CANVAS_SIDE {
        return None;
    }
    width
        .checked_mul(height)
        .filter(|&pixels| pixels <= CANVAS_PIXELS)?
        .checked_mul(4)
}

/// A new canvas in the process heap; None (logged once) if it is too large or guest memory is
/// gone. Windows takes any window size, so neither ends the program.
fn alloc_canvas(ctx: &mut Context, width: u32, height: u32) -> Option<u32> {
    let pixels = canvas_bytes(width, height).and_then(|bytes| {
        kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, bytes)
    });
    if pixels.is_none() {
        crate::faked::faked!(
            "user32",
            "a window too large for a canvas, or no memory for one: what is drawn on it is lost"
        );
    }
    pixels
}

pub struct Window {
    /// There is a single unique HWND for each window, it's not a refcounted handle.
    pub hwnd: HWND,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub pixels: Option<u32>,
    pub host: host::Window,
    pub surface: Option<host::Surface>,
    /// A DirectDraw primary surface shows on this window: it is the screen, and the window's
    /// own GDI pixels aren't presented over it (see flush).
    pub ddraw_primary: bool,
    /// The size the program gave the window when it can't be the host's (0 wide or high): what
    /// GetClientRect reports, while the host keeps its last size. None: the host's size.
    pub guest_size: Option<(u32, u32)>,
    /// A display mode sized the canvas (DirectDraw's or Direct3D's SetDisplayMode): until the mode
    /// is restored, window sizing keeps the canvas at the window's size rather than its client
    /// area (see canvas_size).
    pub mode_canvas: bool,
}

impl Window {
    /// The canvas takes a display mode's size (the screen is the window): window sizing then
    /// keeps the canvas the window's size until the mode is restored (set_mode(None)).
    pub fn resize(&mut self, ctx: &mut Context, width: u32, height: u32) {
        self.mode_canvas = true;
        self.fit(ctx, width, height);
    }

    /// Whether the canvas is a display mode's: a mode sized it, or a DirectDraw primary shows on
    /// it.
    pub fn mode_pinned(&self) -> bool {
        self.mode_canvas || self.ddraw_primary
    }

    /// The canvas takes the window's size (its client area, or under a mode the window's).
    /// When `self.pixels` already exists, allocates the resized pixel buffer, atomically repoints
    /// every GDI DC referencing the old pixels under `user32::STATE` (35) -> `gdi32::STATE` (36),
    /// and retires the old pixel buffer so it is freed only once no in-flight GDI blit pins it
    /// (H55).
    pub fn fit(&mut self, ctx: &mut Context, width: u32, height: u32) {
        self.guest_size = None;
        self.width = width;
        self.height = height;
        self.host
            .resize(width.min(CANVAS_SIDE), height.min(CANVAS_SIDE));
        if let Some(old_pixels) = self.pixels {
            let new_pixels = if width == 0 || height == 0 {
                None
            } else {
                alloc_canvas(ctx, width, height)
            };
            self.pixels = new_pixels;
            self.surface = None;
            let to_free = {
                let mut gdi = gdi32::lock();
                gdi.repoint_window_dcs(old_pixels, new_pixels.map(|px| (width, height, px)));
                let free_now = gdi.retire_pixels(old_pixels, gdi32::RetiredPixels::ProcessHeap);
                let mut ready = gdi.take_unpinned_retired();
                if free_now {
                    ready.push((old_pixels, gdi32::RetiredPixels::ProcessHeap));
                }
                ready
            };
            gdi32::free_retired_pixels(ctx, to_free);
        }
    }

    pub fn rect(&self) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        }
    }

    /// The canvas, made now if nothing has drawn yet; None if there can be none (alloc_canvas).
    pub fn try_ensure_pixels(&mut self, ctx: &mut Context) -> Option<u32> {
        if let Some(p) = self.pixels {
            return Some(p);
        }
        let addr = alloc_canvas(ctx, self.width, self.height)?;
        self.pixels = Some(addr);
        Some(addr)
    }

    pub(crate) fn flush_in(
        &mut self,
        ctx: &mut Context,
        devices_3d: &BTreeMap<u32, u32>,
        windows: &super::Windows,
    ) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        // Nothing drawn with GDI yet: nothing to show (in the browser, OpenGL frames don't go
        // through these pixels, and a paint of the game's window came before any).
        if self.pixels.is_none() {
            return;
        }
        if self.gdi_hidden_in(devices_3d, windows) {
            return;
        }
        if crate::d3d6::lock_trace() {
            log::info!(
                "user32: the window's GDI pixels shown ({}x{})",
                self.width,
                self.height
            );
        }
        self.show_pixels(ctx);
    }

    /// Whether the window's GDI pixels stay off the screen.
    /// (gdi_hidden_now: the host window's.)
    /// - A DirectDraw primary is the screen (exclusive full screen): the window's GDI pixels (a
    ///   background erased white, an empty GetDC/ReleaseDC) would flash over its frames.
    ///   StarCraft: Storm's GetDC/ReleaseDC and paints showed white frames between the game's;
    ///   in the browser the Dark Engine's (d3d6) black ones between its GL frames.
    /// - A live Direct3D 9 device presents to this window or one of its children (its root is
    ///   this window): its frames cover the host window's client area, as Wine's client
    ///   surfaces cover the window's GDI surface (dlls/win32u/window.c, the GL/Vulkan drawable
    ///   over it), so what GDI draws there isn't shown over them. Released, GDI shows again.
    /// (In the browser, the page decides: once it has swapped the window's canvas for the GL
    /// one, it doesn't draw GDI frames on it; issue 1143, web/host.ts render.)
    pub(crate) fn gdi_hidden_in(
        &self,
        devices_3d: &BTreeMap<u32, u32>,
        windows: &super::Windows,
    ) -> bool {
        if self.ddraw_primary {
            return true;
        }
        let host = self.hwnd.to_raw();
        devices_3d
            .values()
            .any(|&w| w == 0 || super::wnd::root_window_in(windows, w) == host)
    }

    /// A frame rendered elsewhere was presented but not read back (`present_unread`): it counts
    /// as `show_pixels` counts one, with nothing to dump or show.
    fn count_unread_frame(&mut self) {
        if self.width == 0 || self.height == 0 || self.pixels.is_none() {
            return;
        }
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "THESEUS_HEADLESS: a Direct3D/OpenGL frame nothing looks at (no THESEUS_SHOT_DIR dump, script pixel wait, bot or THESEUS_FRAME_STATS) isn't read back into the window's pixels; GDI reads of the window see the last one that was"
        );
        warn_missed_shot("on a present that wasn't read back: no file written");
        dump_frame(self.width, self.height, || None);
        crate::idle::progress(crate::idle::Progress::Frame);
    }

    /// Show the window's pixels: GDI's, or a frame rendered elsewhere (present_rgba_bottom_up,
    /// natively), which is the screen's content even over a DirectDraw primary.
    fn show_pixels(&mut self, ctx: &mut Context) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let Some(pixels) = self.pixels else { return };
        let stride = self.width * 4;
        let pixels = &mut ctx.memory[pixels..][..(self.height * stride) as usize];
        if STALE_3D.load(std::sync::atomic::Ordering::Relaxed) {
            warn_missed_shot(
                "on a show of an older 3D frame than the last presented (not read back): the dump is stale",
            );
        }
        dump_frame(self.width, self.height, || Some((&*pixels).into()));
        let surface = self
            .surface
            .get_or_insert_with(|| self.host.create_surface(self.width, self.height));
        surface.set_pixels(pixels, stride);
        self.host.render(surface);
        super::vulkan::note_2d(self, None);
        crate::idle::progress(crate::idle::Progress::Frame);
    }
}

/// Flush the host window's GDI pixels to the host surface, if a host window exists.
pub(crate) fn flush_host_window(ctx: &mut Context) {
    let mut st = lock();
    let State {
        window,
        devices_3d,
        windows,
        ..
    } = &mut *st;
    if let Some(w) = window.as_mut() {
        w.flush_in(ctx, devices_3d, windows);
    }
}

/// The host window's size, once it exists.
/// Make the host window (painted, receiving input) for a layer that has no Win32 window of
/// its own (sdl2), unless there is one.
pub fn create_host_window(title: &str, width: u32, height: u32) -> HWND {
    let hwnd = HWND::from_raw(1);
    let mut st = lock();
    if st.window.is_none() {
        st.create_host_window(hwnd, title, 0, 0, width, height);
    }
    hwnd
}

/// Live Direct3D device `device` presents to `window` (0: the host window), or (None) was
/// released (see Window::gdi_hidden). Each device keeps its own entry: releasing one (a caps
/// probe) leaves the others' windows as they are.
pub fn set_device_window(device: u32, window: Option<u32>) {
    let mut st = lock();
    match window {
        Some(w) => {
            st.devices_3d.insert(device, w);
        }
        None => {
            st.devices_3d.remove(&device);
            set_device_fullscreen(device, false);
            crate::user32::gamma::forget(crate::user32::gamma::Owner::Direct3d(device));
        }
    }
}

/// The Direct3D 8/9 device that is fullscreen (Windowed FALSE), 0 for none (canvas_origin).
static FULLSCREEN_DEVICE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Direct3D 8/9 `device` was made or Reset fullscreen (Windowed FALSE) or not, or released
/// (not). While one is, the canvas is the screen (canvas_origin 0), as under exclusive
/// DirectDraw: its back buffer is the screen (Wine: dlls/d3d9/tests/device.c test_window_style,
/// the device window at fullscreen_rect).
pub fn set_device_fullscreen(device: u32, fullscreen: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if fullscreen {
        FULLSCREEN_DEVICE.store(device, Relaxed);
    } else {
        let _ = FULLSCREEN_DEVICE.compare_exchange(device, 0, Relaxed, Relaxed);
    }
    crate::user32::gamma::set_fullscreen(crate::user32::gamma::Owner::Direct3d(device), fullscreen);
}

/// A DirectDraw primary surface shows on the host window (see Window::flush).
pub fn set_ddraw_primary() {
    if let Some(w) = lock().window.as_mut() {
        w.ddraw_primary = true;
    }
}

/// The DirectDraw primary surface was released: the window's GDI pixels show again (a program
/// that leaves DirectDraw for GDI, or draws with GDI between two DirectDraw sessions).
pub fn clear_ddraw_primary() {
    if let Some(w) = lock().window.as_mut() {
        w.ddraw_primary = false;
    }
}

/// Size the host window (a DirectDraw display mode: the screen is the window).
pub fn resize_host_window(ctx: &mut Context, width: u32, height: u32) {
    if let Some(w) = lock().window.as_mut() {
        if (w.width, w.height) != (width, height) {
            w.resize(ctx, width, height);
        } else {
            // The canvas already has the mode's size: still pinned to it (review r1 (3)).
            w.mode_canvas = true;
        }
    }
}

pub(crate) fn host_window_size_in(st: &State) -> Option<(u32, u32)> {
    st.window.as_ref().map(|w| {
        // Never 0: callers clamp positions to [0, size - 1].
        (w.width.max(1), w.height.max(1))
    })
}

pub fn host_window_size() -> Option<(u32, u32)> {
    host_window_size_in(&lock())
}

/// The host window's HWND, if created.
pub fn host_window_hwnd() -> Option<HWND> {
    lock().window.as_ref().map(|w| w.hwnd)
}

/// The host window's client rect, if created.
pub fn host_window_rect() -> Option<RECT> {
    lock().window.as_ref().map(|w| w.rect())
}

/// Whether the host window currently has `ddraw_primary` set (for tests).
#[cfg(test)]
pub fn host_window_ddraw_primary() -> bool {
    lock().window.as_ref().is_some_and(|w| w.ddraw_primary)
}

/// The host window's canvas origin for DirectDraw windowed presents.
pub fn host_window_canvas_origin() -> Option<(i32, i32)> {
    let st = lock();
    let w = st.window.as_ref()?;
    Some(canvas_origin_of_in(&st, w.hwnd.to_raw(), w.mode_canvas))
}

/// Create a `host::Surface` on the host window's renderer, if a host window exists.
pub fn host_window_create_surface(width: u32, height: u32) -> Option<host::Surface> {
    let mut st = lock();
    let w = st.window.as_mut()?;
    Some(w.host.create_surface(width, height))
}

/// Upload pixels into `screen` (creating it on first use) and render it to the host window.
pub fn host_window_present_surface(
    width: u32,
    height: u32,
    screen: &mut Option<host::Surface>,
    send: impl FnOnce(&mut host::Surface),
) {
    let mut st = lock();
    let Some(w) = st.window.as_mut() else { return };
    let surf = screen.get_or_insert_with(|| w.host.create_surface(width, height));
    send(surf);
    w.host.render(surf);
    super::vulkan::note_2d(w, None);
}

/// Render an existing `host::Surface` to the host window.
pub fn host_window_render_surface(texture: &mut host::Surface) {
    let mut st = lock();
    let Some(w) = st.window.as_mut() else { return };
    w.host.render(texture);
    super::vulkan::note_2d(w, None);
}

/// The screen when THESEUS_SCREEN doesn't set one: 1024x768, a desktop of the games' era and
/// larger than their 640x480 main windows (648x507 with an overlapped frame), which
/// WM_GETMINMAXINFO's max-track size (the screen plus the frame) must not cut. GetDeviceCaps
/// HORZRES/VERTRES and SPI_GETWORKAREA report it too. Wine: dlls/win32u/sysparams.c
/// monitor_get_rect (a monitor's rect defaults to 0, 0, 1024, 768; the null driver's modes are
/// 640x480, 800x600 and 1024x768). The desktop window's rect and Direct3D 9's adapter mode are
/// still DESKTOP_SIZE (issue 487, faked).
pub const SCREEN_DEFAULT: (u32, u32) = (1024, 768);

/// THESEUS_SCREEN=<w>x<h>, if set (and valid).
fn screen_env() -> Option<(u32, u32)> {
    static SCREEN: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *SCREEN.get_or_init(|| {
        let v = host::env_var("THESEUS_SCREEN")?;
        let parsed = v.split_once(['x', 'X']).and_then(|(w, h)| {
            Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
        });
        match parsed {
            Some((w, h)) if (320..=8192).contains(&w) && (240..=8192).contains(&h) => Some((w, h)),
            _ => {
                log::warn!(
                    "THESEUS_SCREEN={v:?} is not <w>x<h> in 320..=8192 by 240..=8192; using {}x{}",
                    SCREEN_DEFAULT.0,
                    SCREEN_DEFAULT.1
                );
                None
            }
        }
    })
}

/// The screen size the program sees: `THESEUS_SCREEN=<w>x<h>`, else SCREEN_DEFAULT (1024x768).
/// It is the current (and registry) display mode SDL reads (EnumDisplaySettings), the screen
/// GetSystemMetrics reports, and the mode a fullscreen DirectDraw game's restore returns to. The
/// host canvas follows the program's window or its DirectDraw mode, not this. A page can pass
/// the device's size with `?env.THESEUS_SCREEN=` (or `auto`). In a program that uses Vulkan the
/// screen is the host's display (vulkan.rs), which its fullscreen window covers.
pub fn screen() -> (u32, u32) {
    if let Some(set) = screen_env() {
        return set;
    }
    #[cfg(not(target_family = "wasm"))]
    if super::uses_vulkan()
        && let Some(d) = host::display()
    {
        return (d.width, d.height);
    }
    SCREEN_DEFAULT
}

/// The size of a window made on the single-window path without one (CW_USEDEFAULT): the screen
/// when THESEUS_SCREEN sets it (a program that fills the display runs at the device's size),
/// else 640x480, as create_window_ex's CW_USEDEFAULT: a default window isn't the size of the
/// screen on Windows either (Wine: dlls/win32u/window.c fix_cs_coordinates, three quarters of
/// the work area).
pub fn default_window_size() -> (u32, u32) {
    screen_env().unwrap_or((640, 480))
}

/// Show a frame rendered elsewhere (OpenGL): RGBA rows, bottom row first as GL reads them.
pub fn present_rgba_bottom_up(ctx: &mut Context, rgba: &[u8], width: u32, height: u32) {
    let mut st = lock();
    let Some(window) = st.window.as_mut() else {
        return;
    };
    let Some(pixels) = window.try_ensure_pixels(ctx) else {
        return;
    };
    let stride = 4 * width.min(window.width) as usize;
    for y in 0..height.min(window.height) {
        let src = &rgba[(height - 1 - y) as usize * 4 * width as usize..][..stride];
        let dst = pixels + y * 4 * window.width;
        ctx.memory[dst..][..stride].copy_from_slice(src);
    }
    STALE_3D.store(false, std::sync::atomic::Ordering::Relaxed);
    window.show_pixels(ctx);
}

/// A frame shown in the browser's canvas (Direct3D 9 and OpenGL on WebGL or WebGPU draw there):
/// nothing comes back here, but it counts as `present_rgba_bottom_up` counts one: the script's
/// frame steps (THESEUS_INPUT frames:N), THESEUS_EXIT_AFTER_FRAMES, the test bots and the idle
/// detector. Without it a page's THESEUS_INPUT never got past its first frames:N (issue 2485).
/// The scripted pixel wait reads its pixel at the backend's Present (issue 2204), not here.
pub fn present_shown() {
    dump_frame(0, 0, || None);
    crate::idle::progress(crate::idle::Progress::Frame);
}

/// Whether presented frames go to the page's canvas (WebGL or WebGPU in the browser), which
/// shows them, rather than being read back for the window: always in the browser, never
/// natively. The present paths (Direct3D 9 on GL and on WebGPU, opengl32, the compat GL front
/// end) branch on this, not on the target, so a native test can take the browser's branch with
/// `PAGE_IN_TEST` and see what it counts (issue 2558: the browser-only frame counts had no test
/// that failed when one was reverted). Only the canvas calls themselves stay browser-only.
pub fn shown_by_page() -> bool {
    #[cfg(test)]
    if PAGE_IN_TEST.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    cfg!(target_family = "wasm")
}

/// Tests: the present paths take the browser's branch (`shown_by_page`). Process-wide (a
/// backend may present on its render thread), so set it only in a test's own process.
#[cfg(test)]
pub static PAGE_IN_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The scripted wait's pixel (`script::pixel_wanted`) in a presented frame.
fn probe_pixel(pixels: &[u8], width: u32, height: u32, (x, y): (u32, u32)) {
    if x >= width || y >= height {
        return;
    }
    let at = (y as usize)
        .checked_mul(width as usize)
        .and_then(|i| i.checked_add(x as usize))
        .and_then(|i| i.checked_mul(4));
    if let Some([r, g, b, ..]) = at.and_then(|i| pixels.get(i..)) {
        super::script::pixel_seen(u32::from(*r) << 16 | u32::from(*g) << 8 | u32::from(*b));
    }
}

/// THESEUS_SHOT_DIR dumps every THESEUS_SHOT_EVERY-th frame (default 250).
fn shot_every() -> u64 {
    envvar::var("THESEUS_SHOT_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250)
}

/// Whether frame `n` is one THESEUS_SHOT_DIR dumps.
fn is_shot(n: u64) -> bool {
    n.checked_rem(shot_every()) == Some(0)
}

/// Whether any frame in `span` is one THESEUS_SHOT_DIR dumps (without walking a long span).
fn shot_in(span: std::ops::RangeInclusive<u64>) -> bool {
    let (from, to) = span.into_inner();
    let every = shot_every();
    let Some(r) = from.checked_rem(every) else {
        return false;
    };
    let first = match r {
        0 => Some(from),
        r => every.checked_sub(r).and_then(|k| from.checked_add(k)),
    };
    first.is_some_and(|f| f <= to)
}

/// FRAMES at frame_pixels_wanted's last THESEUS_SHOT_DIR decision (u64::MAX: none yet).
pub(super) static LAST_DECIDED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(u64::MAX);

/// The frames (FRAMES values) a frame presented while FRAMES is `n` may be shown as, the
/// decision before at FRAMES `last`. Each present counts a frame, and so does each GDI show
/// between presents (OpenGL: ReleaseDC, the message wait's flushes; Window::flush), so the
/// frames from one present to the next are `d = n - last` (1 with none between): this frame
/// is shown at the next present, about n + d, and by the shows up to the one after, n + 2d
/// (n..=n + 2d; with d = 1, a frame of margin past n + 1). Review of issue 2200: a fixed
/// n..=n + 2 missed shots once GDI shows interleaved with OpenGL presents.
pub(super) fn shown_span(n: u64, last: u64) -> std::ops::RangeInclusive<u64> {
    let d = n.checked_sub(last).filter(|&d| d > 0).unwrap_or(1);
    n..=n.saturating_add(d.saturating_mul(2))
}

/// THESEUS_SHOT_DIR dumps that showed nothing new (each warned): due on a present that wasn't
/// read back, which writes no file, or on a GDI show of an older 3D frame than the one last
/// presented. frame_pixels_wanted's span should leave none.
pub(super) static SHOTS_MISSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Headless: the window's pixels hold an older 3D frame than the one last presented
/// (`present_unread` sets it, `present_rgba_bottom_up` clears it).
static STALE_3D: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A THESEUS_SHOT_DIR dump due at the frame about to be counted lands on `what`: warn, as a
/// missed shot (SHOTS_MISSED).
fn warn_missed_shot(what: &str) {
    let n = super::script::FRAMES.load(std::sync::atomic::Ordering::Relaxed);
    if envvar::var_os("THESEUS_SHOT_DIR").is_none() || !is_shot(n) {
        return;
    }
    SHOTS_MISSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    log::warn!(
        "THESEUS_SHOT_DIR: frame {n} is due {what} (issue 2200: frame_pixels_wanted didn't see it coming)"
    );
}

/// THESEUS_FRAME_STATS=1: every frame's share of near-white and of black pixels, logged when
/// most of it is white (looking for flashes).
fn frame_stats() -> bool {
    static STATS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STATS.get_or_init(|| envvar::var_os("THESEUS_FRAME_STATS").is_some())
}

/// Natively, at a present whose frame is read back a frame late (opengl32 render.rs
/// read_frame_late): whether its pixels will be wanted when it is shown, at the next present.
/// Always with a window to show them in. Headless (THESEUS_HEADLESS: the host makes no window
/// and shows nothing), only for what looks at them: the test bots, THESEUS_FRAME_STATS, a
/// THESEUS_INPUT script that waits or will wait for a pixel, and THESEUS_SHOT_DIR's dumps. A
/// frame presented now is shown as frame FRAMES (the first) or FRAMES + 1; one more frame of
/// margin covers a frame shown elsewhere meanwhile (GDI, DirectDraw), however many each
/// present has had (`shown_span`). Issue 2200: reading back and copying every frame headless
/// cost Crysis 10-15% of its main thread.
pub(crate) fn frame_pixels_wanted() -> bool {
    if !host::env_var("THESEUS_HEADLESS").is_some_and(|v| !v.is_empty())
        || crate::bot::on()
        || frame_stats()
        || super::script::pixels_wanted_ahead()
    {
        return true;
    }
    if envvar::var_os("THESEUS_SHOT_DIR").is_none() {
        return false;
    }
    let n = super::script::FRAMES.load(std::sync::atomic::Ordering::Relaxed);
    let last = LAST_DECIDED.swap(n, std::sync::atomic::Ordering::Relaxed);
    shot_in(shown_span(n, last))
}

/// A frame presented natively but not read back (`frame_pixels_wanted` said no): counted as
/// `present_rgba_bottom_up` counts one (THESEUS_EXIT_AFTER_FRAMES, the script's frame steps,
/// the idle detector), without its pixels. Only headless, where nothing is shown: the window's
/// pixels keep the last frame read back, which GDI reads of the window see (faked).
pub fn present_unread(ctx: &mut Context) {
    let mut st = lock();
    let Some(window) = st.window.as_mut() else {
        return;
    };
    window.try_ensure_pixels(ctx);
    STALE_3D.store(true, std::sync::atomic::Ordering::Relaxed);
    window.count_unread_frame();
}

/// THESEUS_SHOT_DIR=<dir> (native runs): write every THESEUS_SHOT_EVERY-th presented frame
/// (default 250) to <dir>/frame-NNNNN.ppm, for looking at headless runs.
/// `rgba` is only called for a frame that is dumped (8-bit surfaces reach the host as indices).
pub(crate) fn dump_frame<'a>(
    width: u32,
    height: u32,
    rgba: impl FnOnce() -> Option<std::borrow::Cow<'a, [u8]>>,
) {
    use std::sync::atomic::Ordering;
    let n = super::script::FRAMES.fetch_add(1, Ordering::Relaxed);
    super::script::frame_presented();
    // THESEUS_EXIT_AFTER_FRAMES: a normal exit (atexit handlers run) once that many are presented.
    if super::script::exit_after_frames_due(
        super::script::EXIT_AFTER_FRAMES.load(Ordering::Relaxed),
        n.saturating_add(1),
    ) {
        log::info!(
            "THESEUS_EXIT_AFTER_FRAMES: {} frames presented, exiting",
            n.saturating_add(1)
        );
        crate::kernel32::exit_process(0);
    }
    crate::interp::cold_report();
    // A scripted step waiting for a pixel (THESEUS_INPUT until/tapuntil, or a bot step's
    // input) looks at every other frame.
    let probe = super::script::pixel_wanted().filter(|_| n % 2 == 0);
    // The test bots (bot.rs) count frames here and look at the ones that end a step.
    if crate::bot::on() {
        let wanted = crate::bot::wants_frame();
        if wanted || probe.is_some() {
            let pixels = rgba();
            if let (Some(px), Some(at)) = (pixels.as_deref(), probe) {
                probe_pixel(px, width, height, at);
            }
            crate::bot::frame(width, height, pixels.as_deref().filter(|_| wanted));
        } else {
            crate::bot::frame(width, height, None);
        }
        return;
    }
    let dir = envvar::var("THESEUS_SHOT_DIR").ok();
    let shot = dir.is_some() && is_shot(n);
    let stats = frame_stats();
    if !shot && probe.is_none() && !stats {
        return;
    }
    let Some(pixels) = rgba() else {
        return;
    };
    if stats {
        let total = (pixels.len() / 4).max(1);
        let white = pixels
            .chunks_exact(4)
            .filter(|p| p[0] > 0xe0 && p[1] > 0xe0 && p[2] > 0xe0)
            .count();
        if white * 3 > total {
            log::warn!("frame {n}: {}% near-white", white * 100 / total);
        }
    }
    if let Some(at) = probe {
        probe_pixel(&pixels, width, height, at);
    }
    let Some(dir) = dir.filter(|_| shot) else {
        return;
    };
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    for px in pixels.chunks_exact(4) {
        out.extend_from_slice(&px[..3]);
    }
    let _ = std::fs::write(format!("{dir}/frame-{n:05}.ppm"), out);
}

#[derive(Default)]
struct CreateWindowArgs {
    name: String,
    x: i32,
    y: i32,
    width: Option<u32>,
    height: Option<u32>,
}

const CW_USEDEFAULT: u32 = 0x8000_0000;

const WM_QUERYOPEN: u32 = 0x0013;

pub struct CW(u32);
impl CW {
    fn value(&self) -> Option<u32> {
        if self.0 == CW_USEDEFAULT {
            None
        } else {
            Some(self.0)
        }
    }
}
impl FromABIParam for CW {
    fn from_abi(val: u32) -> Self {
        Self(val)
    }
}
impl std::fmt::Debug for CW {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 == CW_USEDEFAULT {
            write!(f, "CW_USEDEFAULT")
        } else {
            write!(f, "{:#x}", self.0)
        }
    }
}

impl State {
    fn create_window(&mut self, args: CreateWindowArgs) -> HWND {
        let hwnd = HWND::from_raw(1);
        let (sw, sh) = default_window_size();
        let (w, h) = (args.width.unwrap_or(sw), args.height.unwrap_or(sh));
        self.create_host_window(hwnd, &args.name, args.x, args.y, w, h);
        // Its text: what DefWindowProc's WM_NCCREATE sets (Wine: dlls/win32u/defwnd.c); this
        // path sends no WM_NCCREATE.
        self.windows
            .texts
            .insert(hwnd.to_raw(), args.name.encode_utf16().collect());
        stub!(hwnd)
    }

    /// Show `hwnd` as the host window: the one that's painted and receives input.
    pub fn create_host_window(
        &mut self,
        hwnd: HWND,
        name: &str,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) {
        self.window = Some(Window {
            hwnd,
            x,
            y,
            width,
            height,
            host: host::host().create_window(name, width.min(CANVAS_SIDE), height.min(CANVAS_SIDE)),
            pixels: None,
            surface: None,
            ddraw_primary: false,
            guest_size: None,
            mode_canvas: false,
        });
        if let Some(window) = self.window.as_mut() {
            super::vulkan::frame_in(window, &self.windows);
        }
        // Shown, so exposed: painted first thing (a hidden table window waits for ShowWindow,
        // as paint.rs's visibility has it).
        super::paint::invalidate_all_in(self, hwnd.to_raw());
    }
}

/// The single host window (a RegisterClass class without THESEUS_CLASS_WINDOWS) is made without
/// its creation messages: Windows sends WM_GETMINMAXINFO (a WS_THICKFRAME or overlapped window), WM_NCCREATE, WM_NCCALCSIZE and WM_CREATE,
/// then WM_SIZE (the client size) and WM_MOVE before CreateWindowEx returns; for WS_MAXIMIZE the
/// size is SIZE_MAXIMIZED, and WS_VISIBLE adds WM_SHOWWINDOW, WM_ACTIVATE and WM_SETFOCUS
/// (RollerCoaster Tycoon 2's style has both). A program that
/// takes its client size from that WM_SIZE sees 0 (RollerCoaster Tycoon 2: "Unable to start game
/// in a minimised state", deusex-web issue 1907); THESEUS_CLASS_WINDOWS=1 (wnd.rs) sends them.
/// Sending them here too would change what every title on this path sees, so it is logged instead.
// Wine: dlls/win32u/window.c NtUserCreateWindowEx (WM_GETMINMAXINFO, WM_NCCREATE, WM_NCCALCSIZE, WM_CREATE, "send the size messages": WM_SIZE, WM_MOVE; WS_MAXIMIZE, WS_VISIBLE show)
fn legacy_creation_messages_faked() {
    crate::faked::faked!(
        "user32",
        "CreateWindowEx: a RegisterClass window (single host window) gets no creation messages: WM_GETMINMAXINFO (WS_THICKFRAME or not popup/child), WM_NCCREATE, WM_NCCALCSIZE, WM_CREATE, WM_SIZE, WM_MOVE, and for WS_VISIBLE/WS_MAXIMIZE styles SIZE_MAXIMIZED, WM_SHOWWINDOW, WM_ACTIVATE, WM_SETFOCUS (THESEUS_CLASS_WINDOWS=1 sends them)"
    );
}

/// CreateWindowExA for code inside winapi; a program's call enters in wide.rs.
#[allow(clippy::too_many_arguments)]
pub fn CreateWindowExA(
    ctx: &mut Context,
    dwExStyle: u32, /* WINDOW_EX_STYLE */
    lpClassName: Ptr<u8>,
    lpWindowName: Ptr<u8>,
    dwStyle: u32, /* WINDOW_STYLE */
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    hWndParent: HWND,
    hMenu: HMENU,
    hInstance: HINSTANCE,
    lpParam: Ptr<()>,
) -> HWND {
    create_window_export(
        ctx,
        dwExStyle,
        lpClassName.addr,
        lpWindowName.addr,
        dwStyle,
        X,
        Y,
        nWidth,
        nHeight,
        hWndParent,
        hMenu.into(),
        hInstance,
        lpParam.addr.into(),
        false,
    )
}

/// CreateWindowExW for code inside winapi; a program's call enters in wide.rs.
#[allow(clippy::too_many_arguments)]
pub fn CreateWindowExW(
    ctx: &mut Context,
    dwExStyle: u32, /* WINDOW_EX_STYLE */
    lpClassName: Ptr<u16>,
    lpWindowName: Ptr<u16>,
    dwStyle: u32, /* WINDOW_STYLE */
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    hWndParent: HWND,
    hMenu: HMENU,
    hInstance: HINSTANCE,
    lpParam: Ptr<()>,
) -> HWND {
    create_window_export(
        ctx,
        dwExStyle,
        lpClassName.addr,
        lpWindowName.addr,
        dwStyle,
        X,
        Y,
        nWidth,
        nHeight,
        hWndParent,
        hMenu.into(),
        hInstance,
        lpParam.addr.into(),
        true,
    )
}

/// CreateWindowExA or W (`wide`), with a 64-bit program's whole hMenu (a child's id) and
/// lpParam: the window of a registered class (wnd.rs), else the single host window.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_window_export(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name_at: u32,
    style: u32,
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    parent: HWND,
    menu: u64,
    instance: u32,
    param: u64,
    wide: bool,
) -> HWND {
    let xywh = [X, Y, nWidth.0 as i32, nHeight.0 as i32];
    if let Some(hwnd) = super::wnd::create_window_ex_wide(
        ctx,
        ex_style,
        class,
        name_at,
        style,
        xywh,
        parent.to_raw(),
        menu,
        instance,
        param,
        wide,
    ) {
        return hwnd;
    }
    let Ok(menu) = super::menu::host_create_menu(style, menu as u32) else {
        return HWND::null();
    };
    // (An unreadable or NULL title is empty: issue 1022.)
    let name = if wide {
        super::guestmem::str_w(&ctx.memory, name_at)
    } else {
        super::guestmem::str_a(&ctx.memory, name_at)
    }
    .unwrap_or_default();
    if super::hooks::first_is_unicode(ctx, 5).is_some() {
        // (WH_CBT: the single-window path keeps no window record for a hook to look at.)
        crate::faked::faked!(
            "user32",
            "CreateWindowEx: no HCBT_CREATEWND for a window of a RegisterClass class"
        );
    }
    let hwnd = lock().create_window(CreateWindowArgs {
        name,
        x: X,
        y: Y,
        width: nWidth.value(),
        height: nHeight.value(),
    });
    super::menu::set_host_menu(hwnd.to_raw(), menu);
    legacy_creation_messages_faked();
    hwnd
}

/// Wine: dlls/win32u/window.c NtUserShowWindow (show_window: visibility, then the minimized or
/// maximized state, min_max_for_show).
#[win32_derive::dllexport(nolock)]
pub fn ShowWindow(
    _ctx: &mut Context,
    hWnd: HWND,
    _nCmdShow: u32, /* SHOW_WINDOW_CMD */
) -> bool {
    const WS_MINIMIZE: u32 = 0x2000_0000;
    const WS_MAXIMIZE: u32 = 0x0100_0000;
    // The window's state before (None: not a table window), and its GA_PARENT: a child's
    // parent, else none (the desktop).
    let before = super::wnd::with_window(hWnd, |w| {
        let parent = if w.style & 0x4000_0000 != 0 {
            w.parent
        } else {
            0
        };
        (w.visible, w.style, parent)
    });
    // Wine: dlls/win32u/window.c window_min_maximize: a minimize of the focus window first
    // gives the focus to its parent (a child) or to none, before WS_MINIMIZE and the move
    // (ddraw2.c test_coop_level_mode_set: WM_KILLFOCUS, then WM_WINDOWPOSCHANGING; issue 2412);
    // an already minimized window returns before that (is_iconic: the focus stays; issue 2489).
    // The state change below compares with the style after WM_KILLFOCUS (Wine's old_style is
    // set_window_style_bits' after the focus change), so a handler that minimizes the window
    // itself leaves no second state change (issue 2490).
    let mut old_style = before.map(|b| b.1);
    if let Some((_, style, parent)) = before
        && matches!(_nCmdShow, 2 | 6 | 7 | 11)
        && style & WS_MINIMIZE == 0
        && super::wnd::focus_window() == hWnd.to_raw()
    {
        let parent = if parent == DESKTOP_HWND { 0 } else { parent };
        super::wnd::SetFocus(_ctx, HWND::from_raw(parent));
        old_style = super::wnd::with_window(hWnd, |w| w.style);
    }
    // A restore asks first (WM_QUERYOPEN), and FALSE leaves the window minimized.
    let was_minimized = old_style.is_some_and(|s| s & WS_MINIMIZE != 0);
    if was_minimized
        && matches!(_nCmdShow, 1 | 3 | 4 | 9 | 10)
        && super::wnd::send_to_window(_ctx, hWnd.to_raw(), WM_QUERYOPEN, 0, 0) == 0
    {
        return before.is_some_and(|b| b.0);
    }
    let was_visible = super::set_visible(hWnd, _nCmdShow);
    super::wnd::min_max_for_show(hWnd, _nCmdShow);
    if _nCmdShow != 0 {
        super::take_host_window(_ctx, hWnd.to_raw());
    }
    // A minimize, maximize or restore is a SetWindowPos with SWP_FRAMECHANGED |
    // SWP_STATECHANGED and its messages (issue 1644): WM_WINDOWPOSCHANGING, the client area
    // recomputed (empty while minimized) with the host canvas following it, then
    // WM_WINDOWPOSCHANGED, whose DefWindowProc sends WM_SIZE(SIZE_x). Wine:
    // dlls/win32u/window.c show_window -> window_min_maximize -> NtUserSetWindowPos.
    // That SetWindowPos also activates the window (show_window has no other activation):
    // Some(whether the host window was activated quietly) when it ran.
    let after = super::wnd::with_window(hWnd, |w| w.style);
    let mut state_activated = None;
    if let (Some((visible, _, _)), Some(old), Some(new)) = (before, old_style, after)
        && (old ^ new) & (WS_MINIMIZE | WS_MAXIMIZE) != 0
    {
        state_activated = state_change_window_pos(_ctx, hWnd, _nCmdShow, visible, was_minimized);
        if was_minimized && new & WS_MINIMIZE == 0 {
            super::paint::invalidate_all(hWnd.to_raw());
        }
    }
    // Wine: dlls/win32u/window.c show_window. SW_HIDE: once hidden, the active window has
    // another activated (activate_other_window) and the focus goes back to the parent.
    let mut activated_host = false;
    if let Some((visible, style, parent)) = before {
        let min_max = style & (WS_MINIMIZE | WS_MAXIMIZE) != 0;
        if _nCmdShow == 0 {
            if visible {
                super::activate::leaving(_ctx, hWnd.to_raw());
                if super::wnd::focus_window() == hWnd.to_raw() {
                    let parent = if parent == DESKTOP_HWND { 0 } else { parent };
                    super::wnd::SetFocus(_ctx, HWND::from_raw(parent));
                }
            }
        } else {
            // Nothing to do (`goto done`): SW_SHOW of a shown window; SW_SHOWNORMAL, SW_RESTORE
            // or SW_SHOWDEFAULT of a shown one neither minimized nor maximized; SW_SHOWMAXIMIZED
            // of a shown maximized one; an unknown command. SW_SHOWNOACTIVATE (4), SW_MINIMIZE
            // (6), SW_SHOWMINNOACTIVE (7), SW_SHOWNA (8) and SW_FORCEMINIMIZE (11) don't
            // activate; the rest activate a top-level window (set_window_pos).
            let done = match _nCmdShow {
                5 => visible,
                1 | 9 | 10 => visible && !min_max,
                3 => visible && style & WS_MAXIMIZE != 0,
                4 | 6 | 7 | 8 | 11 => true,
                2 => false,
                _ => true,
            };
            if !done {
                activated_host = match state_activated {
                    Some(a) => a,
                    None => super::activate::activate_shown(_ctx, hWnd.to_raw(), true),
                };
            }
        }
    }
    let is_host = lock().window.as_ref().is_some_and(|w| w.hwnd == hWnd);
    if !is_host {
        return was_visible;
    }
    use super::message::{WM, post_message};
    if _nCmdShow != 0 {
        post_message(hWnd, WM::SHOWWINDOW as u32, 1, 0);
    }
    // The legacy host window (no table window) comes up focused each time; a table window's
    // activation by this call gets them posted in place of the sent ones (activate_shown's
    // quiet activation). Games often wait for activation before running their main loop.
    if (before.is_none() && _nCmdShow != 0) || activated_host {
        post_message(hWnd, WM::ACTIVATEAPP as u32, 1, 0);
        post_message(hWnd, WM::ACTIVATE as u32, 1, 0); // WA_ACTIVE
        post_message(hWnd, WM::SETFOCUS as u32, 0, 0);
    }
    true
}

/// ShowWindow's SetWindowPos for a changed minimized/maximized state (issue 1644), with show_window's
/// flags (Wine: dlls/win32u/window.c show_window): SW_MINIMIZE, SW_SHOWMINNOACTIVE and
/// SW_FORCEMINIMIZE add SWP_NOACTIVATE | SWP_NOZORDER, SW_SHOWNOACTIVATE too; the minimizing
/// commands always SWP_SHOWWINDOW, the others when the window was hidden. A child's restore adds
/// nothing (SWP_STATECHANGED is set). A maximize asks WM_GETMINMAXINFO first (window_min_maximize
/// -> get_min_max_info). ShowWindow itself shows; the move activates (issue 1664). None: no
/// window rect (nothing sent); else whether the host window was activated quietly.
fn state_change_window_pos(
    ctx: &mut Context,
    hwnd: HWND,
    cmd: u32,
    was_visible: bool,
    was_minimized: bool,
) -> Option<bool> {
    const SWP_NOCOPYBITS: u32 = 0x100;
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_FRAMECHANGED: u32 = 0x20;
    const SWP_SHOWWINDOW: u32 = 0x40;
    const SWP_STATECHANGED: u32 = 0x8000;
    crate::faked::faked!(
        "user32",
        "ShowWindow(maximize): the window keeps its rect (a maximize asks WM_GETMINMAXINFO but doesn't take its rect; a minimized window maximized goes to its normal rect); no HCBT_MINMAX hook"
    );
    if cmd == 3 {
        // SW_SHOWMAXIMIZED (SW_MAXIMIZE): Wine's window_min_maximize asks before the move.
        let _ = super::wnd::min_max_info(ctx, hwnd.to_raw());
    }
    let mut flags = SWP_FRAMECHANGED | SWP_STATECHANGED;
    match cmd {
        6 | 7 | 11 => flags |= SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
        2 => flags |= SWP_SHOWWINDOW,
        4 => flags |= SWP_NOACTIVATE | SWP_NOZORDER,
        _ => {}
    }
    if !was_visible {
        flags |= SWP_SHOWWINDOW;
    }
    let Some(r) = super::get_rect(hwnd) else {
        super::wnd::recalc_client(hwnd.to_raw());
        resize_host_to_client(ctx, hwnd);
        return None;
    };
    let mut rect = [
        r.left,
        r.top,
        r.right.wrapping_sub(r.left),
        r.bottom.wrapping_sub(r.top),
    ];
    let minimized = super::IsIconic(ctx, hwnd);
    let other = match (was_minimized, minimized) {
        (false, true) => super::iconic::minimized_rect(hwnd.to_raw()),
        (true, false) => super::iconic::normal_rect(hwnd.to_raw()),
        _ => None,
    };
    if let Some(other) = other {
        rect = other;
        flags |= SWP_NOCOPYBITS;
    }
    super::fullscreen::show_window_state_messages(ctx, hwnd.to_raw(), rect, flags)
}

#[win32_derive::dllexport(nolock)]
pub fn MoveWindow(
    ctx: &mut Context,
    _hWnd: HWND,
    X: i32,
    Y: i32,
    nWidth: i32,
    nHeight: i32,
    bRepaint: bool,
) -> bool {
    let (X, Y, nWidth, nHeight) = window_pos(X, Y, nWidth, nHeight);
    // A minimized window stays at its iconic place (as SetWindowPos; recorded: "top minimized
    // movewindow", user32_64_windows.wine.txt).
    if is_minimized_window(_hWnd) {
        return true;
    }
    // bRepaint: the window is redrawn where it now is (Wine: dlls/win32u/window.c
    // NtUserMoveWindow, SetWindowPos without SWP_NOREDRAW: its area invalidated and erased),
    // any window of the program's.
    let repaint = |hwnd: HWND| {
        if bRepaint {
            super::paint::invalidate_all(hwnd.to_raw());
        }
    };
    let old_client = super::wnd::client_size(_hWnd.to_raw());
    super::set_rect(
        _hWnd,
        RECT {
            left: X,
            top: Y,
            right: X.wrapping_add(nWidth),
            bottom: Y.wrapping_add(nHeight),
        },
    );
    // MoveWindow sizes: the client area is recomputed (Wine: NtUserMoveWindow -> set_window_pos
    // without SWP_NOSIZE -> calc_ncsize).
    super::wnd::recalc_client(_hWnd.to_raw());
    let is_host = {
        let mut st = lock();
        let State {
            window, windows, ..
        } = &mut *st;
        if let Some(window) = window.as_mut().filter(|w| w.hwnd == _hWnd) {
            window.x = X;
            window.y = Y;
            host_size_in(ctx, window, windows, nWidth as u32, nHeight as u32);
            true
        } else {
            false
        }
    };
    if !is_host {
        super::controls::sized(ctx, _hWnd.to_raw(), old_client);
    }
    repaint(_hWnd);
    true
}

/// Wine: dlls/user32/painting.c UpdateWindow: NtUserRedrawWindow(hwnd, NULL, 0,
/// RDW_UPDATENOW | RDW_ALLCHILDREN): WM_PAINT sent now to each window of it needing one.
#[win32_derive::dllexport(nolock)]
pub fn UpdateWindow(ctx: &mut Context, hWnd: HWND) -> bool {
    use super::paint::*;
    if hWnd.is_null() {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    redraw(ctx, hWnd.to_raw(), None, 0, RDW_UPDATENOW | RDW_ALLCHILDREN)
}

/// Wine: dlls/user32/defwnd.c DefWindowProcA (win32u default_window_proc with ansi): the
/// text messages in ANSI, the rest as DefWindowProcW.
fn raw_wm(msg: &Result<WM, u32>) -> u32 {
    match msg {
        Ok(WM::ACTIVATE) => 0x6,
        Ok(WM::SETFOCUS) => 0x7,
        Ok(WM::PAINT) => 0xf,
        Ok(WM::QUIT) => 0x12,
        Ok(WM::SHOWWINDOW) => 0x18,
        Ok(WM::ACTIVATEAPP) => 0x1c,
        Ok(WM::KEYDOWN) => 0x100,
        Ok(WM::KEYUP) => 0x101,
        Ok(WM::CHAR) => 0x102,
        Ok(WM::SYSKEYDOWN) => 0x104,
        Ok(WM::SYSKEYUP) => 0x105,
        Ok(WM::TIMER) => 0x113,
        Ok(WM::MOUSEMOVE) => 0x200,
        Ok(WM::LBUTTONDOWN) => 0x201,
        Ok(WM::LBUTTONUP) => 0x202,
        Ok(WM::RBUTTONDOWN) => 0x204,
        Ok(WM::RBUTTONUP) => 0x205,
        Ok(WM::MBUTTONDOWN) => 0x207,
        Ok(WM::MBUTTONUP) => 0x208,
        Ok(WM::MOUSEWHEEL) => 0x20a,
        Err(r) => *r,
    }
}

/// Default ANSI window procedure without dispatching builtin Static/Button control procs.
// Wine: dlls/user32/defwnd.c DefWindowProcA
pub(super) fn def_window_proc_a_inner(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    // (The text messages aren't WM variants: they come as Err.)
    if let Err(raw) = msg {
        if let Some(r) = default_text_message(ctx, hWnd.to_raw(), raw, wParam, lParam, true) {
            return r;
        }
    }
    def_window_proc_w_inner(ctx, hWnd, msg, wParam, lParam)
}

/// DefWindowProcA for code inside winapi; a program's call enters in wide.rs.
pub fn DefWindowProcA(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    def_window_proc_a_inner(ctx, hWnd, msg, wParam, lParam)
}

/// A string argument of a text message: ANSI (cp1252) or UTF-16, up to its NUL; None when
/// it isn't readable guest memory (Wine's __TRY: nothing done).
pub(crate) fn guest_text(ctx: &Context, addr: u32, ansi: bool) -> Option<Vec<u16>> {
    let mut out = Vec::new();
    let unit = if ansi { 1 } else { 2 };
    // (No length limit, as Wine's: it ends at the NUL, or None past the guest's memory.)
    for i in 0..u32::MAX.checked_div(unit).unwrap_or(0) {
        let at = addr.wrapping_add(i.wrapping_mul(unit));
        let b = crate::guest::bytes(&ctx.memory, at, unit as usize)?;
        let c = match b {
            [a] => crate::kernel32::cp1252_to_unicode(*a),
            [a, b] => u16::from_le_bytes([*a, *b]),
            _ => return None,
        };
        if c == 0 {
            return Some(out);
        }
        out.push(c);
    }
    Some(out)
}

fn to_ansi(text: &[u16]) -> Vec<u8> {
    text.iter()
        .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
        .collect()
}

/// DefWindowProc's window text messages. Wine: dlls/win32u/defwnd.c default_window_proc:
/// WM_NCCREATE sets the text from the CREATESTRUCT's lpszName (TRUE; FALSE without a
/// CREATESTRUCT), WM_SETTEXT sets it (TRUE), WM_GETTEXTLENGTH is its length (in ANSI bytes for
/// an A procedure: win32u_wctomb_size), WM_GETTEXT copies at most wParam - 1 characters and a
/// NUL, its result the characters copied. None: not one of them.
fn default_text_message(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    ansi: bool,
) -> Option<u32> {
    const WM_SETTEXT: u32 = 0x000c;
    const WM_GETTEXT: u32 = 0x000d;
    const WM_GETTEXTLENGTH: u32 = 0x000e;
    const WM_NCCREATE: u32 = 0x0081;
    match msg {
        WM_NCCREATE => {
            if l == 0 {
                return Some(0);
            }
            // The name CreateWindowEx decoded for this window, else the CREATESTRUCT's (a
            // procedure passing on another window's WM_NCCREATE).
            let pending = {
                let mut st = lock();
                match st.windows.creating_title.take() {
                    Some((h, t)) if h == hwnd => Some(t),
                    other => {
                        st.windows.creating_title = other;
                        None
                    }
                }
            };
            let text = pending.or_else(|| {
                let name = super::layout::read_createstruct(ctx, l)
                    .and_then(|cs| u32::try_from(cs[9]).ok())
                    .unwrap_or(0);
                if name < 0x1_0000 {
                    return None; // (none, or IS_INTRESOURCE: set_window_text FALSE)
                }
                guest_text(ctx, name, ansi)
            });
            if let Some(text) = text {
                lock().windows.texts.insert(hwnd, text);
            }
            Some(1)
        }
        WM_SETTEXT => {
            if l != 0 && l < 0x1_0000 {
                return Some(0); // IS_INTRESOURCE: defwnd.c set_window_text FALSE, unchanged
            }
            let text = if l == 0 {
                Vec::new()
            } else {
                match guest_text(ctx, l, ansi) {
                    Some(t) => t,
                    None => {
                        crate::guest::bad_pointer("WM_SETTEXT", l);
                        return Some(0);
                    }
                }
            };
            lock().windows.texts.insert(hwnd, text);
            Some(1)
        }
        WM_GETTEXTLENGTH => {
            let st = lock();
            let text = st
                .windows
                .texts
                .get(&hwnd)
                .map(|t| t.as_slice())
                .unwrap_or(&[]);
            // (cp1252: one byte a character.)
            Some(text.len() as u32)
        }
        WM_GETTEXT => {
            if w == 0 {
                return Some(0);
            }
            let text = lock().windows.texts.get(&hwnd).cloned().unwrap_or_default();
            let n = text.len().min(w.saturating_sub(1) as usize);
            let head = text.get(..n).unwrap_or(&[]);
            let ok = if ansi {
                let mut bytes = to_ansi(head);
                bytes.push(0);
                crate::guest::write_bytes(&mut ctx.memory, l, &bytes)
            } else {
                let mut bytes: Vec<u8> = head.iter().flat_map(|c| c.to_le_bytes()).collect();
                bytes.extend([0, 0]);
                crate::guest::write_bytes(&mut ctx.memory, l, &bytes)
            };
            if !ok {
                crate::guest::bad_pointer("WM_GETTEXT", l);
                return Some(0);
            }
            Some(n as u32)
        }
        _ => None,
    }
}

/// A window text message (WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT) from user32's A or W
/// text functions: sent to the window's procedure (Wine: dlls/user32/win.c GetWindowTextA/W,
/// GetWindowTextLengthA/W, SetWindowTextA/W send it within the process). A procedure that is
/// DefWindowProc (a predefined control's) answers in the caller's A/W; so does a program
/// procedure of the caller's kind. Another one would need Wine's A/W message conversion
/// (dlls/user32/winproc.c), not done here: DefWindowProc's answer instead (faked). Not a
/// window: 0, ERROR_INVALID_WINDOW_HANDLE (SendMessage's).
fn text_message(ctx: &mut Context, hwnd: HWND, msg: u32, w: u32, l: u32, ansi: bool) -> u32 {
    let h = hwnd.to_raw();
    if h == DESKTOP_HWND {
        // Another process's window: no text to read (Wine: NtUserInternalGetWindowText, no
        // message); WM_SETTEXT is still sent, and its DefWindowProc takes it: TRUE (its text
        // isn't kept here).
        return (msg == 0x000c) as u32;
    }
    if !super::wnd::is_window(h) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    }
    let proc_ = lock()
        .windows
        .windows
        .get(&h)
        .map(|w| (w.wndproc, w.unicode));
    let proc_ = proc_.map(|(p, unicode)| {
        let def = p == 0
            || ctx.try_proc_addr(super::DefWindowProcW_stdcall) == Some(p)
            || ctx.try_proc_addr(super::DefWindowProcA_stdcall) == Some(p);
        (def, unicode)
    });
    match proc_ {
        // (A program procedure of the caller's kind: unicode for W, not for A.)
        Some((false, unicode)) if unicode != ansi => super::wnd::send_message(ctx, h, msg, w, l),
        Some((false, _)) => {
            crate::faked::faked!(
                "user32",
                "window text message to a procedure of the other A/W kind: answered by DefWindowProc (no A/W conversion)"
            );
            default_text_message(ctx, h, msg, w, l, ansi).unwrap_or(0)
        }
        Some(_) => default_text_message(ctx, h, msg, w, l, ansi).unwrap_or(0),
        None => {
            // window.rs's legacy host window: its class procedure isn't called for these.
            crate::faked::faked!(
                "user32",
                "window text of window.rs's host window: DefWindowProc's, its procedure not called"
            );
            default_text_message(ctx, h, msg, w, l, ansi).unwrap_or(0)
        }
    }
}

/// Wine: dlls/win32u/defwnd.c handle_control_color: sets text and background colors on `hdc`
/// for the control type (`CTLCOLOR_*`) and returns the corresponding system color brush.
fn handle_control_color(ctx: &mut Context, hdc_raw: u32, ctl_type: u32) -> u32 {
    const CTLCOLOR_EDIT: u32 = 1;
    const CTLCOLOR_LISTBOX: u32 = 2;
    const CTLCOLOR_SCROLLBAR: u32 = 5;
    const COLOR_SCROLLBAR: i32 = 0;
    const COLOR_WINDOW: i32 = 5;
    const COLOR_WINDOWTEXT: i32 = 8;
    const COLOR_3DFACE: i32 = 15;
    const COLOR_3DHILIGHT: i32 = 20;
    let hdc = crate::gdi32::HDC::from_raw(hdc_raw);
    if ctl_type == CTLCOLOR_SCROLLBAR {
        let fg = super::GetSysColor(ctx, COLOR_3DFACE);
        let bk = super::GetSysColor(ctx, COLOR_3DHILIGHT);
        crate::gdi32::SetTextColor(ctx, hdc, fg);
        crate::gdi32::SetBkColor(ctx, hdc, bk);
        return super::GetSysColorBrush(ctx, COLOR_SCROLLBAR);
    }
    let fg = super::GetSysColor(ctx, COLOR_WINDOWTEXT);
    crate::gdi32::SetTextColor(ctx, hdc, fg);
    let bg_index = if ctl_type == CTLCOLOR_EDIT || ctl_type == CTLCOLOR_LISTBOX {
        COLOR_WINDOW
    } else {
        COLOR_3DFACE
    };
    let bk = super::GetSysColor(ctx, bg_index);
    crate::gdi32::SetBkColor(ctx, hdc, bk);
    super::GetSysColorBrush(ctx, bg_index)
}

/// DefWindowProcW for code inside winapi; a program's call enters in wide.rs.
pub fn DefWindowProcW(
    _ctx: &mut Context,
    _hWnd: HWND,
    msg: Result<WM, u32>,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    def_window_proc_w_inner(_ctx, _hWnd, msg, _wParam, _lParam)
}

/// Default Unicode window procedure without dispatching builtin Static/Button control procs.
// Wine: dlls/win32u/defwnd.c default_window_proc
pub(super) fn def_window_proc_w_inner(
    _ctx: &mut Context,
    _hWnd: HWND,
    msg: Result<WM, u32>,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    let raw = raw_wm(&msg);
    if let Err(raw) = msg {
        if let Some(r) = default_text_message(_ctx, _hWnd.to_raw(), raw, _wParam, _lParam, false) {
            return r;
        }
    }
    // A dialog's push button under THE SWITCH's real mode clicks (dialog_canvas::button_proc;
    // switched off, None: the stand-in as before).
    if let Some(r) = super::dialog_canvas::button_proc(_ctx, _hWnd.to_raw(), raw, _wParam, _lParam)
    {
        return r;
    }
    let msg = match msg {
        Ok(msg) => msg,
        // WM_ERASEBKGND: Wine: dlls/win32u/defwnd.c default_window_proc fills the clip box with
        // the class background brush, TRUE if there is one.
        Err(0x14) => return erase_background(_ctx, _hWnd) as u32,
        // WM_CTLCOLOR (0x19) and WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC (0x132..=0x138):
        // Wine: dlls/win32u/defwnd.c handle_control_color.
        Err(0x19) => return handle_control_color(_ctx, _wParam, _lParam >> 16),
        Err(m @ 0x132..=0x138) => {
            return handle_control_color(_ctx, _wParam, m.wrapping_sub(0x132));
        }
        // WM_WINDOWPOSCHANGING: the new size held to the track sizes (Wine:
        // dlls/win32u/defwnd.c handle_window_pos_changing; issue 1664); 0.
        Err(0x46) => {
            super::fullscreen::window_pos_changing(_ctx, _hWnd.to_raw(), _lParam);
            return 0;
        }
        // WM_WINDOWPOSCHANGED: WM_MOVE and WM_SIZE (Wine: dlls/win32u/defwnd.c
        // handle_window_pos_changed). WM_DISPLAYCHANGE: nothing.
        Err(0x47) => {
            super::fullscreen::window_pos_changed(_ctx, _hWnd.to_raw(), _lParam);
            return 0;
        }
        // WM_GETICON / WM_SETICON: Wine: dlls/win32u/defwnd.c get_window_icon / set_window_icon.
        Err(0x7f) => return super::cursoricon::get_window_icon(_ctx, _hWnd.to_raw(), _wParam),
        Err(0x80) => {
            return super::cursoricon::set_window_icon(_ctx, _hWnd.to_raw(), _wParam, _lParam);
        }
        // WM_NCCALCSIZE: the window rect at lParam (NCCALCSIZE_PARAMS' rgrc[0] with wParam TRUE)
        // becomes the client rect; 0 (Wine: dlls/win32u/defwnd.c default_window_proc ->
        // handle_nc_calc_size, which ignores a NULL rect).
        Err(0x83) => {
            let p = Ptr::<RECT>::new(_lParam);
            if _lParam != 0 {
                match p.read(&_ctx.memory) {
                    Some(r) => {
                        let c = super::wnd::nc_calc_size(_hWnd.to_raw(), r);
                        let _ = p.write(&mut _ctx.memory, c);
                    }
                    None => crate::guest::bad_pointer("DefWindowProc(WM_NCCALCSIZE)", _lParam),
                }
            }
            return 0;
        }
        Err(0x7e) => return 0,
        // WM_VKEYTOITEM, WM_CHARTOITEM: -1, the list box's default action (Wine:
        // dlls/win32u/defwnd.c default_window_proc).
        Err(0x2e | 0x2f) => return u32::MAX,
        // WM_CLOSE: the window is destroyed (Wine: dlls/win32u/defwnd.c default_window_proc;
        // Wine user32 cursoricon.c 467-468: the child quits on its WM_DESTROY).
        Err(0x10) => {
            super::wnd::DestroyWindow(_ctx, _hWnd);
            return 0;
        }
        // WM_SYSCOMMAND: Wine: dlls/win32u/defwnd.c handle_sys_command: the WH_CBT hooks'
        // HCBT_SYSCOMMAND first (a nonzero result: 0, nothing done).
        Err(0x112) => {
            const WH_CBT: i32 = 5;
            const HCBT_SYSCOMMAND: i32 = 8;
            if super::hooks::call_hooks(_ctx, WH_CBT, HCBT_SYSCOMMAND, _wParam, _lParam) != 0 {
                return 0;
            }
            // SC_CLOSE: WM_CLOSE sent (Wine: handle_sys_command SC_CLOSE; a dialog's DefDlgProc
            // makes it IDCANCEL).
            const SC_CLOSE: u32 = 0xf060;
            const WM_CLOSE: u32 = 0x0010;
            if _wParam & 0xfff0 == SC_CLOSE {
                return super::wnd::send_message(_ctx, _hWnd.to_raw(), WM_CLOSE, 0, 0);
            }
            crate::faked::faked!(
                "user32",
                "DefWindowProc(WM_SYSCOMMAND): the system command isn't carried out (SC_CLOSE is)"
            );
            return 0;
        }
        // Predefined controls' messages (WM_SETREDRAW, the edit control's EM_*: Unreal's log
        // window appends to one): the controls are empty here.
        Err(0x0b | 0xb0..=0xda) => return 0,
        // SBM_GETSCROLLINFO: the scroll bar control's state (mfc.rs).
        Err(0xea) => {
            return super::mfc::scroll_bar_get_info(_ctx, _hWnd, _lParam).unwrap_or(0);
        }
        Err(WM_QUERYOPEN) => return 1,
        Err(n) => {
            log::warn!("DefWindowProc: unhandled message type {:x}", n);
            return 0;
        }
    };

    // WM_PAINT validates the window (Wine: dlls/win32u/defwnd.c default_window_proc WM_PAINT:
    // BeginPaint/EndPaint).
    if let WM::PAINT = msg {
        if let Some((hdc, _, _)) = super::paint::begin_paint(_ctx, _hWnd.to_raw()) {
            // (EndPaint: the DCE goes back, so an own DC stays and a cache one is reused.)
            super::dce::release_dc(_ctx, HDC::from_raw(hdc), true);
        }
    }
    0
}

/// Logs a class background brush with a hatch or pattern: an erase paints its one colour.
fn plain_background(brush: gdi32::HGDIOBJ) {
    if gdi32::logbrush_of(brush).is_some_and(|lb| lb.style != 0 && lb.style != 1) {
        crate::faked::faked!(
            "user32",
            "class background with a hatched or pattern brush: erased in one colour"
        );
    }
}

/// The window's class background: the legacy class's brush, or a table window's class
/// hbrBackground (a COLOR_* + 1 value, or a brush handle). Wine: dlls/win32u/defwnd.c
/// default_window_proc WM_ERASEBKGND (GetClassLongPtr(GCLP_HBRBACKGROUND)).
fn class_background(ctx: &mut Context, hwnd: HWND) -> Option<COLORREF> {
    if let Some(hbr) = super::wnd::class_brush(hwnd.to_raw()) {
        if hbr == 0 {
            return None;
        }
        if hbr <= COLOR_MENUBAR + 1 {
            let c = super::GetSysColor(ctx, (hbr as i32).wrapping_sub(1));
            return Some(COLORREF::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8));
        }
        plain_background(gdi32::HGDIOBJ::from_raw(hbr));
        return match gdi32::lock().objects.get(gdi32::HGDIOBJ::from_raw(hbr)) {
            Some(gdi32::Object::Brush(brush)) => Some(brush.0.clone()),
            _ => None,
        };
    }
    lock()
        .wndclass
        .as_ref()
        .and_then(|c| c.background.as_ref().map(|b| b.0))
}

/// WM_ERASEBKGND's default: the class background filled into the window, TRUE; FALSE with no
/// background. Only the host window has pixels here: another window's erase is taken as done
/// (faked).
///
/// H88: hold `user32::lock()` across `try_ensure_pixels` and the pixel fill so a concurrent
/// `Window::fit` cannot free or reallocate the pixel buffer underneath.
fn erase_background(ctx: &mut Context, hwnd: HWND) -> bool {
    let Some(color) = class_background(ctx, hwnd) else {
        return false;
    };
    let erased = {
        let mut st = lock();
        match st.window.as_mut() {
            Some(window) if window.hwnd == hwnd => {
                if let Some(pixels) = window.try_ensure_pixels(ctx) {
                    let count = (window.width as usize).saturating_mul(window.height as usize);
                    let px = color.to_pixel();
                    if let Some(bytes) =
                        crate::guest::bytes_mut(&mut ctx.memory, pixels, count.saturating_mul(4))
                    {
                        for p in bytes.chunks_exact_mut(4) {
                            for (d, s) in p.iter_mut().zip(px) {
                                *d = s;
                            }
                        }
                    }
                }
                true
            }
            _ => false,
        }
    };
    if !erased {
        crate::faked::faked!("user32", "WM_ERASEBKGND: only the host window is drawn");
    }
    true
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
pub struct WNDCLASS {
    style: u32,       /* WNDCLASS_STYLES */
    lpfnWndProc: u32, /* WNDPROC */
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: HICON,
    hCursor: HCURSOR,
    hbrBackground: HBRUSH,
    lpszMenuName: u32,
    lpszClassName: u32,
}

pub struct WndClass {
    pub wndproc: runtime::Cont,
    pub background: Option<gdi32::Brush>,
}

impl State {
    pub fn register_class(&mut self, wnd_class: WndClass) -> u16 {
        self.wndclass = Some(wnd_class);
        0
    }
}

/// The last system color (GetSysColor's index 30).
const COLOR_MENUBAR: u32 = 30;

/// COLOR_xxx for GetSysColor etc.
#[derive(Debug, Eq, PartialEq, win32_derive::ABIEnum)]
pub enum COLOR {
    SCROLLBAR = 0,
    BACKGROUND = 1,
    ACTIVECAPTION = 2,
    INACTIVECAPTION = 3,
    MENU = 4,
    WINDOW = 5,
    WINDOWFRAME = 6,
    MENUTEXT = 7,
    WINDOWTEXT = 8,
    CAPTIONTEXT = 9,
    ACTIVEBORDER = 10,
    INACTIVEBORDER = 11,
    APPWORKSPACE = 12,
    HIGHLIGHT = 13,
    HIGHLIGHTTEXT = 14,
    BTNFACE = 15,
    BTNSHADOW = 16,
    GRAYTEXT = 17,
    BTNTEXT = 18,
    INACTIVECAPTIONTEXT = 19,
    BTNHIGHLIGHT = 20,
}

// Wine: dlls/user32/class.c RegisterClassA
#[win32_derive::dllexport(nolock)]
pub fn RegisterClassA(ctx: &mut Context, lpWndClass: Ptr<WNDCLASS>) -> u16 {
    // (A 64-bit program's classes are wnd.rs's: the single-window path reads 32-bit ones and
    // sends no creation messages.)
    if super::wnd::class_windows() || ctx.cpu.long_mode() {
        return super::wnd::register_class(ctx, lpWndClass.addr, false);
    }
    RegisterClassW(ctx, lpWndClass)
}

#[win32_derive::dllexport(nolock)]
pub fn RegisterClassW(ctx: &mut Context, lpWndClass: Ptr<WNDCLASS>) -> u16 {
    if super::wnd::class_windows() || ctx.cpu.long_mode() {
        return super::wnd::register_class(ctx, lpWndClass.addr, true);
    }
    // Wine: dlls/user32/class.c RegisterClassW reads *wc (a bad pointer faults:
    // guest::bad_pointer).
    let Some(wndclass) = lpWndClass.read(&ctx.memory) else {
        crate::guest::bad_pointer("RegisterClass", lpWndClass.addr);
        return 0;
    };
    let background = if wndclass.hbrBackground.is_null() {
        None
    } else if wndclass.hbrBackground.to_raw() <= COLOR_MENUBAR + 1 {
        // A system color value, COLOR_x + 1: system color x (issue 1601: it took x + 1, and
        // stopped at COLOR_BTNHIGHLIGHT). Wine: dlls/win32u/defwnd.c (WM_ERASEBKGND: up to
        // COLOR_MENUBAR + 1, get_sys_color_brush(value - 1)).
        let c = super::GetSysColor(
            ctx,
            (wndclass.hbrBackground.to_raw() as i32).wrapping_sub(1),
        );
        Some(Brush(COLORREF::from_rgb(
            c as u8,
            (c >> 8) as u8,
            (c >> 16) as u8,
        )))
    } else {
        // Wine keeps hbrBackground as given (win32u class.c): a handle that isn't a brush
        // erases nothing (NtGdiFillRgn with it fails), so no background here.
        plain_background(wndclass.hbrBackground);
        match gdi32::lock().objects.get(wndclass.hbrBackground) {
            Some(gdi32::Object::Brush(brush)) => Some(brush.clone()),
            _ => {
                log::warn!(
                    "RegisterClass: hbrBackground {:?} isn't a brush: no background",
                    wndclass.hbrBackground
                );
                None
            }
        }
    };
    let wndproc = ctx.indirect32(wndclass.lpfnWndProc);
    let mut st = lock();
    st.windows.legacy_class = true;
    st.register_class(WndClass {
        wndproc,
        background,
    });
    stub!(1)
}

#[repr(C)]
#[derive(Debug, zerocopy::IntoBytes, zerocopy::Immutable, zerocopy::FromBytes)]
pub struct PAINTSTRUCT {
    hdc: HDC,
    fErase: u32,
    rcPaint: RECT,
    reserved: [u32; 10],
}

/// BeginPaint into a 32-bit PAINTSTRUCT: the export of 32-bit programs (wide.rs), and what our
/// own window procedures call with their 64 bytes, whatever the program's width.
pub fn BeginPaint(ctx: &mut Context, hWnd: HWND, lpPaint: Ptr<PAINTSTRUCT>) -> HDC {
    // Wine: dlls/win32u/dce.c NtUserBeginPaint stores *ps (a bad pointer faults:
    // guest::bad_pointer); checked before anything is painted.
    if !lpPaint.valid(&ctx.memory) {
        crate::guest::bad_pointer("BeginPaint", lpPaint.addr);
        return HDC::null();
    }
    // NtUserBeginPaint: the update region is validated, WM_ERASEBKGND sent if an erase is due
    // (DefWindowProc fills the class background), and rcPaint is the region's box (paint.rs).
    let Some((hdc, rcPaint, erase)) = super::paint::begin_paint(ctx, hWnd.to_raw()) else {
        return HDC::null();
    };
    let hdc = HDC::from_raw(hdc);
    let paint = PAINTSTRUCT {
        hdc,
        fErase: erase as u32,
        rcPaint,
        reserved: [0; 10],
    };
    let _ = lpPaint.write(&mut ctx.memory, paint); // (valid: checked above)
    hdc
}

/// BeginPaint into a 64-bit program's PAINTSTRUCT, 72 bytes: hdc 0 (8), fErase 8, rcPaint 12,
/// then fRestore, fIncUpdate and rgbReserved, all zero (testdata/user32_64_layout.w64.wine.txt).
pub(crate) fn begin_paint64(ctx: &mut Context, hwnd: HWND, at: u32) -> HDC {
    let out = Ptr::<[u32; 18]>::new(at);
    if !out.valid(&ctx.memory) {
        crate::guest::bad_pointer("BeginPaint", at);
        return HDC::null();
    }
    let Some((hdc, rc, erase)) = super::paint::begin_paint(ctx, hwnd.to_raw()) else {
        return HDC::null();
    };
    let handle = crate::guest::handle64(hdc);
    let paint: [u32; 18] = [
        handle as u32,
        (handle >> 32) as u32,
        erase as u32,
        rc.left as u32,
        rc.top as u32,
        rc.right as u32,
        rc.bottom as u32,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    let _ = out.write(&mut ctx.memory, paint); // (valid: checked above)
    HDC::from_raw(hdc)
}

/// (A 64-bit program's PAINTSTRUCT has its hdc at 0 too, and nothing else is read.)
#[win32_derive::dllexport(nolock)]
pub fn EndPaint(ctx: &mut Context, _hWnd: HWND, lpPaint: Ptr<PAINTSTRUCT>) -> bool {
    // Wine: dlls/win32u/dce.c NtUserEndPaint: NULL is FALSE; it reads ps->hdc (a bad pointer
    // faults: guest::bad_pointer).
    if lpPaint.addr == 0 {
        return false;
    }
    let Some(paint) = lpPaint.read(&ctx.memory) else {
        crate::guest::bad_pointer("EndPaint", lpPaint.addr);
        return false;
    };
    // (flush_window_surfaces: what was drawn shows.) release_dc(hwnd, ps->hdc, TRUE).
    super::dce::release_dc(ctx, paint.hdc, true);
    flush_host_window(ctx);
    true
}

// Wine: dlls/user32/painting.c GetDC (win32u dce.c NtUserGetDC): NULL is the screen's
// (DCX_CACHE | DCX_WINDOW), a window's is got with DCX_USESTYLE (dce.rs: its own, its class's
// or a cache DC).
#[win32_derive::dllexport(nolock)]
pub fn GetDC(ctx: &mut Context, hWnd: HWND) -> HDC {
    if hWnd.is_null() {
        return super::dce::get_dc_ex(ctx, 0, 0, super::dce::DCX_CACHE | super::dce::DCX_WINDOW);
    }
    super::dce::get_dc_ex(ctx, hWnd.to_raw(), 0, super::dce::DCX_USESTYLE)
}

/// A display DC (GetDC(NULL)'s): a memory DC that is OBJ_DC, whose visible area is the screen.
fn display_dc(ctx: &mut Context) -> HDC {
    let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.display = true;
    }
    hdc
}

/// A new DC for a DCE of `hwnd` (dce.rs): one drawing into the window's surface, which
/// ReleaseDC (or a message wait, flush_window_surfaces) shows. Holds `user32::STATE` (35) while
/// taking `gdi32::STATE` (36) so a concurrent `Window::fit` cannot free `pixels` before the DC
/// is registered in `gdi.dcs` (H55).
pub(crate) fn new_window_dc(ctx: &mut Context, hwnd: u32) -> HDC {
    if hwnd == 0 || hwnd == DESKTOP_HWND {
        // The screen: only used as a reference DC (device caps, CreateDIBSection), so a
        // memory DC will do; a display DC all the same (GetObjectType: OBJ_DC, as Wine's).
        return display_dc(ctx);
    }
    let mut st = lock();
    if let Some(window) = st.window.as_mut() {
        let Some(pixels) = window.try_ensure_pixels(ctx) else {
            drop(st);
            // No canvas: a DC that clips everything.
            let mut gdi = gdi32::lock();
            let bitmap = gdi32::Bitmap::new_simple(0, 0, 0);
            let (hbitmap, bitmap) = gdi.new_bitmap_handle(bitmap);
            let mut dc = DC::new(hbitmap, bitmap);
            dc.hwnd = hwnd;
            return gdi.dcs.add(dc);
        };
        let bitmap = gdi32::Bitmap::new_simple(window.width, window.height, pixels);
        let mut gdi = gdi32::lock();
        let (hbitmap, bitmap) = gdi.new_bitmap_handle(bitmap);
        let mut dc = DC::new(hbitmap, bitmap);
        dc.hwnd = hwnd;
        return gdi.dcs.add(dc);
    }
    drop(st);
    // No host window yet: a reference DC (nothing is shown).
    crate::faked::faked!(
        "user32",
        "GetDC of a window before the host window: a DC with no pixels (its visible area is the window's client area)"
    );
    let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.hwnd = hwnd;
    }
    hdc
}

/// A kept DC (an own, class or reused cache DC) follows its window's pixels: a resized host
/// window has new ones. Holds `user32::STATE` (35) while taking `gdi32::STATE` (36) so a
/// concurrent `Window::fit` cannot free `pixels` between reading it and installing it on the DC.
pub(crate) fn refresh_window_dc(ctx: &mut Context, hdc: HDC, hwnd: u32) {
    if hwnd == 0 || hwnd == DESKTOP_HWND {
        return;
    }
    // Wine: dlls/win32u/dce.c update_visible_region -> set_visible_region stores this window's
    // client rectangle as the DC's vis_rect and redoes the DC's transforms (DC_UpdateXforms): a
    // right-to-left layout mirrors across this window's client width, whether the window or
    // the host moved, and whatever the pixels do.
    let client = client_rect_of(HWND::from_raw(hwnd));
    let mut st = lock();
    let host_buf = st.window.as_mut().map(|window| {
        match window.try_ensure_pixels(ctx) {
            Some(pixels) => (window.width, window.height, pixels),
            // No canvas: a bitmap that clips everything, not the one the DC had (freed
            // when the window was resized).
            None => (0, 0, 0),
        }
    });
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return;
    };
    dc.mapping.vis_width = client.right.wrapping_sub(client.left);
    let Some((ww, wh, pixels)) = host_buf else {
        return;
    };
    if !dc.display
        && dc.bitmap.1.width == ww
        && dc.bitmap.1.height == wh
        && dc.bitmap.1.pixels == pixels
    {
        return;
    }
    let bitmap = gdi32::Bitmap::new_simple(ww, wh, pixels);
    let (hbitmap, bitmap) = gdi.new_bitmap_handle(bitmap);
    if let Some(dc) = gdi.dcs.get_mut(hdc) {
        dc.bitmap = (hbitmap, bitmap);
        dc.display = false;
    }
}

/// GetWindowDC: a DC for the whole window, frame included. Our windows have no non-client
/// area, so it is the client DC GetDC gives (the same window, the same pixel format).
// Wine: dlls/user32/painting.c GetWindowDC (NtUserGetDCEx with DCX_USESTYLE | DCX_WINDOW)
// provenance: wine-informed dlls/user32/painting.c GetWindowDC
#[win32_derive::dllexport(nolock)]
pub fn GetWindowDC(ctx: &mut Context, hWnd: HWND) -> HDC {
    // NULL is the screen's (GetDC's too); a handle that isn't a window gets none (Wine:
    // NtUserGetDCEx fails for an invalid hwnd). A window with no host window yet has no
    // pixels to draw into: none, reported.
    if !hWnd.is_null() && hWnd.to_raw() != DESKTOP_HWND {
        if !window_exists(hWnd.to_raw()) {
            return HDC::null();
        }
        if lock().window.is_none() {
            crate::faked::faked!(
                "user32",
                "GetWindowDC of a window before the host window exists: no DC"
            );
            return HDC::null();
        }
    }
    super::dce::get_dc_ex(
        ctx,
        hWnd.to_raw(),
        0,
        super::dce::DCX_USESTYLE | super::dce::DCX_WINDOW,
    )
}

/// Whether `hwnd` is a live window: one CreateWindowEx registered, or the host window
/// (HWND 1) made for a window whose class isn't registered, or for a layer with no Win32
/// window (sdl2).
pub fn window_exists(hwnd: u32) -> bool {
    let st = lock();
    st.windows.windows.contains_key(&hwnd) || (hwnd == 1 && st.window.is_some())
}

#[win32_derive::dllexport(nolock)]
pub fn ReleaseDC(ctx: &mut Context, hWnd: HWND, hDC: HDC) -> i32 {
    // Wine: dlls/win32u/dce.c NtUserReleaseDC -> release_dc: TRUE for a DCE in use (whatever
    // window is named), FALSE for anything else (0, a released cache DC, a memory DC). What was
    // drawn shows (the screen's DC has no window to show: Deus Ex's launcher releases one
    // before it has a window).
    if !hWnd.is_null() && hWnd.to_raw() != DESKTOP_HWND {
        flush_host_window(ctx);
    }
    super::dce::release_dc(ctx, hDC, false) as i32
}

#[win32_derive::dllexport(nolock)]
pub fn InvalidateRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>, bErase: bool) -> bool {
    // Wine: dlls/win32u/dce.c NtUserInvalidateRect: RDW_INVALIDATE (| RDW_ERASE); a null hWnd
    // (the Dark Engine, leaving a DirectDraw mode) invalidates and erases every window.
    use super::paint::*;
    let rect = if lpRect.addr == 0 {
        None
    } else {
        lpRect.read(&ctx.memory)
    };
    if hWnd.is_null() {
        let flags = RDW_ALLCHILDREN | RDW_INVALIDATE | RDW_FRAME | RDW_ERASE | RDW_ERASENOW;
        return redraw(ctx, 0, None, 0, flags);
    }
    let flags = RDW_INVALIDATE | if bErase { RDW_ERASE } else { 0 };
    redraw(ctx, hWnd.to_raw(), rect, 0, flags)
}

/// The desktop window: a handle of its own whose rect (GetWindowRect, GetClientRect) is the
/// screen, DESKTOP_SIZE, the display mode Direct3D 9 reports too. A program that centers its
/// window on the desktop reads that rect, and Halo also keeps only display modes smaller than it
/// for a windowed game (0x4b8d50): with a null handle it got no rect (its mode list came out
/// empty, and a 0x0 window), and with a 640x480 desktop no mode is smaller.
pub const DESKTOP_HWND: u32 = 0x1_0010;
pub const DESKTOP_SIZE: (u32, u32) = (1920, 1080);

/// The desktop window's size: the screen's when THESEUS_SCREEN sets it (on Windows the desktop
/// window is the screen: Wine's dlls/win32u/sysparams.c get_virtual_screen_rect), else
/// DESKTOP_SIZE, which stays apart from the 1024x768 default screen (faked; theseus branch
/// desktop-unify-fixes makes them one, pending a decision on the default).
pub fn desktop_size() -> (u32, u32) {
    if host::env_var("THESEUS_SCREEN").is_some() {
        screen()
    } else {
        DESKTOP_SIZE
    }
}

pub fn desktop_rect() -> RECT {
    let (w, h) = desktop_size();
    RECT::from_size(w, h)
}

// Wine: dlls/user32/win.c GetDesktopWindow
#[win32_derive::dllexport(nolock)]
pub fn GetDesktopWindow(_ctx: &mut Context) -> HWND {
    HWND::from_raw(DESKTOP_HWND)
}

/// Wine: dlls/win32u/window.c get_client_rect (client_rect_of's rectangle; invalid window is
/// FALSE with ERROR_INVALID_WINDOW_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn GetClientRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>) -> bool {
    let raw = hWnd.to_raw();
    if raw != DESKTOP_HWND && !super::wnd::is_window(raw) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    let rect = client_rect_of(hWnd);
    lpRect.write(&mut ctx.memory, rect).is_some()
}

/// GetClientRect's rectangle: the desktop's; a known window's client area (its window rect less
/// its frame, the host window's too); the legacy host window's (its guest size, or the canvas,
/// which follows a DirectDraw display-mode change); 640x480 before there is one. Window DCs' visible area (gdi32 GetClipBox) uses it too.
pub(crate) fn client_rect_of(hWnd: HWND) -> RECT {
    if hWnd.to_raw() == DESKTOP_HWND {
        desktop_rect()
    } else {
        let st = lock();
        if let Some((w, h)) = super::wnd::client_size_in(&st.windows, hWnd.to_raw()) {
            // A window of the program's, the host window too: its client area, the window less its
            // frame (wnd::recalc_client). Wine: dlls/win32u/window.c get_client_rect.
            RECT::from_size(w as u32, h as u32)
        } else {
            match st.window.as_ref() {
                Some(w) => match w.guest_size {
                    Some((gw, gh)) => RECT::from_size(gw, gh),
                    None => w.rect(),
                },
                // No window yet (a null handle): 640x480, the size a default window gets
                // (default_window_size). The Dark Engine asks before it makes its window.
                None => RECT {
                    left: 0,
                    top: 0,
                    right: 640,
                    bottom: 480,
                },
            }
        }
    }
}

#[win32_derive::dllexport(nolock)]
pub fn SetWindowPos(
    ctx: &mut Context,
    hWnd: HWND,
    hWndInsertAfter: u32,
    X: i32,
    Y: i32,
    cx: i32,
    cy: i32,
    uFlags: u32,
) -> bool {
    // Wine: dlls/win32u/window.c set_window_pos: SWP_SHOWWINDOW shows the window at its new
    // rect, so all of it, newly exposed area included, is painted (the review of issue 1025:
    // shown first, a hidden 0x0 window sized and shown in one call was never painted).
    // SWP_NOACTIVATE shows without activating.
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_SHOWWINDOW: u32 = 0x40;
    if !set_window_pos(ctx, hWnd, hWndInsertAfter, X, Y, cx, cy, uFlags) {
        return false;
    }
    const SWP_HIDEWINDOW: u32 = 0x80;
    if uFlags & SWP_SHOWWINDOW != 0 {
        let cmd = if uFlags & SWP_NOACTIVATE != 0 { 8 } else { 5 }; // SW_SHOWNA, SW_SHOW
        super::set_visible(hWnd, cmd);
        super::take_host_window(ctx, hWnd.to_raw());
    }
    // Wine: dlls/win32u/window.c set_window_pos: without SWP_NOACTIVATE (or SWP_HIDEWINDOW), a
    // child window is sent WM_CHILDACTIVATE (DefMDIChildProc activates on it; issue 1805), and a
    // top-level window that isn't minimized is made the foreground one.
    if uFlags & (SWP_NOACTIVATE | SWP_HIDEWINDOW) == 0 {
        const WS_CHILD: u32 = 0x4000_0000;
        const WS_POPUP: u32 = 0x8000_0000;
        const WM_CHILDACTIVATE: u32 = 0x0022;
        let h = hWnd.to_raw();
        let child = super::activate::style_vis(h)
            .is_some_and(|(style, _)| style & (WS_CHILD | WS_POPUP) == WS_CHILD);
        if child {
            super::wnd::send_message(ctx, h, WM_CHILDACTIVATE, 0, 0);
        } else {
            super::activate::activate_shown(ctx, h, false);
        }
    }
    true
}

/// SetWindowPos but for SWP_SHOWWINDOW.
#[allow(clippy::too_many_arguments)]
pub(super) fn set_window_pos(
    ctx: &mut Context,
    hWnd: HWND,
    _hWndInsertAfter: u32,
    X: i32,
    Y: i32,
    cx: i32,
    cy: i32,
    uFlags: u32,
) -> bool {
    // Wine: dlls/win32u/window.c NtUserSetWindowPos (its size and position checks, window_pos).
    // Moves and resizes like MoveWindow (programs change resolution this way, e.g. UE1's
    // SetRes); z-order, activation and frame changes don't apply to the single window.
    const SWP_NOSIZE: u32 = 0x1;
    const SWP_NOMOVE: u32 = 0x2;
    // A handle that isn't a window: FALSE, ERROR_INVALID_WINDOW_HANDLE (NtUserSetWindowPos's
    // get_full_window_handle/is_window check).
    if !super::wnd::is_window(hWnd.to_raw()) {
        crate::kernel32::set_last_error(1400);
        return false;
    }
    // Wine: dlls/win32u/window.c set_window_pos: SWP_HIDEWINDOW clears WS_VISIBLE, at the old
    // rect (what it covered is exposed), with or without a move or size (issue 1025: it was
    // ignored). SWP_SHOWWINDOW: SetWindowPos, once the rect is the new one.
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_SHOWWINDOW: u32 = 0x40;
    const SWP_HIDEWINDOW: u32 = 0x80;
    const WS_EX_TOPMOST: u32 = 0x8;
    // Wine: dlls/win32u/window.c set_window_pos: hWndInsertAfter must be a sibling: no window
    // is FALSE (ERROR_INVALID_WINDOW_HANDLE, GetAncestor's), another parent's child is TRUE
    // with nothing done.
    if uFlags & SWP_NOZORDER == 0 && !matches!(_hWndInsertAfter, 0 | 1 | 0xffff_fffe | 0xffff_ffff)
    {
        let parent_of = |h: u32| super::wnd::with_window(HWND::from_raw(h), |w| w.parent);
        let Some(after_parent) = parent_of(_hWndInsertAfter) else {
            crate::kernel32::set_last_error(1400);
            return false;
        };
        if parent_of(hWnd.to_raw()) != Some(after_parent) {
            return true;
        }
    }
    if uFlags & (SWP_SHOWWINDOW | SWP_HIDEWINDOW) == SWP_HIDEWINDOW {
        super::set_visible(hWnd, 0); // SW_HIDE
    }
    // HWND_TOPMOST (-1) and HWND_NOTOPMOST (-2) set and clear WS_EX_TOPMOST (Wine:
    // dlls/win32u/window.c set_window_pos -> the server's z-order update keeps the bit). The
    // sibling order (wnd.rs set_z_order): HWND_TOP, HWND_BOTTOM or after a sibling.
    if uFlags & SWP_NOZORDER == 0 {
        match _hWndInsertAfter {
            0xffff_ffff => {
                super::wnd::update_ex_style(hWnd.to_raw(), WS_EX_TOPMOST, 0);
                crate::faked::faked!(
                    "user32",
                    "SetWindowPos(HWND_TOPMOST): to the top, but there's no topmost band (later windows can go above it)"
                );
                super::wnd::set_z_order(hWnd.to_raw(), 0);
            }
            0xffff_fffe => {
                super::wnd::update_ex_style(hWnd.to_raw(), 0, WS_EX_TOPMOST);
                crate::faked::faked!(
                    "user32",
                    "SetWindowPos(HWND_NOTOPMOST): the order is unchanged (no topmost band to leave)"
                );
            }
            after => super::wnd::set_z_order(hWnd.to_raw(), after),
        }
    }
    // Wine: dlls/win32u/window.c calc_ncsize: the client area is recomputed when the window is
    // sized or SWP_FRAMECHANGED is given (a style change takes effect then).
    const SWP_FRAMECHANGED: u32 = 0x20;
    let recalc = uFlags & (SWP_FRAMECHANGED | SWP_NOSIZE) != SWP_NOSIZE;
    if uFlags & (SWP_NOSIZE | SWP_NOMOVE) == SWP_NOSIZE | SWP_NOMOVE {
        if recalc {
            super::wnd::recalc_client(hWnd.to_raw());
            resize_host_to_client(ctx, hWnd);
        }
        return true;
    }
    // Every known window keeps its rect (GetWindowRect), the host window's or not.
    let known = super::get_rect(hWnd);
    let old_client = super::wnd::client_size(hWnd.to_raw());
    // A minimized window stays at its iconic place whatever position and size are asked for
    // (recorded: "top minimized setwindowpos"); only a state change (SWP_STATECHANGED) moves
    // it.
    const SWP_STATECHANGED: u32 = 0x8000;
    let minimized = is_minimized_window(hWnd);
    let uFlags = if minimized && uFlags & SWP_STATECHANGED == 0 {
        uFlags | SWP_NOMOVE | SWP_NOSIZE
    } else {
        uFlags
    };
    if let Some(old) = known {
        let (x, y) = if uFlags & SWP_NOMOVE != 0 {
            (old.left, old.top)
        } else {
            (X, Y)
        };
        let (w, h) = if uFlags & SWP_NOSIZE != 0 {
            (
                old.right.wrapping_sub(old.left),
                old.bottom.wrapping_sub(old.top),
            )
        } else {
            (cx, cy)
        };
        let (x, y, w, h) = window_pos(x, y, w, h);
        super::set_rect(
            hWnd,
            RECT {
                left: x,
                top: y,
                right: x.wrapping_add(w),
                bottom: y.wrapping_add(h),
            },
        );
        if recalc {
            super::wnd::recalc_client(hWnd.to_raw());
        }
        super::controls::sized(ctx, hWnd.to_raw(), old_client);
    }
    let mut st = lock();
    let State {
        window, windows, ..
    } = &mut *st;
    let Some(window) = window.as_mut().filter(|w| w.hwnd == hWnd) else {
        return true;
    };
    // Minimizing changes what the program sees, not our host window: it stays as it is.
    if minimized {
        window.guest_size = Some((0, 0));
        return true;
    }
    // A table window's rect was set above (its size kept by SWP_NOSIZE: the window's, frame
    // included, not the canvas's, which is its client area; review r1 (1)). The legacy host
    // (no table entry, no frame) takes its size from the canvas.
    let (x, y, w, h) = if known.is_some()
        && let Some(r) = windows.windows.get(&hWnd.to_raw()).map(|w| w.rect)
    {
        (
            r.left,
            r.top,
            r.right.wrapping_sub(r.left),
            r.bottom.wrapping_sub(r.top),
        )
    } else {
        let (x, y) = if uFlags & SWP_NOMOVE != 0 {
            (window.x, window.y)
        } else {
            (X, Y)
        };
        let (w, h) = if uFlags & SWP_NOSIZE != 0 {
            // (The program's size: a 0x0 it gave stays 0x0.)
            window.guest_size.unwrap_or((window.width, window.height))
        } else {
            (cx as u32, cy as u32)
        };
        let (x, y, w, h) = window_pos(x, y, w as i32, h as i32);
        if let Some(wi) = windows.windows.get_mut(&hWnd.to_raw()) {
            wi.rect = RECT {
                left: x,
                top: y,
                right: x.wrapping_add(w),
                bottom: y.wrapping_add(h),
            };
        }
        (x, y, w, h)
    };
    (window.x, window.y) = (x, y);
    host_size_in(ctx, window, windows, w as u32, h as u32);
    true
}

/// SWP_FRAMECHANGED without a move or size: the host canvas follows the new client area.
fn resize_host_to_client(ctx: &mut Context, hwnd: HWND) {
    let minimized = is_minimized_window(hwnd);
    let mut st = lock();
    let State {
        window, windows, ..
    } = &mut *st;
    let Some(r) = windows.windows.get(&hwnd.to_raw()).map(|w| w.rect) else {
        return;
    };
    let Some(window) = window.as_mut().filter(|w| w.hwnd == hwnd) else {
        return;
    };
    if minimized {
        window.guest_size = Some((0, 0));
        return;
    }
    let (w, h) = (
        r.right.wrapping_sub(r.left).max(0) as u32,
        r.bottom.wrapping_sub(r.top).max(0) as u32,
    );
    host_size_in(ctx, window, windows, w, h);
}

fn is_minimized_window(hwnd: HWND) -> bool {
    super::wnd::with_window(hwnd, |w| w.style & 0x2000_0000 != 0) == Some(true)
}

/// Wine: dlls/win32u/window.c SetWindowPos's checks (NtUserMoveWindow goes there too): the
/// position within -32768..=32767, the size within 0..=32767.
fn window_pos(x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    (
        x.clamp(-32768, 32767),
        y.clamp(-32768, 32767),
        w.clamp(0, 32767),
        h.clamp(0, 32767),
    )
}

/// The host window takes the program's size; one 0 wide or high can't be shown, and would
/// leave the cursor and input code a window of no pixels, so the host keeps its size and the
/// program's is what GetClientRect reports (Halo moves its window to 0x0 while changing video
/// modes).
fn host_size_in(
    ctx: &mut Context,
    window: &mut Window,
    windows: &mut super::Windows,
    w: u32,
    h: u32,
) {
    super::vulkan::frame_in(window, windows);
    let (w, h) = canvas_size_in(window, windows, w, h);
    if w == 0 || h == 0 {
        log::warn!(
            "window size {w}x{h}: the host window stays {}x{}",
            window.width,
            window.height
        );
        window.guest_size = Some((w, h));
    } else if (w, h) != (window.width, window.height) {
        window.fit(ctx, w, h);
    } else {
        window.guest_size = None;
    }
}

/// The host canvas for a host window sized `w`x`h`: its client area (the window less its frame,
/// wnd::client_size), or, while a display mode's canvas is up (Window::mode_pinned) or
/// DirectDraw's exclusive window is being fit to the mode (fullscreen::covering_mode), the
/// window's size, as before the frame existed: the hosted canvas shows the game's surface, not
/// a frame around a smaller client area (faked, differs: logged once per window).
pub(crate) fn canvas_size_in(
    window: &Window,
    windows: &mut super::Windows,
    w: u32,
    h: u32,
) -> (u32, u32) {
    let hwnd = window.hwnd.to_raw();
    let Some((cw, ch)) = super::wnd::client_size_in(windows, hwnd) else {
        return (w, h);
    };
    let (cw, ch) = (cw as u32, ch as u32);
    if !window.mode_pinned() && !super::fullscreen::covering_mode() {
        return (cw, ch);
    }
    if (cw, ch) != (w, h) && windows.canvas_differs.insert(hwnd) {
        log::info!("host window {hwnd:#x}: canvas {w}x{h} (the display mode's), client {cw}x{ch}");
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "under a display mode the host canvas is the window's size, not its client area (the frame isn't shown)"
        );
    }
    (w, h)
}

/// Not kept; logged (a program's own error and log windows say what went wrong this way).
#[win32_derive::dllexport(nolock)]
pub fn SetWindowTextA(ctx: &mut Context, hWnd: HWND, lpString: Ptr<u8>) -> bool {
    // Wine: dlls/user32/win.c SetWindowTextA: WM_SETTEXT (a broadcast handle: FALSE,
    // ERROR_INVALID_PARAMETER).
    // is_broadcast: HWND_BROADCAST or HWND_TOPMOST (-1)
    if matches!(hWnd.to_raw(), 0xffff | 0xffff_ffff) {
        crate::kernel32::set_last_error(87);
        return false;
    }
    if let Some(text) = guest_text(ctx, lpString.addr, true).filter(|_| lpString.addr != 0) {
        let text = String::from_utf16_lossy(&text);
        if !text.trim().is_empty() {
            log::info!("SetWindowText({:#x}): {}", hWnd.to_raw(), text.trim_end());
        }
    }
    text_message(ctx, hWnd, 0x000c, 0, lpString.addr, true) != 0
}

/// The cursor SetCursor last set (nothing is drawn: the host shows its own).
static CURSOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Whether SetCursor was called yet (Wine: win32u/cursoricon.c has_set_cursor).
static HAS_SET_CURSOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `h` is one of the cursor and icon handles this user32 hands out: LoadCursor/LoadIcon/
/// LoadImage's 0xc_0000 | id, CreateCursor/CreateIcon's and LoadCursorFromFile's 0xd_xxxx.
fn is_cursor_handle(h: u32) -> bool {
    matches!(h >> 16, 0xc | 0xd) || super::cursor_file::is_file_cursor(h)
}

/// Wine: dlls/win32u/cursoricon.c NtUserSetCursor: a handle that isn't a cursor fails (the
/// server's set_cursor: NULL, ERROR_INVALID_CURSOR_HANDLE) and keeps the cursor; NULL hides it.
#[win32_derive::dllexport(nolock)]
pub fn SetCursor(_ctx: &mut Context, hCursor: u32) -> u32 {
    const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;
    HAS_SET_CURSOR.store(true, std::sync::atomic::Ordering::Relaxed);
    if hCursor != 0 && (!is_cursor_handle(hCursor) || super::cursoricon::is_freed(hCursor)) {
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return 0;
    }
    let old = CURSOR.swap(hCursor, std::sync::atomic::Ordering::Relaxed);
    // A destroyed icon isn't answered (NtUserSetCursor: get_icon_ptr of the old one fails).
    if super::cursoricon::is_freed(old) {
        0
    } else {
        old
    }
}

/// Wine: dlls/win32u/cursoricon.c NtUserGetCursor: before the first SetCursor, the IDC_WAIT
/// cursor (LoadImage's shared one: LoadCursor's handle here).
#[win32_derive::dllexport(nolock)]
pub fn GetCursor(_ctx: &mut Context) -> u32 {
    const IDC_WAIT: u32 = 32514;
    if !HAS_SET_CURSOR.load(std::sync::atomic::Ordering::Relaxed) {
        return super::cursoricon::intern_standin(
            0,
            Some(super::cursoricon::StandInName::Id(IDC_WAIT)),
            false,
            0,
            0,
            IDC_WAIT,
        );
    }
    CURSOR.load(std::sync::atomic::Ordering::Relaxed)
}

/// Where the host canvas's (0,0) is on the screen. While the canvas shows the host window's
/// client area (a windowed program, a DDSCL_NORMAL primary's included: ddraw present_origin),
/// that client area's screen origin, so screen = canvas + it; while the canvas is the screen (a
/// display mode's canvas, DirectDraw's exclusive window being fit to the mode, exclusive
/// DirectDraw: the primary is the screen, or a fullscreen Direct3D 8/9 device: its back buffer
/// is), (0,0). The cursor (input.mouse) and DirectInput
/// stay in canvas coordinates; GetCursorPos, SetCursorPos, MSG.pt and GetMessagePos convert.
pub(crate) fn canvas_origin_in(st: &State) -> (i32, i32) {
    let Some(w) = st.window.as_ref() else {
        return (0, 0);
    };
    canvas_origin_of_in(st, w.hwnd.to_raw(), w.mode_canvas)
}

pub(crate) fn canvas_origin_of_in(st: &State, hwnd: u32, mode_canvas: bool) -> (i32, i32) {
    if mode_canvas
        || super::fullscreen::covering_mode()
        || crate::ddraw::another_exclusive(0)
        || FULLSCREEN_DEVICE.load(std::sync::atomic::Ordering::Relaxed) != 0
    {
        return (0, 0);
    }
    super::wnd::client_offset_in(st, hwnd).unwrap_or((0, 0))
}

pub(crate) fn canvas_origin() -> (i32, i32) {
    canvas_origin_in(&lock())
}

/// Wine: dlls/win32u/input.c NtUserSetCursorPos: the cursor goes to the screen point (X, Y).
#[win32_derive::dllexport(nolock)]
pub fn SetCursorPos(_ctx: &mut Context, X: i32, Y: i32) -> bool {
    // We can't warp the host's cursor, but tracking where the app put it keeps
    // GetCursorPos and DirectInput's relative motion consistent with each other.
    let mut st = lock();
    let (ox, oy) = canvas_origin_in(&st);
    let (x, y) = super::cursor_clip::hold_canvas((ox, oy), X.wrapping_sub(ox), Y.wrapping_sub(oy));
    st.input.mouse.warp(x, y);
    true
}

#[win32_derive::dllexport(nolock)]
pub fn GetCursorPos(ctx: &mut Context, lpPoint: Ptr<POINT>) -> bool {
    crate::user32::pump_host_input();
    let (x, y, ox, oy) = {
        let st = lock();
        let (x, y) = (st.input.mouse.x, st.input.mouse.y);
        let (ox, oy) = canvas_origin_in(&st);
        (x, y, ox, oy)
    };
    host::note_cursor(x, y);
    // Wine: dlls/win32u/input.c NtUserGetCursorPos: screen coordinates.
    let written = lpPoint
        .write(
            &mut ctx.memory,
            POINT {
                x: x.wrapping_add(ox),
                y: y.wrapping_add(oy),
            },
        )
        .is_some();
    if !written {
        // (Wine: dlls/user32/tests/input.c test_SetCursorPos, ERROR_NOACCESS for NULL.)
        crate::kernel32::set_last_error(998);
    }
    written
}

/// Wine: dlls/win32u/input.c NtUserGetCursorInfo: a null pointer fails; otherwise the global
/// cursor: the foreground thread input's (get_shared_input(0): its cursor, CURSOR_SHOWING while
/// its ShowCursor count is >= 0), and with no foreground input hCursor 0 and CURSOR_SHOWING;
/// then the cursor's screen position (GetCursorPos). Like Wine, cbSize isn't checked. The cursor
/// and the count are the process's here (one thread input for all threads), so the foreground
/// input is the process's whenever one of its windows is the foreground one: a SetCursor without
/// a foreground window doesn't change the global cursor (Wine dlls/user32/tests/cursoricon.c
/// test_SetCursor: "global cursor doesn't change since we don't have a window").
#[win32_derive::dllexport(nolock)]
pub fn GetCursorInfo(ctx: &mut Context, pci: u32) -> bool {
    const CURSOR_SHOWING: u32 = 1;
    if pci == 0 {
        return false;
    }
    // As Wine: hCursor and flags first, then the position (GetCursorPos).
    let (cursor, flags) = if super::activate::foreground_window() != 0 {
        let showing = lock().input.mouse.show_count >= 0;
        (GetCursor(ctx), if showing { CURSOR_SHOWING } else { 0 })
    } else {
        (0, CURSOR_SHOWING)
    };
    let fields = Ptr::<u32>::new(pci.wrapping_add(4))
        .write(&mut ctx.memory, flags)
        .is_some()
        && Ptr::<u32>::new(pci.wrapping_add(8))
            .write(&mut ctx.memory, cursor)
            .is_some();
    fields && GetCursorPos(ctx, Ptr::new(pci.wrapping_add(12)))
}

#[win32_derive::dllexport(nolock)]
pub fn MapWindowPoints(
    ctx: &mut Context,
    hWndFrom: HWND,
    hWndTo: HWND,
    lpPoints: Ptr<POINT>,
    cPoints: u32,
) -> i32 {
    // Wine: dlls/win32u/window.c map_window_points -> get_windows_offset: each window's client
    // origin on the screen (a null hWnd or the desktop: the screen's, (0,0); no window need exist
    // yet: MapWindowPoints(GetDesktopWindow(), ...) before CreateWindow). An invalid window: 0,
    // ERROR_INVALID_WINDOW_HANDLE, before any point is touched.
    let window_origin = |hwnd: HWND| -> Option<POINT> {
        if hwnd.is_null() {
            return Some(POINT::default());
        }
        let (x, y) = super::wnd::client_offset(hwnd.to_raw())?;
        Some(POINT { x, y })
    };
    let (Some(from), Some(to)) = (window_origin(hWndFrom), window_origin(hWndTo)) else {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    };
    let delta = from.sub(to);

    // Wine: dlls/user32/win.c MapWindowPoints updates each of the points (a bad pointer faults:
    // guest::bad_pointer, which MSDN's failure value 0 reports). The whole array is checked
    // first, so a failed call changes none.
    let len = (cPoints as usize).checked_mul(std::mem::size_of::<POINT>());
    if cPoints != 0
        && (lpPoints.addr < 0x1000
            || len
                .and_then(|n| crate::guest::bytes(&ctx.memory, lpPoints.addr, n))
                .is_none())
    {
        crate::guest::bad_pointer("MapWindowPoints", lpPoints.addr);
        return 0;
    }
    let mut points = lpPoints;
    for _ in 0..cPoints {
        // (Valid: checked above.)
        if let Some(point) = points.read(&ctx.memory) {
            let _ = points.write(&mut ctx.memory, point.add(delta));
        }
        points.advance();
    }

    ((delta.y as u16 as u32) << 16 | delta.x as u16 as u32) as i32
}

#[win32_derive::dllexport(nolock)]
pub fn ValidateRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>) -> bool {
    // Wine: dlls/win32u/dce.c NtUserValidateRect: RDW_VALIDATE of the rect (UE1's WM_PAINT
    // handler validates instead of BeginPaint/EndPaint, which stops the WM_PAINTs); a null
    // hWnd invalidates and erases every window, as on Windows.
    use super::paint::*;
    if hWnd.is_null() {
        let flags = RDW_ALLCHILDREN | RDW_INVALIDATE | RDW_FRAME | RDW_ERASE | RDW_ERASENOW;
        return redraw(ctx, 0, None, 0, flags);
    }
    let rect = if lpRect.addr == 0 {
        None
    } else {
        lpRect.read(&ctx.memory)
    };
    redraw(ctx, hWnd.to_raw(), rect, 0, RDW_VALIDATE)
}

/// Wine: dlls/user32/win.c GetWindowTextA: no buffer or a count <= 0: 0; else the buffer
/// emptied, then WM_GETTEXT(nMaxCount, buffer).
#[win32_derive::dllexport(nolock)]
pub fn GetWindowTextA(ctx: &mut Context, hWnd: HWND, lpString: u32, nMaxCount: i32) -> i32 {
    if lpString == 0 || nMaxCount <= 0 {
        return 0;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpString, &[0]) {
        return 0; // (__EXCEPT_PAGE_FAULT)
    }
    text_message(ctx, hWnd, 0x000d, nMaxCount as u32, lpString, true) as i32
}

/// Wine: dlls/user32/win.c GetWindowTextW, as GetWindowTextA.
#[win32_derive::dllexport(nolock)]
pub fn GetWindowTextW(ctx: &mut Context, hWnd: HWND, lpString: u32, nMaxCount: i32) -> i32 {
    if lpString == 0 || nMaxCount <= 0 {
        return 0;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpString, &[0, 0]) {
        return 0;
    }
    text_message(ctx, hWnd, 0x000d, nMaxCount as u32, lpString, false) as i32
}

/// Wine: dlls/user32/win.c GetWindowTextLengthA: WM_GETTEXTLENGTH.
#[win32_derive::dllexport(nolock)]
pub fn GetWindowTextLengthA(ctx: &mut Context, hWnd: HWND) -> i32 {
    text_message(ctx, hWnd, 0x000e, 0, 0, true) as i32
}

/// Wine: dlls/user32/win.c GetWindowTextLengthW: WM_GETTEXTLENGTH.
#[win32_derive::dllexport(nolock)]
pub fn GetWindowTextLengthW(ctx: &mut Context, hWnd: HWND) -> i32 {
    text_message(ctx, hWnd, 0x000e, 0, 0, false) as i32
}

/// Wine: dlls/user32/win.c SetWindowTextW: WM_SETTEXT (a broadcast handle: FALSE,
/// ERROR_INVALID_PARAMETER).
#[win32_derive::dllexport(nolock)]
pub fn SetWindowTextW(ctx: &mut Context, hWnd: HWND, lpString: Ptr<u16>) -> bool {
    // is_broadcast: HWND_BROADCAST or HWND_TOPMOST (-1)
    if matches!(hWnd.to_raw(), 0xffff | 0xffff_ffff) {
        crate::kernel32::set_last_error(87);
        return false;
    }
    text_message(ctx, hWnd, 0x000c, 0, lpString.addr, false) != 0
}

/// MsgWaitForMultipleObjects with MWMO_* flags: MWMO_WAITALL (1) waits for all the handles
/// and queue input, MWMO_ALERTABLE (2) also ends the wait for queued APCs (they run,
/// WAIT_IO_COMPLETION), MWMO_INPUTAVAILABLE (4) also counts input already waiting (the wake
/// bits), not only new input (the changed bits), as Wine's.
// Wine: dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx
#[win32_derive::dllexport(nolock)]
pub fn MsgWaitForMultipleObjectsEx(
    ctx: &mut Context,
    nCount: u32,
    pHandles: Ptr<u32>,
    dwMilliseconds: u32,
    dwWakeMask: u32,
    dwFlags: u32,
) -> u32 {
    msg_wait(ctx, nCount, pHandles, dwMilliseconds, dwWakeMask, dwFlags)
}

/// Wine: dlls/user32/message.c MsgWaitForMultipleObjects: MsgWaitForMultipleObjectsEx with
/// MWMO_WAITALL for `fWaitAll`. SDL_WaitEventTimeout waits for input this way, and StarCraft
/// for its network provider's thread.
#[win32_derive::dllexport(nolock)]
pub fn MsgWaitForMultipleObjects(
    ctx: &mut Context,
    nCount: u32,
    pHandles: Ptr<u32>,
    fWaitAll: bool,
    dwMilliseconds: u32,
    dwWakeMask: u32,
) -> u32 {
    let flags = if fWaitAll { MWMO_WAITALL } else { 0 };
    msg_wait(ctx, nCount, pHandles, dwMilliseconds, dwWakeMask, flags)
}

const MWMO_WAITALL: u32 = 1;
const MWMO_ALERTABLE: u32 = 2;
const MWMO_INPUTAVAILABLE: u32 = 4;

pub(super) fn msg_wait(
    ctx: &mut Context,
    nCount: u32,
    pHandles: Ptr<u32>,
    dwMilliseconds: u32,
    mask: u32,
    flags: u32,
) -> u32 {
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    use crate::kernel32::{WAIT_FAILED, WAIT_TIMEOUT};
    const INFINITE: u32 = 0xffff_ffff;
    const MAXIMUM_WAIT_OBJECTS: u32 = 64;
    if nCount > MAXIMUM_WAIT_OBJECTS - 1 {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return WAIT_FAILED;
    }
    // The thread looks at its queue (SMTO_ABORTIFHUNG's clock; Wine: set_queue_mask).
    super::sent::looked(ctx.thread_id);
    let alertable = flags & MWMO_ALERTABLE != 0;
    let wait_all = flags & MWMO_WAITALL != 0;
    // Wine: wait_objects(..., wake_mask, changed_mask): the queue's wake bits count only with
    // MWMO_INPUTAVAILABLE, its changed bits always (server/queue.c get_queue_status).
    let wake_mask = if flags & MWMO_INPUTAVAILABLE != 0 {
        mask
    } else {
        0
    };
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    // Wine: win32u/message.c normalize_std_handle: STD_INPUT/OUTPUT/ERROR_HANDLE stand for the
    // process's standard handles.
    let handles: Vec<crate::HANDLE> = crate::kernel32::read_handles(ctx, nCount, pHandles)
        .into_iter()
        .map(|h| match h.to_raw() {
            n @ 0xffff_fff4..=0xffff_fff6 => {
                crate::HANDLE::from_raw(crate::kernel32::GetStdHandle(ctx, n))
            }
            _ => h,
        })
        .collect();
    // The handles waited on, with their index in the caller's list. One that isn't an object
    // the wait can wait on (a console or file handle) is never signalled here, where Wine waits
    // on it: a fallback, so a caller's loop still waits rather than failing every call.
    let objects: Vec<(u32, crate::HANDLE)> = (0u32..)
        .zip(handles.iter().copied())
        .filter(|&(_, h)| {
            let ok = crate::kernel32::waitable(h);
            if !ok {
                crate::faked::faked!(
                    "user32",
                    "MsgWaitForMultipleObjects: a handle that isn't a waitable object is never signalled"
                );
            }
            ok
        })
        .collect();
    let waitable: Vec<crate::HANDLE> = objects.iter().map(|&(_, h)| h).collect();
    // The objects, for the whole call: a handle closed while it pumps still counts.
    let Some(waitable) = crate::kernel32::keys_for_wait(&waitable) else {
        crate::kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
        return WAIT_FAILED;
    };
    let all_waitable = objects.len() == handles.len();
    // An index into `waitable` back to the caller's list.
    let index = |r: u32| -> u32 {
        // (WAIT_OBJECT_0 is 0: r is the index.)
        objects.get(r as usize).map_or(r, |&(n, _)| n)
    };
    // The thread waits on the events for the whole call, also while it pumps (Wine: one server
    // select over the handles and the queue), so a SetEvent or PulseEvent meanwhile releases it
    // (issue 1738). The registration holds the objects until it ends (Wine: wait_on grabs each
    // one): an event set and closed meanwhile is still the one the wait returns.
    let mut registered = if wait_all {
        None
    } else {
        crate::kernel32::wait_registration(ctx.thread_id, &waitable, dwMilliseconds)
    };
    // `ended`: a post came, so the nap is over (message::Waiting).
    let wait_any = |ctx: &mut Context,
                    ms: u32,
                    registered: Option<&crate::kernel32::WaitRegistration>,
                    ended: &dyn Fn() -> bool| {
        match registered {
            Some(r) => crate::kernel32::wait_handles_registered(ctx, &waitable, ms, r, ended),
            None => crate::kernel32::wait_keys(ctx, &waitable, false, ms),
        }
    };
    let start = host::host().time();
    loop {
        // Before the look at the queue: a post from here on ends the nap below.
        let waiting = super::message::Waiting::napping(ctx.thread_id);
        let (wake, changed) = super::message::queue_bits(ctx);
        #[cfg(test)]
        super::message::after_look();
        // Input held for this thread's low-level keyboard hook: run it and look again.
        if super::llkeys::deliver(ctx) {
            continue;
        }
        let input = wake & wake_mask != 0 || changed & mask != 0;
        if wait_all {
            // Wine: the queue is the last handle of a wait for all of them: it ends when every
            // handle is signalled and input is there, and only then takes the objects (an
            // auto-reset event is reset).
            if input && all_waitable {
                match crate::kernel32::wait_keys(ctx, &waitable, true, 0) {
                    WAIT_TIMEOUT => {}
                    r => return r,
                }
            }
        } else {
            // A signalled handle comes before the queue (Wine: the queue is the last handle).
            if !waitable.is_empty() {
                match wait_any(ctx, 0, registered.as_ref(), &|| false) {
                    WAIT_TIMEOUT => {}
                    r => return index(r),
                }
            }
            if input {
                return nCount; // WAIT_OBJECT_0 + nCount: the queue
            }
        }
        // Queued APCs only when nothing is ready (Wine's wait: the objects first; msg.c
        // test_MsgWaitForMultipleObjects: "even with MWMO_ALERTABLE window events are
        // preferred").
        // The wait ends before its APCs run and before the timeout's Sleep(0): a grant made up
        // to here satisfied it (Wine: server/thread.c check_wait looks at the objects before the
        // user APCs and the timeout), and from here a set or pulse goes to another waiter (Wine:
        // end_wait takes the thread off every queue), as kernel32's waits drop theirs. (A grant
        // claimed by `end` here was made after the look at the handles above, which only a host
        // thread can do, signal_event: guest threads set events with the turn, held from there.)
        if alertable && crate::kernel32::apc_pending(ctx.thread_id) {
            if let Some(i) = registered.take().and_then(|r| r.end()) {
                return index(i);
            }
            if crate::kernel32::run_apcs(ctx) {
                return crate::kernel32::WAIT_IO_COMPLETION;
            }
        }
        let waited = host::host().time().wrapping_sub(start);
        if dwMilliseconds != INFINITE && waited >= dwMilliseconds {
            if let Some(i) = registered.take().and_then(|r| r.end()) {
                return index(i);
            }
            // A poll that finds nothing lets other threads and timer callbacks run, as the
            // Sleep(0) of a message loop's would.
            crate::kernel32::Sleep(ctx, 0);
            return WAIT_TIMEOUT;
        }
        // Meanwhile winapi's periodic work goes on (timer callbacks, the audio mixer), as a
        // message loop's would, and other threads run; input is looked for again at least
        // every 10 ms, and a post ends the nap at once.
        if ctx.thread_id == super::message::MAIN_THREAD_ID {
            super::message::pump_work(ctx);
        }
        let nap = super::message::nap_ms();
        let left = if dwMilliseconds == INFINITE {
            nap
        } else {
            dwMilliseconds.saturating_sub(waited).min(nap)
        };
        if !wait_all && !waitable.is_empty() {
            // Blocked on the handles meanwhile, so a signalled one ends the wait at once.
            match wait_any(ctx, left, registered.as_ref(), &|| waiting.ended()) {
                WAIT_TIMEOUT => {}
                r => return index(r),
            }
        } else {
            crate::kernel32::sleep_unless(ctx, left, Some(&|| waiting.ended()));
        }
    }
}

/// Whether the host window's GDI pixels stay off the screen now (Window::gdi_hidden).
pub(crate) fn gdi_hidden_now() -> bool {
    let st = lock();
    st.window
        .as_ref()
        .is_some_and(|h| h.gdi_hidden_in(&st.devices_3d, &st.windows))
}

/// Minimizes the window.
///
/// Wine: the recorded rows "CloseWindow ..." of testdata/user32_closewindow.wine.txt.
// provenance: clean (one call of iconic.rs)
#[win32_derive::dllexport]
pub fn CloseWindow(ctx: &mut Context, hWnd: HWND) -> bool {
    super::iconic::minimize_window(ctx, hWnd)
}

/// Restores a minimized window.
///
/// Wine: the recorded rows "OpenIcon ..." of testdata/user32_closewindow.wine.txt.
// provenance: clean (one call of iconic.rs)
#[win32_derive::dllexport]
pub fn OpenIcon(ctx: &mut Context, hWnd: HWND) -> bool {
    super::iconic::restore_window(ctx, hWnd)
}
