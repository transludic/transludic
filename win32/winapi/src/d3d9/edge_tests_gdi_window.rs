//! GDI pixels on a window a Direct3D 9 device presents to (issue 1143): the device's frames are
//! the client area, as Wine's client surfaces cover the window's GDI surface
//! (dlls/win32u/window.c), so the window's GDI pixels aren't presented over them while any live
//! device presents to the host window or one of its children; they show again once none does.
//! The device window is hDeviceWindow, else the focus window (Wine: dlls/wined3d/swapchain.c
//! wined3d_swapchain_init; a Reset switches it, wined3d_device_reset). In the browser the page
//! decides (web/gdicanvas.ts).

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

/// A window in user32's table (`parent`: a WS_CHILD of it; 0: top level).
fn table_window(hwnd: u32, parent: u32) {
    let style = if parent != 0 { 0x4000_0000 } else { 0 };
    crate::user32::state().windows.borrow_mut().windows.insert(
        hwnd,
        crate::user32::WndInfo {
            class: 0xc000,
            wndproc: 0,
            unicode: false,
            style,
            ex_style: 0,
            parent,
            owner: 0,
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: vec![],
            rect: crate::RECT::default(),
            visible: true,
            style_hidden: false,
            tid: 0,
        },
    );
}

#[test]
fn device_window_keeps_gdi_pixels_off() {
    in_own_process(
        concat!(module_path!(), "::device_window_keeps_gdi_pixels_off"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            assert!(!window.borrow().gdi_hidden());
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert!(window.borrow().gdi_hidden());
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().gdi_hidden());
            // Release, then a second CreateDevice on the same window (a mode change, alt-tab).
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert!(window.borrow().gdi_hidden());
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().gdi_hidden());
        },
    );
}

/// A probe device made after the one presenting, and released: the first still presents, so
/// GDI stays off (issue 1143 again otherwise); and in the other order. GDI shows once both go.
#[test]
fn probe_device_release_keeps_gdi_off() {
    in_own_process(
        concat!(module_path!(), "::probe_device_release_keeps_gdi_off"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let a = device(&mut ctx, d3d, host.to_raw(), 0);
            let probe = device(&mut ctx, d3d, host.to_raw(), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, probe), 0);
            assert!(window.borrow().gdi_hidden());
            let b = device(&mut ctx, d3d, host.to_raw(), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            assert!(window.borrow().gdi_hidden());
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
            assert!(!window.borrow().gdi_hidden());
        },
    );
}

/// A device presenting to a child of the host window (or a child's child): its frames cover
/// the host's canvas, so GDI is off; a separate top-level window, or one not in the table
/// that isn't the host, leaves it on.
#[test]
fn child_device_window_hides_gdi() {
    in_own_process(
        concat!(module_path!(), "::child_device_window_hides_gdi"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            table_window(0x10010, host.to_raw());
            table_window(0x10014, 0x10010);
            table_window(0x10018, 0);
            let d3d = Direct3DCreate9(&mut ctx, 32);
            for child in [0x10010, 0x10014] {
                let dev = device(&mut ctx, d3d, host.to_raw(), child);
                assert!(window.borrow().gdi_hidden(), "{child:#x}");
                assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
                assert!(!window.borrow().gdi_hidden());
            }
            for other in [0x10018, 0x1234] {
                let dev = device(&mut ctx, d3d, host.to_raw(), other);
                assert!(!window.borrow().gdi_hidden(), "{other:#x}");
                assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            }
            // Without hDeviceWindow, the focus window is the device's.
            let dev = device(&mut ctx, d3d, 0x10014, 0);
            assert!(window.borrow().gdi_hidden());
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        },
    );
}

/// A device made and released without presenting leaves nothing behind: GDI shows (natively
/// here; in the browser the page draws 2D frames until it has swapped to the GL canvas,
/// web/gdicanvas_test.mjs).
#[test]
fn device_never_presenting_leaves_gdi() {
    in_own_process(
        concat!(module_path!(), "::device_never_presenting_leaves_gdi"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().gdi_hidden());
            assert!(crate::user32::state().devices_3d.borrow().is_empty());
        },
    );
}

/// Reset with another hDeviceWindow moves the device to it (Wine: wined3d_device_reset); with
/// none, back to the focus window.
#[test]
fn reset_moves_the_device_window() {
    in_own_process(
        concat!(module_path!(), "::reset_moves_the_device_window"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            table_window(0x10018, 0);
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            assert!(window.borrow().gdi_hidden());
            let mut pp: [u32; 14] = ctx.memory.read(A);
            pp[7] = 0x10018;
            ctx.memory.write(A, pp);
            assert_eq!(IDirect3DDevice9::Reset(&mut ctx, dev, A), S_OK);
            assert!(!window.borrow().gdi_hidden());
            pp[7] = 0;
            ctx.memory.write(A, pp);
            assert_eq!(IDirect3DDevice9::Reset(&mut ctx, dev, A), S_OK);
            assert!(window.borrow().gdi_hidden());
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        },
    );
}

/// Present's hDestWindowOverride and additional swap chains' windows aren't followed: logged.
#[test]
fn present_override_and_extra_chain_logged() {
    in_own_process(
        concat!(module_path!(), "::present_override_and_extra_chain_logged"),
        || {
            let mut ctx = setup();
            let host = crate::user32::create_host_window("t", 16, 16);
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d, host.to_raw(), 0);
            let pp: [u32; 14] = ctx.memory.read(A);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                S_OK
            );
            IDirect3DDevice9::Present(&mut ctx, dev, 0, 0, 0x1234, 0);
            let logged = |what: &str| {
                crate::faked::snapshot()
                    .iter()
                    .any(|f| f.1 == "d3d9" && f.2.contains(what))
            };
            assert!(logged(
                "CreateAdditionalSwapChain: the chain's hDeviceWindow"
            ));
            assert!(logged("Present: hDestWindowOverride ignored"));
        },
    );
}
