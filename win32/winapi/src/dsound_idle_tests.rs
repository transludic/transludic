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

/// Bytes the host plays in `ms` (16-bit stereo at HOST_RATE), rounded up.
fn bytes_in_ms(ms: u32) -> u32 {
    (u64::from(ms) * u64::from(HOST_RATE * HOST_FRAME_BYTES)).div_ceil(1000) as u32
}

/// Wait for the host to play the queue below `below` bytes. Headless (test_util's context) there
/// is no audio device: the queue drains by the host's clock (host::Drain, whole ms), so this
/// waits on the queue itself, not a fixed sleep (issue 2569). The 60 s bound is only a hang
/// guard for a queue that never drains.
fn wait_until_played(below: u32) {
    let start = std::time::Instant::now();
    while queued() >= below {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(60),
            "the host played none in 60 s: queue {} of {below}",
            queued()
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Pump, then check it filled the host's queue to its target (less than a frame short). The
/// queue keeps draining by the clock after the pump's last look, more so on a loaded machine
/// (buildq: nice 10, CPUWeight=1) that descheduled this thread in between (issue 2569): what
/// can have played from before the pump to after the check is allowed for, plus a ms for the
/// clock's whole ms. A pump that didn't fill leaves the queue short by what played before it
/// as well, which the callers make tens of ms.
fn pump_fills(ctx: &mut Context, what: &str) {
    let target = target_queue_bytes();
    let before = host::host().time();
    pump(ctx);
    let q = queued();
    let ms = host::host().time().wrapping_sub(before) + 1;
    assert!(
        !lock().stream().is_open(),
        "headless: the host's queue drains by the clock"
    );
    assert!(
        q + HOST_FRAME_BYTES + bytes_in_ms(ms) > target,
        "{what}: queue {q} of {target}, {ms} ms"
    );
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
            pump_fills(ctx, "filled while playing");
            let target = target_queue_bytes();

            // The program releases its last buffer: the output plays on, on silence.
            assert_eq!(IDirectSoundBuffer::Release(ctx, 0x7200), 0);
            assert!(lock().buffers.is_empty());
            for _ in 0..3 {
                // 60 ms played, as the sleep this was: well over what pump_fills allows for.
                wait_until_played(target.saturating_sub(bytes_in_ms(60)));
                pump_fills(ctx, "idle device");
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
            // The pump runs the timer only between chunks, so only once the host has played some.
            wait_until_played(target_queue_bytes());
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
