//! DeleteAttachedSurface on what CreateSurface made with another surface (issue 1279): a mip
//! level of a complex texture isn't an explicit attachment, so detaching it is
//! DDERR_CANNOTDETACHSURFACE and it keeps the reference that keeps the top level alive.
//! Wine: dlls/ddraw/surface.c ddraw_surface_delete_attached_surface (a complex surface's members
//! are in complex_array, never in the first_attached/next_attached list, so
//! `attachment->first_attached != surface` refuses them). Flip chain members: tests_flip_rotate.

use super::*;
use crate::test_util::context;

const DESC: u32 = 0x2000;

fn create_mip(ctx: &mut Context, levels: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    let flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_MIPMAPCOUNT;
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, 8, 8]);
    ctx.memory.write::<u32>(DESC + 24, levels);
    ctx.memory.write::<u32>(
        DESC + 104,
        DDSCAPS_TEXTURE | DDSCAPS_MIPMAP | DDSCAPS_COMPLEX,
    );
    create_surface(ctx, DESC).expect("mipmapped texture")
}

#[test]
fn mip_level_does_not_detach() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mip_level_does_not_detach"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
            let ctx = &mut ctx;
            let top = create_mip(ctx, 3);
            let l1 = surf(top).unwrap().attached[0];
            let l2 = surf(l1).unwrap().attached[0];
            for (s, a) in [(top, l1), (l1, l2), (top, l2)] {
                assert_eq!(
                    IDirectDrawSurface4::DeleteAttachedSurface(ctx, s, 0, a),
                    DDERR_CANNOTDETACHSURFACE,
                    "{s:#x} {a:#x}"
                );
            }
            // Nothing was released: the chain is whole and every level is alive.
            assert_eq!(surf(top).unwrap().attached, vec![l1]);
            assert_eq!(surf(l1).unwrap().attached, vec![l2]);
            assert!(surf(l2).is_some());
        },
    );
}
