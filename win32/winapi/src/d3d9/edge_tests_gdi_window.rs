//! GDI pixels on a window a Direct3D 9 device presents to (issue 1143): the device's frames are
//! the client area, as Wine's client surfaces cover the window's GDI surface
//! (dlls/win32u/window.c), so the window's GDI pixels aren't presented over them while the
//! device lives; they show again once it is released.

use super::*;
use crate::test_util::{context, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;

#[test]
fn device_window_keeps_gdi_pixels_off() {
    in_own_process(
        concat!(module_path!(), "::device_window_keeps_gdi_pixels_off"),
        || {
            let mut ctx = context();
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
            crate::user32::create_host_window("t", 16, 16);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            assert!(!window.borrow().client_3d);
            let d3d = Direct3DCreate9(&mut ctx, 32);
            // D3DPRESENT_PARAMETERS: 16x16 windowed X8R8G8B8, DISCARD.
            let mut pp = [0u32; 14];
            (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (16, 16, D3DFMT_X8R8G8B8, 1, 1, 1);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, A, OUT),
                S_OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            assert!(window.borrow().client_3d);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!window.borrow().client_3d);
        },
    );
}
