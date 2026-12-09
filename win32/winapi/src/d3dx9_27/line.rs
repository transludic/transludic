//! ID3DXLine (D3DXCreateLine), as Wine has it: dlls/d3dx9_36/line.c. Begin and End save and
//! restore the device's state around a 2D setup, and the width is kept; Wine's own stubs (Draw,
//! DrawTransform, the pattern, antialias and GL-lines settings, OnLostDevice, OnResetDevice)
//! answer as Wine's do, each a faked! site so a program drawing lines shows they drew nothing.

use super::*;
use crate::faked::faked;
use d3d9::IDirect3DDevice9 as D;

const D3DSBT_ALL: u32 = 1;
const D3DTS_VIEW: u32 = 2;
const D3DTS_PROJECTION: u32 = 3;
const D3DTS_WORLD: u32 = 256;
const D3DRS_LIGHTING: u32 = 137;
const D3DRS_FOGENABLE: u32 = 28;
const D3DRS_SHADEMODE: u32 = 9;
const D3DRS_ALPHABLENDENABLE: u32 = 27;
const D3DRS_SRCBLEND: u32 = 19;
const D3DRS_DESTBLEND: u32 = 20;
const D3DSHADE_FLAT: u32 = 1;
const D3DBLEND_SRCALPHA: u32 = 5;
const D3DBLEND_INVSRCALPHA: u32 = 6;

/// include/d3dx9core.h IID_ID3DXLine.
pub const IID_ID3DXLINE: [u8; 16] = guid(
    0xd379ba7f,
    0x9042,
    0x4ac4,
    [0x9f, 0x5e, 0x58, 0x19, 0x2a, 0x4c, 0x6b, 0xd8],
);

#[derive(Clone, Copy)]
struct Line {
    refs: u32,
    device: u32,
    /// The state block Begin saved, until End.
    state: u32,
    width: f32,
}

#[derive(Default)]
struct Lines(HashMap<u32, Line>);
static LINES: Mutex<Option<Lines>> = Mutex::new(None);

fn lines() -> LockedState<Lines> {
    LockedState::from_or_init(&LINES, Default::default)
}

fn line(this: u32) -> Option<Line> {
    lines().0.get(&this).copied()
}

fn update(this: u32, f: impl FnOnce(&mut Line)) {
    if let Some(l) = lines().0.get_mut(&this) {
        f(l);
    }
}

/// HRESULT (IDirect3DDevice9 *device; ID3DXLine **line)
// Wine: dlls/d3dx9_36/line.c D3DXCreateLine
#[win32_derive::dllexport]
pub fn D3DXCreateLine(ctx: &mut Context, device: u32, line: u32) -> u32 {
    note("D3DXCreateLine");
    if device == 0 || line == 0 {
        return D3DERR_INVALIDCALL;
    }
    let obj = ID3DXLine::new(ctx);
    d3d9::addref(device);
    lines().0.insert(
        obj,
        Line {
            refs: 1,
            device,
            state: 0,
            width: 1.0,
        },
    );
    ctx.memory.write::<u32>(line, obj);
    S_OK
}

/// Begin's setup after the state block is saved: Wine's order, failing at the first error.
fn begin_setup(ctx: &mut Context, dev: u32) -> bool {
    let Some(vp) = with_scratch(ctx, 24, |ctx, p| {
        (D::GetViewport(ctx, dev, p) == S_OK).then(|| ctx.memory.read::<[u32; 6]>(p))
    })
    .flatten() else {
        return false;
    };
    let [_, _, w, h, _, _] = vp;
    let ok = with_scratch(ctx, 128, |ctx, p| {
        let proj = p.wrapping_add(64);
        let mut ident = [0f32; 16];
        for i in [0usize, 5, 10, 15] {
            if let Some(x) = ident.get_mut(i) {
                *x = 1.0;
            }
        }
        ctx.memory.write::<[f32; 16]>(p, ident);
        D3DXMatrixOrthoOffCenterLH(ctx, proj, 0.0, w as f32, h as f32, 0.0, 0.0, 1.0);
        D::SetTransform(ctx, dev, D3DTS_WORLD, p) == S_OK
            && D::SetTransform(ctx, dev, D3DTS_VIEW, p) == S_OK
            && D::SetTransform(ctx, dev, D3DTS_PROJECTION, proj) == S_OK
    });
    ok == Some(true)
        && [
            (D3DRS_LIGHTING, 0),
            (D3DRS_FOGENABLE, 0),
            (D3DRS_SHADEMODE, D3DSHADE_FLAT),
            (D3DRS_ALPHABLENDENABLE, 1),
            (D3DRS_SRCBLEND, D3DBLEND_SRCALPHA),
            (D3DRS_DESTBLEND, D3DBLEND_INVSRCALPHA),
        ]
        .into_iter()
        .all(|(s, v)| D::SetRenderState(ctx, dev, s, v) == S_OK)
}

pub mod ID3DXLine {
    use super::*;

    com_methods!(
        "ID3DXLine",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "Begin",
            "Draw",
            "DrawTransform",
            "SetPattern",
            "GetPattern",
            "SetPatternScale",
            "GetPatternScale",
            "SetWidth",
            "GetWidth",
            "SetAntialias",
            "GetAntialias",
            "SetGLLines",
            "GetGLLines",
            "End",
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
    // Wine: d3dx9_line_QueryInterface: IID_ID3DXLine and IUnknown; else *out = NULL and
    // E_NOINTERFACE.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXLine::QueryInterface");
        query(ctx, this, riid, out, &[IID_ID3DXLINE], AddRef, true)
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/line.c d3dx9_line_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXLine::AddRef");
        let mut n = 0;
        update(this, |l| {
            l.refs = l.refs.wrapping_add(1);
            n = l.refs;
        });
        n
    }

    /// ULONG ()
    // Wine: d3dx9_line_Release: the device released with the last reference.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXLine::Release");
        let mut st = lines();
        let Some(l) = st.0.get_mut(&this) else {
            return 0;
        };
        l.refs = l.refs.saturating_sub(1);
        let refs = l.refs;
        if refs == 0
            && let Some(l) = st.0.remove(&this)
        {
            drop(st);
            d3d9::release(ctx, l.device);
        }
        refs
    }

    /// HRESULT (IDirect3DDevice9 **device)
    // Wine: d3dx9_line_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXLine::GetDevice");
        let Some(l) = line(this) else {
            return D3DERR_INVALIDCALL;
        };
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(device, l.device);
        d3d9::addref(l.device);
        S_OK
    }

    /// HRESULT ()
    // Wine: d3dx9_line_Begin: D3DERR_INVALIDCALL inside Begin; the device's state saved in a
    // D3DSBT_ALL state block, then identity world and view, an orthographic projection of the
    // viewport, no lighting or fog, flat shading, alpha blending; a failure restores the state
    // and is D3DXERR_INVALIDDATA.
    #[win32_derive::dllexport]
    pub fn Begin(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXLine::Begin");
        let Some(l) = line(this) else {
            return D3DERR_INVALIDCALL;
        };
        if l.state != 0 {
            return D3DERR_INVALIDCALL;
        }
        let dev = l.device;
        let Some(sb) = with_scratch(ctx, 4, |ctx, p| {
            (D::CreateStateBlock(ctx, dev, D3DSBT_ALL, p) == S_OK).then(|| ctx.memory.read(p))
        })
        .flatten() else {
            return D3DXERR_INVALIDDATA;
        };
        update(this, |l| l.state = sb);
        if begin_setup(ctx, dev) {
            return S_OK;
        }
        d3d9::IDirect3DStateBlock9::Apply(ctx, sb);
        d3d9::release(ctx, sb);
        update(this, |l| l.state = 0);
        D3DXERR_INVALIDDATA
    }

    /// HRESULT (const D3DXVECTOR2 *vertex_list; DWORD vertex_list_count; D3DCOLOR color)
    // Wine: d3dx9_line_Draw is a stub: E_NOTIMPL, nothing drawn.
    #[win32_derive::dllexport]
    pub fn Draw(
        _ctx: &mut Context,
        _this: u32,
        _vertex_list: u32,
        _count: u32,
        _color: u32,
    ) -> u32 {
        note("ID3DXLine::Draw");
        faked!(
            "d3dx9",
            "ID3DXLine::Draw: Wine's stub (line.c): E_NOTIMPL, no line drawn"
        );
        E_NOTIMPL
    }

    /// HRESULT (const D3DXVECTOR3 *vertex_list; DWORD vertex_list_count;
    /// const D3DXMATRIX *transform; D3DCOLOR color)
    // Wine: d3dx9_line_DrawTransform is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn DrawTransform(
        _ctx: &mut Context,
        _this: u32,
        _vertex_list: u32,
        _count: u32,
        _transform: u32,
        _color: u32,
    ) -> u32 {
        note("ID3DXLine::DrawTransform");
        faked!(
            "d3dx9",
            "ID3DXLine::DrawTransform: Wine's stub (line.c): E_NOTIMPL, no line drawn"
        );
        E_NOTIMPL
    }

    /// HRESULT (DWORD pattern)
    // Wine: d3dx9_line_SetPattern is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn SetPattern(_ctx: &mut Context, _this: u32, _pattern: u32) -> u32 {
        note("ID3DXLine::SetPattern");
        faked!(
            "d3dx9",
            "ID3DXLine::SetPattern: Wine's stub (line.c): E_NOTIMPL"
        );
        E_NOTIMPL
    }

    /// DWORD ()
    // Wine: d3dx9_line_GetPattern is a stub: 0xffffffff (solid).
    #[win32_derive::dllexport]
    pub fn GetPattern(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXLine::GetPattern");
        faked!(
            "d3dx9",
            "ID3DXLine::GetPattern: Wine's stub (line.c): 0xffffffff"
        );
        0xffff_ffff
    }

    /// HRESULT (FLOAT scale)
    // Wine: d3dx9_line_SetPatternScale is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn SetPatternScale(_ctx: &mut Context, _this: u32, _scale: f32) -> u32 {
        note("ID3DXLine::SetPatternScale");
        faked!(
            "d3dx9",
            "ID3DXLine::SetPatternScale: Wine's stub (line.c): E_NOTIMPL"
        );
        E_NOTIMPL
    }

    /// FLOAT ()
    // Wine: d3dx9_line_GetPatternScale is a stub: 1.0.
    #[win32_derive::dllexport]
    pub fn GetPatternScale(_ctx: &mut Context, _this: u32) -> f32 {
        note("ID3DXLine::GetPatternScale");
        faked!(
            "d3dx9",
            "ID3DXLine::GetPatternScale: Wine's stub (line.c): 1.0"
        );
        1.0
    }

    /// HRESULT (FLOAT width)
    // Wine: d3dx9_line_SetWidth: a width <= 0 is D3DERR_INVALIDCALL.
    #[win32_derive::dllexport]
    pub fn SetWidth(_ctx: &mut Context, this: u32, width: f32) -> u32 {
        note("ID3DXLine::SetWidth");
        if width <= 0.0 || line(this).is_none() {
            return D3DERR_INVALIDCALL;
        }
        update(this, |l| l.width = width);
        S_OK
    }

    /// FLOAT ()
    // Wine: d3dx9_line_GetWidth
    #[win32_derive::dllexport]
    pub fn GetWidth(_ctx: &mut Context, this: u32) -> f32 {
        note("ID3DXLine::GetWidth");
        line(this).map_or(0.0, |l| l.width)
    }

    /// HRESULT (BOOL antialias)
    // Wine: d3dx9_line_SetAntialias is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn SetAntialias(_ctx: &mut Context, _this: u32, _antialias: u32) -> u32 {
        note("ID3DXLine::SetAntialias");
        faked!(
            "d3dx9",
            "ID3DXLine::SetAntialias: Wine's stub (line.c): E_NOTIMPL"
        );
        E_NOTIMPL
    }

    /// BOOL ()
    // Wine: d3dx9_line_GetAntialias is a stub: FALSE.
    #[win32_derive::dllexport]
    pub fn GetAntialias(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXLine::GetAntialias");
        faked!(
            "d3dx9",
            "ID3DXLine::GetAntialias: Wine's stub (line.c): FALSE"
        );
        0
    }

    /// HRESULT (BOOL gl_lines)
    // Wine: d3dx9_line_SetGLLines is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn SetGLLines(_ctx: &mut Context, _this: u32, _gl_lines: u32) -> u32 {
        note("ID3DXLine::SetGLLines");
        faked!(
            "d3dx9",
            "ID3DXLine::SetGLLines: Wine's stub (line.c): E_NOTIMPL"
        );
        E_NOTIMPL
    }

    /// BOOL ()
    // Wine: d3dx9_line_GetGLLines is a stub: FALSE.
    #[win32_derive::dllexport]
    pub fn GetGLLines(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXLine::GetGLLines");
        faked!(
            "d3dx9",
            "ID3DXLine::GetGLLines: Wine's stub (line.c): FALSE"
        );
        0
    }

    /// HRESULT ()
    // Wine: d3dx9_line_End: D3DERR_INVALIDCALL outside Begin; the saved state applied and
    // released; a failed apply is D3DXERR_INVALIDDATA.
    #[win32_derive::dllexport]
    pub fn End(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXLine::End");
        let Some(l) = line(this) else {
            return D3DERR_INVALIDCALL;
        };
        if l.state == 0 {
            return D3DERR_INVALIDCALL;
        }
        let hr = d3d9::IDirect3DStateBlock9::Apply(ctx, l.state);
        d3d9::release(ctx, l.state);
        update(this, |l| l.state = 0);
        if hr != S_OK {
            return D3DXERR_INVALIDDATA;
        }
        S_OK
    }

    /// HRESULT ()
    // Wine: d3dx9_line_OnLostDevice is a stub: E_NOTIMPL.
    #[win32_derive::dllexport]
    pub fn OnLostDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXLine::OnLostDevice");
        faked!(
            "d3dx9",
            "ID3DXLine::OnLostDevice: Wine's stub (line.c): E_NOTIMPL"
        );
        E_NOTIMPL
    }

    /// HRESULT ()
    // Wine: d3dx9_line_OnResetDevice is a stub: S_OK.
    #[win32_derive::dllexport]
    pub fn OnResetDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXLine::OnResetDevice");
        faked!(
            "d3dx9",
            "ID3DXLine::OnResetDevice: Wine's stub (line.c): S_OK, nothing done"
        );
        S_OK
    }
}
