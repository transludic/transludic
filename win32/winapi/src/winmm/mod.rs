use std::sync::{Mutex, MutexGuard};

mod time;
pub use time::*;
#[cfg(test)]
mod pause_tests;
mod wave;
pub use wave::*;
mod misc;
pub use misc::*;
mod play_sound;
pub use play_sound::*;
mod joy;
mod mmio;
pub use joy::*;
pub use mmio::*;

#[derive(Default)]
pub struct State {
    timers: Vec<Timer>,
    next_timer_id: u32,
    wave: Option<wave::State>,
}

static STATE: Mutex<State> = Mutex::new(State {
    timers: Vec::new(),
    next_timer_id: 0,
    wave: None,
});

pub fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap()
}

mod unimpl;
pub use unimpl::*;
mod errtext_wine;
mod mmio_wine;
pub use mmio_wine::*;
mod mci_err;
pub use mci_err::*;
mod mci_texts;
mod nodev;
#[cfg(test)]
mod tests_do_nothing_logged;
pub use nodev::*;

#[cfg(test)]
#[path = "period_tests.rs"]
mod period_tests;

#[cfg(test)]
#[path = "tests_playsound_async.rs"]
mod tests_playsound_async;

#[cfg(test)]
#[path = "tests_mcistring.rs"]
mod tests_mcistring;

#[cfg(test)]
#[path = "tests_mci_texts.rs"]
mod tests_mci_texts;

#[cfg(test)]
#[path = "tests_mci_sysinfo.rs"]
mod tests_mci_sysinfo;

#[cfg(test)]
#[path = "tests_midi_in.rs"]
mod tests_midi_in;

#[cfg(test)]
#[path = "tests_sndplaysound.rs"]
mod tests_sndplaysound;
