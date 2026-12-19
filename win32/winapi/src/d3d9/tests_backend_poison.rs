//! BACKEND poisoned by a panic while held (backend.rs backend_lock): every path recovers it, and
//! a Reset (recreate) still replaces the backend rather than keeping the old one.
// provenance: clean

use super::*;
use crate::test_util::in_own_process;

#[test]
fn reset_after_a_poisoning_panic_replaces_the_backend() {
    in_own_process(
        concat!(
            module_path!(),
            "::reset_after_a_poisoning_panic_replaces_the_backend"
        ),
        || {
            // Safety: the test's own process, before anything reads the environment.
            unsafe { std::env::set_var("THESEUS_D3D9_CS", "0") };
            init(1, 64, 64);
            let Some(made) = backend_lock().as_mut().map(|b| {
                b.skipped = 12345;
                b.skipped
            }) else {
                eprintln!("no GL context here: skipped");
                return;
            };
            assert_eq!(made, 12345);
            let poisoner = std::thread::spawn(|| {
                let _g = BACKEND.lock();
                panic!("poison BACKEND");
            });
            assert!(poisoner.join().is_err());
            assert!(BACKEND.is_poisoned());
            // init on an existing backend keeps it...
            init(1, 64, 64);
            assert_eq!(backend_lock().as_ref().map(|b| b.skipped), Some(12345));
            // ...and a Reset makes a new one.
            recreate(1, 64, 64);
            assert_eq!(backend_lock().as_ref().map(|b| b.skipped), Some(0));
        },
    );
}
