//! DirectDraw surfaces at their edges: GetCaps through the older interface (a 4-byte DDSCAPS).

use super::*;
use crate::test_util::{context, in_own_process};

/// GetCaps on a surface handed out as an IDirectDrawSurface writes a DDSCAPS (4 bytes), not a
/// DDSCAPS2 (16): the caller's stack after its DDSCAPS stays as it was. One handed out only as
/// an IDirectDrawSurface4 gets the whole DDSCAPS2.
#[test]
fn get_caps_v1_writes_ddscaps_only() {
    in_own_process(
        concat!(module_path!(), "::get_caps_v1_writes_ddscaps_only"),
        || {
            let mut ctx = context();
            let (v1, v4, riid, ppv, caps) = (0x3000, 0x3010, 0x3100, 0x3110, 0x3200);
            for this in [v1, v4] {
                lock().surfaces.insert(
                    this,
                    Surf {
                        refs: 1,
                        caps: 0x1234,
                        caps2: 0x5678,
                        ..Default::default()
                    },
                );
            }
            // v1: the program asks for IDirectDrawSurface (as IDirectDraw::CreateSurface's
            // callers hold it).
            ctx.memory.write::<u32>(riid, IID_IDIRECTDRAWSURFACE);
            assert_eq!(
                IDirectDrawSurface4::QueryInterface(&mut ctx, v1, riid, ppv),
                DD_OK
            );
            ctx.memory.write::<u32>(riid, IID_IDIRECTDRAWSURFACE4);
            assert_eq!(
                IDirectDrawSurface4::QueryInterface(&mut ctx, v4, riid, ppv),
                DD_OK
            );

            ctx.memory[caps..][..16].fill(0xaa);
            assert_eq!(IDirectDrawSurface4::GetCaps(&mut ctx, v1, caps), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(caps), 0x1234);
            assert!(
                ctx.memory[caps + 4..][..12].iter().all(|&b| b == 0xaa),
                "GetCaps through IDirectDrawSurface wrote past its DDSCAPS"
            );

            ctx.memory[caps..][..16].fill(0xaa);
            assert_eq!(IDirectDrawSurface4::GetCaps(&mut ctx, v4, caps), DD_OK);
            assert_eq!(ctx.memory.read::<[u32; 4]>(caps), [0x1234, 0x5678, 0, 0]);
        },
    );
}
