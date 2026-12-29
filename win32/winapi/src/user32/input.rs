// SPDX-License-Identifier: Apache-2.0
// async_out_of_range_is_zero restates Wine's test data (found by the provenance review, issue 628
// follow-up); the rest is this project's.
// Wine 12.0-rc1 dlls/user32/tests/input.c:
//   Copyright 2003 Rein Klazes
//   Copyright 2019 Remi Bernon for CodeWeavers
//! Global input state.
//!
//! There is one source of input events — the host message pump in message.rs —
//! and several consumers: window messages (WM_KEYDOWN etc), the polling APIs
//! (GetKeyState/GetAsyncKeyState), and DirectInput. They all read the state
//! maintained here, so they can never disagree about which keys are down.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::collections::VecDeque;

use runtime::Context;

use crate::user32::{WM, lock};

/// "Key is down" bit, both in GetKeyState's result and in a DirectInput device
/// state array.
pub const KEY_DOWN: u8 = 0x80;
/// "Key is toggled on" bit of GetKeyState's result (caps lock and friends).
const KEY_TOGGLED: u8 = 0x01;
/// VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, in DIMOUSESTATE's order (left, right, middle).
const MOUSE_BUTTON_KEYS: [u8; 3] = [0x01, 0x02, 0x04];

/// DirectInput drops new events while a device's buffer is full (see EventBuffer::push). Apps ask
/// for a size via DIPROP_BUFFERSIZE; this caps what we'll honor so an app that
/// never drains its buffer can't grow us without bound.
const MAX_BUFFER_SIZE: usize = 1024;

/// One buffered device event, in the shape IDirectInputDevice::GetDeviceData
/// reports: an offset within the device's data format plus its new value.
#[derive(Clone, Copy)]
pub struct DeviceEvent {
    /// Offset of the changed object within the device data format. For a
    /// keyboard that is the DirectInput scan code; for a mouse, the axis or
    /// button offset within DIMOUSESTATE.
    pub ofs: u32,
    pub data: u32,
    /// Host time in milliseconds.
    pub time: u32,
    /// DirectInput hands out a monotonic sequence number per event.
    pub sequence: u32,
}

pub const MOUSE_BUTTONS: usize = 4;

/// The standard c_dfDIMouse data format. DirectInput identifies an object by
/// its byte offset within this, which is what buffered events carry.
#[repr(C)]
pub struct DIMOUSESTATE {
    pub lX: i32,
    pub lY: i32,
    pub lZ: i32,
    pub rgbButtons: [u8; MOUSE_BUTTONS],
}

const MOUSE_AXIS_X: u32 = std::mem::offset_of!(DIMOUSESTATE, lX) as u32;
const MOUSE_AXIS_Y: u32 = std::mem::offset_of!(DIMOUSESTATE, lY) as u32;
const MOUSE_BUTTON_0: u32 = std::mem::offset_of!(DIMOUSESTATE, rgbButtons) as u32;

pub struct Mouse {
    /// Cursor position in client coordinates.
    pub x: i32,
    pub y: i32,
    /// How far the host's pointer is past (x, y), where ClipCursor holds the cursor: the
    /// motion of its next position is measured from the pointer, not the held cursor. (0, 0)
    /// without a clip, and after the program or a relative motion placed the cursor.
    pub(super) host_ahead: (i32, i32),
    /// Movement accumulated since DirectInput last read it. DirectInput mice
    /// report relative motion, so reading resets this.
    dx: i32,
    dy: i32,
    /// Button state, indexed as DIMOUSESTATE::rgbButtons: left, right, middle.
    pub buttons: [u8; MOUSE_BUTTONS],
    /// False until the first host mouse event, so the initial position doesn't
    /// register as a jump.
    have_position: bool,
    /// ShowCursor's display counter: the cursor shows while it is >= 0.
    pub show_count: i32,
    /// The program moved the cursor (SetCursorPos) since it last showed it: with the cursor
    /// hidden, that is a program re-centering it to read relative motion (see `drives_own`).
    pub warped: bool,
    /// Where the program's own cursor is, as far as MouseTo knows: set by MouseTo, forgotten
    /// on other motion (see MessageQueue::cursor_to).
    pub own_cursor: Option<(i32, i32)>,
    /// Where the last WM_MOUSEMOVE of a MouseTo path for such a cursor was, while no other move
    /// has followed: the next path starts there, since the program counts from it. It may lie
    /// past a clip, which holds `x` and `y`.
    pub path_end: Option<(i32, i32)>,
    /// The program has a DirectInput mouse acquired (dinput Acquire/Unacquire): it may draw its
    /// cursor from the relative motion GetDeviceState reports (Hitman: Blood Money).
    pub dinput: bool,
    /// GetDeviceState reads queued ahead of the open motion (dx/dy), oldest first: motion closed
    /// off for a read of its own (`segment`), and button reports (`buttons_first`).
    segments: std::collections::VecDeque<Read>,
    /// The buttons GetDeviceState last reported, reported again while motion that was queued
    /// before them is still to come (`take_state`).
    reported: [u8; MOUSE_BUTTONS],
    /// Buttons pressed since GetDeviceState last reported the buttons as they are, so a press
    /// held back (above) and released meanwhile is still seen once.
    pressed: [u8; MOUSE_BUTTONS],
    /// The read after the last segment reports the buttons held back too: the cursor rests
    /// over its target for a read before a click (menus act on what the cursor hovered).
    settle: bool,
}

/// A GetDeviceState read queued in Mouse::segments.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Read {
    /// This motion, with the buttons as last reported.
    Motion((i32, i32)),
    /// No motion, with these buttons (from then on the buttons reported).
    Buttons([u8; MOUSE_BUTTONS]),
}

impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            x: 0,
            y: 0,
            host_ahead: (0, 0),
            dx: 0,
            dy: 0,
            buttons: [0; MOUSE_BUTTONS],
            have_position: false,
            show_count: 0,
            warped: false,
            own_cursor: None,
            path_end: None,
            dinput: false,
            segments: Default::default(),
            reported: [0; MOUSE_BUTTONS],
            pressed: [0; MOUSE_BUTTONS],
            settle: false,
        }
    }
}

impl Mouse {
    /// Consume the accumulated relative motion, as a read of a relative-axis
    /// device does.
    pub fn take_motion(&mut self) -> (i32, i32) {
        while let Some(read) = self.segments.pop_front() {
            match read {
                Read::Motion(motion) => return motion,
                Read::Buttons(b) => self.reported = b,
            }
        }
        let motion = (self.dx, self.dy);
        self.dx = 0;
        self.dy = 0;
        motion
    }

    /// A GetDeviceState read: the motion (one segment at a time) and the buttons. While motion
    /// queued before a button change is still to come, the buttons stay as last reported, so a
    /// tap clicks where its motion ends, not where a segment leaves the cursor.
    pub fn take_state(&mut self) -> ((i32, i32), [u8; MOUSE_BUTTONS]) {
        match self.segments.pop_front() {
            Some(Read::Motion(motion)) => {
                self.settle = true;
                return (motion, self.reported);
            }
            Some(Read::Buttons(b)) => {
                self.settle = false;
                self.reported = b;
                return ((0, 0), b);
            }
            None => {}
        }
        if std::mem::take(&mut self.settle) {
            return (self.take_motion(), self.reported);
        }
        for i in 0..MOUSE_BUTTONS {
            self.reported[i] = self.buttons[i] | self.pressed[i];
        }
        self.pressed = [0; MOUSE_BUTTONS];
        (self.take_motion(), self.reported)
    }

    /// Close off the motion so far: GetDeviceState reports it alone, and the motion after it
    /// at the next read.
    pub fn segment(&mut self) {
        if (self.dx, self.dy) != (0, 0) {
            self.segments.push_back(Read::Motion((self.dx, self.dy)));
            self.dx = 0;
            self.dy = 0;
        }
    }

    /// New motion is coming: if reads are still queued (a MouseTo's way to its target, see
    /// MessageQueue::cursor_to) and a button changed since, the program reads the change before
    /// the new motion: the cursor rests over the target for a read, then the press, then the
    /// release if it came too, each a read of its own. Otherwise the click would be reported
    /// with (or after) the new motion, wherever that takes the cursor: a touch's tap, then the
    /// cursor parked in the corner (web/host.ts park) before a slow program read the click.
    fn buttons_first(&mut self) {
        if self.segments.is_empty() && !self.settle {
            return;
        }
        let expected = self
            .segments
            .iter()
            .rev()
            .find_map(|r| match r {
                Read::Buttons(b) => Some(*b),
                Read::Motion(_) => None,
            })
            .unwrap_or(self.reported);
        let mut seen = self.buttons;
        for i in 0..MOUSE_BUTTONS {
            seen[i] |= self.pressed[i];
        }
        if seen == expected && self.buttons == expected {
            return;
        }
        self.segment();
        self.segments.push_back(Read::Motion((0, 0)));
        self.segments.push_back(Read::Buttons(seen));
        if self.buttons != seen {
            self.segments.push_back(Read::Buttons(self.buttons));
        }
        self.pressed = [0; MOUSE_BUTTONS];
    }

    /// The buttons held, as host::MouseButton.
    pub fn held(&self) -> host::MouseButton {
        let mut buttons = host::MouseButton::empty();
        // Indexed as DIMOUSESTATE::rgbButtons: left, right, middle.
        for (held, b) in self.buttons.iter().zip([
            host::MouseButton::Left,
            host::MouseButton::Right,
            host::MouseButton::Middle,
        ]) {
            if *held != 0 {
                buttons |= b;
            }
        }
        buttons
    }

    /// The cursor at (x, y), kept inside a window of `size`, with the buttons held as they are.
    pub fn at_in(&self, x: i32, y: i32, (w, h): (u32, u32)) -> host::MouseMessage {
        host::MouseMessage {
            // (max(0): a window 0 pixels wide must not make clamp panic, min > max.)
            x: x.clamp(0, (w as i32 - 1).max(0)) as u32,
            y: y.clamp(0, (h as i32 - 1).max(0)) as u32,
            button: host::MouseButton::empty(),
            buttons: self.held(),
            time: None,
        }
    }

    /// The cursor at (x, y), kept inside the window, with the buttons held as they are.
    pub fn at(&self, x: i32, y: i32) -> host::MouseMessage {
        self.at_in(
            x,
            y,
            crate::user32::host_window_size().unwrap_or((640, 480)),
        )
    }

    /// The cursor moved by (dx, dy) from where it is, kept inside a window of `size`.
    pub fn moved_in(&self, dx: i32, dy: i32, size: (u32, u32)) -> host::MouseMessage {
        // (Saturating: a motion that would overflow is clamped to the window anyway.)
        self.at_in(self.x.saturating_add(dx), self.y.saturating_add(dy), size)
    }

    /// The cursor moved by (dx, dy) from where it is, kept inside the window, with the
    /// buttons held as they are.
    pub fn moved(&self, dx: i32, dy: i32) -> host::MouseMessage {
        self.moved_in(
            dx,
            dy,
            crate::user32::host_window_size().unwrap_or((640, 480)),
        )
    }

    /// Whether the program draws its own cursor from relative motion: it hid the system
    /// cursor and re-centers it (SetCursorPos), reading how far each WM_MOUSEMOVE is from
    /// there, as UE1's WinDrv does while it has the mouse captured.
    /// THESEUS_CURSOR_ABSOLUTE=1 says the program doesn't, although it looks so: StarCraft hides
    /// the system cursor and centers it once, then draws its own at each WM_MOUSEMOVE's position.
    pub fn drives_own(&self) -> bool {
        static ABSOLUTE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            host::env_var("THESEUS_CURSOR_ABSOLUTE").as_deref() == Some("1")
        });
        self.show_count < 0 && self.warped && !*ABSOLUTE
    }

    /// The pointer is at (x, y) as of now (MessageQueue::rebase): the tracked cursor goes there
    /// with no relative motion, and unlike `warp` the program didn't move it.
    pub fn rebase(&mut self, x: i32, y: i32) {
        self.x = x;
        self.y = y;
        self.host_ahead = (0, 0);
        self.have_position = true;
        self.own_cursor = None;
        self.path_end = None;
    }

    /// Keep the cursor inside the clip rect (ClipCursor), with no relative motion: what it held
    /// back stays in `host_ahead`. `origin`: window.rs canvas_origin_in, of the same lock hold.
    pub fn hold(&mut self, origin: (i32, i32)) {
        let (x, y) = super::cursor_clip::hold_canvas(origin, self.x, self.y);
        self.host_ahead = (
            self.host_ahead.0.saturating_add(self.x.saturating_sub(x)),
            self.host_ahead.1.saturating_add(self.y.saturating_sub(y)),
        );
        self.x = x;
        self.y = y;
    }

    /// Where the host's pointer is: the cursor, or past it by what the clip holds back.
    pub fn pointer(&self) -> (i32, i32) {
        (
            self.x.saturating_add(self.host_ahead.0),
            self.y.saturating_add(self.host_ahead.1),
        )
    }

    /// Move the tracked cursor without generating relative motion, so a
    /// SetCursorPos warp isn't mistaken for the user moving the mouse.
    pub fn warp(&mut self, x: i32, y: i32) {
        self.x = x;
        self.y = y;
        self.host_ahead = (0, 0);
        self.have_position = true;
        self.warped = true;
        self.path_end = None;
    }
}

/// A device's buffered event queue. Empty `buffer_size` means the app never
/// asked for buffered input, in which case DirectInput buffers nothing.
#[derive(Default)]
struct EventBuffer {
    events: VecDeque<DeviceEvent>,
    size: usize,
    overflowed: bool,
}

impl EventBuffer {
    /// Queue an event, unless the buffer is full: then the event is dropped and the buffer marked
    /// overflowed, and nothing more is queued until a read (not a peek) takes the events and
    /// clears the mark. The events kept are the oldest, so the press a program hasn't read yet
    /// isn't lost to later ones.
    // Wine: dlls/dinput/device.c queue_event (returns at once while This->overflow; a full queue
    // sets it and drops the event), dinput_device_GetDeviceData (a non-peek read clears it).
    // (Wine's ring holds one event fewer than DIPROP_BUFFERSIZE, next_pos == queue_tail meaning
    // full; this holds as many as asked.)
    fn push(&mut self, event: DeviceEvent) {
        if self.size == 0 || self.overflowed {
            return;
        }
        if self.events.len() >= self.size {
            self.overflowed = true;
            return;
        }
        self.events.push_back(event);
    }

    /// Take up to `max` events, oldest first. `peek` leaves them buffered, as
    /// DIGDD_PEEK asks. Returns the events plus whether an overflow happened
    /// since the last non-peeking read.
    fn take(&mut self, max: usize, peek: bool) -> (Vec<DeviceEvent>, bool) {
        let count = max.min(self.events.len());
        let overflowed = self.overflowed;
        if peek {
            return (
                self.events.iter().take(count).copied().collect(),
                overflowed,
            );
        }
        self.overflowed = false;
        (self.events.drain(..count).collect(), overflowed)
    }
}

/// How many of the first `max` buffered events one GetDeviceData read returns: all of them, unless
/// a key's (or mouse button's) release follows its press among them, when the read ends just
/// before that release; the release and what came after stay buffered, in order, for the next read.
///
/// Deliberately unlike Windows and Wine (dlls/dinput/device.c dinput_device_GetDeviceData returns
/// every queued event that fits). Seen with Hitman: Blood Money on the web at a few frames a
/// second (it reads with room for 256 events): a read returning a key's press and its release
/// together was ignored (the menu didn't move), and the same pair over two reads was taken. With
/// the release held back, the game's next read (8-30 ms later in its logs) returns it, and every
/// tap was taken. At 60 fps on Windows a tap's press and release hardly ever wait for the same
/// read; at our frame rates, and with an iPad's touch controls, many do. A program that reads
/// until the buffer is empty gets the release at its next call. Axes aren't split.
fn tap_split(events: &VecDeque<DeviceEvent>, max: usize, keyboard: bool) -> usize {
    let button = |ofs: u32| {
        keyboard
            || (MOUSE_BUTTON_0..MOUSE_BUTTON_0.saturating_add(MOUSE_BUTTONS as u32)).contains(&ofs)
    };
    let mut pressed: Vec<u32> = Vec::new();
    for (i, event) in events.iter().take(max).enumerate() {
        if !button(event.ofs) {
            continue;
        }
        if event.data & KEY_DOWN as u32 != 0 {
            pressed.push(event.ofs);
        } else if pressed.contains(&event.ofs) {
            return i;
        }
    }
    max
}

pub struct Input {
    /// Indexed by VK_* code, holding GetKeyState's KEY_DOWN|KEY_TOGGLED bits.
    /// The keyboard as of the last key message the app retrieved, which is what GetKeyState
    /// and TranslateMessage report on Windows. `keys` is the physical state, ahead of it
    /// when messages are queued (GetAsyncKeyState, DirectInput).
    msg_keys: [u8; 256],
    /// The character of the last VK_PACKET key-down retrieved, when KEYEVENTF_UNICODE input
    /// made it: TranslateMessage's WM_CHAR. The message itself carries only VK_PACKET (Windows:
    /// tests/input.c 1206-1213, KEY_MSG(WM_KEYDOWN, 0, VK_PACKET) then WM_CHAR(0x3c0)).
    packet_char: Option<u16>,
    keys: [u8; 256],
    /// The last system key was Alt going down, so its release is one too (note_key).
    alt_alone: bool,
    /// The message of the key noted last.
    last_key_message: WM,
    /// Indexed by DirectInput scan code, holding KEY_DOWN.
    dik: [u8; 256],
    /// Keys pressed since GetAsyncKeyState last reported them, by VK_* code: Wine's 0x40
    /// "pressed since last asked" bit of the desktop key state (see async_key_state).
    async_pressed: [bool; 256],
    /// Host time (ms) each key was last released, by VK_* code: how long a press latched in
    /// async_pressed may still read as down (ASYNC_LATCH_MS).
    async_released: [u32; 256],
    /// Presses so far of each DirectInput key (wrapping), by DIK code: a KeyLatch compares them
    /// with the counts it saw at its last read.
    dik_presses: [u32; 256],
    /// Host time (ms) each DirectInput key was last released, by DIK code (KeyLatch's expiry).
    dik_released: [u32; 256],
    keyboard_buffer: EventBuffer,
    mouse_buffer: EventBuffer,
    next_sequence: u32,
    pub mouse: Mouse,
    /// The inputs of the threads other than the main one (thread_input.rs).
    threads: super::thread_input::ThreadInputs,
}

impl Default for Input {
    fn default() -> Self {
        Input {
            msg_keys: [0; 256],
            packet_char: None,
            keys: [0; 256],
            alt_alone: false,
            last_key_message: WM::KEYDOWN,
            dik: [0; 256],
            async_pressed: [false; 256],
            async_released: [0; 256],
            dik_presses: [0; 256],
            dik_released: [0; 256],
            keyboard_buffer: Default::default(),
            mouse_buffer: Default::default(),
            next_sequence: 0,
            mouse: Default::default(),
            threads: Default::default(),
        }
    }
}

/// How long after its release a press GetAsyncKeyState hasn't yet reported still reads as down
/// (see Input::async_key_state).
const ASYNC_LATCH_MS: u32 = 2000;

/// One DirectInput keyboard device's view of the keys for GetDeviceState: a key pressed since
/// the device's last read reads as down at this read even if it was released meanwhile.
///
/// Deliberately unlike Windows (and Wine: dlls/dinput/keyboard.c keyboard_handle_event keeps only
/// the current state in device_state, which dinput_device_GetDeviceState copies out). There a
/// press shorter than the program's frame is missed by a program that reads the state once a
/// frame; at 60 fps that hardly happens, but at the few frames a second a loaded machine or an
/// iPad gives us, a quick tap (a touch control's) would be lost. So a key-down released before
/// this device's next read stays down for exactly that one read, then reads up. Two taps between
/// reads read as one press (down once, then up): polled state can't show a count, and reporting
/// the second press on a later read would make it land late, which is worse than dropping it (a
/// late press overshoots: the player presses again). GetDeviceData still has both.
///
/// Each device keeps its own latch (Wine keeps a device_state per device), so one device's read
/// doesn't consume another's press.
pub struct KeyLatch {
    /// Input::dik_presses as of this device's last read (or Acquire).
    seen: [u32; 256],
}

impl Default for KeyLatch {
    fn default() -> Self {
        KeyLatch { seen: [0; 256] }
    }
}

impl KeyLatch {
    /// Forget presses so far: the device was (re)acquired, and Wine's dinput only sees the
    /// keyboard while acquired (keyboard_unacquire clears device_state).
    pub fn sync(&mut self, input: &Input) {
        self.seen = input.dik_presses;
    }

    /// The 256-byte keyboard state for one GetDeviceState read through this latch.
    /// A press older than ASYNC_LATCH_MS since its release isn't latched (a device left acquired
    /// but unread doesn't report keys tapped long ago).
    pub fn read(&mut self, input: &Input, now: u32) -> [u8; 256] {
        let mut state = input.dik;
        for (((key, seen), presses), released) in state
            .iter_mut()
            .zip(self.seen.iter())
            .zip(input.dik_presses.iter())
            .zip(input.dik_released.iter())
        {
            if seen != presses && now.wrapping_sub(*released) <= ASYNC_LATCH_MS {
                if *key == 0 {
                    crate::faked::faked!(
                        kind: "differs",
                        "dinput",
                        "GetDeviceState reported a key released since the last read as down (Wine reports it up)"
                    );
                }
                *key = KEY_DOWN;
            }
        }
        self.seen = input.dik_presses;
        state
    }
}

/// Maps a side-specific virtual key (VK_LSHIFT) to the generic one (VK_SHIFT),
/// and to the opposite side's key. Window messages carry the generic code,
/// while the key state array holds both.
fn key_sides(vkey: u8) -> Option<(u8, u8)> {
    Some(match vkey {
        0xa0 => (0x10, 0xa1), // VK_LSHIFT -> VK_SHIFT, VK_RSHIFT
        0xa1 => (0x10, 0xa0),
        0xa2 => (0x11, 0xa3), // VK_LCONTROL -> VK_CONTROL, VK_RCONTROL
        0xa3 => (0x11, 0xa2),
        0xa4 => (0x12, 0xa5), // VK_LMENU -> VK_MENU, VK_RMENU
        0xa5 => (0x12, 0xa4),
        _ => return None,
    })
}

/// VK_PACKET: a character typed with no key (SendInput KEYEVENTF_UNICODE).
pub const VK_PACKET: u8 = 0xe7;

/// What a queued key message brings into the key state when the program retrieves it, besides
/// its wParam and lParam (Input::retrieved_key).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct KeyExtra {
    /// The side-specific key (VK_LSHIFT..VK_RMENU) it presses or releases; the message names
    /// only VK_SHIFT, VK_CONTROL or VK_MENU, and its scan code doesn't decide the side for
    /// injected input. 0: none known (a posted key message), taken from lParam.
    pub side: u8,
    /// A VK_PACKET key-down's character (KEYEVENTF_UNICODE input).
    pub packet: Option<u16>,
}

impl KeyExtra {
    /// A host key's: its vkey is the side-specific one.
    pub fn of_key(key: &host::KeyMessage, packet: Option<u16>) -> KeyExtra {
        KeyExtra {
            side: if key_sides(key.vkey).is_some() {
                key.vkey
            } else {
                0
            },
            packet,
        }
    }
}

/// The virtual key a window message reports for this key: the generic code
/// where there is one.
pub fn message_vkey(vkey: u8) -> u8 {
    key_sides(vkey).map_or(vkey, |(generic, _)| generic)
}

/// Keys that toggle rather than just repeat: caps lock, num lock, scroll lock.
fn is_toggle_key(vkey: u8) -> bool {
    matches!(vkey, 0x14 | 0x90 | 0x91)
}

impl Input {
    /// The physical state of a key (GetAsyncKeyState).
    pub fn key_state(&self, vkey: u8) -> u8 {
        self.keys[vkey as usize]
    }

    pub fn key_down(&self, vkey: u8) -> bool {
        self.keys[vkey as usize] & KEY_DOWN != 0
    }

    /// A key's state as of the messages retrieved so far (GetKeyState).
    pub fn msg_key_state(&self, vkey: u8) -> u8 {
        self.msg_keys[vkey as usize]
    }

    /// SetKeyboardState: the states as the program gives them.
    pub fn set_msg_keys(&mut self, keys: [u8; 256]) {
        self.msg_keys = keys;
    }

    /// The desktop's (physical) state of every key as Wine's desktop keystate holds it: down and
    /// toggled bits, and 0x40 for a press GetAsyncKeyState hasn't yet reported.
    fn desktop_keys(&self) -> [u8; 256] {
        let mut keys = self.keys;
        for (key, pressed) in keys.iter_mut().zip(self.async_pressed.iter()) {
            if *pressed {
                *key |= 0x40;
            }
        }
        keys
    }

    /// Thread `thread_id` (not the main one) looked at its message queue, which makes it.
    pub fn thread_has_queue(&mut self, thread_id: u32) {
        let desktop = self.desktop_keys();
        self.threads.make_queue(thread_id, &desktop);
    }

    /// GetKeyState on thread `thread_id` (not the main one): its input's state after syncing
    /// it with the desktop's (thread_input.rs).
    pub fn thread_key_state(&mut self, thread_id: u32, vkey: u8) -> u8 {
        let desktop = self.desktop_keys();
        self.threads
            .key_state(thread_id, vkey, &desktop, &self.msg_keys)
    }

    /// GetKeyboardState on thread `thread_id` (not the main one): its input's state unsynced,
    /// all up for a thread with no queue.
    pub fn thread_keys(&self, thread_id: u32) -> [u8; 256] {
        self.threads.keys(thread_id, &self.msg_keys)
    }

    /// SetKeyboardState on thread `thread_id` (not the main one).
    pub fn set_thread_keys(&mut self, thread_id: u32, keys: [u8; 256]) {
        let desktop = self.desktop_keys();
        let main = super::thread_input::MainInput {
            keys: &mut self.msg_keys,
            cursor_count: &mut self.mouse.show_count,
        };
        self.threads.set_keys(thread_id, keys, &desktop, main);
    }

    /// ShowCursor on thread `thread_id`: the count of its input after the change.
    pub fn show_cursor(&mut self, thread_id: u32, is_main: bool, delta: i32) -> i32 {
        let desktop = self.desktop_keys();
        let main = super::thread_input::MainInput {
            keys: &mut self.msg_keys,
            cursor_count: &mut self.mouse.show_count,
        };
        self.threads
            .show_cursor(thread_id, is_main, delta, &desktop, main)
    }

    /// AttachThreadInput between two live threads, called on thread `current`.
    pub fn attach_thread_input(
        &mut self,
        threads: (u32, u32),
        attach: bool,
        current: u32,
        main_thread: u32,
    ) -> Result<(), super::thread_input::AttachError> {
        let desktop = self.desktop_keys();
        let main = super::thread_input::MainInput {
            keys: &mut self.msg_keys,
            cursor_count: &mut self.mouse.show_count,
        };
        self.threads
            .attach(threads, attach, current, main_thread, &desktop, main)
    }

    /// Tests: the main thread's input's key state, and how many other inputs there are.
    #[cfg(test)]
    pub fn main_keys_and_inputs(&self) -> ([u8; 256], usize) {
        (self.msg_keys, self.threads.input_count())
    }

    /// Thread `thread_id` (not the main one) ended: its queue goes from its input.
    pub fn thread_exited(&mut self, thread_id: u32) {
        let main = super::thread_input::MainInput {
            keys: &mut self.msg_keys,
            cursor_count: &mut self.mouse.show_count,
        };
        self.threads.thread_exited(thread_id, main);
    }

    /// The app took a message from the queue: a key message brings msg_keys up to it, and a
    /// mouse message (its MK_ flags) the mouse buttons'.
    pub fn retrieved(&mut self, message: u32, w_param: u32, l_param: u32) {
        self.retrieved_key(message, w_param, l_param, KeyExtra::default())
    }

    /// The character TranslateMessage gives the last VK_PACKET key-down retrieved: None when no
    /// KEYEVENTF_UNICODE input made it (a keybd_event(VK_PACKET) has none; tests/input.c 1566-1570).
    pub fn packet_char(&self) -> Option<u16> {
        self.packet_char
    }

    /// retrieved, for a queued key message that carries `extra`.
    pub fn retrieved_key(&mut self, message: u32, w_param: u32, l_param: u32, extra: KeyExtra) {
        if (WM::MOUSEMOVE as u32..=WM::MOUSEWHEEL as u32).contains(&message) {
            for (vkey, mk) in MOUSE_BUTTON_KEYS.into_iter().zip([0x1, 0x2, 0x10]) {
                let Some(state) = self.msg_keys.get_mut(vkey as usize) else {
                    continue;
                };
                *state = if w_param & mk != 0 {
                    *state | KEY_DOWN
                } else {
                    *state & !KEY_DOWN
                };
            }
            return;
        }
        let down = match message {
            m if m == WM::KEYDOWN as u32 || m == WM::SYSKEYDOWN as u32 => true,
            m if m == WM::KEYUP as u32 || m == WM::SYSKEYUP as u32 => false,
            _ => return,
        };
        let vkey = w_param as u8;
        if down && vkey == VK_PACKET {
            self.packet_char = extra.packet;
        }
        let repeat = l_param & (1 << 30) != 0 && down;
        let set = |keys: &mut [u8; 256], vkey: u8| {
            let Some(state) = keys.get_mut(vkey as usize) else {
                return;
            };
            if down && !repeat && is_toggle_key(vkey) {
                *state ^= KEY_TOGGLED;
            }
            if down {
                *state |= KEY_DOWN
            } else {
                *state &= !KEY_DOWN
            }
        };
        // The side of shift/ctrl/alt: the queued key's own, else from the scan code and extended
        // bit in lParam.
        let (scancode, extended) = ((l_param >> 16) as u8, l_param & (1 << 24) != 0);
        let own = key_sides(extra.side).filter(|&(generic, _)| generic == vkey);
        let side = match vkey {
            _ if own.is_some() => Some(extra.side),
            0x10 => Some(if scancode == 0x36 { 0xa1 } else { 0xa0 }),
            0x11 => Some(if extended { 0xa3 } else { 0xa2 }),
            0x12 => Some(if extended { 0xa5 } else { 0xa4 }),
            _ => None,
        };
        match side.and_then(|s| Some((s, key_sides(s)?.1))) {
            Some((side, other)) => {
                set(&mut self.msg_keys, side);
                let other_down = self
                    .msg_keys
                    .get(other as usize)
                    .is_some_and(|k| k & KEY_DOWN != 0);
                if down || !other_down {
                    set(&mut self.msg_keys, vkey);
                }
            }
            None => set(&mut self.msg_keys, vkey),
        }
    }

    /// The 256-byte array a DirectInput keyboard reports, as the keys physically are (a
    /// device's GetDeviceState reads it through its KeyLatch).
    pub fn dik_state(&self) -> &[u8; 256] {
        &self.dik
    }

    fn next_sequence(&mut self) -> u32 {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        sequence
    }

    // Wine: server/queue.c set_input_key_state, update_key_state (a desktop key-down sets
    // 0x80|0x40, auto-repeat included; a key-up clears 0x80 only, leaving 0x40 for
    // GetAsyncKeyState).
    fn set_key(&mut self, vkey: u8, down: bool, toggle: bool, now: u32) {
        let state = &mut self.keys[vkey as usize];
        if down {
            if toggle && is_toggle_key(vkey) {
                *state ^= KEY_TOGGLED;
            }
            *state |= KEY_DOWN;
            self.async_pressed[vkey as usize] = true;
        } else {
            *state &= !KEY_DOWN;
            if let Some(released) = self.async_released.get_mut(vkey as usize) {
                *released = now;
            }
        }
    }

    /// GetAsyncKeyState's result for `vkey` at host time `now`: 0x8000 while the key is down,
    /// 0x0001 when it was pressed since the last call for this key (that bit is cleared here).
    ///
    /// Wine: dlls/win32u/input.c NtUserGetAsyncKeyState, server/queue.c get_key_state (req->async
    /// returns the desktop key state and clears its 0x40 "pressed since" bit). Only 0x8000 and
    /// 0x0001 are reported: the toggle bit is GetKeyState's, not this one's.
    ///
    /// Deliberately unlike Windows: a press released before any GetAsyncKeyState call for the key
    /// saw it still reads as down (0x8001) on that first call, then up. Windows reports only the
    /// physical state, so a tap shorter than the program's frame is missed by a program that tests
    /// 0x8000 once a frame; at 60 fps on Windows that hardly happens, but at the few frames a
    /// second a loaded machine or an iPad gives us, a touch control's quick tap would be lost.
    /// The latch lasts ASYNC_LATCH_MS after the release, so a key tapped long ago on a screen
    /// that never asked about it doesn't read as down later.
    pub fn async_key_state(&mut self, vkey: u32, now: u32) -> u16 {
        // (A key outside 0..255 indexes nothing: 0, as Wine.)
        let i = vkey as usize;
        if i >= 256 {
            return 0;
        }
        let pressed = self.async_pressed.get_mut(i).is_some_and(std::mem::take);
        let down = self.keys.get(i).is_some_and(|k| k & KEY_DOWN != 0);
        let latched = pressed
            && self
                .async_released
                .get(i)
                .is_some_and(|&t| now.wrapping_sub(t) <= ASYNC_LATCH_MS);
        if latched && !down {
            crate::faked::faked!(
                kind: "differs",
                "user32",
                "GetAsyncKeyState reported a key released since the last call as down (Wine reports it up)"
            );
        }
        (if down || latched { 0x8000 } else { 0 }) | pressed as u16
    }

    /// A key went down or up. A buffered event's dwTimeStamp is when it happened, where the
    /// host knows (the page's event.timeStamp), not when it was taken: a key the page took late
    /// still carries its true press and release times.
    // Wine: dlls/dinput/keyboard.c keyboard_handle_event (queue_event with GetCurrentTime() as
    // the hook receives the key: on Windows, when it happened).
    pub fn on_key(&mut self, key: &host::KeyMessage, down: bool) {
        let now = key.time.unwrap_or_else(|| host::host().time());
        self.set_key(key.vkey, down, !key.repeat, now);
        if let Some((generic, other)) = key_sides(key.vkey) {
            // The generic entry stays down while either side is held.
            if down || !self.key_down(other) {
                self.set_key(generic, down, false, now);
            }
        }
        self.on_key_dinput(key, down);
    }

    /// Key `vkey` went down or up (before the key state has it): its message, kept for the one
    /// posted, and whether Alt's release will be a system key.
    pub(super) fn note_key(&mut self, vkey: u8, down: bool) {
        let message = self.key_message(vkey, down);
        if matches!(message, WM::SYSKEYDOWN | WM::SYSKEYUP) {
            self.alt_alone = down && super::message::is_alt(vkey);
        }
        self.last_key_message = message;
    }

    /// The message of key `vkey` going down or up, before the key state has it (note_key).
    pub(super) fn key_message(&self, vkey: u8, down: bool) -> WM {
        let (alt, ctrl) = (self.alt_after(vkey, down), self.ctrl_after(vkey, down));
        super::message::key_message(vkey, down, alt, ctrl, self.alt_alone)
    }

    /// The message of the key noted last.
    pub(super) fn last_key_message(&self) -> WM {
        self.last_key_message
    }

    /// Whether Alt is down once key `vkey` has gone down or up.
    pub(super) fn alt_after(&self, vkey: u8, down: bool) -> bool {
        self.down_after(0x12, vkey, down)
    }

    /// Whether Ctrl is down once key `vkey` has gone down or up.
    pub(super) fn ctrl_after(&self, vkey: u8, down: bool) -> bool {
        self.down_after(0x11, vkey, down)
    }

    /// Whether modifier `generic` (VK_CONTROL, VK_MENU) is down once `vkey` has gone down or up.
    fn down_after(&self, generic: u8, vkey: u8, down: bool) -> bool {
        match key_sides(vkey) {
            Some((g, other)) if g == generic => down || self.key_down(other),
            _ if vkey == generic => down,
            _ => self.key_down(generic),
        }
    }

    /// DirectInput's part of a key: its state and buffered events.
    pub(super) fn on_key_dinput(&mut self, key: &host::KeyMessage, down: bool) {
        let now = key.time.unwrap_or_else(|| host::host().time());
        let dik = key.scancode | if key.extended { 0x80 } else { 0 };
        // DirectInput reports edges, not auto-repeat, and has no key for a VK_PACKET character
        // (scan code 0: KEYEVENTF_UNICODE input).
        if key.repeat || (key.vkey == VK_PACKET && key.scancode == 0) {
            return;
        }
        if let Some(state) = self.dik.get_mut(dik as usize) {
            *state = if down { KEY_DOWN } else { 0 };
        }
        if down {
            if let Some(presses) = self.dik_presses.get_mut(dik as usize) {
                *presses = presses.wrapping_add(1);
            }
        } else if let Some(released) = self.dik_released.get_mut(dik as usize) {
            *released = now;
        }
        if crate::hooks::dinput_event_mapped(true, dik as u32) {
            let sequence = self.next_sequence();
            self.keyboard_buffer.push(DeviceEvent {
                ofs: dik as u32,
                data: if down { KEY_DOWN as u32 } else { 0 },
                time: now,
                sequence,
            });
        }
    }

    /// `origin`: window.rs canvas_origin_in, for the clip rect (MouseState::hold).
    pub fn on_mouse(&mut self, mouse: &host::MouseMessage, origin: (i32, i32)) {
        self.move_to(mouse.x as i32, mouse.y as i32);
        self.mouse.hold(origin);
        self.set_buttons(mouse.buttons, mouse.time);
    }

    /// A button without a position of its own: it is where the cursor is, and moves nothing,
    /// neither the cursor nor the host pointer's place past a clip.
    pub fn on_button_at_cursor(&mut self, mouse: &host::MouseMessage, origin: (i32, i32)) {
        self.mouse.hold(origin);
        self.set_buttons(mouse.buttons, mouse.time);
    }

    /// The cursor is at (x, y), which may be outside the window (MouseTo): DirectInput sees
    /// the motion.
    pub fn move_to(&mut self, x: i32, y: i32) {
        if self.mouse.have_position {
            let (px, py) = self.mouse.pointer();
            let (dx, dy) = (x.saturating_sub(px), y.saturating_sub(py));
            if (dx, dy) != (0, 0) {
                self.mouse.buttons_first();
            }
            for (ofs, delta) in [(MOUSE_AXIS_X, dx), (MOUSE_AXIS_Y, dy)] {
                if delta == 0 || !crate::hooks::dinput_event_mapped(false, ofs) {
                    continue;
                }
                let sequence = self.next_sequence();
                self.mouse_buffer.push(DeviceEvent {
                    ofs,
                    data: delta as u32,
                    time: host::host().time(),
                    sequence,
                });
            }
            self.mouse.dx = self.mouse.dx.saturating_add(dx);
            self.mouse.dy = self.mouse.dy.saturating_add(dy);
        }
        self.mouse.have_position = true;
        self.mouse.x = x;
        self.mouse.y = y;
        self.mouse.host_ahead = (0, 0);
    }

    /// Relative motion (under the browser's pointer lock) that user32's cursor didn't follow,
    /// held at the window's edge: DirectInput still sees it. MessageQueue calls this for every
    /// relative host motion (MouseMotion), before the move_to that follows user32's cursor.
    pub fn motion_beyond(&mut self, dx: i32, dy: i32) {
        // Relative motion moves from wherever user32's cursor is, so it is motion even with no
        // position seen before it: anchor there, and the move_to after this reports the part
        // inside the window too. Only an absolute first position (move_to alone) is no motion.
        // Wine: dlls/dinput/mouse.c dinput_mouse_rawinput_hook adds every raw lLastX/lLastY to
        // state->lX/lY (MS: DIMOUSESTATE relative axes report the change since the last read).
        // A script's first look: was lost in Crysis (issue 2287).
        self.mouse.have_position = true;
        if (dx, dy) != (0, 0) {
            self.mouse.buttons_first();
        }
        for (ofs, delta) in [(MOUSE_AXIS_X, dx), (MOUSE_AXIS_Y, dy)] {
            if delta == 0 || !crate::hooks::dinput_event_mapped(false, ofs) {
                continue;
            }
            let sequence = self.next_sequence();
            self.mouse_buffer.push(DeviceEvent {
                ofs,
                data: delta as u32,
                time: host::host().time(),
                sequence,
            });
        }
        self.mouse.dx = self.mouse.dx.saturating_add(dx);
        self.mouse.dy = self.mouse.dy.saturating_add(dy);
    }

    /// The buttons held now; `time`: when they changed, where the host knows (see on_key).
    fn set_buttons(&mut self, held: host::MouseButton, time: Option<u32>) {
        // DIMOUSESTATE orders buttons left, right, middle.
        let buttons = [
            host::MouseButton::Left,
            host::MouseButton::Right,
            host::MouseButton::Middle,
        ];
        for (index, button) in buttons.into_iter().enumerate() {
            let down = if held.contains(button) { KEY_DOWN } else { 0 };
            if self.mouse.buttons[index] == down {
                continue;
            }
            self.mouse.buttons[index] = down;
            self.mouse.pressed[index] |= down;
            // GetAsyncKeyState(VK_LBUTTON): Red Alert holds a selection box while it says so.
            let now = time.unwrap_or_else(|| host::host().time());
            self.set_key(MOUSE_BUTTON_KEYS[index], down != 0, false, now);
            let ofs = MOUSE_BUTTON_0 + index as u32;
            if crate::hooks::dinput_event_mapped(false, ofs) {
                let sequence = self.next_sequence();
                self.mouse_buffer.push(DeviceEvent {
                    ofs,
                    data: down as u32,
                    time: now,
                    sequence,
                });
            }
        }
    }

    pub fn buffer_size(&self, keyboard: bool) -> usize {
        if keyboard {
            self.keyboard_buffer.size
        } else {
            self.mouse_buffer.size
        }
    }

    pub fn set_buffer_size(&mut self, keyboard: bool, size: usize) {
        let buffer = if keyboard {
            &mut self.keyboard_buffer
        } else {
            &mut self.mouse_buffer
        };
        // Wine: dlls/dinput/device.c dinput_device_set_property DIPROP_BUFFERSIZE (queue emptied,
        // overflow cleared, at most 1024).
        buffer.size = size.min(MAX_BUFFER_SIZE);
        buffer.events.clear();
        buffer.overflowed = false;
    }

    /// Up to `max` buffered events for GetDeviceData, oldest first, and whether the buffer
    /// overflowed. `split` (a read into an array, not a flush) ends the read before the release
    /// of a key or button whose press it returns (see tap_split).
    pub fn take_events(
        &mut self,
        keyboard: bool,
        max: usize,
        peek: bool,
        split: bool,
    ) -> (Vec<DeviceEvent>, bool) {
        let buffer = if keyboard {
            &mut self.keyboard_buffer
        } else {
            &mut self.mouse_buffer
        };
        let max = if split {
            let cut = tap_split(&buffer.events, max, keyboard);
            if cut < max.min(buffer.events.len()) {
                crate::faked::faked!(
                    kind: "differs",
                    "dinput",
                    "GetDeviceData read ended before a tap's release (Wine returns all)"
                );
            }
            cut
        } else {
            max
        };
        buffer.take(max, peek)
    }
}

/// Drain every host event that is ready, updating input state.
///
/// Window message dispatch does this as a side effect of pumping messages, but
/// DirectInput reads state without touching the message queue, so it calls
/// this first to avoid reporting a stale keyboard.
pub fn pump_host_input() {
    super::message::poll_host_all();
}

fn vkey_to_char(vkey: u8, shift: bool, caps: bool) -> Option<u8> {
    Some(match vkey {
        // Letters are upper case unless exactly one of shift/caps is on.
        b'A'..=b'Z' => {
            if shift != caps {
                vkey
            } else {
                vkey.to_ascii_lowercase()
            }
        }
        b'0'..=b'9' => {
            if shift {
                b")!@#$%^&*("[(vkey - b'0') as usize]
            } else {
                vkey
            }
        }
        0x08 | 0x09 | 0x1b | 0x20 => vkey, // backspace, tab, escape, space
        0x0d => b'\r',
        0x60..=0x69 => b'0' + (vkey - 0x60), // numpad digits
        0x6a => b'*',
        0x6b => b'+',
        0x6d => b'-',
        0x6e => b'.',
        0x6f => b'/',
        0xba => shifted(shift, b';', b':'),
        0xbb => shifted(shift, b'=', b'+'),
        0xbc => shifted(shift, b',', b'<'),
        0xbd => shifted(shift, b'-', b'_'),
        0xbe => shifted(shift, b'.', b'>'),
        0xbf => shifted(shift, b'/', b'?'),
        0xc0 => shifted(shift, b'`', b'~'),
        0xdb => shifted(shift, b'[', b'{'),
        0xdc => shifted(shift, b'\\', b'|'),
        0xdd => shifted(shift, b']', b'}'),
        0xde => shifted(shift, b'\'', b'"'),
        _ => return None,
    })
}

fn shifted(shift: bool, plain: u8, shifted: u8) -> u8 {
    if shift { shifted } else { plain }
}

/// The modifier keys a key's character depends on, from a keyboard state.
#[derive(Clone, Copy, Default)]
struct Mods {
    shift: bool,
    caps: bool,
    ctrl: bool,
    alt: bool,
}

/// The character of `vkey` with the modifiers, from the US layout's tables (Wine: dlls/win32u/
/// input.c kbdus_tables, kbd_tables_vkey_to_wchar; issue 1800). Ctrl+Alt make none (no AltGr);
/// Ctrl+A..Z make 1..26; otherwise Ctrl picks the layout's Ctrl column (Ctrl+[ \ ] are
/// 0x1b 0x1c 0x1d, Ctrl+Backspace 0x7f, Ctrl+Return '\n', Ctrl+Escape, Space and Break as
/// plain) and Ctrl+Shift its Ctrl+Shift column (Ctrl+Shift+2 0, +6 0x1e, +- 0x1f); keys with
/// no entry in that column make none. Alt alone doesn't change the character.
fn vkey_to_char_mods(vkey: u8, m: Mods) -> Option<u8> {
    if !m.ctrl {
        return match vkey {
            0x03 => Some(0x03),                          // VK_CANCEL (Ctrl+Break's key)
            0xe2 => Some(shifted(m.shift, b'\\', b'|')), // VK_OEM_102
            _ => vkey_to_char(vkey, m.shift, m.caps),
        };
    }
    if m.alt {
        return None;
    }
    if vkey.is_ascii_uppercase() {
        return Some(vkey.wrapping_sub(b'A' - 1)); // (1..=26)
    }
    Some(match (vkey, m.shift) {
        (0xdb, false) => 0x1b,        // VK_OEM_4 '['
        (0xdd, false) => 0x1d,        // VK_OEM_6 ']'
        (0xdc | 0xe2, false) => 0x1c, // VK_OEM_5, VK_OEM_102 '\\'
        (0x08, false) => 0x7f,        // VK_BACK
        (0x1b, false) => 0x1b,        // VK_ESCAPE
        (0x0d, false) => b'\n',       // VK_RETURN
        (0x20, false) => b' ',        // VK_SPACE
        (0x03, false) => 0x03,        // VK_CANCEL
        (b'2', true) => 0x00,
        (b'6', true) => 0x1e,
        (0xbd, true) => 0x1f, // VK_OEM_MINUS
        _ => return None,
    })
}

/// The modifiers of a 256-byte keyboard state (high bit: down; caps lock's low bit: toggled).
fn mods_of(key: impl Fn(u8) -> u8) -> Mods {
    Mods {
        shift: key(0x10) & 0x80 != 0,
        caps: key(0x14) & 1 != 0,
        ctrl: key(0x11) & 0x80 != 0,
        alt: key(0x12) & 0x80 != 0,
    }
}

/// The character a WM_KEYDOWN translates to, or None for keys that produce no
/// text. Used by TranslateMessage.
pub fn char_for_key(vkey: u8) -> Option<u8> {
    let st = lock();
    let m = mods_of(|vk| {
        let k = st.input.msg_key_state(vk);
        (if k & KEY_DOWN != 0 { 0x80 } else { 0 }) | (k & KEY_TOGGLED != 0) as u8
    });
    vkey_to_char_mods(vkey, m)
}

/// Set-1 scan codes of a US keyboard, by virtual key: (vkey, scancode). Extended keys (arrows,
/// insert/delete...) share their keypad scan codes.
const SCANCODES: &[(u8, u8)] = &[
    (0x1b, 0x01),
    (0x08, 0x0e),
    (0x09, 0x0f),
    (0x0d, 0x1c),
    (0x11, 0x1d),
    (0x10, 0x2a),
    (0x12, 0x38),
    (0x20, 0x39),
    (0x14, 0x3a),
    (0xc0, 0x29),
    (0xdc, 0x2b),
    (0xa0, 0x2a),
    (0xa1, 0x36),
    (0xa2, 0x1d),
    (0xa3, 0x1d),
    (0xa4, 0x38),
    (0xa5, 0x38),
    (0x90, 0x45),
    (0x91, 0x46),
    (0x24, 0x47),
    (0x26, 0x48),
    (0x21, 0x49),
    (0x25, 0x4b),
    (0x27, 0x4d),
    (0x23, 0x4f),
    (0x28, 0x50),
    (0x22, 0x51),
    (0x2d, 0x52),
    (0x2e, 0x53),
    (0x7a, 0x57),
    (0x7b, 0x58),
];

/// The scan code of a virtual key (MAPVK_VK_TO_VSC), 0 if it has none.
fn vkey_scancode(vkey: u8) -> u8 {
    // Keyboard rows: digits, then letters and punctuation.
    for (first, row) in [
        (0x02, b"1234567890\xbd\xbb".as_slice()),
        (0x10, b"QWERTYUIOP\xdb\xdd"),
        (0x1e, b"ASDFGHJKL\xba\xde"),
        (0x2c, b"ZXCVBNM\xbc\xbe\xbf"),
    ] {
        if let Some(i) = row.iter().position(|&k| k == vkey) {
            return first + i as u8;
        }
    }
    match vkey {
        0x70..=0x79 => 0x3b + (vkey - 0x70), // F1-F10
        _ => SCANCODES
            .iter()
            .find(|&&(v, _)| v == vkey)
            .map_or(0, |&(_, s)| s),
    }
}

#[win32_derive::dllexport(nolock)]
pub fn MapVirtualKeyA(_ctx: &mut Context, uCode: u32, uMapType: u32) -> u32 {
    match uMapType {
        0 => vkey_scancode(uCode as u8) as u32, // MAPVK_VK_TO_VSC
        1 => (1..=0xfe)
            .find(|&v| vkey_scancode(v) == uCode as u8 && uCode != 0)
            .map_or(0, |v| message_vkey(v) as u32),
        2 => vkey_to_char(uCode as u8, false, false).map_or(0, |c| c.to_ascii_uppercase() as u32),
        // MAPVK_VSC_TO_VK_EX: as 1, but the left and right shift, control and alt keys apart
        // (Wine: dlls/win32u/input.c NtUserMapVirtualKeyEx; issue 1032: 0).
        // An extended scan code (0xe0 prefix, Wine's `code -= 0xdf00`): the right control and
        // alt keys are VK_RCONTROL and VK_RMENU (where the plain 0x1d and 0x38 are the left
        // ones); other extended keys aren't told from their numpad twins here (faked).
        3 if uCode & 0xff00 == 0xe000 => match uCode & 0xff {
            0x1d => 0xa3, // VK_RCONTROL
            0x38 => 0xa5, // VK_RMENU
            low => {
                crate::faked::faked!(
                    "user32",
                    "MapVirtualKey(MAPVK_VSC_TO_VK_EX) of an extended scan code: its plain key's virtual key"
                );
                (1..=0xfe)
                    .find(|&v| vkey_scancode(v) == low as u8 && low != 0)
                    .map_or(0, u32::from)
            }
        },
        3 => (0xa0..=0xa5)
            .chain(1..=0xfe)
            .find(|&v| vkey_scancode(v) == uCode as u8 && uCode != 0)
            .map_or(0, u32::from),
        // MAPVK_VK_TO_VSC_EX: as 0 (the extended keys' 0xe0 prefix isn't given: faked).
        4 => {
            crate::faked::faked!(
                "user32",
                "MapVirtualKey(MAPVK_VK_TO_VSC_EX): no 0xe0 prefix for extended keys"
            );
            vkey_scancode(uCode as u8) as u32
        }
        _ => 0,
    }
}

/// MapVirtualKeyExA: MapVirtualKeyA, for the one (US) layout there is.
// Wine: dlls/user32/input.c MapVirtualKeyExA
#[win32_derive::dllexport(nolock)]
pub fn MapVirtualKeyExA(ctx: &mut Context, uCode: u32, uMapType: u32, _dwhkl: u32) -> u32 {
    MapVirtualKeyA(ctx, uCode, uMapType)
}

/// MapVirtualKeyExW: MapVirtualKeyW, for the one (US) layout there is.
// Wine: dlls/user32/input.c MapVirtualKeyExW
#[win32_derive::dllexport]
pub fn MapVirtualKeyExW(ctx: &mut Context, uCode: u32, uMapType: u32, _dwhkl: u32) -> u32 {
    MapVirtualKeyW(ctx, uCode, uMapType)
}

/// US keyboard key names by scancode (extended flag in bit 8).
// Wine: dlls/win32u/input.c key_names, key_names_ext, NtUserGetKeyNameText
fn key_name_for_lparam(lparam: i32) -> Option<&'static str> {
    let raw = lparam as u32;
    let sc = (raw >> 16) & 0xff;
    let ext = raw & (1 << 24) != 0;
    let dont_care = raw & (1 << 25) != 0;
    let sc = if dont_care && sc == 0x36 { 0x2a } else { sc };
    let ext = if dont_care && (sc == 0x1d || sc == 0x38) {
        false
    } else {
        ext
    };
    if ext {
        return match sc {
            0x1c => Some("Num Enter"),
            0x1d => Some("Right Ctrl"),
            0x35 => Some("Num /"),
            0x37 => Some("Prnt Scrn"),
            0x38 => Some("Right Alt"),
            0x45 => Some("Num Lock"),
            0x46 => Some("Break"),
            0x47 => Some("Home"),
            0x48 => Some("Up"),
            0x49 => Some("Page Up"),
            0x4b => Some("Left"),
            0x4d => Some("Right"),
            0x4f => Some("End"),
            0x50 => Some("Down"),
            0x51 => Some("Page Down"),
            0x52 => Some("Insert"),
            0x53 => Some("Delete"),
            0x5b => Some("Left Windows"),
            0x5c => Some("Right Windows"),
            0x5d => Some("Application"),
            _ => None,
        };
    }
    match sc {
        0x01 => Some("Esc"),
        0x02 => Some("1"),
        0x03 => Some("2"),
        0x04 => Some("3"),
        0x05 => Some("4"),
        0x06 => Some("5"),
        0x07 => Some("6"),
        0x08 => Some("7"),
        0x09 => Some("8"),
        0x0a => Some("9"),
        0x0b => Some("0"),
        0x0c => Some("-"),
        0x0d => Some("="),
        0x0e => Some("Backspace"),
        0x0f => Some("Tab"),
        0x10 => Some("Q"),
        0x11 => Some("W"),
        0x12 => Some("E"),
        0x13 => Some("R"),
        0x14 => Some("T"),
        0x15 => Some("Y"),
        0x16 => Some("U"),
        0x17 => Some("I"),
        0x18 => Some("O"),
        0x19 => Some("P"),
        0x1a => Some("["),
        0x1b => Some("]"),
        0x1c => Some("Enter"),
        0x1d => Some("Ctrl"),
        0x1e => Some("A"),
        0x1f => Some("S"),
        0x20 => Some("D"),
        0x21 => Some("F"),
        0x22 => Some("G"),
        0x23 => Some("H"),
        0x24 => Some("J"),
        0x25 => Some("K"),
        0x26 => Some("L"),
        0x27 => Some(";"),
        0x28 => Some("'"),
        0x29 => Some("`"),
        0x2a => Some("Shift"),
        0x2b => Some("\\"),
        0x2c => Some("Z"),
        0x2d => Some("X"),
        0x2e => Some("C"),
        0x2f => Some("V"),
        0x30 => Some("B"),
        0x31 => Some("N"),
        0x32 => Some("M"),
        0x33 => Some(","),
        0x34 => Some("."),
        0x35 => Some("/"),
        0x36 => Some("Right Shift"),
        0x37 => Some("Num *"),
        0x38 => Some("Alt"),
        0x39 => Some("Space"),
        0x3a => Some("Caps Lock"),
        0x3b => Some("F1"),
        0x3c => Some("F2"),
        0x3d => Some("F3"),
        0x3e => Some("F4"),
        0x3f => Some("F5"),
        0x40 => Some("F6"),
        0x41 => Some("F7"),
        0x42 => Some("F8"),
        0x43 => Some("F9"),
        0x44 => Some("F10"),
        0x45 => Some("Pause"),
        0x46 => Some("Scroll Lock"),
        0x47 => Some("Num 7"),
        0x48 => Some("Num 8"),
        0x49 => Some("Num 9"),
        0x4a => Some("Num -"),
        0x4b => Some("Num 4"),
        0x4c => Some("Num 5"),
        0x4d => Some("Num 6"),
        0x4e => Some("Num +"),
        0x4f => Some("Num 1"),
        0x50 => Some("Num 2"),
        0x51 => Some("Num 3"),
        0x52 => Some("Num 0"),
        0x53 => Some("Num Del"),
        0x57 => Some("F11"),
        0x58 => Some("F12"),
        _ => None,
    }
}

/// Wine: dlls/user32/input.c GetKeyNameTextA -> NtUserGetKeyNameText.
#[win32_derive::dllexport]
pub fn GetKeyNameTextA(ctx: &mut Context, lParam: i32, lpString: u32, cchSize: i32) -> i32 {
    if lpString == 0 || cchSize <= 0 {
        return 0;
    }
    let Some(name) = key_name_for_lparam(lParam) else {
        return 0;
    };
    let bytes = name.as_bytes();
    let n = bytes.len().min((cchSize as usize).saturating_sub(1));
    let mut out = Vec::with_capacity(n.saturating_add(1));
    out.extend_from_slice(bytes.get(..n).unwrap_or(&[]));
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, lpString, &out) {
        return 0;
    }
    n as i32
}

/// Wine: dlls/user32/input.c GetKeyNameTextW -> NtUserGetKeyNameText.
#[win32_derive::dllexport]
pub fn GetKeyNameTextW(ctx: &mut Context, lParam: i32, lpString: u32, cchSize: i32) -> i32 {
    if lpString == 0 || cchSize <= 0 {
        return 0;
    }
    let Some(name) = key_name_for_lparam(lParam) else {
        return 0;
    };
    let units: Vec<u16> = name.encode_utf16().collect();
    let n = units.len().min((cchSize as usize).saturating_sub(1));
    let mut out = Vec::with_capacity(n.saturating_add(1).saturating_mul(2));
    for u in units.get(..n).unwrap_or(&[]) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&[0, 0]);
    if !crate::guest::write_user(&mut ctx.memory, lpString, &out) {
        return 0;
    }
    n as i32
}

/// No character for this shift state (the keyboard tables' WCH_NONE).
const WCH_NONE: u16 = 0xf000;

/// The US layout's characters by virtual key, one per shift state (none, shift, control,
/// control+shift), in the order VkKeyScan searches them: the first match wins, so '*' is
/// shift+8 rather than the keypad's VK_MULTIPLY and '0' the digit row's key. The keypad digits
/// follow the digit row and so are never a VkKeyScan answer; they are left out.
/// Wine: dlls/win32u/input.c vk_to_wchars3, vk_to_wchars4, vk_to_wchars2 (data, US layout).
const US_VK_CHARS: &[(u8, &[u16])] = &[
    (0xdb, &[0x5b, 0x7b, 0x1b]), // VK_OEM_4 [ {
    (0xdd, &[0x5d, 0x7d, 0x1d]), // VK_OEM_6 ] }
    (0xdc, &[0x5c, 0x7c, 0x1c]), // VK_OEM_5 \ |
    (0xe2, &[0x5c, 0x7c, 0x1c]), // VK_OEM_102
    (0x08, &[0x08, 0x08, 0x7f]), // VK_BACK
    (0x1b, &[0x1b, 0x1b, 0x1b]), // VK_ESCAPE
    (0x0d, &[0x0d, 0x0d, 0x0a]), // VK_RETURN
    (0x20, &[0x20, 0x20, 0x20]), // VK_SPACE
    (0x03, &[0x03, 0x03, 0x03]), // VK_CANCEL
    (b'2', &[0x32, 0x40, WCH_NONE, 0x00]),
    (b'6', &[0x36, 0x5e, WCH_NONE, 0x1e]),
    (0xbd, &[0x2d, 0x5f, WCH_NONE, 0x1f]), // VK_OEM_MINUS - _
    (0xc0, &[0x60, 0x7e]),                 // VK_OEM_3 ` ~
    (b'1', &[0x31, 0x21]),
    (b'3', &[0x33, 0x23]),
    (b'4', &[0x34, 0x24]),
    (b'5', &[0x35, 0x25]),
    (b'7', &[0x37, 0x26]),
    (b'8', &[0x38, 0x2a]),
    (b'9', &[0x39, 0x28]),
    (b'0', &[0x30, 0x29]),
    (0xbb, &[0x3d, 0x2b]), // VK_OEM_PLUS = +
    (0xba, &[0x3b, 0x3a]), // VK_OEM_1 ; :
    (0xde, &[0x27, 0x22]), // VK_OEM_7 ' "
    (0xbc, &[0x2c, 0x3c]), // VK_OEM_COMMA
    (0xbe, &[0x2e, 0x3e]), // VK_OEM_PERIOD
    (0xbf, &[0x2f, 0x3f]), // VK_OEM_2 / ?
    (0x6e, &[0x2e, 0x2e]), // VK_DECIMAL
    (0x09, &[0x09, 0x09]), // VK_TAB
    (0x6b, &[0x2b, 0x2b]), // VK_ADD
    (0x6f, &[0x2f, 0x2f]), // VK_DIVIDE
    (0x6a, &[0x2a, 0x2a]), // VK_MULTIPLY
    (0x6d, &[0x2d, 0x2d]), // VK_SUBTRACT
];

/// The virtual key (low byte) and shift state (high byte: 1 shift, 2 control, 4 alt) that type
/// `ch` on the US layout, -1 if none does. Our own lookup over the layout's facts.
/// Wine: dlls/win32u/input.c kbd_tables_wchar_to_vkey: escape first; then the tables, letters
/// by their lower and upper case (the tables list the letter keys among the two-state keys,
/// after VK_OEM_7; no other key types a letter, so their place doesn't change an answer);
/// then control+letter for 1..=0x1a; 0 for other ASCII, -1 beyond.
/// Issue 1639: the wtrace Wine fixture records VkKeyScanA('(') and (')') as -1; that recording
/// came from winex11's X11DRV_VkKeyScanEx over the recording Xvfb keymap, which had no
/// parenleft/parenright key. Microsoft's US layout (kbdus) and Wine's own kbdus tables give
/// shift+9 (0x139) and shift+0 (0x130), which is what this returns (known.txt lists the two).
fn us_vk_key_scan(ch: u16) -> i16 {
    if ch == 0x1b {
        return 0x1b; // VK_ESCAPE
    }
    if let Ok(b) = u8::try_from(ch) {
        if b.is_ascii_lowercase() {
            return i16::from(b.to_ascii_uppercase());
        }
        if b.is_ascii_uppercase() {
            return 0x100 | i16::from(b);
        }
    }
    for &(vk, chars) in US_VK_CHARS {
        if let Some(state) = chars.iter().position(|&c| c != WCH_NONE && c == ch) {
            // Shift states 0..=3 are modifier bits 0..=3 on the US layout (its ModNumber table
            // maps bits 0-3 to themselves).
            return ((state as i16) << 8) | i16::from(vk);
        }
    }
    match ch {
        0x01..=0x1a => 0x200 | 0x40 | ch as i16, // control + A..Z (0x41..=0x5a)
        0x80.. => -1,
        _ => 0,
    }
}

/// Wine: dlls/user32/input.c VkKeyScanW -> NtUserVkKeyScanEx with the (US) layout.
#[win32_derive::dllexport(nolock)]
pub fn VkKeyScanW(_ctx: &mut Context, ch: u16) -> i16 {
    us_vk_key_scan(ch)
}

/// Wine: dlls/user32/input.c VkKeyScanA: the character through the ANSI code page (1252, single
/// byte: no lead bytes; ASCII stays ASCII and 0x80-0xff become characters past ASCII, which no
/// US key types), then VkKeyScanW.
#[win32_derive::dllexport(nolock)]
pub fn VkKeyScanA(_ctx: &mut Context, ch: u32) -> i16 {
    // A CHAR argument: its stack slot's low byte.
    let ch = ch as u8;
    if ch >= 0x80 {
        -1
    } else {
        us_vk_key_scan(u16::from(ch))
    }
}

/// Wine: dlls/user32/input.c VkKeyScanExA; every layout handle is the US layout here.
#[win32_derive::dllexport(nolock)]
pub fn VkKeyScanExA(ctx: &mut Context, ch: u32, _dwhkl: u32) -> i16 {
    VkKeyScanA(ctx, ch)
}

/// Wine: dlls/win32u/input.c NtUserVkKeyScanEx; every layout handle is the US layout here.
#[win32_derive::dllexport(nolock)]
pub fn VkKeyScanExW(ctx: &mut Context, ch: u16, _dwhkl: u32) -> i16 {
    VkKeyScanW(ctx, ch)
}

/// The character a key makes given a keyboard state (non-NULL): none for a key-up scan code
/// (bit 15) or a key the US layout gives none.
// Wine: dlls/win32u/input.c NtUserToUnicodeEx (scan & 0x8000: key up)
fn key_char(ctx: &Context, virt: u32, scan: u32, state: u32) -> Option<u8> {
    if scan & 0x8000 != 0 {
        return None;
    }
    let m = mods_of(|vk| ctx.memory.read::<u8>(state.wrapping_add(vk as u32)));
    vkey_to_char_mods(virt as u8, m)
}

/// ToUnicodeEx: the key's character into `pwszBuff` (NUL-terminated when there's room), 1,
/// or 0 with an empty string; 0 for a NULL state or a zero size (nothing written). Every
/// layout is the US one, which has no dead keys (no -1 or 2+).
// Wine: dlls/win32u/input.c NtUserToUnicodeEx (the kbdus_tables path)
#[win32_derive::dllexport(nolock)]
pub fn ToUnicodeEx(
    ctx: &mut Context,
    wVirtKey: u32,
    wScanCode: u32,
    lpKeyState: u32,
    pwszBuff: u32,
    cchBuff: i32,
    _wFlags: u32,
    _dwhkl: u32,
) -> i32 {
    if lpKeyState == 0 || cchBuff == 0 {
        return 0;
    }
    let c = key_char(ctx, wVirtKey, wScanCode, lpKeyState);
    ctx.memory.write::<u16>(pwszBuff, c.map_or(0, u16::from));
    if cchBuff > 1 {
        ctx.memory.write::<u16>(pwszBuff.wrapping_add(2), 0);
    }
    i32::from(c.is_some())
}

/// Wine: dlls/user32/input.c ToUnicode (ToUnicodeEx with the thread's layout).
#[win32_derive::dllexport(nolock)]
pub fn ToUnicode(
    ctx: &mut Context,
    wVirtKey: u32,
    wScanCode: u32,
    lpKeyState: u32,
    pwszBuff: u32,
    cchBuff: i32,
    wFlags: u32,
) -> i32 {
    ToUnicodeEx(
        ctx,
        wVirtKey,
        wScanCode,
        lpKeyState,
        pwszBuff,
        cchBuff,
        wFlags,
        0x0409_0409,
    )
}

/// ToAsciiEx: ToAscii, for the one (US) layout there is.
// Wine: dlls/user32/input.c ToAsciiEx
#[win32_derive::dllexport(nolock)]
pub fn ToAsciiEx(
    ctx: &mut Context,
    uVirtKey: u32,
    uScanCode: u32,
    lpKeyState: u32,
    lpChar: u32,
    uFlags: u32,
    _dwhkl: u32,
) -> i32 {
    ToAscii(ctx, uVirtKey, uScanCode, lpKeyState, lpChar, uFlags)
}

/// The character a key makes given a keyboard state (256 bytes, high bit = down, low bit of
/// caps lock = toggled): 1 and the character, or 0 for keys that make none and for a NULL
/// state or a key-up scan code (bit 15; Wine's ToAsciiEx goes through NtUserToUnicodeEx).
// Wine: dlls/win32u/input.c NtUserToUnicodeEx (0 for a NULL state) and
// kbd_tables_vkey_to_wchar with the US tables; dlls/user32/tests/input.c test_ToAscii.
#[win32_derive::dllexport(nolock)]
pub fn ToAscii(
    ctx: &mut Context,
    uVirtKey: u32,
    uScanCode: u32,
    lpKeyState: u32,
    lpChar: u32,
    _uFlags: u32,
) -> i32 {
    if lpKeyState == 0 {
        return 0;
    }
    match key_char(ctx, uVirtKey, uScanCode, lpKeyState) {
        Some(c) => {
            ctx.memory.write::<u16>(lpChar, c as u16);
            1
        }
        None => 0,
    }
}

/// Wine: dlls/win32u/input.c NtUserGetKeyState: the key's state byte masked to 0x81 and sign
/// extended, so a key that is down is 0xff80 (| 1 when toggled). On a thread other than the
/// main one, the state of the thread's input, synced with the desktop's first (thread_input.rs), after the
/// input the program synthesized is taken in (Wine's server updates the desktop's state as
/// SendInput/keybd_event returns).
#[win32_derive::dllexport(nolock)]
pub fn GetKeyState(ctx: &mut Context, nVirtKey: u32) -> i16 {
    let state = if ctx.thread_id == super::message::MAIN_THREAD_ID {
        lock().input.msg_key_state(nVirtKey as u8)
    } else {
        super::message::take_injected_input();
        lock().input.thread_key_state(ctx.thread_id, nVirtKey as u8)
    };
    (state & (KEY_DOWN | KEY_TOGGLED)) as i8 as i16
}

/// The physical state of a key: 0x8000 down, 0x0001 pressed since the last call for it, with a
/// tap no call saw latched down once (see Input::async_key_state).
// Wine: dlls/win32u/input.c NtUserGetAsyncKeyState (a key outside 0..255 returns 0; events are
// pumped first, check_for_events).
#[win32_derive::dllexport(nolock)]
pub fn GetAsyncKeyState(_ctx: &mut Context, vKey: u32) -> i16 {
    if vKey >= 256 {
        return 0;
    }
    pump_host_input();
    let now = host::host().time();
    lock().input.async_key_state(vKey, now) as i16
}

/// The key states as of the last key message the program took, as GetKeyState reports
/// them (not the physical states, which GetAsyncKeyState reports).
// Wine: dlls/win32u/input.c NtUserGetKeyboardState (each byte masked to 0x81).
#[win32_derive::dllexport(nolock)]
// On a thread other than the main one: its input's state, unsynced (thread_input.rs).
pub fn GetKeyboardState(ctx: &mut Context, lpKeyState: u32) -> bool {
    let keys: [u8; 256] = {
        let st = lock();
        if ctx.thread_id != super::message::MAIN_THREAD_ID {
            st.input.thread_keys(ctx.thread_id)
        } else {
            let mut k = [0u8; 256];
            for vkey in 0..256usize {
                k[vkey] = st.input.msg_key_state(vkey as u8);
            }
            k
        }
    };
    for vkey in 0..256u32 {
        ctx.memory[lpKeyState + vkey] = keys[vkey as usize] & (KEY_DOWN | KEY_TOGGLED);
    }
    true
}

/// Replaces the key states GetKeyState and GetKeyboardState report (not the physical ones).
/// Wine: dlls/win32u/input.c NtUserSetKeyboardState (server/queue.c set_key_state copies the 256
/// bytes into the thread's input state: the main thread's msg_keys, another thread's input's
/// (thread_input.rs)).
#[win32_derive::dllexport(nolock)]
pub fn SetKeyboardState(ctx: &mut Context, lpKeyState: u32) -> bool {
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lpKeyState, 256) else {
        crate::guest::bad_pointer("SetKeyboardState", lpKeyState);
        return false;
    };
    let Ok(keys) = <[u8; 256]>::try_from(bytes) else {
        return false;
    };
    if ctx.thread_id == super::message::MAIN_THREAD_ID {
        lock().input.set_msg_keys(keys);
    } else {
        lock().input.set_thread_keys(ctx.thread_id, keys);
    }
    true
}

// Wine: dlls/user32/input.c MapVirtualKeyW
#[win32_derive::dllexport(nolock)]
pub fn MapVirtualKeyW(ctx: &mut Context, uCode: u32, uMapType: u32) -> u32 {
    MapVirtualKeyA(ctx, uCode, uMapType)
}

/// Input the program synthesized (SendInput, keybd_event, mouse_event), in the order sent:
/// the message queue takes it as host input (poll_host), so window messages, GetKeyState,
/// GetAsyncKeyState and DirectInput see it as they see the user's.
static INJECTED: std::sync::Mutex<VecDeque<Injected>> = std::sync::Mutex::new(VecDeque::new());
static HAS_INJECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn has_injected() -> bool {
    HAS_INJECTED.load(std::sync::atomic::Ordering::Acquire)
}

/// One piece of synthesized input.
pub(super) enum Injected {
    /// Input as the host's; `raw`: its WM_INPUT is made when it is queued (keys), else it
    /// came as a Raw before it (mouse input: one per event, before the WH_MOUSE_LL hooks).
    Host(host::Message, bool),
    /// A mouse event's raw input (rawinput.rs), queued as its WM_INPUT.
    Raw(super::rawinput::RawEvent),
    /// KEYEVENTF_UNICODE input's VK_PACKET key, with its character (TranslateMessage's
    /// WM_CHAR); no WM_INPUT (tests/input.c 1576: "no WM_INPUT message for unicode").
    Packet(host::Message, u16),
    /// A key a WH_KEYBOARD_LL hook has yet to see, from a thread other than the hook's.
    Held(super::llkeys::Held),
}

/// The synthesized input not yet taken (message.rs's poll).
pub(super) fn take_injected() -> Vec<Injected> {
    let mut q = INJECTED.lock().unwrap_or_else(|e| e.into_inner());
    HAS_INJECTED.store(false, std::sync::atomic::Ordering::Release);
    if q.is_empty() {
        return Vec::new();
    }
    q.drain(..).collect()
}

const KEYEVENTF_EXTENDEDKEY: u32 = 0x1;
const KEYEVENTF_KEYUP: u32 = 0x2;
const KEYEVENTF_UNICODE: u32 = 0x4;
const KEYEVENTF_SCANCODE: u32 = 0x8;

/// The virtual key of a set-1 scan code (`extended`: 0xe0-prefixed), side-specific where
/// Windows has sides (MAPVK_VSC_TO_VK_EX); 0 for none.
// Wine: dlls/win32u/input.c map_scan_to_kbd_vkey over the US layout's kbdus tables.
fn scan_vkey(scan: u8, extended: bool) -> u8 {
    if extended {
        // The keys whose scan codes the keypad shares, and the right-hand modifiers.
        let ext = match scan {
            0x1c => Some(0x0d), // keypad enter: VK_RETURN
            0x1d => Some(0xa3), // VK_RCONTROL
            0x35 => Some(0x6f), // VK_DIVIDE
            0x38 => Some(0xa5), // VK_RMENU
            0x47 => Some(0x24), // VK_HOME
            0x48 => Some(0x26), // VK_UP
            0x49 => Some(0x21), // VK_PRIOR
            0x4b => Some(0x25), // VK_LEFT
            0x4d => Some(0x27), // VK_RIGHT
            0x4f => Some(0x23), // VK_END
            0x50 => Some(0x28), // VK_DOWN
            0x51 => Some(0x22), // VK_NEXT
            0x52 => Some(0x2d), // VK_INSERT
            0x53 => Some(0x2e), // VK_DELETE
            0x5b => Some(0x5b), // VK_LWIN
            0x5c => Some(0x5c), // VK_RWIN
            0x5d => Some(0x5d), // VK_APPS
            _ => None,
        };
        if let Some(v) = ext {
            return v;
        }
    }
    match scan {
        0x2a => 0xa0, // VK_LSHIFT
        0x36 => 0xa1, // VK_RSHIFT
        0x1d => 0xa2, // VK_LCONTROL
        0x38 => 0xa4, // VK_LMENU
        0 => 0,
        _ => (1..=0xfe).find(|&v| vkey_scancode(v) == scan).unwrap_or(0),
    }
}

// provenance: wine-informed server/queue.c queue_keyboard_message (lines 2341-2364); dlls/win32u/input.c map_scan_to_kbd_vkey (borderline: see plans/PROVENANCE_INVENTORY.md)
/// One KEYBDINPUT as queued input.
// Wine: dlls/win32u/message.c send_hardware_message (KEYEVENTF_SCANCODE: the vkey from the
// scan code, which keeps its low byte; the scan code's 0xe0 prefix is KEYEVENTF_EXTENDEDKEY) and
// server/queue.c queue_keyboard_message (VK_SHIFT, VK_CONTROL, VK_MENU become the left or right
// key). Otherwise the vkey and scan code are the caller's, unchecked: a keybd_event(VK_SPACE, 0,
// ...) carries scan code 0, which DirectInput reports as such.
// The side is the one Windows' key state gets (tests/input.c 924-963, 1167-1192, whose
// todo_state rows are where Wine differs): the right one with KEYEVENTF_EXTENDEDKEY, and for
// shift also when the caller named VK_RSHIFT (Wine: extended only); a scan code 0x36 without
// the flag is the left shift's state, though it is the right shift's key (Windows' hook reports
// VK_RSHIFT; a WH_KEYBOARD_LL hook here gets the state's side). VK_RCONTROL and VK_RMENU without it are the left keys.
// KEYEVENTF_UNICODE: with no vkey (or VK_PACKET) a VK_PACKET key carrying the character (the
// whole wScan, or its low byte with VK_PACKET: 1206-1213, 1275-1282); with another vkey an
// ordinary key with the scan code's low byte (1257-1273). Neither makes WM_INPUT (1576).
// With NumLock on, the keypad's scan codes without the extended flag are its digits (1293-1314;
// Wine: the cursor keys), unless shift is held (Wine: server/queue.c queue_keyboard_message;
// Windows' "fake shift" up/down around the key isn't modelled). NumLock and shift are read as
// each INPUT comes: SendInput takes the keys before a scan code in (see there).
fn key_input(vk: u16, scan: u16, flags: u32) -> Option<Injected> {
    let up = flags & KEYEVENTF_KEYUP != 0;
    let message = |vkey: u8, scancode: u8, extended: bool| {
        let key = host::KeyMessage {
            scancode,
            vkey,
            extended,
            repeat: false,
            time: None,
        };
        if up {
            host::Message::KeyUp(key)
        } else {
            host::Message::KeyDown(key)
        }
    };
    let mut extended = flags & KEYEVENTF_EXTENDEDKEY != 0;
    let scancode = (scan & 0xff) as u8;
    if flags & KEYEVENTF_UNICODE != 0 {
        return Some(match vk {
            0 => Injected::Packet(message(VK_PACKET, 0, false), scan),
            v if v == VK_PACKET as u16 => {
                Injected::Packet(message(VK_PACKET, 0, false), scancode as u16)
            }
            v => Injected::Host(
                message(key_side(v as u8, extended), scancode, extended),
                false,
            ),
        });
    }
    let vkey = if flags & KEYEVENTF_SCANCODE != 0 {
        // Wine: server/queue.c queue_keyboard_message: the keypad's digits with NumLock on
        // and no shift held (shift un-NumLocks the keypad: its cursor keys).
        let (numlock, shift) = {
            let st = lock();
            (
                st.input.key_state(0x90) & KEY_TOGGLED != 0,
                st.input.key_state(0x10) & KEY_DOWN != 0,
            )
        };
        let v = match numpad_digit(scancode) {
            Some(digit) if numlock && !shift && !extended => digit,
            _ => scan_vkey(scancode, extended),
        };
        // (map_scan_to_kbd_vkey: the extended flag is the scan code's own.)
        extended = extended && v != 0;
        // The right shift's scan code: the left shift's state, unless extended.
        if v == 0xa1 {
            key_side(0x10, extended)
        } else {
            v
        }
    } else {
        key_side(vk as u8, extended)
    };
    Some(Injected::Host(message(vkey, scancode, extended), true))
}

/// The side a shift, control or alt key `vk` presses in the key state (see key_input).
fn key_side(vk: u8, extended: bool) -> u8 {
    match vk {
        0x10 | 0xa0 => 0xa0 | extended as u8,
        0xa1 => 0xa1,
        0x11 | 0xa2 | 0xa3 => 0xa2 | extended as u8,
        0x12 | 0xa4 | 0xa5 => 0xa4 | extended as u8,
        v => v,
    }
}

/// The keypad digit (or VK_DECIMAL) a non-extended keypad scan code is with NumLock on (the US
/// layout's keypad; Windows: tests/input.c 1293-1314, scan 0x4b is VK_NUMPAD4).
fn numpad_digit(scan: u8) -> Option<u8> {
    Some(match scan {
        0x47 => 0x67, // VK_NUMPAD7
        0x48 => 0x68,
        0x49 => 0x69,
        0x4b => 0x64,
        0x4c => 0x65,
        0x4d => 0x66,
        0x4f => 0x61,
        0x50 => 0x62,
        0x51 => 0x63,
        0x52 => 0x60, // VK_NUMPAD0
        0x53 => 0x6e, // VK_DECIMAL
        _ => return None,
    })
}

const MOUSEEVENTF_MOVE: u32 = 0x1;
const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
const MOUSEEVENTF_WHEEL: u32 = 0x800;
const MOUSEEVENTF_XDOWN: u32 = 0x80;
const MOUSEEVENTF_XUP: u32 = 0x100;
const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
// provenance: wine-informed server/queue.c queue_mouse_message (messages[] table and loop, lines ~2186-2280); dlls/win32u/input.c update_mouse_coords (641-677) (borderline: see plans/PROVENANCE_INVENTORY.md)

/// One MOUSEINPUT as the queue's mouse messages: motion first, then the buttons in
/// MOUSEEVENTF_* order, then the wheel (the order of the flag bits, which is the order
/// server/queue.c queue_mouse_message posts them in).
// Wine: dlls/win32u/input.c update_mouse_coords: absolute coordinates are 0..65535 over the
// primary monitor; relative ones are accelerated by SPI_GETMOUSE, which is off here (wnd.rs),
// so they are taken as they are.
fn mouse_input(
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    held: &mut host::MouseButton,
) -> Vec<host::Message> {
    let mut out = Vec::new();
    if flags & MOUSEEVENTF_MOVE != 0 {
        if flags & MOUSEEVENTF_ABSOLUTE != 0 {
            let (w, h) = crate::user32::screen();
            // (i64 products of an i32 and a u32 can't overflow.)
            let x = ((dx as i64).wrapping_mul(w as i64) >> 16).max(0) as u32;
            let y = ((dy as i64).wrapping_mul(h as i64) >> 16).max(0) as u32;
            out.push(host::Message::MouseMove(host::MouseMessage {
                x,
                y,
                button: host::MouseButton::empty(),
                buttons: *held,
                time: None,
            }));
        } else if (dx, dy) != (0, 0) {
            out.push(host::Message::MouseMotion(dx, dy));
        }
    }
    use host::MouseButton as B;
    for (bit, button, down) in [
        (0x02, B::Left, true),
        (0x04, B::Left, false),
        (0x08, B::Right, true),
        (0x10, B::Right, false),
        (0x20, B::Middle, true),
        (0x40, B::Middle, false),
    ] {
        if flags & bit == 0 {
            continue;
        }
        held.set(button, down);
        let m = host::MouseMessage {
            x: host::AT_CURSOR,
            y: host::AT_CURSOR,
            button,
            buttons: *held,
            time: None,
        };
        out.push(if down {
            host::Message::MouseDown(m)
        } else {
            host::Message::MouseUp(m)
        });
    }
    if flags & (MOUSEEVENTF_XDOWN | MOUSEEVENTF_XUP | MOUSEEVENTF_HWHEEL) != 0 {
        // X buttons and the horizontal wheel: the input state has neither.
        crate::faked::faked!(
            "user32",
            "SendInput X button or horizontal wheel input dropped"
        );
    }
    if flags & MOUSEEVENTF_WHEEL != 0 {
        out.push(host::Message::MouseWheel(data as i32));
    }
    out
}

/// Tests: `msg` arrives from the host, as the queue's next poll takes it.
#[cfg(test)]
pub(crate) fn inject_host(msg: host::Message) {
    let mut q = INJECTED.lock().unwrap_or_else(|e| e.into_inner());
    q.push_back(Injected::Host(msg, true));
    HAS_INJECTED.store(true, std::sync::atomic::Ordering::Release);
}

/// One keyboard event while a WH_KEYBOARD_LL hook is installed, with its KEYBDINPUT's time (0:
/// now) and dwExtraInfo: on the hook's thread the hook runs at once, after what was held; from
/// another it is held for that thread.
fn send_hooked_key(ctx: &mut Context, key: Option<Injected>, time: u32, extra: u64) {
    let (msg, raw, packet) = match key {
        Some(Injected::Host(msg, raw)) => (msg, raw, None),
        Some(Injected::Packet(msg, ch)) => (msg, false, Some(ch)),
        _ => return,
    };
    let time = if time != 0 {
        time
    } else {
        super::message::message_stamp().0
    };
    let item = super::llkeys::Item::Input(msg, raw, packet);
    let held = super::llkeys::Held::injected(item, time, extra);
    if super::llkeys::owner() == ctx.thread_id {
        super::message::poll_host_all();
        super::llkeys::deliver(ctx);
        super::llkeys::send(ctx, held);
    } else {
        // (Windows: the call returns once the hook has run.)
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "SendInput from a thread other than a low-level keyboard hook's returns before the hook has run"
        );
        inject(vec![Injected::Held(held)]);
    }
}

/// Queue synthesized input (`inputs`, in order) and take it into the input state at once, as
/// the queue's next poll would: on Windows it is the raw input thread's at once too.
fn inject(inputs: Vec<Injected>) {
    if inputs.is_empty() {
        return;
    }
    {
        let mut q = INJECTED.lock().unwrap_or_else(|e| e.into_inner());
        q.extend(inputs);
        HAS_INJECTED.store(true, std::sync::atomic::Ordering::Release);
    }
    super::message::poll_host_all();
}

/// sizeof(INPUT) on i386: the type, then the largest of MOUSEINPUT (24 bytes), KEYBDINPUT and
/// HARDWAREINPUT. A 64-bit program's is 40: the union starts at 8 and dwExtraInfo is 8 bytes.
fn input_size(long_mode: bool) -> u32 {
    if long_mode { 40 } else { 28 }
}

/// TrackMouseEvent. Nothing is tracked: a TME_QUERY answers as with no request made (rows:
/// "query.idle"), and any other request is TRUE with no WM_MOUSELEAVE or WM_MOUSEHOVER to follow
/// (faked). A cbSize that isn't the program's TRACKMOUSEEVENT, 24 bytes for a 64-bit one and 16
/// for a 32-bit one, is FALSE with ERROR_INVALID_PARAMETER (rows: "query cbsize",
/// testdata/user32_64_input{,.w64}.wine.txt).
// Microsoft: "TrackMouseEvent function", "TRACKMOUSEEVENT structure"
#[win32_derive::dllexport(nolock)]
pub fn TrackMouseEvent(ctx: &mut Context, lpEventTrack: u32) -> u32 {
    const TME_QUERY: u32 = 0x4000_0000;
    let long_mode = ctx.cpu.long_mode();
    let size = if long_mode { 24 } else { 16 };
    let Some([cb_size, flags]) = crate::Ptr::<[u32; 2]>::new(lpEventTrack).read(&ctx.memory) else {
        crate::guest::bad_pointer("TrackMouseEvent", lpEventTrack);
        return 0;
    };
    if cb_size != size {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if flags & TME_QUERY == 0 {
        // (Issue 1031: unlogged.)
        crate::faked::faked!(
            "user32",
            "TrackMouseEvent: no WM_MOUSELEAVE or WM_MOUSEHOVER is sent (TRUE)"
        );
        return 1;
    }
    // dwFlags, hwndTrack (8 bytes in a 64-bit program) and dwHoverTime: all zero.
    let at = lpEventTrack.wrapping_add(4);
    let written = if long_mode {
        crate::Ptr::<[u32; 4]>::new(at).write(&mut ctx.memory, [0; 4])
    } else {
        crate::Ptr::<[u32; 3]>::new(at).write(&mut ctx.memory, [0; 3])
    };
    if written.is_none() {
        crate::guest::bad_pointer("TrackMouseEvent", lpEventTrack);
        return 0;
    }
    1
}

// Wine: dlls/win32u/input.c NtUserSendInput: a size other than sizeof(INPUT) and a count of 0
// are ERROR_INVALID_PARAMETER, a NULL array ERROR_NOACCESS (all returning 0); INPUT_HARDWARE
// stops there with ERROR_CALL_NOT_IMPLEMENTED; the result is how many were sent.
#[win32_derive::dllexport(nolock)]
pub fn SendInput(ctx: &mut Context, cInputs: u32, pInputs: u32, cbSize: i32) -> u32 {
    let long_mode = ctx.cpu.long_mode();
    let size = input_size(long_mode);
    // Where the union starts, and dwExtraInfo in MOUSEINPUT.
    let (union_at, extra_at): (u32, u32) = if long_mode { (8, 32) } else { (4, 24) };
    if cbSize as u32 != size || cInputs == 0 {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if pInputs == 0 {
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    let mut held = lock().input.mouse.held();
    let hooked = !super::hooks::ll_chain(ctx, WH_MOUSE_LL).is_empty();
    let mut out = Vec::new();
    let mut sent = 0;
    for i in 0..cInputs {
        let at = pInputs.wrapping_add(i.wrapping_mul(size));
        let read = |off: u32| ctx.memory.read::<u32>(at.wrapping_add(off));
        // A member of the union, by its offset from the union's start.
        let member = |off: u32| read(union_at.saturating_add(off));
        match read(0) {
            0 => {
                let inputs = mouse_input(
                    member(0) as i32,
                    member(4) as i32,
                    member(8),
                    member(12),
                    &mut held,
                );
                let (data, time) = (member(8), member(16));
                let extra = if long_mode {
                    ctx.memory.read::<u64>(at.wrapping_add(extra_at))
                } else {
                    u64::from(read(extra_at))
                };
                // (RAWMOUSE.ulExtraInformation is a ULONG.)
                let raw = raw_mouse(&inputs, member(12), data, extra as u32);
                if hooked {
                    // (Through the hooks one INPUT at a time, in order with what came before.)
                    inject(std::mem::take(&mut out));
                    inject_mouse(ctx, inputs, raw, data, time, extra);
                } else {
                    out.extend(raw.map(Injected::Raw));
                    out.extend(inputs.into_iter().map(|m| Injected::Host(m, false)));
                }
            }
            1 => {
                let flags = member(4);
                if flags & KEYEVENTF_SCANCODE != 0 {
                    // A keypad scan code follows NumLock and shift as the INPUTs before it
                    // left them (Wine: server/queue.c takes each INPUT in order).
                    inject(std::mem::take(&mut out));
                }
                let key = key_input(member(0) as u16, (member(0) >> 16) as u16, flags);
                if super::llkeys::active() {
                    // (Through the hook one INPUT at a time, in order with what came before.)
                    inject(std::mem::take(&mut out));
                    // KEYBDINPUT's dwExtraInfo, a ULONG_PTR: at 12 in the union, 16 for 64 bits.
                    let extra = if long_mode {
                        ctx.memory.read::<u64>(at.wrapping_add(24))
                    } else {
                        u64::from(member(12))
                    };
                    send_hooked_key(ctx, key, member(8), extra);
                } else {
                    out.extend(key);
                }
            }
            2 => {
                inject(out);
                crate::kernel32::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
                return 0;
            }
            _ => {}
        }
        sent = i.wrapping_add(1);
    }
    inject(out);
    sent
}

// Wine: dlls/user32/input.c keybd_event (one INPUT_KEYBOARD through SendInput).
#[win32_derive::dllexport(nolock)]
pub fn keybd_event(
    ctx: &mut Context,
    bVk: u32,
    bScan: u32,
    dwFlags: u32,
    dwExtraInfo: crate::Uptr,
) {
    // (BYTE arguments: their low bytes.)
    let key = key_input(bVk as u8 as u16, bScan as u8 as u16, dwFlags);
    if super::llkeys::active() {
        send_hooked_key(ctx, key, 0, dwExtraInfo.0);
    } else {
        inject(key.into_iter().collect());
    }
}

// Wine: dlls/user32/input.c mouse_event (one INPUT_MOUSE through SendInput).
#[win32_derive::dllexport(nolock)]
pub fn mouse_event(
    ctx: &mut Context,
    dwFlags: u32,
    dx: u32,
    dy: u32,
    dwData: u32,
    dwExtraInfo: u32,
) {
    let mut held = lock().input.mouse.held();
    let inputs = mouse_input(dx as i32, dy as i32, dwData, dwFlags, &mut held);
    let raw = raw_mouse(&inputs, dwFlags, dwData, dwExtraInfo);
    inject_mouse(ctx, inputs, raw, dwData, 0, u64::from(dwExtraInfo));
}

const WH_MOUSE_LL: i32 = 14;
/// MSLLHOOKSTRUCT flags: the input came from SendInput or mouse_event.
const LLMHF_INJECTED: u32 = 1;

/// Injected mouse input (one INPUT_MOUSE's messages), through this thread's WH_MOUSE_LL hooks
/// first. Wine: server/queue.c queue_mouse_message: every message of the event is at the one
/// screen position the event moves the cursor to (else where it is), each goes to the hooks
/// (send_hook_ll_message: an MSLLHOOKSTRUCT with mouseData = data << 16, LLMHF_INJECTED, the
/// input's time or now, its extra info) before it is queued, and a nonzero hook result drops it.
/// Without such a hook the input goes in at once, as before.
fn inject_mouse(
    ctx: &mut Context,
    inputs: Vec<host::Message>,
    raw: Option<super::rawinput::RawEvent>,
    data: u32,
    time: u32,
    extra: u64,
) {
    // Wine: queue_mouse_message dispatches the raw input before the hooks see the messages:
    // their verdict, or a SetCursorPos inside one, doesn't change it.
    inject(raw.map(Injected::Raw).into_iter().collect());
    let chain = super::hooks::ll_chain(ctx, WH_MOUSE_LL);
    if chain.is_empty() || inputs.is_empty() {
        inject(
            inputs
                .into_iter()
                .map(|m| Injected::Host(m, false))
                .collect(),
        );
        return;
    }
    // (Canvas coordinates, as the input state keeps them; the hook gets screen ones.)
    let (cx, cy) = {
        let st = lock();
        (st.input.mouse.x, st.input.mouse.y)
    };
    let (x, y) = inputs
        .iter()
        .find_map(|m| match m {
            host::Message::MouseMove(m) => Some((m.x as i32, m.y as i32)),
            host::Message::MouseMotion(dx, dy) => {
                Some((cx.wrapping_add(*dx), cy.wrapping_add(*dy)))
            }
            _ => None,
        })
        .unwrap_or((cx, cy));
    let time = if time != 0 {
        time
    } else {
        super::message::message_stamp().0
    };
    // Buttons a hook dropped the press or release of: the messages after it don't carry the
    // change (the button's state stays as it was).
    let mut dropped: Vec<(host::MouseButton, bool)> = Vec::new();
    for mut msg in inputs {
        use host::MouseButton as B;
        if let host::Message::MouseDown(m)
        | host::Message::MouseUp(m)
        | host::Message::MouseMove(m) = &mut msg
        {
            for &(b, down) in &dropped {
                m.buttons.set(b, !down);
            }
        }
        let button = |m: &host::MouseMessage, l: u32, r: u32, mid: u32| {
            if m.button == B::Left {
                Some(l)
            } else if m.button == B::Right {
                Some(r)
            } else if m.button == B::Middle {
                Some(mid)
            } else {
                None
            }
        };
        let wm = match &msg {
            host::Message::MouseMove(_) | host::Message::MouseMotion(..) => Some(0x200), // WM_MOUSEMOVE
            host::Message::MouseDown(m) => button(m, 0x201, 0x204, 0x207),
            host::Message::MouseUp(m) => button(m, 0x202, 0x205, 0x208),
            host::Message::MouseWheel(_) => Some(0x20a), // WM_MOUSEWHEEL
            _ => None,
        };
        // (A move to where the cursor already is: Wine queues no WM_MOUSEMOVE, so no hook call.)
        let still = matches!(&msg, host::Message::MouseMove(_)) && (x, y) == (cx, cy);
        let Some(wm) = wm.filter(|_| !still) else {
            inject(vec![Injected::Host(msg, false)]);
            continue;
        };
        let (ox, oy) = super::window::canvas_origin();
        let info = [
            x.wrapping_add(ox) as u32,
            y.wrapping_add(oy) as u32,
            data << 16,
            LLMHF_INJECTED,
            time,
        ];
        // dwExtraInfo is a ULONG_PTR: in a 64-bit program's struct at 24, after padding.
        let wide_extra = [0, extra as u32, (extra >> 32) as u32];
        let extra_words: &[u32] = if ctx.cpu.long_mode() {
            &wide_extra
        } else {
            &wide_extra[1..2]
        };
        // The MSLLHOOKSTRUCT below the stack, as cbt_create's CREATESTRUCT (wnd.rs).
        let saved_esp = ctx.cpu.regs.esp;
        let at = saved_esp.wrapping_sub(0x40) & !0xf;
        for (i, v) in info.iter().chain(extra_words).enumerate() {
            ctx.memory
                .write::<u32>(at.wrapping_add(4u32.wrapping_mul(i as u32)), *v);
        }
        ctx.cpu.regs.esp = at;
        let r = super::hooks::call_ll_hooks(ctx, chain.clone(), wm, at);
        ctx.cpu.regs.esp = saved_esp;
        if r != 0 {
            log::info!("WH_MOUSE_LL hook dropped mouse message {wm:#x}");
            match &msg {
                host::Message::MouseDown(m) => dropped.push((m.button, true)),
                host::Message::MouseUp(m) => dropped.push((m.button, false)),
                _ => {}
            }
            continue;
        }
        // A hook that moved the cursor (SetCursorPos) doesn't change where the move ends.
        let msg = match msg {
            host::Message::MouseMotion(..) => {
                let st = lock();
                host::Message::MouseMotion(
                    x.wrapping_sub(st.input.mouse.x),
                    y.wrapping_sub(st.input.mouse.y),
                )
            }
            msg => msg,
        };
        inject(vec![Injected::Host(msg, false)]);
    }
}

/// One MOUSEINPUT's raw input (`inputs`: its messages, mouse_input). Wine: server/queue.c
/// queue_mouse_message and rawmouse_init: relative motion (MOUSE_MOVE_RELATIVE) the cursor's
/// distance to where the input moves it, the buttons' and the wheel's RI_MOUSE_* flags, the
/// input's extra info; none when it moves nothing and has no button or wheel.
fn raw_mouse(
    inputs: &[host::Message],
    flags: u32,
    data: u32,
    extra: u32,
) -> Option<super::rawinput::RawEvent> {
    let (cx, cy) = {
        let st = lock();
        (st.input.mouse.x, st.input.mouse.y)
    };
    let (x, y) = inputs
        .iter()
        .find_map(|m| match m {
            host::Message::MouseMove(m) => {
                Some(((m.x as i32).wrapping_sub(cx), (m.y as i32).wrapping_sub(cy)))
            }
            host::Message::MouseMotion(dx, dy) => Some((*dx, *dy)),
            _ => None,
        })
        .unwrap_or((0, 0));
    // MOUSEEVENTF_LEFTDOWN.. MIDDLEUP (bits 1..6) -> RI_MOUSE_LEFT_BUTTON_DOWN.. (bits 0..5).
    let mut buttons = ((flags >> 1) & 0x3f) as u16;
    let mut button_data = 0;
    if flags & MOUSEEVENTF_WHEEL != 0 {
        buttons |= super::rawinput::RI_MOUSE_WHEEL;
        button_data = data as u16;
    }
    if (x, y, buttons) == (0, 0, 0) {
        return None;
    }
    Some(super::rawinput::RawEvent::Mouse {
        flags: 0,
        buttons,
        data: button_data,
        x,
        y,
        extra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent_key(m: Option<Injected>) -> (bool, u8, u8, bool) {
        let (Some(Injected::Host(m, _)) | Some(Injected::Packet(m, _))) = m else {
            panic!("not a key");
        };
        match m {
            host::Message::KeyDown(k) => (true, k.vkey, k.scancode, k.extended),
            host::Message::KeyUp(k) => (false, k.vkey, k.scancode, k.extended),
            _ => panic!("not a key message"),
        }
    }

    /// SendInput's keyboard input as Wine's send_hardware_message and queue_keyboard_message
    /// make it: a scan code names the key, the generic modifiers become a side.
    #[test]
    fn send_input_keys_as_wine() {
        // keybd_event(0, DIK_F, KEYEVENTF_SCANCODE): 'F'.
        assert_eq!(
            sent_key(key_input(0, 0x21, KEYEVENTF_SCANCODE)),
            (true, b'F', 0x21, false)
        );
        // Extended scan codes: right control, the arrow keys (not the keypad's).
        assert_eq!(
            sent_key(key_input(
                0,
                0x1d,
                KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY
            )),
            (true, 0xa3, 0x1d, true)
        );
        assert_eq!(
            sent_key(key_input(
                0,
                0x48,
                KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
            )),
            (false, 0x26, 0x48, true)
        );
        // VK_SHIFT is the left shift unless extended; the scan code is the caller's, even 0.
        assert_eq!(sent_key(key_input(0x10, 0, 0)), (true, 0xa0, 0, false));
        assert_eq!(
            sent_key(key_input(0x10, 0x36, KEYEVENTF_EXTENDEDKEY)),
            (true, 0xa1, 0x36, true)
        );
        assert_eq!(
            sent_key(key_input(0x20, 0x39, KEYEVENTF_KEYUP)),
            (false, 0x20, 0x39, false)
        );
        // KEYEVENTF_UNICODE: a VK_PACKET key with the character, no WM_INPUT; with a vkey, that
        // key and the scan code's low byte (Windows: tests/input.c 1206-1282, 1576).
        assert!(matches!(
            key_input(0, 0x3c0, KEYEVENTF_UNICODE),
            Some(Injected::Packet(_, 0x3c0))
        ));
        assert!(matches!(
            key_input(VK_PACKET as u16, 0x3c0, KEYEVENTF_UNICODE),
            Some(Injected::Packet(_, 0xc0))
        ));
        assert_eq!(
            sent_key(key_input(0x11, 0x3c0, KEYEVENTF_UNICODE)),
            (true, 0xa2, 0xc0, false)
        );
        assert!(matches!(
            key_input(0x11, 0x3c0, KEYEVENTF_UNICODE),
            Some(Injected::Host(_, false))
        ));
    }

    /// The side of shift, control and alt that injected keys press, as Windows' key state has
    /// it (tests/input.c rshift, lshift_ext, rshift_ext, shift_ext, rcontrol, rmenu, rshift_scan).
    #[test]
    fn injected_key_sides_as_windows() {
        let side = |vk: u16, scan: u16, flags: u32| sent_key(key_input(vk, scan, flags)).1;
        assert_eq!(side(0xa1, 1, 0), 0xa1); // VK_RSHIFT: the right shift (Wine: the left)
        assert_eq!(side(0xa0, 1, KEYEVENTF_EXTENDEDKEY), 0xa1); // lshift_ext
        assert_eq!(side(0x10, 1, KEYEVENTF_EXTENDEDKEY), 0xa1); // shift_ext
        assert_eq!(side(0x10, 1, 0), 0xa0);
        assert_eq!(side(0xa3, 1, 0), 0xa2); // rcontrol: the left control
        assert_eq!(side(0xa5, 1, 0), 0xa4); // rmenu: the left alt
        assert_eq!(side(0xa2, 1, KEYEVENTF_EXTENDEDKEY), 0xa3);
        // The right shift's scan code is the left shift's state (rshift_scan).
        assert_eq!(side(0, 0x36, KEYEVENTF_SCANCODE), 0xa0);
    }

    /// SendInput's mouse input: motion, then each button's press or release, then the wheel.
    #[test]
    fn send_input_mouse_order() {
        let mut held = host::MouseButton::empty();
        let out = mouse_input(10, -5, 120, 0x1 | 0x2 | 0x800, &mut held);
        assert!(matches!(out[0], host::Message::MouseMotion(10, -5)));
        assert!(
            matches!(&out[1], host::Message::MouseDown(m) if m.button == host::MouseButton::Left && m.x == host::AT_CURSOR)
        );
        assert!(matches!(out[2], host::Message::MouseWheel(120)));
        assert_eq!(held, host::MouseButton::Left);
        let out = mouse_input(0, 0, 0, 0x4, &mut held);
        assert!(matches!(&out[0], host::Message::MouseUp(m) if m.buttons.is_empty()));
    }

    /// A tap (a MouseTo's way in segments, then a click), then the cursor parked elsewhere
    /// before the program read any of it: the click is read where the tap was, the park's
    /// motion only after.
    #[test]
    fn click_read_before_later_motion() {
        let mut m = Mouse::default();
        m.dx = 30;
        m.segment();
        m.dx = 10;
        m.segment();
        // The click: press and release, both before the program's next read.
        m.buttons[0] = KEY_DOWN;
        m.pressed[0] = KEY_DOWN;
        m.buttons[0] = 0;
        // The park's motion.
        m.buttons_first();
        m.dx += 500;
        let reads: Vec<_> = (0..6).map(|_| m.take_state()).collect();
        let up = [0; MOUSE_BUTTONS];
        let mut down = up;
        down[0] = KEY_DOWN;
        assert_eq!(
            reads,
            [
                ((30, 0), up),
                ((10, 0), up),
                ((0, 0), up),   // rests over the target
                ((0, 0), down), // the press
                ((0, 0), up),   // the release
                ((500, 0), up), // then the park
            ]
        );
    }

    /// A key's buffered event carries when it happened (the host's time, e.g. the page's
    /// event.timeStamp), not when it was taken; without one, now.
    #[test]
    fn event_time_from_host() {
        let mut input = Input::default();
        input.set_buffer_size(true, 8);
        let key = |time| host::KeyMessage {
            scancode: 0x1e,
            vkey: b'A',
            extended: false,
            repeat: false,
            time,
        };
        input.on_key(&key(Some(1000)), true);
        input.on_key(&key(Some(1120)), false);
        let (events, _) = input.take_events(true, 8, false, false);
        assert_eq!(
            events.iter().map(|e| e.time).collect::<Vec<_>>(),
            [1000, 1120]
        );
        let before = host::host().time();
        input.on_key(&key(None), true);
        let (events, _) = input.take_events(true, 8, false, false);
        assert!(events.iter().all(|e| e.time >= before));
    }

    /// A DirectInput key event for the scan code `scancode` (A is 0x1e).
    fn key(input: &mut Input, scancode: u8, down: bool) {
        let key = host::KeyMessage {
            scancode,
            vkey: b'A',
            extended: false,
            repeat: false,
            time: None,
        };
        input.on_key(&key, down);
    }

    /// A tap between two GetDeviceState reads: the next read sees it down, the one after up.
    #[test]
    fn latch_tap_between_reads_seen_once() {
        let mut input = Input::default();
        let mut latch = KeyLatch::default();
        assert_eq!(latch.read(&input, host::host().time())[0x1e], 0);
        key(&mut input, 0x1e, true);
        key(&mut input, 0x1e, false);
        assert_eq!(input.dik_state()[0x1e], 0);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], KEY_DOWN);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], 0);
    }

    /// A key held across reads reads down at each, then up once released, as without the latch.
    #[test]
    fn latch_key_held_across_reads() {
        let mut input = Input::default();
        let mut latch = KeyLatch::default();
        key(&mut input, 0x1e, true);
        for _ in 0..3 {
            assert_eq!(latch.read(&input, host::host().time())[0x1e], KEY_DOWN);
        }
        key(&mut input, 0x1e, false);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], 0);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], 0);
    }

    /// Two taps between reads: one press (down at one read, then up), not one per tap.
    #[test]
    fn latch_double_tap_reads_as_one_press() {
        let mut input = Input::default();
        let mut latch = KeyLatch::default();
        for _ in 0..2 {
            key(&mut input, 0x1e, true);
            key(&mut input, 0x1e, false);
        }
        assert_eq!(latch.read(&input, host::host().time())[0x1e], KEY_DOWN);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], 0);
        // Released then pressed again between reads: down at the read (it is down anyway).
        key(&mut input, 0x1e, true);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], KEY_DOWN);
        key(&mut input, 0x1e, false);
        key(&mut input, 0x1e, true);
        assert_eq!(latch.read(&input, host::host().time())[0x1e], KEY_DOWN);
    }

    /// Each device has its own latch: one device's read doesn't use up another's tap; and a
    /// (re)acquired device doesn't see taps from before.
    #[test]
    fn latch_per_device_and_sync() {
        let mut input = Input::default();
        let (mut a, mut b) = (KeyLatch::default(), KeyLatch::default());
        key(&mut input, 0x1e, true);
        key(&mut input, 0x1e, false);
        assert_eq!(a.read(&input, host::host().time())[0x1e], KEY_DOWN);
        assert_eq!(b.read(&input, host::host().time())[0x1e], KEY_DOWN);
        key(&mut input, 0x1e, true);
        key(&mut input, 0x1e, false);
        a.sync(&input);
        assert_eq!(a.read(&input, host::host().time())[0x1e], 0);
    }

    /// GetAsyncKeyState: a tap between calls reads 0x8001 once, then 0.
    #[test]
    fn async_tap_between_calls_seen_once() {
        let mut input = Input::default();
        input.set_key(b'A', true, true, 100);
        input.set_key(b'A', false, false, 150);
        assert_eq!(input.async_key_state(b'A' as u32, 300), 0x8001);
        assert_eq!(input.async_key_state(b'A' as u32, 400), 0);
    }

    /// Held across calls: 0x8001 (pressed since), then 0x8000 while held, 0 once released.
    #[test]
    fn async_key_held_across_calls() {
        let mut input = Input::default();
        input.set_key(b'A', true, true, 100);
        assert_eq!(input.async_key_state(b'A' as u32, 200), 0x8001);
        assert_eq!(input.async_key_state(b'A' as u32, 300), 0x8000);
        input.set_key(b'A', false, false, 350);
        assert_eq!(input.async_key_state(b'A' as u32, 400), 0);
    }

    /// Two taps between calls: one press, 0x8001 then 0.
    #[test]
    fn async_double_tap_reads_as_one_press() {
        let mut input = Input::default();
        for t in [100, 200] {
            input.set_key(b'A', true, true, t);
            input.set_key(b'A', false, false, t + 50);
        }
        assert_eq!(input.async_key_state(b'A' as u32, 300), 0x8001);
        assert_eq!(input.async_key_state(b'A' as u32, 400), 0);
    }

    /// A DirectInput tap older than ASYNC_LATCH_MS since its release isn't latched.
    #[test]
    fn latch_expires() {
        let mut input = Input::default();
        let mut latch = KeyLatch::default();
        key(&mut input, 0x1e, true);
        key(&mut input, 0x1e, false);
        let late = host::host().time().wrapping_add(ASYNC_LATCH_MS + 1);
        assert_eq!(latch.read(&input, late)[0x1e], 0);
    }

    // provenance: wine-data dlls/user32/tests/input.c test_get_async_key_state (lines 3603-3604) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine's user32 test_get_async_key_state: a key outside 0..255 (1000000, -1000000) is 0.
    #[test]
    fn async_out_of_range_is_zero() {
        let mut input = Input::default();
        assert_eq!(input.async_key_state(1000000, 0), 0);
        assert_eq!(input.async_key_state(-1000000i32 as u32, 0), 0);
    }

    /// A tap no call saw for longer than ASYNC_LATCH_MS keeps only Wine's 0x0001 bit; the
    /// toggle bit (caps lock) never shows in GetAsyncKeyState's result.
    #[test]
    fn async_latch_expires_and_no_toggle_bit() {
        let mut input = Input::default();
        input.set_key(b'A', true, true, 100);
        input.set_key(b'A', false, false, 150);
        assert_eq!(
            input.async_key_state(b'A' as u32, 150 + ASYNC_LATCH_MS + 1),
            0x0001
        );
        input.set_key(0x14, true, true, 100); // VK_CAPITAL
        assert_eq!(input.async_key_state(0x14, 200), 0x8001);
        input.set_key(0x14, false, false, 250);
        assert_eq!(input.async_key_state(0x14, 300), 0);
    }

    /// A mouse button clicked between GetDeviceState reads (no MouseTo under way): the next read
    /// sees it down, the one after up (Mouse::pressed).
    #[test]
    fn mouse_click_between_reads_seen_once() {
        let mut input = Input::default();
        let mut held = host::MouseButton::empty();
        held |= host::MouseButton::Left;
        input.set_buttons(held, None);
        input.set_buttons(host::MouseButton::empty(), None);
        let mut down = [0; MOUSE_BUTTONS];
        down[0] = KEY_DOWN;
        assert_eq!(input.mouse.take_state().1, down);
        assert_eq!(input.mouse.take_state().1, [0; MOUSE_BUTTONS]);
        // Held across reads: down at each.
        input.set_buttons(held, None);
        assert_eq!(input.mouse.take_state().1, down);
        assert_eq!(input.mouse.take_state().1, down);
        // GetAsyncKeyState(VK_LBUTTON) latches the same way.
        input.set_buttons(host::MouseButton::empty(), None);
        input.set_buttons(held, None);
        input.set_buttons(host::MouseButton::empty(), None);
        let now = host::host().time();
        assert_eq!(input.async_key_state(0x01, now), 0x8001);
        assert_eq!(input.async_key_state(0x01, now), 0);
    }

    /// A full buffer drops new events (not the oldest) and stays overflowed, queuing nothing,
    /// until a read takes the events; a peek doesn't clear it.
    #[test]
    fn buffer_overflow_drops_new_events() {
        let mut buffer = EventBuffer::default();
        buffer.size = 2;
        let event = |sequence| DeviceEvent {
            ofs: 0x1e,
            data: 0x80,
            time: 0,
            sequence,
        };
        for sequence in 0..3 {
            buffer.push(event(sequence));
        }
        let (events, overflowed) = buffer.take(usize::MAX, true);
        assert_eq!(
            events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [0, 1]
        );
        assert!(overflowed);
        // Overflowed: nothing more is queued, even with room after a peek.
        buffer.push(event(3));
        let (events, overflowed) = buffer.take(1, false);
        assert_eq!(events.iter().map(|e| e.sequence).collect::<Vec<_>>(), [0]);
        assert!(overflowed);
        // The read cleared it: events queue again.
        buffer.push(event(4));
        let (events, overflowed) = buffer.take(usize::MAX, false);
        assert_eq!(
            events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [1, 4]
        );
        assert!(!overflowed);
    }

    /// A tap's press and release buffered before one read: the read returns up to the press,
    /// the next the release and the rest. A flush (no split) and a held key's lone release don't
    /// split; mouse motion doesn't.
    #[test]
    fn tap_split_between_reads() {
        let event = |ofs, data, sequence| DeviceEvent {
            ofs,
            data,
            time: 0,
            sequence,
        };
        let mut input = Input::default();
        input.set_buffer_size(true, 16);
        for e in [
            event(0x1c, 0, 0),    // a held key's release
            event(0x1e, 0x80, 1), // A down
            event(0x1f, 0x80, 2), // S down
            event(0x1e, 0, 3),    // A up
            event(0x1f, 0, 4),    // S up
        ] {
            input.keyboard_buffer.push(e);
        }
        let seq = |(events, _): (Vec<DeviceEvent>, bool)| {
            events.iter().map(|e| e.sequence).collect::<Vec<_>>()
        };
        assert_eq!(seq(input.take_events(true, 16, true, true)), [0, 1, 2]);
        assert_eq!(seq(input.take_events(true, 16, false, true)), [0, 1, 2]);
        assert_eq!(seq(input.take_events(true, 16, false, true)), [3, 4]);
        // A flush takes everything.
        input.keyboard_buffer.push(event(0x1e, 0x80, 5));
        input.keyboard_buffer.push(event(0x1e, 0, 6));
        assert_eq!(
            seq(input.take_events(true, usize::MAX, false, false)),
            [5, 6]
        );
        // Mouse: motion between a click's press and release doesn't split; the release does.
        input.set_buffer_size(false, 16);
        for e in [
            event(MOUSE_BUTTON_0, 0x80, 7),
            event(MOUSE_AXIS_X, 5, 8),
            event(MOUSE_BUTTON_0, 0, 9),
        ] {
            input.mouse_buffer.push(e);
        }
        assert_eq!(seq(input.take_events(false, 16, false, true)), [7, 8]);
        assert_eq!(seq(input.take_events(false, 16, false, true)), [9]);
    }

    /// With no MouseTo under way (pointer lock), motion and buttons are read together as before.
    #[test]
    fn no_reads_queued_no_change() {
        let mut m = Mouse::default();
        m.buttons[0] = KEY_DOWN;
        m.pressed[0] = KEY_DOWN;
        m.buttons_first();
        m.dx += 7;
        let mut down = [0; MOUSE_BUTTONS];
        down[0] = KEY_DOWN;
        assert_eq!(m.take_state(), ((7, 0), down));
    }
}
