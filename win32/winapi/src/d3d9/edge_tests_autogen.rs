//! D3DUSAGE_AUTOGENMIPMAP textures.

use super::*;
use crate::test_util::{context, in_own_process};

/// D3DUSAGE_AUTOGENMIPMAP as Wine's d3d9: one level seen, the chain kept for the backends where
/// the format renders and filters; volumes, system memory and Levels > 1 refused; level-0 writes
/// mark the mipmaps for generation and GenerateMipSubLevels (or the next draw) generates them;
/// the filter type is LINEAR, NONE refused.
#[test]
fn autogen_mipmaps() {
    in_own_process(concat!(module_path!(), "::autogen_mipmaps"), || {
        let mut ctx = context();
        const AUTOGEN: u32 = D3DUSAGE_AUTOGENMIPMAP;
        assert_eq!(
            texture_levels(256, 64, 1, 0, AUTOGEN, D3DFMT_A8R8G8B8),
            (1, 9)
        );
        assert_eq!(
            texture_levels(256, 64, 1, 1, AUTOGEN, D3DFMT_A8R8G8B8),
            (1, 9)
        );
        assert_eq!(texture_levels(256, 64, 1, 0, AUTOGEN, D3DFMT_DXT1), (1, 0));
        assert_eq!(texture_levels(256, 64, 1, 0, 0, D3DFMT_A8R8G8B8), (9, 0));
        assert_eq!(texture_levels(256, 64, 1, 3, 0, D3DFMT_A8R8G8B8), (3, 0));
        let (out, dev) = (0x2000, 0);
        let create = |ctx: &mut Context, levels, usage, pool| {
            IDirect3DDevice9::CreateTexture(
                ctx,
                dev,
                64,
                64,
                levels,
                usage,
                D3DFMT_A8R8G8B8,
                pool,
                out,
                0,
            )
        };
        assert_eq!(create(&mut ctx, 2, AUTOGEN, 1), D3DERR_INVALIDCALL);
        assert_eq!(create(&mut ctx, 0, AUTOGEN, 2), D3DERR_INVALIDCALL);
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                &mut ctx,
                dev,
                8,
                8,
                8,
                0,
                AUTOGEN,
                D3DFMT_A8R8G8B8,
                1,
                out,
                0
            ),
            D3DERR_INVALIDCALL
        );
        // A texture with its level 0, as create_texture makes them.
        let (tex, level0) = (0x9100_0001, 0x9100_0002);
        {
            let mut st = lock();
            st.objects.insert(
                tex,
                Object {
                    kind: Some(Kind::Texture),
                    width: 64,
                    height: 64,
                    format: D3DFMT_A8R8G8B8,
                    usage: AUTOGEN,
                    pool: 1,
                    gen_levels: 7,
                    autogen_filter: Some(2),
                    children: vec![level0],
                    ..Default::default()
                },
            );
            let mut l = surface(64, 64, D3DFMT_A8R8G8B8, AUTOGEN, 1, tex);
            l.kind = Some(Kind::Surface);
            st.objects.insert(level0, l);
        }
        assert_eq!(IDirect3DTexture9::GetLevelCount(&mut ctx, tex), 1);
        // A locked level unlocked (an unlock of an unlocked one marks nothing: Wine flags the
        // texture only when the unmap succeeds).
        lock().objects.get_mut(&level0).unwrap().locks = 1;
        unlock_rect(level0);
        assert!(lock().autogen_dirty.contains(&tex));
        // Another texture's writes don't mark it; a texture without the flag isn't marked.
        lock().autogen_dirty.clear();
        lock().objects.get_mut(&tex).unwrap().gen_levels = 0;
        lock().objects.get_mut(&level0).unwrap().locks = 1;
        unlock_rect(level0);
        assert!(lock().autogen_dirty.is_empty());
        lock().objects.get_mut(&tex).unwrap().gen_levels = 7;
        // GenerateMipSubLevels with nothing written since: nothing to do.
        IDirect3DTexture9::GenerateMipSubLevels(&mut ctx, tex);
        assert!(lock().autogen_dirty.is_empty());
        assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, tex), 2);
        assert_eq!(
            IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, tex, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, tex, 1),
            S_OK
        );
        assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, tex), 1);
        assert_eq!(
            IDirect3DVolumeTexture9::SetAutoGenFilterType(&mut ctx, tex, 2),
            D3DERR_INVALIDCALL
        );
    });
}
