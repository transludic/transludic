//! macOS: the `CAMetalLayer` that Vulkan (MoltenVK) draws in, in a view of our own on SDL's window.
//! SDL's Metal view would set the layer's scale back at every layout (SDL_cocoametalview.m), and
//! that scale is what makes the swapchain exactly the program's client size (deusex-web
//! plans/VULKAN.md 4.4). All on SDL's thread.
//!
//! Apple's documentation: NSView `layer` (a view that hosts a layer: set `layer`, then
//! `wantsLayer`), CALayer `contentsScale`, CAMetalLayer.

use std::{
    ffi::{CStr, c_char, c_void},
    sync::{Mutex, PoisonError},
};

use sdl3_sys as sdl;

type Id = *mut c_void;

#[repr(C)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Id;
    /// Called only as the type of the method: `send` and the casts below.
    fn objc_msgSend();
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(
        class: Id,
        name: Id,
        method: unsafe extern "C" fn(Id, Id, Point) -> Id,
        types: *const c_char,
    ) -> bool;
    fn objc_autoreleasePoolPush() -> Id;
    fn objc_autoreleasePoolPop(pool: Id);
}
#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

/// The views made: (layer, view).
static VIEWS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

unsafe fn sel(name: &CStr) -> Id {
    unsafe { sel_registerName(name.as_ptr()) }
}

/// A method without arguments that returns an object or nothing.
unsafe fn send(to: Id, method: &CStr) -> Id {
    unsafe {
        let f: unsafe extern "C" fn(Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f(to, sel(method))
    }
}

/// One with an object as its argument.
unsafe fn send_id(to: Id, method: &CStr, arg: Id) {
    unsafe {
        let f: unsafe extern "C" fn(Id, Id, Id) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f(to, sel(method), arg)
    }
}

/// An NSView that the mouse goes through, to SDL's below it. (Apple, NSView `hitTest:`: nil if the
/// point isn't in the view.) Null: the class can't be made.
unsafe fn view_class() -> Id {
    unsafe extern "C" fn nowhere(_: Id, _: Id, _: Point) -> Id {
        std::ptr::null_mut()
    }
    static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CLASS.get_or_init(|| unsafe {
        let base = objc_getClass(c"NSView".as_ptr());
        let class = objc_allocateClassPair(base, c"TransludicVulkanView".as_ptr(), 0);
        if class.is_null()
            || !class_addMethod(
                class,
                sel(c"hitTest:"),
                nowhere,
                c"@@:{CGPoint=dd}".as_ptr(),
            )
        {
            return 0;
        }
        objc_registerClassPair(class);
        class as usize
    }) as Id
}

/// The window's size in points.
unsafe fn points(window: *mut sdl::video::SDL_Window) -> Option<(f64, f64)> {
    let (mut w, mut h) = (0, 0);
    let ok = unsafe { sdl::video::SDL_GetWindowSize(window, &mut w, &mut h) };
    (ok && w > 0 && h > 0).then_some((w as f64, h as f64))
}

/// A new view over the whole window, and its layer.
pub(super) unsafe fn layer_on(window: *mut sdl::video::SDL_Window) -> Option<usize> {
    unsafe {
        let ns_window = sdl::properties::SDL_GetPointerProperty(
            sdl::video::SDL_GetWindowProperties(window),
            sdl::video::SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
            std::ptr::null_mut(),
        );
        let (width, height) = points(window)?;
        if ns_window.is_null() {
            return None;
        }
        let pool = objc_autoreleasePoolPush();
        let content = send(ns_window, c"contentView");
        let layer = send(objc_getClass(c"CAMetalLayer".as_ptr()), c"layer");
        let init: unsafe extern "C" fn(Id, Id, Rect) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let view = init(
            send(view_class(), c"alloc"),
            sel(c"initWithFrame:"),
            Rect {
                x: 0.,
                y: 0.,
                width,
                height,
            },
        );
        let made = !content.is_null() && !layer.is_null() && !view.is_null();
        if made {
            send_id(view, c"setLayer:", layer);
            let set_bool: unsafe extern "C" fn(Id, Id, bool) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            set_bool(view, sel(c"setWantsLayer:"), true);
            // NSViewWidthSizable | NSViewHeightSizable
            let set_mask: unsafe extern "C" fn(Id, Id, usize) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            set_mask(view, sel(c"setAutoresizingMask:"), 2 | 16);
            send_id(content, c"addSubview:", view);
            VIEWS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((layer as usize, view as usize));
        }
        // The window's content view holds it now.
        if !view.is_null() {
            send(view, c"release");
        }
        objc_autoreleasePoolPop(pool);
        made.then_some(layer as usize)
    }
}

/// The picture of a client area of this size: as large as fits into the window in its own aspect
/// ratio, centred, with the scale at which the layer's own size in pixels is the client's.
pub(super) unsafe fn fit(
    window: *mut sdl::video::SDL_Window,
    layer: usize,
    client: (u32, u32),
) -> Option<()> {
    let view = VIEWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|v| v.0 == layer)?
        .1 as Id;
    let (width, height) = unsafe { points(window) }?;
    let (cw, ch) = (client.0.max(1) as f64, client.1.max(1) as f64);
    let scale = (width / cw).min(height / ch);
    let (w, h) = (cw * scale, ch * scale);
    unsafe {
        let set_rect: unsafe extern "C" fn(Id, Id, Rect) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        set_rect(
            view,
            sel(c"setFrame:"),
            Rect {
                x: (width - w) / 2.,
                y: (height - h) / 2.,
                width: w,
                height: h,
            },
        );
        let set_f64: unsafe extern "C" fn(Id, Id, f64) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        set_f64(layer as Id, sel(c"setContentsScale:"), 1. / scale);
    }
    Some(())
}

/// Takes the view of `layer` off its window.
pub(super) unsafe fn remove(layer: usize) {
    let mut views = VIEWS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(i) = views.iter().position(|v| v.0 == layer) {
        let (_, view) = views.swap_remove(i);
        unsafe { send(view as Id, c"removeFromSuperview") };
    }
}
