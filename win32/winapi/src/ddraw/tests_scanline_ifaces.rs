//! IDirectDraw2::GetScanLine and IDirectDraw4::GetScanLine (top-20 coverage list): Wine's
//! ddraw2_GetScanLine and ddraw4_GetScanLine forward to ddraw7_GetScanLine (dlls/ddraw/ddraw.c),
//! which answers the raster's line, or line 0 with DDERR_VERTICALBLANKINPROGRESS during the
//! vertical blank. Wine has no test that calls it with a fixed clock; the raster is the tests'
//! clock here (issue 1156), so each interface must give the raster's answer for the display
//! mode's height.

use super::methods::{TEST_RASTER_NS, raster_status};
use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;
use std::sync::atomic::Ordering::Relaxed;

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
}

#[test]
fn scan_line_of_ddraw2_and_ddraw4_is_the_raster() {
    in_own_process(
        concat!(
            module_path!(),
            "::scan_line_of_ddraw2_and_ddraw4_is_the_raster"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDraw2::VTABLE = 0x8104;
                IDirectDraw4::VTABLE = 0x8108;
                IDirectDraw7::VTABLE = 0x810c;
            }
            let (out, iid, desc, line) = (0x2000, 0x2010, 0x2100, 0x2400);
            assert_eq!(DirectDrawCreate(ctx, 0, out, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(out);
            guid(ctx, iid, "IID_IDirectDraw2");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, iid, out), DD::OK);
            let dd2 = ctx.memory.read::<u32>(out);
            guid(ctx, iid, "IID_IDirectDraw4");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, iid, out), DD::OK);
            let dd4 = ctx.memory.read::<u32>(out);
            // DDSURFACEDESC { dwSize, dwFlags, dwHeight, ... }
            ctx.memory.write::<u32>(desc, 108);
            assert_eq!(IDirectDraw2::GetDisplayMode(ctx, dd2, desc), DD::OK);
            let height = ctx.memory.read::<u32>(desc + 8);
            assert!(height > 0);
            // Line 0, a millisecond into the frame, and the frame's last microsecond (the blank).
            for ns in [10, 1_000_000, 16_666_000] {
                TEST_RASTER_NS.store(ns, Relaxed);
                let (want, blank) = raster_status(height);
                let hr_want = if blank {
                    DD::ERR_VERTICALBLANKINPROGRESS
                } else {
                    DD::OK
                };
                for (name, hr) in [
                    ("dd2", {
                        ctx.memory.write::<u32>(line, 0xdead);
                        IDirectDraw2::GetScanLine(ctx, dd2, line)
                    }),
                    ("dd4", {
                        ctx.memory.write::<u32>(line, 0xdead);
                        IDirectDraw4::GetScanLine(ctx, dd4, line)
                    }),
                ] {
                    assert_eq!(hr, hr_want, "{name} at {ns} ns");
                    assert_eq!(ctx.memory.read::<u32>(line), want, "{name} at {ns} ns");
                }
            }
            TEST_RASTER_NS.store(16_666_000, Relaxed);
            assert_eq!(
                raster_status(height),
                (0, true),
                "the last microsecond is the blank"
            );
            TEST_RASTER_NS.store(1_000_000, Relaxed);
            assert!(
                raster_status(height).0 > 0,
                "a millisecond in is past line 0"
            );
        },
    );
}
