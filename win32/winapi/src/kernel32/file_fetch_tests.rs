//! A ReadFile that waits for a download (the web: bytes the page hasn't fetched yet) hands the
//! turn over while it waits, as a blocking read on Windows blocks only its own thread (issue
//! 1880: COMI's waveOut thread starved while its program thread read over the network).

use super::*;
use crate::test_util::{context, in_own_process};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

const BUF: u32 = 0x3000;
const COUNT: u32 = 0x2ff0;

/// The waveOut mixer thread's loop (winmm wave.rs thread_proc): it tops the host stream up, then
/// waits ~20 ms with the turn handed over, needing the turn back each time.
fn mixer(passes: Arc<AtomicU32>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            while !stop.load(SeqCst) {
                passes.fetch_add(1, SeqCst);
                crate::gil::sleep(10);
            }
        })
    })
}

/// Red before issue 1880's fix: the 300 ms read held the turn and the mixer ran at most once.
#[test]
fn a_read_waiting_for_a_download_lets_the_mixer_thread_run() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_read_waiting_for_a_download_lets_the_mixer_thread_run"
        ),
        || {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(20));
                eprintln!("deadlocked");
                std::process::exit(3);
            });
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::gil::first_thread();
            let data: Vec<u8> = (0..4096u32).map(|i| (i * 7) as u8).collect();
            let path =
                std::env::temp_dir().join(format!("winapi-fetch-{}-slow", std::process::id()));
            std::fs::write(&path, &data).unwrap();
            let file = host::fs::OpenOptions::new().read(true).open(&path).unwrap();
            let h = lock().objects.add(Object::File(file));

            let (passes, stop) = (
                Arc::new(AtomicU32::new(0)),
                Arc::new(AtomicBool::new(false)),
            );
            let t = mixer(passes.clone(), stop.clone());
            crate::gil::sleep(30);

            host::fs::simulate_slow_fetch(300);
            let before = passes.load(SeqCst);
            let ok = ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                4096,
                Ptr::new(COUNT),
                Ptr::new(0),
            );
            let during = passes.load(SeqCst) - before;

            stop.store(true, SeqCst);
            crate::gil::blocking(|| t.join().unwrap());
            let _ = std::fs::remove_file(&path);
            assert!(ok);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4096);
            let got = crate::guest::bytes(&ctx.memory, BUF, 4096)
                .unwrap()
                .to_vec();
            assert_eq!(got, data, "the read's bytes, after the wait");
            assert!(
                during >= 10,
                "the mixer thread ran {during} times during a 300 ms read"
            );
        },
    );
}
