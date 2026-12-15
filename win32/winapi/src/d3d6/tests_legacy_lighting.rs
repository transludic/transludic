//! IDirect3D3::CreateDevice makes a device that lights as DirectDraw before 7 (Wine:
//! dlls/ddraw/main.c DDRAW_Create sets WINED3D_LEGACY_FFP_LIGHTING; d3d6's DirectDraw has no
//! DirectDrawCreateEx), whatever a d3d9 device left (review of ddwl-fixes round 2).

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;

#[test]
fn d3d6_device_sets_legacy_lighting() {
    in_own_process(
        concat!(module_path!(), "::d3d6_device_sets_legacy_lighting"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            unsafe {
                IDirectDrawSurface4::VTABLE = 0x8300;
                IDirect3DDevice3::VTABLE = 0x8400;
            }
            let ctx = &mut ctx;
            ctx.memory[DESC..][..124].fill(0);
            ctx.memory
                .write::<[u32; 4]>(DESC, [124, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT, 64, 64]);
            ctx.memory
                .write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN | DDSCAPS_3DDEVICE);
            let rt = create_surface(ctx, DESC).expect("CreateSurface");
            d3d9::lock().legacy_lighting = false;
            assert_eq!(IDirect3D3::CreateDevice(ctx, 0, 0, rt, OUT, 0), DD_OK);
            assert!(d3d9::lock().legacy_lighting);
        },
    );
}
