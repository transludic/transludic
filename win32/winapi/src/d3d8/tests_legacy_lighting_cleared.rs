//! A Direct3D 8 or 9 device made after a DirectDraw one lights as d3d9 (Wine: only ddraw's
//! wined3d gets WINED3D_LEGACY_FFP_LIGHTING): d3d9's create_device clears
//! d3d9::State::legacy_lighting (review of ddwl-fixes: a DirectDraw device left it set).

use super::edge_tests::{device, setup};
use crate::d3d9;
use crate::test_util::in_own_process;

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;

#[test]
fn d3d8_and_d3d9_devices_clear_legacy_lighting() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d8_and_d3d9_devices_clear_legacy_lighting"
        ),
        || {
            let mut ctx = setup();
            d3d9::lock().legacy_lighting = true;
            device(&mut ctx);
            assert!(!d3d9::lock().legacy_lighting, "d3d8 device");
            d3d9::lock().legacy_lighting = true;
            let d9 = d3d9::Direct3DCreate9(&mut ctx, 32);
            let mut pp9 = [0u32; 14];
            (pp9[0], pp9[1], pp9[2], pp9[3], pp9[6], pp9[8]) = (16, 16, 22, 1, 1, 1);
            ctx.memory.write(A, pp9);
            assert_eq!(
                d3d9::IDirect3D9::CreateDevice(&mut ctx, d9, 0, 1, 0, 0x40, A, OUT),
                0
            );
            assert!(!d3d9::lock().legacy_lighting, "d3d9 device");
        },
    );
}
