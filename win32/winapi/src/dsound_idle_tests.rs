//! A device's output runs while the device is open: once its last buffer is gone (or none
//! plays) the mixer feeds silence, keeping the host's queue at its target as a sound card's DMA
//! keeps playing, instead of leaving the page's player to run dry for good (soundfix web A/B on
//! COMI: 60123 underruns once its buffers went). Releasing the last device lets the stream go.

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;

fn queued() -> u32 {
    lock().stream().queued_bytes()
}

#[test]
fn idle_device_keeps_the_queue_at_its_target() {
    in_own_process(
        concat!(
            module_path!(),
            "::idle_device_keeps_the_queue_at_its_target"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            device::register(DS, true);
            // A device made but never played opens no output.
            pump(ctx);
            assert!(lock().stream.is_none(), "no stream before anything played");

            insert_test_buffer_with(0x7200, DSBCAPS_FLAGS::empty(), true);
            if let Some(b) = lock().buffers.get_mut(&0x7200) {
                b.addr = 0;
            }
            device::adopt(DS, 0x7200);
            pump(ctx);
            let target = target_queue_bytes();
            assert!(queued() + HOST_FRAME_BYTES > target, "filled while playing");

            // The program releases its last buffer: the output plays on, on silence.
            assert_eq!(IDirectSoundBuffer::Release(ctx, 0x7200), 0);
            assert!(lock().buffers.is_empty());
            for _ in 0..3 {
                std::thread::sleep(std::time::Duration::from_millis(60));
                assert!(queued() < target, "the host played some");
                pump(ctx);
                assert!(
                    queued() + HOST_FRAME_BYTES > target,
                    "idle device: queue {} of {target}",
                    queued()
                );
            }
            // The mixer thread's top-up takes the same test (a host stream that plays: the
            // page's ring, a real device; the null device here doesn't).
            assert!(
                !idle(&lock(), device::any_open()),
                "mixer thread: idle device fed"
            );

            // The last device released: its output ends, the stream is let go.
            assert_eq!(IDirectSound::Release(ctx, DS), 0);
            assert!(lock().stream.is_none(), "stream let go with its device");
            pump(ctx);
            assert!(
                lock().stream.is_none(),
                "nothing reopens it while no device is open"
            );
        },
    );
}

/// A timer callback run between pump's chunks that releases the last device (and with it the
/// buffers and the stream): the pump stops there rather than open a stream nothing feeds.
#[test]
fn device_released_by_a_timer_mid_pump_opens_no_stream() {
    in_own_process(
        concat!(
            module_path!(),
            "::device_released_by_a_timer_mid_pump_opens_no_stream"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            device::register(DS, true);
            insert_test_buffer_with(0x7200, DSBCAPS_FLAGS::empty(), true);
            if let Some(b) = lock().buffers.get_mut(&0x7200) {
                b.addr = 0;
            }
            device::adopt(DS, 0x7200);
            pump(ctx);
            assert!(lock().stream.is_some(), "playing: a stream");
            std::thread::sleep(std::time::Duration::from_millis(60));
            crate::winmm::add_test_audio_timer(0x7300_0001, crate::test_util::CALLBACK_A);
            let calls = std::rc::Rc::new(std::cell::Cell::new(0));
            let c = calls.clone();
            crate::test_util::ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    c.set(c.get() + 1);
                    if c.get() == 1 {
                        assert_eq!(IDirectSound::Release(ctx, DS), 0);
                    }
                }))
            });
            pump(ctx);
            crate::test_util::ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert!(calls.get() >= 1, "the timer ran in the pump");
            assert!(
                lock().buffers.is_empty() && !device::any_open(),
                "device and buffers gone"
            );
            assert!(
                lock().stream.is_none(),
                "the pump reopened a stream nothing feeds"
            );
        },
    );
}
