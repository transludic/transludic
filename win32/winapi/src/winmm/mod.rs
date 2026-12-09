use std::sync::{Mutex, MutexGuard};

mod time;
pub use time::*;
mod wave;
pub use wave::*;
mod misc;
pub use misc::*;
mod joy;
mod mmio;
pub use joy::*;
pub use mmio::*;

#[derive(Default)]
pub struct State {
    timers: Vec<Timer>,
    next_timer_id: u32,
    wave: Option<wave::State>,
    mmio: Option<mmio::State>,
}

impl State {
    /// The mmio file table, created on first use (a `static` can't build the
    /// map up front).
    pub fn mmio(&mut self) -> &mut mmio::State {
        self.mmio.get_or_insert_with(Default::default)
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    timers: Vec::new(),
    next_timer_id: 0,
    wave: None,
    mmio: None,
});

pub fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap()
}

mod unimpl;
pub use unimpl::*;
mod errtext_wine;
mod nodev;
pub use nodev::*;
