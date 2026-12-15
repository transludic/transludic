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
    setup_sized(0x2_0000, 0x1_0000)
}

/// `size` bytes of guest memory, the heap `heap` bytes of it from 0x9000.
fn setup_sized(size: usize, heap: u32) -> Context {
    let ctx = context_of(size);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, heap);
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

/// A DXTn level's rows are rows of 4x4 blocks: Lock's pointer for a rect is (top / 4) x pitch +
/// (left / 4) x block bytes, with pitch = blocks across x block bytes, and its pixels take
/// pitch x blocks down bytes, which GetSurfaceDesc and Lock report as dwLinearSize. Expected
/// values: Wine's dlls/wined3d/utils.c wined3d_format_calculate_pitch (row_pitch, slice_pitch)
/// and its block-format map offset; ddraw_texture_init reports the slice pitch per level.
/// A 1024x1024 DXT1 level used to allocate its linear size x height bytes (512 MiB), a 2048x2048
/// DXT5 one panicked in Heap::alloc.
#[test]
fn dxt_pitch_and_size_are_blocks() {
    in_own_process(
        concat!(module_path!(), "::dxt_pitch_and_size_are_blocks"),
        || {
            const RECT: u32 = 0x2200;
            const CAPS: u32 = 0x2220;
            let mut ctx = setup_sized(0xc0_0000, 0xbf_0000);
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            let rect = |ctx: &mut Context, l: u32, t: u32, r: u32, b: u32| {
                for (i, v) in [l, t, r, b].into_iter().enumerate() {
                    ctx.memory.write::<u32>(RECT + 4 * i as u32, v);
                }
            };
            // (FourCC, size, Wine's pitch, Wine's linear size).
            for (fourcc, size, pitch, linear) in [
                (b"DXT1", 1024u32, 2048u32, 524_288u32),
                (b"DXT5", 1024, 4096, 1_048_576),
                (b"DXT1", 2048, 4096, 2_097_152),
                (b"DXT5", 2048, 8192, 4_194_304),
            ] {
                let name = String::from_utf8_lossy(fourcc);
                let block = if fourcc == b"DXT1" { 8 } else { 16 };
                assert_eq!(
                    create(ctx, dd, fourcc, TEXTURE | SYSTEMMEMORY, size, size),
                    DD::OK,
                    "{name} {size}"
                );
                let s = ctx.memory.read::<u32>(OUT);
                ctx.memory.write::<u32>(DESC, 108);
                assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 1, 0), DD::OK);
                let base = ctx.memory.read::<u32>(DESC + 36);
                assert_eq!(
                    ctx.memory.read::<u32>(DESC + 16),
                    linear,
                    "{name} {size} linear"
                );
                // The last block is in guest memory (the whole level fits the 12 MiB here).
                assert!(base.checked_add(linear).is_some_and(|end| end <= 0xc0_0000));
                assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
                rect(ctx, 8, 4, 16, 12);
                ctx.memory.write::<u32>(DESC, 108);
                assert_eq!(IDirectDrawSurface::Lock(ctx, s, RECT, DESC, 1, 0), DD::OK);
                let at = ctx.memory.read::<u32>(DESC + 36);
                assert_eq!(
                    at.wrapping_sub(base),
                    pitch + 2 * block,
                    "{name} {size} rect"
                );
                assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
                // No GDI view of blocks (Wine: wined3d_texture_get_dc -> DDERR_CANTCREATEDC).
                assert_eq!(
                    IDirectDrawSurface::GetDC(ctx, s, OUT),
                    DD::ERR_CANTCREATEDC,
                    "{name} GetDC"
                );
                IDirectDrawSurface::Release(ctx, s);
            }
            // A mip chain: each level its own blocks (1024, 512, 256: 2048 x 256, 1024 x 128,
            // 512 x 64 bytes).
            if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, DESC, 108) {
                m.fill(0);
            }
            let put = |ctx: &mut Context, off: u32, v: u32| ctx.memory.write::<u32>(DESC + off, v);
            put(ctx, 0, 108);
            put(ctx, 4, 0x1 | 0x2 | 0x4 | 0x1000 | 0x20000); // + MIPMAPCOUNT
            put(ctx, 8, 1024);
            put(ctx, 12, 1024);
            put(ctx, 24, 3);
            put(ctx, 72, 32);
            put(ctx, 76, 0x4);
            put(ctx, 80, u32::from_le_bytes(*b"DXT1"));
            put(ctx, 104, TEXTURE | SYSTEMMEMORY | 0x40_0000 | 0x8); // MIPMAP | COMPLEX
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let mut level = ctx.memory.read::<u32>(OUT);
            for (j, (pitch, linear)) in [(2048u32, 524_288u32), (1024, 131_072), (512, 32_768)]
                .into_iter()
                .enumerate()
            {
                if j > 0 {
                    ctx.memory.write::<u32>(CAPS, TEXTURE | 0x40_0000);
                    assert_eq!(
                        IDirectDrawSurface::GetAttachedSurface(ctx, level, CAPS, OUT),
                        DD::OK
                    );
                    level = ctx.memory.read::<u32>(OUT);
                }
                ctx.memory.write::<u32>(DESC, 108);
                assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, level, DESC), DD::OK);
                assert_eq!(ctx.memory.read::<u32>(DESC + 16), linear, "level {j}");
                assert_eq!(IDirectDrawSurface::Lock(ctx, level, 0, DESC, 1, 0), DD::OK);
                let base = ctx.memory.read::<u32>(DESC + 36);
                assert_eq!(IDirectDrawSurface::Unlock(ctx, level, 0), DD::OK);
                rect(ctx, 4, 4, 8, 8);
                ctx.memory.write::<u32>(DESC, 108);
                assert_eq!(
                    IDirectDrawSurface::Lock(ctx, level, RECT, DESC, 1, 0),
                    DD::OK
                );
                let at = ctx.memory.read::<u32>(DESC + 36);
                assert_eq!(at.wrapping_sub(base), pitch + 8, "level {j} rect");
                assert_eq!(IDirectDrawSurface::Unlock(ctx, level, 0), DD::OK);
            }
        },
    );
}
