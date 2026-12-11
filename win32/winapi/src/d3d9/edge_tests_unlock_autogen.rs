//! UnlockRect marks an AUTOGENMIPMAP texture's mipmaps for generation only when it unlocks
//! something (Wine: dlls/d3d9/surface.c d3d9_surface_UnlockRect flags the texture only when
//! wined3d_resource_unmap succeeds): an UnlockRect of a level that isn't locked, which a 2D
//! texture answers D3D_OK, leaves them as they are.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn unlock_without_lock_leaves_autogen() {
    in_own_process(
        concat!(module_path!(), "::unlock_without_lock_leaves_autogen"),
        || {
            let mut ctx = context();
            let (tex, level0) = (0x9100_0001u32, 0x9100_0002u32);
            {
                let mut st = lock();
                st.objects.insert(
                    tex,
                    Object {
                        kind: Some(Kind::Texture),
                        gen_levels: 7,
                        children: vec![level0],
                        ..Default::default()
                    },
                );
                let mut l = surface(64, 64, D3DFMT_A8R8G8B8, 0, D3DPOOL_DEFAULT, tex);
                l.kind = Some(Kind::Surface);
                l.data = 0x0010_0000;
                st.objects.insert(level0, l);
            }
            assert_eq!(IDirect3DTexture9::UnlockRect(&mut ctx, tex, 0), S_OK);
            assert!(!lock().autogen_dirty.contains(&tex));
            // Locked, then unlocked: flagged.
            assert_eq!(
                IDirect3DTexture9::LockRect(&mut ctx, tex, 0, 0x2000, 0, 0),
                S_OK
            );
            assert_eq!(IDirect3DTexture9::UnlockRect(&mut ctx, tex, 0), S_OK);
            assert!(lock().autogen_dirty.contains(&tex));
        },
    );
}
