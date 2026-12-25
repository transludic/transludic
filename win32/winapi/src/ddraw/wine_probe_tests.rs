//! Every DirectDraw interface's methods against what Wine returns for the same calls. The
//! calls are deusex-web's tools/wineprobe/ddraw_ifaces.c, run under Wine; its output is
//! wine_probe_ddraw_ifaces.txt. Each test here makes the same calls in the same order
//! through the same interface and prints the same "<label> <hr> [values]" lines, and those
//! must equal Wine's. The expected values come from Wine, never from this implementation's
//! output. A line we deliberately answer differently is in DIVERGENT, with the reason.
//!
//! These are the interfaces and methods Wine's own tests (dlls/ddraw/tests) don't call
//! through that interface: IDirectDrawSurface3's Blt, IDirectDraw2's Compact, the gamma
//! control, and so on.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const WINE: &str = include_str!("wine_probe_ddraw_ifaces.txt");

/// Lines whose answer differs from Wine's on purpose. Each entry is the label and the reason.
const DIVERGENT: &[(&str, &str)] = &[(
    "gamma.GetGammaRamp",
    "Wine reads the primary's ramp from the X output (wined3d_output_get_gamma_ramp); under \
     Xvfb that fails and the buffer is left as it was. We answer the identity ramp, as a \
     display with a gamma table would",
)];

const HWND: u32 = 1;
// Scratch guest memory (the test context has 64K; the stack is below 0x8000 and the heap at
// 0x9000..0xf000).
const IID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const OUT2: u32 = 0x2014;
const RECT: u32 = 0x2020;
const BAD_RECT: u32 = 0x2030;
const DESC: u32 = 0x2100; // a DDSURFACEDESC2 (124 bytes) or a DDSURFACEDESC
const FX: u32 = 0x2200; // DDBLTFX (100 bytes)
const CK: u32 = 0x2280;
const CAPS: u32 = 0x2300; // DDCAPS (380 bytes) / DDSCAPS2
const PF: u32 = 0x2480;
const ENTRIES: u32 = 0x2500; // 256 PALETTEENTRYs
const RGN: u32 = 0x2a00;
const RAMP: u32 = 0x3000; // DDGAMMARAMP, 1536 bytes
const DATA: u32 = 0x3700;
const SIZES: u32 = 0x3720;

struct Rec(Vec<(String, String)>);

impl Rec {
    /// As the probe's printf("%#lx"): 0 prints as "0".
    fn hr(hr: DD) -> String {
        match hr as u32 {
            0 => "0".into(),
            v => format!("{v:#x}"),
        }
    }
    fn p(&mut self, label: &str, hr: DD) {
        self.0.push((label.into(), Self::hr(hr)));
    }
    fn pv(&mut self, label: &str, hr: DD, vals: String) {
        self.0
            .push((label.into(), format!("{} {vals}", Self::hr(hr))));
    }
    fn n(&mut self, label: &str, n: u32) {
        self.0.push((label.into(), n.to_string()));
    }
    /// Our lines against Wine's: each label must be in Wine's output with the same rest of
    /// the line, unless DIVERGENT lists it.
    fn check(&self) {
        let mut wine = std::collections::HashMap::new();
        let mut bad = vec![];
        for (label, rest) in WINE
            .lines()
            .filter(|l| !l.starts_with("# "))
            .filter_map(|l| l.split_once(' '))
        {
            // A label printed twice would compare against whichever came last.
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
                Some(w) => bad.push(format!("{label}: Wine {w}, ours {ours}")),
                None => bad.push(format!("{label}: not in Wine's output (ours {ours})")),
            }
        }
        assert!(bad.is_empty(), "differs from Wine:\n{}", bad.join("\n"));
    }
}

/// As the probe's printf("%#x"): 0 prints as "0".
fn hx(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
}

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn fill(ctx: &mut Context, at: u32, len: u32, b: u8) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(b);
    }
}

fn rect(ctx: &mut Context, at: u32, r: [i32; 4]) {
    for (i, v) in r.iter().enumerate() {
        wr(ctx, at + 4 * i as u32, *v as u32);
    }
}

/// A context with a heap, a window and every ddraw vtable made up (no layout here).
fn setup() -> Context {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::user32::create_host_window("t", 640, 480);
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
    }
    rect(&mut ctx, RECT, [0, 0, 8, 8]);
    rect(&mut ctx, BAD_RECT, [0, 0, 32, 8]);
    ctx
}

/// The probe's make_surface: a 16x16 RGB565 system-memory offscreen surface through
/// IDirectDraw::CreateSurface.
fn make_surface(ctx: &mut Context, dd1: u32) -> u32 {
    let d = DESC + 0x100;
    fill(ctx, d, 108, 0);
    wr(ctx, d, 108);
    wr(ctx, d + 4, 0x1 | 0x2 | 0x4 | 0x1000); // DDSD_CAPS | HEIGHT | WIDTH | PIXELFORMAT
    wr(ctx, d + 8, 16);
    wr(ctx, d + 12, 16);
    let pf = d + 72;
    wr(ctx, pf, 32);
    wr(ctx, pf + 4, 0x40); // DDPF_RGB
    wr(ctx, pf + 12, 16);
    wr(ctx, pf + 16, 0xf800);
    wr(ctx, pf + 20, 0x07e0);
    wr(ctx, pf + 24, 0x001f);
    wr(ctx, d + 104, 0x40 | 0x800); // DDSCAPS_OFFSCREENPLAIN | SYSTEMMEMORY
    let hr = IDirectDraw::CreateSurface(ctx, dd1, d, OUT, 0);
    assert_eq!(hr, DD::OK, "make_surface");
    rd(ctx, OUT)
}

fn new_ddraw(ctx: &mut Context, r: Option<&mut Rec>) -> u32 {
    let hr = DirectDrawCreate(ctx, 0, OUT, 0);
    let dd = rd(ctx, OUT);
    let hr2 = IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8);
    if let Some(r) = r {
        r.p("DirectDrawCreate", hr);
        r.p("dd1.SetCooperativeLevel", hr2);
    }
    dd
}

/// The probe's dd_common for one interface: `$m` is the interface's module, `$v` its version.
macro_rules! dd_common {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $v:literal, $dd:expr, $surf1:expr) => {{
        let (r, ctx, dd, surf1): (&mut Rec, &mut Context, u32, u32) = ($r, $ctx, $dd, $surf1);
        let l = |s: &str| format!("{}.{}", $n, s);
        let n = $m::AddRef(ctx, dd);
        r.n(&l("AddRef"), n);
        let n = $m::Release(ctx, dd);
        r.n(&l("Release"), n);
        let hr = $m::Compact(ctx, dd);
        r.p(&l("Compact"), hr);
        let hr = $m::CreateClipper(ctx, dd, 0, OUT, 0);
        r.p(&l("CreateClipper"), hr);
        let c = rd(ctx, OUT);
        let n = IDirectDrawClipper::Release(ctx, c);
        r.n(&l("CreateClipper.release"), n);
        let hr = $m::CreateClipper(ctx, dd, 0, OUT, 0xdeadbeef);
        r.p(&l("CreateClipper.outer"), hr);
        fill(ctx, ENTRIES, 1024, 0);
        let hr = $m::CreatePalette(ctx, dd, 0x4 | 0x2, ENTRIES, OUT, 0); // 8BIT | ALLOW256
        r.p(&l("CreatePalette"), hr);
        let p = rd(ctx, OUT);
        let n = IDirectDrawPalette::Release(ctx, p);
        r.n(&l("CreatePalette.release"), n);
        let hr = $m::CreatePalette(ctx, dd, 0, ENTRIES, OUT, 0);
        r.p(&l("CreatePalette.noflags"), hr);
        let hr = $m::CreatePalette(ctx, dd, 0x4, ENTRIES, OUT, 0xdeadbeef);
        r.p(&l("CreatePalette.outer"), hr);
        guid(
            ctx,
            IID,
            match $v {
                7 => "IID_IDirectDrawSurface7",
                4 => "IID_IDirectDrawSurface4",
                _ => "IID_IDirectDrawSurface",
            },
        );
        IDirectDrawSurface::QueryInterface(ctx, surf1, IID, OUT);
        let s = rd(ctx, OUT);
        wr(ctx, OUT2, 0);
        let hr = $m::DuplicateSurface(ctx, dd, s, OUT2);
        r.p(&l("DuplicateSurface"), hr);
        let dup = rd(ctx, OUT2);
        if dup != 0 {
            let n = surface_release(ctx, dup);
            r.n(&l("DuplicateSurface.release"), n);
        }
        surface_release(ctx, s);
        let hr = $m::FlipToGDISurface(ctx, dd);
        r.p(&l("FlipToGDISurface"), hr);
        fill(ctx, CAPS, 380, 0);
        wr(
            ctx,
            CAPS,
            match $v {
                7 => 380,
                4 => 380,
                _ => 316,
            },
        );
        let hr = $m::GetCaps(ctx, dd, CAPS, 0);
        r.p(&l("GetCaps"), hr);
        let hr = $m::GetCaps(ctx, dd, 0, 0);
        r.p(&l("GetCaps.nulls"), hr);
        wr(ctx, CAPS, 3);
        let hr = $m::GetCaps(ctx, dd, CAPS, 0);
        r.p(&l("GetCaps.badsize"), hr);
        let hr = $m::GetGDISurface(ctx, dd, OUT);
        r.p(&l("GetGDISurface"), hr);
        wr(ctx, OUT, 0xdead);
        let hr = $m::GetMonitorFrequency(ctx, dd, OUT);
        r.pv(
            &l("GetMonitorFrequency"),
            hr,
            format!("{}", (rd(ctx, OUT) != 0xdead) as u32),
        );
        let hr = $m::GetVerticalBlankStatus(ctx, dd, 0);
        r.p(&l("GetVerticalBlankStatus.null"), hr);
        wr(ctx, OUT, 0xdead);
        let hr = $m::GetVerticalBlankStatus(ctx, dd, OUT);
        r.pv(
            &l("GetVerticalBlankStatus"),
            hr,
            format!("{}", (rd(ctx, OUT) <= 1) as u32),
        );
        let hr = $m::Initialize(ctx, dd, 0);
        r.p(&l("Initialize"), hr);
        let hr = $m::RestoreDisplayMode(ctx, dd);
        r.p(&l("RestoreDisplayMode"), hr);
        let hr = $m::WaitForVerticalBlank(ctx, dd, 1, 0);
        r.p(&l("WaitForVerticalBlank.begin"), hr);
        let hr = $m::WaitForVerticalBlank(ctx, dd, 2, 0);
        r.p(&l("WaitForVerticalBlank.event"), hr);
    }};
}

/// IDirectDraw2 on: GetAvailableVidMem.
macro_rules! dd_v2 {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $dd:expr) => {{
        let (r, ctx, dd): (&mut Rec, &mut Context, u32) = ($r, $ctx, $dd);
        let l = |s: &str| format!("{}.{}", $n, s);
        fill(ctx, CAPS, 16, 0);
        wr(ctx, CAPS, 0x40); // DDSCAPS_OFFSCREENPLAIN
        wr(ctx, OUT, 0);
        wr(ctx, OUT2, 0);
        let hr = $m::GetAvailableVidMem(ctx, dd, CAPS, OUT, OUT2);
        r.pv(
            &l("GetAvailableVidMem"),
            hr,
            format!("{}", (rd(ctx, OUT2) >= rd(ctx, OUT)) as u32),
        );
        let hr = $m::GetAvailableVidMem(ctx, dd, CAPS, 0, 0);
        r.p(&l("GetAvailableVidMem.nullout"), hr);
    }};
}

/// IDirectDraw4 on: GetSurfaceFromDC, RestoreAllSurfaces, TestCooperativeLevel,
/// GetDeviceIdentifier. `$s` is the surface interface module of this version.
macro_rules! dd_v4 {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $s:ident, $iid:literal, $dd:expr, $surf1:expr) => {{
        let (r, ctx, dd, surf1): (&mut Rec, &mut Context, u32, u32) = ($r, $ctx, $dd, $surf1);
        let l = |s: &str| format!("{}.{}", $n, s);
        let hr = $m::GetSurfaceFromDC(ctx, dd, 0, OUT);
        r.p(&l("GetSurfaceFromDC.null"), hr);
        guid(ctx, IID, $iid);
        IDirectDrawSurface::QueryInterface(ctx, surf1, IID, OUT);
        let s4 = rd(ctx, OUT);
        $s::GetDC(ctx, s4, OUT2);
        let dc = rd(ctx, OUT2);
        wr(ctx, OUT, 0);
        let hr = $m::GetSurfaceFromDC(ctx, dd, dc, OUT);
        let found = rd(ctx, OUT);
        r.pv(
            &l("GetSurfaceFromDC"),
            hr,
            format!("{}", (found == s4) as u32),
        );
        if found != 0 {
            surface_release(ctx, found);
        }
        $s::ReleaseDC(ctx, s4, dc);
        $s::Release(ctx, s4);
        wr(ctx, OUT, 0xdeadbeef);
        let dc = crate::gdi32::CreateCompatibleDC(ctx, crate::gdi32::HDC::default());
        let hr = $m::GetSurfaceFromDC(ctx, dd, dc.to_raw(), OUT);
        r.pv(
            &l("GetSurfaceFromDC.gdi"),
            hr,
            format!("{}", (rd(ctx, OUT) == 0) as u32),
        );
        crate::gdi32::DeleteDC(ctx, dc);
        let hr = $m::RestoreAllSurfaces(ctx, dd);
        r.p(&l("RestoreAllSurfaces"), hr);
        let hr = $m::TestCooperativeLevel(ctx, dd);
        r.p(&l("TestCooperativeLevel"), hr);
        let hr = $m::GetDeviceIdentifier(ctx, dd, 0x4000, 0);
        r.p(&l("GetDeviceIdentifier"), hr);
    }};
}

fn surface_release(ctx: &mut Context, s: u32) -> u32 {
    release_surface(ctx, s)
}

/// The probe's dd_tests: the DirectDraw object through IDirectDraw, 2, 4 and 7.
#[test]
fn ddraw_interfaces_as_wine() {
    in_own_process(
        concat!(module_path!(), "::ddraw_interfaces_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut r = Rec(vec![]);
            let dd1 = new_ddraw(ctx, Some(&mut r));
            let surf = make_surface(ctx, dd1);
            let qi = |ctx: &mut Context, r: &mut Rec, label: &str, iid: &str| {
                guid(ctx, IID, iid);
                let hr = IDirectDraw::QueryInterface(ctx, dd1, IID, OUT);
                r.p(label, hr);
                rd(ctx, OUT)
            };
            let dd2 = qi(ctx, &mut r, "dd1.QI.dd2", "IID_IDirectDraw2");
            let dd4 = qi(ctx, &mut r, "dd1.QI.dd4", "IID_IDirectDraw4");
            let dd7 = qi(ctx, &mut r, "dd1.QI.dd7", "IID_IDirectDraw7");
            dd_common!(&mut r, ctx, "dd1", IDirectDraw, 1, dd1, surf);
            dd_common!(&mut r, ctx, "dd2", IDirectDraw2, 2, dd2, surf);
            dd_v2!(&mut r, ctx, "dd2", IDirectDraw2, dd2);
            dd_common!(&mut r, ctx, "dd4", IDirectDraw4, 4, dd4, surf);
            dd_v2!(&mut r, ctx, "dd4", IDirectDraw4, dd4);
            dd_v4!(
                &mut r,
                ctx,
                "dd4",
                IDirectDraw4,
                IDirectDrawSurface4,
                "IID_IDirectDrawSurface4",
                dd4,
                surf
            );
            dd_common!(&mut r, ctx, "dd7", IDirectDraw7, 7, dd7, surf);
            dd_v2!(&mut r, ctx, "dd7", IDirectDraw7, dd7);
            dd_v4!(
                &mut r,
                ctx,
                "dd7",
                IDirectDraw7,
                IDirectDrawSurface7,
                "IID_IDirectDrawSurface7",
                dd7,
                surf
            );
            // dd7: StartModeTest, EvaluateMode.
            wr(ctx, SIZES, 640);
            wr(ctx, SIZES + 4, 480);
            let hr = IDirectDraw7::StartModeTest(ctx, dd7, SIZES, 1, 0);
            r.p("dd7.StartModeTest", hr);
            let hr = IDirectDraw7::StartModeTest(ctx, dd7, 0, 0, 0);
            r.p("dd7.StartModeTest.null", hr);
            let hr = IDirectDraw7::EvaluateMode(ctx, dd7, 0, OUT);
            r.p("dd7.EvaluateMode", hr);
            let hr = IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 8);
            r.p("dd2.SetCooperativeLevel", hr);
            let hr = IDirectDraw4::SetCooperativeLevel(ctx, dd4, HWND, 8);
            r.p("dd4.SetCooperativeLevel", hr);
            let hr = IDirectDraw7::SetCooperativeLevel(ctx, dd7, HWND, 8);
            r.p("dd7.SetCooperativeLevel", hr);
            let hr = IDirectDraw7::SetCooperativeLevel(ctx, dd7, HWND, 0);
            r.p("dd7.SetCooperativeLevel.bad", hr);
            IDirectDrawSurface::Release(ctx, surf);
            let n = IDirectDraw7::Release(ctx, dd7);
            r.n("dd7.Release.last", n);
            let n = IDirectDraw4::Release(ctx, dd4);
            r.n("dd4.Release.last", n);
            let n = IDirectDraw2::Release(ctx, dd2);
            r.n("dd2.Release.last", n);
            let n = IDirectDraw::Release(ctx, dd1);
            r.n("dd1.Release.last", n);
            r.check();
        },
    );
}

/// The probe's surf_common for one surface interface.
macro_rules! surf_common {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $v:literal, $iid:literal, $s:expr, $dd1:expr) => {{
        let (r, ctx, s, dd1): (&mut Rec, &mut Context, u32, u32) = ($r, $ctx, $s, $dd1);
        let l = |x: &str| format!("{}.{}", $n, x);
        let descsize: u32 = if $v >= 4 { 124 } else { 108 };
        let src1 = make_surface(ctx, dd1);
        guid(ctx, IID, $iid);
        IDirectDrawSurface::QueryInterface(ctx, src1, IID, OUT);
        let src = rd(ctx, OUT);
        IDirectDrawSurface::Release(ctx, src1);
        let n = $m::AddRef(ctx, s);
        r.n(&l("AddRef"), n);
        let n = $m::Release(ctx, s);
        r.n(&l("Release"), n);
        guid(ctx, IID, "IID_IDirectDrawClipper");
        let hr = $m::QueryInterface(ctx, s, IID, OUT);
        r.p(&l("QI.unknown"), hr);
        let hr = $m::AddOverlayDirtyRect(ctx, s, RECT);
        r.p(&l("AddOverlayDirtyRect"), hr);
        let hr = $m::Blt(ctx, s, RECT, src, RECT, 0x1000000, 0); // DDBLT_WAIT
        r.p(&l("Blt"), hr);
        let hr = $m::Blt(ctx, s, BAD_RECT, src, RECT, 0x1000000, 0);
        r.p(&l("Blt.badrect"), hr);
        fill(ctx, FX, 100, 0);
        wr(ctx, FX, 100);
        wr(ctx, FX + 80, 0x1234); // dwFillColor
        let hr = $m::Blt(ctx, s, RECT, 0, 0, 0x400 | 0x1000000, FX); // COLORFILL | WAIT
        r.p(&l("Blt.fill"), hr);
        wr(ctx, FX, 0);
        let hr = $m::Blt(ctx, s, RECT, 0, 0, 0x400 | 0x1000000, FX);
        r.p(&l("Blt.fill.badfx"), hr);
        let hr = $m::BltBatch(ctx, s, 0, 0, 0);
        r.p(&l("BltBatch"), hr);
        let hr = $m::BltFast(ctx, s, 0, 0, src, RECT, 0x10); // DDBLTFAST_WAIT
        r.p(&l("BltFast"), hr);
        let hr = $m::BltFast(ctx, s, 0, 0, src, BAD_RECT, 0x10);
        r.p(&l("BltFast.badrect"), hr);
        let hr = $m::BltFast(ctx, s, 12, 12, src, RECT, 0x10);
        r.p(&l("BltFast.offedge"), hr);
        let hr = $m::GetColorKey(ctx, s, 8, CK); // DDCKEY_SRCBLT
        r.p(&l("GetColorKey.none"), hr);
        wr(ctx, CK, 0x1f);
        wr(ctx, CK + 4, 0x1f);
        let hr = $m::SetColorKey(ctx, s, 8, CK);
        r.p(&l("SetColorKey"), hr);
        fill(ctx, CK, 8, 0);
        let hr = $m::GetColorKey(ctx, s, 8, CK);
        r.pv(
            &l("GetColorKey"),
            hr,
            format!("{} {}", hx(rd(ctx, CK)), hx(rd(ctx, CK + 4))),
        );
        let hr = $m::GetColorKey(ctx, s, 8, 0);
        r.p(&l("GetColorKey.null"), hr);
        let hr = $m::SetColorKey(ctx, s, 8, 0);
        r.p(&l("SetColorKey.clear"), hr);
        let hr = $m::GetColorKey(ctx, s, 8, CK);
        r.p(&l("GetColorKey.cleared"), hr);
        let hr = $m::GetBltStatus(ctx, s, 1);
        r.p(&l("GetBltStatus.canblt"), hr);
        let hr = $m::GetBltStatus(ctx, s, 2);
        r.p(&l("GetBltStatus.done"), hr);
        let hr = $m::GetBltStatus(ctx, s, 0);
        r.p(&l("GetBltStatus.bad"), hr);
        let hr = $m::GetFlipStatus(ctx, s, 1);
        r.p(&l("GetFlipStatus.canflip"), hr);
        let hr = $m::GetFlipStatus(ctx, s, 2);
        r.p(&l("GetFlipStatus.done"), hr);
        let hr = $m::GetFlipStatus(ctx, s, 0);
        r.p(&l("GetFlipStatus.bad"), hr);
        fill(ctx, CAPS, 16, 0xcc);
        let hr = $m::GetCaps(ctx, s, CAPS);
        r.pv(&l("GetCaps"), hr, hx(rd(ctx, CAPS)));
        let hr = $m::GetClipper(ctx, s, OUT);
        r.p(&l("GetClipper.none"), hr);
        IDirectDraw::CreateClipper(ctx, dd1, 0, OUT2, 0);
        let clipper = rd(ctx, OUT2);
        let hr = $m::SetClipper(ctx, s, clipper);
        r.p(&l("SetClipper"), hr);
        wr(ctx, OUT, 0);
        let hr = $m::GetClipper(ctx, s, OUT);
        let got = rd(ctx, OUT);
        r.pv(&l("GetClipper"), hr, format!("{}", (got == clipper) as u32));
        if got != 0 {
            IDirectDrawClipper::Release(ctx, got);
        }
        let hr = $m::SetClipper(ctx, s, 0);
        r.p(&l("SetClipper.null"), hr);
        let n = IDirectDrawClipper::Release(ctx, clipper);
        r.n(&l("clipper.release"), n);
        let hr = $m::GetPalette(ctx, s, OUT);
        r.p(&l("GetPalette.none"), hr);
        fill(ctx, ENTRIES, 1024, 0);
        IDirectDraw::CreatePalette(ctx, dd1, 0x4, ENTRIES, OUT2, 0);
        let pal = rd(ctx, OUT2);
        let hr = $m::SetPalette(ctx, s, pal);
        r.p(&l("SetPalette.16bit"), hr);
        let hr = $m::SetPalette(ctx, s, 0);
        r.p(&l("SetPalette.null"), hr);
        IDirectDrawPalette::Release(ctx, pal);
        fill(ctx, PF, 32, 0);
        let hr = $m::GetPixelFormat(ctx, s, PF);
        r.p(&l("GetPixelFormat.nosize"), hr);
        wr(ctx, PF, 32);
        let hr = $m::GetPixelFormat(ctx, s, PF);
        r.pv(
            &l("GetPixelFormat"),
            hr,
            format!(
                "{} {} {} {} {}",
                hx(rd(ctx, PF + 4)),
                rd(ctx, PF + 12),
                hx(rd(ctx, PF + 16)),
                hx(rd(ctx, PF + 20)),
                hx(rd(ctx, PF + 24))
            ),
        );
        let hr = $m::GetPixelFormat(ctx, s, 0);
        r.p(&l("GetPixelFormat.null"), hr);
        fill(ctx, DESC, 124, 0);
        wr(ctx, DESC, descsize);
        let hr = $m::GetSurfaceDesc(ctx, s, DESC);
        r.pv(
            &l("GetSurfaceDesc"),
            hr,
            format!(
                "{} {} {} {}",
                hx(rd(ctx, DESC + 4)),
                rd(ctx, DESC + 12),
                rd(ctx, DESC + 8),
                rd(ctx, DESC + 16) as i32
            ),
        );
        wr(ctx, DESC, descsize + 1);
        let hr = $m::GetSurfaceDesc(ctx, s, DESC);
        r.p(&l("GetSurfaceDesc.badsize"), hr);
        wr(ctx, DESC, if $v >= 4 { 108 } else { 124 });
        let hr = $m::GetSurfaceDesc(ctx, s, DESC);
        r.p(&l("GetSurfaceDesc.othersize"), hr);
        let hr = $m::GetSurfaceDesc(ctx, s, 0);
        r.p(&l("GetSurfaceDesc.null"), hr);
        fill(ctx, DESC, 124, 0);
        wr(ctx, DESC, descsize);
        let hr = $m::Lock(ctx, s, RECT, DESC, 1, 0); // DDLOCK_WAIT
        r.p(&l("Lock"), hr);
        let hr = $m::Lock(ctx, s, 0, DESC, 1, 0);
        r.p(&l("Lock.busy"), hr);
        let hr = $m::Unlock(ctx, s, 0);
        r.p(&l("Unlock"), hr);
        let hr = $m::Unlock(ctx, s, 0);
        r.p(&l("Unlock.notlocked"), hr);
        let hr = $m::Lock(ctx, s, BAD_RECT, DESC, 1, 0);
        r.p(&l("Lock.badrect"), hr);
        let hr = $m::GetDC(ctx, s, OUT);
        r.p(&l("GetDC"), hr);
        let dc = rd(ctx, OUT);
        let hr = $m::GetDC(ctx, s, OUT);
        r.p(&l("GetDC.again"), hr);
        let hr = $m::ReleaseDC(ctx, s, dc);
        r.p(&l("ReleaseDC"), hr);
        let hr = $m::ReleaseDC(ctx, s, dc);
        r.p(&l("ReleaseDC.again"), hr);
        // Another surface's DC handed to this one's ReleaseDC (issue 545).
        let hr = $m::GetDC(ctx, s, OUT);
        r.p(&l("GetDC.mine"), hr);
        let dc = rd(ctx, OUT);
        let hr = $m::GetDC(ctx, src, OUT);
        r.p(&l("GetDC.other"), hr);
        let dc2 = rd(ctx, OUT);
        let hr = $m::ReleaseDC(ctx, s, dc2);
        r.p(&l("ReleaseDC.foreign"), hr);
        let hr = $m::ReleaseDC(ctx, src, dc2);
        r.p(&l("ReleaseDC.other"), hr);
        let hr = $m::ReleaseDC(ctx, s, dc);
        r.p(&l("ReleaseDC.mine"), hr);
        let hr = $m::IsLost(ctx, s);
        r.p(&l("IsLost"), hr);
        let hr = $m::Restore(ctx, s);
        r.p(&l("Restore"), hr);
        let hr = $m::Initialize(ctx, s, 0, 0);
        r.p(&l("Initialize"), hr);
        wr(ctx, OUT, 0xdead);
        wr(ctx, OUT2, 0xdead);
        let hr = $m::GetOverlayPosition(ctx, s, OUT, OUT2);
        r.pv(
            &l("GetOverlayPosition"),
            hr,
            format!("{} {}", rd(ctx, OUT) as i32, rd(ctx, OUT2) as i32),
        );
        let hr = $m::SetOverlayPosition(ctx, s, 0, 0);
        r.p(&l("SetOverlayPosition"), hr);
        let hr = $m::UpdateOverlay(ctx, s, 0, src, 0, 0x200, 0); // DDOVER_HIDE
        r.p(&l("UpdateOverlay"), hr);
        let hr = $m::UpdateOverlayDisplay(ctx, s, 0);
        r.p(&l("UpdateOverlayDisplay"), hr);
        let hr = $m::UpdateOverlayZOrder(ctx, s, 0, 0); // DDOVERZ_SENDTOFRONT
        r.p(&l("UpdateOverlayZOrder"), hr);
        fill(ctx, CAPS, 16, 0);
        wr(ctx, CAPS, 0x4); // DDSCAPS_BACKBUFFER
        let hr = $m::GetAttachedSurface(ctx, s, CAPS, OUT);
        r.p(&l("GetAttachedSurface.none"), hr);
        let hr = $m::AddAttachedSurface(ctx, s, src);
        r.p(&l("AddAttachedSurface.offscreen"), hr);
        let hr = $m::DeleteAttachedSurface(ctx, s, 0, src);
        r.p(&l("DeleteAttachedSurface.notattached"), hr);
        let hr = $m::Flip(ctx, s, 0, 1); // DDFLIP_WAIT
        r.p(&l("Flip.notflippable"), hr);
        src
    }};
}

macro_rules! surf_v2 {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $s:expr, $dd1:expr) => {{
        let (r, ctx, s, dd1): (&mut Rec, &mut Context, u32, u32) = ($r, $ctx, $s, $dd1);
        let l = |x: &str| format!("{}.{}", $n, x);
        wr(ctx, OUT, 0);
        let hr = $m::GetDDInterface(ctx, s, OUT);
        let ddi = rd(ctx, OUT);
        r.pv(&l("GetDDInterface"), hr, format!("{}", (ddi == dd1) as u32));
        if ddi != 0 {
            IDirectDraw::Release(ctx, ddi);
        }
        let hr = $m::GetDDInterface(ctx, s, 0);
        r.p(&l("GetDDInterface.null"), hr);
        let hr = $m::PageLock(ctx, s, 0);
        r.p(&l("PageLock"), hr);
        let hr = $m::PageUnlock(ctx, s, 0);
        r.p(&l("PageUnlock"), hr);
    }};
}

macro_rules! surf_v3 {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $v:literal, $s:expr) => {{
        let (r, ctx, s): (&mut Rec, &mut Context, u32) = ($r, $ctx, $s);
        let l = |x: &str| format!("{}.{}", $n, x);
        fill(ctx, DESC, 124, 0);
        wr(ctx, DESC, if $v >= 4 { 124 } else { 108 });
        let hr = $m::SetSurfaceDesc(ctx, s, DESC, 0);
        r.p(&l("SetSurfaceDesc.noflags"), hr);
        let hr = $m::SetSurfaceDesc(ctx, s, 0, 0);
        r.p(&l("SetSurfaceDesc.null"), hr);
        let hr = $m::SetSurfaceDesc(ctx, s, DESC, 1);
        r.p(&l("SetSurfaceDesc.flags"), hr);
    }};
}

macro_rules! surf_v4 {
    ($r:expr, $ctx:expr, $n:literal, $m:ident, $s:expr) => {{
        let (r, ctx, s): (&mut Rec, &mut Context, u32) = ($r, $ctx, $s);
        let l = |x: &str| format!("{}.{}", $n, x);
        // {fdb37466-428f-4edf-a37f-9b1df488c5fc}, the probe's (and Wine's test_private_data's) GUID.
        crate::guest::write_bytes(
            &mut ctx.memory,
            IID,
            &[
                0x66, 0x74, 0xb3, 0xfd, 0x8f, 0x42, 0xdf, 0x4e, 0xa3, 0x7f, 0x9b, 0x1d, 0xf4, 0x88,
                0xc5, 0xfc,
            ],
        );
        wr(ctx, DATA, 0x12345678);
        let hr = $m::SetPrivateData(ctx, s, IID, DATA, 4, 0);
        r.p(&l("SetPrivateData"), hr);
        wr(ctx, OUT, 0);
        wr(ctx, OUT2, 4);
        let hr = $m::GetPrivateData(ctx, s, IID, OUT, OUT2);
        r.pv(&l("GetPrivateData"), hr, format!("{} {}", hx(rd(ctx, OUT)), rd(ctx, OUT2)));
        let hr = $m::FreePrivateData(ctx, s, IID);
        r.p(&l("FreePrivateData"), hr);
        let hr = $m::FreePrivateData(ctx, s, IID);
        r.p(&l("FreePrivateData.again"), hr);
        $m::GetUniquenessValue(ctx, s, OUT);
        let u1 = rd(ctx, OUT);
        let hr = $m::ChangeUniquenessValue(ctx, s);
        r.p(&l("ChangeUniquenessValue"), hr);
        let hr = $m::GetUniquenessValue(ctx, s, OUT);
        r.pv(&l("GetUniquenessValue"), hr, format!("{}", (rd(ctx, OUT) != u1) as u32));
    }};
}

fn surf_test(v: u32) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let mut r = Rec(vec![]);
    let dd1 = new_ddraw(ctx, None);
    let s1 = make_surface(ctx, dd1);
    let (n, iid) = match v {
        1 => ("s1", "IID_IDirectDrawSurface"),
        2 => ("s2", "IID_IDirectDrawSurface2"),
        3 => ("s3", "IID_IDirectDrawSurface3"),
        4 => ("s4", "IID_IDirectDrawSurface4"),
        _ => ("s7", "IID_IDirectDrawSurface7"),
    };
    guid(ctx, IID, iid);
    let hr = IDirectDrawSurface::QueryInterface(ctx, s1, IID, OUT);
    r.p(&format!("{n}.QI"), hr);
    let s = rd(ctx, OUT);
    IDirectDrawSurface::Release(ctx, s1);
    let src = match v {
        1 => surf_common!(
            &mut r,
            ctx,
            "s1",
            IDirectDrawSurface,
            1,
            "IID_IDirectDrawSurface",
            s,
            dd1
        ),
        2 => {
            let src = surf_common!(
                &mut r,
                ctx,
                "s2",
                IDirectDrawSurface2,
                2,
                "IID_IDirectDrawSurface2",
                s,
                dd1
            );
            surf_v2!(&mut r, ctx, "s2", IDirectDrawSurface2, s, dd1);
            src
        }
        3 => {
            let src = surf_common!(
                &mut r,
                ctx,
                "s3",
                IDirectDrawSurface3,
                3,
                "IID_IDirectDrawSurface3",
                s,
                dd1
            );
            surf_v2!(&mut r, ctx, "s3", IDirectDrawSurface3, s, dd1);
            surf_v3!(&mut r, ctx, "s3", IDirectDrawSurface3, 3, s);
            src
        }
        4 => {
            let src = surf_common!(
                &mut r,
                ctx,
                "s4",
                IDirectDrawSurface4,
                4,
                "IID_IDirectDrawSurface4",
                s,
                dd1
            );
            surf_v2!(&mut r, ctx, "s4", IDirectDrawSurface4, s, dd1);
            surf_v3!(&mut r, ctx, "s4", IDirectDrawSurface4, 4, s);
            surf_v4!(&mut r, ctx, "s4", IDirectDrawSurface4, s);
            src
        }
        _ => {
            let src = surf_common!(
                &mut r,
                ctx,
                "s7",
                IDirectDrawSurface7,
                7,
                "IID_IDirectDrawSurface7",
                s,
                dd1
            );
            surf_v2!(&mut r, ctx, "s7", IDirectDrawSurface7, s, dd1);
            surf_v3!(&mut r, ctx, "s7", IDirectDrawSurface7, 7, s);
            surf_v4!(&mut r, ctx, "s7", IDirectDrawSurface7, s);
            let hr = IDirectDrawSurface7::SetPriority(ctx, s, 1);
            r.p("s7.SetPriority", hr);
            wr(ctx, OUT, 0xdead);
            let hr = IDirectDrawSurface7::GetPriority(ctx, s, OUT);
            r.pv("s7.GetPriority", hr, hx(rd(ctx, OUT)));
            let hr = IDirectDrawSurface7::SetLOD(ctx, s, 1);
            r.p("s7.SetLOD", hr);
            wr(ctx, OUT, 0xdead);
            let hr = IDirectDrawSurface7::GetLOD(ctx, s, OUT);
            r.pv("s7.GetLOD", hr, hx(rd(ctx, OUT)));
            src
        }
    };
    let n_src = surface_release(ctx, src);
    r.n(&format!("{n}.src.release"), n_src);
    let last = surface_release(ctx, s);
    r.n(&format!("{n}.Release.last"), last);
    r.check();
}

#[test]
fn surface1_as_wine() {
    in_own_process(concat!(module_path!(), "::surface1_as_wine"), || {
        surf_test(1)
    });
}

#[test]
fn surface2_as_wine() {
    in_own_process(concat!(module_path!(), "::surface2_as_wine"), || {
        surf_test(2)
    });
}

#[test]
fn surface3_as_wine() {
    in_own_process(concat!(module_path!(), "::surface3_as_wine"), || {
        surf_test(3)
    });
}

#[test]
fn surface4_as_wine() {
    in_own_process(concat!(module_path!(), "::surface4_as_wine"), || {
        surf_test(4)
    });
}

#[test]
fn surface7_as_wine() {
    in_own_process(concat!(module_path!(), "::surface7_as_wine"), || {
        surf_test(7)
    });
}

/// The probe's clipper_palette_gamma_tests.
#[test]
fn clipper_palette_gamma_as_wine() {
    in_own_process(
        concat!(module_path!(), "::clipper_palette_gamma_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut r = Rec(vec![]);
            let dd1 = new_ddraw(ctx, None);

            IDirectDraw::CreateClipper(ctx, dd1, 0, OUT, 0);
            let c = rd(ctx, OUT);
            let n = IDirectDrawClipper::AddRef(ctx, c);
            r.n("clipper.AddRef", n);
            let n = IDirectDrawClipper::Release(ctx, c);
            r.n("clipper.Release", n);
            guid(ctx, IID, "IID_IUnknown");
            let hr = IDirectDrawClipper::QueryInterface(ctx, c, IID, OUT);
            r.p("clipper.QI.unknown", hr);
            let unk = rd(ctx, OUT);
            let n = IDirectDrawClipper::Release(ctx, unk);
            r.n("clipper.QI.unknown.release", n);
            guid(ctx, IID, "IID_IDirectDrawPalette");
            let hr = IDirectDrawClipper::QueryInterface(ctx, c, IID, OUT);
            r.p("clipper.QI.palette", hr);
            let hr = IDirectDrawClipper::Initialize(ctx, c, dd1, 0);
            r.p("clipper.Initialize", hr);
            wr(ctx, OUT, 0);
            let hr = IDirectDrawClipper::GetClipList(ctx, c, 0, 0, OUT);
            r.p("clipper.GetClipList.empty", hr);
            wr(ctx, OUT, 0xdead);
            let hr = IDirectDrawClipper::GetHWnd(ctx, c, OUT);
            r.pv(
                "clipper.GetHWnd.none",
                hr,
                format!("{}", (rd(ctx, OUT) == 0) as u32),
            );
            wr(ctx, OUT, 0xdead);
            let hr = IDirectDrawClipper::IsClipListChanged(ctx, c, OUT);
            r.pv(
                "clipper.IsClipListChanged",
                hr,
                format!("{}", rd(ctx, OUT) as i32),
            );
            // RGNDATAHEADER {32, RDH_RECTANGLES, 1, 16, {0,0,10,10}} and one rect.
            for (i, v) in [32u32, 1, 1, 16, 0, 0, 10, 10, 0, 0, 10, 10]
                .iter()
                .enumerate()
            {
                wr(ctx, RGN + 4 * i as u32, *v);
            }
            let hr = IDirectDrawClipper::SetClipList(ctx, c, RGN, 0);
            r.p("clipper.SetClipList", hr);
            wr(ctx, OUT, 0);
            let hr = IDirectDrawClipper::GetClipList(ctx, c, 0, 0, OUT);
            r.pv("clipper.GetClipList.size", hr, format!("{}", rd(ctx, OUT)));
            let hr = IDirectDrawClipper::SetHWnd(ctx, c, 0, HWND);
            r.p("clipper.SetHWnd.withlist", hr);
            let hr = IDirectDrawClipper::SetClipList(ctx, c, RGN, 0);
            r.p("clipper.SetClipList.withhwnd", hr);
            wr(ctx, OUT, 0);
            let hr = IDirectDrawClipper::GetHWnd(ctx, c, OUT);
            r.pv(
                "clipper.GetHWnd",
                hr,
                format!("{}", (rd(ctx, OUT) == HWND) as u32),
            );
            let hr = IDirectDrawClipper::SetHWnd(ctx, c, 0, 0xdeadbeef);
            r.p("clipper.SetHWnd.bad", hr);
            let hr = IDirectDrawClipper::SetHWnd(ctx, c, 0, 0);
            r.p("clipper.SetHWnd.null", hr);
            let n = IDirectDrawClipper::Release(ctx, c);
            r.n("clipper.Release.last", n);

            fill(ctx, ENTRIES, 1024, 0);
            IDirectDraw::CreatePalette(ctx, dd1, 0x1, ENTRIES, OUT, 0); // DDPCAPS_4BIT
            let p = rd(ctx, OUT);
            let n = IDirectDrawPalette::AddRef(ctx, p);
            r.n("palette.AddRef", n);
            let n = IDirectDrawPalette::Release(ctx, p);
            r.n("palette.Release", n);
            guid(ctx, IID, "IID_IUnknown");
            let hr = IDirectDrawPalette::QueryInterface(ctx, p, IID, OUT);
            r.p("palette.QI.unknown", hr);
            let unk = rd(ctx, OUT);
            let n = IDirectDrawPalette::Release(ctx, unk);
            r.n("palette.QI.unknown.release", n);
            guid(ctx, IID, "IID_IDirectDrawClipper");
            let hr = IDirectDrawPalette::QueryInterface(ctx, p, IID, OUT);
            r.p("palette.QI.clipper", hr);
            let hr = IDirectDrawPalette::Initialize(ctx, p, dd1, 0, ENTRIES);
            r.p("palette.Initialize", hr);
            wr(ctx, OUT, 0xdead);
            let hr = IDirectDrawPalette::GetCaps(ctx, p, OUT);
            r.pv("palette.GetCaps", hr, hx(rd(ctx, OUT)));
            let e2 = ENTRIES + 0x400;
            fill(ctx, e2, 16, 0x11);
            let hr = IDirectDrawPalette::SetEntries(ctx, p, 0, 2, 2, e2);
            r.p("palette.SetEntries", hr);
            fill(ctx, e2, 16, 0);
            let hr = IDirectDrawPalette::GetEntries(ctx, p, 0, 1, 3, e2);
            let e = |i: u32| format!("{:08x}", rd(ctx, e2 + 4 * i).swap_bytes());
            let vals = format!("{} {} {}", e(0), e(1), e(2));
            r.pv("palette.GetEntries", hr, vals);
            let hr = IDirectDrawPalette::GetEntries(ctx, p, 0, 15, 2, e2);
            r.p("palette.GetEntries.past", hr);
            let hr = IDirectDrawPalette::GetEntries(ctx, p, 1, 0, 1, e2);
            r.p("palette.GetEntries.flags", hr);
            let hr = IDirectDrawPalette::SetEntries(ctx, p, 0, 15, 2, e2);
            r.p("palette.SetEntries.past", hr);
            let n = IDirectDrawPalette::Release(ctx, p);
            r.n("palette.Release.last", n);

            fill(ctx, DESC, 108, 0);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 1); // DDSD_CAPS
            wr(ctx, DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
            let hr = IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0);
            r.p("primary.create", hr);
            let primary = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDrawGammaControl");
            let hr = IDirectDrawSurface::QueryInterface(ctx, primary, IID, OUT);
            r.p("gamma.QI", hr);
            let g = rd(ctx, OUT);
            let n = IDirectDrawGammaControl::AddRef(ctx, g);
            r.n("gamma.AddRef", n);
            let n = IDirectDrawGammaControl::Release(ctx, g);
            r.n("gamma.Release", n);
            guid(ctx, IID, "IID_IDirectDrawSurface");
            let hr = IDirectDrawGammaControl::QueryInterface(ctx, g, IID, OUT);
            r.p("gamma.QI.surface", hr);
            let s = rd(ctx, OUT);
            let n = IDirectDrawSurface::Release(ctx, s);
            r.n("gamma.QI.surface.release", n);
            fill(ctx, RAMP, 1536, 0xcc);
            let hr = IDirectDrawGammaControl::GetGammaRamp(ctx, g, 0, RAMP);
            let w = |i: u32| ctx.memory.read::<u16>(RAMP + 2 * i) as u32;
            let vals = format!("{} {} {}", hx(w(0)), hx(w(128)), hx(w(255)));
            r.pv("gamma.GetGammaRamp", hr, vals);
            let hr = IDirectDrawGammaControl::GetGammaRamp(ctx, g, 0, 0);
            r.p("gamma.GetGammaRamp.null", hr);
            let hr = IDirectDrawGammaControl::SetGammaRamp(ctx, g, 0, 0);
            r.p("gamma.SetGammaRamp.null", hr);
            let hr = IDirectDrawGammaControl::SetGammaRamp(ctx, g, 0, RAMP);
            r.p("gamma.SetGammaRamp", hr);
            let n = IDirectDrawGammaControl::Release(ctx, g);
            r.n("gamma.Release.last", n);
            let n = IDirectDrawSurface::Release(ctx, primary);
            r.n("primary.Release", n);
            let n = IDirectDraw::Release(ctx, dd1);
            r.n("dd.Release", n);
            r.check();
        },
    );
}

// Review fixes, each checked against Wine's source (issue 485 and the minors with it).

fn surface7(ctx: &mut Context, s1: u32) -> u32 {
    guid(ctx, IID, "IID_IDirectDrawSurface7");
    assert_eq!(
        IDirectDrawSurface::QueryInterface(ctx, s1, IID, OUT),
        DD::OK
    );
    rd(ctx, OUT)
}

/// A color fill steps rows by the pitch SetSurfaceDesc gave (wider than the row here): the
/// bytes between one row's end and the next row's start stay as they were. Wine:
/// dlls/ddraw/surface.c ddraw_surface7_SetSurfaceDesc keeps DDSD->lPitch and
/// dlls/wined3d/texture.c wined3d_texture_update_desc makes it the texture's row pitch
/// (issue 485: fills used width*bpp, overwriting the gaps).
#[test]
fn fill_steps_by_the_set_pitch() {
    in_own_process(
        concat!(module_path!(), "::fill_steps_by_the_set_pitch"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            let s7 = make_surface(ctx, dd1);
            let s7 = surface7(ctx, s7);
            const MEM: u32 = 0x4000;
            const PITCH: u32 = 64; // 16 pixels of 16 bits are 32 bytes
            fill(ctx, MEM, PITCH * 4, 0xee);
            fill(ctx, DESC, 124, 0);
            wr(ctx, DESC, 124);
            wr(ctx, DESC + 4, 0x2 | 0x4 | 0x8 | 0x800); // HEIGHT | WIDTH | PITCH | LPSURFACE
            wr(ctx, DESC + 8, 4);
            wr(ctx, DESC + 12, 16);
            wr(ctx, DESC + 16, PITCH);
            wr(ctx, DESC + 36, MEM);
            assert_eq!(
                IDirectDrawSurface7::SetSurfaceDesc(ctx, s7, DESC, 0),
                DD::OK
            );
            fill(ctx, FX, 100, 0);
            wr(ctx, FX, 100);
            wr(ctx, FX + 80, 0x1234); // dwFillColor
            let hr = IDirectDrawSurface7::Blt(ctx, s7, 0, 0, 0, 0x400 | 0x1000000, FX);
            assert_eq!(hr, DD::OK);
            let mem = crate::guest::bytes_mut(&mut ctx.memory, MEM, (PITCH * 4) as usize)
                .unwrap()
                .to_vec();
            for row in 0..4usize {
                let r = &mem[row * PITCH as usize..][..PITCH as usize];
                assert!(
                    r[..32].chunks(2).all(|p| p == [0x34, 0x12]),
                    "row {row} filled"
                );
                assert!(
                    r[32..].iter().all(|&b| b == 0xee),
                    "row {row}'s gap untouched"
                );
            }
        },
    );
}

/// BltFast's source RECT is read as Wine reads it: right - left as a DWORD, so a reversed
/// rectangle is a huge width and DDERR_INVALIDRECT (dlls/ddraw/surface.c
/// ddraw_surface7_BltFast), not an overflow.
#[test]
fn blt_fast_reversed_rect_is_invalidrect() {
    in_own_process(
        concat!(module_path!(), "::blt_fast_reversed_rect_is_invalidrect"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            let dst = make_surface(ctx, dd1);
            let dst = surface7(ctx, dst);
            let src = make_surface(ctx, dd1);
            let src = surface7(ctx, src);
            rect(ctx, RECT, [8, 0, i32::MIN, 4]);
            let hr = IDirectDrawSurface7::BltFast(ctx, dst, 0, 0, src, RECT, 0);
            assert_eq!(hr, DD::ERR_INVALIDRECT);
        },
    );
}

/// A SetClipList that fails leaves no clip list: Wine deletes the old region before
/// ExtCreateRegion fails (dlls/ddraw/clipper.c ddraw_clipper_SetClipList), so GetClipList
/// then answers DDERR_NOCLIPLIST.
#[test]
fn failed_set_clip_list_leaves_none() {
    in_own_process(
        concat!(module_path!(), "::failed_set_clip_list_leaves_none"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            assert_eq!(IDirectDraw::CreateClipper(ctx, dd1, 0, OUT, 0), DD::OK);
            let c = rd(ctx, OUT);
            let rgn = |ctx: &mut Context, size: u32| {
                for (i, w) in [size, 1, 1, 16, 0, 0, 8, 8, 0, 0, 8, 8].iter().enumerate() {
                    wr(ctx, RGN + 4 * i as u32, *w);
                }
            };
            rgn(ctx, 32);
            assert_eq!(IDirectDrawClipper::SetClipList(ctx, c, RGN, 0), DD::OK);
            wr(ctx, SIZES, 0);
            assert_eq!(IDirectDrawClipper::GetClipList(ctx, c, 0, 0, SIZES), DD::OK);
            rgn(ctx, 8); // dwSize below sizeof(RGNDATAHEADER): ExtCreateRegion fails
            assert_eq!(
                IDirectDrawClipper::SetClipList(ctx, c, RGN, 0),
                DD::ERR_GENERIC
            );
            assert_eq!(
                IDirectDrawClipper::GetClipList(ctx, c, 0, 0, SIZES),
                DD::ERR_NOCLIPLIST
            );
        },
    );
}

// provenance: wine-data dlls/ddraw/tests/ddraw2.c create_device
/// A Z buffer attaches to a 3D device surface through IDirectDrawSurface (ported from Wine's
/// dlls/ddraw/tests/ddraw2.c create_device: "Failed to attach depth buffer"), as
/// ddraw_surface4_AddAttachedSurface's PRIMARYSURFACE|3DDEVICE + ZBUFFER arm allows; an
/// offscreen plain surface without 3DDEVICE still refuses it.
#[test]
fn z_buffer_attaches_to_3d_device_surface() {
    in_own_process(
        concat!(module_path!(), "::z_buffer_attaches_to_3d_device_surface"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            let make = |ctx: &mut Context, flags: u32, caps: u32, zbits: u32| {
                let d = DESC + 0x100;
                fill(ctx, d, 108, 0);
                wr(ctx, d, 108);
                wr(ctx, d + 4, flags);
                wr(ctx, d + 8, 16);
                wr(ctx, d + 12, 16);
                wr(ctx, d + 24, zbits); // dwZBufferBitDepth
                wr(ctx, d + 104, caps);
                assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, d, OUT, 0), DD::OK);
                rd(ctx, OUT)
            };
            // DDSD_CAPS | HEIGHT | WIDTH; OFFSCREENPLAIN | 3DDEVICE | SYSTEMMEMORY
            let rt = make(ctx, 0x7, 0x40 | 0x2000 | 0x800, 0);
            let plain = make(ctx, 0x7, 0x40 | 0x800, 0);
            // DDSD_ZBUFFERBITDEPTH; DDSCAPS_ZBUFFER | SYSTEMMEMORY
            let ds = make(ctx, 0x7 | 0x40, 0x20000 | 0x800, 16);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, plain, ds),
                DD::ERR_CANNOTATTACHSURFACE
            );
            // Not attached yet: Wine's `attachment->first_attached != surface` branch.
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt, 0, ds),
                DD::ERR_CANNOTDETACHSURFACE
            );
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, rt, ds), DD::OK);
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt, 0, ds),
                DD::OK
            );
        },
    );
}

/// An 8-bit surface showing a palette of fewer than 256 entries (SetPalette takes a 2-bit
/// palette on it, as Wine's ddraw_surface_set_palette does): an index past the palette's end
/// shows wined3d's 256-entry table (black, 255 white), not a panic.
// provenance: wine-informed dlls/wined3d/palette.c wined3d_palette_set_entries (the 200 and 255
// values are read from Wine's source: its 256-entry table, not recorded from a Wine run)
#[test]
fn short_palette_on_8_bit_surface() {
    in_own_process(
        concat!(module_path!(), "::short_palette_on_8_bit_surface"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            let d = DESC + 0x100;
            fill(ctx, d, 108, 0);
            wr(ctx, d, 108);
            wr(ctx, d + 4, 0x1 | 0x2 | 0x4 | 0x1000);
            wr(ctx, d + 8, 2);
            wr(ctx, d + 12, 2);
            wr(ctx, d + 72, 32);
            wr(ctx, d + 76, 0x20 | 0x40); // DDPF_PALETTEINDEXED8 | DDPF_RGB
            wr(ctx, d + 84, 8);
            wr(ctx, d + 104, 0x40 | 0x800);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, d, OUT, 0), DD::OK);
            let s = rd(ctx, OUT);
            fill(ctx, ENTRIES, 16, 0x7f);
            let hr = IDirectDraw::CreatePalette(ctx, dd1, 0x200, ENTRIES, OUT, 0); // 2BIT
            assert_eq!(hr, DD::OK);
            let pal = rd(ctx, OUT);
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, s, pal), DD::OK);
            let (surf_addr, _) = crate::ddraw::ddraw::surface_of(s).unwrap();
            let (addr, stride) = {
                let mut dd = crate::ddraw::lock();
                let surf = dd.surface_mut(surf_addr).unwrap();
                let addr = surf.lock(&mut ctx.memory);
                (addr, surf.stride())
            };
            // Row by row: a system-memory surface's pitch is a multiple of 8 bytes (issue 1578).
            crate::guest::write_bytes(&mut ctx.memory, addr, &[1, 200]);
            crate::guest::write_bytes(&mut ctx.memory, addr + stride, &[3, 255]);
            let rgba = {
                let dd = crate::ddraw::lock();
                let surf = dd.surface(surf_addr).unwrap();
                let pal_ref = surf.palette.and_then(|p| dd.palettes.get(&p));
                surf.to_rgba(&ctx.memory, pal_ref).unwrap().into_owned()
            };
            // Entry 1; 200 past the end (wined3d's zeroed table); entry 3; 255, white without
            // DDPCAPS_ALLOW256 whatever the palette's size (wined3d_palette_set_entries).
            assert_eq!(
                &rgba[..16],
                &[
                    0x7f, 0x7f, 0x7f, 0xff, 0, 0, 0, 0xff, 0x7f, 0x7f, 0x7f, 0xff, 255, 255, 255,
                    0xff
                ]
            );
        },
    );
}

// provenance: wine-informed dlls/ddraw/tests/ddraw7.c test_getdc, dlls/ddraw/surface.c ddraw_texture_init
// (the walk is test_getdc's; the caps2 values and the NOTFOUND after three levels are read from
// Wine's source, not recorded from a Wine run)
/// A cube map's faces as Wine's ddraw_texture_init makes them, and as ddraw7.c test_getdc
/// walks them (GetAttachedSurface with {COMPLEX, CUBEMAP_NEGATIVEZ} from the root, then from
/// that face): the root is the positive X face (CUBEMAP | POSITIVEX, ALLFACES cleared), each
/// other face has its own bit, and a face's next level is a MIPMAPSUBLEVEL with the face's bit.
#[test]
fn cube_map_faces_as_wine() {
    in_own_process(concat!(module_path!(), "::cube_map_faces_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd1 = new_ddraw(ctx, None);
        guid(ctx, IID, "IID_IDirectDraw7");
        assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID, OUT), DD::OK);
        let dd7 = rd(ctx, OUT);
        fill(ctx, DESC, 124, 0);
        wr(ctx, DESC, 124);
        wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
        wr(ctx, DESC + 8, 4);
        wr(ctx, DESC + 12, 4);
        let pf = DESC + 72;
        wr(ctx, pf, 32);
        wr(ctx, pf + 4, 0x40); // DDPF_RGB
        wr(ctx, pf + 12, 32);
        wr(ctx, pf + 16, 0xff0000);
        wr(ctx, pf + 20, 0xff00);
        wr(ctx, pf + 24, 0xff);
        wr(ctx, DESC + 104, 0x1000 | 0x8 | 0x400000 | 0x800); // TEXTURE|COMPLEX|MIPMAP|SYSMEM
        wr(ctx, DESC + 108, 0x200 | 0xfc00); // CUBEMAP | ALLFACES
        assert_eq!(IDirectDraw7::CreateSurface(ctx, dd7, DESC, OUT, 0), DD::OK);
        let root = rd(ctx, OUT);
        let caps2 = |ctx: &mut Context, s: u32| {
            fill(ctx, DESC, 124, 0);
            wr(ctx, DESC, 124);
            assert_eq!(IDirectDrawSurface7::GetSurfaceDesc(ctx, s, DESC), DD::OK);
            rd(ctx, DESC + 108)
        };
        assert_eq!(caps2(ctx, root), 0x200 | 0x400);
        let get = |ctx: &mut Context, s: u32| {
            fill(ctx, CAPS, 16, 0);
            wr(ctx, CAPS, 0x8); // DDSCAPS_COMPLEX
            wr(ctx, CAPS + 4, 0x8000); // DDSCAPS2_CUBEMAP_NEGATIVEZ
            let hr = IDirectDrawSurface7::GetAttachedSurface(ctx, s, CAPS, OUT);
            (hr, rd(ctx, OUT))
        };
        let (hr, negz) = get(ctx, root);
        assert_eq!(hr, DD::OK);
        assert_eq!(caps2(ctx, negz), 0x200 | 0x8000);
        let (hr, level1) = get(ctx, negz);
        assert_eq!(hr, DD::OK);
        assert_eq!(caps2(ctx, level1), 0x200 | 0x8000 | 0x10000);
        let (hr, level2) = get(ctx, level1);
        assert_eq!(hr, DD::OK);
        assert_eq!(caps2(ctx, level2), 0x200 | 0x8000 | 0x10000);
        let (hr, _) = get(ctx, level2);
        assert_eq!(hr, DD::ERR_NOTFOUND, "4x4: three levels");
    });
}

// provenance: clean (values recorded by running tools/wineprobe/ddraw_flip.c under Wine 12: the
// caps 0x30/0x14/0x10, SURFACEALREADYATTACHED, SURFACENOTATTACHED, b's references 2 then 1)
/// A flip chain built with AddAttachedSurface from IDirectDraw surfaces, step by step as Wine's
/// dlls/ddraw/surface.c ddraw_surface_attach_surface, ddraw_surface_delete_attached_surface and
/// ddraw_surface_cleanup do it (ddraw1.c test_surface_attachment checks the same caps): the
/// first attachment makes a front buffer and a back buffer; a second goes in right after the
/// surface it is attached to (Wine's else arm); deleting it leaves the front buffer's caps and
/// makes the next surface the back buffer; the start's last Release detaches the rest.
#[test]
fn explicit_flip_chain_as_wine() {
    in_own_process(
        concat!(module_path!(), "::explicit_flip_chain_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = new_ddraw(ctx, None);
            let (a, b, c) = (
                make_surface(ctx, dd1),
                make_surface(ctx, dd1),
                make_surface(ctx, dd1),
            );
            const FLIP: u32 = 0x10;
            const FRONT: u32 = 0x20;
            const BACK: u32 = 0x4;
            let caps = |ctx: &mut Context, s: u32| {
                wr(ctx, CAPS, 0);
                assert_eq!(IDirectDrawSurface::GetCaps(ctx, s, CAPS), DD::OK);
                rd(ctx, CAPS) & (FLIP | FRONT | BACK)
            };
            let next = |ctx: &mut Context, s: u32| {
                wr(ctx, CAPS, FLIP);
                assert_eq!(
                    IDirectDrawSurface::GetAttachedSurface(ctx, s, CAPS, OUT),
                    DD::OK
                );
                let n = rd(ctx, OUT);
                IDirectDrawSurface::Release(ctx, n);
                n
            };
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, a, b), DD::OK);
            assert_eq!((caps(ctx, a), caps(ctx, b)), (FLIP | FRONT, FLIP | BACK));
            assert_eq!((next(ctx, a), next(ctx, b)), (b, a));
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, a, b),
                DD::ERR_SURFACEALREADYATTACHED
            );
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, a, c), DD::OK);
            assert_eq!(caps(ctx, c), FLIP);
            assert_eq!((next(ctx, a), next(ctx, c)), (c, b));
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, b, 0, c),
                DD::ERR_SURFACENOTATTACHED
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, a, 0, c),
                DD::OK
            );
            assert_eq!(
                (caps(ctx, a), caps(ctx, b), caps(ctx, c)),
                (FLIP | FRONT, FLIP | BACK, 0)
            );
            assert_eq!(next(ctx, a), b);
            // b holds the attachment's reference: 2, then 1 once a is gone.
            assert_eq!(IDirectDrawSurface::AddRef(ctx, b), 3);
            assert_eq!(IDirectDrawSurface::Release(ctx, b), 2);
            assert_eq!(IDirectDrawSurface::Release(ctx, a), 0);
            assert_eq!(caps(ctx, b), 0);
            assert_eq!(IDirectDrawSurface::AddRef(ctx, b), 2);
            assert_eq!(IDirectDrawSurface::Release(ctx, b), 1);
            // Free to join another chain.
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, c, b), DD::OK);
        },
    );
}

// provenance: wine-data dlls/ddraw/tests/ddraw1.c test_surface_attachment
/// Wine's ddraw1.c test_surface_attachment, the flip-chain part (lines 6365-6495): explicit
/// back buffers added to and deleted from a COMPLEX|FLIP primary's chain, with the caps and
/// back buffer counts Wine expects (issue 617).
#[test]
fn primary_flip_chain_attachment_as_wine() {
    in_own_process(
        concat!(module_path!(), "::primary_flip_chain_attachment_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let _ = DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x11),
                DD::OK
            );
            const BACK: u32 = 0x4;
            const COMPLEX: u32 = 0x8;
            const FLIP: u32 = 0x10;
            const FRONT: u32 = 0x20;
            const PRIMARY: u32 = 0x200;
            const DEV3D: u32 = 0x2000;
            const VISIBLE: u32 = 0x8000;
            let shown = BACK | COMPLEX | FLIP | FRONT | PRIMARY | DEV3D | VISIBLE;
            fill(ctx, DESC, 108, 0);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
            wr(ctx, DESC + 20, 2);
            wr(ctx, DESC + 104, PRIMARY | COMPLEX | FLIP);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s1 = rd(ctx, OUT);
            let caps = |ctx: &mut Context, s: u32| {
                fill(ctx, DESC, 108, 0);
                wr(ctx, DESC, 108);
                assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
                (rd(ctx, DESC + 104) & shown, rd(ctx, DESC + 20))
            };
            let get = |ctx: &mut Context, s: u32, c: u32| {
                wr(ctx, CAPS, c);
                let hr = IDirectDrawSurface::GetAttachedSurface(ctx, s, CAPS, OUT);
                (hr, if hr == DD::OK { rd(ctx, OUT) } else { 0 })
            };
            let (hr, bb1) = get(ctx, s1, FLIP);
            assert_eq!(hr, DD::OK);
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, s1, 0, s1),
                DD::ERR_SURFACENOTATTACHED
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, s1, 0, bb1),
                DD::ERR_CANNOTDETACHSURFACE
            );
            // A 3D-device surface of the primary's size and format.
            fill(ctx, DESC, 108, 0);
            wr(ctx, DESC, 108);
            assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s1, DESC), DD::OK);
            wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4);
            wr(ctx, DESC + 104, DEV3D);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let bb2 = rd(ctx, OUT);

            let (hr, s3) = get(ctx, bb1, FLIP);
            assert_eq!(hr, DD::OK);
            assert_eq!(get(ctx, bb1, COMPLEX), (DD::OK, s3));
            IDirectDrawSurface::Release(ctx, s3);
            IDirectDrawSurface::Release(ctx, s3);

            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, s1, bb2), DD::OK);
            assert_eq!(
                caps(ctx, s1),
                (PRIMARY | COMPLEX | VISIBLE | FRONT | FLIP, 3)
            );
            let (hr, t) = get(ctx, bb2, FLIP);
            assert_eq!((hr, t), (DD::OK, bb1), "6458");
            IDirectDrawSurface::Release(ctx, t);
            assert_eq!(get(ctx, bb2, PRIMARY).0, DD::ERR_NOTFOUND);
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, bb2, 0, bb1),
                DD::ERR_CANNOTDETACHSURFACE
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, bb1, 0, bb2),
                DD::ERR_SURFACENOTATTACHED
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, s1, 0, bb2),
                DD::OK
            );
            assert_eq!(
                caps(ctx, s1),
                (PRIMARY | COMPLEX | VISIBLE | FRONT | FLIP, 2)
            );
            assert_eq!(caps(ctx, bb1), (FLIP | BACK | COMPLEX, 0));
            assert_eq!(caps(ctx, bb2), (DEV3D, 0));
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, bb1, bb2),
                DD::OK
            );
            assert_eq!(caps(ctx, bb1), (BACK | FLIP | COMPLEX, 0));
            assert_eq!(caps(ctx, bb2), (DEV3D | FLIP, 0));
            assert_eq!(
                caps(ctx, s1),
                (PRIMARY | COMPLEX | VISIBLE | FRONT | FLIP, 3)
            );
            for (x, y) in [(s1, bb2), (bb2, s1), (bb2, bb1)] {
                assert_eq!(
                    IDirectDrawSurface::AddAttachedSurface(ctx, x, y),
                    DD::ERR_CANNOTATTACHSURFACE
                );
            }
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, bb1, 0, bb2),
                DD::OK
            );
            assert_eq!(
                caps(ctx, s1),
                (PRIMARY | COMPLEX | VISIBLE | FRONT | FLIP, 2)
            );
            assert_eq!(caps(ctx, bb1), (BACK | FLIP | COMPLEX, 0));
            assert_eq!(caps(ctx, bb2), (DEV3D, 0));
            // Flip works on the chain throughout.
            assert_eq!(IDirectDrawSurface::Flip(ctx, s1, 0, 1), DD::OK);
        },
    );
}

// provenance: clean (values recorded by running tools/wineprobe/ddraw_flip.c under Wine 12:
// Delete.last_front 0x88760014, front.caps 0x8238 count 2, Flip 0)
/// A CreateSurface flip chain's front is its start (Wine's is_flip_chain_start, issue 689):
/// DeleteAttachedSurface of the front from the last back buffer is refused and changes
/// nothing; over-releasing the last back buffer ends (no endless detach loop).
#[test]
fn created_chain_front_is_its_start() {
    in_own_process(
        concat!(module_path!(), "::created_chain_front_is_its_start"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let _ = DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x11),
                DD::OK
            );
            for count in [1, 2] {
                fill(ctx, DESC, 108, 0);
                wr(ctx, DESC, 108);
                wr(ctx, DESC + 4, 0x1 | 0x20);
                wr(ctx, DESC + 20, count);
                wr(ctx, DESC + 104, 0x200 | 0x8 | 0x10);
                assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
                let front = rd(ctx, OUT);
                let next = |ctx: &mut Context, s: u32| {
                    wr(ctx, CAPS, 0x10);
                    assert_eq!(
                        IDirectDrawSurface::GetAttachedSurface(ctx, s, CAPS, OUT),
                        DD::OK
                    );
                    rd(ctx, OUT)
                };
                let bb1 = next(ctx, front);
                let bb2 = if count == 1 { bb1 } else { next(ctx, bb1) };
                let caps = |ctx: &mut Context, s: u32| {
                    fill(ctx, DESC, 108, 0);
                    wr(ctx, DESC, 108);
                    assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
                    (rd(ctx, DESC + 104) & 0x823c, rd(ctx, DESC + 20))
                };
                let before = (caps(ctx, front), caps(ctx, bb2));
                assert_eq!(
                    IDirectDrawSurface::DeleteAttachedSurface(ctx, bb2, 0, front),
                    DD::ERR_CANNOTDETACHSURFACE
                );
                assert_eq!((caps(ctx, front), caps(ctx, bb2)), before);
                assert_eq!(before.0, (0x200 | 0x8 | 0x10 | 0x20 | 0x8000, count));
                assert_eq!(IDirectDrawSurface::Flip(ctx, front, 0, 1), DD::OK);
                // Over-releasing the last back buffer returns (with one back buffer it is also
                // the first: the case that looped).
                for _ in 0..4 {
                    IDirectDrawSurface::Release(ctx, bb2);
                }
                if count == 2 {
                    IDirectDrawSurface::Release(ctx, bb1);
                }
                assert_eq!(IDirectDrawSurface::Release(ctx, front), 0);
            }
        },
    );
}
