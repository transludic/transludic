// SPDX-License-Identifier: Apache-2.0
//! SetStreamSourceFreq (instancing).

use super::*;
use crate::test_util::{context, in_own_process};

/// SetStreamSourceFreq's rules, as wined3d's: INSTANCEDATA with INDEXEDDATA, INSTANCEDATA on
/// stream 0 and a zero divider are invalid calls; the flags and the frequency's 23 bits are
/// kept; Get returns them.
#[test]
fn stream_source_freq() {
    in_own_process(concat!(module_path!(), "::stream_source_freq"), || {
        let mut ctx = context();
        let (idx, inst) = (STREAMSOURCE_INDEXEDDATA, STREAMSOURCE_INSTANCEDATA);
        assert_eq!(stream_freq(0, idx | 40), Some(idx | 40));
        assert_eq!(stream_freq(1, inst | 1), Some(inst | 1));
        assert_eq!(stream_freq(0, inst | 1), None);
        assert_eq!(stream_freq(1, idx | inst | 1), None);
        assert_eq!(stream_freq(1, 0), None);
        assert_eq!(stream_freq(16, 1), None);
        assert_eq!(stream_freq(2, 0x1fff_ffff), Some(0x7f_ffff));
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 1, inst | 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 0, inst | 1),
            D3DERR_INVALIDCALL
        );
        let out = 0x2000;
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 1, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), inst | 1);
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 16, out),
            D3DERR_INVALIDCALL
        );
    });
}
