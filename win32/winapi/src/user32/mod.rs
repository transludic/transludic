mod dde;
mod dialog;
mod display;
mod extra;
mod input;
mod legacy;
mod msgbox_ex;
mod message;
mod misc;
pub(crate) mod paint;
mod rect;
mod text;
mod resource;
pub(crate) mod script;
mod window;
#[cfg(test)]
mod wine_tests;
mod wnd;

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

pub use dde::*;
pub use dialog::*;
pub use display::*;
pub use extra::*;
pub use input::*;
pub use legacy::*;
pub use message::*;
pub use misc::*;
pub use msgbox_ex::*;
pub use rect::*;
pub use text::*;
pub use resource::*;
pub use window::*;
pub use wnd::*;

use crate::HANDLE;

pub type HWND = HANDLE;
pub type HMENU = u32;
pub type HINSTANCE = u32;
pub type HCURSOR = u32;
pub type HICON = u32;
pub type HACCEL = u32;

pub struct State {
    pub wndclass: RefCell<Option<WndClass>>,
    pub window: RefCell<Option<Rc<RefCell<Window>>>>,
    message_queue: RefCell<MessageQueue>,
    pub input: RefCell<Input>,
    pub windows: RefCell<Windows>,
    /// Live Direct3D devices and the window each presents to (window.rs set_device_window).
    pub devices_3d: RefCell<std::collections::BTreeMap<u32, u32>>,
}

// TODO: reuse locking pattern from kernel32
// XXX sdl is not thread-safe so we cannot put it in a Mutex anyway, argh
struct StaticState(OnceCell<State>);
unsafe impl Sync for StaticState {}

static STATE: StaticState = StaticState(OnceCell::new());

pub fn state() -> &'static State {
    STATE.0.get_or_init(|| State {
        window: Default::default(),
        wndclass: Default::default(),
        message_queue: Default::default(),
        input: Default::default(),
        windows: Default::default(),
        devices_3d: Default::default(),
    })
}

mod legacy_stubs;
pub use legacy_stubs::*;
mod unimpl;
pub use unimpl::*;
