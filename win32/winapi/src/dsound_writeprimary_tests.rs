//! Locking the primary buffer (issue 1782). Expected values are Wine's
//! (dlls/dsound/primary.c PrimaryBufferImpl_Lock: below DSSCL_WRITEPRIMARY
//! DSERR_PRIOLEVELNEEDED; dlls/dsound/tests/dsound.c test_primary_secondary locks the primary
//! only at DSSCL_WRITEPRIMARY). Under DSSCL_WRITEPRIMARY we refuse, logged with faked!
//! ("primary buffer Lock under DSSCL_WRITEPRIMARY"), where Wine hands out its device buffer.

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;

#[test]
fn primary_lock_needs_writeprimary_then_is_refused_loudly() {
    in_own_process(
        concat!(
            module_path!(),
            "::primary_lock_needs_writeprimary_then_is_refused_loudly"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0x40_0000, 0..0);
            init();
            device::register(DS, true);
            let primary = 0x7100;
            insert_test_buffer_with(primary, DSBCAPS_FLAGS::PRIMARYBUFFER, false);
            set_test_primary(primary);
            device::set_primary(DS, primary);
            let lock_it = |ctx: &mut Context| {
                IDirectSoundBuffer::Lock(
                    ctx,
                    primary,
                    0,
                    0,
                    0x2400,
                    0x2404,
                    0,
                    0,
                    DSBLOCK::ENTIREBUFFER,
                )
            };
            assert_eq!(lock_it(ctx), DSERR_PRIOLEVELNEEDED);
            assert_eq!(IDirectSound::SetCooperativeLevel(ctx, DS, 0, 2), DS_OK);
            assert_eq!(lock_it(ctx), DSERR_PRIOLEVELNEEDED);
            assert_eq!(
                IDirectSound::SetCooperativeLevel(ctx, DS, 0, DSSCL_WRITEPRIMARY),
                DS_OK
            );
            assert_eq!(lock_it(ctx), DSERR_UNSUPPORTED);
            assert_eq!(ctx.memory.read::<u32>(0x2400), 0, "no pointer handed out");
        },
    );
}

/// Issue 1783: GetCaps(NULL) is DSERR_INVALIDPARAM (Wine: buffer.c IDirectSoundBufferImpl_GetCaps),
/// with guest address 0 neither read nor written.
#[test]
fn buffer_get_caps_null() {
    let mut ctx = context();
    let ctx = &mut ctx;
    insert_test_buffer_with(0x7300, DSBCAPS_FLAGS::empty(), false);
    ctx.memory.write::<u32>(0, 0x1234_5678);
    assert_eq!(
        IDirectSoundBuffer::GetCaps(ctx, 0x7300, 0),
        DSERR_INVALIDPARAM
    );
    assert_eq!(ctx.memory.read::<u32>(0), 0x1234_5678);
}
