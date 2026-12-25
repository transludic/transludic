//! C28: writing to a lockable depth-stencil surface (D16_LOCKABLE/D32F_LOCKABLE) whose CPU
//! bytes are not uploaded to the GPU must report a faked! entry rather than silently discarding
//! the write.

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const LOCKED: u32 = 0x5020;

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

fn has_depth_upload_faked() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, what, count)| {
            *area == "d3d9" && *count > 0 && what.contains("lockable depth")
        })
}

#[test]
fn lockable_depth_write_reports_faked() {
    in_own_process(
        concat!(module_path!(), "::lockable_depth_write_reports_faked"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            assert_eq!(
                IDirect3DDevice9::CreateDepthStencilSurface(
                    ctx,
                    dev,
                    16,
                    16,
                    format::fmt::D16_LOCKABLE,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let ds = ctx.memory.read::<u32>(OUT);

            // Read-only lock must not report a faked upload.
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, ds, LOCKED, 0, D3DLOCK_READONLY),
                S_OK
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, ds), S_OK);
            assert!(!has_depth_upload_faked());

            // Writable lock + binding as depth-stencil surface must report faked! instead of
            // silently discarding the CPU write.
            assert_eq!(IDirect3DSurface9::LockRect(ctx, ds, LOCKED, 0, 0), S_OK);
            let [_pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
            ctx.memory.write::<u16>(bits, 0x7fff);
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, ds), S_OK);
            assert_eq!(IDirect3DDevice9::SetDepthStencilSurface(ctx, dev, ds), S_OK);
            assert_eq!(
                IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, 0, 1.0f32, 0),
                S_OK
            );

            assert!(
                has_depth_upload_faked(),
                "expected faked! report when writing to a lockable depth surface"
            );
        },
    );
}
