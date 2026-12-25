//! d3dim against Wine 12: the calls of deusex-web's tools/wineprobe/d3dim.c, run under Wine
//! 12.0-rc1 (its output is wine_probe_d3dim.txt), made here in the same order through the same
//! interfaces, printing the same "<label> <hr> [values]" lines; those must equal Wine's. The
//! expected values come from Wine, never from this implementation's output. A line answered
//! differently on purpose is in DIVERGENT with its reason.
//!
//! Not ported: the probe's EnumDevices and EnumTextureFormats callback lines (the test context's
//! guest callbacks take four or five arguments; LPD3DENUMDEVICESCALLBACK takes six). Their
//! values are checked directly by `enum_device_descs_as_wine`.

// provenance: clean (expected values are Wine 12's outputs of deusex-web's own probe, tools/wineprobe/d3dim.c; no Wine test code)

use super::*;
use crate::ddraw::{DirectDrawCreate, IDirectDraw, IDirectDrawSurface};
use crate::test_util::{context_with, in_own_process};

mod color_key;
mod depth_readback;
mod device3;
mod flat_shading;
mod flip_texture;
mod legacy_lighting;
mod multiple_devices;
mod p8_software_device;

const WINE: &str = include_str!("wine_probe_d3dim.txt");

/// Lines whose answer differs from Wine's on purpose: the label and the reason.
const DIVERGENT: &[(&str, &str)] = &[(
    "vp.GetViewport.size8",
    "Windows refuses a dwSize other than 44 (DDERR_INVALIDPARAMS; ddraw1.c:1564-1570, \
     ddraw4.c:1901-1907, Wine todo_wine); Wine copies dwSize bytes",
)];

// Guest memory: scratch below the stack (0x8000), the heap from 0x10000.
const IID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const OUT2: u32 = 0x2014;
const OUT3: u32 = 0x2018;
const BUF: u32 = 0x2100; // 32 dwords
const DESC: u32 = 0x2200; // DDSURFACEDESC
const FDS: u32 = 0x2300;
const FDR: u32 = 0x2400; // D3DFINDDEVICERESULT, up to 4 + 16 + 2 * 252
const MAT: u32 = 0x2700; // D3DMATRIX
const V: u32 = 0x2800; // a D3DVIEWPORT or D3DVIEWPORT2
const TD: u32 = 0x2900; // D3DTRANSFORMDATA
const VIN: u32 = 0x2a00; // two 32-byte input vertices
const VOUT: u32 = 0x2a80;
const HOUT: u32 = 0x2b00;
const RECT: u32 = 0x2b80;
const HW: u32 = 0x2c00; // D3DDEVICEDESC
const HEL: u32 = 0x2d00;
const MISC: u32 = 0x2e00;

struct Rec(Vec<(String, String)>);

/// Pixel lines (the render part) whose RGB565 values may differ from Wine's by one step per
/// channel: D3D leaves the conversion of a shaded color to a 16-bit target's channels to the
/// rasterizer (Wine's host GL draws into a real RGB565 target and Mesa truncated interpolated
/// colors there while rounding clears; ours draws into RGBA8 and packs with rounding on
/// read-back), so exact equality would test the GPU, not Direct3D.
fn pixel_line_close(wine: &str, ours: &str) -> bool {
    let (w, o): (Vec<&str>, Vec<&str>) = (wine.split(' ').collect(), ours.split(' ').collect());
    if w.len() != o.len() || w.first() != o.first() {
        return false;
    }
    let val = |t: &str| u32::from_str_radix(t.trim_start_matches("0x"), 16).ok();
    w.iter()
        .zip(&o)
        .skip(1)
        .all(|(a, b)| match (val(a), val(b)) {
            (Some(a), Some(b)) => [(11, 0x1f), (5, 0x3f), (0, 0x1f)]
                .iter()
                .all(|&(sh, m)| ((a >> sh) & m).abs_diff((b >> sh) & m) <= 1),
            _ => a == b,
        })
}

/// As printf("%#lx"): 0 prints as "0".
fn hx(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

fn fx(v: f32) -> String {
    hx(v.to_bits())
}

impl Rec {
    fn p(&mut self, label: &str, hr: u32) {
        self.0.push((label.into(), hx(hr)));
    }
    fn pv(&mut self, label: &str, hr: u32, vals: String) {
        self.0.push((label.into(), format!("{} {vals}", hx(hr))));
    }
    fn n(&mut self, label: &str, n: u32) {
        self.0.push((label.into(), n.to_string()));
    }
    fn line(&mut self, label: &str, vals: String) {
        self.0.push((label.into(), vals));
    }
    fn check(&self) {
        let mut wine = std::collections::HashMap::new();
        let mut bad = vec![];
        for (label, rest) in WINE
            .lines()
            .filter(|l| !l.starts_with("# "))
            .filter_map(|l| l.split_once(' '))
        {
            if label.ends_with(".enum") || label.ends_with(".texfmt") {
                continue;
            }
            if wine.insert(label, rest).is_some() {
                bad.push(format!("{label}: printed twice by the probe"));
            }
        }
        for (label, ours) in &self.0 {
            if DIVERGENT.iter().any(|(l, _)| l == label) {
                continue;
            }
            match wine.get(label.as_str()) {
                Some(w) if *w == ours => {}
                Some(w)
                    if PIXEL_LINES.with(|p| p.borrow().contains(label))
                        && pixel_line_close(w, ours) => {}
                Some(w) => bad.push(format!("{label}: Wine {w}, ours {ours}")),
                None => bad.push(format!("{label}: not in Wine's output (ours {ours})")),
            }
        }
        assert!(bad.is_empty(), "differs from Wine:\n{}", bad.join("\n"));
    }
}

fn r32(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn w32(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn wf(ctx: &mut Context, at: u32, v: f32) {
    w32(ctx, at, v.to_bits())
}

fn rf(ctx: &Context, at: u32) -> f32 {
    f32::from_bits(r32(ctx, at))
}

fn fill(ctx: &mut Context, at: u32, len: u32, b: u8) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(b);
    }
}

fn set_iid(ctx: &mut Context, name: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, IID, &guid(name));
    IID
}

/// A context with 4MB of memory, a heap, a host window, and every ddraw and d3dim vtable made
/// up (the calls below go to the Rust methods directly).
fn setup() -> Context {
    setup_sized(0x40_0000)
}

/// As `setup`, with `size` bytes of guest memory (the heap all of it above 64K).
fn setup_sized(size: u32) -> Context {
    let ctx = context_with(size as usize);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, size - 0x1_0000);
    crate::user32::create_host_window("t", 640, 480);
    use crate::ddraw::*;
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw2::VTABLE = 0x8104;
        IDirectDraw4::VTABLE = 0x8108;
        IDirectDraw7::VTABLE = 0x810c;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface2::VTABLE = 0x8114;
        IDirectDrawSurface3::VTABLE = 0x8118;
        IDirectDrawSurface4::VTABLE = 0x811c;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawGammaControl::VTABLE = 0x8124;
        IDirectDrawPalette::VTABLE = 0x8128;
        IDirectDrawClipper::VTABLE = 0x812c;
        IDirect3D::VTABLE = 0x8200;
        IDirect3D2::VTABLE = 0x8204;
        IDirect3D3::VTABLE = 0x8230;
        IDirect3DDevice::VTABLE = 0x8208;
        IDirect3DDevice2::VTABLE = 0x820c;
        IDirect3DExecuteBuffer::VTABLE = 0x8210;
        IDirect3DViewport3::VTABLE = 0x8214;
        IDirect3DMaterial::VTABLE = 0x8218;
        IDirect3DMaterial2::VTABLE = 0x821c;
        IDirect3DMaterial3::VTABLE = 0x8220;
        IDirect3DLight::VTABLE = 0x8224;
        IDirect3DTexture::VTABLE = 0x8228;
        IDirect3DTexture2::VTABLE = 0x822c;
        IDirect3DDevice3::VTABLE = 0x8234;
    }
    ctx
}

/// The probe's make_surface: an RGB565 surface (or a Z buffer of `zbits`) through
/// IDirectDraw::CreateSurface.
fn make_surface(ctx: &mut Context, dd: u32, caps: u32, w: u32, h: u32, zbits: u32) -> u32 {
    let d = DESC;
    fill(ctx, d, 108, 0);
    w32(ctx, d, 108);
    let mut flags = 0x1 | 0x2 | 0x4; // DDSD_CAPS | HEIGHT | WIDTH
    w32(ctx, d + 8, h);
    w32(ctx, d + 12, w);
    if zbits != 0 {
        flags |= 0x40; // DDSD_ZBUFFERBITDEPTH
        w32(ctx, d + 24, zbits);
    } else {
        flags |= 0x1000; // DDSD_PIXELFORMAT
        let pf = d + 72;
        w32(ctx, pf, 32);
        w32(ctx, pf + 4, 0x40); // DDPF_RGB
        w32(ctx, pf + 12, 16);
        w32(ctx, pf + 16, 0xf800);
        w32(ctx, pf + 20, 0x07e0);
        w32(ctx, pf + 24, 0x001f);
    }
    w32(ctx, d + 4, flags);
    w32(ctx, d + 104, caps);
    let hr = IDirectDraw::CreateSurface(ctx, dd, d, OUT, 0);
    assert_eq!(hr as u32, 0, "make_surface {caps:#x}");
    r32(ctx, OUT)
}

const OFFSCREENPLAIN: u32 = 0x40;
const SYSTEMMEMORY: u32 = 0x800;
const TEXTURE: u32 = 0x1000;
const DEVICE3D: u32 = 0x2000;
const VIDEOMEMORY: u32 = 0x4000;
const ZBUFFER: u32 = 0x2_0000;

/// IDirectDraw AddRef then Release: the count after the AddRef minus one, as the probe's
/// `(AddRef, Release)` comma expression prints Release's result.
fn dd_ref(ctx: &mut Context, dd: u32) -> u32 {
    IDirectDraw::AddRef(ctx, dd);
    IDirectDraw::Release(ctx, dd)
}

fn surf_ref(ctx: &mut Context, s: u32) -> u32 {
    IDirectDrawSurface::AddRef(ctx, s);
    IDirectDrawSurface::Release(ctx, s)
}

fn probe_d3d(r: &mut Rec, ctx: &mut Context, dd: u32) {
    r.n("dd.AddRef", IDirectDraw::AddRef(ctx, dd));
    r.n("dd.Release", IDirectDraw::Release(ctx, dd));
    let iid = set_iid(ctx, "IID_IDirect3D");
    r.p(
        "dd.QI.d3d1",
        IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32,
    );
    let d3d1 = r32(ctx, OUT);
    r.n("dd.ref_after_d3d1", dd_ref(ctx, dd));
    let iid = set_iid(ctx, "IID_IDirect3D2");
    r.p(
        "dd.QI.d3d2",
        IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32,
    );
    let d3d2 = r32(ctx, OUT);
    r.n("dd.ref_after_d3d2", dd_ref(ctx, dd));
    r.n("d3d1.AddRef", IDirect3D::AddRef(ctx, d3d1));
    r.n("d3d1.Release", IDirect3D::Release(ctx, d3d1));
    r.n("d3d2.AddRef", IDirect3D2::AddRef(ctx, d3d2));
    r.n("d3d2.Release", IDirect3D2::Release(ctx, d3d2));
    let iid = set_iid(ctx, "IID_IDirect3D");
    r.p("d3d1.Initialize", IDirect3D::Initialize(ctx, d3d1, iid));
    let iid = set_iid(ctx, "IID_IDirectDraw");
    r.p("d3d1.QI.dd", IDirect3D::QueryInterface(ctx, d3d1, iid, OUT));
    let unk = r32(ctx, OUT);
    if unk != 0 {
        r.line("d3d1.QI.dd.same", ((unk == dd) as u32).to_string());
        IDirectDraw::Release(ctx, unk);
    }
    let iid = set_iid(ctx, "IID_IDirect3D");
    r.p(
        "d3d2.QI.d3d1",
        IDirect3D2::QueryInterface(ctx, d3d2, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    if unk != 0 {
        r.line("d3d2.QI.d3d1.same", ((unk == d3d1) as u32).to_string());
        IDirect3D::Release(ctx, unk);
    }
    r.p(
        "d3d2.EnumDevices.null",
        IDirect3D2::EnumDevices(ctx, d3d2, 0, 0),
    );

    fill(ctx, FDS, 92, 0);
    fill(ctx, FDR, 524, 0);
    r.p(
        "d3d2.FindDevice.badsize",
        IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR),
    );
    w32(ctx, FDS, 92);
    w32(ctx, FDR, 524);
    let hr = IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR);
    let (hw, sw) = (r32(ctx, FDR + 20), r32(ctx, FDR + 20 + 252));
    r.pv("d3d2.FindDevice", hr, format!("hw {hw} sw {sw}"));
    w32(ctx, FDS + 4, 2); // D3DFDS_GUID
    let put = |ctx: &mut Context, name: &str| {
        crate::guest::write_bytes(&mut ctx.memory, FDS + 16, &guid(name))
    };
    put(ctx, "IID_IDirect3DRampDevice");
    r.p(
        "d3d2.FindDevice.ramp",
        IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR),
    );
    put(ctx, "IID_IDirect3DRefDevice");
    r.p(
        "d3d2.FindDevice.ref",
        IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR),
    );
    put(ctx, "IID_IDirect3DMMXDevice");
    r.p(
        "d3d1.FindDevice.mmx",
        IDirect3D::FindDevice(ctx, d3d1, FDS, FDR),
    );
    r.p(
        "d3d2.FindDevice.mmx",
        IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR),
    );
    put(ctx, "IID_IDirect3DHALDevice");
    w32(ctx, FDR, 4 + 16 + 2 * 172);
    let hr = IDirect3D::FindDevice(ctx, d3d1, FDS, FDR);
    r.pv(
        "d3d1.FindDevice.v1size",
        hr,
        format!("hw {}", r32(ctx, FDR + 20)),
    );
    w32(ctx, FDR, 4 + 16 + 2 * 204);
    let hr = IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR);
    r.pv(
        "d3d2.FindDevice.v2size",
        hr,
        format!("hw {}", r32(ctx, FDR + 20)),
    );
    w32(ctx, FDR, 99);
    r.p(
        "d3d2.FindDevice.badresult",
        IDirect3D2::FindDevice(ctx, d3d2, FDS, FDR),
    );

    // Materials.
    r.p(
        "d3d1.CreateMaterial",
        IDirect3D::CreateMaterial(ctx, d3d1, OUT, 0),
    );
    let m1 = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IDirect3DMaterial2");
    r.p(
        "m1.QI.m2",
        IDirect3DMaterial::QueryInterface(ctx, m1, iid, OUT),
    );
    let m2 = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IDirect3DMaterial3");
    r.p(
        "m1.QI.m3",
        IDirect3DMaterial::QueryInterface(ctx, m1, iid, OUT),
    );
    let m3 = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IUnknown");
    r.p(
        "m1.QI.unk",
        IDirect3DMaterial::QueryInterface(ctx, m1, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("m1.QI.unk.is_m3", ((unk == m3) as u32).to_string());
    r.n("m1.Release.unk", IDirect3DMaterial3::Release(ctx, unk));
    let iid = set_iid(ctx, "IID_IDirect3D");
    w32(ctx, OUT, 0xdead);
    r.p(
        "m1.QI.d3d",
        IDirect3DMaterial::QueryInterface(ctx, m1, iid, OUT),
    );
    r.line("m1.QI.d3d.out", ((r32(ctx, OUT) == 0) as u32).to_string());
    r.n("m1.AddRef", IDirect3DMaterial::AddRef(ctx, m1));
    r.n("m3.Release", IDirect3DMaterial3::Release(ctx, m3));
    r.p(
        "m1.Initialize",
        IDirect3DMaterial::Initialize(ctx, m1, d3d1),
    );
    r.p("m1.Reserve", IDirect3DMaterial::Reserve(ctx, m1));
    r.p("m1.Unreserve", IDirect3DMaterial::Unreserve(ctx, m1));
    w32(ctx, OUT, 0xdead);
    w32(ctx, OUT2, 0xdead);
    r.p(
        "m1.GetHandle",
        IDirect3DMaterial::GetHandle(ctx, m1, 0, OUT),
    );
    r.p(
        "m2.GetHandle",
        IDirect3DMaterial2::GetHandle(ctx, m2, 0, OUT2),
    );
    let h1 = r32(ctx, OUT);
    r.line("m.handles", format!("{} {}", h1, r32(ctx, OUT2)));
    fill(ctx, MISC, 80, 0);
    w32(ctx, MISC, 80);
    wf(ctx, MISC + 4, 0.5);
    wf(ctx, MISC + 68, 2.0);
    w32(ctx, MISC + 72, 7);
    w32(ctx, MISC + 76, 3);
    r.p(
        "m2.SetMaterial",
        IDirect3DMaterial2::SetMaterial(ctx, m2, MISC),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 8);
    let hr = IDirect3DMaterial::GetMaterial(ctx, m1, BUF);
    let b = |ctx: &Context, i: u32| hx(r32(ctx, BUF + 4 * i));
    r.pv(
        "m1.GetMaterial.size8",
        hr,
        format!("{} {} {}", b(ctx, 0), b(ctx, 1), b(ctx, 2)),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 80);
    let hr = IDirect3DMaterial::GetMaterial(ctx, m1, BUF);
    r.pv(
        "m1.GetMaterial",
        hr,
        format!(
            "{} {} {} {} {} {}",
            b(ctx, 0),
            b(ctx, 1),
            b(ctx, 17),
            b(ctx, 18),
            b(ctx, 19),
            b(ctx, 20)
        ),
    );
    fill(ctx, BUF, 128, 0);
    w32(ctx, BUF, 12);
    wf(ctx, BUF + 4, 0.25);
    wf(ctx, BUF + 8, 0.75);
    r.p(
        "m1.SetMaterial.size12",
        IDirect3DMaterial::SetMaterial(ctx, m1, BUF),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 80);
    let hr = IDirect3DMaterial::GetMaterial(ctx, m1, BUF);
    r.pv(
        "m1.GetMaterial.after12",
        hr,
        format!(
            "{} {} {} {} {}",
            b(ctx, 0),
            b(ctx, 1),
            b(ctx, 2),
            b(ctx, 3),
            b(ctx, 17)
        ),
    );

    // Lights.
    r.p(
        "d3d2.CreateLight",
        IDirect3D2::CreateLight(ctx, d3d2, OUT, 0),
    );
    let light = r32(ctx, OUT);
    r.p(
        "d3d2.CreateLight.outer",
        IDirect3D2::CreateLight(ctx, d3d2, OUT2, d3d2),
    );
    let iid = set_iid(ctx, "IID_IDirect3DLight");
    r.p(
        "light.QI.light",
        IDirect3DLight::QueryInterface(ctx, light, iid, OUT2),
    );
    let iid = set_iid(ctx, "IID_IUnknown");
    r.p(
        "light.QI.unk",
        IDirect3DLight::QueryInterface(ctx, light, iid, OUT2),
    );
    r.p(
        "light.Initialize",
        IDirect3DLight::Initialize(ctx, light, d3d1),
    );
    let l2 = MISC + 0x100;
    fill(ctx, l2, 80, 0);
    w32(ctx, l2, 76);
    r.p(
        "light.SetLight.type0",
        IDirect3DLight::SetLight(ctx, light, l2),
    );
    w32(ctx, l2 + 4, 5);
    r.p(
        "light.SetLight.type5",
        IDirect3DLight::SetLight(ctx, light, l2),
    );
    w32(ctx, l2 + 4, 1); // D3DLIGHT_POINT
    wf(ctx, l2 + 8, 1.0);
    wf(ctx, l2 + 48, 10.0);
    r.p(
        "light.SetLight.v1",
        IDirect3DLight::SetLight(ctx, light, l2),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 80);
    let hr = IDirect3DLight::GetLight(ctx, light, BUF);
    r.pv(
        "light.GetLight.after_v1",
        hr,
        format!(
            "size {} type {} flags {}",
            r32(ctx, BUF),
            r32(ctx, BUF + 4),
            b(ctx, 19)
        ),
    );
    w32(ctx, l2, 80);
    w32(ctx, l2 + 76, 2); // D3DLIGHT_NO_SPECULAR
    r.p(
        "light.SetLight.v2",
        IDirect3DLight::SetLight(ctx, light, l2),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 8);
    let hr = IDirect3DLight::GetLight(ctx, light, BUF);
    r.pv(
        "light.GetLight.size8",
        hr,
        format!("{} {} {}", b(ctx, 0), b(ctx, 1), b(ctx, 2)),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 80);
    let hr = IDirect3DLight::GetLight(ctx, light, BUF);
    r.pv(
        "light.GetLight.after_v2",
        hr,
        format!("size {} flags {}", r32(ctx, BUF), b(ctx, 19)),
    );

    // Viewports without a device.
    r.p(
        "d3d1.CreateViewport",
        IDirect3D::CreateViewport(ctx, d3d1, OUT, 0),
    );
    let vp = r32(ctx, OUT);
    r.p(
        "d3d1.CreateViewport.outer",
        IDirect3D::CreateViewport(ctx, d3d1, OUT2, d3d1),
    );
    let iid = set_iid(ctx, "IID_IDirect3DViewport3");
    r.p(
        "vp.QI.vp3",
        IDirect3DViewport3::QueryInterface(ctx, vp, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("vp.QI.vp3.same", ((unk == vp) as u32).to_string());
    r.n("vp.Release.vp3", IDirect3DViewport3::Release(ctx, unk));
    let iid = set_iid(ctx, "IID_IDirect3D");
    r.p(
        "vp.QI.d3d",
        IDirect3DViewport3::QueryInterface(ctx, vp, iid, OUT),
    );
    r.p(
        "vp.Initialize",
        IDirect3DViewport3::Initialize(ctx, vp, d3d1),
    );
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    r.p(
        "vp.GetViewport.unset",
        IDirect3DViewport3::GetViewport(ctx, vp, V),
    );
    r.p(
        "vp.SetViewport.nodevice",
        IDirect3DViewport3::SetViewport(ctx, vp, V),
    );
    w32(ctx, V, 12);
    r.p(
        "vp.SetViewport.badsize",
        IDirect3DViewport3::SetViewport(ctx, vp, V),
    );
    r.p(
        "vp.SetViewport.null",
        IDirect3DViewport3::SetViewport(ctx, vp, 0),
    );
    r.p(
        "vp.SetBackground.bad",
        IDirect3DViewport3::SetBackground(ctx, vp, 0x1234),
    );
    r.p(
        "vp.SetBackground",
        IDirect3DViewport3::SetBackground(ctx, vp, h1),
    );
    w32(ctx, OUT, 0xdead);
    w32(ctx, OUT2, 7);
    let hr = IDirect3DViewport3::GetBackground(ctx, vp, OUT, OUT2);
    r.pv(
        "vp.GetBackground",
        hr,
        format!("{} {}", r32(ctx, OUT), r32(ctx, OUT2)),
    );
    r.p(
        "vp.LightElements",
        IDirect3DViewport3::LightElements(ctx, vp, 0, 0),
    );
    r.p("vp.AddLight", IDirect3DViewport3::AddLight(ctx, vp, light));
    r.p(
        "vp.AddLight.again",
        IDirect3DViewport3::AddLight(ctx, vp, light),
    );
    IDirect3DLight::AddRef(ctx, light);
    r.n("light.ref_in_vp", IDirect3DLight::Release(ctx, light));
    w32(ctx, OUT, 0xdead);
    r.p(
        "vp.NextLight.head",
        IDirect3DViewport3::NextLight(ctx, vp, 0, OUT, 2),
    );
    let nl = r32(ctx, OUT);
    r.line("vp.NextLight.head.same", ((nl == light) as u32).to_string());
    if nl == light {
        IDirect3DLight::Release(ctx, nl);
    }
    r.p(
        "vp.NextLight.next",
        IDirect3DViewport3::NextLight(ctx, vp, light, OUT, 1),
    );
    r.line(
        "vp.NextLight.next.null",
        ((r32(ctx, OUT) == 0) as u32).to_string(),
    );
    r.p(
        "vp.NextLight.bad",
        IDirect3DViewport3::NextLight(ctx, vp, light, OUT, 0x10),
    );
    r.p(
        "vp.DeleteLight",
        IDirect3DViewport3::DeleteLight(ctx, vp, light),
    );
    r.p(
        "vp.DeleteLight.again",
        IDirect3DViewport3::DeleteLight(ctx, vp, light),
    );
    r.p(
        "vp.Clear.nodevice",
        IDirect3DViewport3::Clear(ctx, vp, 0, 0, 1),
    );

    r.n("light.Release", IDirect3DLight::Release(ctx, light));
    r.n("m2.Release", IDirect3DMaterial2::Release(ctx, m2));
    r.n("m1.Release", IDirect3DMaterial::Release(ctx, m1));
    r.n("vp.Release", IDirect3DViewport3::Release(ctx, vp));
    r.n("d3d1.Release.final", IDirect3D::Release(ctx, d3d1));
    r.n("d3d2.Release.final", IDirect3D2::Release(ctx, d3d2));
}

fn probe_device2(r: &mut Rec, ctx: &mut Context, dd: u32) {
    let iid = set_iid(ctx, "IID_IDirect3D2");
    if IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32 != 0 {
        return;
    }
    let d3d2 = r32(ctx, OUT);
    let rt = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | VIDEOMEMORY, 64, 64, 0);
    let z = make_surface(ctx, dd, ZBUFFER | VIDEOMEMORY, 64, 64, 16);
    let sys = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | SYSTEMMEMORY, 64, 64, 0);
    r.p(
        "rt.AddAttachedSurface.z",
        IDirectDrawSurface::AddAttachedSurface(ctx, rt, z) as u32,
    );
    r.n("rt.ref_before", surf_ref(ctx, rt));
    let hal = |ctx: &mut Context| set_iid(ctx, "IID_IDirect3DHALDevice");
    let g = hal(ctx);
    r.p(
        "d3d2.CreateDevice.sysmem_hal",
        IDirect3D2::CreateDevice(ctx, d3d2, g, sys, OUT),
    );
    let g = hal(ctx);
    r.p(
        "d3d2.CreateDevice.z_target",
        IDirect3D2::CreateDevice(ctx, d3d2, g, z, OUT),
    );
    let g = hal(ctx);
    r.p(
        "d3d2.CreateDevice",
        IDirect3D2::CreateDevice(ctx, d3d2, g, rt, OUT),
    );
    let dev = r32(ctx, OUT);
    r.n("rt.ref_after_device", surf_ref(ctx, rt));
    r.n("dev.AddRef", IDirect3DDevice2::AddRef(ctx, dev));
    r.n("dev.Release", IDirect3DDevice2::Release(ctx, dev));
    let iid = set_iid(ctx, "IID_IDirect3DDevice");
    w32(ctx, OUT, 0);
    r.p(
        "dev.QI.dev1",
        IDirect3DDevice2::QueryInterface(ctx, dev, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    if unk != 0 {
        IDirect3DDevice::Release(ctx, unk);
    }
    let iid = set_iid(ctx, "IID_IDirect3DDevice3");
    r.p(
        "dev.QI.dev3",
        IDirect3DDevice2::QueryInterface(ctx, dev, iid, OUT),
    );
    let iid = set_iid(ctx, "IID_IDirectDrawSurface");
    r.p(
        "dev.QI.surface",
        IDirect3DDevice2::QueryInterface(ctx, dev, iid, OUT),
    );

    fill(ctx, HW, 252, 0);
    fill(ctx, HEL, 252, 0);
    r.p(
        "dev.GetCaps.size0",
        IDirect3DDevice2::GetCaps(ctx, dev, HW, HEL),
    );
    w32(ctx, HW, 204);
    w32(ctx, HEL, 204);
    let hr = IDirect3DDevice2::GetCaps(ctx, dev, HW, HEL);
    r.pv(
        "dev.GetCaps.v2",
        hr,
        format!(
            "size {} flags {} model {} maxvc {}",
            r32(ctx, HW),
            hx(r32(ctx, HW + 4)),
            r32(ctx, HW + 8),
            r32(ctx, HW + 168)
        ),
    );
    w32(ctx, HW, 100);
    r.p(
        "dev.GetCaps.size100",
        IDirect3DDevice2::GetCaps(ctx, dev, HW, HEL),
    );
    r.p("dev.GetStats.null", IDirect3DDevice2::GetStats(ctx, dev, 0));
    fill(ctx, MISC, 24, 0xaa);
    w32(ctx, MISC, 24);
    let hr = IDirect3DDevice2::GetStats(ctx, dev, MISC);
    r.pv(
        "dev.GetStats",
        hr,
        format!("{} {}", r32(ctx, MISC), r32(ctx, MISC + 4)),
    );

    let rs = |r: &mut Rec, ctx: &mut Context, name: &str, st: u32| {
        w32(ctx, OUT, 0xdead);
        let hr = IDirect3DDevice2::GetRenderState(ctx, dev, st, OUT);
        r.pv(&format!("dev.rs.{name}"), hr, hx(r32(ctx, OUT)));
    };
    rs(r, ctx, "TEXTUREMAPBLEND", 21);
    rs(r, ctx, "TEXTUREHANDLE", 1);
    rs(r, ctx, "ZENABLE", 7);
    rs(r, ctx, "SPECULARENABLE", 29);
    rs(r, ctx, "COLORKEYENABLE", 41);
    rs(r, ctx, "LIGHTING", 137);
    rs(r, ctx, "CULLMODE", 22);
    rs(r, ctx, "TEXTUREPERSPECTIVE", 4);
    rs(r, ctx, "ZFUNC", 23);
    rs(r, ctx, "SHADEMODE", 9);
    rs(r, ctx, "DITHERENABLE", 26);
    r.p(
        "dev.SetRenderState.BORDERCOLOR",
        IDirect3DDevice2::SetRenderState(ctx, dev, 43, 0),
    );
    r.p(
        "dev.SetRenderState.STIPPLE",
        IDirect3DDevice2::SetRenderState(ctx, dev, 64, 0),
    );
    r.p(
        "dev.SetRenderState.256",
        IDirect3DDevice2::SetRenderState(ctx, dev, 256, 0),
    );
    r.p(
        "dev.SetRenderState.LIGHTING",
        IDirect3DDevice2::SetRenderState(ctx, dev, 137, 0),
    );
    rs(r, ctx, "LIGHTING.after", 137);
    r.p(
        "dev.SetRenderState.TEXTUREMAPBLEND",
        IDirect3DDevice2::SetRenderState(ctx, dev, 21, 8),
    );
    rs(r, ctx, "TEXTUREMAPBLEND.after", 21);
    r.p(
        "dev.SetRenderState.TEXTUREHANDLE.bad",
        IDirect3DDevice2::SetRenderState(ctx, dev, 1, 0x1234),
    );
    r.p(
        "dev.GetRenderState.null",
        IDirect3DDevice2::GetRenderState(ctx, dev, 7, 0),
    );

    let ls = |r: &mut Rec, ctx: &mut Context, name: &str, st: u32| -> u32 {
        w32(ctx, OUT, 0xdead);
        let hr = IDirect3DDevice2::GetLightState(ctx, dev, st, OUT);
        let v = r32(ctx, OUT);
        r.pv(&format!("dev.ls.{name}"), hr, hx(v));
        v
    };
    ls(r, ctx, "MATERIAL", 1);
    ls(r, ctx, "AMBIENT", 2);
    ls(r, ctx, "COLORMODEL", 3);
    ls(r, ctx, "FOGMODE", 4);
    ls(r, ctx, "COLORVERTEX", 8);
    ls(r, ctx, "0", 0);
    ls(r, ctx, "9", 9);
    r.p(
        "dev.SetLightState.COLORMODEL.mono",
        IDirect3DDevice2::SetLightState(ctx, dev, 3, 1),
    );
    r.p(
        "dev.SetLightState.COLORMODEL.bad",
        IDirect3DDevice2::SetLightState(ctx, dev, 3, 3),
    );
    r.p(
        "dev.SetLightState.MATERIAL.bad",
        IDirect3DDevice2::SetLightState(ctx, dev, 1, 0x1234),
    );
    r.p(
        "dev.SetLightState.AMBIENT",
        IDirect3DDevice2::SetLightState(ctx, dev, 2, 0x0010_2030),
    );
    ls(r, ctx, "AMBIENT.after", 2);
    r.p(
        "d3d2.CreateMaterial",
        IDirect3D2::CreateMaterial(ctx, d3d2, OUT, 0),
    );
    let mat = r32(ctx, OUT);
    IDirect3DMaterial2::GetHandle(ctx, mat, dev, OUT);
    let mh = r32(ctx, OUT);
    r.p(
        "dev.SetLightState.MATERIAL",
        IDirect3DDevice2::SetLightState(ctx, dev, 1, mh),
    );
    let v = ls(r, ctx, "MATERIAL.after", 1);
    r.line("dev.ls.MATERIAL.is_handle", ((v == mh) as u32).to_string());

    // Transforms.
    let set_m = |ctx: &mut Context, vals: &[(u32, f32)]| {
        fill(ctx, MAT, 64, 0);
        for (i, v) in vals {
            wf(ctx, MAT + 4 * i, *v);
        }
    };
    // _11 0, _22 5, _33 10, _44 15, _41 12, _43 14.
    set_m(ctx, &[(0, 2.0), (5, 3.0), (10, 4.0), (15, 1.0), (14, 5.0)]);
    r.p(
        "dev.SetTransform.proj",
        IDirect3DDevice2::SetTransform(ctx, dev, 3, MAT),
    );
    fill(ctx, MAT, 64, 0);
    let hr = IDirect3DDevice2::GetTransform(ctx, dev, 3, MAT);
    r.pv(
        "dev.GetTransform.proj",
        hr,
        format!(
            "{} {} {} {}",
            fx(rf(ctx, MAT)),
            fx(rf(ctx, MAT + 20)),
            fx(rf(ctx, MAT + 40)),
            fx(rf(ctx, MAT + 56))
        ),
    );
    r.p(
        "dev.SetTransform.null",
        IDirect3DDevice2::SetTransform(ctx, dev, 1, 0),
    );
    set_m(ctx, &[(0, 1.0), (5, 1.0), (10, 1.0), (15, 1.0), (12, 7.0)]);
    r.p(
        "dev.MultiplyTransform.world",
        IDirect3DDevice2::MultiplyTransform(ctx, dev, 1, MAT),
    );
    r.p(
        "dev.MultiplyTransform.world2",
        IDirect3DDevice2::MultiplyTransform(ctx, dev, 1, MAT),
    );
    fill(ctx, MAT, 64, 0);
    let hr = IDirect3DDevice2::GetTransform(ctx, dev, 1, MAT);
    r.pv(
        "dev.GetTransform.world",
        hr,
        format!("{} {}", fx(rf(ctx, MAT + 48)), fx(rf(ctx, MAT))),
    );
    wf(ctx, MAT, 2.0);
    r.p(
        "dev.MultiplyTransform.proj",
        IDirect3DDevice2::MultiplyTransform(ctx, dev, 3, MAT),
    );
    fill(ctx, MAT, 64, 0);
    let hr = IDirect3DDevice2::GetTransform(ctx, dev, 3, MAT);
    r.pv(
        "dev.GetTransform.proj2",
        hr,
        format!(
            "{} {} {}",
            fx(rf(ctx, MAT)),
            fx(rf(ctx, MAT + 48)),
            fx(rf(ctx, MAT + 56))
        ),
    );

    // Scenes.
    r.p("dev.EndScene.outside", IDirect3DDevice2::EndScene(ctx, dev));
    r.p("dev.BeginScene", IDirect3DDevice2::BeginScene(ctx, dev));
    r.p(
        "dev.BeginScene.again",
        IDirect3DDevice2::BeginScene(ctx, dev),
    );
    r.p("dev.EndScene", IDirect3DDevice2::EndScene(ctx, dev));

    // Viewports.
    r.p(
        "d3d2.CreateViewport",
        IDirect3D2::CreateViewport(ctx, d3d2, OUT, 0),
    );
    let vp = r32(ctx, OUT);
    r.p(
        "d3d2.CreateViewport.b",
        IDirect3D2::CreateViewport(ctx, d3d2, OUT, 0),
    );
    let vp_b = r32(ctx, OUT);
    let vref = |ctx: &mut Context, v: u32| {
        IDirect3DViewport3::AddRef(ctx, v);
        IDirect3DViewport3::Release(ctx, v)
    };
    r.p(
        "dev.GetCurrentViewport.none",
        IDirect3DDevice2::GetCurrentViewport(ctx, dev, OUT3),
    );
    r.p(
        "dev.SetCurrentViewport.notadded",
        IDirect3DDevice2::SetCurrentViewport(ctx, dev, vp),
    );
    r.p(
        "dev.SetCurrentViewport.null",
        IDirect3DDevice2::SetCurrentViewport(ctx, dev, 0),
    );
    r.p(
        "dev.AddViewport",
        IDirect3DDevice2::AddViewport(ctx, dev, vp),
    );
    r.n("vp.ref_after_add", vref(ctx, vp));
    r.p(
        "dev.AddViewport.b",
        IDirect3DDevice2::AddViewport(ctx, dev, vp_b),
    );
    w32(ctx, OUT3, 0xdead);
    r.p(
        "dev.NextViewport.head",
        IDirect3DDevice2::NextViewport(ctx, dev, vp, OUT3, 2),
    );
    r.line(
        "dev.NextViewport.head.is_b",
        ((r32(ctx, OUT3) == vp_b) as u32).to_string(),
    );
    r.p(
        "dev.NextViewport.tail",
        IDirect3DDevice2::NextViewport(ctx, dev, vp, OUT3, 4),
    );
    r.line(
        "dev.NextViewport.tail.is_a",
        ((r32(ctx, OUT3) == vp) as u32).to_string(),
    );
    r.p(
        "dev.NextViewport.next",
        IDirect3DDevice2::NextViewport(ctx, dev, vp, OUT3, 1),
    );
    r.line(
        "dev.NextViewport.next.null",
        ((r32(ctx, OUT3) == 0) as u32).to_string(),
    );
    r.p(
        "dev.NextViewport.bad",
        IDirect3DDevice2::NextViewport(ctx, dev, vp, OUT3, 0),
    );
    r.n("vp.ref_after_next", vref(ctx, vp));
    r.p(
        "dev.SetCurrentViewport",
        IDirect3DDevice2::SetCurrentViewport(ctx, dev, vp),
    );
    r.n("vp.ref_after_current", vref(ctx, vp));
    r.p(
        "dev.GetCurrentViewport",
        IDirect3DDevice2::GetCurrentViewport(ctx, dev, OUT3),
    );
    let got = r32(ctx, OUT3);
    r.line(
        "dev.GetCurrentViewport.same",
        ((got == vp) as u32).to_string(),
    );
    r.n("vp.ref_after_getcurrent", vref(ctx, vp));
    IDirect3DViewport3::Release(ctx, got);

    let set_v = |ctx: &mut Context, w: [u32; 4], f: [f32; 6]| {
        fill(ctx, V, 44, 0);
        w32(ctx, V, 44);
        for (i, x) in w.iter().enumerate() {
            w32(ctx, V + 4 + 4 * i as u32, *x);
        }
        for (i, x) in f.iter().enumerate() {
            wf(ctx, V + 20 + 4 * i as u32, *x);
        }
    };
    set_v(ctx, [0, 0, 65, 64], [-1.0, 1.0, 2.0, 2.0, 0.0, 1.0]);
    r.p(
        "vp.SetViewport2.toowide",
        IDirect3DViewport3::SetViewport2(ctx, vp, V),
    );
    set_v(ctx, [8, 4, 32, 16], [-2.0, 3.0, 4.0, 8.0, 0.25, 0.75]);
    r.p(
        "vp.SetViewport2",
        IDirect3DViewport3::SetViewport2(ctx, vp, V),
    );
    let vw = |ctx: &Context, i: u32| r32(ctx, V + 4 * i);
    let vf = |ctx: &Context, i: u32| fx(rf(ctx, V + 4 * i));
    fill(ctx, V, 44, 0xaa);
    w32(ctx, V, 44);
    let hr = IDirect3DViewport3::GetViewport(ctx, vp, V);
    r.pv(
        "vp.GetViewport.from2",
        hr,
        format!(
            "{} {} {} {} {} {} {} {} {} {} {}",
            vw(ctx, 0),
            vw(ctx, 1),
            vw(ctx, 2),
            vw(ctx, 3),
            vw(ctx, 4),
            vf(ctx, 5),
            vf(ctx, 6),
            vf(ctx, 7),
            vf(ctx, 8),
            vf(ctx, 9),
            vf(ctx, 10)
        ),
    );
    fill(ctx, MAT, 64, 0);
    let hr = IDirect3DDevice2::GetTransform(ctx, dev, 3, MAT);
    r.pv(
        "dev.GetTransform.proj_vp",
        hr,
        format!("{} {}", fx(rf(ctx, MAT)), fx(rf(ctx, MAT + 48))),
    );
    set_v(ctx, [2, 6, 40, 20], [20.0, 5.0, 1.0, 2.0, 0.5, 0.6]);
    r.p(
        "vp.SetViewport",
        IDirect3DViewport3::SetViewport(ctx, vp, V),
    );
    fill(ctx, V, 44, 0xaa);
    w32(ctx, V, 44);
    let hr = IDirect3DViewport3::GetViewport(ctx, vp, V);
    r.pv(
        "vp.GetViewport",
        hr,
        format!(
            "{} {} {} {} {} {} {} {}",
            vw(ctx, 1),
            vw(ctx, 3),
            vf(ctx, 5),
            vf(ctx, 6),
            vf(ctx, 7),
            vf(ctx, 8),
            vf(ctx, 9),
            vf(ctx, 10)
        ),
    );
    fill(ctx, V, 44, 0xaa);
    w32(ctx, V, 44);
    let hr = IDirect3DViewport3::GetViewport2(ctx, vp, V);
    r.pv(
        "vp.GetViewport2.from1",
        hr,
        format!(
            "{} {} {} {} {} {} {} {} {} {}",
            vw(ctx, 1),
            vw(ctx, 2),
            vw(ctx, 3),
            vw(ctx, 4),
            vf(ctx, 5),
            vf(ctx, 6),
            vf(ctx, 7),
            vf(ctx, 8),
            vf(ctx, 9),
            vf(ctx, 10)
        ),
    );
    fill(ctx, BUF, 128, 0xaa);
    w32(ctx, BUF, 8);
    let hr = IDirect3DViewport3::GetViewport(ctx, vp, BUF);
    let b = |ctx: &Context, i: u32| hx(r32(ctx, BUF + 4 * i));
    r.pv(
        "vp.GetViewport.size8",
        hr,
        format!("{} {} {}", b(ctx, 0), b(ctx, 1), b(ctx, 2)),
    );

    // TransformVertices.
    {
        set_m(ctx, &[(0, 1.0), (5, 1.0), (10, 1.0), (15, 1.0)]);
        for t in [3, 1, 2] {
            IDirect3DDevice2::SetTransform(ctx, dev, t, MAT);
        }
        let verts: [[u32; 8]; 2] = [
            [
                0.5f32.to_bits(),
                (-0.25f32).to_bits(),
                0.5f32.to_bits(),
                0,
                1,
                2,
                3,
                4,
            ],
            [5.0f32.to_bits(), 0, 0.5f32.to_bits(), 0, 5, 6, 7, 8],
        ];
        for (i, v) in verts.iter().enumerate() {
            for (j, w) in v.iter().enumerate() {
                w32(ctx, VIN + 32 * i as u32 + 4 * j as u32, *w);
            }
        }
        fill(ctx, TD, 52, 0);
        fill(ctx, VOUT, 64, 0xaa);
        fill(ctx, HOUT, 32, 0xaa);
        w32(ctx, TD, 52);
        w32(ctx, TD + 4, VIN);
        w32(ctx, TD + 8, 32);
        w32(ctx, TD + 12, VOUT);
        w32(ctx, TD + 16, 32);
        w32(ctx, TD + 20, HOUT);
        w32(ctx, OUT, 0xdead);
        r.p(
            "vp.TransformVertices.noflags",
            IDirect3DViewport3::TransformVertices(ctx, vp, 2, TD, 0, OUT),
        );
        let o = |ctx: &Context, i: u32| fx(rf(ctx, VOUT + 4 * i));
        let hr = IDirect3DViewport3::TransformVertices(ctx, vp, 2, TD, 2, OUT);
        r.pv(
            "vp.TransformVertices.unclipped",
            hr,
            format!(
                "off {} out0 {} {} {} {} {} {} out1 {} {} {} {}",
                hx(r32(ctx, OUT)),
                o(ctx, 0),
                o(ctx, 1),
                o(ctx, 2),
                o(ctx, 3),
                r32(ctx, VOUT + 16),
                r32(ctx, VOUT + 28),
                o(ctx, 8),
                o(ctx, 9),
                o(ctx, 10),
                o(ctx, 11)
            ),
        );
        fill(ctx, VOUT, 64, 0xaa);
        let hr = IDirect3DViewport3::TransformVertices(ctx, vp, 2, TD, 1, OUT);
        let h = |ctx: &Context, i: u32| fx(rf(ctx, HOUT + 4 * i));
        r.pv(
            "vp.TransformVertices.clipped",
            hr,
            format!(
                "off {} h0 {} {} {} {} h1 {} {} out1 {} {} {} {}",
                hx(r32(ctx, OUT)),
                hx(r32(ctx, HOUT)),
                h(ctx, 1),
                h(ctx, 2),
                h(ctx, 3),
                hx(r32(ctx, HOUT + 16)),
                h(ctx, 5),
                o(ctx, 8),
                o(ctx, 9),
                o(ctx, 10),
                o(ctx, 11)
            ),
        );
        w32(ctx, TD, 4);
        r.p(
            "vp.TransformVertices.badsize",
            IDirect3DViewport3::TransformVertices(ctx, vp, 2, TD, 1, OUT),
        );
    }
    for (i, v) in [0u32, 0, 16, 16].iter().enumerate() {
        w32(ctx, RECT + 4 * i as u32, *v);
    }
    r.p(
        "vp.Clear.norects",
        IDirect3DViewport3::Clear(ctx, vp, 0, 0, 1),
    );
    r.p("vp.Clear", IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 3));
    fill(ctx, MISC, 32, 0xaa);
    let hr = IDirect3DDevice2::GetClipStatus(ctx, dev, MISC);
    let c = |ctx: &Context, i: u32| hx(r32(ctx, MISC + 4 * i));
    r.pv(
        "dev.GetClipStatus",
        hr,
        format!(
            "{} {} {} {} {} {} {} {}",
            c(ctx, 0),
            c(ctx, 1),
            c(ctx, 2),
            c(ctx, 3),
            c(ctx, 4),
            c(ctx, 5),
            c(ctx, 6),
            c(ctx, 7)
        ),
    );
    r.p(
        "dev.SetClipStatus",
        IDirect3DDevice2::SetClipStatus(ctx, dev, MISC),
    );

    // Textures.
    let tex = make_surface(ctx, dd, TEXTURE | SYSTEMMEMORY, 16, 16, 0);
    let tex2 = make_surface(ctx, dd, TEXTURE | SYSTEMMEMORY, 16, 16, 0);
    r.n("tex.ref_before", surf_ref(ctx, tex));
    let iid = set_iid(ctx, "IID_IDirect3DTexture2");
    r.p(
        "tex.QI.tex2",
        IDirectDrawSurface::QueryInterface(ctx, tex, iid, OUT) as u32,
    );
    let t2 = r32(ctx, OUT);
    r.n("tex.ref_after_qi", surf_ref(ctx, tex));
    let iid = set_iid(ctx, "IID_IDirect3DTexture2");
    r.p(
        "tex2.QI.tex2",
        IDirectDrawSurface::QueryInterface(ctx, tex2, iid, OUT) as u32,
    );
    let t2b = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IDirectDrawSurface");
    r.p(
        "t2.QI.surface",
        IDirect3DTexture2::QueryInterface(ctx, t2, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("t2.QI.surface.same", ((unk == tex) as u32).to_string());
    if unk != 0 {
        IDirectDrawSurface::Release(ctx, unk);
    }
    r.n("t2.AddRef", IDirect3DTexture2::AddRef(ctx, t2));
    r.n("t2.Release", IDirect3DTexture2::Release(ctx, t2));
    r.p(
        "dev.SwapTextureHandles.nohandles",
        IDirect3DDevice2::SwapTextureHandles(ctx, dev, t2, t2b),
    );
    w32(ctx, OUT, 0xdead);
    w32(ctx, OUT2, 0xdead);
    r.p(
        "t2.GetHandle",
        IDirect3DTexture2::GetHandle(ctx, t2, dev, OUT),
    );
    r.p(
        "t2b.GetHandle",
        IDirect3DTexture2::GetHandle(ctx, t2b, dev, OUT2),
    );
    let (th, th2) = (r32(ctx, OUT), r32(ctx, OUT2));
    r.line(
        "t2.handles.distinct",
        format!(
            "{} nonzero {}",
            (th != th2) as u32,
            (th != 0 && th2 != 0) as u32
        ),
    );
    r.p(
        "dev.SetRenderState.TEXTUREHANDLE",
        IDirect3DDevice2::SetRenderState(ctx, dev, 1, th),
    );
    w32(ctx, OUT, 0);
    IDirect3DDevice2::GetRenderState(ctx, dev, 1, OUT);
    r.line(
        "dev.rs.TEXTUREHANDLE.is_th",
        ((r32(ctx, OUT) == th) as u32).to_string(),
    );
    r.p(
        "dev.SwapTextureHandles",
        IDirect3DDevice2::SwapTextureHandles(ctx, dev, t2, t2b),
    );
    w32(ctx, OUT, 0);
    IDirect3DTexture2::GetHandle(ctx, t2, dev, OUT);
    r.line(
        "t2.handle_after_swap.is_th2",
        ((r32(ctx, OUT) == th2) as u32).to_string(),
    );
    w32(ctx, OUT, 0);
    IDirect3DDevice2::GetRenderState(ctx, dev, 1, OUT);
    r.line(
        "dev.rs.TEXTUREHANDLE.after_swap.is_th2",
        ((r32(ctx, OUT) == th2) as u32).to_string(),
    );
    r.p(
        "t2.PaletteChanged",
        IDirect3DTexture2::PaletteChanged(ctx, t2, 0, 1),
    );
    r.p("t2.Load.self", IDirect3DTexture2::Load(ctx, t2, t2));
    r.p("t2.Load", IDirect3DTexture2::Load(ctx, t2, t2b));
    r.p(
        "dev.SetRenderState.TEXTUREHANDLE.0",
        IDirect3DDevice2::SetRenderState(ctx, dev, 1, 0),
    );

    // Render target.
    w32(ctx, OUT, 0);
    r.p(
        "dev.GetRenderTarget",
        IDirect3DDevice2::GetRenderTarget(ctx, dev, OUT),
    );
    let got = r32(ctx, OUT);
    r.line("dev.GetRenderTarget.same", ((got == rt) as u32).to_string());
    if got != 0 {
        IDirectDrawSurface::Release(ctx, got);
    }
    r.p(
        "dev.SetRenderTarget.tex",
        IDirect3DDevice2::SetRenderTarget(ctx, dev, tex, 0),
    );
    r.p(
        "dev.SetRenderTarget.same",
        IDirect3DDevice2::SetRenderTarget(ctx, dev, rt, 0),
    );
    w32(ctx, OUT, 0);
    r.p(
        "dev.GetDirect3D",
        IDirect3DDevice2::GetDirect3D(ctx, dev, OUT),
    );
    let got = r32(ctx, OUT);
    r.line("dev.GetDirect3D.same", ((got == d3d2) as u32).to_string());
    if got != 0 {
        IDirect3D2::Release(ctx, got);
    }
    r.p(
        "dev.Begin.badtype",
        IDirect3DDevice2::Begin(ctx, dev, 4, 4, 0),
    );
    r.p(
        "dev.BeginIndexed.badtype",
        IDirect3DDevice2::BeginIndexed(ctx, dev, 4, 4, 0, 0, 0),
    );
    r.p("dev.Vertex.null", IDirect3DDevice2::Vertex(ctx, dev, 0));
    r.p("dev.Index", IDirect3DDevice2::Index(ctx, dev, 0));
    r.p(
        "dev.DrawPrimitive.badtype",
        IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 4, BUF, 0, 0),
    );
    r.p(
        "dev.DrawPrimitive.zero",
        IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 3, BUF, 0, 0),
    );

    r.p(
        "dev.DeleteViewport.b",
        IDirect3DDevice2::DeleteViewport(ctx, dev, vp_b),
    );
    r.p(
        "dev.DeleteViewport.b.again",
        IDirect3DDevice2::DeleteViewport(ctx, dev, vp_b),
    );
    r.n("vp_b.Release", IDirect3DViewport3::Release(ctx, vp_b));
    r.n("t2.Release.final", IDirect3DTexture2::Release(ctx, t2));
    r.n("t2b.Release.final", IDirect3DTexture2::Release(ctx, t2b));
    r.n("tex.Release", IDirectDrawSurface::Release(ctx, tex));
    r.n("tex2.Release", IDirectDrawSurface::Release(ctx, tex2));
    r.n("mat.Release", IDirect3DMaterial2::Release(ctx, mat));
    r.n("dev.Release.final", IDirect3DDevice2::Release(ctx, dev));
    r.n("vp.Release.final", IDirect3DViewport3::Release(ctx, vp));
    r.n("rt.ref_after_device_release", surf_ref(ctx, rt));
    IDirectDrawSurface::Release(ctx, sys);
    IDirectDrawSurface::Release(ctx, z);
    IDirectDrawSurface::Release(ctx, rt);
    IDirect3D2::Release(ctx, d3d2);
}

fn probe_device1(r: &mut Rec, ctx: &mut Context, dd: u32) {
    let iid = set_iid(ctx, "IID_IDirect3D");
    if IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32 != 0 {
        return;
    }
    let d3d1 = r32(ctx, OUT);
    let rt = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | VIDEOMEMORY, 64, 64, 0);
    r.n("rt1.ref_before", surf_ref(ctx, rt));
    let iid = set_iid(ctx, "IID_IDirect3DHALDevice");
    r.p(
        "rt1.QI.hal",
        IDirectDrawSurface::QueryInterface(ctx, rt, iid, OUT) as u32,
    );
    let dev = r32(ctx, OUT);
    r.n("rt1.ref_after_device", surf_ref(ctx, rt));
    r.n("dev1.AddRef", IDirect3DDevice::AddRef(ctx, dev));
    r.n("dev1.Release", IDirect3DDevice::Release(ctx, dev));
    let iid = set_iid(ctx, "IID_IDirect3DRGBDevice");
    r.p(
        "rt1.QI.rgb",
        IDirectDrawSurface::QueryInterface(ctx, rt, iid, OUT) as u32,
    );
    let again = r32(ctx, OUT);
    r.line("rt1.QI.rgb.same", ((again == dev) as u32).to_string());
    r.n("dev1.Release.again", IDirect3DDevice::Release(ctx, again));
    let iid = set_iid(ctx, "IID_IDirect3DRampDevice");
    r.p(
        "rt1.QI.ramp",
        IDirectDrawSurface::QueryInterface(ctx, rt, iid, OUT) as u32,
    );
    let iid = set_iid(ctx, "IID_IDirectDrawSurface");
    r.p(
        "dev1.QI.surface",
        IDirect3DDevice::QueryInterface(ctx, dev, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("dev1.QI.surface.same", ((unk == rt) as u32).to_string());
    if unk != 0 {
        IDirectDrawSurface::Release(ctx, unk);
    }
    let iid = set_iid(ctx, "IID_IDirect3DDevice2");
    r.p(
        "dev1.QI.dev2",
        IDirect3DDevice::QueryInterface(ctx, dev, iid, OUT),
    );
    r.p(
        "dev1.Initialize",
        IDirect3DDevice::Initialize(ctx, dev, d3d1, 0, 0),
    );

    // Matrices.
    r.p(
        "dev1.CreateMatrix.null",
        IDirect3DDevice::CreateMatrix(ctx, dev, 0),
    );
    r.p(
        "dev1.CreateMatrix",
        IDirect3DDevice::CreateMatrix(ctx, dev, OUT),
    );
    r.p(
        "dev1.CreateMatrix.2",
        IDirect3DDevice::CreateMatrix(ctx, dev, OUT2),
    );
    let (mh, mh2) = (r32(ctx, OUT), r32(ctx, OUT2));
    r.line(
        "dev1.matrix_handles.distinct",
        ((mh != mh2) as u32).to_string(),
    );
    fill(ctx, MAT, 64, 0xaa);
    let hr = IDirect3DDevice::GetMatrix(ctx, dev, mh, MAT);
    r.pv(
        "dev1.GetMatrix.new",
        hr,
        format!("{} {}", fx(rf(ctx, MAT)), fx(rf(ctx, MAT + 60))),
    );
    wf(ctx, MAT, 3.0);
    r.p(
        "dev1.SetMatrix",
        IDirect3DDevice::SetMatrix(ctx, dev, mh, MAT),
    );
    r.p(
        "dev1.SetMatrix.bad",
        IDirect3DDevice::SetMatrix(ctx, dev, 0x777, MAT),
    );
    r.p(
        "dev1.SetMatrix.null",
        IDirect3DDevice::SetMatrix(ctx, dev, mh, 0),
    );
    r.p(
        "dev1.DeleteMatrix",
        IDirect3DDevice::DeleteMatrix(ctx, dev, mh2),
    );
    r.p(
        "dev1.DeleteMatrix.again",
        IDirect3DDevice::DeleteMatrix(ctx, dev, mh2),
    );
    r.p(
        "dev1.GetMatrix.deleted",
        IDirect3DDevice::GetMatrix(ctx, dev, mh2, MAT),
    );
    r.p(
        "dev1.CreateMatrix.reuse",
        IDirect3DDevice::CreateMatrix(ctx, dev, OUT2),
    );
    r.line(
        "dev1.matrix_handle.reused",
        ((r32(ctx, OUT2) != mh) as u32).to_string(),
    );

    r.p("dev1.Pick", IDirect3DDevice::Pick(ctx, dev, 0, 0, 0, 0));
    r.p(
        "dev1.GetPickRecords",
        IDirect3DDevice::GetPickRecords(ctx, dev, 0, 0),
    );
    r.p("dev1.BeginScene", IDirect3DDevice::BeginScene(ctx, dev));
    r.p("dev1.EndScene", IDirect3DDevice::EndScene(ctx, dev));

    // Execute buffers.
    let desc = MISC;
    fill(ctx, desc, 20, 0);
    w32(ctx, desc, 20);
    w32(ctx, desc + 4, 1); // D3DDEB_BUFSIZE
    w32(ctx, desc + 12, 1024);
    r.p(
        "dev1.CreateExecuteBuffer.outer",
        IDirect3DDevice::CreateExecuteBuffer(ctx, dev, desc, OUT, dev),
    );
    r.p(
        "dev1.CreateExecuteBuffer",
        IDirect3DDevice::CreateExecuteBuffer(ctx, dev, desc, OUT, 0),
    );
    let eb = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IDirect3DExecuteBuffer");
    r.p(
        "eb.QI.eb",
        IDirect3DExecuteBuffer::QueryInterface(ctx, eb, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("eb.QI.eb.same", ((unk == eb) as u32).to_string());
    r.n("eb.Release.qi", IDirect3DExecuteBuffer::Release(ctx, unk));
    let iid = set_iid(ctx, "IID_IDirect3DDevice");
    r.p(
        "eb.QI.dev",
        IDirect3DExecuteBuffer::QueryInterface(ctx, eb, iid, OUT),
    );
    r.p(
        "eb.Initialize",
        IDirect3DExecuteBuffer::Initialize(ctx, eb, dev, desc),
    );
    fill(ctx, BUF, 64, 0xaa);
    w32(ctx, BUF, 20);
    let hr = IDirect3DExecuteBuffer::Lock(ctx, eb, BUF);
    let b = |ctx: &Context, i: u32| r32(ctx, BUF + 4 * i);
    r.pv(
        "eb.Lock",
        hr,
        format!(
            "size {} flags {} caps {} bufsize {} data {}",
            b(ctx, 0),
            hx(b(ctx, 1)),
            hx(b(ctx, 2)),
            b(ctx, 3),
            (b(ctx, 4) != 0) as u32
        ),
    );
    r.p("eb.Lock.again", IDirect3DExecuteBuffer::Lock(ctx, eb, BUF));
    r.p("eb.Unlock", IDirect3DExecuteBuffer::Unlock(ctx, eb));
    r.p("eb.Unlock.again", IDirect3DExecuteBuffer::Unlock(ctx, eb));
    let data = MISC + 0x40;
    fill(ctx, data, 48, 0);
    w32(ctx, data, 12);
    r.p(
        "eb.SetExecuteData.badsize",
        IDirect3DExecuteBuffer::SetExecuteData(ctx, eb, data),
    );
    for (i, v) in [48u32, 0, 3, 96, 32].iter().enumerate() {
        w32(ctx, data + 4 * i as u32, *v);
    }
    r.p(
        "eb.SetExecuteData",
        IDirect3DExecuteBuffer::SetExecuteData(ctx, eb, data),
    );
    fill(ctx, BUF, 64, 0xaa);
    let hr = IDirect3DExecuteBuffer::GetExecuteData(ctx, eb, BUF);
    r.pv(
        "eb.GetExecuteData",
        hr,
        format!(
            "{} {} {} {} {} {}",
            b(ctx, 0),
            b(ctx, 1),
            b(ctx, 2),
            b(ctx, 3),
            b(ctx, 4),
            hx(b(ctx, 11))
        ),
    );
    r.p(
        "eb.Validate",
        IDirect3DExecuteBuffer::Validate(ctx, eb, 0, 0, 0, 0),
    );
    r.p("eb.Optimize", IDirect3DExecuteBuffer::Optimize(ctx, eb, 0));
    // A buffer given its memory (the probe's 64-byte buf).
    let mem = MISC + 0x100;
    w32(ctx, desc + 4, 1 | 4);
    w32(ctx, desc + 12, 64);
    w32(ctx, desc + 16, mem);
    r.p(
        "dev1.CreateExecuteBuffer.lpdata",
        IDirect3DDevice::CreateExecuteBuffer(ctx, dev, desc, OUT, 0),
    );
    let eb2 = r32(ctx, OUT);
    let lk = MISC + 0x200;
    fill(ctx, lk, 32, 0);
    w32(ctx, lk, 20);
    let hr = IDirect3DExecuteBuffer::Lock(ctx, eb2, lk);
    r.pv(
        "eb2.Lock",
        hr,
        format!(
            "flags {} bufsize {} same {}",
            hx(r32(ctx, lk + 4)),
            r32(ctx, lk + 12),
            (r32(ctx, lk + 16) == mem) as u32
        ),
    );
    r.n("eb2.Release", IDirect3DExecuteBuffer::Release(ctx, eb2));
    w32(ctx, desc + 4, 0);
    r.p(
        "dev1.CreateExecuteBuffer.noflags",
        IDirect3DDevice::CreateExecuteBuffer(ctx, dev, desc, OUT, 0),
    );
    let eb3 = r32(ctx, OUT);
    fill(ctx, lk, 32, 0xaa);
    w32(ctx, lk, 20);
    let hr = IDirect3DExecuteBuffer::Lock(ctx, eb3, lk);
    r.pv(
        "eb3.Lock",
        hr,
        format!(
            "flags {} bufsize {} data {}",
            hx(r32(ctx, lk + 4)),
            r32(ctx, lk + 12),
            hx(r32(ctx, lk + 16))
        ),
    );
    r.n("eb3.Release", IDirect3DExecuteBuffer::Release(ctx, eb3));
    r.p(
        "dev1.CreateViewport",
        IDirect3D::CreateViewport(ctx, d3d1, OUT, 0),
    );
    let vp = r32(ctx, OUT);
    r.p(
        "dev1.AddViewport",
        IDirect3DDevice::AddViewport(ctx, dev, vp),
    );
    r.p(
        "dev1.Execute.null",
        IDirect3DDevice::Execute(ctx, dev, 0, vp, 0),
    );
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    w32(ctx, V + 12, 200);
    w32(ctx, V + 16, 64);
    wf(ctx, V + 20, 1.0);
    wf(ctx, V + 24, 1.0);
    let hr = IDirect3DViewport3::SetViewport(ctx, vp, V);
    r.pv("vp1.SetViewport.toowide_v1device", hr, "0".into());
    r.n("eb.Release", IDirect3DExecuteBuffer::Release(ctx, eb));
    r.p(
        "dev1.DeleteViewport",
        IDirect3DDevice::DeleteViewport(ctx, dev, vp),
    );
    r.n("vp1.Release", IDirect3DViewport3::Release(ctx, vp));
    r.n("dev1.Release.final", IDirect3DDevice::Release(ctx, dev));
    r.n("rt1.ref_end", surf_ref(ctx, rt));
    r.n("rt1.Release", IDirectDrawSurface::Release(ctx, rt));
    IDirect3D::Release(ctx, d3d1);
}

fn probe_d3d3(r: &mut Rec, ctx: &mut Context, dd: u32) {
    r.n("d3d3.dd_ref_before", dd_ref(ctx, dd));
    let iid = set_iid(ctx, "IID_IDirect3D3");
    w32(ctx, OUT, 0);
    r.p(
        "d3d3.QI",
        IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32,
    );
    let d3d3 = r32(ctx, OUT);
    if d3d3 == 0 {
        return;
    }
    r.n("d3d3.dd_ref_after", dd_ref(ctx, dd));
    r.n("d3d3.AddRef", IDirect3D3::AddRef(ctx, d3d3));
    r.n("d3d3.Release", IDirect3D3::Release(ctx, d3d3));
    let iid = set_iid(ctx, "IID_IDirect3D");
    w32(ctx, OUT, 0);
    r.p(
        "d3d3.QI.d3d1",
        IDirect3D3::QueryInterface(ctx, d3d3, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    if unk != 0 {
        IDirect3D::Release(ctx, unk);
    }
    let iid = set_iid(ctx, "IID_IDirectDraw");
    w32(ctx, OUT, 0);
    r.p(
        "d3d3.QI.dd",
        IDirect3D3::QueryInterface(ctx, d3d3, iid, OUT),
    );
    let unk = r32(ctx, OUT);
    r.line("d3d3.QI.dd.same", ((unk == dd) as u32).to_string());
    if unk != 0 {
        IDirectDraw::Release(ctx, unk);
    }
    r.p(
        "d3d3.CreateMaterial.outer",
        IDirect3D3::CreateMaterial(ctx, d3d3, OUT, d3d3),
    );
    r.p(
        "d3d3.CreateMaterial",
        IDirect3D3::CreateMaterial(ctx, d3d3, OUT, 0),
    );
    let m3 = r32(ctx, OUT);
    r.n("d3d3.m3.Release", IDirect3DMaterial3::Release(ctx, m3));
    r.p(
        "d3d3.CreateViewport",
        IDirect3D3::CreateViewport(ctx, d3d3, OUT, 0),
    );
    let vp = r32(ctx, OUT);
    r.n("d3d3.vp.Release", IDirect3DViewport3::Release(ctx, vp));
    r.p(
        "d3d3.EnumDevices.null",
        IDirect3D3::EnumDevices(ctx, d3d3, 0, 0),
    );
    r.p(
        "d3d3.EvictManagedTextures",
        IDirect3D3::EvictManagedTextures(ctx, d3d3),
    );
    r.n("d3d3.Release.final", IDirect3D3::Release(ctx, d3d3));
    r.n("d3d3.dd_ref_end", dd_ref(ctx, dd));
}

/// The whole probe, in its order (its objects' handles and references carry from one part to
/// the next, as in Wine).
#[test]
fn d3dim_as_wine() {
    in_own_process(concat!(module_path!(), "::d3dim_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let mut r = Rec(vec![]);
        DirectDrawCreate(ctx, 0, OUT, 0);
        let dd = r32(ctx, OUT);
        r.p(
            "dd.SetCooperativeLevel",
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8) as u32,
        );
        probe_d3d(&mut r, ctx, dd);
        probe_device2(&mut r, ctx, dd);
        probe_device1(&mut r, ctx, dd);
        probe_render(&mut r, ctx, dd);
        probe_d3d3(&mut r, ctx, dd);
        r.n("dd.Release.final", IDirectDraw::Release(ctx, dd));
        r.check();
    });
}

/// EnumDevices' descriptions (the probe's ".enum" lines): the order Ramp, RGB, HAL, their sizes,
/// the flags, color models and texture caps bits each device gets (Wine: enum_devices_d3d3 and
/// ddraw_d3dcaps1_from_7 on the HAL caps), but for the HEL flags where Windows differs
/// (todo_wine in ddraw1.c/ddraw2.c test_enum_devices_caps_callback): the RGB device's are every
/// D3DDD_* bit but LINECAPS (0x7df), the HAL device's COLORMODEL | DEVCAPS | TRANSFORMCAPS |
/// LIGHTINGCAPS | BCLIPPING (0x1f).
#[test]
fn enum_device_descs_as_windows() {
    in_own_process(
        concat!(module_path!(), "::enum_device_descs_as_windows"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let mut got = vec![];
            for (version, size, tag) in [(1u32, caps::DESC_V1, "d3d1"), (2, caps::DESC_V2, "d3d2")]
            {
                for (g, _, name, hal, hel) in caps::devices(ctx, version, size) {
                    let d = |x: &caps::Desc| {
                        let w = |i: usize| x.get(i).copied().unwrap_or(0);
                        // POW2 | PERSPECTIVE of dpcTriCaps.dwTextureCaps.
                        format!(
                            "size {} flags {} model {} pow2 {}",
                            w(0),
                            hx(w(1)),
                            w(2),
                            w(caps::TRI_TEXCAPS) & 0x3
                        )
                    };
                    let name = String::from_utf8_lossy(name);
                    got.push(format!(
                        "{tag}.enum {g} {name} hal({}) hel({})",
                        d(&hal),
                        d(&hel)
                    ));
                }
            }
            let wine: Vec<String> = WINE
                .lines()
                .filter(|l| l.split_once(' ').is_some_and(|(k, _)| k.ends_with(".enum")))
                .map(|l| {
                    if l.contains(".enum rgb ") {
                        l.replace("hel(size 172 flags 0x7ff", "hel(size 172 flags 0x7df")
                            .replace("hel(size 204 flags 0x7ff", "hel(size 204 flags 0x7df")
                    } else if l.contains(".enum hal ") {
                        l.replace("hel(size 172 flags 0x7ff", "hel(size 172 flags 0x1f")
                            .replace("hel(size 204 flags 0x7ff", "hel(size 204 flags 0x1f")
                    } else {
                        l.to_string()
                    }
                })
                .collect();
            assert_eq!(got, wine);
        },
    );
}

/// Windows' descriptions where Wine's differ (todo_wine in ddraw1.c, ddraw2.c and ddraw4.c
/// test_enum_devices_caps_callback): a software device's HAL description is zero but for
/// dwSize and the four nested dwSize fields; the RGB HEL's device caps are FLOATTLVERTEX |
/// EXECUTESYSTEMMEMORY | TLVERTEXSYSTEMMEMORY | TEXTURESYSTEMMEMORY | DRAWPRIMTLVERTEX, plus
/// SORTINCREASINGZ | SORTEXACT before IDirect3D3, and its flags lack D3DDD_LINECAPS before
/// IDirect3D3 (ddraw4.c: all eleven); the HAL HEL's device caps are FLOATTLVERTEX, with no light
/// count, empty primitive caps, no bit depths and nothing past dwMaxVertexCount.
#[test]
fn enum_device_descs_software_hal_is_empty() {
    in_own_process(
        concat!(module_path!(), "::enum_device_descs_software_hal_is_empty"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            for (version, size) in [
                (1u32, caps::DESC_V1),
                (2, caps::DESC_V2),
                (3, caps::DESC_V3),
            ] {
                let words = size as usize / 4;
                for (g, _, _, hal, hel) in caps::devices(ctx, version, size) {
                    let at = |d: &caps::Desc, i: usize| d.get(i).copied().unwrap_or(0);
                    if g != "hal" {
                        for i in 1..words {
                            let want = match i {
                                4 => 8,
                                7 => 16,
                                11 | 25 => 56,
                                _ => 0,
                            };
                            assert_eq!(at(&hal, i), want, "v{version} {g} hal word {i}");
                        }
                    }
                    if g == "rgb" {
                        let (flags, caps) = if version <= 2 {
                            (0x7df, 0x55b)
                        } else {
                            (0x7ff, 0x551)
                        };
                        assert_eq!(at(&hel, 1), flags, "v{version} rgb hel flags");
                        assert_eq!(at(&hel, 3), caps, "v{version} rgb hel devcaps");
                    }
                    if g == "hal" {
                        assert_eq!(at(&hel, 3), 0x1, "v{version} hal hel devcaps");
                        assert_eq!(at(&hel, 5), 0x1, "transform caps CLIP");
                        assert_eq!(at(&hel, 6), 1, "bClipping");
                        assert_eq!(at(&hel, 8), 0xf, "lighting caps");
                        assert_eq!(at(&hel, 9), 1, "lighting model RGB");
                        assert_eq!(at(&hel, 42), at(&hal, 42), "max vertex count");
                        for i in (10..42).chain(43..words) {
                            let want = match i {
                                11 | 25 => 56,
                                _ => 0,
                            };
                            assert_eq!(at(&hel, i), want, "v{version} hal hel word {i}");
                        }
                    }
                }
            }
        },
    );
}

// ---- Rendering (the probe's probe_render) ----

/// The probe's print_pixels: RGB565 pixels of the 64x64 target at points well inside or outside
/// the triangles, read with Lock.
fn print_pixels(r: &mut Rec, ctx: &mut Context, label: &str, rt: u32) {
    const PTS: [(u32, u32); 6] = [(8, 8), (32, 32), (20, 40), (48, 16), (56, 56), (32, 10)];
    let d = DESC;
    fill(ctx, d, 108, 0);
    w32(ctx, d, 108);
    // DDLOCK_WAIT | DDLOCK_READONLY
    let hr = IDirectDrawSurface::Lock(ctx, rt, 0, d, 0x1 | 0x10, 0) as u32;
    let mut s = hx(hr);
    if hr == 0 {
        let (pitch, bits) = (r32(ctx, d + 16), r32(ctx, d + 36));
        for (x, y) in PTS {
            let px = ctx.memory.read::<u16>(bits + y * pitch + 2 * x);
            s.push_str(&format!(" {}", hx(px as u32)));
        }
        IDirectDrawSurface::Unlock(ctx, rt, 0);
    }
    PIXEL_LINES.with(|p| p.borrow_mut().insert(label.to_string()));
    r.line(label, s);
}

thread_local! {
    /// The labels print_pixels printed (compared by pixel_line_close).
    static PIXEL_LINES: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

fn clear_rt(ctx: &mut Context, vp: u32) {
    for (i, v) in [0u32, 0, 64, 64].iter().enumerate() {
        w32(ctx, RECT + 4 * i as u32, *v);
    }
    IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 1);
}

/// D3DTLVERTEX, D3DLVERTEX and D3DVERTEX records as the probe's arrays.
fn put_verts(ctx: &mut Context, at: u32, verts: &[[u32; 8]]) {
    for (i, v) in verts.iter().enumerate() {
        for (j, w) in v.iter().enumerate() {
            w32(ctx, at + 32 * i as u32 + 4 * j as u32, *w);
        }
    }
}

fn f(v: f32) -> u32 {
    v.to_bits()
}

fn tl_verts() -> [[u32; 8]; 3] {
    [
        [f(0.0), f(0.0), f(0.5), f(1.0), 0xffff_0000, 0, 0, 0],
        [f(60.0), f(0.0), f(0.5), f(1.0), 0xff00_ff00, 0, 0, 0],
        [f(0.0), f(60.0), f(0.5), f(1.0), 0xff00_00ff, 0, 0, 0],
    ]
}

fn lv_verts() -> [[u32; 8]; 3] {
    [
        [f(-1.0), f(1.0), f(0.5), 0, 0xffff_ff00, 0, 0, 0],
        [f(0.9), f(1.0), f(0.5), 0, 0xffff_ff00, 0, 0, 0],
        [f(-1.0), f(-0.9), f(0.5), 0, 0xff00_ffff, 0, 0, 0],
    ]
}

fn v_verts() -> [[u32; 8]; 3] {
    [
        [f(-1.0), f(1.0), f(0.5), 0, 0, f(-1.0), 0, 0],
        [f(0.9), f(1.0), f(0.5), 0, 0, f(-1.0), 0, 0],
        [f(-1.0), f(-0.9), f(0.5), 0, 0, f(-1.0), 0, 0],
    ]
}

const EB_DESC: u32 = 0x3000;
const VERTS: u32 = 0x3100;

/// The probe's run_eb: an execute buffer of the vertices, the transform and light states when
/// given, three render states, one D3DPROCESSVERTICES of `pv_flags` and the triangles; the target
/// cleared to the viewport's background, executed in a scene, its pixels printed.
#[allow(clippy::too_many_arguments)]
fn run_eb(
    r: &mut Rec,
    ctx: &mut Context,
    label: &str,
    dev: u32,
    vp: u32,
    rt: u32,
    verts: &[[u32; 8]],
    pv_flags: u32,
    mats: Option<[u32; 3]>,
    mat: u32,
    extra: Option<(u32, u32)>,
) {
    fill(ctx, EB_DESC, 20, 0);
    w32(ctx, EB_DESC, 20);
    w32(ctx, EB_DESC + 4, 1 | 2); // D3DDEB_BUFSIZE | D3DDEB_CAPS
    w32(ctx, EB_DESC + 8, 1); // D3DDEBCAPS_SYSTEMMEMORY
    w32(ctx, EB_DESC + 12, 1024);
    let hr = IDirect3DDevice::CreateExecuteBuffer(ctx, dev, EB_DESC, OUT, 0);
    if hr != 0 {
        r.line(&format!("{label} create"), hx(hr));
        return;
    }
    let eb = r32(ctx, OUT);
    IDirect3DExecuteBuffer::Lock(ctx, eb, EB_DESC);
    let data = r32(ctx, EB_DESC + 16);
    let n = verts.len() as u32;
    put_verts(ctx, data, verts);
    let start = data + 32 * n;
    let mut p = start;
    let mut instr = |ctx: &mut Context, op: u8, size: u8, count: u16, words: &[u32]| {
        ctx.memory.write::<u8>(p, op);
        ctx.memory.write::<u8>(p + 1, size);
        ctx.memory.write::<u16>(p + 2, count);
        p += 4;
        for w in words {
            w32(ctx, p, *w);
            p += 4;
        }
    };
    if let Some([world, view, proj]) = mats {
        instr(ctx, 6, 8, 3, &[1, world, 2, view, 3, proj]); // D3DOP_STATETRANSFORM
    }
    if mat != 0 {
        instr(ctx, 7, 8, 2, &[1, mat, 2, 0xff40_4040]); // D3DOP_STATELIGHT: MATERIAL, AMBIENT
    }
    let (rs, rv) = extra.unwrap_or((9, 2)); // SHADEMODE GOURAUD
    instr(ctx, 8, 8, 3, &[7, 0, 22, 1, rs, rv]); // ZENABLE FALSE, CULLMODE NONE
    // D3DPROCESSVERTICES { dwFlags, wStart 0, wDest 0, dwCount, dwReserved }.
    instr(ctx, 9, 16, 1, &[pv_flags, 0, n, 0]);
    let tris: Vec<u32> = (0..n / 3)
        .flat_map(|k| [(3 * k) | (3 * k + 1) << 16, (3 * k + 2) | 7 << 16]) // EDGEENABLETRIANGLE
        .collect();
    instr(ctx, 3, 8, (n / 3) as u16, &tris);
    instr(ctx, 11, 0, 0, &[]); // D3DOP_EXIT
    let end = p;
    IDirect3DExecuteBuffer::Unlock(ctx, eb);
    let ed = MISC + 0x300;
    fill(ctx, ed, 48, 0);
    for (i, v) in [48, 0, n, 32 * n, end - start].iter().enumerate() {
        w32(ctx, ed + 4 * i as u32, *v);
    }
    IDirect3DExecuteBuffer::SetExecuteData(ctx, eb, ed);
    clear_rt(ctx, vp);
    IDirect3DDevice::BeginScene(ctx, dev);
    let hr = IDirect3DDevice::Execute(ctx, dev, eb, vp, 1); // D3DEXECUTE_CLIPPED
    IDirect3DDevice::EndScene(ctx, dev);
    r.p(&format!("{label}.Execute"), hr);
    print_pixels(r, ctx, label, rt);
    IDirect3DExecuteBuffer::Release(ctx, eb);
}

fn probe_render(r: &mut Rec, ctx: &mut Context, dd: u32) {
    let iid = set_iid(ctx, "IID_IDirect3D");
    if IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32 != 0 {
        return;
    }
    let d3d1 = r32(ctx, OUT);
    let iid = set_iid(ctx, "IID_IDirect3D2");
    IDirectDraw::QueryInterface(ctx, dd, iid, OUT);
    let d3d2 = r32(ctx, OUT);
    let rt = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | VIDEOMEMORY, 64, 64, 0);
    let iid = set_iid(ctx, "IID_IDirect3DHALDevice");
    r.p(
        "render.QI.hal",
        IDirectDrawSurface::QueryInterface(ctx, rt, iid, OUT) as u32,
    );
    let dev = r32(ctx, OUT);
    IDirect3D::CreateViewport(ctx, d3d1, OUT, 0);
    let vp = r32(ctx, OUT);
    IDirect3DDevice::AddViewport(ctx, dev, vp);
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    w32(ctx, V + 12, 64);
    w32(ctx, V + 16, 64);
    for (i, x) in [32.0f32, 32.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
        wf(ctx, V + 20 + 4 * i as u32, *x);
    }
    r.p(
        "render.SetViewport",
        IDirect3DViewport3::SetViewport(ctx, vp, V),
    );
    let set_mat = |ctx: &mut Context, at: u32, diffuse: [f32; 4], ambient: [f32; 4]| {
        fill(ctx, at, 80, 0);
        w32(ctx, at, 80);
        for (i, x) in diffuse.iter().chain(ambient.iter()).enumerate() {
            wf(ctx, at + 4 + 4 * i as u32, *x);
        }
    };
    IDirect3D::CreateMaterial(ctx, d3d1, OUT, 0);
    let bg = r32(ctx, OUT);
    set_mat(ctx, MISC, [0.0, 0.25, 0.0, 1.0], [0.0; 4]);
    IDirect3DMaterial::SetMaterial(ctx, bg, MISC);
    IDirect3DMaterial::GetHandle(ctx, bg, dev, OUT);
    let bgh = r32(ctx, OUT);
    r.p(
        "render.SetBackground",
        IDirect3DViewport3::SetBackground(ctx, vp, bgh),
    );

    let ident: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let scaled: [f32; 16] = [
        0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.0, 0.0, 1.0,
    ];
    let put_m = |ctx: &mut Context, m: &[f32; 16]| {
        for (i, x) in m.iter().enumerate() {
            wf(ctx, MAT + 4 * i as u32, *x);
        }
    };
    let mut hs = [0u32; 3];
    for h in hs.iter_mut() {
        IDirect3DDevice::CreateMatrix(ctx, dev, OUT);
        *h = r32(ctx, OUT);
        put_m(ctx, &ident);
        IDirect3DDevice::SetMatrix(ctx, dev, *h, MAT);
    }
    let [world, _, _] = hs;
    let (tl, lv, v3) = (tl_verts(), lv_verts(), v_verts());
    run_eb(r, ctx, "eb.copy", dev, vp, rt, &tl, 2, None, 0, None);
    run_eb(
        r,
        ctx,
        "eb.copy.flat",
        dev,
        vp,
        rt,
        &tl,
        2,
        None,
        0,
        Some((9, 1)),
    );
    run_eb(
        r,
        ctx,
        "eb.transform",
        dev,
        vp,
        rt,
        &lv,
        1,
        Some(hs),
        0,
        None,
    );
    put_m(ctx, &scaled);
    IDirect3DDevice::SetMatrix(ctx, dev, world, MAT);
    run_eb(
        r,
        ctx,
        "eb.transform.scaled",
        dev,
        vp,
        rt,
        &lv,
        1,
        Some(hs),
        0,
        None,
    );
    put_m(ctx, &ident);
    IDirect3DDevice::SetMatrix(ctx, dev, world, MAT);

    IDirect3D::CreateMaterial(ctx, d3d1, OUT, 0);
    let mat = r32(ctx, OUT);
    set_mat(ctx, MISC, [1.0, 0.5, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
    IDirect3DMaterial::SetMaterial(ctx, mat, MISC);
    IDirect3DMaterial::GetHandle(ctx, mat, dev, OUT);
    let mh = r32(ctx, OUT);
    run_eb(
        r,
        ctx,
        "eb.light.nolights",
        dev,
        vp,
        rt,
        &v3,
        0,
        Some(hs),
        mh,
        None,
    );
    IDirect3D::CreateLight(ctx, d3d1, OUT, 0);
    let light = r32(ctx, OUT);
    // D3DLIGHT: dwSize, dltType, dcvColor, dvPosition, dvDirection, dvRange, dvFalloff,
    // dvAttenuation0..2, dvTheta, dvPhi.
    let l = MISC + 0x100;
    fill(ctx, l, 76, 0);
    w32(ctx, l, 76);
    w32(ctx, l + 4, 3); // D3DLIGHT_DIRECTIONAL
    for (i, x) in [0.5f32, 1.0, 1.0, 1.0].iter().enumerate() {
        wf(ctx, l + 8 + 4 * i as u32, *x);
    }
    wf(ctx, l + 44, 1.0); // dvDirection.z
    IDirect3DLight::SetLight(ctx, light, l);
    r.p(
        "render.AddLight",
        IDirect3DViewport3::AddLight(ctx, vp, light),
    );
    run_eb(
        r,
        ctx,
        "eb.light.dir",
        dev,
        vp,
        rt,
        &v3,
        0,
        Some(hs),
        mh,
        None,
    );
    wf(ctx, l + 44, 0.0);
    wf(ctx, l + 36, 1.0); // dvDirection.x
    IDirect3DLight::SetLight(ctx, light, l);
    run_eb(
        r,
        ctx,
        "eb.light.side",
        dev,
        vp,
        rt,
        &v3,
        0,
        Some(hs),
        mh,
        None,
    );
    w32(ctx, l + 4, 1); // D3DLIGHT_POINT
    wf(ctx, l + 32, -1.0); // dvPosition.z
    wf(ctx, l + 48, 10.0); // dvRange
    wf(ctx, l + 56, 1.0); // dvAttenuation0
    IDirect3DLight::SetLight(ctx, light, l);
    run_eb(
        r,
        ctx,
        "eb.light.point",
        dev,
        vp,
        rt,
        &v3,
        0,
        Some(hs),
        mh,
        None,
    );
    IDirect3DViewport3::DeleteLight(ctx, vp, light);
    IDirect3DLight::Release(ctx, light);

    let hal = set_iid(ctx, "IID_IDirect3DHALDevice");
    if IDirect3D2::CreateDevice(ctx, d3d2, hal, rt, OUT) == 0 {
        let dev2 = r32(ctx, OUT);
        IDirect3D2::CreateViewport(ctx, d3d2, OUT, 0);
        let vp2 = r32(ctx, OUT);
        IDirect3DDevice2::AddViewport(ctx, dev2, vp2);
        w32(ctx, V, 44);
        w32(ctx, V + 4, 0);
        w32(ctx, V + 8, 0);
        w32(ctx, V + 12, 64);
        w32(ctx, V + 16, 64);
        for (i, x) in [32.0f32, 32.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
            wf(ctx, V + 20 + 4 * i as u32, *x);
        }
        IDirect3DViewport3::SetViewport(ctx, vp2, V);
        IDirect3DViewport3::SetBackground(ctx, vp2, bgh);
        IDirect3DDevice2::SetCurrentViewport(ctx, dev2, vp2);
        IDirect3DDevice2::SetRenderState(ctx, dev2, 7, 0);
        IDirect3DDevice2::SetRenderState(ctx, dev2, 22, 1);
        let draw = |r: &mut Rec, ctx: &mut Context, label: &str, vt: u32, verts: &[[u32; 8]]| {
            clear_rt(ctx, vp2);
            IDirect3DDevice2::BeginScene(ctx, dev2);
            put_verts(ctx, VERTS, verts);
            let hr = IDirect3DDevice2::DrawPrimitive(ctx, dev2, 4, vt, VERTS, 3, 0);
            r.p(&format!("{label}.DrawPrimitive"), hr);
            IDirect3DDevice2::EndScene(ctx, dev2);
            print_pixels(r, ctx, label, rt);
        };
        draw(r, ctx, "dp.tl", 3, &tl);
        put_m(ctx, &ident);
        for t in [1, 2, 3] {
            IDirect3DDevice2::SetTransform(ctx, dev2, t, MAT);
        }
        draw(r, ctx, "dp.lv", 2, &lv);
        IDirect3DDevice2::SetLightState(ctx, dev2, 1, mh);
        IDirect3DDevice2::SetLightState(ctx, dev2, 2, 0xff40_4040);
        draw(r, ctx, "dp.v", 1, &v3);
        clear_rt(ctx, vp2);
        IDirect3DDevice2::BeginScene(ctx, dev2);
        r.p(
            "dp.begin.Begin",
            IDirect3DDevice2::Begin(ctx, dev2, 4, 3, 0),
        );
        put_verts(ctx, VERTS, &tl);
        for k in 0..3 {
            IDirect3DDevice2::Vertex(ctx, dev2, VERTS + 32 * k);
        }
        r.p("dp.begin.End", IDirect3DDevice2::End(ctx, dev2, 0));
        IDirect3DDevice2::EndScene(ctx, dev2);
        print_pixels(r, ctx, "dp.begin", rt);
        IDirect3DDevice2::DeleteViewport(ctx, dev2, vp2);
        IDirect3DViewport3::Release(ctx, vp2);
        IDirect3DDevice2::Release(ctx, dev2);
    }
    IDirect3DMaterial::Release(ctx, mat);
    IDirect3DMaterial::Release(ctx, bg);
    IDirect3DDevice::DeleteViewport(ctx, dev, vp);
    IDirect3DViewport3::Release(ctx, vp);
    IDirect3DDevice::Release(ctx, dev);
    IDirectDrawSurface::Release(ctx, rt);
    IDirect3D2::Release(ctx, d3d2);
    IDirect3D::Release(ctx, d3d1);
}

// ---- The bridge (ddraw/ surfaces and their GPU copies) ----

/// A device's render target with a viewport covering it, for the bridge tests: (device2, rt,
/// viewport).
fn bridge_device(ctx: &mut Context, dd: u32, with_z: Option<u32>) -> (u32, u32, u32) {
    let iid = set_iid(ctx, "IID_IDirect3D2");
    IDirectDraw::QueryInterface(ctx, dd, iid, OUT);
    let d3d2 = r32(ctx, OUT);
    let rt = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | VIDEOMEMORY, 64, 64, 0);
    if let Some(z) = with_z {
        assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, rt, z) as u32, 0);
    }
    let hal = set_iid(ctx, "IID_IDirect3DHALDevice");
    assert_eq!(IDirect3D2::CreateDevice(ctx, d3d2, hal, rt, OUT), 0);
    let dev = r32(ctx, OUT);
    IDirect3D2::CreateViewport(ctx, d3d2, OUT, 0);
    let vp = r32(ctx, OUT);
    IDirect3DDevice2::AddViewport(ctx, dev, vp);
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    w32(ctx, V + 12, 64);
    w32(ctx, V + 16, 64);
    for (i, x) in [32.0f32, 32.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
        wf(ctx, V + 20 + 4 * i as u32, *x);
    }
    IDirect3DViewport3::SetViewport(ctx, vp, V);
    IDirect3DDevice2::SetCurrentViewport(ctx, dev, vp);
    (dev, rt, vp)
}

fn depth_bound() -> u32 {
    crate::d3d9::lock().depth_stencil
}

fn z_mirror(z: u32) -> u32 {
    bridge::addr_of(z)
        .and_then(bridge::mirror)
        .map_or(0, |m| m.key)
}

/// A Z buffer attached to the render target is the device's depth buffer (Wine:
/// d3d_device_update_depth_stencil, from ddraw_surface's attached ZBUFFER): at creation, after a
/// DeleteAttachedSurface (none), and after attaching one to the target of a live device.
#[test]
fn attached_z_buffer_is_the_device_depth() {
    in_own_process(
        concat!(module_path!(), "::attached_z_buffer_is_the_device_depth"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            let z = make_surface(ctx, dd, ZBUFFER | VIDEOMEMORY, 64, 64, 16);
            let (_dev, rt, vp) = bridge_device(ctx, dd, Some(z));
            for (i, v) in [0u32, 0, 64, 64].iter().enumerate() {
                w32(ctx, RECT + 4 * i as u32, *v);
            }
            assert_eq!(IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 3), 0);
            let key = z_mirror(z);
            assert_ne!(key, 0, "the Z buffer has no GPU copy");
            assert_eq!(
                depth_bound(),
                key,
                "attached Z buffer not bound as the depth buffer"
            );

            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt, 0, z) as u32,
                0
            );
            IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 1);
            assert_eq!(
                depth_bound(),
                0,
                "a detached Z buffer is still the depth buffer"
            );

            let z2 = make_surface(ctx, dd, ZBUFFER | VIDEOMEMORY, 64, 64, 16);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, z2) as u32,
                0
            );
            IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 3);
            let key2 = z_mirror(z2);
            assert_ne!(key2, 0);
            assert_eq!(depth_bound(), key2, "a Z buffer attached later isn't bound");
        },
    );
}

/// wined3d's locations: GL draws into the target, the first Lock reads it back once, a second
/// Lock (nothing drawn since) reads nothing back, and the guest's writes go up once before the
/// GPU uses the surface again.
#[test]
fn read_back_only_when_gpu_is_newer() {
    in_own_process(
        concat!(module_path!(), "::read_back_only_when_gpu_is_newer"),
        || {
            use std::sync::atomic::Ordering::Relaxed;
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            let (dev, rt, vp) = bridge_device(ctx, dd, None);
            IDirect3DDevice2::SetRenderState(ctx, dev, 7, 0);
            IDirect3DDevice2::SetRenderState(ctx, dev, 22, 1);
            let draw = |ctx: &mut Context| {
                put_verts(ctx, VERTS, &tl_verts());
                IDirect3DDevice2::BeginScene(ctx, dev);
                assert_eq!(
                    IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 3, VERTS, 3, 0),
                    0
                );
                IDirect3DDevice2::EndScene(ctx, dev);
            };
            let _ = vp;
            draw(ctx);
            let rb = bridge::READBACKS.load(Relaxed);
            let lock = |ctx: &mut Context| {
                fill(ctx, DESC, 108, 0);
                w32(ctx, DESC, 108);
                assert_eq!(IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 1, 0) as u32, 0);
                let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
                (pitch, bits)
            };
            let (pitch, bits) = lock(ctx);
            // The triangle's first vertex is red (0xffff0000): (2, 2) shows it.
            let px = ctx.memory.read::<u16>(bits + 2 * pitch + 4);
            assert!(
                px >> 11 >= 0x1c,
                "read back {px:#x}: not the drawn triangle"
            );
            IDirectDrawSurface::Unlock(ctx, rt, 0);
            assert_eq!(
                bridge::READBACKS.load(Relaxed),
                rb + 1,
                "first Lock after a draw: one read-back"
            );
            lock(ctx);
            IDirectDrawSurface::Unlock(ctx, rt, 0);
            assert_eq!(
                bridge::READBACKS.load(Relaxed),
                rb + 1,
                "second Lock: nothing new to read back"
            );
            let up = bridge::UPLOADS.load(Relaxed);
            draw(ctx);
            assert_eq!(
                bridge::UPLOADS.load(Relaxed),
                up + 1,
                "the guest copy goes up once after Unlock"
            );
            draw(ctx);
            assert_eq!(
                bridge::UPLOADS.load(Relaxed),
                up + 1,
                "nothing new to upload"
            );
        },
    );
}

/// Flip rotates the GPU copies exactly as it rotates the pixels, on a mixed chain: a primary's
/// COMPLEX|FLIP chain with an explicitly attached member spliced in (ddraw's complex_next walk).
/// After the Flip, each surface's GPU copy is the one that went with the pixels it now has.
#[test]
fn flip_rotates_gpu_copies_with_the_pixels() {
    in_own_process(
        concat!(module_path!(), "::flip_rotates_gpu_copies_with_the_pixels"),
        || {
            let mut ctx = setup_sized(0x200_0000); // three 640x480 primary-sized surfaces
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11) as u32, 0);
            fill(ctx, DESC, 108, 0);
            w32(ctx, DESC, 108);
            w32(ctx, DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
            w32(ctx, DESC + 20, 1);
            w32(ctx, DESC + 104, 0x200 | 0x8 | 0x10 | DEVICE3D); // PRIMARY | COMPLEX | FLIP | 3DDEVICE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32, 0);
            let s1 = r32(ctx, OUT);
            // A 3D-device surface of the primary's size and format, attached explicitly.
            fill(ctx, DESC, 108, 0);
            w32(ctx, DESC, 108);
            assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s1, DESC) as u32, 0);
            w32(ctx, DESC + 4, 0x1 | 0x2 | 0x4);
            w32(ctx, DESC + 104, DEVICE3D);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32, 0);
            let bb2 = r32(ctx, OUT);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, s1, bb2) as u32,
                0
            );
            w32(ctx, MISC, 0x10); // DDSCAPS_FLIP
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, s1, MISC, OUT) as u32,
                0
            );
            let next = r32(ctx, OUT);
            w32(ctx, MISC, 0x10);
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, next, MISC, OUT) as u32,
                0
            );
            let next2 = r32(ctx, OUT);
            let chain = [s1, next, next2];
            let mut seen = chain.to_vec();
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), 3, "a chain of three: {chain:x?}");
            for s in chain {
                // Give each its guest pixels (made at the first Lock), which Flip rotates.
                fill(ctx, DESC, 108, 0);
                w32(ctx, DESC, 108);
                assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 1, 0) as u32, 0);
                IDirectDrawSurface::Unlock(ctx, s, 0);
                assert!(bridge::ensure_mirror(ctx, s, bridge::Kind::RenderTarget).is_some());
            }
            let state = |s: u32| {
                let (addr, _) = crate::ddraw::ddraw::surface_of(s).expect("surface");
                let pixels = crate::ddraw::lock().surface(addr).and_then(|s| s.pixels);
                (pixels, bridge::mirror(addr).map(|m| m.key))
            };
            let before: Vec<_> = chain.iter().map(|&s| state(s)).collect();
            assert_eq!(IDirectDrawSurface::Flip(ctx, s1, 0, 1) as u32, 0);
            let after: Vec<_> = chain.iter().map(|&s| state(s)).collect();
            assert!(
                before.iter().all(|(p, k)| p.is_some() && k.is_some()),
                "{before:x?}"
            );
            assert_ne!(before, after, "Flip changed nothing");
            for (i, (pixels, key)) in after.iter().enumerate() {
                let from = before
                    .iter()
                    .find(|(p, _)| p == pixels)
                    .expect("pixels from the chain");
                assert_eq!(
                    *key, from.1,
                    "surface {i}: GPU copy didn't follow its pixels"
                );
            }
        },
    );
}

/// IDirect3D/IDirect3D2::EnumDevices hands the callback Windows' device names and descriptions:
/// Microsoft's d3dim.dll (sha256 03ad13e2...) keeps them as 256-byte arrays (file offsets
/// 0x5f57c "Ramp Emulation", 0x5f67c "Microsoft Direct3D Mono(Ramp) Software Emulation",
/// 0x5f884 "RGB Emulation", 0x5f984 "Microsoft Direct3D RGB Software Emulation", 0x5fb8c
/// "Direct3D HAL", 0x5fc8c "Microsoft Direct3D Hardware acceleration through Direct3D HAL"),
/// in the order Ramp (versions 1 and 2), RGB, HAL (ddraw1.c test_enum_devices_caps_callback's
/// indices). A game's device picker shows these.
#[test]
fn enum_devices_names_and_descriptions_as_windows() {
    use crate::test_util::{CALLBACK_6, ON_CALLBACK};
    use std::{cell::RefCell, rc::Rc};
    in_own_process(
        concat!(
            module_path!(),
            "::enum_devices_names_and_descriptions_as_windows"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0) as u32, 0);
            let dd = r32(ctx, OUT);
            let seen: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
            let s2 = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    let cstr = |at: u32| {
                        let b = &ctx.memory[at..][..256];
                        String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap()])
                            .into_owned()
                    };
                    s2.borrow_mut().push((cstr(a[2]), cstr(a[1])));
                    ctx.cpu.regs.eax = 1; // D3DENUMRET_OK
                }))
            });
            let ramp = (
                "Ramp Emulation",
                "Microsoft Direct3D Mono(Ramp) Software Emulation",
            );
            let rgb = ("RGB Emulation", "Microsoft Direct3D RGB Software Emulation");
            let hal = (
                "Direct3D HAL",
                "Microsoft Direct3D Hardware acceleration through Direct3D HAL",
            );
            for iid in ["IID_IDirect3D", "IID_IDirect3D2"] {
                let at = set_iid(ctx, iid);
                assert_eq!(IDirectDraw::QueryInterface(ctx, dd, at, OUT) as u32, 0);
                let d3d = r32(ctx, OUT);
                seen.borrow_mut().clear();
                let hr = if iid == "IID_IDirect3D" {
                    IDirect3D::EnumDevices(ctx, d3d, CALLBACK_6, 0)
                } else {
                    IDirect3D2::EnumDevices(ctx, d3d, CALLBACK_6, 0)
                };
                assert_eq!(hr as u32, 0, "{iid}");
                let want: Vec<(String, String)> = [ramp, rgb, hal]
                    .iter()
                    .map(|(n, d)| (n.to_string(), d.to_string()))
                    .collect();
                assert_eq!(*seen.borrow(), want, "{iid}");
            }
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}
