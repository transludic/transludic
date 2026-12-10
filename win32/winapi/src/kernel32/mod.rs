mod apc;
mod console;
mod console_wine;
mod cp1252_bestfit;
pub(crate) use cp1252_bestfit::unicode_to_cp1252_best_fit;
mod datetime_format;
#[cfg(test)]
mod datetime_format_tests;
mod dbcs;
#[cfg(test)]
mod dbcs_tests;
#[cfg(test)]
mod lstrcatw_tests;
mod dll;
mod env;
mod event;
mod extra;
mod file;
mod fls;
mod format_msg;
mod heap;
mod legacy;
mod load_module;
mod locale;
mod locale_data;
mod memstatus_wine;
mod misc;
pub(crate) mod ms_sort_table;
pub(crate) mod ms_sort;
mod nls;
pub mod osversion;
mod process;
mod resource;
mod seh;
mod sort;
mod state;
mod strings;
mod sync;
mod system;
mod thread;
mod time;
mod vista;
mod wide;

pub use apc::*;
pub use console::*;
pub use datetime_format::*;
pub use dbcs::*;
pub use dll::*;
pub use env::*;
pub use event::*;
pub use extra::*;
pub use file::*;
pub use fls::*;
pub use format_msg::*;
pub use heap::*;
pub use legacy::*;
pub use load_module::*;
pub use locale::*;
pub use misc::*;
pub use nls::*;
pub use process::*;
pub use resource::*;
pub use seh::*;
pub use state::{Lock, State, init_state, lock, mappings};
pub use strings::*;
pub use sync::*;
pub use system::*;
pub use thread::*;
pub use time::*;
pub use vista::*;
pub use wide::*;

mod unimpl;
pub use unimpl::*;

#[cfg(test)]
mod locale_tests;
#[cfg(test)]
mod tests_sweep;
#[cfg(test)]
mod tests_sweep2;
#[cfg(test)]
mod tests_sweep3;
#[cfg(test)]
mod wine_ported_tests;
