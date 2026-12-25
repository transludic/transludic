//! IDirect3D3::FindDevice only matches HAL and RGB devices (not MMX or Ramp).

use super::*;
use crate::ddraw::{DirectDrawCreate, IDirectDraw};
use crate::test_util::{context_with, in_own_process};

const IID: u32 = 0x2000;
const OUT: u32 = 0x2020;
const FDS: u32 = 0x2100;
const FDR: u32 = 0x2200;

fn write_guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("unknown IID {name}"));
    ctx.memory.write::<[u8; 16]>(at, g);
}

#[test]
fn d3d3_find_device_excludes_mmx_and_ramp() {
    in_own_process(
        concat!(module_path!(), "::d3d3_find_device_excludes_mmx_and_ramp"),
        || {
            let mut ctx = context_with(0x40000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);
            for (i, n) in IDirect3D3::EXPORTS.iter().enumerate() {
                crate::kernel32::register_export("d3dim", n, 0x400 + i as u32);
            }
            unsafe {
                IDirectDraw::VTABLE = crate::test_util::RET;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0) as u32, 0);
            let dd = ctx.memory.read::<u32>(OUT);
            write_guid(ctx, IID, "IID_IDirect3D3");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT) as u32, 0);
            let d3d3 = ctx.memory.read::<u32>(OUT);

            let find_by_guid = |ctx: &mut Context, name: &str| -> u32 {
                // D3DFINDDEVICESEARCH: dwSize(92), dwFlags(D3DFDS_GUID = 2), guid at +16
                ctx.memory[FDS..][..92].fill(0);
                ctx.memory.write::<u32>(FDS, 92);
                ctx.memory.write::<u32>(FDS + 4, 2);
                write_guid(ctx, FDS + 16, name);
                // D3DFINDDEVICERESULT: dwSize = 4 + 16 + 2 * 252 = 524
                ctx.memory[FDR..][..524].fill(0);
                ctx.memory.write::<u32>(FDR, 524);
                IDirect3D3::FindDevice(ctx, d3d3, FDS, FDR)
            };

            assert_eq!(find_by_guid(ctx, "IID_IDirect3DHALDevice"), D3D_OK);
            assert_eq!(find_by_guid(ctx, "IID_IDirect3DRGBDevice"), D3D_OK);
            assert_ne!(find_by_guid(ctx, "IID_IDirect3DMMXDevice"), D3D_OK);
            assert_ne!(find_by_guid(ctx, "IID_IDirect3DRampDevice"), D3D_OK);
        },
    );
}
