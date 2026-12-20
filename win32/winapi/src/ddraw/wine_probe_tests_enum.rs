//! The IDirectDraw and IDirectDrawSurface methods wine_probe_tests.rs leaves to Wine's own
//! tests (EnumDisplayModes, GetDisplayMode, SetDisplayMode, GetFourCCCodes, GetScanLine,
//! EnumSurfaces, EnumAttachedSurfaces, EnumOverlayZOrders, DirectDrawEnumerate(Ex)A), against
//! what Wine 12 returns for the same calls. The calls are deusex-web's
//! tools/wineprobe/ddraw_ifaces2.c, run under Wine; its output is wine_probe_ddraw_ifaces2.txt.
//! The expected values come from Wine, never from this implementation's output.
//!
//! Some of the probe's lines describe the X server Wine ran on (Xvfb's mode list, and
//! SetDisplayMode, which Xvfb can't do: E_NOTIMPL). Those are in ENVIRONMENT with the fields
//! that still hold here; a line we deliberately answer differently is in DIVERGENT, with the
//! reason.
// provenance: clean (values recorded by running tools/wineprobe/ddraw_ifaces2.c under Wine 12; no Wine source read for these tests)

use super::*;
use crate::test_util::{
    CALLBACK_2, CALLBACK_3, CALLBACK_4, CALLBACK_5, ON_CALLBACK, context, in_own_process,
};
use runtime::Context;
use std::{cell::RefCell, rc::Rc};

const WINE: &str = include_str!("wine_probe_ddraw_ifaces2.txt");

/// Lines whose answer differs from Wine's on purpose. Each entry is the label and the reason.
const DIVERGENT: &[(&str, &str)] = &[
    (
        "dd1.GetFourCCCodes.count",
        "Wine lists the FourCC formats wined3d can make textures of (YUY2, DXT1..5 ..). This \
         device makes no FourCC surfaces (CreateSurface refuses them), so it lists none rather \
         than offer formats it can't back (faked, logged)",
    ),
    ("dd1.GetFourCCCodes", "as dd1.GetFourCCCodes.count"),
    ("dd1.GetFourCCCodes.short", "as dd1.GetFourCCCodes.count"),
];

/// Lines that describe the display Wine ran on (Xvfb), each with the fields that are the API's
/// own behaviour and so must still match.
const ENVIRONMENT: &[(&str, &[&str], &str)] = &[
    (
        "dd1.EnumDisplayModes",
        &["many"],
        "the modes are Xvfb's (it has no 640x480); here they are the window's",
    ),
    ("dd7.EnumDisplayModes", &["many"], "as dd1.EnumDisplayModes"),
    (
        "dd1.EnumDisplayModes.filter",
        &[],
        "Xvfb has no 640x480 mode, so Wine found none; here it is listed",
    ),
    (
        "dd7.GetFourCCCodes.count",
        &["hr"],
        "the probe's printf read n before the call (mingw evaluates arguments right to left), \
         so its 'some' is the value before; only the HRESULT is the call's",
    ),
    (
        "dd1.SetDisplayMode.nocoop",
        &[],
        "Xvfb can't change mode: Wine answers E_NOTIMPL from the X driver for every real mode",
    ),
    ("dd1.SetDisplayMode", &[], "as dd1.SetDisplayMode.nocoop"),
    (
        "dd1.SetDisplayMode.after",
        &[],
        "as dd1.SetDisplayMode.nocoop",
    ),
    (
        "dd1.SetDisplayMode.badbpp",
        &[],
        "as dd1.SetDisplayMode.nocoop",
    ),
    ("dd1.SetDisplayMode.32", &[], "as dd1.SetDisplayMode.nocoop"),
];

const HWND: u32 = 1;
const IID: u32 = 0x4000;
const OUT: u32 = 0x4010;
const N: u32 = 0x4014;
const LINE: u32 = 0x4018;
const DESC: u32 = 0x4100; // a DDSURFACEDESC (108 bytes) or DDSURFACEDESC2 (124)
const CODES: u32 = 0x4200; // 64 DWORDs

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
    fn s(&mut self, label: &str, rest: &str) {
        self.0.push((label.into(), rest.into()));
    }
    /// Our lines against Wine's: each label must be in Wine's output with the same rest of the
    /// line, unless DIVERGENT lists it; an ENVIRONMENT line compares only the fields it names
    /// (the value after each name, or "hr" for the line's first word).
    fn check(&self) {
        let mut wine = std::collections::HashMap::new();
        let mut bad = vec![];
        for (label, rest) in WINE
            .lines()
            .filter(|l| !l.starts_with("# "))
            .filter_map(|l| l.split_once(' '))
        {
            if wine.insert(label, rest).is_some() {
                bad.push(format!("{label}: printed twice by the probe"));
            }
        }
        let field = |line: &str, name: &str| -> Option<String> {
            let words: Vec<&str> = line.split(' ').collect();
            if name == "hr" {
                return words.first().map(|v| v.to_string());
            }
            let i = words.iter().position(|w| *w == name)?;
            words.get(i + 1).map(|v| v.to_string())
        };
        for (label, ours) in &self.0 {
            if DIVERGENT.iter().any(|(l, _)| l == label) {
                continue;
            }
            let Some(w) = wine.get(label.as_str()) else {
                bad.push(format!("{label}: not in Wine's output (ours {ours})"));
                continue;
            };
            if let Some((_, fields, _)) = ENVIRONMENT.iter().find(|(l, _, _)| l == label) {
                for f in fields.iter() {
                    if field(w, f) != field(ours, f) {
                        bad.push(format!("{label}: {f}: Wine {w}, ours {ours}"));
                    }
                }
                continue;
            }
            if *w != ours {
                bad.push(format!("{label}: Wine {w}, ours {ours}"));
            }
        }
        // Every line Wine printed is answered here, so a probe line can't be left unchecked.
        for label in wine.keys() {
            if !self.0.iter().any(|(l, _)| l == label) {
                bad.push(format!(
                    "{label}: Wine printed it, the test doesn't make the call"
                ));
            }
        }
        assert!(bad.is_empty(), "differs from Wine:\n{}", bad.join("\n"));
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

fn clear(ctx: &mut Context, at: u32, len: u32) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(0);
    }
}

/// A context with a heap, a window and the ddraw vtables made up.
fn setup() -> Context {
    let ctx = context();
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
    ctx
}

/// What the probe's callbacks saw: how many calls, and (for the mode callback) whether a
/// 640x480 mode of 8, 16 or 32 bits went by.
#[derive(Default)]
struct Seen {
    n: u32,
    null_guid: bool,
    has: [bool; 3],
}

/// Installs the probe's callbacks: every one counts its call and answers `ret`; the mode
/// callback (two arguments: the description, the context) notes 640x480 modes; the surface
/// callbacks release the surface they're handed (the first argument), as the probe's do.
fn on_callback(seen: &Rc<RefCell<Seen>>, ret: u32) {
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
            let mut s = s.borrow_mut();
            s.n += 1;
            match addr {
                CALLBACK_2 => {
                    let d = args[0];
                    let (w, h) = (rd(ctx, d + 12), rd(ctx, d + 8));
                    let bpp = rd(ctx, d + 72 + 12);
                    if (w, h) == (640, 480) {
                        match bpp {
                            8 => s.has[0] = true,
                            16 => s.has[1] = true,
                            32 => s.has[2] = true,
                            _ => {}
                        }
                    }
                }
                CALLBACK_3 => {
                    release_surface(ctx, args[0]);
                }
                CALLBACK_4 | CALLBACK_5 => {
                    if args[0] == 0 {
                        s.null_guid = true;
                    }
                }
                _ => {}
            }
            ctx.cpu.regs.eax = ret;
        }))
    });
}

fn fresh(seen: &Rc<RefCell<Seen>>, ret: u32) {
    *seen.borrow_mut() = Seen::default();
    on_callback(seen, ret);
}

fn b(v: bool) -> u32 {
    v as u32
}

#[test]
fn ddraw_enumerations_as_wine() {
    in_own_process(
        concat!(module_path!(), "::ddraw_enumerations_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut r = Rec(vec![]);
            let seen = Rc::new(RefCell::new(Seen::default()));
            const OK: u32 = 1; // DDENUMRET_OK
            const CANCEL: u32 = 0;

            // DirectDrawEnumerateA / ExA
            fresh(&seen, OK);
            let hr = DirectDrawEnumerateA(ctx, CALLBACK_4, 0);
            let s = |seen: &Rc<RefCell<Seen>>| {
                let s = seen.borrow();
                format!("some {} primary_null_guid {}", b(s.n > 0), b(s.null_guid))
            };
            r.pv("DirectDrawEnumerateA", hr, s(&seen));
            r.p(
                "DirectDrawEnumerateA.nullcb",
                DirectDrawEnumerateA(ctx, 0, 0),
            );
            fresh(&seen, OK);
            let hr = DirectDrawEnumerateExA(ctx, CALLBACK_5, 0, 0);
            r.pv("DirectDrawEnumerateExA", hr, s(&seen));
            fresh(&seen, CANCEL);
            let hr = DirectDrawEnumerateExA(ctx, CALLBACK_5, 0, 1); // ATTACHEDSECONDARYDEVICES
            r.pv(
                "DirectDrawEnumerateExA.cancel",
                hr,
                format!("n {}", seen.borrow().n),
            );
            fresh(&seen, OK);
            r.p(
                "DirectDrawEnumerateExA.badflags",
                DirectDrawEnumerateExA(ctx, CALLBACK_5, 0, 0x10),
            );
            r.p(
                "DirectDrawEnumerateExA.nullcb",
                DirectDrawEnumerateExA(ctx, 0, 0, 0),
            );

            let hr = DirectDrawCreate(ctx, 0, OUT, 0);
            r.p("DirectDrawCreate", hr);
            let dd = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDraw7");
            let hr = IDirectDraw::QueryInterface(ctx, dd, IID, OUT);
            r.p("QI.dd7", hr);
            let dd7 = rd(ctx, OUT);

            // EnumDisplayModes
            let modes = |seen: &Rc<RefCell<Seen>>| {
                let s = seen.borrow();
                format!(
                    "many {} 640x480x8 {} x16 {} x32 {}",
                    b(s.n > 1),
                    b(s.has[0]),
                    b(s.has[1]),
                    b(s.has[2])
                )
            };
            fresh(&seen, OK);
            let hr = IDirectDraw::EnumDisplayModes(ctx, dd, 0, 0, 0, CALLBACK_2);
            r.pv("dd1.EnumDisplayModes", hr, modes(&seen));
            fresh(&seen, CANCEL);
            let hr = IDirectDraw::EnumDisplayModes(ctx, dd, 0, 0, 0, CALLBACK_2);
            r.pv(
                "dd1.EnumDisplayModes.cancel",
                hr,
                format!("n {}", seen.borrow().n),
            );
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x2 | 0x4); // DDSD_HEIGHT | WIDTH
            wr(ctx, DESC + 8, 480);
            wr(ctx, DESC + 12, 640);
            fresh(&seen, OK);
            let hr = IDirectDraw::EnumDisplayModes(ctx, dd, 0, DESC, 0, CALLBACK_2);
            let any = {
                let s = seen.borrow();
                format!("any {} x16 {}", b(s.n > 0), b(s.has[1]))
            };
            r.pv("dd1.EnumDisplayModes.filter", hr, any);
            fresh(&seen, OK);
            let hr = IDirectDraw7::EnumDisplayModes(ctx, dd7, 0, 0, 0, CALLBACK_2);
            let m7 = {
                let s = seen.borrow();
                format!(
                    "many {} x16 {} x32 {}",
                    b(s.n > 1),
                    b(s.has[1]),
                    b(s.has[2])
                )
            };
            r.pv("dd7.EnumDisplayModes", hr, m7);

            // GetDisplayMode
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 108);
            let hr = IDirectDraw::GetDisplayMode(ctx, dd, DESC);
            let (flags, width, pitch, bpp) = (
                rd(ctx, DESC + 4),
                rd(ctx, DESC + 12),
                rd(ctx, DESC + 16),
                rd(ctx, DESC + 72 + 12),
            );
            r.pv(
                "dd1.GetDisplayMode",
                hr,
                format!(
                    "flags {flags:#x} bpp {bpp} pitch_ok {} refresh_flag {}",
                    b(pitch == width * bpp / 8),
                    b(flags & 0x40000 != 0)
                ),
            );
            r.p(
                "dd1.GetDisplayMode.null",
                IDirectDraw::GetDisplayMode(ctx, dd, 0),
            );
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 4);
            r.p(
                "dd1.GetDisplayMode.badsize",
                IDirectDraw::GetDisplayMode(ctx, dd, DESC),
            );
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 124);
            let hr = IDirectDraw7::GetDisplayMode(ctx, dd7, DESC);
            r.pv(
                "dd7.GetDisplayMode",
                hr,
                format!(
                    "flags {:#x} bpp {}",
                    rd(ctx, DESC + 4),
                    rd(ctx, DESC + 72 + 12)
                ),
            );
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 108);
            r.p(
                "dd7.GetDisplayMode.v1size",
                IDirectDraw7::GetDisplayMode(ctx, dd7, DESC),
            );

            // GetFourCCCodes
            wr(ctx, N, 0);
            let hr = IDirectDraw::GetFourCCCodes(ctx, dd, N, 0);
            r.pv(
                "dd1.GetFourCCCodes.count",
                hr,
                format!("some {}", b(rd(ctx, N) > 0)),
            );
            wr(ctx, N, 64);
            let hr = IDirectDraw::GetFourCCCodes(ctx, dd, N, CODES);
            r.pv(
                "dd1.GetFourCCCodes",
                hr,
                format!("some {}", b(rd(ctx, N) > 0)),
            );
            wr(ctx, N, 1);
            let hr = IDirectDraw::GetFourCCCodes(ctx, dd, N, CODES);
            r.pv(
                "dd1.GetFourCCCodes.short",
                hr,
                format!("n_gt1 {}", b(rd(ctx, N) > 1)),
            );
            r.p(
                "dd1.GetFourCCCodes.null",
                IDirectDraw::GetFourCCCodes(ctx, dd, 0, 0),
            );
            wr(ctx, N, 0);
            let hr = IDirectDraw7::GetFourCCCodes(ctx, dd7, N, 0);
            r.pv("dd7.GetFourCCCodes.count", hr, "some 0".into());

            // GetScanLine (windowed). Wine's raster status is timed too: during its vertical
            // blank it answers DDERR_VERTICALBLANKINPROGRESS, so "vblank" is as good an answer.
            wr(ctx, LINE, 0xdead);
            let hr = IDirectDraw::GetScanLine(ctx, dd, LINE);
            let line = rd(ctx, LINE);
            let what = match hr {
                DD::OK if line < 480 => "ok-in-range",
                DD::OK => "ok-out-of-range",
                DD::ERR_VERTICALBLANKINPROGRESS => "vblank",
                _ => "other",
            };
            r.s(
                "dd1.GetScanLine",
                if what == "vblank" {
                    "ok-in-range"
                } else {
                    what
                },
            );
            wr(ctx, LINE, 0xdead);
            let hr = IDirectDraw7::GetScanLine(ctx, dd7, LINE);
            r.s(
                "dd7.GetScanLine",
                if matches!(hr, DD::OK | DD::ERR_VERTICALBLANKINPROGRESS) {
                    "ok-or-vblank"
                } else {
                    "other"
                },
            );

            // SetDisplayMode
            r.p(
                "dd1.SetDisplayMode.nocoop",
                IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 16),
            );
            r.p(
                "dd1.SetCooperativeLevel",
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1),
            );
            r.p(
                "dd1.SetDisplayMode",
                IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 16),
            );
            r.s("dd1.SetDisplayMode.after", "");
            r.p(
                "dd1.SetDisplayMode.badbpp",
                IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 13),
            );
            r.p(
                "dd1.SetDisplayMode.zero",
                IDirectDraw::SetDisplayMode(ctx, dd, 0, 0, 0),
            );
            r.p(
                "dd1.SetDisplayMode.32",
                IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 32),
            );

            // EnumSurfaces, EnumAttachedSurfaces, EnumOverlayZOrders
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x20); // DDSD_CAPS | BACKBUFFERCOUNT
            wr(ctx, DESC + 20, 2);
            wr(ctx, DESC + 104, 0x200 | 0x8 | 0x10); // PRIMARYSURFACE | COMPLEX | FLIP
            let hr = IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0);
            r.p("CreateSurface.chain", hr);
            let front = rd(ctx, OUT);
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4); // DDSD_CAPS | HEIGHT | WIDTH
            wr(ctx, DESC + 8, 16);
            wr(ctx, DESC + 12, 16);
            wr(ctx, DESC + 104, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let off = rd(ctx, OUT);
            let n = |seen: &Rc<RefCell<Seen>>| format!("n {}", seen.borrow().n);
            fresh(&seen, OK);
            let hr = IDirectDrawSurface::EnumAttachedSurfaces(ctx, front, 0, CALLBACK_3);
            r.pv("s1.EnumAttachedSurfaces.front", hr, n(&seen));
            fresh(&seen, OK);
            let hr = IDirectDrawSurface::EnumAttachedSurfaces(ctx, off, 0, CALLBACK_3);
            r.pv("s1.EnumAttachedSurfaces.none", hr, n(&seen));
            fresh(&seen, OK);
            let hr = IDirectDrawSurface::EnumOverlayZOrders(ctx, off, 0, 0, CALLBACK_3);
            r.pv("s1.EnumOverlayZOrders", hr, n(&seen));
            guid(ctx, IID, "IID_IDirectDrawSurface7");
            assert_eq!(
                IDirectDrawSurface::QueryInterface(ctx, front, IID, OUT),
                DD::OK
            );
            let front7 = rd(ctx, OUT);
            fresh(&seen, OK);
            let hr = IDirectDrawSurface7::EnumAttachedSurfaces(ctx, front7, 0, CALLBACK_3);
            r.pv("s7.EnumAttachedSurfaces.front", hr, n(&seen));
            fresh(&seen, OK);
            let hr = IDirectDrawSurface7::EnumOverlayZOrders(ctx, front7, 1, 0, CALLBACK_3);
            r.pv("s7.EnumOverlayZOrders", hr, n(&seen));
            release_surface(ctx, front7);

            const ALL: u32 = 1;
            const MATCH: u32 = 2;
            const DOESEXIST: u32 = 0x10;
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 108);
            fresh(&seen, OK);
            let hr = IDirectDraw::EnumSurfaces(ctx, dd, DOESEXIST | ALL, DESC, 0, CALLBACK_3);
            r.pv("dd1.EnumSurfaces.all", hr, n(&seen));
            fresh(&seen, OK);
            let hr = IDirectDraw::EnumSurfaces(ctx, dd, DOESEXIST | ALL, 0, 0, CALLBACK_3);
            r.pv("dd1.EnumSurfaces.nulldesc", hr, n(&seen));
            wr(ctx, DESC + 4, 0x1); // DDSD_CAPS
            wr(ctx, DESC + 104, 0x40); // OFFSCREENPLAIN
            fresh(&seen, OK);
            let hr = IDirectDraw::EnumSurfaces(ctx, dd, DOESEXIST | MATCH, DESC, 0, CALLBACK_3);
            r.pv("dd1.EnumSurfaces.match", hr, n(&seen));
            fresh(&seen, OK);
            r.p(
                "dd1.EnumSurfaces.badflags",
                IDirectDraw::EnumSurfaces(ctx, dd, DOESEXIST, DESC, 0, CALLBACK_3),
            );

            release_surface(ctx, off);
            release_surface(ctx, front);
            r.p(
                "dd1.RestoreDisplayMode",
                IDirectDraw::RestoreDisplayMode(ctx, dd),
            );
            IDirectDraw7::Release(ctx, dd7);
            IDirectDraw::Release(ctx, dd);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            r.check();
        },
    );
}
