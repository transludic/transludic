//! QueryInterface for IDirectDraw2/7 and IDirectDrawSurface2/3/7 in d3d6, plus GetDDInterface.

use super::*;
use crate::test_util::{context, in_own_process};

const IID_BUF: u32 = 0x2000;
const OUT: u32 = 0x2020;
const DESC: u32 = 0x2100;

fn write_iid(ctx: &mut Context, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("unknown IID {name}"));
    ctx.memory.write::<[u8; 16]>(IID_BUF, g);
}

#[test]
fn qi_ddraw_and_surface_versions() {
    in_own_process(
        concat!(module_path!(), "::qi_ddraw_and_surface_versions"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x10000);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDraw4::VTABLE = 0x8104;
                IDirectDrawSurface4::VTABLE = 0x8108;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd1, 0);

            // QueryInterface for IDirectDraw2, IDirectDraw4, IDirectDraw7 gives distinct pointers
            // each with refcount 1.
            write_iid(ctx, "IID_IDirectDraw2");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT), DD_OK);
            let dd2 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd2, 0);
            assert_ne!(dd2, dd1);

            write_iid(ctx, "IID_IDirectDraw4");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT), DD_OK);
            let dd4 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd4, 0);
            assert_ne!(dd4, dd2);

            write_iid(ctx, "IID_IDirectDraw7");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT), DD_OK);
            let dd7 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd7, 0);
            assert_ne!(dd7, dd4);
            assert_ne!(dd7, dd2);

            // NULL riid returns DDERR_INVALIDPARAMS and clears out.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirectDraw::QueryInterface(ctx, dd1, 0, OUT),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            // Create a surface via IDirectDraw and QI Surface2, Surface3, Surface7.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, DDSD_WIDTH | DDSD_HEIGHT);
            ctx.memory.write::<u32>(DESC + 8, 16);
            ctx.memory.write::<u32>(DESC + 12, 16);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
            let s1 = ctx.memory.read::<u32>(OUT);

            for name in [
                "IID_IDirectDrawSurface2",
                "IID_IDirectDrawSurface3",
                "IID_IDirectDrawSurface7",
            ] {
                write_iid(ctx, name);
                assert_eq!(
                    IDirectDrawSurface4::QueryInterface(ctx, s1, IID_BUF, OUT),
                    DD_OK
                );
                let s = ctx.memory.read::<u32>(OUT);
                assert_eq!(s, s1);
                IDirectDrawSurface4::Release(ctx, s);
            }

            // GetDDInterface returns the creation interface (dd1) and rejects NULL out.
            assert_eq!(
                IDirectDrawSurface4::GetDDInterface(ctx, s1, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(IDirectDrawSurface4::GetDDInterface(ctx, s1, OUT), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), dd1);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 1);

            // Release all interfaces cleanly.
            assert_eq!(IDirectDrawSurface4::Release(ctx, s1), 0);
            assert_eq!(IDirectDraw4::Release(ctx, dd7), 0);
            assert_eq!(IDirectDraw4::Release(ctx, dd4), 0);
            assert_eq!(IDirectDraw4::Release(ctx, dd2), 0);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}
