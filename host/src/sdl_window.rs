//! The native window and its picture. An SDL renderer shows it; in a program that uses the host's
//! Vulkan, Vulkan does, and one window has only one of the two at a time (deusex-web
//! plans/VULKAN.md 4.1). Every other program's window has its renderer from the start, for good.

use std::{
    ffi::CString,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use sdl3_sys as sdl;

use super::{MainThread, SHOWN, Shown, check, check_ptr, show};

/// The program uses the host's Vulkan (`use_vulkan`).
static VULKAN: AtomicBool = AtomicBool::new(false);
/// Its sizes and mouse positions are in the display's pixels (`set_pixel_units`).
static PIXEL_UNITS: AtomicBool = AtomicBool::new(false);
/// A window's client size / its size in SDL's units, as f32 bits: what a mouse position is
/// multiplied by.
static UNITS: AtomicU32 = AtomicU32::new(1f32.to_bits());
/// Read on SDL's thread.
static DISPLAY: Mutex<Option<Display>> = Mutex::new(None);

/// The host's display, as a program that uses Vulkan sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// In the units of `set_pixel_units`.
    pub width: u32,
    pub height: u32,
    /// How much larger than at 96 DPI the system wants things drawn, in the display's pixels.
    pub scale: f32,
}

/// The program loaded vulkan-1: from now on its windows are made without a renderer, and it hears
/// what the user does to them (`Message::Resized`, `Minimized`, `Restored`).
pub fn use_vulkan() {
    if !VULKAN.swap(true, Relaxed) {
        ask_display();
    }
}

pub fn uses_vulkan() -> bool {
    VULKAN.load(Relaxed)
}

/// The program works in the display's pixels (it declared itself DPI-aware), not in units the
/// system enlarges. For windows made from now on, in a program that uses Vulkan.
pub fn set_pixel_units(pixels: bool) {
    PIXEL_UNITS.store(pixels, Relaxed);
    if uses_vulkan() {
        ask_display();
    }
}

/// None: not known yet, or no display.
pub fn display() -> Option<Display> {
    *lock(&DISPLAY)
}

/// For tests: a display that SDL's dummy driver doesn't have, until the next window is made.
#[doc(hidden)]
pub fn pretend_display(d: Display) {
    *lock(&DISPLAY) = Some(d);
}

/// note_display, now on SDL's thread, or when that next looks for events.
fn ask_display() {
    unsafe extern "C" fn noted(_: *mut std::ffi::c_void) {
        note_display();
    }
    if !unsafe { sdl::init::SDL_RunOnMainThread(Some(noted), std::ptr::null_mut(), false) } {
        log::error!("SDL's thread can't be asked for the display's size");
    }
}

/// On SDL's thread.
fn note_display() {
    unsafe {
        let id = sdl::video::SDL_GetPrimaryDisplay();
        let mode = sdl::video::SDL_GetDesktopDisplayMode(id);
        if mode.is_null() {
            return;
        }
        let density = (*mode).pixel_density.max(1.);
        let units = if PIXEL_UNITS.load(Relaxed) {
            density
        } else {
            1.
        };
        let size = |n: i32| (n as f32 * units).round() as u32;
        // (0 on an error.)
        let content = match sdl::video::SDL_GetDisplayContentScale(id) {
            c if c > 0. => c,
            _ => 1.,
        };
        *lock(&DISPLAY) = Some(Display {
            width: size((*mode).w),
            height: size((*mode).h),
            scale: density * content,
        });
    }
}

/// What SDL's thread says of the window's size or state, with everything about it that waits behind
/// it: a window maximized or brought back is sized, too, and may be said to be restored before it is
/// maximized, but the program is to hear of the change once.
pub(super) fn change(first: u32) -> crate::Message {
    use sdl::events::{SDL_EventAction, SDL_EventType as T, SDL_PeepEvents};
    let mut state = None;
    let mut note = |typ: u32| {
        if [T::WINDOW_MINIMIZED, T::WINDOW_RESTORED, T::WINDOW_MAXIMIZED]
            .iter()
            .any(|t| t.0 == typ)
        {
            state = Some(typ);
        }
    };
    note(first);
    // (In SDL's order: resized, pixel size, a Metal view's size, minimized, maximized, restored.)
    let mut next = sdl::events::SDL_Event::default();
    while unsafe {
        SDL_PeepEvents(
            &mut next,
            1,
            SDL_EventAction::GETEVENT,
            T::WINDOW_RESIZED.0,
            T::WINDOW_RESTORED.0,
        )
    } == 1
    {
        note(unsafe { next.r#type });
    }
    match state {
        None => crate::Message::Resized,
        Some(t) if t == T::WINDOW_MINIMIZED.0 => crate::Message::Minimized,
        Some(t) => crate::Message::Restored {
            maximized: t == T::WINDOW_MAXIMIZED.0,
        },
    }
}

/// The display the window is on has other pixels than the one its units were taken from.
pub(super) fn density_changed(id: sdl::video::SDL_WindowID) {
    let density =
        unsafe { sdl::video::SDL_GetWindowPixelDensity(sdl::video::SDL_GetWindowFromID(id)) };
    if PIXEL_UNITS.load(Relaxed) && density > 0. && density.to_bits() != UNITS.load(Relaxed) {
        log::warn!(
            "the window's display has {density} pixels to a unit now: the program isn't told (WM_DPICHANGED), and its sizes stay in the units from before"
        );
    }
}

/// A mouse position in the program's units.
pub(super) fn mouse(at: f32) -> u32 {
    (at * f32::from_bits(UNITS.load(Relaxed))) as u32
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Vulkan makes a surface from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWindow {
    /// `Display*` and `Window`.
    Xlib { display: usize, window: u64 },
    /// `wl_display*` and `wl_surface*`.
    Wayland { display: usize, surface: usize },
    /// `CAMetalLayer*`.
    Metal { layer: usize },
}

/// Why there is no `NativeWindow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoNative {
    /// THESEUS_HEADLESS.
    Headless,
    /// SDL's thread didn't take the renderer down in time.
    Busy,
    /// SDL shows windows in a way (its video driver) that Vulkan has no surface for.
    Driver,
}

/// RGBA rows: a frame drawn before there was a renderer to show it, or what a surface holds.
#[derive(Clone)]
struct Frame {
    pixels: Vec<u8>,
    stride: u32,
    size: (u32, u32),
}

/// A client size the program asked for, and what that is in SDL's units, which may be coarser.
#[derive(Clone, Copy, PartialEq)]
struct Asked {
    client: (u32, u32),
    sdl: (i32, i32),
}

struct View {
    /// null when running in headless mode
    window: *mut sdl::video::SDL_Window,
    /// null: headless, or a Vulkan program's window that no 2D frame has been drawn to.
    renderer: *mut sdl::render::SDL_Renderer,
    /// Which renderer that is: a texture belongs to one, and goes with it.
    made: u32,
    /// While there is no renderer (one may replace the window).
    native: Option<NativeWindow>,
    /// Vulkan surfaces alive on it, and calls waiting to make one.
    surfaces: u32,
    waiting: u32,
    /// SDL's thread has been asked for a renderer, to show `frame`.
    asked: bool,
    frame: Option<Frame>,
    /// A 2D frame was shown in it, so that one of a single colour is no longer just the background.
    drawn: bool,
    /// SDL could make no renderer for it (said once, and not tried for every frame).
    failed: bool,
    /// The size the program gave it last, until the user gives it another.
    size: Option<Asked>,
    /// Whether the user can change that.
    resizable: bool,
    /// Something was drawn in 2D while Vulkan draws in the window (`Window::take_hidden`).
    hidden: bool,
}

// SAFETY: the pointers are SDL's; a renderer is made and destroyed on SDL's thread, and used under
// the lock.
unsafe impl Send for View {}

struct Shared {
    view: Mutex<View>,
    /// A native window became available.
    ready: Condvar,
}

pub struct Window(Arc<Shared>);

pub struct Surface {
    window: Arc<Shared>,
    /// null: headless, or not made yet by the renderer `made`.
    texture: *mut sdl::render::SDL_Texture,
    made: u32,
    size: (u32, u32),
    /// What it holds, in a program that uses Vulkan: there its renderer can go or come any time.
    kept: Option<Frame>,
}

// SAFETY: a `Surface` is only accessed while holding the subsystem mutex (`ddraw::API_LOCK` or
// `user32::STATE`), its texture under the window's lock.
unsafe impl Send for Surface {}

/// A window that a Vulkan surface can be made on, from any thread and without `user32`'s lock.
#[derive(Clone)]
pub struct VulkanWindow(Arc<Shared>);

fn on_main_thread() -> bool {
    unsafe { sdl::init::SDL_IsMainThread() }
}

impl Shared {
    /// Runs `f` on SDL's thread when that next looks for events, without waiting for it.
    fn post(self: &Arc<Self>, f: unsafe extern "C" fn(*mut std::ffi::c_void)) {
        let this = Arc::into_raw(self.clone()).cast_mut().cast();
        unsafe {
            if !sdl::init::SDL_RunOnMainThread(Some(f), this, false) {
                drop(Arc::from_raw(this.cast_const().cast::<Shared>()));
                log::error!("SDL's thread can't be asked to change the window's picture");
            }
        }
    }
}

/// Makes the renderer that `asked` stands for, and shows the frame that wanted it.
unsafe extern "C" fn make_renderer(shared: *mut std::ffi::c_void) {
    let shared = unsafe { Arc::from_raw(shared.cast_const().cast::<Shared>()) };
    let mut v = lock(&shared.view);
    v.asked = false;
    // (None: a newer one is shown already.)
    let Some(frame) = v.frame.take() else {
        return;
    };
    if v.waiting > 0 || v.surfaces > 0 {
        v.hidden = true;
        return;
    }
    v.show_frame(&frame);
}

/// Takes the renderer down for a Vulkan surface.
unsafe extern "C" fn make_native(shared: *mut std::ffi::c_void) {
    let shared = unsafe { Arc::from_raw(shared.cast_const().cast::<Shared>()) };
    let mut v = lock(&shared.view);
    // Else nobody waits any more: the picture stays.
    if v.waiting > 0 {
        v.make_native();
        shared.ready.notify_all();
    }
}

fn upload(texture: *mut sdl::render::SDL_Texture, pixels: &[u8], stride: u32) -> bool {
    unsafe {
        sdl::render::SDL_UpdateTexture(
            texture,
            std::ptr::null(),
            pixels.as_ptr() as *const _,
            stride as i32,
        )
    }
}

/// A surface is to be shown whose pixels went with the renderer: only those drawn since vulkan-1
/// was loaded are kept (deusex-web issue 3607). Or nothing was drawn in it yet.
fn not_kept() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::warn!(
            "a 2D picture isn't shown: nothing was drawn in it since the program loaded vulkan-1"
        );
    });
}

/// SDL's render drivers for a window that Vulkan may take over, best first. Not OpenGL's: they put
/// another native window in the place of the one there is, which the program would hear as the
/// player leaving it and coming back, and on Wayland their EGL surface stays on it.
fn renderers() -> CString {
    let hint = unsafe { sdl::hints::SDL_GetHint(sdl::hints::SDL_HINT_RENDER_DRIVER) };
    let chosen = match hint.is_null() {
        true => "".into(),
        false => unsafe { std::ffi::CStr::from_ptr(hint) }.to_string_lossy(),
    };
    let usable: Vec<&str> = chosen
        .split(',')
        .filter(|name| !name.is_empty() && !name.starts_with("opengl"))
        .collect();
    let names = match usable.is_empty() {
        true => "metal,vulkan,software".into(),
        false => usable.join(","),
    };
    CString::new(names).unwrap_or_default()
}

fn on_x11() -> bool {
    let driver = unsafe { sdl::video::SDL_GetCurrentVideoDriver() };
    !driver.is_null() && unsafe { std::ffi::CStr::from_ptr(driver) } == c"x11"
}

/// Gives the native window the size the program asked for last.
#[cfg(target_os = "macos")]
unsafe extern "C" fn size_window(shared: *mut std::ffi::c_void) {
    let shared = unsafe { Arc::from_raw(shared.cast_const().cast::<Shared>()) };
    let v = lock(&shared.view);
    v.size_window();
    v.fit();
}

impl View {
    /// On SDL's thread. False: SDL has none for this window.
    fn make_renderer(&mut self) -> bool {
        if self.failed {
            return false;
        }
        let renderer = unsafe {
            #[cfg(target_os = "macos")]
            if let Some(NativeWindow::Metal { layer }) = self.native {
                super::metal::remove(layer)
            }
            self.native = None;
            // The software renderer shows its picture through another one, OpenGL's first, unless
            // told not to (SDL_video.c SDL_CreateWindowTexture). Only X11 has another way for it:
            // Wayland and macOS have no framebuffer of their own.
            if uses_vulkan() && on_x11() {
                sdl::hints::SDL_SetHint(
                    sdl::hints::SDL_HINT_FRAMEBUFFER_ACCELERATION,
                    c"0".as_ptr(),
                );
            }
            let names = renderers();
            let name = match uses_vulkan() {
                true => names.as_ptr(),
                false => std::ptr::null(),
            };
            sdl::render::SDL_CreateRenderer(self.window, name)
        };
        let ready = !renderer.is_null()
            && unsafe {
                sdl::render::SDL_RenderClear(renderer)
                    && sdl::render::SDL_SetDefaultTextureScaleMode(
                        renderer,
                        sdl::surface::SDL_ScaleMode::NEAREST,
                    )
            };
        self.renderer = renderer;
        if ready {
            self.made += 1;
        } else if uses_vulkan() {
            self.failed = true;
            self.failure("make a renderer");
            self.make_native();
        }
        ready
    }

    fn failure(&self, what: &str) {
        let error = unsafe { std::ffi::CStr::from_ptr(sdl::error::SDL_GetError()) };
        log::error!(
            "2D drawing isn't shown, SDL couldn't {what}: {}",
            error.to_string_lossy()
        );
    }

    /// A frame of a program that uses Vulkan, on SDL's thread or with a renderer: shown on a
    /// texture of its own.
    fn show_frame(&mut self, f: &Frame) {
        if self.renderer.is_null() && !self.make_renderer() {
            return;
        }
        let texture = self.texture(f.size);
        if texture.is_null() || !upload(texture, &f.pixels, f.stride) {
            self.failure("take its picture");
            return;
        }
        self.show(texture);
    }

    /// On SDL's thread: no renderer from here on, and the handles of the window as it is then.
    fn make_native(&mut self) {
        if !self.renderer.is_null() {
            *lock(&SHOWN) = None;
            // With its textures.
            unsafe { sdl::render::SDL_DestroyRenderer(self.renderer) };
            self.renderer = std::ptr::null_mut();
        }
        if self.native.is_none() {
            self.native = unsafe { native(self.window) };
            #[cfg(target_os = "macos")]
            self.fit();
        }
    }

    /// macOS: the layer Vulkan draws in, over the window as it is, for the program's client size.
    /// On SDL's thread.
    #[cfg(target_os = "macos")]
    fn fit(&self) {
        if let Some(NativeWindow::Metal { layer }) = self.native
            && let Some(client) = self.client()
        {
            unsafe { super::metal::fit(self.window, layer, client) };
        }
    }

    /// In SDL's units, as far as SDL has heard.
    fn sdl_size(&self) -> Option<(i32, i32)> {
        let (mut w, mut h) = (0, 0);
        let known = unsafe { sdl::video::SDL_GetWindowSize(self.window, &mut w, &mut h) };
        known.then_some((w, h))
    }

    /// The client size in the program's units: the one it asked for, if the window has that.
    fn client(&self) -> Option<(u32, u32)> {
        let now = self.sdl_size()?;
        if let Some(asked) = self.size.filter(|a| a.sdl == now) {
            return Some(asked.client);
        }
        let units = f32::from_bits(UNITS.load(Relaxed));
        let client = |n: i32| (n as f32 * units).round() as u32;
        Some((client(now.0), client(now.1)))
    }

    /// The size asked for last, if there is one.
    fn size_window(&self) {
        let Some(asked) = self.size else {
            return;
        };
        let (w, h) = asked.sdl;
        unsafe { check(sdl::video::SDL_SetWindowSize(self.window, w, h)) };
    }

    /// (null: an error.)
    fn texture(&self, (width, height): (u32, u32)) -> *mut sdl::render::SDL_Texture {
        unsafe {
            sdl::render::SDL_CreateTexture(
                self.renderer,
                // this means RGBA in memory order
                sdl::pixels::SDL_PIXELFORMAT_ABGR8888,
                sdl::render::SDL_TEXTUREACCESS_TARGET,
                width as i32,
                height as i32,
            )
        }
    }

    fn show(&mut self, texture: *mut sdl::render::SDL_Texture) {
        self.drawn = true;
        // (One that still waited is older.)
        self.frame = None;
        // (Before it is shown: a ramp another thread sets meanwhile is a new one.)
        *lock(&SHOWN) = Some(Shown {
            renderer: self.renderer,
            texture,
            at: Instant::now(),
            old_ramp: false,
        });
        unsafe { show(self.renderer, texture) };
    }
}

/// The handles SDL has for its window, by the video driver in use.
unsafe fn native(window: *mut sdl::video::SDL_Window) -> Option<NativeWindow> {
    #[cfg(target_os = "macos")]
    return unsafe { super::metal::layer_on(window) }.map(|layer| NativeWindow::Metal { layer });
    #[cfg(not(target_os = "macos"))]
    unsafe {
        use sdl::video::{
            SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER as WL_DISPLAY,
            SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER as WL_SURFACE,
            SDL_PROP_WINDOW_X11_DISPLAY_POINTER as X_DISPLAY,
            SDL_PROP_WINDOW_X11_WINDOW_NUMBER as X_WINDOW,
        };
        let props = sdl::video::SDL_GetWindowProperties(window);
        let pointer = |name| {
            sdl::properties::SDL_GetPointerProperty(props, name, std::ptr::null_mut()) as usize
        };
        let (display, surface) = (pointer(WL_DISPLAY), pointer(WL_SURFACE));
        if display != 0 && surface != 0 {
            return Some(NativeWindow::Wayland { display, surface });
        }
        let display = pointer(X_DISPLAY);
        let window = sdl::properties::SDL_GetNumberProperty(props, X_WINDOW, 0) as u64;
        (display != 0 && window != 0).then_some(NativeWindow::Xlib { display, window })
    }
}

/// Nothing but a background erased: every program's window has that, Vulkan's too, so it isn't a
/// reason for a renderer.
fn single_colour(pixels: &[u8]) -> bool {
    let (px, _) = pixels.as_chunks::<4>();
    px.first().is_none_or(|first| px.iter().all(|p| p == first))
}

impl Surface {
    /// As set_indexed (the web host's doesn't wait for the page: false when it's busy); here it is
    /// always taken.
    pub fn post_indexed(&mut self, pixels: &[u8], width: u32, palette: &[u8; 1024]) -> bool {
        self.set_indexed(pixels, width, palette);
        true
    }

    /// 8-bit pixels, `width` to a row, and their palette (256 entries of R, G, B and a flags
    /// byte), shown as RGBA (headless: not at all).
    pub fn set_indexed(&mut self, pixels: &[u8], width: u32, palette: &[u8; 1024]) {
        if lock(&self.window.view).window.is_null() {
            return;
        }
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|&p| {
                let c = &palette[p as usize * 4..][..3];
                [c[0], c[1], c[2], 0xff]
            })
            .collect();
        self.set_pixels(&rgba, width * 4);
    }

    /// pixels are RGBA in memory
    pub fn set_pixels(&mut self, pixels: &[u8], stride: u32) {
        let window = self.window.clone();
        let v = lock(&window.view);
        if v.window.is_null() {
            return;
        }
        if uses_vulkan() {
            let size = self.size;
            let kept = self.kept.get_or_insert_with(|| Frame {
                pixels: vec![],
                stride,
                size,
            });
            kept.stride = stride;
            kept.pixels.clear();
            kept.pixels.extend_from_slice(pixels);
        }
        if !v.renderer.is_null() {
            self.upload(&v, pixels, stride);
        }
    }

    /// Into its texture of the renderer there is.
    fn upload(&mut self, v: &View, pixels: &[u8], stride: u32) {
        if self.made != v.made {
            self.texture = check_ptr(v.texture(self.size));
            self.made = v.made;
        }
        check(upload(self.texture, pixels, stride));
    }
}

impl Window {
    pub(super) fn headless() -> Window {
        Window::new(std::ptr::null_mut(), std::ptr::null_mut())
    }

    fn new(
        window: *mut sdl::video::SDL_Window,
        renderer: *mut sdl::render::SDL_Renderer,
    ) -> Window {
        Window(Arc::new(Shared {
            view: Mutex::new(View {
                window,
                renderer,
                made: 0,
                native: None,
                surfaces: 0,
                waiting: 0,
                asked: false,
                frame: None,
                drawn: false,
                failed: false,
                size: None,
                resizable: false,
                hidden: false,
            }),
            ready: Condvar::new(),
        }))
    }

    pub fn create_surface(&mut self, width: u32, height: u32) -> Surface {
        let v = lock(&self.0.view);
        let size = (width, height);
        let texture = match v.renderer.is_null() {
            true => std::ptr::null_mut(),
            false => check_ptr(v.texture(size)),
        };
        Surface {
            window: self.0.clone(),
            made: if texture.is_null() { 0 } else { v.made },
            texture,
            size,
            kept: None,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let mut v = lock(&self.0.view);
        if v.window.is_null() {
            return;
        }
        if !uses_vulkan() {
            unsafe {
                check(sdl::video::SDL_SetWindowSize(
                    v.window,
                    width as i32,
                    height as i32,
                ))
            };
            return;
        }
        // In the program's units; SDL's are others on a dense display.
        let units = f32::from_bits(UNITS.load(Relaxed));
        let sdl_size = |n: u32| (n as f32 / units).round() as i32;
        let asked = Asked {
            client: (width, height),
            sdl: (sdl_size(width), sdl_size(height)),
        };
        // The user may have given it this size, and still be at it. (Unless SDL has it from the
        // time before a size that the program asked for and that is still on its way.)
        let there = v.sdl_size() == Some(asked.sdl) && v.size.is_none_or(|s| s.sdl == asked.sdl);
        v.size = Some(asked);
        // (AppKit's windows are for SDL's thread only.)
        #[cfg(target_os = "macos")]
        if !on_main_thread() {
            self.0.post(size_window);
            return;
        }
        if !there {
            v.size_window();
        }
        #[cfg(target_os = "macos")]
        v.fit();
    }

    /// `VulkanWindow::client_size`.
    pub fn client_size(&self) -> Option<(u32, u32)> {
        self.vulkan().client_size()
    }

    /// Whether the user can change the window's size; no window's can be until this says so.
    pub fn set_resizable(&mut self, on: bool) {
        let mut v = lock(&self.0.view);
        if !v.window.is_null() {
            unsafe { check(sdl::video::SDL_SetWindowResizable(v.window, on)) };
            v.resizable = on;
        }
    }

    pub fn render(&mut self, surface: &mut Surface) {
        let mut v = lock(&self.0.view);
        if v.window.is_null() {
            return;
        }
        if v.renderer.is_null() {
            match &surface.kept {
                Some(frame) => self.render_later(&mut v, frame),
                None => not_kept(),
            }
            return;
        }
        if surface.made != v.made {
            // (A renderer that came after its pixels.)
            let Some(kept) = surface.kept.take() else {
                not_kept();
                return;
            };
            surface.upload(&v, &kept.pixels, kept.stride);
            surface.kept = Some(kept);
        }
        v.show(surface.texture);
    }

    /// A frame for a window without a renderer: is it a reason for one?
    fn render_later(&self, v: &mut View, frame: &Frame) {
        // (Not if Vulkan alone has drawn in it, either: a program that makes its surface anew, with
        // its background erased in between, would have to wait for the renderer to go again.)
        if single_colour(&frame.pixels) && !v.drawn && v.frame.is_none() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                log::info!(
                    "a 2D picture of one colour isn't shown: only Vulkan has drawn in the window"
                )
            });
            return;
        }
        if v.surfaces > 0 || v.waiting > 0 {
            v.hidden = true;
        } else if on_main_thread() {
            v.show_frame(frame);
        } else if !v.failed {
            v.frame = Some(frame.clone());
            if !v.asked {
                v.asked = true;
                self.0.post(make_renderer);
            }
        }
    }

    /// What `set_resizable` said. (For tests: SDL's dummy display doesn't keep it.)
    #[doc(hidden)]
    pub fn resizable(&self) -> bool {
        lock(&self.0.view).resizable
    }

    /// For user32's tests, which have no host window: as if a picture was drawn over Vulkan's.
    #[doc(hidden)]
    pub fn pretend_hidden(&self) {
        lock(&self.0.view).hidden = true;
    }

    /// Whether a picture was drawn in 2D and not shown, since the last call, because Vulkan draws
    /// in this window.
    pub fn take_hidden(&self) -> bool {
        std::mem::take(&mut lock(&self.0.view).hidden)
    }

    /// SDL's window as it is now, whoever draws in it.
    #[cfg(test)]
    pub(super) fn native_now(&self) -> Option<NativeWindow> {
        unsafe { native(lock(&self.0.view).window) }
    }

    /// For a Vulkan surface.
    pub fn vulkan(&self) -> VulkanWindow {
        VulkanWindow(self.0.clone())
    }
}

impl VulkanWindow {
    /// The client size the window has now, in the program's units. On SDL's thread, and without
    /// `user32`'s lock: on macOS SDL sees to its events meanwhile.
    pub fn client_size(&self) -> Option<(u32, u32)> {
        let window = lock(&self.0.view).window;
        if window.is_null() {
            return None;
        }
        // A size the program asked for may still be on its way to the window system, and until then
        // SDL has the one before. (On a timeout too: another event follows.)
        unsafe { sdl::video::SDL_SyncWindow(window) };
        let mut v = lock(&self.0.view);
        let size = v.client();
        if v.size.map(|s| s.client) != size {
            // The user gave it another.
            v.size = None;
            #[cfg(target_os = "macos")]
            v.fit();
        }
        size
    }

    /// The native window, without a renderer until `release` is called as often. If it has one, that
    /// goes first, on SDL's thread; another thread waits for it no longer than `wait`, since SDL's
    /// may be waiting for this one.
    pub fn acquire(&self, wait: Duration) -> Result<NativeWindow, NoNative> {
        let mut v = lock(&self.0.view);
        if v.window.is_null() {
            return Err(NoNative::Headless);
        }
        if v.native.is_none() && on_main_thread() {
            v.make_native();
        } else if v.native.is_none() {
            v.waiting += 1;
            drop(v);
            self.0.post(make_native);
            v = lock(&self.0.view);
            v = self
                .0
                .ready
                .wait_timeout_while(v, wait, |v| !v.renderer.is_null())
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            v.waiting -= 1;
            if !v.renderer.is_null() {
                return Err(NoNative::Busy);
            }
        }
        let native = v.native.ok_or(NoNative::Driver)?;
        v.surfaces += 1;
        Ok(native)
    }

    /// A surface made on it is gone.
    pub fn release(&self) {
        let mut v = lock(&self.0.view);
        v.surfaces = v.surfaces.saturating_sub(1);
    }

    /// Whether Vulkan draws in it now.
    pub fn in_use(&self) -> bool {
        lock(&self.0.view).surfaces > 0
    }
}

impl MainThread {
    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        if self.headless {
            return Window::headless();
        }
        unsafe {
            let window = sdl::video::SDL_CreateWindow(
                CString::new(title).unwrap().as_ptr(),
                width as i32,
                height as i32,
                sdl::video::SDL_WindowFlags::HIGH_PIXEL_DENSITY,
            );
            // The display's refresh rate, for pacing natively (refresh.rs).
            let mode =
                sdl::video::SDL_GetCurrentDisplayMode(sdl::video::SDL_GetDisplayForWindow(window));
            if !mode.is_null() {
                crate::refresh::note_display_hz((*mode).refresh_rate);
            }
            let mut w = Window::new(window, std::ptr::null_mut());
            let mut v = lock(&w.0.view);
            if !uses_vulkan() {
                check(v.make_renderer());
                drop(v);
                return w;
            }
            check_ptr(window);
            note_display();
            v.size = Some(Asked {
                client: (width, height),
                sdl: (width as i32, height as i32),
            });
            v.make_native();
            drop(v);
            let density = sdl::video::SDL_GetWindowPixelDensity(window);
            if PIXEL_UNITS.load(Relaxed) && density > 0. {
                UNITS.store(density.to_bits(), Relaxed);
                w.resize(width, height);
            }
            w
        }
    }
}

#[cfg(test)]
#[path = "sdl_tests_window_review.rs"]
mod tests_review;
