//! Headless (THESEUS_HEADLESS), a thread other than SDL's waits for host input (issue 962): Wine's
//! tests create windows and pump messages on threads of their own.
use super::{Host, MainThread};
use crate::{Message, SingleThreader};

#[test]
fn headless_wait_on_another_thread_returns_a_message_that_does_nothing() {
    // SDL isn't set up: a wait that reached it would fail too.
    let host = Host {
        main_thread: SingleThreader::new(MainThread {
            headless: true,
            buttons: Default::default(),
        }),
        headless: true,
    };
    let msg = std::thread::scope(|s| s.spawn(|| host.wait()).join())
        .expect("wait panicked (SingleThreader::get on another thread)");
    assert!(matches!(msg, Some(Message::ViewScroll(0, 0))));
}
