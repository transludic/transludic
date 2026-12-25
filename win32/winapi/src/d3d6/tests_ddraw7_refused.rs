//! C25: d3d6 does not implement IDirect3D7, so QueryInterface(IID_IDirectDraw7) on its
//! DirectDrawCreate object must refuse with E_NOINTERFACE and a faked! entry (as main did),
//! instead of handing out IDirectDraw7 without 3D support.
// Wine: dlls/ddraw/ddraw.c ddraw7_QueryInterface

use super::*;
use crate::test_util::{context, in_own_process};

const IID_BUF: u32 = 0x2000;
const OUT: u32 = 0x2020;

fn write_iid(ctx: &mut Context, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("unknown IID {name}"));
    ctx.memory.write::<[u8; 16]>(IID_BUF, g);
}

#[test]
fn d3d6_refuses_idirectdraw7_with_faked_entry() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d6_refuses_idirectdraw7_with_faked_entry"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x10000);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDraw4::VTABLE = 0x8104;
                IDirect3D3::VTABLE = 0x8108;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd1, 0);

            // Refuses IID_IDirectDraw7 with E_NOINTERFACE, clears out ptr, and records faked!.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            write_iid(ctx, "IID_IDirectDraw7");
            assert_eq!(
                IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, area, what, count)| *kind == "qi"
                        && *area == "ddraw"
                        && *count > 0
                        && what.contains("IDirectDraw7")),
                "expected faked::qi_refused entry for IID_IDirectDraw7"
            );

            // DirectX 6 interfaces (IDirectDraw4 + IDirect3D3) still succeed.
            write_iid(ctx, "IID_IDirectDraw4");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT), DD_OK);
            let dd4 = ctx.memory.read::<u32>(OUT);
            assert_ne!(dd4, 0);

            write_iid(ctx, "IID_IDirect3D3");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID_BUF, OUT), DD_OK);
            let d3d3 = ctx.memory.read::<u32>(OUT);
            assert_ne!(d3d3, 0);

            assert_eq!(IDirect3D3::Release(ctx, d3d3), 0);
            assert_eq!(IDirectDraw4::Release(ctx, dd4), 0);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}
