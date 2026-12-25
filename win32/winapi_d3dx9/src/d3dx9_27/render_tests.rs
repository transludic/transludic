//! render.rs against Wine's dlls/d3dx9_36/tests/core.c (wine-12.0-rc1):
//! test_D3DXCreateRenderToSurface, test_ID3DXRenderToSurface (check_ID3DXRenderToSurface for
//! each of its descriptions, render target and plain surface) and
//! test_ID3DXRenderToSurface_device_state.

use super::image_tests::big_context;
use super::*;
use crate::d3d9::{self, IDirect3DDevice9 as D};
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const DESC: u32 = 0x3100;
const VP: u32 = 0x3200;
const A8R8G8B8: u32 = 21;
const X8R8G8B8: u32 = 22;
const R8G8B8: u32 = 20;
const D24S8: u32 = 75;
const D24X8: u32 = 77;
const POOL_DEFAULT: u32 = 0;
const FILTER_NONE: u32 = 1;

fn setup() -> Context {
    let ctx = big_context();
    // render_tests does not use FILE (0x40_0000); give the 1024x1024 staging copy enough heap.
    crate::kernel32::lock().process_heap = crate::Heap::new(0x10_0000, 0xe0_0000);
    unsafe {
        ID3DXRenderToSurface::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    ctx
}

/// An object's reference count (Wine's get_ref: AddRef, then Release's answer).
fn refs(c: &mut Context, obj: u32) -> u32 {
    d3d9::addref(obj);
    d3d9::release(c, obj)
}

fn create(ctx: &mut Context, d: [u32; 5]) -> u32 {
    let [w, h, f, ds, dsf] = d;
    assert_eq!(
        D3DXCreateRenderToSurface(ctx, DEV, w, h, f, ds, dsf, OUT),
        S_OK
    );
    ctx.memory.read(OUT)
}

fn surface(ctx: &mut Context, rt: bool, w: u32, h: u32, f: u32) -> u32 {
    let hr = if rt {
        D::CreateRenderTarget(ctx, DEV, w, h, f, 0, 0, 0, OUT, 0)
    } else {
        D::CreateOffscreenPlainSurface(ctx, DEV, w, h, f, POOL_DEFAULT, OUT, 0)
    };
    assert_eq!(hr, S_OK);
    ctx.memory.read(OUT)
}

fn viewport(ctx: &mut Context, x: u32, y: u32, w: u32, h: u32) -> u32 {
    ctx.memory
        .write::<[u32; 6]>(VP, [x, y, w, h, 0f32.to_bits(), 1f32.to_bits()]);
    VP
}

#[test]
fn create_render_to_surface() {
    in_own_process(
        concat!(module_path!(), "::create_render_to_surface"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            c.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                D3DXCreateRenderToSurface(c, 0, 256, 256, A8R8G8B8, 0, 0, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(c.memory.read::<u32>(OUT), 0xdead_beef);
            assert_eq!(
                D3DXCreateRenderToSurface(c, DEV, 256, 256, A8R8G8B8, 0, 0, 0),
                D3DERR_INVALIDCALL
            );
            let badf = u32::from_le_bytes(*b"BADF");
            for d in [
                [0, 256, A8R8G8B8, 0, 0],
                [256, 0, A8R8G8B8, 0, 0],
                [256, 0, A8R8G8B8, 0, D24S8],
                [256, 256, 0, 0, R8G8B8],
                [0, 0, 0, 0, 0],
                [u32::MAX, u32::MAX, badf, 1, badf],
            ] {
                let r = create(c, d);
                assert_eq!(ID3DXRenderToSurface::GetDesc(c, r, DESC), S_OK);
                assert_eq!(c.memory.read::<[u32; 5]>(DESC), d);
                assert_eq!(ID3DXRenderToSurface::Release(c, r), 0);
            }
            // (Wine's check that the device gains a reference: DEV is a bare handle here, with no
            // count to read.)
        },
    );
}

/// Wine's check_ID3DXRenderToSurface.
fn check(c: &mut Context, d: [u32; 5], rt: bool) {
    let [w, h, f, _, _] = d;
    let r = create(c, d);
    let s = surface(c, rt, w, h, f);
    let vp = viewport(c, 0, 0, w, h);
    assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, vp), S_OK);
    // Wine: 2 (the test's and the RenderToSurface's); the device's binding of a render target
    // isn't counted (d3d9 bind_ref; issues 375, 1946).
    assert_eq!(refs(c, s), 2);
    assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
    // Viewports outside the description.
    for (x, vw) in [(0, w.wrapping_mul(2)), (w >> 1, w), (w, w)] {
        let vp = viewport(c, x, 0, vw, h);
        assert_eq!(
            ID3DXRenderToSurface::BeginScene(c, r, s, vp),
            D3DERR_INVALIDCALL
        );
    }
    // A part of the surface: only for a render target.
    let want = if rt { S_OK } else { D3DERR_INVALIDCALL };
    for (x, vw) in [(0, w >> 1), (w >> 1, w.wrapping_sub(w >> 1))] {
        let vp = viewport(c, x, 0, vw, h);
        assert_eq!(
            ID3DXRenderToSurface::BeginScene(c, r, s, vp),
            want,
            "{d:?} {x}"
        );
        if want == S_OK {
            assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
        }
    }
    assert_eq!(d3d9::release(c, s), 0);
    // Surfaces of other sizes.
    let s = surface(c, false, w >> 1, w >> 1, f);
    assert_eq!(
        ID3DXRenderToSurface::BeginScene(c, r, s, 0),
        D3DERR_INVALIDCALL
    );
    assert_eq!(d3d9::release(c, s), 0);
    let s = surface(c, false, w.wrapping_mul(2), h.wrapping_mul(2), f);
    assert_eq!(
        ID3DXRenderToSurface::BeginScene(c, r, s, 0),
        D3DERR_INVALIDCALL
    );
    let vp = viewport(c, 0, 0, w, h);
    assert_eq!(
        ID3DXRenderToSurface::BeginScene(c, r, s, vp),
        D3DERR_INVALIDCALL
    );
    assert_eq!(d3d9::release(c, s), 0);
    // Other formats.
    for fmt in A8R8G8B8..=X8R8G8B8 {
        let s = surface(c, false, w, h, fmt);
        let want = if fmt == f { S_OK } else { D3DERR_INVALIDCALL };
        assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, 0), want);
        if want == S_OK {
            assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
        }
        assert_eq!(d3d9::release(c, s), 0);
    }
    assert_eq!(ID3DXRenderToSurface::Release(c, r), 0);
}

#[test]
fn render_to_surface() {
    in_own_process(concat!(module_path!(), "::render_to_surface"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let r = create(c, [256, 256, A8R8G8B8, 0, 0]);
        let s = surface(c, false, 256, 256, A8R8G8B8);
        assert_eq!(ID3DXRenderToSurface::GetDevice(c, r, 0), D3DERR_INVALIDCALL);
        let before = refs(c, DEV);
        assert_eq!(ID3DXRenderToSurface::GetDevice(c, r, OUT), S_OK);
        assert_eq!(c.memory.read::<u32>(OUT), DEV);
        assert_eq!(d3d9::release(c, DEV), before);
        assert_eq!(
            ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE),
            D3DERR_INVALIDCALL
        );
        let vp = viewport(c, 0, 0, 256, 256);
        assert_eq!(
            ID3DXRenderToSurface::BeginScene(c, r, 0, vp),
            D3DERR_INVALIDCALL
        );
        let sref = refs(c, s);
        assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, 0), S_OK);
        assert_eq!(refs(c, s), sref.wrapping_add(1));
        assert_eq!(
            ID3DXRenderToSurface::BeginScene(c, r, s, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
        assert_eq!(refs(c, s), sref);
        // Errors wait for BeginScene: a depth stencil of D3DFMT_UNKNOWN.
        let r2 = create(c, [256, 256, A8R8G8B8, 1, 0]);
        assert_eq!(
            ID3DXRenderToSurface::BeginScene(c, r2, s, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(ID3DXRenderToSurface::Release(c, r2), 0);
        assert_eq!(d3d9::release(c, s), 0);
        assert_eq!(ID3DXRenderToSurface::Release(c, r), 0);

        for d in [
            [256, 256, A8R8G8B8, 0, 0],
            [256, 256, A8R8G8B8, 1, D24S8],
            [256, 256, A8R8G8B8, 1, D24X8],
            [512, 512, X8R8G8B8, 0, X8R8G8B8],
            [1024, 1024, X8R8G8B8, 1, D24S8],
        ] {
            check(c, d, true);
            check(c, d, false);
        }
    });
}

/// (render target 0, depth stencil, viewport) as the device has them, the references released.
fn state(c: &mut Context) -> (u32, u32, [u32; 4]) {
    assert_eq!(D::GetRenderTarget(c, DEV, 0, OUT), S_OK);
    let rt = c.memory.read::<u32>(OUT);
    d3d9::release(c, rt);
    let ds = match D::GetDepthStencilSurface(c, DEV, OUT) {
        S_OK => {
            let ds = c.memory.read::<u32>(OUT);
            d3d9::release(c, ds);
            ds
        }
        _ => 0,
    };
    assert_eq!(D::GetViewport(c, DEV, VP), S_OK);
    let [x, y, w, h, _, _] = c.memory.read::<[u32; 6]>(VP);
    (rt, ds, [x, y, w, h])
}

#[test]
fn device_state() {
    in_own_process(concat!(module_path!(), "::device_state"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        // The device's back buffer and depth stencil (none in the test device's state).
        let back = surface(c, true, 640, 480, A8R8G8B8);
        assert_eq!(D::SetRenderTarget(c, DEV, 0, back), S_OK);
        assert_eq!(
            D::CreateDepthStencilSurface(c, DEV, 640, 480, D24X8, 0, 0, 1, OUT, 0),
            S_OK
        );
        let ds = c.memory.read::<u32>(OUT);
        assert_eq!(D::SetDepthStencilSurface(c, DEV, ds), S_OK);
        let s = surface(c, true, 256, 256, A8R8G8B8);
        let pre = state(c);
        let differs = |a: (u32, u32, [u32; 4]), b: (u32, u32, [u32; 4])| {
            a.0 != b.0 && a.1 != b.1 && a.2 != b.2
        };
        let r = create(c, [256, 256, A8R8G8B8, 1, D24X8]);
        assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, 0), S_OK);
        let cur = state(c);
        assert!(differs(cur, pre), "{cur:?} {pre:?}");
        assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
        assert_eq!(state(c), pre);
        assert_eq!(ID3DXRenderToSurface::Release(c, r), 0);

        let r = create(c, [256, 256, A8R8G8B8, 0, 0]);
        assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, 0), S_OK);
        let cur = state(c);
        assert!(differs(cur, pre), "{cur:?} {pre:?}");
        assert_eq!(ID3DXRenderToSurface::EndScene(c, r, FILTER_NONE), S_OK);
        assert_eq!(state(c), pre);
        assert_eq!(ID3DXRenderToSurface::BeginScene(c, r, s, 0), S_OK);
        assert_eq!(ID3DXRenderToSurface::Release(c, r), 0);
        // Without EndScene the device's state isn't restored.
        let cur = state(c);
        assert!(differs(cur, pre), "{cur:?} {pre:?}");
    });
}
