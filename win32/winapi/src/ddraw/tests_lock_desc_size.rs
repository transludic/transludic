//! IDirectDrawSurface (v1-3) Lock with a DDSURFACEDESC2-sized description fills all 124 bytes
//! (issue 1454), ported from Wine's dlls/ddraw/tests/ddraw1.c test_surface_desc_size (Lock
//! part): dwTextureStage reads 0 for dwSize 124 and is untouched for dwSize 108; dwSize and the
//! byte after the structure are kept.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // up to 125 bytes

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

/// ddraw1.c:12639 (there 128x128; 32x32 fits the test heap): offscreenplain, Lock through IDirectDrawSurface with dwSize 108
/// and 124.
#[test]
fn v1_lock_fills_a_desc2_sized_description() {
    in_own_process(
        concat!(module_path!(), "::v1_lock_fills_a_desc2_sized_description"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4); // CAPS | HEIGHT | WIDTH
            wr(ctx, DESC + 8, 32);
            wr(ctx, DESC + 12, 32);
            wr(ctx, DESC + 104, 0x40); // DDSCAPS_OFFSCREENPLAIN
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s = rd(ctx, OUT);
            for (size, stage) in [(108u32, 0xdead_beefu32), (124, 0)] {
                clear(ctx, DESC, 128);
                wr(ctx, DESC, size);
                wr(ctx, DESC + 120, 0xdead_beef); // dwTextureStage
                ctx.memory.write::<u8>(DESC + 124, 0xef);
                assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0, 0), DD::OK);
                assert_eq!(rd(ctx, DESC), size, "dwSize kept");
                assert_eq!(ctx.memory.read::<u8>(DESC + 124), 0xef, "size {size}");
                assert_eq!(rd(ctx, DESC + 8), 32, "height, size {size}");
                assert_eq!(rd(ctx, DESC + 12), 32, "width, size {size}");
                assert_eq!(rd(ctx, DESC + 120), stage, "texture stage, size {size}");
                assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
            }
        },
    );
}

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
}

/// ddraw7.c test_surface_desc_size, Lock part (lines 15104, 15130, 15156): a version-7
/// system-memory texture accepts any dwSize (Wine: dlls/ddraw/surface.c
/// surface_validate_lock_desc), and the caller's dwSize stays as it was
/// (DD_STRUCT_COPY_BYSIZE_ restores it) through IDirectDrawSurface, IDirectDrawSurface3 and
/// IDirectDrawSurface7 alike; the byte after a DDSURFACEDESC2 is untouched.
#[test]
fn v7_sysmem_texture_lock_keeps_an_odd_dwsize() {
    in_own_process(
        concat!(
            module_path!(),
            "::v7_sysmem_texture_lock_keeps_an_odd_dwsize"
        ),
        || {
            const IID: u32 = 0x2000;
            let mut ctx = setup();
            let ctx = &mut ctx;
            guid(ctx, IID, "IID_IDirectDraw7");
            assert_eq!(DirectDrawCreateEx(ctx, 0, OUT, IID, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw7::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 124);
            wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4); // CAPS | HEIGHT | WIDTH
            wr(ctx, DESC + 8, 32);
            wr(ctx, DESC + 12, 32);
            wr(ctx, DESC + 104, 0x1000 | 0x800); // DDSCAPS_TEXTURE | DDSCAPS_SYSTEMMEMORY
            assert_eq!(IDirectDraw7::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s7 = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDrawSurface");
            assert_eq!(
                IDirectDrawSurface7::QueryInterface(ctx, s7, IID, OUT),
                DD::OK
            );
            let s1 = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDrawSurface3");
            assert_eq!(
                IDirectDrawSurface7::QueryInterface(ctx, s7, IID, OUT),
                DD::OK
            );
            let s3 = rd(ctx, OUT);
            for size in [0u32, 107, 109, 123, 125] {
                for which in 0..3 {
                    clear(ctx, DESC, 128);
                    wr(ctx, DESC, size);
                    ctx.memory.write::<u8>(DESC + 124, 0xef);
                    let (hr, unlock) = match which {
                        0 => (
                            IDirectDrawSurface::Lock(ctx, s1, 0, DESC, 0, 0),
                            IDirectDrawSurface::Unlock(ctx, s1, 0),
                        ),
                        1 => (
                            IDirectDrawSurface3::Lock(ctx, s3, 0, DESC, 0, 0),
                            IDirectDrawSurface3::Unlock(ctx, s3, 0),
                        ),
                        _ => (
                            IDirectDrawSurface7::Lock(ctx, s7, 0, DESC, 0, 0),
                            IDirectDrawSurface7::Unlock(ctx, s7, 0),
                        ),
                    };
                    assert_eq!(hr, DD::OK, "size {size}, iface {which}");
                    assert_eq!(unlock, DD::OK, "size {size}, iface {which}");
                    assert_eq!(rd(ctx, DESC), size, "dwSize kept, iface {which}");
                    assert_eq!(rd(ctx, DESC + 8), 32, "height, size {size}");
                    assert_eq!(rd(ctx, DESC + 12), 32, "width, size {size}");
                    assert_eq!(ctx.memory.read::<u8>(DESC + 124), 0xef, "size {size}");
                }
            }
        },
    );
}
