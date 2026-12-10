//! GDI pixels on a window a Direct3D 9 device presents to (issue 1143): the device's frames are
//! the client area, as Wine's client surfaces cover the window's GDI surface
//! (dlls/win32u/window.c), so the window's GDI pixels aren't presented over them while the
//! current device lives; they show again once it is released, except in the browser, where the
//! canvas that held the device's WebGL context never gets a 2D one. The device window is
//! hDeviceWindow, else the focus window (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_init).

use super::*;
use crate::test_util::{context, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    unsafe {
        IDirect3D9::VTABLE = 0x7200;
        IDirect3DDevice9::VTABLE = 0x7204;
        IDirect3DSurface9::VTABLE = 0x7208;
        IDirect3DSwapChain9::VTABLE = 0x720c;
        let ret = crate::test_util::RET;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// A 16x16 windowed device presenting to `device_window` (hDeviceWindow; 0: the focus
/// window, `focus`).
fn device(ctx: &mut Context, d3d: u32, focus: u32, device_window: u32) -> u32 {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[7], pp[8]) =
        (16, 16, D3DFMT_X8R8G8B8, 1, 1, device_window, 1);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, focus, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn device_window_keeps_gdi_pixels_off() {
    in_own_process(
        concat!(module_path!(), "::device_window_keeps_gdi_pixels_off"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            assert!(!window.borrow().gdi_hidden(false));
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert!(window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            // Natively GDI shows again; in the browser the canvas stays the device's.
            assert!(!window.borrow().gdi_hidden(false));
            assert!(window.borrow().gdi_hidden(true));
            // Release, then a second CreateDevice on the same window (a mode change, alt-tab):
            // GDI off again while it lives, back natively once it goes; the browser's canvas
            // stays the device's throughout.
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert!(window.borrow().gdi_hidden(false));
            assert!(window.borrow().gdi_hidden(true));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().gdi_hidden(false));
            assert!(window.borrow().gdi_hidden(true));
            assert!(crate::faked::snapshot().iter().any(
                |f| f.1 == "user32" && f.2.starts_with("GDI drawing on a window whose canvas")
            ));
        },
    );
}

/// A device made before the current one (a caps probe) and released after it was made doesn't
/// bring GDI back over the current device's frames.
#[test]
fn older_device_release_keeps_current_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::older_device_release_keeps_current_window"
        ),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let a = device(&mut ctx, d3d, host.to_raw(), 0);
            let b = device(&mut ctx, d3d, host.to_raw(), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            assert!(window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
            assert!(!window.borrow().gdi_hidden(false));
        },
    );
}

/// A device presenting to another window (a child, or a hidden one) leaves the host window's
/// GDI drawing on screen (natively); the focus window counts only without hDeviceWindow.
#[test]
fn other_device_window_keeps_gdi() {
    in_own_process(
        concat!(module_path!(), "::other_device_window_keeps_gdi"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0x1234);
            assert!(!window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            let dev = device(&mut ctx, d3d, 0x1234, host.to_raw());
            assert!(window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            // The host window passed to another top-level window: the device's isn't it.
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            window.borrow_mut().hwnd = crate::user32::HWND::from_raw(0x5678);
            assert!(!window.borrow().gdi_hidden(false));
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        },
    );
}
