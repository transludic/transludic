//! Second review of lane/vulkan-calls (deusex-web issue 3490): the line for a fault in host code.
use super::*;
use std::process::Command;

/// A fault inside malloc or free, as a driver that wrote over the heap causes it, ends the run too:
/// the interrupted function holds the heap's lock, so a handler that allocates waits for ever
/// (signal-safety(7): neither malloc nor stdio is async-signal-safe).
#[test]
fn a_fault_in_the_hosts_heap_ends_the_run() {
    const CHILD: &str = "VK1_REVIEW2_HEAP";
    if std::env::var_os(CHILD).is_some() {
        // The signal stack that a program's threads have. (On the smaller one of Rust's threads the
        // handler of a debug build may run out of stack, which ends the test too.)
        let _stack = host::stack::install_altstack().unwrap();
        // Safety: this process is made to be broken: a block's size says that the next one lies
        // where no memory is.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
            // Each thread keeps a few small blocks that malloc gives it without the lock: none left.
            for size in (24..1040).step_by(16) {
                (0..8).for_each(|_| assert!(!libc::malloc(size).is_null()));
            }
            let block = libc::malloc(0x3000).cast::<u64>();
            let size = block.sub(1);
            // The low three bits: what kind of block it is.
            size.write(0x3000_0000_0000 | (size.read() & 7));
            libc::free(block.cast());
        }
        eprintln!("went on");
        std::process::exit(0);
    }
    let o = Command::new("timeout")
        .args(["--signal=KILL", "10"])
        .arg(std::env::current_exe().unwrap())
        .args([
            "direct::tests_review2::a_fault_in_the_hosts_heap_ends_the_run",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    use std::os::unix::process::ExitStatusExt;
    let said = String::from_utf8_lossy(&o.stderr);
    // (timeout kills itself with the signal it sent; a shell shows 137.)
    let hung = o.status.signal() == Some(libc::SIGKILL) || o.status.code() == Some(137);
    assert!(!hung && !said.contains("went on"), "{o:?}");
    assert!(
        o.status.signal() == Some(libc::SIGSEGV) || o.status.code() == Some(139),
        "not the fault that is meant: {o:?}"
    );
    // The line, whole: the fault is in malloc's own code, and no builtin runs.
    let line = said.lines().find(|l| l.starts_with("THESEUS_FAIL "));
    let line = line.unwrap_or_else(|| panic!("no line: {o:?}"));
    assert!(
        line.contains("\"at\":\"host code libc")
            && line.ends_with("\"last\":\"none on this thread\"}"),
        "{line}"
    );
}
