//! SetLOD/GetLOD, AddDirtyRect + D3DLOCK_NO_DIRTY_UPDATE/READONLY, EvictManagedResources,
//! UpdateTexture dirty-region tracking, and lockable RT CPU->GPU StretchRect sync.

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const RECT: u32 = 0x5040;
const LOCKED: u32 = 0x5060;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DCubeTexture9::VTABLE = ret;
        IDirect3DVolumeTexture9::VTABLE = ret;
        IDirect3DVolume9::VTABLE = ret;
    }
    ctx
}

fn device(ctx: &mut Context) -> (u32, u32) {
    let d3d = Direct3DCreate9(ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(PP, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x100, 0x40, PP, OUT),
        S_OK
    );
    (d3d, ctx.memory.read::<u32>(OUT))
}

#[test]
fn set_lod_add_dirty_rect_update_texture_and_lockable_rt_stretch() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_lod_add_dirty_rect_update_texture_and_lockable_rt_stretch"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            // 1. SetLOD/GetLOD on managed (clamped to levels - 1) vs default (always 0).
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT,
                    0
                ),
                S_OK
            );
            let managed = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DTexture9::GetLOD(ctx, managed), 0);
            assert_eq!(IDirect3DTexture9::SetLOD(ctx, managed, 1), 0);
            assert_eq!(IDirect3DTexture9::GetLOD(ctx, managed), 1);
            assert_eq!(IDirect3DTexture9::SetLOD(ctx, managed, 10), 1);
            assert_eq!(IDirect3DTexture9::GetLOD(ctx, managed), 2);

            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let def_tex = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DTexture9::SetLOD(ctx, def_tex, 2), 0);
            assert_eq!(IDirect3DTexture9::GetLOD(ctx, def_tex), 0);

            // 2. AddDirtyRect validation + D3DLOCK_NO_DIRTY_UPDATE + UpdateTexture dirty tracking.
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    8,
                    8,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    OUT,
                    0
                ),
                S_OK
            );
            let src = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    8,
                    8,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let dst = ctx.memory.read::<u32>(OUT);

            // Out-of-bounds AddDirtyRect returns D3DERR_INVALIDCALL.
            ctx.memory.write::<[i32; 4]>(RECT, [0, 0, 9, 8]);
            assert_eq!(
                IDirect3DTexture9::AddDirtyRect(ctx, src, RECT),
                D3DERR_INVALIDCALL
            );
            ctx.memory.write::<[i32; 4]>(RECT, [4, 0, 4, 8]);
            assert_eq!(
                IDirect3DTexture9::AddDirtyRect(ctx, src, RECT),
                D3DERR_INVALIDCALL
            );

            // Newly created SYSTEMMEM texture starts dirty, so even NO_DIRTY_UPDATE uploads on first UpdateTexture.
            assert_eq!(
                IDirect3DTexture9::LockRect(ctx, src, 0, LOCKED, 0, D3DLOCK_NO_DIRTY_UPDATE),
                S_OK
            );
            let bits = ctx.memory.read::<u32>(LOCKED + 4);
            ctx.memory.write::<u32>(bits, 0x1122_3344);
            assert_eq!(IDirect3DTexture9::UnlockRect(ctx, src, 0), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            let dst_surf = level(dst, 0, 0).unwrap();
            let dst_data = lock().objects[&dst_surf].data;
            assert_eq!(ctx.memory.read::<u32>(dst_data), 0x1122_3344);

            // Now src is clean; locking with NO_DIRTY_UPDATE does not mark it dirty.
            assert_eq!(
                IDirect3DTexture9::LockRect(ctx, src, 0, LOCKED, 0, D3DLOCK_NO_DIRTY_UPDATE),
                S_OK
            );
            let bits = ctx.memory.read::<u32>(LOCKED + 4);
            ctx.memory.write::<u32>(bits, 0x5566_7788);
            ctx.memory.write::<u32>(bits + 4, 0x99aa_bbcc);
            assert_eq!(IDirect3DTexture9::UnlockRect(ctx, src, 0), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert_eq!(ctx.memory.read::<u32>(dst_data), 0x1122_3344);

            // Partial AddDirtyRect copies only [1, 0, 2, 1], leaving pixel (0, 0) untouched.
            ctx.memory.write::<[i32; 4]>(RECT, [1, 0, 2, 1]);
            assert_eq!(IDirect3DTexture9::AddDirtyRect(ctx, src, RECT), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert_eq!(ctx.memory.read::<u32>(dst_data), 0x1122_3344);
            assert_eq!(ctx.memory.read::<u32>(dst_data + 4), 0x99aa_bbcc);

            // EvictManagedResources marks managed texture levels dirty again.
            let m0 = level(managed, 0, 0).unwrap();
            lock().objects.get_mut(&m0).unwrap().dirty = false;
            assert_eq!(IDirect3DDevice9::EvictManagedResources(ctx, dev), S_OK);
            assert!(lock().objects[&m0].dirty);

            // 3. Locking a lockable render target for write marks it dirty for GPU upload.
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    1, // Lockable = TRUE
                    OUT,
                    0
                ),
                S_OK
            );
            let rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DSurface9::LockRect(ctx, rt, LOCKED, 0, 0), S_OK);
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, rt), S_OK);
            assert!(lock().objects[&rt].dirty);
        },
    );
}

/// A partial UpdateSurface into a surface StretchRect wrote: the texels outside the copied
/// rectangle keep StretchRect's colour, between offscreen plain surfaces and between render
/// targets.
#[test]
fn update_surface_part_of_a_stretched_surface() {
    const RED: u32 = 0xffff_0000;
    const GREEN: u32 = 0xff00_ff00;
    const SIZE: u32 = 4;
    fn plain(ctx: &mut Context, dev: u32, pool: u32) -> u32 {
        let format = D3DFMT_A8R8G8B8;
        assert_eq!(
            IDirect3DDevice9::CreateOffscreenPlainSurface(
                ctx, dev, SIZE, SIZE, format, pool, OUT, 0
            ),
            S_OK
        );
        ctx.memory.read(OUT)
    }
    fn target(ctx: &mut Context, dev: u32) -> u32 {
        let format = D3DFMT_A8R8G8B8;
        assert_eq!(
            IDirect3DDevice9::CreateRenderTarget(ctx, dev, SIZE, SIZE, format, 0, 0, 0, OUT, 0),
            S_OK
        );
        ctx.memory.read(OUT)
    }
    in_own_process(
        concat!(
            module_path!(),
            "::update_surface_part_of_a_stretched_surface"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let gl = match crate::opengl32::egl::create() {
                Ok(_) => true,
                Err(e) => {
                    eprintln!("no EGL context, colours not checked: {e}");
                    false
                }
            };
            let (_d3d, dev) = device(ctx);

            let green = plain(ctx, dev, D3DPOOL_SYSTEMMEM);
            assert_eq!(IDirect3DSurface9::LockRect(ctx, green, LOCKED, 0, 0), S_OK);
            let [pitch, bits] = ctx.memory.read::<[u32; 2]>(LOCKED);
            for y in 0..SIZE {
                for x in 0..SIZE {
                    ctx.memory.write(bits + y * pitch + x * 4, GREEN);
                }
            }
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, green), S_OK);

            for targets in [false, true] {
                let [src, dst] = std::array::from_fn(|_| {
                    if targets {
                        target(ctx, dev)
                    } else {
                        plain(ctx, dev, D3DPOOL_DEFAULT)
                    }
                });
                assert_eq!(IDirect3DDevice9::ColorFill(ctx, dev, src, 0, RED), S_OK);
                assert_eq!(
                    IDirect3DDevice9::StretchRect(ctx, dev, src, 0, dst, 0, 0),
                    S_OK
                );
                assert!(
                    lock().objects[&dst].gl_written,
                    "StretchRect's colour is in GL"
                );

                ctx.memory.write::<[i32; 4]>(RECT, [0, 0, 1, 1]);
                ctx.memory.write::<[i32; 2]>(RECT + 16, [1, 1]);
                assert_eq!(
                    IDirect3DDevice9::UpdateSurface(ctx, dev, green, RECT, dst, RECT + 16),
                    S_OK
                );

                let shown = if targets {
                    let copy = plain(ctx, dev, D3DPOOL_SYSTEMMEM);
                    assert_eq!(
                        IDirect3DDevice9::GetRenderTargetData(ctx, dev, dst, copy),
                        S_OK
                    );
                    copy
                } else {
                    dst
                };
                assert_eq!(
                    IDirect3DSurface9::LockRect(ctx, shown, LOCKED, 0, D3DLOCK_READONLY),
                    S_OK
                );
                let [pitch, bits] = ctx.memory.read::<[u32; 2]>(LOCKED);
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let want = if (x, y) == (1, 1) { GREEN } else { RED };
                        let got = ctx.memory.read::<u32>(bits + y * pitch + x * 4);
                        assert!(
                            !gl || got == want,
                            "render targets {targets}: ({x}, {y}) is {got:#x}, not {want:#x}"
                        );
                    }
                }
                assert_eq!(IDirect3DSurface9::UnlockRect(ctx, shown), S_OK);
            }
        },
    );
}
