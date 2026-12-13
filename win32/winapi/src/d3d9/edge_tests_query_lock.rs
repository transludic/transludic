//! Issue 1422: IDirect3DQuery9::GetData of an ended query that isn't an occlusion query took the
//! d3d9 state lock twice (GetDataSize under the lock of the match deciding the size) and hung:
//! Wine's d3d9 device.c test_timestamp_query stopped at its first GetData of the
//! TIMESTAMPFREQ query (device.c:6868).

use super::*;

/// An ended TIMESTAMPFREQ query (format 12) answers its data at once: S_OK, its first dwSize
/// bytes (here 4 of its 8) written, nothing past them (Wine: dlls/d3d9/query.c
/// d3d9_query_GetData, wined3d_query_get_data copies min(size, the query's data size)).
/// GetData runs on another thread so a self-deadlock fails the test instead of hanging it.
#[test]
fn ended_timestamp_freq_query_answers() {
    let q = 0x7e_1422;
    lock().objects.insert(
        q,
        Object {
            format: 12, // D3DQUERYTYPE_TIMESTAMPFREQ
            ..Default::default()
        },
    );
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut ctx = crate::test_util::context();
        IDirect3DQuery9::Issue(&mut ctx, q, 1); // D3DISSUE_END
        ctx.memory.write::<[u32; 2]>(0x2000, [0xffff_ffff; 2]);
        let hr = IDirect3DQuery9::GetData(&mut ctx, q, 0x2000, 4, 1);
        let _ = tx.send((hr, ctx.memory.read::<[u32; 2]>(0x2000)));
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(10));
    let (hr, data) = got.expect("GetData of an ended TIMESTAMPFREQ query returned");
    assert_eq!(hr, S_OK);
    assert_ne!(data[0], 0xffff_ffff, "the first dword is written");
    assert_eq!(data[1], 0xffff_ffff, "nothing past dwSize is written");
    lock().objects.remove(&q);
    lock().queries.remove(&q);
}
