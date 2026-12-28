//! A ReadFile through a duplicate that waits for a download: closing the duplicate meanwhile
//! comes after it, as file_fetch_tests.rs has it for the file's own handle. Both handles name
//! one file object (Microsoft's "DuplicateHandle function (handleapi.h)": "the current file
//! position is always the same for both handles").

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

const ME: u32 = 0xffff_ffff; // GetCurrentProcess()
const OUT: u32 = 0x2100;
const BUF: u32 = 0x3000;
const COUNT: u32 = 0x2ff0;

/// Another guest thread running `f` (it runs while this one waits with the turn handed over).
fn other_thread(f: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || crate::gil::thread_body(ticket, f))
}

struct Fixture {
    ctx: Context,
    path: std::path::PathBuf,
    data: Vec<u8>,
    own: HANDLE,
    dup: HANDLE,
}

/// A 4096-byte file of a pattern, opened to read, and a duplicate of its handle.
fn fixture(tag: &str) -> Fixture {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    crate::gil::first_thread();
    let data: Vec<u8> = (0..4096u32).map(|i| (i * 7) as u8).collect();
    let path = std::env::temp_dir().join(format!("winapi-dupfetch-{}-{tag}", std::process::id()));
    std::fs::write(&path, &data).unwrap();
    let file = host::fs::OpenOptions::new().read(true).open(&path).unwrap();
    let own = lock().objects.add(Object::File(file.into()));
    let made = DuplicateHandle(&mut ctx, ME, own.to_raw(), ME, OUT, 0, false, 2);
    assert!(made, "setup: duplicate: {}", last_error());
    let dup = HANDLE::from_raw(ctx.memory.read::<u32>(OUT));
    Fixture {
        ctx,
        path,
        data,
        own,
        dup,
    }
}

/// All 4096 bytes through the duplicate, the download taking 300 ms.
fn slow_read(f: &mut Fixture) -> bool {
    host::fs::simulate_slow_fetch(300);
    ReadFile(
        &mut f.ctx,
        f.dup,
        Ptr::new(BUF),
        4096,
        Ptr::new(COUNT),
        Ptr::new(0),
    )
}

/// The other thread closes the duplicate during the wait: the read returns all of its bytes.
#[test]
fn a_close_of_the_duplicate_waits_for_its_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_close_of_the_duplicate_waits_for_its_read"
        ),
        || {
            let mut f = fixture("close");
            let closed = Arc::new(AtomicU32::new(0));
            let (c, dup) = (closed.clone(), f.dup);
            let t = other_thread(move || {
                crate::gil::sleep(50);
                let ok = CloseHandle(&mut context(), dup);
                c.store(if ok { 1 } else { 2 }, SeqCst);
            });
            let ok = slow_read(&mut f);
            let error = last_error();
            crate::gil::blocking(|| t.join().unwrap());
            let _ = std::fs::remove_file(&f.path);
            assert_eq!(closed.load(SeqCst), 1, "setup: the duplicate was closed");
            assert!(ok, "the read: error {error}");
            assert_eq!(f.ctx.memory.read::<u32>(COUNT), 4096, "bytes read");
            let got = crate::guest::bytes(&f.ctx.memory, BUF, 4096)
                .unwrap()
                .to_vec();
            assert_eq!(got, f.data);
            assert!(CloseHandle(&mut f.ctx, f.own));
        },
    );
}
