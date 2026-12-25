// Wine: dlls/d3d9/tests/visual.c (test_map_partial_range, test_dynamic_vb, test_flip),
// dlls/d3d8/tests/visual.c (palette_test)
use super::*;

#[test]
fn note_locked_sets_locked_default_only_for_default_pool() {
    let vb_def = 0x9300_0001;
    let vb_man = 0x9300_0002;
    {
        let mut st = lock();
        st.objects.insert(
            vb_def,
            Object {
                kind: Some(Kind::VertexBuffer),
                pool: D3DPOOL_DEFAULT,
                size: 80,
                ..Default::default()
            },
        );
        st.objects.insert(
            vb_man,
            Object {
                kind: Some(Kind::VertexBuffer),
                pool: D3DPOOL_MANAGED,
                size: 80,
                ..Default::default()
            },
        );
    }
    note_locked(vb_def, 20, 4, 0);
    note_locked(vb_man, 20, 4, 0);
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

        st.objects.remove(&vb_def);
        st.objects.remove(&vb_man);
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
