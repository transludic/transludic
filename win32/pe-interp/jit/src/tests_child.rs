//! A test's child process with a time limit. A test that runs compiled code in a process of its
//! own looks for faults that may also show as an endless loop: that has to fail with a message, not
//! hold up the whole run. tc's tests include this file too.

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Reads `from` to its end in a thread; what it has so far is in the buffer.
fn collect(
    mut from: impl Read + Send + 'static,
) -> (std::thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>) {
    let all = Arc::new(Mutex::new(Vec::new()));
    let to = all.clone();
    let thread = std::thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(n @ 1..) = from.read(&mut part) {
            to.lock().unwrap().extend_from_slice(&part[..n]);
        }
    });
    (thread, all)
}

/// `Command::output` with a limit: past it the child is ended, and `test` fails with the limit and
/// the child's output so far.
pub(crate) fn output(c: &mut Command, test: &str, limit: Duration) -> Output {
    let start = Instant::now();
    let mut child = (c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
    .spawn()
    .unwrap_or_else(|e| panic!("{test}: {e}"));
    let (out, stdout) = collect(child.stdout.take().unwrap());
    let (err, stderr) = collect(child.stderr.take().unwrap());
    let taken = |all: &Mutex<Vec<u8>>| std::mem::take(&mut *all.lock().unwrap());
    loop {
        let status = child.try_wait().unwrap();
        if let Some(status) = status.filter(|_| out.is_finished() && err.is_finished()) {
            return Output {
                status,
                stdout: taken(&stdout),
                stderr: taken(&stderr),
            };
        }
        if start.elapsed() > limit {
            if status.is_none() {
                child.kill().unwrap();
                child.wait().unwrap();
            }
            // Not to the pipes' end: a process the child started may hold them.
            panic!(
                "{test}: its child process wasn't done after {limit:?} and was ended. Its output so far:\n{}{}",
                String::from_utf8_lossy(&taken(&stdout)),
                String::from_utf8_lossy(&taken(&stderr))
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn a_child_that_does_not_end_fails_its_test() {
    let sh = |script: &str| {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    };
    let o = output(
        &mut sh("echo out; echo err >&2; exit 3"),
        "ends",
        Duration::from_secs(60),
    );
    assert_eq!(
        (o.status.code(), &o.stdout[..], &o.stderr[..]),
        (Some(3), &b"out\n"[..], &b"err\n"[..])
    );
    let start = Instant::now();
    let e = std::panic::catch_unwind(|| {
        output(
            &mut sh("echo before; exec sleep 60"),
            "stays",
            Duration::from_secs(1),
        )
    })
    .unwrap_err();
    let e = e.downcast_ref::<String>().unwrap();
    assert!(
        e.starts_with("stays: ") && e.contains("1s") && e.contains("before"),
        "{e}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "the child was waited for"
    );
}
