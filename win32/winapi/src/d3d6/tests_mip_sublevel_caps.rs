//! A mipmapped texture's sublevels carry DDSCAPS2_MIPMAPSUBLEVEL, 0x10000 (ddraw.h), in their
//! caps2; the top level doesn't. The bit was 0x1000 here, DDSCAPS2_CUBEMAP_POSITIVEY, so
//! GetCaps reported every sublevel as a cube face and the flip-chain walks (flip_chain,
//! primary_chain_has) tested a bit no sublevel had (issue 1673).

use super::*;
use crate::test_util::context;

const DESC: u32 = 0x2000;
const CAPS: u32 = 0x2100;

#[test]
fn mip_sublevels_report_mipmapsublevel() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mip_sublevels_report_mipmapsublevel"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
            let ctx = &mut ctx;
            ctx.memory[DESC..][..108].fill(0);
            let flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_MIPMAPCOUNT;
            ctx.memory.write::<[u32; 4]>(DESC, [108, flags, 8, 8]);
            ctx.memory.write::<u32>(DESC + 24, 3);
            ctx.memory.write::<u32>(
                DESC + 104,
                DDSCAPS_TEXTURE | DDSCAPS_MIPMAP | DDSCAPS_COMPLEX,
            );
            let top = create_surface(ctx, DESC).expect("mipmapped texture");
            let l1 = surf(top).unwrap().attached[0];
            let l2 = surf(l1).unwrap().attached[0];
            for (s, sub) in [(top, false), (l1, true), (l2, true)] {
                ctx.memory.write::<[u32; 4]>(CAPS, [0; 4]);
                assert_eq!(IDirectDrawSurface4::GetCaps(ctx, s, CAPS), DD_OK);
                let caps2 = ctx.memory.read::<u32>(CAPS + 4);
                assert_eq!(caps2 & 0x1_0000 != 0, sub, "{s:#x} caps2 {caps2:#x}");
                assert_eq!(caps2 & 0x1000, 0, "{s:#x} caps2 {caps2:#x}: no cube face");
            }
        },
    );
}
