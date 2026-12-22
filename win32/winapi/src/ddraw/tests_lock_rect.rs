//! Lock with an invalid rectangle, ported from Wine's dlls/ddraw/tests/ddraw7.c test_lock_rect
//! (13346-13372, 13451-13469) and ddraw4.c (13121-13123): Windows locks a version-7
//! system-memory or managed texture whatever the rectangle (todo_wine: Wine refuses it); every
//! other surface, and a version-4 texture, is DDERR_INVALIDPARAMS with lpSurface cleared.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const IID: u32 = 0x2000;
const DESC: u32 = 0x2100; // 124 bytes
const RECT_AT: u32 = 0x2200;
const NORMAL: u32 = 0x8;
const TEXTURE: u32 = 0x1000;
const SYSTEMMEMORY: u32 = 0x800;
const OFFSCREENPLAIN: u32 = 0x40;
const TEXTUREMANAGE: u32 = 0x10;

/// Wine's invalid[] (the surface there is 128x128; 32x32 fits the test heap, so the
/// rectangles are scaled by a quarter).
const INVALID: [[i32; 4]; 10] = [
    [17, 15, 15, 17], // left > right
    [15, 17, 17, 15], // top > bottom
    [-2, 15, 0, 17],  // left < surface
    [15, -2, 17, 0],  // top < surface
    [-4, 15, -2, 17], // right < surface
    [15, -4, 17, -2], // bottom < surface
    [15, 15, 34, 17], // right > surface
    [15, 15, 17, 34], // bottom > surface
    [34, 15, 36, 17], // left > surface
    [15, 34, 17, 36], // top > surface
];

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn clear(ctx: &mut Context, at: u32, len: u32, byte: u8) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(byte);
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

/// A 32x32 surface description with `caps` and `caps2` at DESC.
fn desc(ctx: &mut Context, caps: u32, caps2: u32) {
    clear(ctx, DESC, 124, 0);
    wr(ctx, DESC, 124);
    wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4); // CAPS | HEIGHT | WIDTH
    wr(ctx, DESC + 8, 32);
    wr(ctx, DESC + 12, 32);
    wr(ctx, DESC + 104, caps);
    wr(ctx, DESC + 108, caps2);
}

/// Each invalid rectangle through `lock`: `expected`, and when it fails, lpSurface cleared
/// (Wine: memset(&locked_desc, 1) first; ok(!locked_desc.lpSurface)).
fn check(
    ctx: &mut Context,
    name: &str,
    expected: DD,
    mut lock: impl FnMut(&mut Context) -> DD,
    mut unlock: impl FnMut(&mut Context) -> DD,
) {
    for r in INVALID {
        for (i, v) in r.into_iter().enumerate() {
            wr(ctx, RECT_AT + 4 * i as u32, v as u32);
        }
        clear(ctx, DESC, 124, 1);
        wr(ctx, DESC, 124);
        let hr = lock(ctx);
        assert_eq!(hr, expected, "{name}, rect {r:?}");
        if hr == DD::OK {
            assert_eq!(unlock(ctx), DD::OK, "{name}, rect {r:?}");
        } else {
            assert_eq!(rd(ctx, DESC + 36), 0, "lpSurface, {name}, rect {r:?}");
        }
    }
}

/// ddraw7.c:13460 for "sysmem texture" and "managed texture" (DD_OK) and "sysmem
/// offscreenplain" (DDERR_INVALIDPARAMS).
#[test]
fn v7_sysmem_and_managed_textures_take_any_rect() {
    in_own_process(
        concat!(
            module_path!(),
            "::v7_sysmem_and_managed_textures_take_any_rect"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            guid(ctx, IID, "IID_IDirectDraw7");
            assert_eq!(DirectDrawCreateEx(ctx, 0, OUT, IID, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw7::SetCooperativeLevel(ctx, dd, HWND, NORMAL),
                DD::OK
            );
            for (name, caps, caps2, expected) in [
                ("sysmem texture", TEXTURE | SYSTEMMEMORY, 0, DD::OK),
                ("managed texture", TEXTURE, TEXTUREMANAGE, DD::OK),
                (
                    "sysmem offscreenplain",
                    OFFSCREENPLAIN | SYSTEMMEMORY,
                    0,
                    DD::ERR_INVALIDPARAMS,
                ),
            ] {
                desc(ctx, caps, caps2);
                assert_eq!(
                    IDirectDraw7::CreateSurface(ctx, dd, DESC, OUT, 0),
                    DD::OK,
                    "{name}"
                );
                let s = rd(ctx, OUT);
                check(
                    ctx,
                    name,
                    expected,
                    |ctx| IDirectDrawSurface7::Lock(ctx, s, RECT_AT, DESC, 0, 0),
                    |ctx| IDirectDrawSurface7::Unlock(ctx, s, 0),
                );
                assert_eq!(IDirectDrawSurface7::Release(ctx, s), 0, "{name}");
            }
        },
    );
}

/// ddraw4.c:13121 test_lock_rect: through IDirectDraw4 a system-memory texture refuses them.
#[test]
fn v4_sysmem_texture_refuses_an_invalid_rect() {
    in_own_process(
        concat!(
            module_path!(),
            "::v4_sysmem_texture_refuses_an_invalid_rect"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd1 = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDraw4");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID, OUT), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw4::SetCooperativeLevel(ctx, dd, HWND, NORMAL),
                DD::OK
            );
            desc(ctx, TEXTURE | SYSTEMMEMORY, 0);
            assert_eq!(IDirectDraw4::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s = rd(ctx, OUT);
            check(
                ctx,
                "v4 sysmem texture",
                DD::ERR_INVALIDPARAMS,
                |ctx| IDirectDrawSurface4::Lock(ctx, s, RECT_AT, DESC, 0, 0),
                |ctx| IDirectDrawSurface4::Unlock(ctx, s, 0),
            );
        },
    );
}
