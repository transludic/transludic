//! IDirect3DDevice8::ValidateDevice ignores unsupported texture filters and writes *pNumPasses = 1.

use super::edge_tests::{device, setup};
use super::*;
use crate::test_util::in_own_process;

const OUT: u32 = 0x5000;
const D3DTSS_MAGFILTER: u32 = 16;
const D3DTSS_MINFILTER: u32 = 17;
const D3DTSS_MIPFILTER: u32 = 18;

#[test]
fn d3d8_validate_device_allows_none_and_high_filters() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d8_validate_device_allows_none_and_high_filters"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            for (mag, min, mip) in [(0, 0, 0), (0, 2, 1), (4, 5, 6), (6, 6, 6)] {
                assert_eq!(
                    IDirect3DDevice8::SetTextureStageState(ctx, dev, 0, D3DTSS_MAGFILTER, mag),
                    S_OK
                );
                assert_eq!(
                    IDirect3DDevice8::SetTextureStageState(ctx, dev, 0, D3DTSS_MINFILTER, min),
                    S_OK
                );
                assert_eq!(
                    IDirect3DDevice8::SetTextureStageState(ctx, dev, 0, D3DTSS_MIPFILTER, mip),
                    S_OK
                );
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                assert_eq!(
                    IDirect3DDevice8::ValidateDevice(ctx, dev, OUT),
                    S_OK,
                    "filters ({mag}, {min}, {mip})"
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 1);
            }
        },
    );
}
