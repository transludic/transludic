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
