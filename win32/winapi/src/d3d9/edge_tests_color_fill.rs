//! ColorFill on a surface in guest memory (issue 1049): the colour packed in the surface's
//! format (Wine: dlls/wined3d/utils.c wined3d_format_convert_from_float), and the surfaces
//! Wine's d3d9_device_ColorFill refuses (dlls/d3d9/device.c: CPU-accessible pools, texture
//! levels that aren't render targets, depth stencils) refused.

use super::format::fmt;
use super::*;
use crate::test_util::{context, in_own_process};

const DATA: u32 = 0x6000;

fn put(this: u32, mut o: Object, kind: Kind) {
    o.kind = Some(kind);
    o.data = DATA + (this & 0xff) * 0x100;
    lock().objects.insert(this, o);
}

#[test]
fn fill_packs_the_colour_per_format() {
    in_own_process(
        concat!(module_path!(), "::fill_packs_the_colour_per_format"),
        || {
            let mut ctx = context();
            // (format, colour, the first pixel's bytes)
            for (k, (format, color, want)) in [
                (fmt::A8R8G8B8, 0x80ff_4000u32, vec![0x00, 0x40, 0xff, 0x80]),
                (fmt::A8B8G8R8, 0xffff_0000, vec![0xff, 0x00, 0x00, 0xff]),
                (fmt::X8B8G8R8, 0x0000_00ff, vec![0x00, 0x00, 0xff, 0x00]),
                (fmt::R5G6B5, 0xffff_0000, vec![0x00, 0xf8]),
                (fmt::A1R5G5B5, 0x80ff_0000, vec![0x00, 0xfc]),
                (fmt::A4R4G4B4, 0x8000_ff00, vec![0xf0, 0x80]),
                (fmt::R8G8B8, 0x0011_2233, vec![0x33, 0x22, 0x11]),
                (fmt::A8, 0x7f00_0000, vec![0x7f]),
                (fmt::L8, 0x0080_0000, vec![0x80]),
            ]
            .into_iter()
            .enumerate()
            {
                let s = 0x9300_0000 + k as u32;
                put(
                    s,
                    surface(4, 4, format, 0, D3DPOOL_DEFAULT, 0),
                    Kind::Surface,
                );
                let at = DATA + (s & 0xff) * 0x100;
                assert_eq!(
                    IDirect3DDevice9::ColorFill(&mut ctx, 0, s, 0, color),
                    S_OK,
                    "{format}"
                );
                let (pitch, _) = image_size(format, 4, 4);
                let n = want.len() as u32;
                for (x, y) in [(0, 0), (3, 3)] {
                    let p = at + y * pitch + x * n;
                    assert_eq!(
                        ctx.memory[p..][..n as usize].to_vec(),
                        want,
                        "{format} at {x},{y}"
                    );
                }
            }
        },
    );
}

#[test]
fn fill_refuses_what_wine_refuses() {
    in_own_process(
        concat!(module_path!(), "::fill_refuses_what_wine_refuses"),
        || {
            let mut ctx = context();
            let refused = |ctx: &mut Context, s: u32| {
                ctx.memory[DATA + (s & 0xff) * 0x100..][..4].fill(0x5a);
                let hr = IDirect3DDevice9::ColorFill(ctx, 0, s, 0, 0xffff_ffff);
                assert_eq!(hr, D3DERR_INVALIDCALL, "{s:#x}");
                assert_eq!(
                    ctx.memory[DATA + (s & 0xff) * 0x100..][..4],
                    [0x5a; 4],
                    "{s:#x}"
                );
            };
            // SYSTEMMEM (2), MANAGED (1) and SCRATCH (3) surfaces.
            for (k, pool) in [1u32, 2, 3].into_iter().enumerate() {
                let s = 0x9400_0000 + k as u32;
                put(s, surface(4, 4, fmt::A8R8G8B8, 0, pool, 0), Kind::Surface);
                refused(&mut ctx, s);
            }
            // A texture's level that isn't a render target.
            let tex = 0x9500_0010;
            put(tex, Object::default(), Kind::Texture);
            let level = 0x9500_0011;
            put(
                level,
                surface(4, 4, fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, tex),
                Kind::Surface,
            );
            refused(&mut ctx, level);
            // A depth stencil.
            let ds = 0x9500_0012;
            put(
                ds,
                surface(4, 4, fmt::D24S8, D3DUSAGE_DEPTHSTENCIL, D3DPOOL_DEFAULT, 0),
                Kind::Surface,
            );
            refused(&mut ctx, ds);
            // No surface.
            assert_eq!(
                IDirect3DDevice9::ColorFill(&mut ctx, 0, 0, 0, 0),
                D3DERR_INVALIDCALL
            );
            // A DEFAULT-pool format there's no packing for: D3D_OK, flagged.
            let dxt = 0x9500_0013;
            put(
                dxt,
                surface(4, 4, fmt::DXT1, 0, D3DPOOL_DEFAULT, 0),
                Kind::Surface,
            );
            assert_eq!(IDirect3DDevice9::ColorFill(&mut ctx, 0, dxt, 0, 0), S_OK);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|f| f.2.starts_with("ColorFill: an offscreen"))
            );
        },
    );
}

/// The rect: on 32x32 surfaces, {4,4,8,8} fills and {5,5,7,7} is D3DERR_INVALIDCALL for DXT1
/// only (Windows: dlls/d3d9/tests/visual.c test_color_fill); an empty or out-of-bounds rect is
/// WINEDDERR_INVALIDRECT (Wine: dlls/wined3d/resource.c wined3d_resource_check_box_dimensions,
/// no Windows test), the surface left as it was.
#[test]
fn fill_checks_the_rect_as_wine() {
    in_own_process(
        concat!(module_path!(), "::fill_checks_the_rect_as_wine"),
        || {
            let mut ctx = context();
            const RECT: u32 = 0x3000;
            let mut fill = |ctx: &mut Context, s: u32, r: [i32; 4]| {
                ctx.memory.write(RECT, r);
                IDirect3DDevice9::ColorFill(ctx, 0, s, RECT, 0xdead_beef)
            };
            let (dxt, argb) = (0x9600_0020, 0x9600_0040);
            put(
                dxt,
                surface(32, 32, fmt::DXT1, 0, D3DPOOL_DEFAULT, 0),
                Kind::Surface,
            );
            put(
                argb,
                surface(32, 32, fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, 0),
                Kind::Surface,
            );
            assert_eq!(fill(&mut ctx, dxt, [4, 4, 8, 8]), S_OK);
            assert_eq!(fill(&mut ctx, dxt, [5, 5, 7, 7]), D3DERR_INVALIDCALL);
            assert_eq!(fill(&mut ctx, argb, [4, 4, 8, 8]), S_OK);
            assert_eq!(fill(&mut ctx, argb, [5, 5, 7, 7]), S_OK);
            let at = DATA + (argb & 0xff) * 0x100;
            ctx.memory[at..][..4].fill(0x5a);
            for r in [
                [1, 0, 1, 4],
                [0, 4, 4, 4],
                [0, 0, 33, 4],
                [0, 0, 4, 33],
                [-1, 0, 4, 4],
            ] {
                assert_eq!(fill(&mut ctx, argb, r), 0x8876_0096, "{r:?}");
            }
            assert_eq!(ctx.memory[at..][..4], [0x5a; 4]);
        },
    );
}
