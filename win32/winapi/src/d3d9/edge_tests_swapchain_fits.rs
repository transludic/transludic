//! A swap chain whose back buffer or auto depth surface has no size in bytes (issue 1046):
//! CreateDevice, Reset and CreateAdditionalSwapChain answer D3DERR_INVALIDCALL, as for any
//! surface too large for memory, instead of a wrapped size (or, with overflow checks, a panic).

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

/// D3DPRESENT_PARAMETERS: w x h windowed, DISCARD, `format`, and a `depth` auto depth stencil
/// (0: none).
fn params(w: u32, h: u32, format: u32, depth: u32) -> [u32; 14] {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (w, h, format, 1, 1, 1);
    (pp[9], pp[10]) = ((depth != 0) as u32, depth);
    pp
}

/// 40000x40000: an R5G6B5 back buffer fits in 32 bits (3.2e9 bytes), its D24S8 depth surface
/// doesn't (6.4e9).
#[test]
fn create_device_refuses_auto_depth_beyond_memory() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_device_refuses_auto_depth_beyond_memory"
        ),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            ctx.memory
                .write(A, params(40000, 40000, D3DFMT_R5G6B5, D3DFMT_D24S8));
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, A, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
        },
    );
}

/// On a 16x16 device, an additional swap chain of 70000x70000 X8R8G8B8 is refused and makes
/// nothing; one of 32x32 is made.
#[test]
fn additional_swapchain_refuses_beyond_memory() {
    in_own_process(
        concat!(
            module_path!(),
            "::additional_swapchain_refuses_beyond_memory"
        ),
        || {
            let mut ctx = setup();
            crate::user32::create_host_window("t", 16, 16);
            let d3d = Direct3DCreate9(&mut ctx, 32);
            ctx.memory.write(A, params(16, 16, D3DFMT_X8R8G8B8, 0));
            assert_eq!(
                IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, A, OUT),
                S_OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            let objects = lock().objects.len();
            ctx.memory
                .write(A, params(70000, 70000, D3DFMT_X8R8G8B8, 0));
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
            assert_eq!(lock().objects.len(), objects);
            ctx.memory.write(A, params(32, 32, D3DFMT_X8R8G8B8, 0));
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                S_OK
            );
        },
    );
}
