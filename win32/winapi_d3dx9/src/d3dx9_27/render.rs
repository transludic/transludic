//! ID3DXRenderToSurface (D3DXCreateRenderToSurface), as Wine has it: dlls/d3dx9_36/render.c.
//! BeginScene saves the device's render targets, depth stencil and viewport and points the
//! device at the surface (directly for a render target, else through a render target of the
//! description's size that EndScene copies to the surface); EndScene restores them.

use super::*;
use crate::faked::faked;
use d3d9::IDirect3DDevice9 as D;

const D3DUSAGE_RENDERTARGET: u32 = 1;
/// D3DCAPS9.NumSimultaneousRTs, in words.
const CAPS_NUM_RTS: u32 = 60;
const D3DCAPS9_SIZE: u32 = 304;

/// include/d3dx9core.h IID_ID3DXRenderToSurface.
pub const IID_ID3DXRENDERTOSURFACE: [u8; 16] = guid(
    0x6985f346,
    0x2c3d,
    0x43b3,
    [0xbe, 0x8b, 0xda, 0xae, 0x8a, 0x03, 0xd8, 0x94],
);

#[derive(Clone, Default)]
struct Render {
    refs: u32,
    device: u32,
    /// D3DXRTS_DESC: Width, Height, Format, DepthStencil, DepthStencilFormat.
    desc: [u32; 5],
    dst_surface: u32,
    render_target: u32,
    depth_stencil: u32,
    /// The device state BeginScene saved (Wine's struct device_state): one slot per
    /// simultaneous render target, the depth stencil, the viewport.
    num_rts: u32,
    prev_rts: Vec<u32>,
    prev_ds: u32,
    prev_viewport: [u32; 6],
}

#[derive(Default)]
struct Renders(HashMap<u32, Render>);
static RENDERS: Mutex<Option<Renders>> = Mutex::new(None);

fn renders() -> LockedState<Renders> {
    LockedState::from_or_init(&RENDERS, Default::default)
}

fn render(this: u32) -> Option<Render> {
    renders().0.get(&this).cloned()
}

fn store(this: u32, r: Render) {
    if let Some(x) = renders().0.get_mut(&this) {
        *x = r;
    }
}

/// An out-parameter call's object, or None when it failed.
fn out_obj(ctx: &mut Context, f: impl FnOnce(&mut Context, u32) -> u32) -> Option<u32> {
    with_scratch(ctx, 4, |ctx, p| {
        (f(ctx, p) == S_OK).then(|| ctx.memory.read::<u32>(p))
    })
    .flatten()
}

/// An out-parameter call's object, or the call's own HRESULT when it failed (E_OUTOFMEMORY
/// when there was no room for the out parameter).
fn out_obj_hr(ctx: &mut Context, f: impl FnOnce(&mut Context, u32) -> u32) -> Result<u32, u32> {
    with_scratch(ctx, 4, |ctx, p| match f(ctx, p) {
        S_OK => Ok(ctx.memory.read::<u32>(p)),
        hr => Err(hr),
    })
    .unwrap_or(Err(0x8007_000e))
}

fn release(ctx: &mut Context, obj: u32) {
    if obj != 0 {
        d3d9::release(ctx, obj);
    }
}

/// HRESULT (IDirect3DDevice9 *device; UINT width; UINT height; D3DFORMAT format;
/// BOOL depth_stencil; D3DFORMAT depth_stencil_format; ID3DXRenderToSurface **out)
// Wine: dlls/d3dx9_36/render.c D3DXCreateRenderToSurface: the description kept as given (its
// errors show in BeginScene); device_state_init reads NumSimultaneousRTs from the caps.
#[win32_derive::dllexport]
pub fn D3DXCreateRenderToSurface(
    ctx: &mut Context,
    device: u32,
    width: u32,
    height: u32,
    format: u32,
    depth_stencil: u32,
    depth_stencil_format: u32,
    out: u32,
) -> u32 {
    note("D3DXCreateRenderToSurface");
    if device == 0 || out == 0 {
        return D3DERR_INVALIDCALL;
    }
    let caps = with_scratch(ctx, D3DCAPS9_SIZE, |ctx, p| {
        let hr = D::GetDeviceCaps(ctx, device, p);
        (
            hr,
            ctx.memory.read::<u32>(p.wrapping_add(CAPS_NUM_RTS << 2)),
        )
    });
    let num_rts = match caps {
        Some((S_OK, n)) => n.min(16),
        Some((hr, _)) => return hr,
        None => return 0x8007_000e, // E_OUTOFMEMORY
    };
    let obj = ID3DXRenderToSurface::new(ctx);
    d3d9::addref(device);
    renders().0.insert(
        obj,
        Render {
            refs: 1,
            device,
            desc: [width, height, format, depth_stencil, depth_stencil_format],
            num_rts,
            prev_rts: vec![0; num_rts as usize],
            ..Default::default()
        },
    );
    ctx.memory.write::<u32>(out, obj);
    S_OK
}

/// Wine's device_state_capture.
fn capture(ctx: &mut Context, r: &mut Render) {
    let dev = r.device;
    if let Some(v) = with_scratch(ctx, 24, |ctx, p| {
        D::GetViewport(ctx, dev, p);
        ctx.memory.read::<[u32; 6]>(p)
    }) {
        r.prev_viewport = v;
    }
    for i in 0..r.num_rts {
        let rt = out_obj(ctx, |ctx, p| D::GetRenderTarget(ctx, dev, i, p)).unwrap_or(0);
        if let Some(x) = r.prev_rts.get_mut(i as usize) {
            *x = rt;
        }
    }
    r.prev_ds = out_obj(ctx, |ctx, p| D::GetDepthStencilSurface(ctx, dev, p)).unwrap_or(0);
}

/// Wine's device_state_restore.
fn restore(ctx: &mut Context, r: &mut Render) {
    let dev = r.device;
    for i in 0..r.num_rts {
        let rt = r.prev_rts.get(i as usize).copied().unwrap_or(0);
        D::SetRenderTarget(ctx, dev, i, rt);
        release(ctx, rt);
        if let Some(x) = r.prev_rts.get_mut(i as usize) {
            *x = 0;
        }
    }
    D::SetDepthStencilSurface(ctx, dev, r.prev_ds);
    release(ctx, std::mem::take(&mut r.prev_ds));
    let vp = r.prev_viewport;
    with_scratch(ctx, 24, |ctx, p| {
        ctx.memory.write::<[u32; 6]>(p, vp);
        D::SetViewport(ctx, dev, p)
    });
}

pub mod ID3DXRenderToSurface {
    use super::*;

    com_methods!(
        "ID3DXRenderToSurface",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetDesc",
            "BeginScene",
            "EndScene",
            "OnLostDevice",
            "OnResetDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void **out)
    // Wine: D3DXRenderToSurface_QueryInterface: IID_ID3DXRenderToSurface and IUnknown.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXRenderToSurface::QueryInterface");
        query(
            ctx,
            this,
            riid,
            out,
            &[IID_ID3DXRENDERTOSURFACE],
            AddRef,
            true,
        )
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/render.c D3DXRenderToSurface_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXRenderToSurface::AddRef");
        renders().0.get_mut(&this).map_or(0, |r| {
            r.refs = r.refs.wrapping_add(1);
            r.refs
        })
    }

    /// ULONG ()
    // Wine: D3DXRenderToSurface_Release: the surfaces it holds, the saved state and the device
    // released with the last reference (the device state stays as BeginScene left it).
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXRenderToSurface::Release");
        let mut st = renders();
        let Some(r) = st.0.get_mut(&this) else {
            return 0;
        };
        r.refs = r.refs.saturating_sub(1);
        let refs = r.refs;
        if refs == 0
            && let Some(r) = st.0.remove(&this)
        {
            drop(st);
            for s in [r.dst_surface, r.render_target, r.depth_stencil, r.prev_ds] {
                release(ctx, s);
            }
            for &s in &r.prev_rts {
                release(ctx, s);
            }
            d3d9::release(ctx, r.device);
        }
        refs
    }

    /// HRESULT (IDirect3DDevice9 **device)
    // Wine: D3DXRenderToSurface_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXRenderToSurface::GetDevice");
        let Some(r) = render(this) else {
            return D3DERR_INVALIDCALL;
        };
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::addref(r.device);
        ctx.memory.write::<u32>(device, r.device);
        S_OK
    }

    /// HRESULT (D3DXRTS_DESC *desc)
    // Wine: D3DXRenderToSurface_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("ID3DXRenderToSurface::GetDesc");
        let Some(r) = render(this) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<[u32; 5]>(desc, r.desc);
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *surface; const D3DVIEWPORT9 *viewport)
    // Wine: D3DXRenderToSurface_BeginScene
    #[win32_derive::dllexport]
    pub fn BeginScene(ctx: &mut Context, this: u32, surface: u32, viewport: u32) -> u32 {
        note("ID3DXRenderToSurface::BeginScene");
        let Some(mut r) = render(this) else {
            return D3DERR_INVALIDCALL;
        };
        if surface == 0 || r.dst_surface != 0 {
            return D3DERR_INVALIDCALL;
        }
        // D3DSURFACE_DESC: Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality,
        // Width, Height.
        let Some(sd) = with_scratch(ctx, 32, |ctx, p| {
            d3d9::IDirect3DSurface9::GetDesc(ctx, surface, p);
            ctx.memory.read::<[u32; 8]>(p)
        }) else {
            return 0x8007_000e;
        };
        let [format, _, usage, _, ms_type, ms_quality, width, height] = sd;
        let [dw, dh, dformat, depth, depth_format] = r.desc;
        if format != dformat || width != dw || height != dh {
            return D3DERR_INVALIDCALL;
        }
        if viewport != 0 {
            let [x, y, w, h]: [u32; 4] = ctx.memory.read(viewport);
            if x > dw || y > dh || x.wrapping_add(w) > dw || y.wrapping_add(h) > dh {
                return D3DERR_INVALIDCALL;
            }
            if usage & D3DUSAGE_RENDERTARGET == 0 && (x != 0 || y != 0 || w != dw || h != dh) {
                return D3DERR_INVALIDCALL;
            }
        }
        let dev = r.device;
        capture(ctx, &mut r);
        for i in 1..r.num_rts {
            D::SetRenderTarget(ctx, dev, i, 0);
        }
        let (mut ms_type, mut ms_quality) = (ms_type, ms_quality);
        let mut hr;
        if usage & D3DUSAGE_RENDERTARGET != 0 {
            hr = D::SetRenderTarget(ctx, dev, 0, surface);
        } else {
            (ms_type, ms_quality) = (0, 0);
            // The device's own failure, as Wine passes it on (issue 558).
            match out_obj_hr(ctx, |ctx, p| {
                D::CreateRenderTarget(ctx, dev, dw, dh, dformat, 0, 0, 0, p, 0)
            }) {
                Ok(rt) => {
                    r.render_target = rt;
                    hr = D::SetRenderTarget(ctx, dev, 0, rt);
                }
                Err(e) => hr = e,
            }
        }
        if hr == S_OK && depth != 0 {
            match out_obj_hr(ctx, |ctx, p| {
                D::CreateDepthStencilSurface(
                    ctx,
                    dev,
                    dw,
                    dh,
                    depth_format,
                    ms_type,
                    ms_quality,
                    1,
                    p,
                    0,
                )
            }) {
                Ok(ds) => r.depth_stencil = ds,
                Err(e) => hr = e,
            }
        }
        if hr == S_OK {
            hr = D::SetDepthStencilSurface(ctx, dev, r.depth_stencil);
        }
        if hr != S_OK {
            // Wine's cleanup: the state restored, what was made released.
            restore(ctx, &mut r);
            release(ctx, std::mem::take(&mut r.render_target));
            release(ctx, std::mem::take(&mut r.depth_stencil));
            store(this, r);
            return hr;
        }
        if viewport != 0 {
            D::SetViewport(ctx, dev, viewport);
        }
        d3d9::addref(surface);
        r.dst_surface = surface;
        store(this, r);
        D::BeginScene(ctx, dev)
    }

    /// HRESULT (DWORD filter)
    // Wine: D3DXRenderToSurface_EndScene: the scene ended, an intermediate render target copied
    // to the surface (D3DXLoadSurfaceFromSurface with `filter`), the state restored.
    #[win32_derive::dllexport]
    pub fn EndScene(ctx: &mut Context, this: u32, filter: u32) -> u32 {
        note("ID3DXRenderToSurface::EndScene");
        let Some(mut r) = render(this) else {
            return D3DERR_INVALIDCALL;
        };
        if r.dst_surface == 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut hr = D::EndScene(ctx, r.device);
        if r.render_target != 0 {
            hr = D3DXLoadSurfaceFromSurface(
                ctx,
                r.dst_surface,
                0,
                0,
                r.render_target,
                0,
                0,
                filter,
                0,
            );
            if hr != S_OK {
                log::error!(
                    "d3dx: ID3DXRenderToSurface::EndScene: copying the render target failed ({hr:#x})"
                );
            }
        }
        restore(ctx, &mut r);
        release(ctx, std::mem::take(&mut r.render_target));
        release(ctx, std::mem::take(&mut r.depth_stencil));
        release(ctx, std::mem::take(&mut r.dst_surface));
        store(this, r);
        hr
    }

    /// HRESULT ()
    // Wine: D3DXRenderToSurface_OnLostDevice is a stub: D3D_OK.
    #[win32_derive::dllexport]
    pub fn OnLostDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXRenderToSurface::OnLostDevice");
        faked!(
            "d3dx9",
            "ID3DXRenderToSurface::OnLostDevice: Wine's stub (render.c): D3D_OK, nothing released"
        );
        S_OK
    }

    /// HRESULT ()
    // Wine: D3DXRenderToSurface_OnResetDevice is a stub: D3D_OK.
    #[win32_derive::dllexport]
    pub fn OnResetDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXRenderToSurface::OnResetDevice");
        faked!(
            "d3dx9",
            "ID3DXRenderToSurface::OnResetDevice: Wine's stub (render.c): D3D_OK, nothing done"
        );
        S_OK
    }
}
