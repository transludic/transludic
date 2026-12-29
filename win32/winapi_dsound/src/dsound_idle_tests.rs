//! A device's output runs while the device is open: once its last buffer is gone (or none
//! plays) the mixer feeds silence, keeping the host's queue at its target as a sound card's DMA
//! keeps playing, instead of leaving the page's player to run dry for good (soundfix web A/B on
//! COMI: 60123 underruns once its buffers went). Releasing the last device lets the stream go.

use super::*;
use crate::test_util::context;
use std::time::Duration;

const DS: u32 = 0x2100;

fn queued() -> u32 {
    lock()
        .stream
        .as_ref()
        .expect("output stream")
        .queued_bytes()
}

/// The virtual host drains only when we advance it. Reading queued_bytes advances
/// 1 µs per query, well under a whole millisecond across all the pumps in this test.
fn pump_fills(ctx: &mut Context, what: &str) {
    pump(ctx);
    assert_eq!(queued(), target_queue_bytes(), "{what}");
}

#[test]
fn idle_device_keeps_the_queue_at_its_target() {
    test_clock::run(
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
            pump_fills(ctx, "filled while playing");
            assert!(host::vclock::on() && !lock().stream().is_open());
            let target = target_queue_bytes();

            // The program releases its last buffer: the output plays on, on silence.
            assert_eq!(IDirectSoundBuffer::Release(ctx, 0x7200), 0);
            assert!(lock().buffers.is_empty());
            for _ in 0..3 {
                // 60 ms is a whole number of stereo frames at 44.1 kHz.
                host::vclock::advance(Duration::from_millis(60));
                assert_eq!(queued(), target - 2646 * HOST_FRAME_BYTES, "60 ms played");
                pump_fills(ctx, "idle device");
            }
            // A freeze can empty the entire queue (issue 2112). Even then an open
            // device plays on, and the next pump must refill it from empty.
            host::vclock::advance(Duration::from_secs(120));
            assert_eq!(queued(), 0);
            pump_fills(ctx, "idle device after an underrun");
            // A 1 ms drain consumes 44.1 frames. Refill only the 44 whole frames:
            // the fractional shortfall reads as one byte and must not cause an overfill.
            host::vclock::advance(Duration::from_millis(1));
            assert_eq!(queued(), target - 177);
            pump(ctx);
            assert_eq!(queued(), target - 1, "idle refill stops within one frame");
            pump(ctx);
            assert_eq!(queued(), target - 1, "a partial frame is no room to mix");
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
    test_clock::run(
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
            pump_fills(ctx, "playing");
            winmm_leaf::winmm::add_test_audio_timer(0x7300_0001, crate::test_util::CALLBACK_A);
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
            // No chunk to mix while full. A millisecond of playback makes room for one.
            pump(ctx);
            assert_eq!(calls.get(), 0, "timer ran on a full queue");
            host::vclock::advance(Duration::from_millis(1));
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
