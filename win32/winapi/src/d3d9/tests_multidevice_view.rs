//! S2+S6: single-device path runs main's global state without per-device overhead; creating a
//! second live device logs a `faked!` notice that multiple live devices share global state.

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;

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
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

fn create_dev(ctx: &mut Context, d3d: u32, w: u32, h: u32) -> u32 {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10]) =
        (w, h, D3DFMT_X8R8G8B8, 1, 1, 1, 1, format::fmt::D24S8);
    ctx.memory.write(PP, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x100, 0x40, PP, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

fn has_multidevice_faked() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, what, count)| {
            *area == "d3d9" && *count > 0 && what.contains("multiple live devices share")
        })
}

#[test]
fn second_live_device_logs_shared_state_faked() {
    in_own_process(
        concat!(
            module_path!(),
            "::second_live_device_logs_shared_state_faked"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d3d = Direct3DCreate9(ctx, 32);

            let dev1 = create_dev(ctx, d3d, 640, 480);
            assert!(
                !has_multidevice_faked(),
                "a single device must not log the multiple-live-devices faked! notice"
            );

            let dev2 = create_dev(ctx, d3d, 128, 128);
            assert!(
                has_multidevice_faked(),
                "creating a second live device must log the multiple-live-devices faked! notice"
            );

            assert_eq!(IDirect3DDevice9::Release(ctx, dev2), 0);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev1), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}
