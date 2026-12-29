//! Releasing IDirectSound destroys the buffers made on it, playing or still referenced (issue
//! 1777). Expected behaviour is Wine's: dlls/dsound/dsound.c DirectSoundDevice_Release ("It is
//! allowed to release this object even when buffers are playing": secondarybuffer_destroy for
//! each, then DSOUND_PrimaryDestroy).

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;
const DS2: u32 = 0x2180;
const OUT: u32 = 0x2010;

/// A live buffer at `addr` made on `ds` (playing or not; samples outside the dsound heap, so
/// none are freed).
fn make(ds: u32, addr: u32, playing: bool) -> u32 {
    insert_test_buffer_with(addr, DSBCAPS_FLAGS::empty(), playing);
    if let Some(b) = lock().buffers.get_mut(&addr) {
        b.addr = 0;
    }
    device::adopt(ds, addr);
    addr
}

/// A 4800-byte 16-bit mono buffer made by CreateSoundBuffer on `ds`.
fn create(ctx: &mut Context, ds: u32) -> u32 {
    let fmt: [u16; 9] = [1, 1, 0x5622, 0, 0xac44, 0, 2, 16, 0];
    for (i, v) in fmt.iter().enumerate() {
        ctx.memory.write::<u16>(0x2400 + 2 * i as u32, *v);
    }
    ctx.memory
        .write::<[u32; 9]>(0x2300, [36, 0, 4800, 0, 0x2400, 0, 0, 0, 0]);
    assert_eq!(
        IDirectSound::CreateSoundBuffer(ctx, ds, 0x2300, OUT, 0),
        DS_OK
    );
    ctx.memory.read::<u32>(OUT)
}

fn alive(b: u32) -> bool {
    lock().buffers.contains_key(&b)
}

#[test]
fn release_destroys_its_buffers_only() {
    in_own_process(
        concat!(module_path!(), "::release_destroys_its_buffers_only"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            // As dsound_ds8_3d_tests: a process heap for the buffers' objects.
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe {
                *std::ptr::addr_of_mut!(IDirectSoundBuffer::VTABLE) = 0x5400;
            }
            device::register(DS, true);
            device::register(DS2, true);
            let primary = make(DS, 0x7100, false);
            set_test_primary(primary);
            device::set_primary(DS, primary);
            let playing = make(DS, 0x7200, true);
            let held = make(DS, 0x7300, false);
            let other = make(DS2, 0x7400, false);
            // Made by CreateSoundBuffer and DuplicateSoundBuffer: adopted by them.
            let created = create(ctx, DS);
            assert_eq!(
                IDirectSound::DuplicateSoundBuffer(ctx, DS, created, OUT),
                DS_OK
            );
            let dup = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectSoundBuffer::AddRef(ctx, held), 2);
            // A reference left: nothing goes.
            assert_eq!(IDirectSound::AddRef(ctx, DS), 2);
            assert_eq!(IDirectSound::Release(ctx, DS), 1);
            assert!(
                [primary, playing, held, created, dup]
                    .into_iter()
                    .all(alive)
            );
            assert_eq!(IDirectSound::Release(ctx, DS), 0);
            for b in [primary, playing, held, created, dup] {
                assert!(!alive(b), "{b:#x} outlived its device");
            }
            // Another device's buffer stays.
            assert!(alive(other));
            // A buffer the program released first is off its device's list.
            assert_eq!(IDirectSoundBuffer::Release(ctx, other), 0);
            assert!(!alive(other));
            assert_eq!(IDirectSound::Release(ctx, DS2), 0);
        },
    );
}
