// Wine: dlls/d3d9/tests/visual.c (test_map_partial_range, test_dynamic_vb, test_flip),
// dlls/d3d8/tests/visual.c (palette_test)
use super::*;

#[test]
fn note_locked_sets_locked_default_only_for_unflagged_default_pool() {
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
        assert!(def.locked_default);
        assert_eq!(def.locked, vec![(20, 4)]);
        assert_eq!(def.locks, 1);

        let man = st.objects.get(&vb_man).unwrap();
        assert!(!man.locked_default);
        assert_eq!(man.locked, vec![(20, 4)]);
        assert_eq!(man.locks, 1);

        let disc = st.objects.get(&vb_dyn_discard).unwrap();
        assert!(
            !disc.locked_default,
            "D3DLOCK_DISCARD must not set locked_default"
        );
        assert!(disc.discarded);
        assert_eq!(disc.locked, vec![(0, 16)]);

        let noov = st.objects.get(&vb_dyn_nooverwrite).unwrap();
        assert!(
            !noov.locked_default,
            "D3DLOCK_NOOVERWRITE must not set locked_default"
        );
        assert_eq!(noov.locked, vec![(16, 16)]);

        let ro = st.objects.get(&vb_def_readonly).unwrap();
        assert!(
            !ro.locked_default,
            "D3DLOCK_READONLY must not set locked_default"
        );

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
fn palette_switch_marks_only_paletted_surfaces_dirty() {
    let p8 = 0x9300_0010;
    let argb = 0x9300_0011;
    let mut st = State::default();
    st.objects.insert(
        p8,
        Object {
            kind: Some(Kind::Surface),
            format: fmt::P8,
            data: 0x4000,
            dirty: false,
            ..Default::default()
        },
    );
    st.objects.insert(
        argb,
        Object {
            kind: Some(Kind::Surface),
            format: fmt::A8R8G8B8,
            data: 0x5000,
            dirty: false,
            ..Default::default()
        },
    );
    mark_paletted_dirty(&mut st);
    assert!(st.objects.get(&p8).unwrap().dirty);
    assert!(!st.objects.get(&argb).unwrap().dirty);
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
