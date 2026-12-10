//! IDirect3DTexture2::Load's palette and color key as Wine's d3d_texture2_Load
//! (dlls/ddraw/surface.c; issue 1042): level by level, the source's palette entries go into the
//! destination's palette (none there: DDERR_NOPALETTEATTACHED) and the source's blit color key,
//! if it has one, becomes the destination's; loading a texture into itself is D3D_OK.

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;

fn texture(ctx: &mut Context, levels: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    let mut flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
    let mut caps = DDSCAPS_TEXTURE;
    if levels > 1 {
        flags |= DDSD_MIPMAPCOUNT;
        caps |= DDSCAPS_MIPMAP | DDSCAPS_COMPLEX;
        ctx.memory.write::<u32>(DESC + 24, levels);
    }
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, 8, 8]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    create_surface(ctx, DESC).expect("CreateSurface")
}

#[test]
fn load_copies_palette_and_color_key_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::load_copies_palette_and_color_key_as_wine"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
            let (src, dst) = (texture(ctx, 2), texture(ctx, 2));
            assert_eq!(IDirect3DTexture2::Load(ctx, dst, dst), DD_OK);
            // The top level's key reaches the top level (before, only the last level's did).
            lock().surfaces.get_mut(&src).map(|s| s.ckey = Some([5, 5]));
            assert_eq!(IDirect3DTexture2::Load(ctx, dst, src), DD_OK);
            assert_eq!(surf(dst).and_then(|s| s.ckey), Some([5, 5]));
            // A source without a key leaves the destination's.
            let other = texture(ctx, 2);
            assert_eq!(IDirect3DTexture2::Load(ctx, dst, other), DD_OK);
            assert_eq!(surf(dst).and_then(|s| s.ckey), Some([5, 5]));

            // Palettes (as SetPalette leaves them): the source's entries into the destination's.
            let (ps, pd) = (0x7000_0000, 0x7000_0010);
            {
                let mut st = lock();
                let mut entries = [[0u8; 4]; 256];
                entries[1] = [1, 2, 3, 0];
                st.palettes.insert(ps, entries);
                st.palettes.insert(pd, [[0u8; 4]; 256]);
            }
            let (a, b) = (texture(ctx, 1), texture(ctx, 1));
            lock().surfaces.get_mut(&a).map(|s| s.palette = ps);
            assert_eq!(IDirect3DTexture2::Load(ctx, b, a), DDERR_NOPALETTEATTACHED);
            lock().surfaces.get_mut(&b).map(|s| s.palette = pd);
            assert_eq!(IDirect3DTexture2::Load(ctx, b, a), DD_OK);
            assert_eq!(lock().palettes.get(&pd).map(|p| p[1]), Some([1, 2, 3, 0]));
        },
    );
}

/// A source and destination sharing one palette: Wine's d3d_texture2_Load still sets the
/// destination palette's entries (IDirectDrawPalette_SetEntries) on every Load, so the texture
/// is shown in that palette's colours: the texture palette slot (d3d9 palettes[0], which the
/// re-upload converts P8 with) holds them afterwards, even after another palette was set
/// (review ddcov5-fixes 2efd4455). The entries themselves are unchanged.
#[test]
fn load_with_a_shared_palette_shows_its_colours() {
    in_own_process(
        concat!(
            module_path!(),
            "::load_with_a_shared_palette_shows_its_colours"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
            let shared = 0x7000_0020;
            let mut entries = [[0u8; 4]; 256];
            entries[1] = [9, 8, 7, 0];
            lock().palettes.insert(shared, entries);
            let (src, dst) = (texture(ctx, 2), texture(ctx, 2));
            for t in [src, dst] {
                let mut st = lock();
                let levels: Vec<u32> = std::iter::once(t)
                    .chain(
                        st.surfaces
                            .get(&t)
                            .map(|s| s.attached.clone())
                            .unwrap_or_default(),
                    )
                    .collect();
                for l in levels {
                    if let Some(s) = st.surfaces.get_mut(&l) {
                        s.palette = shared;
                    }
                }
            }
            // Another palette was set since (its colours in the slot).
            let other = [[0x55u8; 4]; 256];
            d3d9::lock().palettes.insert(0, other);
            assert_eq!(IDirect3DTexture2::Load(ctx, dst, src), DD_OK);
            assert_eq!(
                d3d9::lock().palettes.get(&0).copied(),
                Some(entries),
                "the loaded texture shows in its own palette's colours"
            );
            assert_eq!(
                lock().palettes.get(&shared).map(|p| p[1]),
                Some([9, 8, 7, 0])
            );
        },
    );
}
