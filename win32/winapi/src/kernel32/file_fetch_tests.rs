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
            let h = lock().objects.add(Object::File(file.into()));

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
                during >= 3,
                "the mixer thread ran {during} times during a 300 ms read"
            );
        },
    );
}

/// Another guest thread running `f` (it runs while this one waits with the turn handed over).
fn other_thread(f: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || crate::gil::thread_body(ticket, f))
}

/// A 4096-byte file of a pattern, opened to read; the test's context, its data and the handle.
fn fixture(tag: &str) -> (Context, std::path::PathBuf, Vec<u8>, crate::HANDLE) {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
    let ctx = context();
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::gil::first_thread();
    let data: Vec<u8> = (0..4096u32).map(|i| (i * 7) as u8).collect();
    let path = std::env::temp_dir().join(format!("winapi-fetch-{}-{tag}", std::process::id()));
    std::fs::write(&path, &data).unwrap();
    let file = host::fs::OpenOptions::new().read(true).open(&path).unwrap();
    let h = lock().objects.add(Object::File(file.into()));
    (ctx, path, data, h)
}

/// The read waits for a download with the turn handed over while another thread closes the
/// handle: Windows serializes a handle's I/O, so the close waits for the read, which returns
/// all it read (red before the review fix: the read failed with ERROR_INVALID_HANDLE, its
/// bytes dropped).
#[test]
fn a_close_during_the_wait_waits_for_the_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_close_during_the_wait_waits_for_the_read"
        ),
        || {
            let (mut ctx, path, data, h) = fixture("close");
            let closed = Arc::new(AtomicU32::new(0));
            let close_ms = Arc::new(AtomicU32::new(0));
            let start = std::time::Instant::now();
            let (c, cm) = (closed.clone(), close_ms.clone());
            let t = other_thread(move || {
                crate::gil::sleep(50);
                let ok = CloseHandle(&mut context(), h);
                cm.store(start.elapsed().as_millis() as u32, SeqCst);
                c.store(if ok { 1 } else { 2 }, SeqCst);
            });
            host::fs::simulate_slow_fetch(300);
            let ok = ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                4096,
                Ptr::new(COUNT),
                Ptr::new(0),
            );
            crate::gil::blocking(|| t.join().unwrap());
            let _ = std::fs::remove_file(&path);
            assert!(
                ok,
                "the read (error {})",
                crate::kernel32::GetLastError(&mut ctx)
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4096);
            let got = crate::guest::bytes(&ctx.memory, BUF, 4096)
                .unwrap()
                .to_vec();
            assert_eq!(got, data);
            assert!(
                close_ms.load(SeqCst) >= 200,
                "the close waited for the 300 ms read (closed at {} ms)",
                close_ms.load(SeqCst)
            );
            assert_eq!(closed.load(SeqCst), 1, "then closed the handle");
        },
    );
}

/// Another thread's seek during the wait comes after the read (red before the review fix: the
/// read went back to where it was, so the seek was undone).
#[test]
fn a_seek_during_the_wait_comes_after_the_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_seek_during_the_wait_comes_after_the_read"
        ),
        || {
            let (mut ctx, path, data, h) = fixture("seek");
            let t = other_thread(move || {
                crate::gil::sleep(50);
                let at = SetFilePointer(
                    &mut context(),
                    h,
                    2000,
                    Ptr::new(0),
                    Ok(MoveMethod::FILE_BEGIN),
                );
                assert_eq!(at, 2000);
            });
            host::fs::simulate_slow_fetch(300);
            let ok = ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                4096,
                Ptr::new(COUNT),
                Ptr::new(0),
            );
            crate::gil::blocking(|| t.join().unwrap());
            let at = SetFilePointer(&mut ctx, h, 0, Ptr::new(0), Ok(MoveMethod::FILE_CURRENT));
            let _ = std::fs::remove_file(&path);
            assert!(ok);
            let got = crate::guest::bytes(&ctx.memory, BUF, 4096)
                .unwrap()
                .to_vec();
            assert_eq!(got, data, "the read's bytes are from where it started");
            assert_eq!(at, 2000, "the other thread's seek stands");
        },
    );
}

/// An open that waits for a download (the web reads a small file whole when it's opened) waits
/// before CreateFile's share check: two opens that share nothing, one of them during the
/// other's wait, can't both succeed (red before the review fix: the waiting open had passed
/// its check before the wait, then opened beside the other).
#[test]
fn an_open_waiting_for_a_download_is_share_checked_after_the_wait() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_open_waiting_for_a_download_is_share_checked_after_the_wait"
        ),
        || {
            let (_ctx, path, _data, h) = fixture("share");
            lock().objects.remove(h);
            // (By its name in the current directory: a guest path.)
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let other = Arc::new(AtomicU32::new(0));
            let (o, n) = (other.clone(), name.clone());
            let t = other_thread(move || {
                crate::gil::sleep(50);
                let h2 = create_file(
                    &n,
                    0x8000_0000,
                    CreationDisposition::OPEN_EXISTING,
                    0,
                    Some(0),
                );
                o.store(if h2.is_null_or_invalid() { 2 } else { 1 }, SeqCst);
            });
            host::fs::simulate_slow_open(300);
            let h1 = create_file(
                &name,
                0x8000_0000,
                CreationDisposition::OPEN_EXISTING,
                0,
                Some(0),
            );
            crate::gil::blocking(|| t.join().unwrap());
            let _ = std::fs::remove_file(&path);
            let opened = [!h1.is_null_or_invalid(), other.load(SeqCst) == 1];
            assert_eq!(
                opened.iter().filter(|&&o| o).count(),
                1,
                "exactly one of two opens sharing nothing succeeds: {opened:?}"
            );
        },
    );
}

/// Another thread's ReadFileEx (at its OVERLAPPED's offset) during the wait comes after the
/// read, whose bytes are from where it started (red before round 2: ReadFileEx took the plain
/// kernel32 lock, moved the position, and the read resumed from there).
#[test]
fn a_read_file_ex_during_the_wait_comes_after_the_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_read_file_ex_during_the_wait_comes_after_the_read"
        ),
        || {
            let (mut ctx, path, data, h) = fixture("readex");
            let t = other_thread(move || {
                crate::gil::sleep(50);
                let mut c = context();
                c.memory.write::<[u32; 5]>(0x5000, [0, 0, 2000, 0, 0]);
                assert!(super::super::ReadFileEx(
                    &mut c, h, 0x6000, 100, 0x5000, 0x1234
                ));
            });
            host::fs::simulate_slow_fetch(300);
            let ok = ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                4096,
                Ptr::new(COUNT),
                Ptr::new(0),
            );
            crate::gil::blocking(|| t.join().unwrap());
            let _ = std::fs::remove_file(&path);
            assert!(ok);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4096);
            let got = crate::guest::bytes(&ctx.memory, BUF, 4096)
                .unwrap()
                .to_vec();
            assert_eq!(got, data, "the read's bytes are from where it started");
        },
    );
}
