//! DXTn surfaces: with no DXTn texture format advertised, one in video memory or placed by the
//! driver is DDERR_INVALIDPARAMS; in system memory it is made when it is whole 4x4 blocks
//! (else DDERR_INVALIDPARAMS), its description carrying DDSD_LINEARSIZE, the blocks' bytes.
// provenance: clean (expected values from Wine's dlls/ddraw/tests/ddraw4.c
// test_block_formats_creation 6615 and 6669-6675, Windows' answers)

use super::*;
use crate::test_util::{context_of, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC

fn setup() -> Context {
    let ctx = context_of(0x2_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x1_0000);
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

const TEXTURE: u32 = 0x1000;
const VIDEOMEMORY: u32 = 0x4000;
const SYSTEMMEMORY: u32 = 0x800;
const DDSD_LINEARSIZE: u32 = 0x80000;
const DDSD_PITCH: u32 = 0x8;

fn create(ctx: &mut Context, dd: u32, fourcc: &[u8; 4], caps: u32, w: u32, h: u32) -> DD {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, DESC, 108) {
        m.fill(0);
    }
    let put = |ctx: &mut Context, off: u32, v: u32| ctx.memory.write::<u32>(DESC + off, v);
    put(ctx, 0, 108);
    put(ctx, 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    put(ctx, 8, h);
    put(ctx, 12, w);
    put(ctx, 72, 32);
    put(ctx, 76, 0x4); // DDPF_FOURCC
    put(ctx, 80, u32::from_le_bytes(*fourcc));
    put(ctx, 104, caps);
    IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0)
}

#[test]
fn dxt_surfaces_only_in_system_memory_and_whole_blocks() {
    in_own_process(
        concat!(
            module_path!(),
            "::dxt_surfaces_only_in_system_memory_and_whole_blocks"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            for (fourcc, block) in [(b"DXT1", 8u32), (b"DXT3", 16), (b"DXT5", 16)] {
                for (w, h) in [(1, 1), (4, 4), (8, 4), (4, 8), (8, 8), (2, 4), (4, 6)] {
                    let whole = w % 4 == 0 && h % 4 == 0;
                    for caps in [TEXTURE | VIDEOMEMORY, TEXTURE, TEXTURE | SYSTEMMEMORY] {
                        let want = if caps & SYSTEMMEMORY != 0 && whole {
                            DD::OK
                        } else {
                            DD::ERR_INVALIDPARAMS
                        };
                        let hr = create(ctx, dd, fourcc, caps, w, h);
                        let name = String::from_utf8_lossy(fourcc);
                        assert_eq!(hr, want, "{name} {w}x{h} caps {caps:#x}");
                        if hr != DD::OK {
                            continue;
                        }
                        let s = ctx.memory.read::<u32>(OUT);
                        if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, DESC, 108) {
                            m.fill(0);
                        }
                        ctx.memory.write::<u32>(DESC, 108);
                        assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
                        let flags = ctx.memory.read::<u32>(DESC + 4);
                        assert_eq!(flags & (DDSD_LINEARSIZE | DDSD_PITCH), DDSD_LINEARSIZE);
                        assert_eq!(ctx.memory.read::<u32>(DESC + 16), w / 4 * (h / 4) * block);
                        IDirectDrawSurface::Release(ctx, s);
                    }
                }
            }
        },
    );
}
