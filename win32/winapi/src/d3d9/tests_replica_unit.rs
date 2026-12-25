//! THESEUS_D3D9_CS replica deltas without a render thread (replica.rs): a delta carries exactly
//! the state at the call it precedes, unwritten big fields cost nothing, and apply's order keeps
//! a re-created object's bytes.

use super::replica::{Mirror, RECORD, Replica};
use super::{Object, State};

fn state() -> State {
    RECORD.set(true);
    let mut st = State::default();
    *st.render_states = vec![0; 256];
    *st.vs_const_f = vec![[0.0; 4]; 256];
    st
}

fn no_mem(_: u32, _: usize) -> Option<Vec<u8>> {
    None
}

#[test]
fn delta_carries_the_state_at_its_call() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    r.apply(m.diff(&mut st, &no_mem));
    st.render_states[7] = 1;
    st.vs_const_f[3] = [1.0; 4];
    let d1 = m.diff(&mut st, &no_mem);
    // Written after the first command was recorded: the first command must not see these.
    st.render_states[7] = 2;
    st.vs_const_f[3] = [2.0; 4];
    st.viewport[2] = 640;
    let d2 = m.diff(&mut st, &no_mem);
    r.apply(d1);
    assert_eq!(
        (
            r.st.render_states[7],
            r.st.vs_const_f[3][0],
            r.st.viewport[2]
        ),
        (1, 1.0, 0)
    );
    r.apply(d2);
    assert_eq!(
        (
            r.st.render_states[7],
            r.st.vs_const_f[3][0],
            r.st.viewport[2]
        ),
        (2, 2.0, 640)
    );
    RECORD.set(false);
}

#[test]
fn unwritten_fields_send_nothing() {
    let mut st = state();
    let mut m = Mirror::default();
    let _ = m.diff(&mut st, &no_mem);
    // Reads only: nothing to send.
    let _ = (
        st.render_states[7],
        st.vs_const_f.len(),
        st.textures.get(&0).copied(),
    );
    assert!(m.diff(&mut st, &no_mem).is_empty());
    st.textures.insert(0, 0x1234);
    let d = m.diff(&mut st, &no_mem);
    assert!(!d.is_empty());
    let mut r = Replica::default();
    r.apply(d);
    assert_eq!(r.st.textures.get(&0), Some(&0x1234));
    RECORD.set(false);
}

#[test]
fn recreated_object_keeps_its_new_bytes() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    let obj = |data: u32| Object {
        data,
        size: 4,
        ..Object::default()
    };
    st.objects.insert(0x100, obj(0x5000));
    r.apply(m.diff(&mut st, &|_, _| Some(vec![1, 1, 1, 1])));
    // Released, and a new object gets the same pointer, before the next command (one delta).
    st.objects.remove(&0x100);
    st.objects.insert(0x100, obj(0x6000));
    r.apply(m.diff(&mut st, &|_, _| Some(vec![2, 2, 2, 2])));
    assert_eq!(r.shadow.bytes(0x6000, 4), Some(&[2u8, 2, 2, 2][..]));
    assert_eq!(r.shadow.bytes(0x5000, 4), None);
    RECORD.set(false);
}

/// A buffer still locked goes to no command but a draw reading it, which gets its bytes as
/// they stand (the flag-off draw reads the memory); the game keeps the lock's bookkeeping, so
/// the Unlock's delta sends the final bytes (edge_tests_instancing draws from locked buffers).
#[test]
fn locked_buffer_goes_only_to_a_draw_reading_it() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    st.objects.insert(
        0x100,
        Object {
            data: 0x5000,
            size: 4,
            locks: 1,
            locked: vec![(0, 4)],
            ..Object::default()
        },
    );
    r.apply(m.diff(&mut st, &|_, _| Some(vec![1, 1, 1, 1])));
    assert!(r.st.objects.get(&0x100).is_none(), "sent while locked");
    r.apply(m.diff_drawing(&mut st, &|_, _| Some(vec![2, 2, 2, 2]), &[0x200]));
    assert!(
        r.st.objects.get(&0x100).is_none(),
        "sent to a draw not reading it"
    );
    r.apply(m.diff_drawing(&mut st, &|_, _| Some(vec![3, 3, 3, 3]), &[0x100]));
    assert_eq!(r.shadow.bytes(0x5000, 4), Some(&[3u8, 3, 3, 3][..]));
    assert!(r.st.objects.get(&0x100).is_some());
    let o = st.objects.get(&0x100).unwrap();
    assert_eq!(o.locked, vec![(0, 4)], "the lock's ranges stay the game's");
    // Unlocked: the next delta sends the final bytes.
    st.objects.get_mut(&0x100).unwrap().locks = 0;
    r.apply(m.diff(&mut st, &|_, _| Some(vec![4, 4, 4, 4])));
    assert_eq!(r.shadow.bytes(0x5000, 4), Some(&[4u8, 4, 4, 4][..]));
    assert!(st.objects.get(&0x100).unwrap().locked.is_empty());
    RECORD.set(false);
}

/// Memory an object gets after the replica first had it (made on first use, by a Lock with
/// D3DLOCK_READONLY that marks nothing dirty) goes whole to the next delta: the replica's
/// copy was of no memory (CS on: Wine's add_dirty_rect_test drew a managed texture filled
/// under a read-only lock white).
#[test]
fn memory_made_after_the_object_was_sent_goes_whole() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    st.objects.insert(
        0x100,
        Object {
            size: 4,
            ..Object::default()
        },
    );
    r.apply(m.diff(&mut st, &no_mem));
    assert!(r.st.objects.get(&0x100).is_some());
    assert_eq!(r.shadow.bytes(0x5000, 4), None);
    // object_data's memory, written under a read-only lock: not dirty, no locked range.
    let o = st.objects.get_mut(&0x100).unwrap();
    o.data = 0x5000;
    o.dirty = false;
    r.apply(m.diff(&mut st, &|_, _| Some(vec![7, 7, 7, 7])));
    assert_eq!(r.shadow.bytes(0x5000, 4), Some(&[7u8, 7, 7, 7][..]));
    // Unchanged since: nothing more goes (no whole copy every delta).
    st.objects.get_mut(&0x100).unwrap();
    r.apply(m.diff(&mut st, &|_, _| Some(vec![8, 8, 8, 8])));
    assert_eq!(r.shadow.bytes(0x5000, 4), Some(&[7u8, 7, 7, 7][..]));
    RECORD.set(false);
}

/// A draw's vertex range past its buffer's copy (a NumVertices beyond the buffer, Wine's
/// test_sysmem_draw) gets the copy up to the buffer's end, not nothing; a range starting
/// outside every copy still gets nothing.
#[test]
fn vertex_range_past_the_buffer_is_cut_at_its_end() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    st.objects.insert(
        0x100,
        Object {
            data: 0x5000,
            size: 8,
            ..Object::default()
        },
    );
    r.apply(m.diff(&mut st, &|_, _| Some(vec![1, 2, 3, 4, 5, 6, 7, 8])));
    assert_eq!(r.shadow.bytes(0x5004, 8), None);
    assert_eq!(r.shadow.bytes_upto(0x5004, 8), Some(&[5u8, 6, 7, 8][..]));
    assert_eq!(r.shadow.bytes_upto(0x5002, 2), Some(&[3u8, 4][..]));
    assert_eq!(r.shadow.bytes_upto(0x5008, 4), None);
    let gx = super::glbackend::Gx::shadow(0, &r.shadow);
    assert_eq!(gx.vertex_bytes(0x5004, 8), Some(&[5u8, 6, 7, 8][..]));
    RECORD.set(false);
}

/// A level's pending rows (first, last) meet a newer write in Replica::apply: a whole-level
/// write (dirty, rows None) absorbs rows in either order, rows union as (min first, max last),
/// and a clean pending side (the backend uploaded it) leaves the newer rows as they are.
#[test]
fn pending_rows_merge_with_a_whole_level_write() {
    use super::replica::merge_rows;
    assert_eq!(merge_rows((true, None), (true, Some((2, 3)))), None);
    assert_eq!(merge_rows((true, Some((2, 3))), (true, None)), None);
    assert_eq!(
        merge_rows((true, Some((2, 3))), (true, Some((5, 6)))),
        Some((2, 6))
    );
    assert_eq!(
        merge_rows((true, Some((5, 9))), (true, Some((2, 6)))),
        Some((2, 9))
    );
    assert_eq!(
        merge_rows((false, None), (true, Some((2, 3)))),
        Some((2, 3))
    );
    assert_eq!(merge_rows((false, Some((0, 7))), (true, None)), None);
    assert_eq!(
        merge_rows((true, Some((2, 3))), (false, None)),
        Some((2, 3))
    );
    assert_eq!(merge_rows((false, None), (false, None)), None);
    // Through apply, both orders: two deltas reach the replica before its next draw.
    let rows_after = |first: Option<(u32, u32)>, then: Option<(u32, u32)>, upload: bool| {
        let mut st = state();
        let mut m = Mirror::default();
        let mut r = Replica::default();
        let level = |rows| Object {
            data: 0x5000,
            size: 64,
            dirty: true,
            dirty_rows: rows,
            ..Object::default()
        };
        st.objects.insert(0x100, level(first));
        r.apply(m.diff(&mut st, &|_, n| Some(vec![1; n])));
        if upload {
            // The backend uploaded it: the replica's copy is clean.
            let o = r.st.objects.get_mut(&0x100).unwrap();
            o.dirty = false;
            o.dirty_rows = None;
        }
        let o = st.objects.get_mut(&0x100).unwrap();
        o.dirty = true;
        o.dirty_rows = then;
        r.apply(m.diff(&mut st, &|_, n| Some(vec![2; n])));
        let o = r.st.objects.get(&0x100).unwrap();
        RECORD.set(false);
        (o.dirty, o.dirty_rows)
    };
    assert_eq!(rows_after(None, Some((2, 3)), false), (true, None));
    assert_eq!(rows_after(Some((2, 3)), None, false), (true, None));
    assert_eq!(
        rows_after(Some((2, 3)), Some((5, 6)), false),
        (true, Some((2, 6)))
    );
    assert_eq!(rows_after(None, Some((2, 3)), true), (true, Some((2, 3))));
}

/// A texture level still locked when a draw samples it goes to that draw as it stands (Wine
/// loads the level from system memory at draw time, map_count unchecked), as locked streams
/// do; a locked level no bound texture holds doesn't.
#[test]
fn locked_level_a_draw_samples_goes_to_it() {
    let mut st = state();
    st.objects.insert(
        0x200,
        Object {
            children: vec![0x201, 0x202],
            ..Object::default()
        },
    );
    for (k, locks) in [(0x201, 0), (0x202, 1), (0x301, 1)] {
        st.objects.insert(
            k,
            Object {
                data: 0x5000 + k,
                size: 4,
                locks,
                dirty: true,
                ..Object::default()
            },
        );
    }
    st.textures.insert(0, 0x200);
    assert_eq!(super::glbackend::drawn_held(&st), vec![0x202]);
    let mut m = Mirror::default();
    let mut r = Replica::default();
    r.apply(m.diff_drawing(&mut st, &|_, _| Some(vec![5; 4]), &[0x202]));
    assert_eq!(r.shadow.bytes(0x5202, 4), Some(&[5u8; 4][..]));
    assert!(r.st.objects.get(&0x301).is_none(), "not sampled");
    // Still locked: the drawn level stays held, so the Unlock's delta sends it again.
    assert_eq!(super::glbackend::drawn_held(&st), vec![0x202]);
    st.textures.clear();
    assert!(super::glbackend::drawn_held(&st).is_empty());
    RECORD.set(false);
}

/// CS: a non-indexed draw past its buffer's copy gets the copy up to the buffer's end and
/// zeros after it, as long as draw_arrays reads (issue 2386: wined3d draws it, the range
/// unchecked; before, the draw was skipped); an indexed draw still gets the cut copy
/// (vertex_range_past_the_buffer_is_cut_at_its_end); a range in no copy gets nothing.
#[test]
fn non_indexed_draw_past_the_buffer_gets_zeros_after_its_copy() {
    let mut st = state();
    let mut m = Mirror::default();
    let mut r = Replica::default();
    st.objects.insert(
        0x100,
        Object {
            data: 0x5000,
            size: 8,
            ..Object::default()
        },
    );
    r.apply(m.diff(&mut st, &|_, _| Some(vec![1, 2, 3, 4, 5, 6, 7, 8])));
    let gx = super::glbackend::Gx::shadow(0, &r.shadow);
    assert_eq!(
        gx.draw_vertex_bytes(0x5004, 8, false).as_deref(),
        Some(&[5u8, 6, 7, 8, 0, 0, 0, 0][..])
    );
    assert_eq!(
        gx.draw_vertex_bytes(0x5004, 8, true).as_deref(),
        Some(&[5u8, 6, 7, 8][..])
    );
    assert_eq!(
        gx.draw_vertex_bytes(0x5000, 8, false).as_deref(),
        Some(&[1u8, 2, 3, 4, 5, 6, 7, 8][..])
    );
    assert_eq!(gx.draw_vertex_bytes(0x5008, 4, false), None);
    RECORD.set(false);
}

/// Issue 2386: what GL reads of a stream is (count - 1) strides and the stream's elements of
/// one vertex: a colour stream at offset 16 of a stride-24 buffer of 6 vertices reads 124
/// bytes from there (inside the 144-byte buffer), not 6 x 24 (16 past it); stride 0 reads one
/// vertex whatever the count.
#[test]
fn stream_read_len_ends_at_the_last_element() {
    use super::glbackend::stream_read_len;
    assert_eq!(stream_read_len(6, 24, 4), 124);
    assert!(16 + stream_read_len(6, 24, 4) <= 144);
    assert_eq!(stream_read_len(6, 24, 20), 140);
    assert_eq!(stream_read_len(6, 0, 4), 4);
    assert_eq!(stream_read_len(1, 24, 16), 16);
    assert_eq!(stream_read_len(0, 24, 16), 0);
    assert_eq!(
        stream_read_len(u32::MAX, u32::MAX, u32::MAX),
        u64::from(u32::MAX) * u64::from(u32::MAX)
    );
}

/// A locked level (surface) a draw samples, as the replica's backend sees it: the delta's
/// bytes, and whether the replica must upload it (its object dirty).
fn held_level(st: &mut State) {
    st.objects.insert(
        0x200,
        Object {
            children: vec![0x201],
            kind: Some(super::Kind::Texture),
            ..Object::default()
        },
    );
    st.objects.insert(
        0x201,
        Object {
            data: 0x5201,
            size: 4,
            locks: 1,
            lock_gen: 1,
            dirty: true,
            kind: Some(super::Kind::Surface),
            parent: 0x200,
            ..Object::default()
        },
    );
    st.textures.insert(0, 0x200);
}

/// Issue 2387: a level still locked that three draws sample is copied (and uploaded) once,
/// at the first, as flag off uploads it once; the replica's object stays uploaded after.
#[test]
fn locked_level_goes_once_per_lock() {
    let mut st = state();
    held_level(&mut st);
    let mut m = Mirror::default();
    let mut r = Replica::default();
    let copies = std::cell::Cell::new(0);
    let mem = |_: u32, n: usize| {
        copies.set(copies.get() + 1);
        Some(vec![7; n])
    };
    let mut uploads = 0;
    for _ in 0..3 {
        let drawn = super::glbackend::drawn_held(&st);
        assert_eq!(drawn, vec![0x201]);
        r.apply(m.diff_drawing(&mut st, &mem, &drawn));
        // The replica's backend uploads a dirty level and clears it.
        if let Some(o) = r.st.objects.get_mut(&0x201)
            && std::mem::take(&mut o.dirty)
        {
            uploads += 1;
        }
    }
    assert_eq!((copies.get(), uploads), (1, 1));
    assert_eq!(r.shadow.bytes(0x5201, 4), Some(&[7u8; 4][..]));
    RECORD.set(false);
}

/// Issue 2387: an Unlock and a new Lock with no command between them (no delta saw it
/// unlocked) is a new lock: the next draw gets the level again.
#[test]
fn locked_level_goes_again_after_a_relock() {
    let mut st = state();
    held_level(&mut st);
    let mut m = Mirror::default();
    let mut r = Replica::default();
    let drawn = super::glbackend::drawn_held(&st);
    r.apply(m.diff_drawing(&mut st, &|_, n| Some(vec![1; n]), &drawn));
    assert_eq!(r.shadow.bytes(0x5201, 4), Some(&[1u8; 4][..]));
    // UnlockRect, LockRect (as mod.rs does), new bytes written.
    let o = st.objects.get_mut(&0x201).unwrap();
    o.lock_gen = o.lock_gen.wrapping_add(1);
    o.dirty = true;
    r.apply(m.diff_drawing(&mut st, &|_, n| Some(vec![2; n]), &drawn));
    assert_eq!(r.shadow.bytes(0x5201, 4), Some(&[2u8; 4][..]));
    // Unlocked: the Unlock's delta sends it, and a later lock's first draw sends it again.
    st.objects.get_mut(&0x201).unwrap().locks = 0;
    st.objects.get_mut(&0x201).unwrap().dirty = true;
    r.apply(m.diff(&mut st, &|_, n| Some(vec![3; n])));
    assert_eq!(r.shadow.bytes(0x5201, 4), Some(&[3u8; 4][..]));
    RECORD.set(false);
}

/// R19: Mirror::diff must not clear Object::dirty / dirty_rect on D3DPOOL_SYSTEMMEM levels so
/// UpdateTexture still copies them when THESEUS_D3D9_CS=1.
#[test]
fn diff_preserves_dirty_on_systemmem_levels() {
    let mut st = state();
    st.objects.insert(
        0x301,
        Object {
            kind: Some(super::Kind::Surface),
            pool: super::D3DPOOL_SYSTEMMEM,
            data: 0x6000,
            size: 16,
            dirty: true,
            dirty_rect: Some([0, 0, 2, 2]),
            ..Default::default()
        },
    );
    st.objects.insert(
        0x302,
        Object {
            kind: Some(super::Kind::Surface),
            pool: super::D3DPOOL_MANAGED,
            data: 0x6100,
            size: 16,
            dirty: true,
            dirty_rect: Some([0, 0, 2, 2]),
            ..Default::default()
        },
    );
    let mut m = Mirror::default();
    let mut r = Replica::default();
    r.apply(m.diff(&mut st, &|_, n| Some(vec![9; n])));
    let sys = st.objects.get(&0x301).unwrap();
    assert!(sys.dirty, "SYSTEMMEM dirty must survive Mirror::diff");
    assert_eq!(sys.dirty_rect, Some([0, 0, 2, 2]));
    let man = st.objects.get(&0x302).unwrap();
    assert!(
        !man.dirty,
        "MANAGED dirty should be cleared by Mirror::diff"
    );
    assert_eq!(man.dirty_rect, None);
    RECORD.set(false);
}
