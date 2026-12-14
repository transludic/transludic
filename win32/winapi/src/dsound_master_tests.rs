//! The primary buffer's SetVolume and SetPan scale the whole mix (issue 1781), as Wine's
//! PrimaryBufferImpl_SetVolume/SetPan set the device's channel volumes (dlls/dsound/primary.c).
//! Amplitudes are DirectSound's: 100ths of a dB, -600 is 10^(-600/2000) = 0.501.

use super::edge_tests::buffer;
use super::*;
use crate::test_util::in_own_process;

fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

#[test]
fn master_volume_and_pan_scale_the_mix() {
    in_own_process(
        concat!(module_path!(), "::master_volume_and_pan_scale_the_mix"),
        || {
            init();
            // No primary: unscaled.
            assert_eq!(lock().master_gains(), (1.0, 1.0));
            let mut p = buffer(0, 2, 16);
            p.primary = true;
            p.volume = -600;
            lock().buffers.insert(0x7100, p);
            let (l, r) = lock().master_gains();
            assert!((l - 0.501).abs() < 0.001 && (r - 0.501).abs() < 0.001);
            assert_eq!(
                samples(&host_bytes(&[(10000.0, -10000.0)], (l, r))),
                [5011, -5011]
            );
            // Panned right by 6 dB: the left channel drops.
            if let Some(p) = lock().buffers.get_mut(&0x7100) {
                p.volume = 0;
                p.pan = 600;
            }
            let (l, r) = lock().master_gains();
            assert!((l - 0.501).abs() < 0.001 && r == 1.0);
            // DSBVOLUME_MIN mutes.
            if let Some(p) = lock().buffers.get_mut(&0x7100) {
                p.volume = DSBVOLUME_MIN;
            }
            let g = lock().master_gains();
            assert_eq!(samples(&host_bytes(&[(30000.0, 30000.0)], g)), [0, 0]);
        },
    );
}
