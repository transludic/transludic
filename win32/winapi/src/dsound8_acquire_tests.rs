//! Issue 1365: a DSBCAPS_LOCDEFER buffer reports DSBSTATUS_LOCSOFTWARE only once it is placed,
//! by AcquireResources or Play. Expected values from Windows, ported from Wine's
//! dlls/dsound/tests/dsound8.c test_AcquireResources 1898-1910 (status 0 before, a todo_wine
//! in Wine; DSBSTATUS_LOCSOFTWARE after).

use super::*;
use crate::test_util::{context, in_own_process};

const LOCSOFTWARE: u32 = 0x10;

fn status(ctx: &mut Context, buffer: u32) -> u32 {
    let out = 0x3f00;
    ctx.memory.write::<u32>(out, 0xffff);
    assert_eq!(
        dsound::IDirectSoundBuffer::GetStatus(ctx, buffer, out),
        S_OK
    );
    ctx.memory.read::<u32>(out)
}

#[test]
fn deferred_buffer_is_placed_by_acquire_resources() {
    in_own_process(
        concat!(module_path!(), "::deferred_buffer_is_placed_by_acquire_resources"),
        || {
            let mut ctx = context();
            let deferred = 0x3100;
            dsound::insert_test_buffer_with(deferred, dsound::DSBCAPS_FLAGS::LOCDEFER, false);
            assert_eq!(status(&mut ctx, deferred), 0, "dsound8.c:1902");
            assert_eq!(
                IDirectSoundBuffer8::AcquireResources(&mut ctx, deferred, 0, 0, 0),
                S_OK
            );
            assert_eq!(status(&mut ctx, deferred), LOCSOFTWARE, "dsound8.c:1910");
        },
    );
}

#[test]
fn deferred_buffer_is_placed_by_play() {
    in_own_process(
        concat!(module_path!(), "::deferred_buffer_is_placed_by_play"),
        || {
            let mut ctx = context();
            let (deferred, plain) = (0x3100, 0x3200);
            dsound::insert_test_buffer_with(deferred, dsound::DSBCAPS_FLAGS::LOCDEFER, false);
            dsound::insert_test_buffer_with(plain, dsound::DSBCAPS_FLAGS::empty(), false);
            assert_eq!(
                dsound::IDirectSoundBuffer::Play(&mut ctx, deferred, 0, 0, 0),
                S_OK
            );
            assert_eq!(
                dsound::IDirectSoundBuffer::Stop(&mut ctx, deferred),
                S_OK
            );
            assert_eq!(status(&mut ctx, deferred), LOCSOFTWARE);
            // Not deferred: no location bit either way.
            assert_eq!(
                IDirectSoundBuffer8::AcquireResources(&mut ctx, plain, 0, 0, 0),
                S_OK
            );
            assert_eq!(status(&mut ctx, plain), 0);
        },
    );
}
