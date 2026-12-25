//! C29: sampling a D3DPOOL_SYSTEMMEM texture must not re-upload unchanged levels on every bind
//! while still preserving Object::dirty for UpdateTexture.

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const LOCKED: u32 = 0x5020;
const VERTS: u32 = 0x6000;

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
        IDirect3DVertexDeclaration9::VTABLE = ret;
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

fn draw_tri(ctx: &mut Context, dev: u32) {
    // D3DFVF_XYZRHW | D3DFVF_TEX1 = 0x004 | 0x100 = 0x104, stride = 24 bytes.
    let verts: [[f32; 6]; 3] = [
        [0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        [32.0, 0.0, 0.0, 1.0, 1.0, 0.0],
        [0.0, 32.0, 0.0, 1.0, 0.0, 1.0],
    ];
    for (i, v) in verts.iter().enumerate() {
        ctx.memory.write(VERTS + (i as u32) * 24, *v);
    }
    assert_eq!(IDirect3DDevice9::SetFVF(ctx, dev, 0x104), S_OK);
    assert_eq!(
        IDirect3DDevice9::DrawPrimitiveUP(ctx, dev, 4, 1, VERTS, 24),
        S_OK
    );
}

#[test]
fn sysmem_texture_skips_redundant_uploads_and_keeps_dirty() {
    in_own_process(
        concat!(
            module_path!(),
            "::sysmem_texture_skips_redundant_uploads_and_keeps_dirty"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);
            glbackend::test_enable_stats();

            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    4,
                    4,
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
            assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, src, 0, OUT), S_OK);
            let surf = ctx.memory.read::<u32>(OUT);

            assert_eq!(IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, 0), S_OK);
            let [_pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
            ctx.memory.write::<u32>(bits, 0xff11_2233);
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, surf), S_OK);

            // Bind and draw 3 times without modifying guest memory.
            assert_eq!(IDirect3DDevice9::SetTexture(ctx, dev, 0, src), S_OK);
            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            draw_tri(ctx, dev);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);

            // Must have uploaded only once (not 3 times) and kept dirty=true for UpdateTexture.
            // R34: only skip upload-count checks when there is no GL backend; with GL active,
            // require exact counts (failing if uploads == 0).
            let has_gl = glbackend::test_has_gl();
            if has_gl {
                assert_eq!(
                    glbackend::test_tex_uploads(src),
                    1,
                    "unchanged sysmem texture must upload exactly once"
                );
            }
            assert!(
                lock().objects.get(&surf).unwrap().dirty,
                "direct sampling must not clear UpdateTexture dirty flag"
            );

            // Read-only lock must not trigger re-upload.
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, D3DLOCK_READONLY),
                S_OK
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, surf), S_OK);
            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
            if has_gl {
                assert_eq!(glbackend::test_tex_uploads(src), 1);
            }

            // UpdateTexture clears dirty; subsequent D3DLOCK_NO_DIRTY_UPDATE write leaves
            // dirty=false for UpdateTexture yet still uploads once when drawn.
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    4,
                    4,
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
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert!(!lock().objects.get(&surf).unwrap().dirty);

            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, D3DLOCK_NO_DIRTY_UPDATE),
                S_OK
            );
            let [_pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
            ctx.memory.write::<u32>(bits, 0xff44_5566);
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, surf), S_OK);
            assert!(!lock().objects.get(&surf).unwrap().dirty);

            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
            if has_gl {
                assert_eq!(glbackend::test_tex_uploads(src), 2);
            }
            assert!(!lock().objects.get(&surf).unwrap().dirty);

            // GetRenderTargetData writing into a SYSTEMMEM surface must also bump data_gen so
            // subsequent sampling uploads the updated pixels.
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev,
                    4,
                    4,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let rt = ctx.memory.read::<u32>(OUT);
            let gen_before = lock().objects.get(&surf).unwrap().data_gen;
            assert_eq!(
                IDirect3DDevice9::GetRenderTargetData(ctx, dev, rt, surf),
                S_OK
            );
            let gen_after = lock().objects.get(&surf).unwrap().data_gen;
            assert_ne!(
                gen_after, gen_before,
                "GetRenderTargetData must bump dest surface data_gen"
            );
            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
            if has_gl {
                assert_eq!(glbackend::test_tex_uploads(src), 3);
            }
        },
    );
}

#[test]
fn sysmem_needs_upload_tracks_generations_per_level() {
    let mut uploaded = Vec::new();
    assert!(sysmem_needs_upload(&mut uploaded, 0, 1));
    assert!(!sysmem_needs_upload(&mut uploaded, 0, 1));
    assert!(sysmem_needs_upload(&mut uploaded, 2, 1));
    assert!(!sysmem_needs_upload(&mut uploaded, 2, 1));
    assert!(sysmem_needs_upload(&mut uploaded, 0, 2));
    assert!(!sysmem_needs_upload(&mut uploaded, 0, 2));
    // Wraparound via bump_data_gen skips 0 so uploaded_gen never confuses it with un-uploaded.
    let mut o = Object {
        data_gen: u32::MAX,
        ..Default::default()
    };
    bump_data_gen(&mut o);
    assert_eq!(o.data_gen, 1);
}

#[test]
fn get_render_target_data_then_update_texture_copies_each_round() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_render_target_data_then_update_texture_copies_each_round"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);
            glbackend::test_enable_stats();
            let has_gl = glbackend::test_has_gl();
            assert_eq!(
                IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT);

            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev,
                    4,
                    4,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    4,
                    4,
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
            assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, src, 0, OUT), S_OK);
            let src_surf = ctx.memory.read::<u32>(OUT);

            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    4,
                    4,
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
            assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, dst, 0, OUT), S_OK);
            let dst_surf = ctx.memory.read::<u32>(OUT);

            // Also create a 64x64 sysmem readback surface to check what was drawn to `bb`.
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    ctx,
                    dev,
                    64,
                    64,
                    D3DFMT_X8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    OUT,
                    0
                ),
                S_OK
            );
            let bb_read = ctx.memory.read::<u32>(OUT);
            // Sample texture colour directly onto bb (D3DTSS_COLOROP=SELECTARG1, COLORARG1=TEXTURE).
            assert_eq!(
                IDirect3DDevice9::SetTextureStageState(ctx, dev, 0, 1, 2),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetTextureStageState(ctx, dev, 0, 2, 2),
                S_OK
            );

            // Round 1: clear RT to color 1, GetRenderTargetData -> UpdateTexture -> draw to bb.
            let c1 = 0xff11_2233u32;
            let c2 = 0xffaa_bbccu32;
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, rt), S_OK);
            assert_eq!(IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, c1, 1.0, 0), S_OK);
            assert_eq!(
                IDirect3DDevice9::GetRenderTargetData(ctx, dev, rt, src_surf),
                S_OK
            );
            assert!(
                lock().objects.get(&src_surf).unwrap().dirty,
                "GetRenderTargetData must mark dest surface dirty (round 1)"
            );
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert!(!lock().objects.get(&src_surf).unwrap().dirty);
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, bb), S_OK);
            assert_eq!(IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, 0, 1.0, 0), S_OK);
            assert_eq!(IDirect3DDevice9::SetTexture(ctx, dev, 0, dst), S_OK);
            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
            if has_gl {
                let (dst_addr, _) = object_data(ctx, dst_surf).unwrap();
                assert_eq!(ctx.memory.read::<u32>(dst_addr), c1);
                assert_eq!(glbackend::test_tex_uploads(dst), 1);
                assert_eq!(
                    IDirect3DDevice9::GetRenderTargetData(ctx, dev, bb, bb_read),
                    S_OK
                );
                let (bb_addr, _) = object_data(ctx, bb_read).unwrap();
                assert_eq!(
                    ctx.memory.read::<u32>(bb_addr + 4 * 64 * 4 + 4 * 4) & 0x00ff_ffff,
                    c1 & 0x00ff_ffff
                );
            }

            // Round 2: clear RT to color 2, GetRenderTargetData -> UpdateTexture -> draw to bb.
            // Without S3 (`mark_dirty`), src_surf stays clean so UpdateTexture skips copying c2.
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, rt), S_OK);
            assert_eq!(IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, c2, 1.0, 0), S_OK);
            assert_eq!(
                IDirect3DDevice9::GetRenderTargetData(ctx, dev, rt, src_surf),
                S_OK
            );
            assert!(
                lock().objects.get(&src_surf).unwrap().dirty,
                "GetRenderTargetData must mark dest surface dirty (round 2)"
            );
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert!(!lock().objects.get(&src_surf).unwrap().dirty);
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, bb), S_OK);
            assert_eq!(IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, 0, 1.0, 0), S_OK);
            assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
            draw_tri(ctx, dev);
            assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
            if has_gl {
                let (dst_addr, _) = object_data(ctx, dst_surf).unwrap();
                assert_eq!(
                    ctx.memory.read::<u32>(dst_addr),
                    c2,
                    "second GetRenderTargetData + UpdateTexture must copy the new colour"
                );
                assert_eq!(glbackend::test_tex_uploads(dst), 2);
                assert_eq!(
                    IDirect3DDevice9::GetRenderTargetData(ctx, dev, bb, bb_read),
                    S_OK
                );
                let (bb_addr, _) = object_data(ctx, bb_read).unwrap();
                assert_eq!(
                    ctx.memory.read::<u32>(bb_addr + 4 * 64 * 4 + 4 * 4) & 0x00ff_ffff,
                    c2 & 0x00ff_ffff,
                    "second round draw must render the updated colour"
                );
            }
        },
    );
}
