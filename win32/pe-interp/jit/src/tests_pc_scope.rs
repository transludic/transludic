//! tests_exec::pc_scope: the x87 PC force set for a test with SERIAL held around it, so no other
//! JIT test runs under a force it didn't set; serial() nested in it; the force a holder that
//! exited inside one left put back by the next serial(); and no jit test taking the runtime's
//! own scope (its mutex before SERIAL).

use std::sync::mpsc;
use std::time::Duration;

use crate::tests_exec::{pc_scope, serial};

/// The force with no pc_scope live (SERIAL held, so none is).
fn default_force() -> u16 {
    let _s = serial();
    runtime::x87_pc_force()
}

#[test]
fn a_pc_scope_holds_serial_and_nests_it() {
    let want = default_force();
    let flipped = if want == 0 { 0x200 } else { 0 };
    let (tx, rx) = mpsc::channel();
    {
        let _pc = pc_scope(want != 0);
        assert_eq!(runtime::x87_pc_force(), flipped, "set");
        // Nested on this thread: no wait, and its drop frees nothing.
        drop(serial());
        let _again = serial();
        let other = std::thread::spawn(move || {
            let _s = serial();
            tx.send(runtime::x87_pc_force()).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "another test's serial() ran inside the pc_scope"
        );
        assert_eq!(runtime::x87_pc_force(), flipped, "changed inside the scope");
        drop(_again);
        drop(_pc);
        other.join().unwrap();
    }
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(60)).unwrap(),
        want,
        "the other test saw the force put back"
    );
}

#[test]
fn a_pc_scope_after_serial_keeps_it() {
    let want = default_force();
    let s = serial();
    {
        let _pc = pc_scope(want != 0);
        assert_ne!(runtime::x87_pc_force(), want);
    }
    assert_eq!(runtime::x87_pc_force(), want, "put back");
    drop(s);
}

#[test]
fn serial_puts_back_the_force_a_dead_pc_scope_left() {
    let want = default_force();
    // A test that exits inside its pc_scope without dropping it (a panic through compiled code
    // skips the drop): SERIAL is left to a dead thread, and the force flipped.
    std::thread::spawn(move || std::mem::forget(pc_scope(want != 0)))
        .join()
        .unwrap();
    let _s = serial();
    assert_eq!(runtime::x87_pc_force(), want, "the force not put back");
}

#[test]
fn no_jit_test_takes_the_runtime_scope() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut bad = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name == "tests_pc_scope.rs" {
            continue;
        }
        if std::fs::read_to_string(&p)
            .unwrap()
            .contains(concat!("runtime::", "x87_pc_scope("))
        {
            bad.push(name);
        }
    }
    assert!(
        bad.is_empty(),
        "runtime::x87_pc_scope in {bad:?}: use tests_exec::pc_scope (SERIAL first)"
    );
}
