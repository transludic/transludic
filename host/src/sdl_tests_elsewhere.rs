//! A window and input on SDL's thread (not headless), a guest worker thread polling or waiting for
//! host input (issue 1588: the Curse of Monkey Island demo's input thread calls GetCursorPos): the
//! worker never reaches SDL, whose event queue is the main thread's alone.
use super::{Host, MainThread};
use crate::{Message, SingleThreader};

fn windowed() -> Host {
    Host {
        main_thread: SingleThreader::new(MainThread {
            headless: false,
            buttons: Default::default(),
        }),
        headless: false,
    }
}

#[test]
fn windowed_poll_on_another_thread_returns_nothing() {
    // SDL isn't set up: a poll that reached it would fail too.
    let host = windowed();
    let msg = std::thread::scope(|s| s.spawn(|| host.poll()).join())
        .expect("poll panicked (SingleThreader::get on another thread)");
    assert!(msg.is_none());
}

#[test]
fn windowed_wait_on_another_thread_returns_a_message_that_does_nothing() {
    let host = windowed();
    let msg = std::thread::scope(|s| s.spawn(|| host.wait()).join())
        .expect("wait panicked (SingleThreader::get on another thread)");
    assert!(matches!(msg, Some(Message::ViewScroll(0, 0))));
}
