//! The primary buffer has no IDirectSoundBuffer8: QueryInterface for it is E_NOINTERFACE with
//! the out-pointer NULLed, through either vtable (Wine's dlls/dsound/tests/dsound8.c:504 and
//! :1002-1005, attribution only; Wine: primary.c PrimaryBufferImpl_QueryInterface), and as
//! Wine's own answer it isn't counted as a faked interface.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn primary_has_no_buffer8() {
    in_own_process(concat!(module_path!(), "::primary_has_no_buffer8"), || {
        let mut ctx = context();
        let (primary, secondary, riid, out) = (0x3100, 0x3200, 0x3000, 0x3020);
        dsound::insert_test_buffer(primary);
        dsound::insert_test_buffer(secondary);
        dsound::set_test_primary(primary);
        // IID_IDirectSoundBuffer8 {6825A449-7524-4D82-920F-50E36AB3AB1E}.
        ctx.memory.write::<[u8; 16]>(
            riid,
            [
                0x49, 0xa4, 0x25, 0x68, 0x24, 0x75, 0x82, 0x4d, 0x92, 0x0f, 0x50, 0xe3, 0x6a, 0xb3,
                0xab, 0x1e,
            ],
        );
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(buffer_query(&mut ctx, primary, riid, out), E_NOINTERFACE);
        assert_eq!(ctx.memory.read::<u32>(out), 0, "dsound8.c:1005");
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            dsound::IDirectSoundBuffer::QueryInterface(&mut ctx, primary, riid, out),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert!(
            !crate::faked::snapshot()
                .iter()
                .any(|s| s.2.contains("IDirectSoundBuffer::QueryInterface")),
            "Wine's answer, not a fake"
        );
        // A secondary DS8 buffer still is its own IDirectSoundBuffer8.
        assert_eq!(buffer_query(&mut ctx, secondary, riid, out), S_OK);
        assert_eq!(ctx.memory.read::<u32>(out), secondary);
    });
}
