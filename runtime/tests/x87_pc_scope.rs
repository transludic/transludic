//! `x87_pc_scope` (fpu_pc.rs): sets the process-wide precision control force for its life,
//! restores the previous value when dropped, even by a panic, and keeps other scopes out.

use std::sync::mpsc;
use std::time::Duration;

#[test]
fn a_scope_sets_restores_and_excludes() {
    assert_eq!(runtime::x87_pc_force(), 0x200, "PC = 24 ignored by default");
    {
        let _pc = runtime::x87_pc_scope(true);
        assert_eq!(runtime::x87_pc_force(), 0);
        // Another thread's scope waits for this one.
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            let _pc = runtime::x87_pc_scope(false);
            tx.send(runtime::x87_pc_force()).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "not excluded"
        );
        assert_eq!(runtime::x87_pc_force(), 0, "changed under the scope");
        drop(_pc);
        assert_eq!(rx.recv().unwrap(), 0x200);
        t.join().unwrap();
    }
    assert_eq!(runtime::x87_pc_force(), 0x200, "not restored");
    // A panic in a scope still restores it, and the lock is usable after.
    let r = std::panic::catch_unwind(|| {
        let _pc = runtime::x87_pc_scope(true);
        panic!("in the scope");
    });
    assert!(r.is_err());
    assert_eq!(runtime::x87_pc_force(), 0x200, "not restored on unwinding");
    let _pc = runtime::x87_pc_scope(true);
    assert_eq!(runtime::x87_pc_force(), 0);
}
