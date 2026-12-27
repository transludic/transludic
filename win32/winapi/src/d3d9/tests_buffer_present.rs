// Wine: dlls/d3d9/tests/visual.c (test_map_partial_range, test_flip),
// dlls/d3d8/tests/visual.c (p8_texture_test)
use super::*;

/// The functions under test, which take the locked state, each with its own lock.
fn note_locked(this: u32, offset: u32, size: u32, flags: u32) {
    note_locked_locked(&mut lock(), this, offset, size, flags);
}

fn chain_back_buffer(chain: u32, index: u32) -> Option<u32> {
    chain_back_buffer_locked(&lock(), chain, index)
}

fn lock_bits(ctx: &mut Context, surface: u32, rect: u32, flags: u32) -> Result<(u32, u32), u32> {
    lock_bits_locked(ctx, &mut lock(), surface, rect, flags)
}

#[test]
fn note_locked_records_only_locked_range_across_pools_and_flags() {
    const D3DLOCK_READONLY: u32 = 0x0010;
    const D3DLOCK_NOOVERWRITE: u32 = 0x1000;
    const D3DLOCK_DISCARD: u32 = 0x2000;
    const D3DUSAGE_DYNAMIC: u32 = 0x200;

    let vb_def = 0x9300_0001;
    let vb_man = 0x9300_0002;
    let vb_dyn_discard = 0x9300_0003;
    let vb_dyn_nooverwrite = 0x9300_0004;
    let vb_def_readonly = 0x9300_0005;
    {
        let mut st = lock();
        for (h, pool, usage) in [
            (vb_def, D3DPOOL_DEFAULT, 0),
            (vb_man, D3DPOOL_MANAGED, 0),
            (vb_dyn_discard, D3DPOOL_DEFAULT, D3DUSAGE_DYNAMIC),
            (vb_dyn_nooverwrite, D3DPOOL_DEFAULT, D3DUSAGE_DYNAMIC),
            (vb_def_readonly, D3DPOOL_DEFAULT, 0),
        ] {
            st.objects.insert(
                h,
                Object {
                    kind: Some(Kind::VertexBuffer),
                    pool,
                    usage,
                    size: 80,
                    ..Default::default()
                },
            );
        }
    }
    note_locked(vb_def, 20, 4, 0);
    note_locked(vb_man, 20, 4, 0);
    note_locked(vb_dyn_discard, 0, 16, D3DLOCK_DISCARD);
    note_locked(vb_dyn_nooverwrite, 16, 16, D3DLOCK_NOOVERWRITE);
    note_locked(vb_def_readonly, 0, 16, D3DLOCK_READONLY);
    {
        let mut st = lock();
        let def = st.objects.get(&vb_def).unwrap();
        assert!(!def.discarded);
        assert_eq!(def.locked, vec![(20, 4)]);
        assert_eq!(def.locks, 1);

        let man = st.objects.get(&vb_man).unwrap();
        assert!(!man.discarded);
        assert_eq!(man.locked, vec![(20, 4)]);
        assert_eq!(man.locks, 1);

        let disc = st.objects.get(&vb_dyn_discard).unwrap();
        assert!(disc.discarded);
        assert_eq!(disc.locked, vec![(0, 16)]);

        let noov = st.objects.get(&vb_dyn_nooverwrite).unwrap();
        assert!(!noov.discarded);
        assert_eq!(noov.locked, vec![(16, 16)]);

        let ro = st.objects.get(&vb_def_readonly).unwrap();
        assert!(!ro.discarded);
        assert_eq!(ro.locked, vec![(0, 16)]);

        for h in [
            vb_def,
            vb_man,
            vb_dyn_discard,
            vb_dyn_nooverwrite,
            vb_def_readonly,
        ] {
            st.objects.remove(&h);
        }
    }
}

#[test]
fn palette_needs_upload_tracks_per_texture_palette_and_version() {
    let mut uploaded_p8 = None;
    let mut uploaded_argb = None;
    let mut uploaded_screen = None;
    assert!(palette_needs_upload(&mut uploaded_p8, fmt::P8, false, 0, 1));
    assert!(!palette_needs_upload(
        &mut uploaded_p8,
        fmt::P8,
        false,
        0,
        1
    ));
    // Version bump on same palette triggers upload once.
    assert!(palette_needs_upload(&mut uploaded_p8, fmt::P8, false, 0, 2));
    assert!(!palette_needs_upload(
        &mut uploaded_p8,
        fmt::P8,
        false,
        0,
        2
    ));
    // Switching palette index triggers upload once.
    assert!(palette_needs_upload(&mut uploaded_p8, fmt::P8, false, 1, 1));
    assert!(!palette_needs_upload(
        &mut uploaded_p8,
        fmt::P8,
        false,
        1,
        1
    ));
    // Non-paletted and screen-palette surfaces never trigger via texture palette.
    assert!(!palette_needs_upload(
        &mut uploaded_argb,
        fmt::A8R8G8B8,
        false,
        0,
        1
    ));
    assert!(!palette_needs_upload(
        &mut uploaded_screen,
        fmt::P8,
        true,
        0,
        1
    ));
}

#[test]
fn chain_back_buffer_returns_distinct_handles_per_index() {
    let sc = 0x9300_0020;
    let bbs = vec![0x9300_0021, 0x9300_0022, 0x9300_0023];
    lock().objects.insert(
        sc,
        Object {
            kind: Some(Kind::SwapChain),
            children: bbs.clone(),
            ..Default::default()
        },
    );
    assert_eq!(chain_back_buffer(sc, 0), Some(bbs[0]));
    assert_eq!(chain_back_buffer(sc, 1), Some(bbs[1]));
    assert_eq!(chain_back_buffer(sc, 2), Some(bbs[2]));
    assert_eq!(chain_back_buffer(sc, 3), None);
    lock().objects.remove(&sc);
}

#[test]
fn remap_fbo_keys_rotates_swapchain_entries_without_discarding() {
    use crate::fxhash::FxHashMap;

    let mut fbos: FxHashMap<([Option<(u32, u32)>; 4], Option<(u32, u32)>), u32> =
        FxHashMap::default();
    let (bb0, bb1, bb2, ds, other) = (0x10, 0x11, 0x12, 0x20, 0x30);
    let k0 = ([Some((bb0, 0)), None, None, None], Some((ds, 0)));
    let k1 = ([Some((bb1, 0)), None, None, None], Some((ds, 0)));
    let k2 = ([Some((bb2, 0)), None, None, None], Some((ds, 0)));
    let ko = ([Some((other, 0)), None, None, None], Some((ds, 0)));
    fbos.insert(k0, 100);
    fbos.insert(k1, 101);
    fbos.insert(k2, 102);
    fbos.insert(ko, 200);

    glbackend::remap_fbo_keys(&mut fbos, &[bb0, bb1, bb2]);
    // Texture originally owned by bb0 moved to bb2, bb1 -> bb0, bb2 -> bb1.
    assert_eq!(fbos.len(), 4);
    assert_eq!(fbos.get(&k0), Some(&101));
    assert_eq!(fbos.get(&k1), Some(&102));
    assert_eq!(fbos.get(&k2), Some(&100));
    assert_eq!(fbos.get(&ko), Some(&200));
}

#[test]
fn dropped_slab_restores_only_locked_level_lazily() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::dropped_slab_restores_only_locked_level_lazily"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            kernel32::init_state(0, 0..0);
            kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x0020_0000);
            let tex = 0x9300_0040;
            let m0 = 0x9300_0041;
            let m1 = 0x9300_0042;
            let before = {
                let mut st = lock();
                st.objects.insert(
                    tex,
                    Object {
                        kind: Some(Kind::Texture),
                        pool: D3DPOOL_MANAGED,
                        slab_size: 128,
                        children: vec![m0, m1],
                        ..Default::default()
                    },
                );
                st.objects.insert(
                    m0,
                    Object {
                        kind: Some(Kind::Surface),
                        parent: tex,
                        pool: D3DPOOL_MANAGED,
                        format: fmt::A8R8G8B8,
                        width: 4,
                        height: 4,
                        size: 64,
                        slab_backed: true,
                        slab_offset: 0,
                        dropped: true,
                        ..Default::default()
                    },
                );
                st.objects.insert(
                    m1,
                    Object {
                        kind: Some(Kind::Surface),
                        parent: tex,
                        pool: D3DPOOL_MANAGED,
                        format: fmt::A8R8G8B8,
                        width: 2,
                        height: 2,
                        size: 16,
                        slab_backed: true,
                        slab_offset: 64,
                        dropped: true,
                        ..Default::default()
                    },
                );
                st.copies_restored
            };

            let (d0, o0) = object_data(&mut ctx, m0).expect("m0 data");
            assert_ne!(d0, 0);
            assert!(!o0.dropped);
            {
                let st = lock();
                // Only m0 was restored; m1 stays dropped with data == 0 until locked itself.
                assert_eq!(st.copies_restored, before + 1);
                let o1 = st.objects.get(&m1).unwrap();
                assert!(o1.dropped);
                assert_eq!(o1.data, 0);
            }

            let (d1, o1) = object_data(&mut ctx, m1).expect("m1 data");
            assert_eq!(d1, d0.wrapping_add(64));
            assert!(!o1.dropped);
            assert_eq!(lock().copies_restored, before + 2);
        },
    );
}

#[test]
fn lockable_depth_surface_preserves_cpu_writes_until_gpu_touches_it() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::lockable_depth_surface_preserves_cpu_writes_until_gpu_touches_it"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            kernel32::init_state(0, 0..0);
            kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x0020_0000);
            let ds = 0x9300_0050;
            {
                let mut st = lock();
                let mut o = surface(
                    4,
                    4,
                    fmt::D16_LOCKABLE,
                    D3DUSAGE_DEPTHSTENCIL,
                    D3DPOOL_DEFAULT,
                    0,
                );
                o.kind = Some(Kind::Surface);
                st.objects.insert(ds, o);
            }
            let (pitch, ptr) = lock_bits(&mut ctx, ds, 0, 0).expect("first lock");
            assert_eq!(pitch, 8);
            ctx.memory.write::<u16>(ptr, 0x4321);
            let _ = unlock_rect(ds);
            assert!(!lock().objects.get(&ds).unwrap().depth_gpu_dirty);

            // Second Lock without any GPU Clear/Draw preserves the CPU-written depth value.
            let (_, ptr2) = lock_bits(&mut ctx, ds, 0, D3DLOCK_READONLY).expect("second lock");
            assert_eq!(ctx.memory.read::<u16>(ptr2), 0x4321);
            let _ = unlock_rect(ds);
        },
    );
}

#[test]
fn plain_surface_gl_written_clears_after_lock_readback() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::plain_surface_gl_written_clears_after_lock_readback"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            kernel32::init_state(0, 0..0);
            kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x0020_0000);
            let surf = 0x9300_0060;
            {
                let mut st = lock();
                let mut o = surface(4, 4, fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, 0);
                o.kind = Some(Kind::Surface);
                o.gl_written = true;
                st.objects.insert(surf, o);
            }
            let _ = lock_bits(&mut ctx, surf, 0, D3DLOCK_READONLY).expect("lock plain");
            assert!(!lock().objects.get(&surf).unwrap().gl_written);
            let _ = unlock_rect(surf);
        },
    );
}

#[test]
fn rebuild_backend_restores_current_texture_palette() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::rebuild_backend_restores_current_texture_palette"
        ),
        || {
            use std::sync::atomic::Ordering;
            // SAFETY: this test's own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_D3D9_BACKEND", "webgpu") };
            assert!(backend::webgpu());

            let mut ctx = crate::test_util::context_of(4 << 20);
            backend::init(ctx.thread_id, 64, 64);

            let mut pal = [[0x00, 0x00, 0x00, 0xff]; 256];
            pal[0] = [0x11, 0x22, 0x33, 0xff];
            pal[1] = [0xaa, 0xbb, 0xcc, 0xff];
            let pal_addr = 0x0010_0000u32;
            ctx.memory.write(pal_addr, pal);

            assert_eq!(
                IDirect3DDevice9::SetPaletteEntries(&mut ctx, 0x1000, 3, pal_addr),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetCurrentTexturePalette(&mut ctx, 0x1000, 3),
                S_OK
            );
            assert_eq!(wgpu::palette_for_test(), Some(pal));

            DEVICE_STATE.store(DEVICE_NOT_RESET, Ordering::Release);
            assert!(rebuild_backend(&mut ctx, 64, 64));
            assert_eq!(
                wgpu::palette_for_test(),
                Some(pal),
                "rebuilt backend must receive the active texture palette"
            );
            // Re-selecting the same palette early-returns and must still keep the restored entries.
            assert_eq!(
                IDirect3DDevice9::SetCurrentTexturePalette(&mut ctx, 0x1000, 3),
                S_OK
            );
            assert_eq!(wgpu::palette_for_test(), Some(pal));
        },
    );
}
