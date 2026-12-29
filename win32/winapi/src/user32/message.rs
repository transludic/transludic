// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::{collections::VecDeque, sync::LazyLock};

use runtime::Context;

use crate::{
    POINT, Ptr,
    dllexport::win32flags,
    trace,
    user32::{HACCEL, HWND, State, char_for_key, layout::WideMsg, lock, message_vkey},
};

/// If THESEUS_TRACE includes "wm", log all Windows messages.
static LOG_MESSAGES: LazyLock<bool> =
    LazyLock::new(|| !matches!(trace::get_uncached("wm"), trace::Trace::None));

pub type WPARAM = u32;
pub type LPARAM = u32;

#[derive(win32_derive::ABIEnum, Clone, Copy, Debug)]
pub enum WM {
    ACTIVATE = 0x6,
    SETFOCUS = 0x7,
    PAINT = 0xf,
    QUIT = 0x12,
    SHOWWINDOW = 0x18,
    ACTIVATEAPP = 0x1c,
    KEYDOWN = 0x100,
    KEYUP = 0x101,
    CHAR = 0x102,
    SYSKEYDOWN = 0x104,
    SYSKEYUP = 0x105,
    TIMER = 0x113,
    MOUSEMOVE = 0x200,
    LBUTTONDOWN = 0x201,
    LBUTTONUP = 0x202,
    RBUTTONDOWN = 0x204,
    RBUTTONUP = 0x205,
    MBUTTONDOWN = 0x207,
    MBUTTONUP = 0x208,
    MOUSEWHEEL = 0x20a,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct MSG {
    pub(crate) hwnd: HWND,
    pub(crate) message: u32,
    pub(crate) wParam: WPARAM,
    pub(crate) lParam: LPARAM,
    pub(crate) time: u32,
    pub(crate) pt: POINT,
}

/// Where a queued message of QS_* kind `bits` stands in the order GetMessage retrieves in
/// (Microsoft's GetMessage page: sent messages, posted messages, input, sent messages again,
/// WM_PAINT, WM_TIMER): posted messages and the host's focus changes, then input, then SetTimer's.
/// WM_PAINT isn't queued: it comes between input and timers (State::next_message).
fn rank(bits: u32) -> u8 {
    if bits & QS_INPUT != 0 {
        1
    } else if bits == QS_TIMER {
        2
    } else {
        0
    }
}

/// What a PeekMessage or GetMessage asks for: a window (null: any; -1: the thread's messages), a
/// message range (0, 0: all) and the QS_* kinds of a PM_QS_* mask (0: all).
#[derive(Clone, Copy)]
struct Filter {
    hwnd: HWND,
    min: u32,
    max: u32,
    qs: u32,
}

impl Filter {
    const ALL: Filter = Filter {
        hwnd: HWND::from_raw(0),
        min: 0,
        max: 0,
        qs: 0,
    };

    fn in_range(&self, message: u32) -> bool {
        (self.min == 0 && self.max == 0) || (self.min..=self.max).contains(&message)
    }

    /// Wine: server/queue.c match_window: a window's messages are its own and its children's.
    fn for_window(&self, windows: &super::Windows, hwnd: HWND) -> bool {
        self.hwnd.is_null()
            || (self.hwnd.is_invalid() && hwnd.is_null())
            || (!self.hwnd.is_invalid()
                && !hwnd.is_null()
                && super::paint::is_self_or_descendant_in(
                    windows,
                    self.hwnd.to_raw(),
                    hwnd.to_raw(),
                ))
    }

    /// Whether the mask looks at messages of kind `bits` (Microsoft's PeekMessage page): input of
    /// any kind for any input bit; posted messages and a pending WM_QUIT for QS_POSTMESSAGE, and
    /// for QS_HOTKEY alone only WM_HOTKEY (`takes_posted`); QS_ALLPOSTMESSAGE alone takes
    /// nothing (recorded: testdata/user32_clip_release.wine.txt). The host's focus changes are
    /// sent messages: no mask holds them.
    fn looks_at(&self, bits: u32) -> bool {
        let asks = if bits & QS_INPUT != 0 {
            QS_INPUT
        } else if bits & QS_POSTED != 0 {
            QS_POSTMESSAGE
        } else if bits & QS_SENDMESSAGE != 0 {
            return true;
        } else {
            bits
        };
        self.qs == 0 || self.qs & asks != 0
    }

    /// Whether the mask takes the posted message numbered `message`.
    fn takes_posted(&self, message: u32) -> bool {
        self.looks_at(QS_POSTED) || (self.qs & QS_HOTKEY != 0 && message == WM_HOTKEY)
    }

    fn takes(&self, windows: &super::Windows, queued: &Queued) -> bool {
        let kind = if queued.bits & QS_POSTED != 0 {
            self.takes_posted(queued.msg.message)
        } else {
            self.looks_at(queued.bits)
        };
        kind && self.in_range(queued.msg.message) && self.for_window(windows, queued.msg.hwnd)
    }
}

#[derive(Default)]
pub struct MessageQueue {
    /// In the order of rank(), oldest first within a rank.
    messages: VecDeque<Queued>,
    quit: Option<MSG>,
    /// A WM_QUIT was retrieved and the queue hasn't been looked at since: GetQueueStatus still
    /// says QS_POSTMESSAGE (Wine's msg.c test_PeekMessage 14530, Windows' answer).
    quit_taken: bool,
    /// QS_* kinds that arrived since they were last looked at (Wine: the queue's changed_bits,
    /// cleared by GetQueueStatus for the kinds it asks about and by PeekMessage/GetMessage for
    /// the kinds they look at).
    changed: u32,
    /// Input held for a WH_KEYBOARD_LL hook (llkeys.rs), oldest first.
    pub(super) held: VecDeque<super::llkeys::Held>,
}

/// Deferred DirectInput notifications collected while holding `user32::lock()` and fired after
/// dropping it so lock rank `DINPUT (34)` is never acquired under `USER32 (35)`.
#[derive(Default)]
pub(super) struct DinputNotify {
    kbd: bool,
    mouse: bool,
    /// Input is held for a low-level hook: its thread's wait for messages ends.
    hook: bool,
}

impl DinputNotify {
    /// Input is held for a low-level hook: fire() ends its thread's wait for messages.
    pub(super) fn wake_hook(&mut self) {
        self.hook = true;
    }

    pub(super) fn fire(self) {
        if self.kbd {
            crate::dinput::notify(crate::dinput::DeviceKind::Keyboard);
        }
        if self.mouse {
            crate::dinput::notify(crate::dinput::DeviceKind::Mouse);
        }
        if self.hook {
            wake_main();
            wake_thread_readers();
            crate::gil::signal();
        }
    }
}

/// A queued message and its QS_* kind: a posted message's is QS_POSTMESSAGE|QS_ALLPOSTMESSAGE
/// (whatever its number: PostMessage(WM_CHAR) too), input's is the hardware kind
/// (hardware_bits), a SetTimer timer's QS_TIMER.
#[derive(Clone, Copy)]
struct Queued {
    msg: WideMsg,
    bits: u32,
    /// A hardware key message's side and VK_PACKET character (Input::retrieved_key).
    key: super::input::KeyExtra,
    /// A timer that PeekMessage returned without removing it: it waits among the posted
    /// messages, ahead of those posted since (Queued::rank).
    seen: bool,
}

impl Queued {
    /// The rank it is queued at.
    fn rank(&self) -> u8 {
        if self.seen { 0 } else { rank(self.bits) }
    }
}

// The QS_* kinds (GetQueueStatus, MsgWaitForMultipleObjects, PM_QS_*).
pub(crate) const QS_KEY: u32 = 0x0001;
pub(crate) const QS_MOUSEMOVE: u32 = 0x0002;
pub(crate) const QS_MOUSEBUTTON: u32 = 0x0004;
pub(crate) const QS_POSTMESSAGE: u32 = 0x0008;
pub(crate) const QS_TIMER: u32 = 0x0010;
pub(crate) const QS_PAINT: u32 = 0x0020;
pub(crate) const QS_SENDMESSAGE: u32 = 0x0040;
pub(crate) const QS_HOTKEY: u32 = 0x0080;
const WM_HOTKEY: u32 = 0x0312;
pub(crate) const QS_ALLPOSTMESSAGE: u32 = 0x0100;
pub(crate) const QS_RAWINPUT: u32 = 0x0400;
pub(crate) const QS_TOUCH: u32 = 0x0800;
pub(crate) const QS_POINTER: u32 = 0x1000;
pub(crate) const QS_SMRESULT: u32 = 0x8000;
// Wine: include/winuser.h QS_INPUT (with QS_TOUCH and QS_POINTER, so QS_ALLINPUT is 0x1cff:
// a Win8+ SDK build passes them). No touch or pointer input arrives here.
pub(crate) const QS_INPUT: u32 =
    QS_KEY | QS_MOUSEMOVE | QS_MOUSEBUTTON | QS_RAWINPUT | QS_TOUCH | QS_POINTER;
pub(crate) const QS_ALLINPUT: u32 =
    QS_INPUT | QS_POSTMESSAGE | QS_TIMER | QS_PAINT | QS_HOTKEY | QS_SENDMESSAGE;
const QS_POSTED: u32 = QS_POSTMESSAGE | QS_ALLPOSTMESSAGE;

/// A hardware (input) message's QS_* kind. Wine: server/queue.c get_hardware_msg_bit: mouse
/// moves QS_MOUSEMOVE, keys QS_KEY, the other mouse messages QS_MOUSEBUTTON.
fn hardware_bits(message: u32) -> u32 {
    match message {
        0x0200 | 0x00a0 => QS_MOUSEMOVE, // WM_MOUSEMOVE, WM_NCMOUSEMOVE
        0x0100..=0x0109 => QS_KEY,       // WM_KEYFIRST..WM_KEYLAST
        _ => QS_MOUSEBUTTON,
    }
}

win32flags! {
    pub struct MK {
        const LBUTTON = 0x0001;
        const RBUTTON = 0x0002;
        const SHIFT   = 0x0004;
        const CONTROL = 0x0008;
        const MBUTTON = 0x0010;
    }
}

fn mouse_button_to_wm(is_down: bool, message: &host::MouseMessage) -> WM {
    // Wine: dlls/win32u/input.c: swap logical left/right mouse button messages when
    // SwapMouseButton / SPI_SETMOUSEBUTTONSWAP (SM_SWAPBUTTON) is active.
    let swapped = super::unimpl::mouse_buttons_swapped_get();
    let logical_left = if swapped {
        host::MouseButton::Right
    } else {
        host::MouseButton::Left
    };
    let logical_right = if swapped {
        host::MouseButton::Left
    } else {
        host::MouseButton::Right
    };
    // Can't use a match here because MouseButton is a bitfield, not an enum.
    if message.button == logical_left {
        if is_down {
            return WM::LBUTTONDOWN;
        } else {
            return WM::LBUTTONUP;
        }
    } else if message.button == logical_right {
        if is_down {
            return WM::RBUTTONDOWN;
        } else {
            return WM::RBUTTONUP;
        }
    } else if message.button == host::MouseButton::Middle {
        if is_down {
            return WM::MBUTTONDOWN;
        } else {
            return WM::MBUTTONUP;
        }
    } else {
        return WM::MOUSEMOVE;
    }
}

fn mouse_msg_in(st: &State, wm: WM, hwnd: HWND, message: &host::MouseMessage) -> MSG {
    let swapped = super::unimpl::mouse_buttons_swapped_get();
    let mut wParam = MK::empty();
    if message.buttons.contains(host::MouseButton::Left) {
        wParam |= if swapped { MK::RBUTTON } else { MK::LBUTTON };
    }
    if message.buttons.contains(host::MouseButton::Middle) {
        wParam |= MK::MBUTTON;
    }
    if message.buttons.contains(host::MouseButton::Right) {
        wParam |= if swapped { MK::LBUTTON } else { MK::RBUTTON };
    }

    // pt: the screen position (canvas + canvas_origin); lParam: hwnd's client coordinates, the
    // screen position less its client origin (the canvas position for a windowed host window),
    // WM_MOUSEWHEEL's the screen position (wheel). Wine: server/queue.c queue_mouse_message
    // (msg->x/y: screen), dlls/win32u/message.c process_mouse_message (map to the client).
    let (pt, lParam) = mouse_coords_in(st, hwnd, message.x as i32, message.y as i32);
    let msg = MSG {
        hwnd,
        message: wm as u32,
        wParam: wParam.bits(),
        lParam,
        // When the event happened, where the host knows (the page's event.timeStamp), else now.
        // Wine: server/queue.c queue_mouse_message (input->mouse.time, else the cursor's last
        // change).
        time: message.time.unwrap_or_else(|| host::host().time()),
        pt,
    };
    let (cx, cy) = (lParam as u16 as i16, (lParam >> 16) as u16 as i16);
    if msg.message != WM::MOUSEWHEEL as u32 && (cx < 0 || cy < 0) {
        // Windows hit-tests a point outside the client area (WM_NCHITTEST) and sends WM_NC*
        // messages (HTCAPTION over a framed window's caption) unless the mouse is captured
        // (Wine: dlls/win32u/message.c process_mouse_message); here it stays a client message.
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "a mouse message over the caption/frame is sent as a client message, negative lParam (Windows: WM_NC* after WM_NCHITTEST)"
        );
    }
    msg
}

/// A mouse message's pt and lParam for the canvas position (x, y): pt the screen position
/// (canvas + canvas_origin), lParam hwnd's client coordinates (the screen position less its
/// client origin; the canvas position for an unknown window). Shared by mouse_msg and the
/// MouseTo moves (cursor_to, whose positions may be past the canvas: not clamped).
fn mouse_coords_in(st: &State, hwnd: HWND, x: i32, y: i32) -> (POINT, u32) {
    let (ox, oy) = super::window::canvas_origin_in(st);
    let (sx, sy) = (x.wrapping_add(ox), y.wrapping_add(oy));
    let (cx, cy) = super::wnd::client_offset_in(st, hwnd.to_raw()).map_or((x, y), |(hx, hy)| {
        (sx.wrapping_sub(hx), sy.wrapping_sub(hy))
    });
    (
        POINT { x: sx, y: sy },
        (cy as u16 as u32) << 16 | cx as u16 as u32,
    )
}

/// The message of key `vkey` going down or up; `alt`, `ctrl`: Alt and Ctrl are down once it
/// has; `alt_used`: Alt went down with Ctrl down, or since then a key other than Ctrl went down
/// or a key went up (input.rs note_alt).
pub(super) fn key_message(vkey: u8, down: bool, alt: bool, ctrl: bool, alt_used: bool) -> WM {
    // "System" keys: F10, keys with Alt held, and Alt itself (Microsoft's WM_SYSKEYDOWN
    // page), but none that leaves Ctrl down (AltGr is Ctrl with Alt; Windows: Wine's
    // tests/msg.c WmCtrlAltVkN, tests/input.c lmenu_lcontrol_vkey). Letting Alt go is one
    // only if it was not used meanwhile, Ctrl held or not (recorded: testdata/
    // doom_llkeys.wine.txt, cases "alt_tab_swallowed" and "alt_then_a").
    let is_alt = matches!(vkey, 0x12 | 0xa4 | 0xa5);
    let system = if is_alt && !down {
        !alt_used
    } else {
        vkey == 0x79 || ((alt || is_alt) && !ctrl)
    };
    match (down, system) {
        (true, false) => WM::KEYDOWN,
        (false, false) => WM::KEYUP,
        (true, true) => WM::SYSKEYDOWN,
        (false, true) => WM::SYSKEYUP,
    }
}

fn key_msg_in(st: &State, hwnd: HWND, key: &host::KeyMessage, down: bool) -> MSG {
    // lParam packs the key's physical details, as documented for WM_KEYDOWN.
    let mut lParam = 1; // repeat count; the host reports repeats one at a time
    lParam |= (key.scancode as u32) << 16;
    if key.extended {
        lParam |= 1 << 24;
    }
    // Bit 29 is set while alt is held, bit 30 holds the previous key state,
    // bit 31 marks the release.
    let alt = st.input.key_down(0x12); // VK_MENU
    if alt {
        lParam |= 1 << 29;
    }
    if key.repeat || !down {
        lParam |= 1 << 30;
    }
    if !down {
        lParam |= 1 << 31;
    }

    let ctrl = st.input.key_down(0x11); // VK_CONTROL
    let message = st.input.key_message(key.vkey, down, alt, ctrl);

    MSG {
        hwnd,
        message: message as u32,
        wParam: message_vkey(key.vkey) as u32,
        lParam,
        // When the key went down or up, where the host knows (the page's event.timeStamp), else
        // now. Wine: server/queue.c queue_keyboard_message (input->kbd.time, else get_tick_count).
        time: key.time.unwrap_or_else(|| host::host().time()),
        pt: POINT::default(),
    }
}

/// Post a message to the target window's owning thread queue (or the main thread's queue
/// when `hwnd` is null or belongs to the main thread). Returns `false` and logs the drop
/// when the target window's owning thread has ended or has not started yet.
// Wine: dlls/win32u/message.c NtUserPostMessage, server/queue.c send_message
pub(crate) fn try_post_message(hwnd: HWND, message: u32, wParam: WPARAM, lParam: LPARAM) -> bool {
    try_post_message_wide(hwnd, message, wParam.into(), lParam.into())
}

/// try_post_message with a 64-bit program's whole values.
pub(crate) fn try_post_message_wide(hwnd: HWND, message: u32, wParam: u64, lParam: u64) -> bool {
    let mut st = lock();
    let (time, pt) = message_stamp_in(&st);
    let msg = WideMsg {
        hwnd,
        message,
        wParam,
        lParam,
        time,
        pt,
    };
    if !hwnd.is_null()
        && let Some(owner) = st.windows.windows.get(&hwnd.to_raw()).map(|wi| wi.tid)
        && owner != 0
        && owner != MAIN_THREAD_ID
    {
        drop(st);
        if crate::kernel32::thread_alive(owner) && !crate::kernel32::unstarted(owner) {
            let depth = push_thread_message(owner, msg);
            thread_stats(depth);
            return true;
        }
        log::warn!(
            "PostMessage({hwnd:?}, {message:#x}): target window's thread {owner} is not running; dropping message"
        );
        return false;
    }
    st.message_queue.push(msg, QS_POSTED);
    drop(st);
    wake_main();
    true
}

/// Post a message to the target window's owning thread queue (ignoring delivery failure when
/// the owning thread has already exited).
///
/// This is what a thread of the host (not a program thread) posts with, or try_post_message:
/// neither needs a Context or the turn (gil.rs), and both end the receiving thread's wait for
/// messages. A null window posts to the main thread.
// Wine: dlls/win32u/message.c NtUserPostMessage, server/queue.c send_message
pub fn post_message(hwnd: HWND, message: u32, wParam: WPARAM, lParam: LPARAM) {
    let _ = try_post_message(hwnd, message, wParam, lParam);
}

/// post_message with a 64-bit program's whole values.
pub(crate) fn post_message_wide(hwnd: HWND, message: u32, wParam: u64, lParam: u64) {
    let _ = try_post_message_wide(hwnd, message, wParam, lParam);
}

// provenance: wine-informed dlls/win32u/message.c peek_message (LGPL-2.1-or-later)
/// A message's time and cursor position as it is posted: GetTickCount's clock and the cursor
/// where it is now (Wine: the server stamps a posted message with both; win32u's peek_message
/// hands them to the thread as its message time and position when the message is taken).
pub(crate) fn message_stamp_in(st: &State) -> (u32, POINT) {
    // Read the host clock directly rather than `idle::clock_ns()`: stamping a message is not
    // a guest clock-polling loop, and `idle::poll` may acquire `winmm::STATE` (rank 33 < 35)
    // or sleep while `user32::STATE` is held.
    let ns = if host::vclock::on() {
        host::vclock::now_ns()
    } else {
        host::host().time_ns()
    };
    let time = (ns / 1_000_000) as u32;
    let (ox, oy) = super::window::canvas_origin_in(st);
    // (The screen position: canvas + canvas_origin.)
    let pt = POINT {
        x: st.input.mouse.x.wrapping_add(ox),
        y: st.input.mouse.y.wrapping_add(oy),
    };
    (time, pt)
}

pub(crate) fn message_stamp() -> (u32, POINT) {
    message_stamp_in(&lock())
}

thread_local! {
    /// GetMessagePos/GetMessageTime: the last message taken's position and time (the thread's,
    /// win32u's thread_info message_pos and message_time).
    static LAST_MESSAGE: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

// provenance: wine-informed dlls/user32/message.c GetMessagePos (LGPL-2.1-or-later)
/// Wine: dlls/user32/message.c GetMessagePos (NtUserGetThreadState(UserThreadStateMessagePos)):
/// MAKELONG(x, y) of the cursor when the last message taken was posted (user32 tests win.c
/// test_GetMessagePos).
#[win32_derive::dllexport(nolock)]
pub fn GetMessagePos(_ctx: &mut Context) -> u32 {
    LAST_MESSAGE.with(|m| m.get().0)
}

// provenance: wine-informed dlls/user32/message.c GetMessageTime (LGPL-2.1-or-later)
/// Wine: dlls/user32/message.c GetMessageTime: the last message taken's time.
#[win32_derive::dllexport(nolock)]
pub fn GetMessageTime(_ctx: &mut Context) -> u32 {
    LAST_MESSAGE.with(|m| m.get().1)
}

/// GetRawInputBuffer: the lParam (raw input handle) of the first WM_INPUT queued for the
/// calling thread (only the main thread has input here).
pub(super) fn first_raw_input(thread_id: u32) -> Option<u32> {
    if thread_id != MAIN_THREAD_ID {
        return None;
    }
    let st = lock();
    st.message_queue
        .messages
        .iter()
        .find(|q| q.msg.message == super::rawinput::WM_INPUT)
        .map(|q| q.msg.lParam as u32)
}

/// GetRawInputBuffer: removes the calling thread's queued WM_INPUT messages, oldest first, while
/// `take` (given each one's lParam, the raw input handle) accepts them; the first refused one
/// stays. Returns how many went, and the last one's time; when none is left, QS_RAWINPUT is no
/// longer a change (Wine: server/queue.c get_rawinput_buffer, clear_queue_bits).
pub(super) fn take_raw_inputs(thread_id: u32, mut take: impl FnMut(u32) -> bool) -> (u32, u32) {
    if thread_id != MAIN_THREAD_ID {
        return (0, 0);
    }
    let mut st = lock();
    let queue = &mut st.message_queue;
    let (mut count, mut time, mut refused) = (0u32, 0, false);
    queue.messages.retain(|q| {
        if refused || q.msg.message != super::rawinput::WM_INPUT {
            return true;
        }
        if !take(q.msg.lParam as u32) {
            refused = true;
            return true;
        }
        count = count.wrapping_add(1);
        time = q.msg.time;
        false
    });
    if !refused {
        queue.changed &= !QS_RAWINPUT;
    }
    (count, time)
}

/// GetRawInputBuffer took raw input: it is the thread's last message's time (Wine:
/// NtUserGetRawInputBuffer sets thread_info->message_time; GetMessagePos is unchanged).
pub(super) fn set_message_time(time: u32) {
    LAST_MESSAGE.with(|m| m.set((m.get().0, time)));
}

/// The next queued window message as (message, wParam, lParam), after reading pending host
/// input (and running due timers, as PeekMessage does). For layers that consume input
/// themselves (sdl2): paint messages are left out.
pub fn take_input_message(ctx: &mut Context) -> Option<(u32, WPARAM, LPARAM)> {
    crate::winmm::run_timers(ctx);
    poll_host_all();
    super::llkeys::deliver(ctx);
    deliver_host_focus(ctx);
    let mut st = lock();
    st.message_queue.looked_at(0, true);
    let no_paint = Filter {
        qs: QS_ALLINPUT & !QS_PAINT,
        ..Filter::ALL
    };
    st.next_message(&no_paint, true)
        .map(|m| (m.message, m.wParam as u32, m.lParam as u32))
}

/// The host's focus changes waiting in the main thread's queue (host::Message::Activate and
/// Deactivate, as activate::WM_HOST_FOCUS markers; the host window's sizes, WM_HOST_SIZE, come the
/// same way), delivered now: Windows delivers another
/// thread's sent messages inside PeekMessage/GetMessage before any posted message is taken
/// (Wine: dlls/win32u/message.c peek_message, process_sent_messages). Issue 1626.
pub(crate) fn deliver_host_focus(ctx: &mut Context) {
    if ctx.thread_id != MAIN_THREAD_ID {
        return;
    }
    // One at a time: a window procedure's PeekMessage/GetMessage inside one change's messages
    // takes the next, nested, as Windows delivers sent messages there (activate::host_focus).
    loop {
        let change = {
            let mut st = lock();
            let queue = &mut st.message_queue;
            // (Only the markers set QS_SENDMESSAGE: a GetMessage wait that took one leaves it.)
            queue.changed &= !QS_SENDMESSAGE;
            let marker = |q: &Queued| super::activate::is_host_change(q.msg.message);
            let Some(at) = queue.messages.iter().position(marker) else {
                return;
            };
            let Some(q) = queue.messages.remove(at) else {
                return;
            };
            q.msg.low()
        };
        super::activate::host_change(ctx, &change);
    }
}

/// Waits until new input of any kind comes to the calling thread's queue (a changed bit of
/// QS_ALLINPUT: a message posted or input since the queue was last looked at, a SetTimer timer
/// due, a window needing paint). It waits as MsgWaitForMultipleObjectsEx does, so winapi's
/// periodic work goes on and other threads run meanwhile (issue 1798: it blocked in the host's
/// event wait, holding the turn).
// Wine: dlls/win32u/message.c NtUserWaitMessage: NtUserMsgWaitForMultipleObjectsEx(0, NULL,
// INFINITE, QS_ALLINPUT, 0), TRUE.
#[win32_derive::dllexport(nolock)]
pub fn WaitMessage(ctx: &mut Context) -> bool {
    super::window::msg_wait(ctx, 0, Ptr::new(0), u32::MAX, QS_ALLINPUT, 0);
    true
}

/// A window started to need painting (its update region or internal paint went from none to
/// some): QS_PAINT's changed bit is set, so a wait for it ends. Wine: server/window.c
/// inc_window_paint_count -> server/queue.c inc_queue_paint_count -> set_queue_bits(QS_PAINT)
/// on each window's 0 -> 1.
pub(crate) fn paint_needed() {
    lock().message_queue.mark_paint_needed();
}

/// The calling thread's queue (wake bits, changed bits), after taking in pending input and due
/// SetTimer timers. The main thread's queue has every kind; another thread's has only what was
/// posted to it (PostThreadMessage, PostQuitMessage), and its changed bits are its wake bits
/// (faked: no per-thread record of what was looked at).
pub(crate) fn queue_bits(ctx: &Context) -> (u32, u32) {
    take_queue_bits(ctx, 0)
}

/// `queue_bits`, clearing the changed bits of `clear` in the same step as they are read: with
/// guest threads in parallel, a message that arrives between a read and a clear would lose its
/// changed bit unseen.
fn take_queue_bits(ctx: &Context, clear: u32) -> (u32, u32) {
    if ctx.thread_id != MAIN_THREAD_ID {
        crate::faked::faked!(
            "user32",
            "queue status of a thread other than the main one: its changed bits are its wake bits"
        );
        let posted = thread_messages();
        let waiting = posted.iter().any(|(id, _)| *id == ctx.thread_id)
            || take_thread_quit(&posted, ctx.thread_id, false).is_some();
        drop(posted);
        let bits = if waiting { QS_POSTED } else { 0 };
        // Messages other threads sent it (sent.rs, issue 2213): QS_SENDMESSAGE's wake bit
        // while one waits, its changed bit once per arrival.
        let (sent_wake, sent_changed) =
            super::sent::take_bits(ctx.thread_id, clear & QS_SENDMESSAGE != 0);
        let (key_wake, key_changed) =
            super::llkeys::take_bits(ctx.thread_id, clear & QS_SENDMESSAGE != 0);
        return (
            bits | sent_wake | key_wake,
            bits | sent_changed | key_changed,
        );
    }
    // Other processes' posts join the queue (QS_POSTMESSAGE), and their sent messages waiting
    // set QS_SENDMESSAGE (its changed bit once per arrival), so a wait ends for them. Wine:
    // server/queue.c send_message -> set_queue_bits(QS_SENDMESSAGE / QS_POSTMESSAGE |
    // QS_ALLPOSTMESSAGE).
    queue_foreign_posts();
    poll_host_all();
    let (mut wake, mut changed) = {
        let mut st = lock();
        queue_due_timers(&mut st.message_queue);
        if crate::kernel32::xproc::sent_arrived() {
            st.message_queue.changed |= QS_SENDMESSAGE;
        }
        let bits = st.queue_bits_inner();
        st.message_queue.changed &= !clear;
        bits
    };
    if crate::kernel32::xproc::sends_waiting() {
        wake |= QS_SENDMESSAGE;
    }
    // Messages this process's other threads sent (sent.rs, issue 2213). Wine: server/queue.c
    // send_message -> set_queue_bits(QS_SENDMESSAGE).
    let (sent_wake, sent_changed) =
        super::sent::take_bits(ctx.thread_id, clear & QS_SENDMESSAGE != 0);
    wake |= sent_wake;
    changed |= sent_changed;
    // A key waiting for this thread's low-level keyboard hook (llkeys.rs) is a sent message to
    // the queue's status; the next PeekMessage or GetMessage runs the hook.
    let (key_wake, key_changed) =
        super::llkeys::take_bits(ctx.thread_id, clear & QS_SENDMESSAGE != 0);
    wake |= key_wake;
    changed |= key_changed;
    (wake, changed)
}

// provenance: wine-informed dlls/win32u/input.c NtUserGetQueueStatus (LGPL-2.1-or-later)
/// Wine: dlls/win32u/input.c NtUserGetQueueStatus: flags outside QS_ALLINPUT,
/// QS_ALLPOSTMESSAGE and QS_SMRESULT are ERROR_INVALID_FLAGS and 0; else MAKELONG(changed
/// bits, wake bits) of `flags`, and the changed bits of `flags` are cleared (server/queue.c
/// get_queue_status). The cross-thread sent messages waiting here are the host's focus changes
/// (activate::WM_HOST_FOCUS markers, issue 1626) and other processes' (kernel32 xproc.rs,
/// issue 1463): they set QS_SENDMESSAGE. QS_SMRESULT is never set.
#[win32_derive::dllexport(nolock)]
pub fn GetQueueStatus(ctx: &mut Context, flags: u32) -> u32 {
    const ERROR_INVALID_FLAGS: u32 = 1004;
    if flags & !(QS_ALLINPUT | QS_ALLPOSTMESSAGE | QS_SMRESULT) != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    let (wake, changed) = take_queue_bits(ctx, flags);
    ((wake & flags) << 16) | (changed & flags)
}

impl MessageQueue {
    /// Set QS_PAINT in `changed` (called while `user32::lock()` is held).
    pub(crate) fn mark_paint_needed(&mut self) {
        self.changed |= QS_PAINT;
    }

    /// Queue `msg`, of QS_* kind `bits` (Wine: server/queue.c set_queue_bits sets the wake and
    /// changed bits for its kind).
    fn push(&mut self, msg: impl Into<WideMsg>, bits: u32) {
        self.insert(Queued {
            msg: msg.into(),
            bits,
            key: Default::default(),
            seen: false,
        });
    }

    /// The host window's size or state (vulkan.rs) waits as a focus change does; as one change with
    /// the one that waits already, if that is the last: the newest state, with the size it has when
    /// the program is told.
    #[cfg(not(target_family = "wasm"))]
    fn push_host_size(&mut self, what: u32) {
        let mut waiting = self.messages.iter_mut().rev().map(|q| &mut q.msg);
        let last = waiting.find(|m| super::activate::is_host_change(m.message));
        if let Some(m) = last.filter(|m| m.message == super::activate::WM_HOST_SIZE) {
            if what != super::vulkan::SIZED {
                m.wParam = what.into();
            }
            return;
        }
        let msg = MSG {
            hwnd: HWND::null(),
            message: super::activate::WM_HOST_SIZE,
            wParam: what,
            lParam: 0,
            time: 0,
            pt: POINT::default(),
        };
        self.push(msg, QS_SENDMESSAGE);
    }

    /// Queue `queued`, newly arrived.
    fn insert(&mut self, queued: Queued) {
        self.changed |= queued.bits;
        self.place(queued);
    }

    /// Put `queued` after what waits of its rank (Queued::rank) and of the ranks before it.
    fn place(&mut self, queued: Queued) {
        let after = queued.rank();
        let at = self.messages.partition_point(|q| q.rank() <= after);
        self.messages.insert(at, queued);
    }

    /// PeekMessage returned message `i` and left it queued. A timer keeps that place in line:
    /// messages posted from now on come after it (Wine: dlls/user32/tests/msg.c
    /// test_PeekMessage3, Windows' values). Input, WM_PAINT and WM_QUIT don't move.
    fn saw(&mut self, i: usize) {
        if self
            .messages
            .get(i)
            .is_none_or(|q| q.seen || q.bits != QS_TIMER)
        {
            return;
        }
        if let Some(mut queued) = self.messages.remove(i) {
            queued.seen = true;
            self.place(queued);
        }
    }

    /// The thread's pending WM_QUIT. Wine: server/queue.c post_quit_message sets
    /// QS_POSTMESSAGE|QS_ALLPOSTMESSAGE.
    fn set_quit(&mut self, msg: MSG) {
        self.changed |= QS_POSTED;
        self.quit = Some(msg);
    }

    /// PeekMessage/GetMessage looking at the kinds in `filter` (PM_QS_*; 0: all): their changed
    /// bits are cleared, found or not, so a wait afterwards waits for new ones. Wine:
    /// server/queue.c get_message ("clear changed bits so we can wait on them").
    fn looked_at(&mut self, filter: u32, full_range: bool) {
        let filter = if filter == 0 { QS_ALLINPUT } else { filter };
        if filter & QS_POSTMESSAGE != 0 {
            self.quit_taken = false;
            self.changed &= !(QS_POSTMESSAGE | QS_HOTKEY | QS_TIMER);
            if full_range {
                self.changed &= !QS_ALLPOSTMESSAGE;
            }
        }
        if filter & QS_INPUT != 0 {
            self.changed &= !QS_INPUT;
        }
        if filter & QS_PAINT != 0 {
            self.changed &= !QS_PAINT;
        }
    }

    /// Queue input message `msg`, unless its raw input device dropped legacy messages
    /// (RIDEV_NOLEGACY; Wine: server/queue.c queue_mouse_message, queue_keyboard_message).
    fn push_input(&mut self, msg: impl Into<WideMsg>) {
        self.push_input_key(msg, Default::default())
    }

    /// push_input, for a key message that carries `key` into the key state.
    fn push_input_key(&mut self, msg: impl Into<WideMsg>, key: super::input::KeyExtra) {
        let msg = msg.into();
        if !super::rawinput::no_legacy(msg.message) {
            let bits = hardware_bits(msg.message);
            self.insert(Queued {
                msg,
                bits,
                key,
                seen: false,
            });
        }
    }
}

/// Read one pending host message, if any available, firing DirectInput notifications outside the
/// `user32` lock.
///
/// H98: dequeue scripted and `SendInput` events under `user32::lock()` alongside enqueueing them
/// so concurrent pollers preserve event order.
pub(super) fn poll_host() {
    crate::bot::tick();
    super::llkeys::expire();
    let host_msg = host::host().poll();
    if host_msg.is_none() && !super::script::may_have_due() && !super::input::has_injected() {
        return;
    }
    let mut notify = DinputNotify::default();
    {
        let mut st = lock();
        let due = super::script::due_events();
        let injected = super::input::take_injected();
        for message in due {
            st.enqueue_message_inner(message, &mut notify);
        }
        st.enqueue_injected(injected, &mut notify);
        if let Some(message) = host_msg {
            st.enqueue_message_inner(message, &mut notify);
        }
    }
    notify.fire();
}

/// Read every pending host message. DirectInput calls this to refresh
/// input state without going through the window message queue.
pub fn poll_host_all() {
    crate::bot::tick();
    super::llkeys::expire();
    let mut host_msgs = Vec::new();
    while let Some(message) = host::host().poll() {
        host_msgs.push(message);
    }
    if host_msgs.is_empty() && !super::script::may_have_due() && !super::input::has_injected() {
        return;
    }
    let mut notify = DinputNotify::default();
    {
        let mut st = lock();
        let due = super::script::due_events();
        let injected = super::input::take_injected();
        for message in due {
            st.enqueue_message_inner(message, &mut notify);
        }
        st.enqueue_injected(injected, &mut notify);
        for message in host_msgs {
            st.enqueue_message_inner(message, &mut notify);
        }
    }
    notify.fire();
}

/// Enqueue a single host message (used by tests), firing DirectInput notifications outside lock.
#[cfg(test)]
pub(crate) fn enqueue_host_message(msg: host::Message) {
    let mut notify = DinputNotify::default();
    {
        let mut st = lock();
        st.enqueue_message_inner(msg, &mut notify);
    }
    notify.fire();
}

impl State {
    /// The queue's (wake bits, changed bits): the kinds waiting, and those that arrived since
    /// they were last looked at. Wine: server/queue.c's wake_bits and changed_bits.
    fn queue_bits_inner(&self) -> (u32, u32) {
        let mut wake = self
            .message_queue
            .messages
            .iter()
            .fold(0, |b, q| b | q.bits);
        if self.message_queue.quit.is_some() {
            wake |= QS_POSTED;
        }
        if self.message_queue.quit_taken {
            wake |= QS_POSTMESSAGE;
        }
        // (QS_PAINT's changed bit is set when a window starts to need painting: paint_needed.)
        if super::paint::has_window_to_repaint_in(self) {
            wake |= QS_PAINT;
        }
        (wake, self.message_queue.changed)
    }

    /// A WM_PAINT for a window that needs one (under `parent`, None: any), stamped now. Wine:
    /// server/queue.c get_message's paint step, server/window.c find_window_to_repaint (paint.rs).
    fn paint_msg(&mut self, parent: Option<u32>) -> Option<MSG> {
        let hwnd = super::paint::window_to_repaint_in_state(self, parent)?;
        let (time, pt) = message_stamp_in(self);
        Some(MSG {
            hwnd: HWND::from_raw(hwnd),
            message: WM::PAINT as u32,
            wParam: 0,
            lParam: 0,
            time,
            pt,
        })
    }

    /// PeekMessage's and GetMessage's next message that `filter` takes, removed if `remove`; sent
    /// messages have run before (sent.rs). In rank(): posted messages, input, then WM_PAINT, then
    /// timers. A pending WM_QUIT comes after the posted messages, whatever window and range are
    /// asked for (Wine: server/queue.c get_quit_message takes no filter).
    fn next_message(&mut self, filter: &Filter, remove: bool) -> Option<WideMsg> {
        let messages = &self.message_queue.messages;
        let mut matching = messages
            .iter()
            .enumerate()
            .filter(|(_, q)| filter.takes(&self.windows, q));
        let mut found = matching.next().map(|(i, q)| (i, q.rank()));
        // A seen timer goes ahead of what was posted after it was seen; with nothing posted
        // behind it, input, WM_PAINT and WM_QUIT still come first, as for any timer.
        if let Some((i, _)) = found
            && messages.get(i).is_some_and(|q| q.seen)
        {
            let mut rest = matching.filter(|(_, q)| !q.seen).peekable();
            if rest.peek().is_none_or(|(_, q)| q.rank() != 0) {
                found = match rest.next() {
                    Some((j, q)) if q.rank() == 1 => Some((j, 1)),
                    _ => Some((i, 2)),
                };
            }
        }
        if let Some((i, 0)) = found {
            return self.take_queued(i, remove);
        }
        if self.message_queue.quit.is_some() && filter.looks_at(QS_POSTED) {
            if !remove {
                return self.message_queue.quit.map(WideMsg::from);
            }
            self.message_queue.quit_taken = true;
            return self.message_queue.quit.take().map(WideMsg::from);
        }
        if let Some((i, 1)) = found {
            return self.take_queued(i, remove);
        }
        // Wine: server/queue.c get_message's paint step; find_window_to_repaint with the
        // filter's window as parent. The thread's messages only (-1) have no paint.
        if filter.looks_at(QS_PAINT)
            && filter.in_range(WM::PAINT as u32)
            && !filter.hwnd.is_invalid()
            && let Some(msg) =
                self.paint_msg((!filter.hwnd.is_null()).then(|| filter.hwnd.to_raw()))
        {
            return Some(msg.into());
        }
        if let Some((i, _)) = found {
            return self.take_queued(i, remove);
        }
        // Expired timers that match fire though other messages wait (Wine: server/queue.c
        // get_message). An empty queue has had them queued already (queue_due_timers).
        let State {
            message_queue,
            windows,
            ..
        } = self;
        if !message_queue.messages.is_empty()
            && filter.looks_at(QS_TIMER)
            && filter.in_range(WM::TIMER as u32)
            && queue_due_timers_matching(message_queue, |h| {
                filter.for_window(windows, HWND::from_raw(h))
            })
        {
            let i = message_queue
                .messages
                .iter()
                .position(|q| filter.takes(windows, q))?;
            return self.take_queued(i, remove);
        }
        None
    }

    /// Queued message `i`, removed if `remove`.
    fn take_queued(&mut self, i: usize, remove: bool) -> Option<WideMsg> {
        if !remove {
            let msg = self.message_queue.messages.get(i)?.msg;
            self.message_queue.saw(i);
            return Some(msg);
        }
        let Queued { msg, key, .. } = self.message_queue.messages.remove(i)?;
        self.input
            .retrieved_key(msg.message, msg.wParam as u32, msg.lParam as u32, key);
        Some(msg)
    }

    fn enqueue_injected(
        &mut self,
        injected: Vec<super::input::Injected>,
        notify: &mut DinputNotify,
    ) {
        for item in injected {
            match item {
                super::input::Injected::Host(message, raw) => {
                    self.enqueue_key_inner(message, raw, None, notify)
                }
                super::input::Injected::Packet(message, ch) => {
                    self.enqueue_key_inner(message, false, Some(ch), notify)
                }
                super::input::Injected::Raw(event) => {
                    if super::llkeys::holding() {
                        let held = super::llkeys::Held::new(super::llkeys::Item::Raw(event));
                        self.hold_input(held, notify);
                    } else {
                        self.push_raw(event);
                    }
                }
                super::input::Injected::Held(held) => self.hold_input(held, notify),
            }
        }
    }

    fn hold_input(&mut self, held: super::llkeys::Held, notify: &mut DinputNotify) {
        super::llkeys::hold(&mut self.message_queue.held, held);
        notify.hook = true;
    }

    /// Held input goes on (llkeys.rs). A `swallowed` key changes no key state and posts no
    /// message; DirectInput and raw input still have it, as they have the mouse input a
    /// WH_MOUSE_LL hook drops (input.rs inject_mouse).
    pub(super) fn enqueue_held(
        &mut self,
        item: super::llkeys::Item,
        swallowed: bool,
        notify: &mut DinputNotify,
    ) {
        match item {
            super::llkeys::Item::Input(msg, raw, packet) => {
                self.enqueue_now(msg, raw, packet, swallowed, notify)
            }
            super::llkeys::Item::Raw(event) => self.push_raw(event),
        }
    }

    fn enqueue_message_inner(&mut self, msg: host::Message, notify: &mut DinputNotify) {
        self.enqueue_key_inner(msg, true, None, notify)
    }

    /// Take host input `msg`; `raw`: queue the WM_INPUT of a registered raw input device for it
    /// (rawinput.rs: one per event, before its legacy messages; synthesized mouse input came
    /// with its own, input.rs Injected::Raw).
    fn enqueue_key_inner(
        &mut self,
        msg: host::Message,
        raw: bool,
        packet: Option<u16>,
        notify: &mut DinputNotify,
    ) {
        // A low-level keyboard hook sees a key before anything else does.
        if super::llkeys::active() && super::llkeys::keeps(&msg) {
            let item = super::llkeys::Item::Input(msg, raw, packet);
            return self.hold_input(super::llkeys::Held::new(item), notify);
        }
        self.enqueue_now(msg, raw, packet, false, notify)
    }

    fn enqueue_now(
        &mut self,
        msg: host::Message,
        raw: bool,
        packet: Option<u16>,
        swallowed: bool,
        notify: &mut DinputNotify,
    ) {
        if raw && let Some(event) = super::rawinput::mouse_from_host(&msg) {
            self.push_raw(event);
        }
        // A synthesized position (SendInput, mouse_event) moves the cursor from where it is.
        if !raw && matches!(msg, host::Message::MouseMove(_)) {
            self.input.mouse.host_ahead = (0, 0);
        }
        match msg {
            host::Message::MouseTo { x, y, home } => return self.cursor_to(x, y, home, notify),
            host::Message::MouseRebase { x, y } => return self.rebase(x, y, notify),
            host::Message::MouseWheel(delta) => return self.wheel(delta),
            host::Message::Activate | host::Message::Deactivate => {
                // The activation change is sent messages (another application's thread changes
                // the foreground), delivered with a context by deliver_host_focus: it waits here
                // as a marker, which also ends a wait for messages (issue 1626).
                let active = matches!(msg, host::Message::Activate);
                self.message_queue.push(
                    MSG {
                        hwnd: HWND::null(),
                        message: super::activate::WM_HOST_FOCUS,
                        wParam: active as u32,
                        lParam: 0,
                        time: 0,
                        pt: POINT::default(),
                    },
                    QS_SENDMESSAGE,
                );
                return;
            }
            #[cfg(not(target_family = "wasm"))]
            host::Message::Resized | host::Message::Minimized | host::Message::Restored { .. } => {
                return self
                    .message_queue
                    .push_host_size(super::vulkan::size_change(&msg));
            }
            host::Message::ViewScroll(dx, dy) => {
                let mut v = VIEW_SCROLL.lock().unwrap_or_else(|e| e.into_inner());
                *v = (v.0.wrapping_add(dx), v.1.wrapping_add(dy));
                return;
            }
            host::Message::MouseMotion(..) | host::Message::MouseMove(..) => {
                self.input.mouse.own_cursor = None;
                self.input.mouse.path_end = None;
            }
            _ => {}
        }
        // Pointer-lock input, relative to the cursor user32 tracks.
        let win_size = super::window::host_window_size_in(self).unwrap_or((640, 480));
        let origin = super::window::canvas_origin_in(self);
        let at_cursor = matches!(
            &msg,
            host::Message::MouseDown(m) | host::Message::MouseUp(m) if m.x == host::AT_CURSOR
        );
        let cursor = (self.input.mouse.x, self.input.mouse.y);
        let relative = matches!(msg, host::Message::MouseMotion(..));
        let mut msg = {
            use host::Message::*;
            match msg {
                MouseMotion(dx, dy) => {
                    // user32's cursor stays inside the window, but DirectInput's motion is the
                    // mouse's own: what the window's edge stops still reaches it (a cursor the
                    // program draws from that motion, as Halo's, clamps to its own screen, and
                    // a view keeps turning).
                    // Relative motion goes from where the cursor is, held by a clip or not.
                    self.input.mouse.host_ahead = (0, 0);
                    let to = self.input.mouse.moved_in(dx, dy, win_size);
                    // (Wrapping: host motion and positions are i32 the host chose.)
                    let beyond = (
                        dx.wrapping_sub((to.x as i32).wrapping_sub(self.input.mouse.x)),
                        dy.wrapping_sub((to.y as i32).wrapping_sub(self.input.mouse.y)),
                    );
                    self.input.motion_beyond(beyond.0, beyond.1);
                    MouseMove(to)
                }
                MouseDown(m) if m.x == host::AT_CURSOR => MouseDown(host::MouseMessage {
                    x: cursor.0 as u32,
                    y: cursor.1 as u32,
                    ..m
                }),
                MouseUp(m) if m.x == host::AT_CURSOR => MouseUp(host::MouseMessage {
                    x: cursor.0 as u32,
                    y: cursor.1 as u32,
                    ..m
                }),
                msg => msg,
            }
        };
        #[cfg(not(target_family = "wasm"))]
        if matches!(msg, host::Message::Paint) {
            // An expose: the host window is invalidated and erased (Wine: the driver's expose
            // handling, NtUserRedrawWindow with RDW_INVALIDATE | RDW_ERASE | RDW_FRAME |
            // RDW_ALLCHILDREN).
            if let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd.to_raw()) {
                super::paint::invalidate_all_in(self, hwnd);
            }
            return;
        }

        // Every host input event updates the shared input state, whether or not
        // the app reads it through the message queue: DirectInput reads the
        // same state, and this is the only place host events are consumed.
        // (A swallowed key too counts as used with Alt.)
        match &msg {
            host::Message::KeyDown(key) => self.input.note_alt(key.vkey, true),
            host::Message::KeyUp(key) => self.input.note_alt(key.vkey, false),
            _ => {}
        }
        match &mut msg {
            host::Message::KeyDown(key) if swallowed => self.input.on_key_dinput(key, true),
            host::Message::KeyUp(key) if swallowed => self.input.on_key_dinput(key, false),
            host::Message::KeyDown(key) => self.input.on_key(key, true),
            host::Message::KeyUp(key) => self.input.on_key(key, false),
            host::Message::MouseDown(mouse)
            | host::Message::MouseUp(mouse)
            | host::Message::MouseMove(mouse) => {
                if at_cursor {
                    self.input.on_button_at_cursor(mouse, origin);
                } else {
                    self.input.on_mouse(mouse, origin);
                }
                if relative {
                    // The next motion goes from where the clip holds the cursor.
                    self.input.mouse.host_ahead = (0, 0);
                }
                // The message has the cursor's position, which a clip may hold short.
                (mouse.x, mouse.y) = (self.input.mouse.x as u32, self.input.mouse.y as u32);
            }
            _ => {}
        }
        // DirectInput's event notification (auto-repeat changes no device state).
        // Fired after dropping `user32::lock()` to respect DINPUT (34) < USER32 (35).
        match &msg {
            host::Message::KeyDown(key) | host::Message::KeyUp(key) if !key.repeat => {
                notify.kbd = true;
            }
            host::Message::MouseDown(_)
            | host::Message::MouseUp(_)
            | host::Message::MouseMove(_) => {
                notify.mouse = true;
            }
            _ => {}
        }

        // No window yet (input while the program starts, or a page reload's leftover keys): the
        // input state above has it, but there is no window to address a message to.
        #[cfg(not(target_family = "wasm"))]
        let quit = matches!(msg, host::Message::Quit);
        #[cfg(target_family = "wasm")]
        let quit = false;
        if self.window.is_none() && !quit {
            return;
        }
        let key = match &msg {
            host::Message::KeyDown(k) | host::Message::KeyUp(k) => {
                super::input::KeyExtra::of_key(k, packet)
            }
            _ => Default::default(),
        };
        let msg = self.msg_from_message(msg);
        if *LOG_MESSAGES {
            log::info!("{:#x?}", msg);
        }

        // PAINT/TIMER/QUIT are in special queues.
        if msg.message == WM::QUIT as u32 {
            self.message_queue.set_quit(msg);
        } else {
            if raw && (0x0100..=0x0109).contains(&msg.message) {
                self.push_raw(super::rawinput::key_from_message(
                    msg.message,
                    msg.wParam,
                    msg.lParam,
                ));
            }
            if !swallowed {
                self.message_queue.push_input_key(msg, key);
            }
        }
    }

    /// Put the program's cursor at (x, y) (host::Message::MouseTo).
    fn cursor_to(&mut self, x: i32, y: i32, home: bool, notify: &mut DinputNotify) {
        let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd) else {
            return;
        };
        let (w, h) = super::window::host_window_size_in(self).unwrap_or((640, 480));
        let (x, y) = (
            x.clamp(0, (w as i32 - 1).max(0)),
            y.clamp(0, (h as i32 - 1).max(0)),
        );
        if !self.input.mouse.drives_own() {
            if home && self.input.mouse.dinput {
                // A cursor drawn from DirectInput's relative motion (GetDeviceState), clamped to
                // the screen: one read of a move far up and left pins it in the top-left corner,
                // where user32's cursor then is too, and the next read moves both to (x, y).
                let far = (4 * w.max(h) as i32).min(8000);
                let (x0, y0) = (self.input.mouse.x, self.input.mouse.y);
                self.input
                    .move_to(x0.saturating_sub(far), y0.saturating_sub(far));
                self.input.mouse.segment();
                self.input.mouse.x = 0;
                self.input.mouse.y = 0;
                // A program that accelerates each read's motion (THESEUS_DINPUT_ACCEL) gets the
                // way to (x, y) in reads it moves its cursor by exactly (dinput_reads).
                if *DINPUT_ACCEL > 0.0 {
                    let (px, py) = (
                        dinput_reads(x, *DINPUT_ACCEL),
                        dinput_reads(y, *DINPUT_ACCEL),
                    );
                    let (mut cx, mut cy) = (0i32, 0i32);
                    for i in 0..px.len().max(py.len()) {
                        cx = px.get(i).map_or(cx, |&v| cx.saturating_add(v));
                        cy = py.get(i).map_or(cy, |&v| cy.saturating_add(v));
                        self.input.move_to(cx, cy);
                        self.input.mouse.segment();
                    }
                    self.input.mouse.x = x;
                    self.input.mouse.y = y;
                }
            } else if self.input.mouse.dinput && *DINPUT_ACCEL > 0.0 {
                // A move (no homing) for a program that accelerates each read's motion: the way
                // from user32's cursor to (x, y) in reads it moves its cursor by exactly, so the
                // cursor it draws keeps under the pointer after one homing (the page then homes only
                // a click after a rebase: a homing in a 3D view turns it).
                let (x0, y0) = self.input.mouse.pointer();
                self.input.mouse.host_ahead = (0, 0);
                self.input.mouse.x = x0;
                self.input.mouse.y = y0;
                let signed = |d: i32| -> Vec<i32> {
                    let reads = dinput_reads(d.saturating_abs(), *DINPUT_ACCEL);
                    reads
                        .into_iter()
                        .map(|v| v.saturating_mul(d.signum()))
                        .collect()
                };
                let (px, py) = (signed(x.saturating_sub(x0)), signed(y.saturating_sub(y0)));
                if !px.is_empty() || !py.is_empty() {
                    let (mut cx, mut cy) = (x0, y0);
                    for i in 0..px.len().max(py.len()) {
                        cx = px.get(i).map_or(cx, |&v| cx.saturating_add(v));
                        cy = py.get(i).map_or(cy, |&v| cy.saturating_add(v));
                        self.input.move_to(cx, cy);
                        self.input.mouse.segment();
                    }
                    self.input.mouse.x = x;
                    self.input.mouse.y = y;
                }
            }
            let mouse = self.input.mouse.at_in(x, y, (w, h));
            self.input.mouse.own_cursor = None;
            return self.enqueue_now(host::Message::MouseMove(mouse), true, None, false, notify);
        }
        static STEP: LazyLock<i32> = LazyLock::new(|| {
            host::env_var("THESEUS_CURSOR_STEP")
                .and_then(|s| s.parse().ok())
                .filter(|&s| s > 0)
                .unwrap_or(1)
        });
        // (The moves below are the program's cursor's, each from where the last one ended: a
        // clip holds the cursor, not the positions the program was told.)
        let (x0, y0) = self
            .input
            .mouse
            .path_end
            .unwrap_or((self.input.mouse.x, self.input.mouse.y));
        self.input.mouse.x = x0;
        self.input.mouse.y = y0;
        self.input.mouse.host_ahead = (0, 0);
        // (Saturating: SetCursorPos takes any i32.)
        let mut path = Vec::new();
        let (fx, fy) = match self.input.mouse.own_cursor {
            Some(at) if !home => at,
            _ => {
                // Far enough to cross the screen even if the program's cursor moved in
                // finer units than pixels; within lParam's 16 bits.
                let far = (4 * w.max(h) as i32).min(8000);
                path.push((x0.saturating_add(far), y0.saturating_add(far)));
                path.push((x0.saturating_sub(x), y0.saturating_sub(y)));
                (0, 0)
            }
        };
        let (sx, sy) = *path.last().unwrap_or(&(x0, y0));
        let (dx, dy) = (x - fx, y - fy);
        let n = (dx.abs().max(dy.abs()) + *STEP - 1) / *STEP;
        for i in 1..=n {
            path.push((sx.saturating_add(dx * i / n), sy.saturating_add(dy * i / n)));
        }
        if *LOG_MESSAGES {
            log::info!(
                "MouseTo {x},{y} home={home}: {} moves from {:?}",
                path.len(),
                (fx, fy)
            );
        }
        self.input.mouse.own_cursor = Some((x, y));
        let sample = self.input.mouse.at_in(0, 0, (w, h));
        let wParam = mouse_msg_in(self, WM::MOUSEMOVE, hwnd, &sample).wParam;
        for &(px, py) in &path {
            // Each step is the mouse's own motion too: a registered mouse's WM_INPUT first
            // (rawinput.rs), and no WM_MOUSEMOVE under RIDEV_NOLEGACY (push_input).
            let (x0, y0) = (self.input.mouse.x, self.input.mouse.y);
            if (px, py) != (x0, y0) {
                self.push_raw(super::rawinput::RawEvent::Mouse {
                    flags: 0,
                    buttons: 0,
                    data: 0,
                    x: px.wrapping_sub(x0),
                    y: py.wrapping_sub(y0),
                    extra: 0,
                });
            }
            self.input.move_to(px, py);
            // pt and lParam as every mouse message's (mouse_msg; issue 1697: the touch path's
            // moves agree with GetCursorPos and the pointer's own messages).
            let (pt, lParam) = mouse_coords_in(self, hwnd, px, py);
            self.message_queue.push_input(MSG {
                hwnd,
                message: WM::MOUSEMOVE as u32,
                wParam,
                lParam,
                time: 0,
                pt,
            });
        }
        if let Some(&end) = path.last() {
            self.input.mouse.path_end = Some(end);
        }
        let origin = super::window::canvas_origin_in(self);
        self.input.mouse.hold(origin);
    }

    fn rebase(&mut self, x: i32, y: i32, notify: &mut DinputNotify) {
        if self.window.is_none() {
            return;
        }
        let (w, h) = super::window::host_window_size_in(self).unwrap_or((640, 480));
        let (x, y) = (
            // (Saturating: a host size past i32 is clamped to the window anyway.)
            x.clamp(
                0,
                i32::try_from(w)
                    .unwrap_or(i32::MAX)
                    .saturating_sub(1)
                    .max(0),
            ),
            y.clamp(
                0,
                i32::try_from(h)
                    .unwrap_or(i32::MAX)
                    .saturating_sub(1)
                    .max(0),
            ),
        );
        // Where the host pointer was is stale for raw motion too (rawinput.rs).
        super::rawinput::forget_position();
        if self.input.mouse.drives_own() {
            return self.cursor_to(x, y, true, notify);
        }
        self.input.mouse.rebase(x, y);
        let origin = super::window::canvas_origin_in(self);
        self.input.mouse.hold(origin);
    }

    /// The wheel turned (host::Message::MouseWheel): WM_MOUSEWHEEL, at the cursor.
    fn wheel(&mut self, delta: i32) {
        let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd) else {
            return;
        };
        let size = super::window::host_window_size_in(self).unwrap_or((640, 480));
        let sample = self
            .input
            .mouse
            .at_in(self.input.mouse.x, self.input.mouse.y, size);
        let mut msg = mouse_msg_in(self, WM::MOUSEWHEEL, hwnd, &sample);
        msg.wParam |= (delta as i16 as u16 as u32) << 16;
        // MSDN WM_MOUSEWHEEL: lParam is the cursor's screen position.
        msg.lParam = (msg.pt.y as u16 as u32) << 16 | msg.pt.x as u16 as u32;
        self.message_queue.push_input(msg);
    }

    /// Queue the WM_INPUT of raw input `event` if its device is registered (rawinput.rs; Wine:
    /// server/queue.c queue_rawinput_message), at the time and cursor position of now.
    fn push_raw(&mut self, event: super::rawinput::RawEvent) {
        let msg_hwnd = self.window.as_ref().map_or(0, |w| w.hwnd.to_raw());
        let focus = self.windows.focus.unwrap_or(0);
        let Some((hwnd, wParam, lParam)) = super::rawinput::queue_event(msg_hwnd, focus, event)
        else {
            return;
        };
        let (time, pt) = message_stamp_in(self);
        self.message_queue.push(
            MSG {
                hwnd: HWND::from_raw(hwnd),
                message: super::rawinput::WM_INPUT,
                wParam,
                lParam,
                time,
                pt,
            },
            QS_RAWINPUT,
        );
        let messages = &self.message_queue.messages;
        super::rawinput::prune(|| {
            messages
                .iter()
                .filter(|q| q.msg.message == super::rawinput::WM_INPUT)
                .map(|q| q.msg.lParam as u32)
                .collect()
        });
    }

    fn msg_from_message(&self, message: host::Message) -> MSG {
        use host::Message::*;
        let hwnd = self.window.as_ref().map_or(HWND::null(), |w| w.hwnd);
        match message {
            MouseDown(mouse) => mouse_msg_in(self, mouse_button_to_wm(true, &mouse), hwnd, &mouse),
            MouseUp(mouse) => mouse_msg_in(self, mouse_button_to_wm(false, &mouse), hwnd, &mouse),
            MouseMove(mouse) => mouse_msg_in(self, WM::MOUSEMOVE, hwnd, &mouse),
            MouseMotion(..)
            | MouseTo { .. }
            | MouseRebase { .. }
            | MouseWheel(..)
            | ViewScroll(..)
            | Activate
            | Deactivate => {
                unreachable!("converted in enqueue_message")
            }
            KeyDown(key) => key_msg_in(self, hwnd, &key, true),
            KeyUp(key) => key_msg_in(self, hwnd, &key, false),
            #[cfg(not(target_family = "wasm"))]
            Paint | Resized | Minimized | Restored { .. } => unreachable!(),
            #[cfg(not(target_family = "wasm"))]
            Quit => {
                MSG {
                    hwnd,
                    message: WM::QUIT as u32,
                    wParam: 0, // todo
                    lParam: 0, // todo
                    time: 0,   // todo
                    pt: POINT::default(),
                }
            }
        }
    }
}

/// DispatchMessageA for code inside winapi; a program's call enters in wide.rs.
pub fn DispatchMessageA(ctx: &mut Context, lpMsg: Ptr<MSG>) -> u32 {
    dispatch_message(ctx, lpMsg, false) as u32
}

/// DispatchMessageW for code inside winapi; a program's call enters in wide.rs.
pub fn DispatchMessageW(ctx: &mut Context, lpMsg: Ptr<MSG>) -> u32 {
    dispatch_message(ctx, lpMsg, true) as u32
}

pub(super) fn dispatch_message(ctx: &mut Context, lpMsg: Ptr<MSG>, wide: bool) -> u64 {
    // Wine: dlls/user32/message.c DispatchMessageW reads *msg (a bad pointer faults:
    // guest::bad_pointer).
    let Some(msg) = super::layout::read_msg(ctx, lpMsg.addr) else {
        crate::guest::bad_pointer("DispatchMessage", lpMsg.addr);
        return 0;
    };
    let hwnd = msg.hwnd.to_raw();
    // A WM_TIMER with an lParam: TIMERPROC(hwnd, WM_TIMER, id, GetTickCount()) instead of the
    // window procedure, its result DispatchMessage's (any lParam, not only SetTimer's). Wine:
    // dlls/user32/message.c DispatchMessageA/W (CallWindowProc(msg->lParam, ..., GetTickCount())).
    // Wine calls it inside __TRY/__EXCEPT and returns 0 when it faults: an lParam that isn't
    // code here (PostMessage(WM_TIMER) with any data) is 0, not a crash (faked: no exception
    // is raised).
    if msg.message == WM::TIMER as u32 && msg.lParam != 0 {
        let now = crate::kernel32::GetTickCount(ctx);
        let Some(f) = u32::try_from(msg.lParam)
            .ok()
            .and_then(|at| ctx.try_indirect32(at))
        else {
            crate::faked::faked!(
                "user32",
                "DispatchMessage(WM_TIMER): an lParam that isn't code is 0, as Wine's __EXCEPT"
            );
            return 0;
        };
        return super::wide::call_window(ctx, f, hwnd, msg.message, msg.wParam, now.into());
    }
    // A thread message (no window) has no procedure to go to: 0 (the yield below still runs).
    // Wine: dlls/user32/message.c dispatch_message → win32u init_window_call_params (fails for
    // a handle that isn't a window of this thread, and the message isn't delivered).
    let (has_win, wndclass) = {
        let st = lock();
        (
            st.windows.windows.contains_key(&hwnd),
            st.wndclass.as_ref().map(|c| c.wndproc),
        )
    };
    let ret = if hwnd == 0 {
        0
    } else if has_win {
        // (The message's kind for the window procedure only: a TIMERPROC or the legacy
        // class procedure above and below never see it.)
        super::wnd::send_kind(wide, || {
            super::wnd::send_message_wide(ctx, hwnd, msg.message, msg.wParam, msg.lParam)
        })
    } else if let Some(wndproc) = wndclass {
        // (An unknown window goes to the registered class's procedure, as it did before: the
        // single-window path's window isn't in the table.) Its result is DispatchMessage's.
        in_window_proc(|| {
            super::wide::call_window(ctx, wndproc, hwnd, msg.message, msg.wParam, msg.lParam)
        })
    } else if msg.message == WM::PAINT as u32 {
        // The host canvas with no procedure (a dialog's blank canvas before the program's
        // window): its paint is validated, as DefWindowProc's WM_PAINT would (BeginPaint,
        // EndPaint), or PeekMessage hands it out again forever (issue 1913).
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "DispatchMessage: WM_PAINT for the host canvas with no window procedure validates it (no procedure runs)"
        );
        super::paint::forget(hwnd);
        0
    } else {
        log::warn!("DispatchMessage to {hwnd:#x}: no window and no window class: dropped");
        0
    };
    // A message loop that always has a message to dispatch never reaches PeekMessage's own
    // yield, so it would starve a worker thread the main thread is waiting on. Hand over here
    // too. Self-gating: yields only when another thread is waiting (WAITING>0), a cheap atomic
    // load otherwise.
    crate::gil::yield_now();
    ret
}

// Wine: dlls/win32u/message.c NtUserTranslateMessage: FALSE outside WM_KEYFIRST..WM_KEYLAST,
// TRUE for every key message in it (WM_KEYUP and WM_SYSKEYUP too); WM_KEYDOWN posts WM_CHAR and
// WM_SYSKEYDOWN WM_SYSCHAR for the key's character, if it has one, TRUE either way.
#[win32_derive::dllexport(nolock)]
pub fn TranslateMessage(ctx: &mut Context, lpMsg: Ptr<MSG>) -> bool {
    const WM_KEYFIRST: u32 = 0x100;
    const WM_KEYLAST: u32 = 0x109;
    const WM_SYSCHAR: u32 = 0x106;
    let Some(msg) = super::layout::read_msg(ctx, lpMsg.addr) else {
        return false;
    };
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message) {
        return false;
    }
    let message = match msg.message {
        m if m == WM::KEYDOWN as u32 => WM::CHAR as u32,
        m if m == WM::SYSKEYDOWN as u32 => WM_SYSCHAR,
        _ => return true,
    };
    // A VK_PACKET key's character is the KEYEVENTF_UNICODE input's (none for a keybd_event of
    // VK_PACKET); the message carries only VK_PACKET (Windows: tests/input.c 1206-1213, 1566-1570).
    let key = msg.wParam as u32;
    let ch = if key == super::input::VK_PACKET as u32 {
        lock().input.packet_char()
    } else {
        char_for_key(key as u8).map(u16::from)
    };
    let Some(ch) = ch else {
        return true;
    };
    // The character is posted (Microsoft's TranslateMessage page): after what was posted before,
    // and ahead of any keys pending, as posted messages are retrieved before input.
    let char_msg = |(time, pt): (u32, POINT)| WideMsg {
        hwnd: msg.hwnd,
        message,
        wParam: ch.into(),
        lParam: msg.lParam,
        // Posted now: its time and cursor position, as every posted message's (Wine:
        // get_message_defaults; tests/input.c:624 requires a nonzero time).
        time,
        pt,
    };
    if ctx.thread_id != MAIN_THREAD_ID {
        push_thread_message(ctx.thread_id, char_msg(message_stamp()));
    } else {
        let mut st = lock();
        let char_msg = char_msg(message_stamp_in(&st));
        st.message_queue.push(char_msg, QS_POSTED);
    }
    true
}

// Wine: dlls/user32/message.c PeekMessageA (win32u NtUserPeekMessage, then map_wparam_WtoA:
// a character message's wParam in the ANSI code page)
#[win32_derive::dllexport(nolock)]
pub fn PeekMessageA(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
    wRemoveMsg: u32, /* PEEK_MESSAGE_REMOVE_TYPE */
) -> bool {
    let at = lpMsg.addr;
    let got = peek_message_w(ctx, lpMsg, hWnd, wMsgFilterMin, wMsgFilterMax, wRemoveMsg);
    if got {
        msg_to_ansi(ctx, at);
    }
    got
}

/// PeekMessage(W): the message as posted (a character message's wParam in Unicode).
fn peek_message_w(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
    wRemoveMsg: u32, /* PEEK_MESSAGE_REMOVE_TYPE */
) -> bool {
    let remove = wRemoveMsg & 1 != 0; // PM_REMOVE; PM_NOYIELD doesn't matter here
    // PM_QS_* (the high word: QS_* bits) limits what is looked at. Sent messages run whatever
    // the mask (other threads' and processes' sends, sent.rs), so a mask with none of the
    // posted, input, paint, timer or hotkey kinds (PM_QS_SENDMESSAGE alone) runs those and
    // returns no message. Wine:
    // dlls/win32u/message.c peek_message (the server's get_message: only the kinds in the
    // mask); user32 tests msg.c test_quit_message (WM_QUIT isn't seen with PM_QS_SENDMESSAGE).
    const QS_QUEUED: u32 =
        0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010 | 0x0020 | 0x0080 | 0x0100 | 0x0400;
    let qs = wRemoveMsg >> 16;
    let only_sent = qs != 0 && qs & QS_QUEUED == 0;
    let hWnd = filter_window(hWnd);
    // Wine: dlls/user32/message.c PeekMessageW stores *msg (a bad pointer faults:
    // guest::bad_pointer). Checked before a message is taken, so none is lost.
    if !super::layout::msg_valid(ctx, lpMsg.addr) {
        crate::guest::bad_pointer("PeekMessage", lpMsg.addr);
        return false;
    }
    // A mask without PM_QS_SENDMESSAGE that finds a sent message waiting runs it and returns
    // FALSE, whatever else waits (Wine's msg.c test_PeekMessage 14279-14344).
    let held_back = qs != 0
        && qs & QS_SENDMESSAGE == 0
        && filter_window_ok(hWnd)
        && sent_pending(ctx.thread_id);
    if only_sent || held_back {
        // The host's focus changes are this queue's only sent messages (activate::
        // WM_HOST_FOCUS): delivered here as well, as Wine's peek_message processes sent
        // messages whatever the mask (issue 1802).
        if ctx.thread_id == MAIN_THREAD_ID {
            poll_host();
            deliver_host_focus(ctx);
        }
        // And the messages other processes and threads sent (sent.rs; Wine:
        // process_sent_messages is a PM_QS_SENDMESSAGE peek).
        run_foreign_sends(ctx);
        super::sent::process(ctx);
        crate::gil::yield_now();
        return false;
    }
    if ctx.thread_id != MAIN_THREAD_ID {
        if !filter_window_ok(hWnd) {
            crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
            return false;
        }
        // Another thread's own message loop (e.g. StarCraft's network provider, standard.snp,
        // pumps one): it sees only what was posted to it. The windows, input and timers are
        // the main thread's, and the host's event queue may only be read there (SDL).
        lock().input.thread_has_queue(ctx.thread_id);
        // Messages other threads sent it run first (sent.rs, issue 2213).
        super::sent::process(ctx);
        // (Only posted messages are here: a mask without them sees nothing.)
        let mask = Filter { qs, ..Filter::ALL };
        let msg = peek_thread_message_with_seq(
            ctx.thread_id,
            &mask,
            hWnd,
            wMsgFilterMin,
            wMsgFilterMax,
            remove,
        )
        .ok();
        if msg.is_none() {
            crate::gil::yield_now();
        }
        let Some(msg) = msg else {
            return false;
        };
        note_consumed(&msg.low());
        let _ = super::layout::write_msg(ctx, lpMsg.addr, msg); // (valid: checked above)
        return true;
    }
    if !filter_window_ok(hWnd) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    let peek =
        |ctx: &mut Context| peek_message(ctx, hWnd, wMsgFilterMin, wMsgFilterMax, remove, qs);
    // A frame's held writes to a DirectDraw primary show before the program looks for input.
    crate::ddraw::flush_held_presents(&mut ctx.memory, false);
    // THESEUS_PACE_2D: a frame shown since the last look waits for the display's refresh.
    crate::pace::before_peek(ctx);
    if ctx.thread_id == MAIN_THREAD_ID {
        crate::idle::main_heartbeat(); // (the page's stall check: the message loop goes round)
    }
    crate::idle::peek_enter();
    let msg = match peek(ctx) {
        Some(msg) => Some(msg),
        // Nothing to do. A program that keeps asking waits a little (crate::idle), then gets
        // whatever came meanwhile: input, or a timer's callback run.
        None if crate::idle::peek() => peek(ctx),
        None => None,
    };
    if msg.is_none() {
        // As Windows' PeekMessage does (without PM_NOYIELD): a thread waiting for its turn, e.g.
        // one a message was just posted to, runs now (crate::gil). One load when none waits.
        crate::gil::yield_now();
    }
    crate::idle::peek_leave();
    let Some(msg) = msg else {
        return false;
    };
    crate::idle::progress(crate::idle::Progress::Message);
    note_consumed(&msg.low());
    let _ = super::layout::write_msg(ctx, lpMsg.addr, msg); // (valid: checked above)
    true
}

/// View scrolling asked for (host::Message::ViewScroll) and not yet taken, in the program's pixels.
static VIEW_SCROLL: std::sync::Mutex<(i32, i32)> = std::sync::Mutex::new((0, 0));

/// The view scrolling asked for since the last call (a game layer that moves its view takes it,
/// e.g. from a pump hook).
pub fn take_view_scroll() -> (i32, i32) {
    std::mem::take(&mut *VIEW_SCROLL.lock().unwrap())
}

/// Functions the message pump calls (see `add_pump_hook`), in registration order.
static PUMP_HOOKS: std::sync::Mutex<Vec<fn(&mut Context)>> = std::sync::Mutex::new(Vec::new());

/// Their number: the pump's check when there are none is one load.
static PUMP_HOOK_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Register a function for the message pump to call: each time the program polls for a
/// message (PeekMessage), on the polling thread, where winapi's own periodic work runs (due
/// timer callbacks, the audio mixer). For code outside winapi that has to run on the program's
/// message loop, e.g. a game layer delivering callbacks the program expects there.
///
/// A registry, like `host_texture`: winapi knows nothing of what is registered. Hooks are
/// called in registration order, and one registered twice is called once. A hook may call
/// guest code, which may poll for messages again: the hooks then run nested, so one that
/// must not re-enter keeps its own guard. Registered for the life of the process.
pub fn add_pump_hook(hook: fn(&mut Context)) {
    let mut hooks = PUMP_HOOKS.lock().unwrap();
    if !hooks.iter().any(|h| *h as usize == hook as usize) {
        hooks.push(hook);
        PUMP_HOOK_COUNT.store(hooks.len(), std::sync::atomic::Ordering::Release);
    }
}

fn run_pump_hooks(ctx: &mut Context) {
    let count = PUMP_HOOK_COUNT.load(std::sync::atomic::Ordering::Acquire);
    for i in 0..count {
        // The lock isn't held during the call: a hook may run guest code that polls again.
        let hook = PUMP_HOOKS.lock().unwrap()[i];
        hook(ctx);
    }
}

/// SetTimer's WM_TIMERs that are due, when nothing else is waiting (PeekMessage, GetMessage).
fn queue_due_timers(queue: &mut MessageQueue) {
    // (A host focus marker waiting is a sent message, not a posted one: it holds no timer
    // back, issue 1802.)
    let none_posted = queue
        .messages
        .iter()
        .all(|q| super::activate::is_host_change(q.msg.message));
    if none_posted {
        queue_due_timers_matching(queue, |_| true);
    }
}

fn queue_due_timers_matching(queue: &mut MessageQueue, want_hwnd: impl Fn(u32) -> bool) -> bool {
    let timers = super::misc::due_timers_for(want_hwnd, |hwnd, id| {
        queue
            .messages
            .iter()
            .map(|q| q.msg)
            .any(|m| m.message == WM::TIMER as u32 && m.hwnd.to_raw() == hwnd && m.wParam == id)
    });
    let any = !timers.is_empty();
    for (hwnd, id, proc_, time) in timers {
        queue.push(
            WideMsg {
                hwnd: HWND::from_raw(hwnd),
                message: WM::TIMER as u32,
                wParam: id,
                lParam: proc_.into(),
                time,
                pt: POINT::default(),
            },
            QS_TIMER,
        );
    }
    any
}

/// Where the main thread waits for a message, for a post into its queue to end the wait.
static MAIN_WAIT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(AWAKE);
const AWAKE: u32 = 0;
/// In the host's wait (get_main_message): host().wake() ends it.
const IN_HOST_WAIT: u32 = 1;
/// In a timed wait in gil: gil::signal() ends it.
const NAPPING: u32 = 2;
/// The other threads in a wait that a post to them must signal (Waiting::Other), one entry a
/// wait. A thread that ends inside its wait never drops it: thread_exited takes its entries.
static NAPPERS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
/// NAPPERS' length, the one load a post makes.
static THREADS_NAPPING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A wait for messages that is about to look at its queue: made before that look, it notes
/// where the thread is going to sleep, and a post from then on ends the sleep. Dropped, the
/// thread is awake again.
///
/// No post goes unseen. The main thread stores its state, then looks at its queue under
/// user32's lock; a post enters the queue under that lock, then reads the state. A post that
/// had the lock before the look is found by it. One that had it after reads the state stored
/// before the look (the lock orders the two) or a later one: AWAKE by the main thread itself,
/// which looks again before it sleeps again, or by another post, which then wakes it. A wake
/// before the sleep isn't lost either: host().wake() sets a flag that host().wait() looks at
/// before each sleep, and pushes its event again until then (SDL can queue an event that the
/// sleep about to begin doesn't see); gil::wait_until reads the signal count before it asks
/// `ended`. Another thread is the same with THREAD_MESSAGES' lock and THREAD_MSG_SEQ.
pub(super) enum Waiting {
    Main,
    Other { tid: u32, seq: u32 },
}

impl Waiting {
    /// Thread `thread_id` is about to look, then wait in gil.
    pub(super) fn napping(thread_id: u32) -> Self {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        if thread_id == MAIN_THREAD_ID {
            MAIN_WAIT.store(NAPPING, Relaxed);
            Waiting::Main
        } else {
            nappers(|list| {
                // (Ended by TerminateThread and not stopped yet: nothing would take it back.
                // Asked under NAPPERS' lock, which the end's thread_exited takes after.)
                if !crate::kernel32::has_ended(thread_id) {
                    list.push(thread_id);
                }
            });
            Waiting::Other {
                tid: thread_id,
                seq: THREAD_MSG_SEQ.load(Acquire),
            }
        }
    }

    /// The main thread is about to look, then wait in the host.
    pub(super) fn in_host() -> Self {
        MAIN_WAIT.store(IN_HOST_WAIT, std::sync::atomic::Ordering::Relaxed);
        Waiting::Main
    }

    /// Whether a post came since a `napping` wait was made: its sleep is over.
    pub(super) fn ended(&self) -> bool {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        match *self {
            Waiting::Main => MAIN_WAIT.load(Relaxed) != NAPPING,
            Waiting::Other { seq, .. } => THREAD_MSG_SEQ.load(Acquire) != seq,
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        match self {
            Waiting::Main => MAIN_WAIT.store(AWAKE, Relaxed),
            Waiting::Other { tid, .. } => nappers(|list| {
                // (One entry of this thread's.)
                let mut found = false;
                list.retain(|t| {
                    let this = !found && t == tid;
                    found |= this;
                    !this
                });
            }),
        }
    }
}

/// Change NAPPERS, and THREADS_NAPPING with it.
fn nappers(change: impl FnOnce(&mut Vec<u32>)) {
    let mut list = NAPPERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    change(&mut list);
    THREADS_NAPPING.store(list.len() as u32, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
pub(super) fn threads_napping() -> u32 {
    THREADS_NAPPING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Tests: how many wakes and signals posts have made.
#[cfg(test)]
pub(super) static WAKES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Tests: run once, after a wait's next look at its queue and before it sleeps.
#[cfg(test)]
pub(super) static AFTER_LOOK: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);
/// Tests: run at each wake or signal a post makes.
#[cfg(test)]
pub(super) static AT_WAKE: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(super) fn after_look() {
    let hook = AFTER_LOOK.lock().unwrap().take();
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
fn at_wake() {
    WAKES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let hook = *AT_WAKE.lock().unwrap();
    if let Some(hook) = hook {
        hook();
    }
}

/// Tests: take and give back both queues' locks.
#[cfg(test)]
pub(super) fn lock_queues() {
    drop(lock());
    drop(thread_messages());
}

/// A post entered the main thread's queue, and user32's lock is released: end its wait, if it
/// is in one (Waiting). Taking the state down makes a burst of posts wake it once.
fn wake_main() {
    use std::sync::atomic::Ordering::Relaxed;
    if MAIN_WAIT.load(Relaxed) == AWAKE {
        return;
    }
    let state = MAIN_WAIT.swap(AWAKE, Relaxed);
    #[cfg(test)]
    if state != AWAKE {
        at_wake();
    }
    match state {
        IN_HOST_WAIT => {
            host::host().wake();
            #[cfg(target_family = "wasm")]
            crate::faked::faked!(
                "user32",
                "a message posted by another thread doesn't end the page's wait for input"
            );
        }
        NAPPING => crate::gil::signal(),
        _ => {}
    }
}

/// The longest a wait for messages naps before it looks for input again, ms.
pub(super) fn nap_ms() -> u32 {
    // (Tests make it longer than the test, so that only a post ends a nap.)
    #[cfg(test)]
    if let ms @ 1.. = TEST_NAP_MS.load(std::sync::atomic::Ordering::Relaxed) {
        return ms;
    }
    10
}

#[cfg(test)]
pub(super) static TEST_NAP_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// GetMessage's message on the main thread: the next one, waiting for one if there's none.
/// With SetTimer timers, the wait for input lasts until the next is due and makes its WM_TIMER
/// (a GetMessage loop gets its timers as a PeekMessage one does); without, it waits for input.
fn get_main_message() -> WideMsg {
    'wait: loop {
        // Each look counts for SMTO_ABORTIFHUNG (Wine: server/queue.c get_message sets the
        // queue's access_time on every call; review round 2, finding 4).
        super::sent::looked(MAIN_THREAD_ID);
        queue_foreign_posts();
        // (Also the messages other threads of this process sent: sent.rs, issue 2213.)
        if crate::kernel32::xproc::sends_waiting() || super::sent::waiting(MAIN_THREAD_ID) {
            let mut m = <MSG as zerocopy::FromZeros>::new_zeroed();
            m.message = WM_FOREIGN_SENT;
            return m.into();
        }
        let next = super::misc::next_timer_in();
        // Only with no other thread may the wait block in the host's event wait: it holds the
        // turn, so another thread's post (or its first instruction) would never come (issue
        // 1422: Wine's clipboard.c test_messages). Otherwise the loop below naps.
        // Nor while another process may post to this one (kernel32 xproc.rs).
        // (A thread of the host posts without the turn, and ends the wait: wake_main.)
        // Nor while input is held for a hook, whose time limit the polls below watch.
        if next.is_none()
            && crate::gil::thread_count() <= 1
            && !crate::kernel32::xproc::linked()
            && !super::llkeys::holding()
        {
            loop {
                let waiting;
                {
                    let mut st = lock();
                    // (Set under the lock a post enters the queue under: Waiting.)
                    waiting = Waiting::in_host();
                    st.message_queue.looked_at(0, true);
                    if let Some(msg) = st.next_message(&Filter::ALL, true) {
                        return msg;
                    }
                }
                #[cfg(test)]
                after_look();
                let message = host::host().wait();
                drop(waiting);
                // None: woken for a post, which the next look takes.
                let Some(message) = message else {
                    continue;
                };
                let mut notify = DinputNotify::default();
                {
                    let mut st = lock();
                    st.enqueue_message_inner(message, &mut notify);
                }
                notify.fire();
                if super::llkeys::holding() {
                    continue 'wait;
                }
            }
        }
        poll_host();
        let waiting = Waiting::napping(MAIN_THREAD_ID);
        {
            let mut st = lock();
            queue_due_timers(&mut st.message_queue);
            st.message_queue.looked_at(0, true);
            if let Some(msg) = st.next_message(&Filter::ALL, true) {
                return msg;
            }
        }
        // Input is looked for again at least every 10 ms meanwhile; other threads run. A
        // message posted, or sent by another thread, ends the nap at once.
        let ms = next.unwrap_or(nap_ms()).min(nap_ms()).max(1);
        #[cfg(test)]
        after_look();
        nap(MAIN_THREAD_ID, ms, &waiting);
    }
}

/// A GetMessage wait's pause of `ms`, other threads running meanwhile, ended early by a post
/// (`waiting`) or by a message another thread sends to thread `tid` (sent.rs): both raise
/// gil::signal. (Also with no other program thread: a thread of the host may post.)
fn nap(tid: u32, ms: u32, waiting: &Waiting) {
    let end = host::host().time().wrapping_add(ms);
    crate::gil::wait_until(
        Some(end),
        || (super::sent::waiting(tid) || waiting.ended()).then_some(()),
        || None,
    );
}

/// PeekMessage's and GetMessage's window filter as the queue takes it: HWND_BROADCAST, and 1
/// where no window has that handle, stand for the thread's own messages as -1 does (Wine's
/// msg.c test_PeekMessage 14612-14632). 1 is the legacy host window's handle here: with one, a
/// filter of 1 stays that window.
fn filter_window(hwnd: HWND) -> HWND {
    let thread = match hwnd.to_raw() {
        0xffff => true,
        1 => !super::wnd::is_window(1),
        _ => false,
    };
    if thread {
        HWND::from_raw(u32::MAX)
    } else {
        hwnd
    }
}

/// Whether a message another thread or process sent to thread `tid`'s windows waits.
fn sent_pending(tid: u32) -> bool {
    super::sent::waiting(tid) || (tid == MAIN_THREAD_ID && crate::kernel32::xproc::sends_waiting())
}

/// A message filter's window: none, the thread's messages (-1), or a window that exists.
/// Wine: server/queue.c get_message (get_user_full_handle of a gone window:
/// STATUS_INVALID_HANDLE, ERROR_INVALID_WINDOW_HANDLE).
fn filter_window_ok(hwnd: HWND) -> bool {
    let h = hwnd.to_raw();
    h == 0 || hwnd.is_invalid() || h == super::DESKTOP_HWND || super::wnd::is_window(h)
}

/// GetMessage with a window or range filter: the first message peek_message's filter takes
/// (State::next_message), waiting for one.
/// None when the filter's window is gone (destroyed by a message sent meanwhile): Wine's server
/// get_message checks it on each request (ERROR_INVALID_WINDOW_HANDLE; issue 1803).
fn get_filtered_message(ctx: &mut Context, hWnd: HWND, min: u32, max: u32) -> Option<WideMsg> {
    loop {
        if !filter_window_ok(hWnd) {
            return None;
        }
        // (Before the look: a post from here on ends the nap. A window procedure the look runs
        // may wait itself, which ends this nap at once: one more round.)
        let waiting = Waiting::napping(ctx.thread_id);
        if let Some(msg) = peek_message(ctx, hWnd, min, max, true, 0) {
            return Some(msg);
        }
        // Input is looked for again at least every 10 ms meanwhile; other threads run.
        let ms = super::misc::next_timer_in()
            .unwrap_or(nap_ms())
            .min(nap_ms())
            .max(1);
        nap(ctx.thread_id, ms, &waiting);
    }
}

/// Winapi's periodic work on the thread that polls for messages (PeekMessage, and
/// MsgWaitForMultipleObjects while it waits): due timer callbacks, the audio mixer, the
/// crash poll, the pump hooks, and kept window DCs' drawing shown.
pub(crate) fn pump_work(ctx: &mut Context) {
    // Games poll for messages every frame: run due timer callbacks here, between the game's
    // tasks, and keep the audio mixer fed, in case the app renders without flipping.
    crate::winmm::run_timers(ctx);
    crate::dsound::pump(ctx);
    crate::crash::poll(ctx);
    run_pump_hooks(ctx);
    // Text drawn into a window DC that is kept (never released): shown here, as Wine flushes
    // window surfaces while a thread waits for messages. Wine: dlls/win32u/dce.c
    // flush_window_surfaces, from message.c's waits.
    if crate::gdi32::WINDOW_DRAWN.swap(false, std::sync::atomic::Ordering::Relaxed) {
        super::window::flush_host_window(ctx);
    }
}

/// `qs`: PeekMessage's PM_QS_* kinds (0: all).
fn peek_message(
    ctx: &mut Context,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
    remove: bool,
    qs: u32,
) -> Option<WideMsg> {
    pump_work(ctx);
    run_foreign_sends(ctx);
    // Messages other threads sent run first (sent.rs; Wine: peek_message's sent messages).
    super::sent::process(ctx);
    queue_foreign_posts();

    poll_host();
    super::llkeys::deliver(ctx);
    {
        let mut st = lock();
        queue_due_timers(&mut st.message_queue);
    }
    deliver_host_focus(ctx);
    let mut st = lock();
    // Games filter, e.g. UE1 collects WM_MOUSEMOVE separately before reading keys.
    let filter = Filter {
        hwnd: hWnd,
        min: wMsgFilterMin,
        max: wMsgFilterMax,
        qs,
    };
    st.message_queue.looked_at(
        qs,
        wMsgFilterMin == 0 && (wMsgFilterMax == 0 || wMsgFilterMax == u32::MAX),
    );
    st.next_message(&filter, remove)
}

// Wine: dlls/user32/message.c PeekMessageW (win32u NtUserPeekMessage: the message as queued)
#[win32_derive::dllexport(nolock)]
pub fn PeekMessageW(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
    wRemoveMsg: u32, /* PEEK_MESSAGE_REMOVE_TYPE */
) -> bool {
    peek_message_w(ctx, lpMsg, hWnd, wMsgFilterMin, wMsgFilterMax, wRemoveMsg)
}

#[win32_derive::dllexport(nolock)]
pub fn GetMessageA(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
) -> i32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    // Wine: dlls/user32/message.c GetMessageA (map_wparam_WtoA after GetMessageW).
    let at = lpMsg.addr;
    let ret = GetMessageW(ctx, lpMsg, hWnd, wMsgFilterMin, wMsgFilterMax);
    if ret >= 0 {
        msg_to_ansi(ctx, at);
    }
    ret
}

// provenance: wine-informed dlls/user32/message.c map_wparam_AtoW, map_wparam_WtoA (LGPL-2.1-or-later)
/// The character messages whose wParam is a character (low word, and a second in the high
/// word): WM_CHAR, WM_CHARTOITEM, EM_SETPASSWORDCHAR, WM_DEADCHAR, WM_SYSCHAR, WM_SYSDEADCHAR,
/// WM_MENUCHAR. WM_IME_CHAR (0x286) has one character in its low word.
const CHAR_MESSAGES: [u32; 7] = [0x102, 0x2f, 0xcc, 0x103, 0x106, 0x107, 0x120];
const WM_IME_CHAR: u32 = 0x286;

/// A posted character message's ANSI wParam in Unicode, as queued (Wine: dlls/user32/message.c
/// map_wparam_AtoW for PostMessageA/PostThreadMessageA: each byte through the input code page,
/// Windows-1252 here; a DBCS lead byte isn't kept, there being none in 1252).
pub(crate) fn char_wparam_a_to_w(message: u32, wp: WPARAM) -> WPARAM {
    let u = |b: u32| u32::from(crate::kernel32::cp1252_to_unicode(b as u8));
    if CHAR_MESSAGES.contains(&message) {
        let hi = (wp >> 8) & 0xff;
        u(wp & 0xff) | if hi != 0 { u(hi) << 16 } else { 0 }
    } else if message == WM_IME_CHAR {
        // (A double-byte character in the low word: its lead byte, the high byte, in 1252.)
        let b = if (wp >> 8) & 0xff != 0 { wp >> 8 } else { wp };
        u(b & 0xff) | (wp & 0xffff_0000)
    } else {
        wp
    }
}

/// A character message's Unicode wParam in the ANSI code page, '?' for a character 1252 lacks
/// (Wine: map_wparam_WtoA, WideCharToMultiByte's default character).
pub(crate) fn char_wparam_w_to_a(message: u32, wp: WPARAM) -> WPARAM {
    let a = |w: u32| u32::from(crate::kernel32::unicode_to_cp1252(w as u16).unwrap_or(b'?'));
    if CHAR_MESSAGES.contains(&message) {
        let hi = wp >> 16;
        a(wp & 0xffff) | if hi != 0 { a(hi) << 8 } else { 0 }
    } else if message == WM_IME_CHAR {
        a(wp & 0xffff) | (wp & 0xffff_0000)
    } else {
        wp
    }
}

// provenance: wine-informed dlls/user32/winproc.c WINPROC_CallProcWtoA, map_wparam_char_WtoA (LGPL-2.1-or-later)
/// A character message's Unicode wParam for an ANSI window procedure, as a W message sent or
/// dispatched to it is mapped (Wine: dlls/user32/winproc.c WINPROC_CallProcWtoA): WM_CHAR is
/// its low word's character alone (`WCHAR wch = wParam`); WM_CHARTOITEM, WM_MENUCHAR,
/// WM_DEADCHAR, WM_SYSCHAR, WM_SYSDEADCHAR and EM_SETPASSWORDCHAR map the low word and keep the
/// high word (map_wparam_char_WtoA(wParam, 1)); WM_IME_CHAR (map_wparam_char_WtoA(wParam, 2)) is
/// one byte under 1252, the high word kept. Unlike GetMessageA's char_wparam_w_to_a, the high
/// word is never a second character.
pub(crate) fn char_wparam_w_to_a_proc(message: u32, wp: WPARAM) -> WPARAM {
    let a = |w: u32| u32::from(crate::kernel32::unicode_to_cp1252(w as u16).unwrap_or(b'?'));
    const WM_CHAR: u32 = 0x102;
    if message == WM_CHAR {
        a(wp & 0xffff)
    } else if CHAR_MESSAGES.contains(&message) || message == WM_IME_CHAR {
        a(wp & 0xffff) | (wp & 0xffff_0000)
    } else {
        wp
    }
}

/// A character message's wParam mapped by `map`, which sees its low half; any other message's
/// value whole. A mapped value's upper half is zero (testdata/user32_64_values.w64.wine.txt,
/// "convert").
pub(crate) fn char_wide(message: u32, wp: u64, map: fn(u32, WPARAM) -> WPARAM) -> u64 {
    if CHAR_MESSAGES.contains(&message) || message == WM_IME_CHAR {
        map(message, wp as u32).into()
    } else {
        wp
    }
}

/// GetMessageA/PeekMessageA: the message just stored at `at` with an ANSI character.
fn msg_to_ansi(ctx: &mut Context, at: u32) {
    let Some(mut msg) = super::layout::read_msg(ctx, at) else {
        return;
    };
    let wp = char_wide(msg.message, msg.wParam, char_wparam_w_to_a);
    if wp != msg.wParam {
        msg.wParam = wp;
        let _ = super::layout::write_msg(ctx, at, msg); // (read just above)
    }
}

// Wine: dlls/user32/message.c GetMessageW (win32u NtUserGetMessage: WM_TIMER is made when
// nothing else is pending)
#[win32_derive::dllexport(nolock)]
pub fn GetMessageW(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
) -> i32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    crate::crash::poll(ctx);
    let hWnd = filter_window(hWnd);
    // Windows' GetMessage returns -1 for an invalid lpMsg (Wine's stores *msg, which faults:
    // guest::bad_pointer). Checked before a message is taken, so none is lost.
    if !super::layout::msg_valid(ctx, lpMsg.addr) {
        crate::guest::bad_pointer("GetMessage", lpMsg.addr);
        return -1;
    }
    if ctx.thread_id != MAIN_THREAD_ID {
        lock().input.thread_has_queue(ctx.thread_id);
        let Some(msg) = read_thread_message(ctx, hWnd, wMsgFilterMin, wMsgFilterMax) else {
            crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
            return -1;
        };
        note_consumed(&msg.low());
        let _ = super::layout::write_msg(ctx, lpMsg.addr, msg); // (valid: checked above)
        return (msg.message != WM::QUIT as u32) as i32;
    }
    crate::winmm::run_timers(ctx);
    crate::idle::main_heartbeat(); // (the page's stall check: the message loop goes round)
    // Wine: dlls/win32u/message.c peek_message: only a message for the window (null: any; -1:
    // thread messages) and in the range (0, 0: all) is taken; the rest wait.
    if !filter_window_ok(hWnd) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return -1;
    }
    let msg = loop {
        // Host input that came meanwhile first, so a focus change in it goes before the posted
        // messages already waiting (sent messages come first on Windows).
        poll_host();
        deliver_host_focus(ctx);
        let msg = if hWnd.is_null() && wMsgFilterMin == 0 && wMsgFilterMax == 0 {
            get_main_message()
        } else {
            match get_filtered_message(ctx, hWnd, wMsgFilterMin, wMsgFilterMax) {
                Some(msg) => msg,
                None => {
                    crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
                    return -1;
                }
            }
        };
        // Messages other processes sent: run, and the wait goes on.
        if msg.message == WM_FOREIGN_SENT {
            run_foreign_sends(ctx);
            super::sent::process(ctx);
            continue;
        }
        // A host focus change that ended the wait: delivered, and the wait goes on.
        if !super::activate::is_host_change(msg.message) {
            break msg;
        }
        super::activate::host_change(ctx, &msg.low());
    };
    crate::idle::progress(crate::idle::Progress::Message);
    if msg.message == WM::QUIT as u32 {
        // Wine: dlls/win32u/message.c NtUserGetMessage stores the WM_QUIT message too (its
        // wParam is the exit code), then returns FALSE. User32 tests msg.c test_quit_message.
        let _ = super::layout::write_msg(ctx, lpMsg.addr, msg); // (valid: checked above)
        return 0;
    }

    note_consumed(&msg.low());
    let _ = super::layout::write_msg(ctx, lpMsg.addr, msg); // (valid: checked above)

    1 // no error, no WM_QUIT
}

/// The thread the program starts on, which owns the windows and their message queue.
pub(crate) const MAIN_THREAD_ID: u32 = 1;

/// Messages posted to the program's other threads (PostThreadMessage and PostMessage to
/// windows owned by non-main threads), which they read with GetMessage/PeekMessage.
static THREAD_MESSAGES: std::sync::Mutex<Vec<(u32, WideMsg)>> = std::sync::Mutex::new(Vec::new());
static THREAD_MESSAGE_POSTED: std::sync::Condvar = std::sync::Condvar::new();
static THREAD_MSG_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn push_thread_message(owner: u32, msg: impl Into<WideMsg>) -> usize {
    let msg = msg.into();
    let (depth, napping) = {
        let mut queue = thread_messages();
        queue.push((owner, msg));
        THREAD_MSG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release);
        // (Read under the lock a napping thread's look takes: Waiting.)
        let napping = THREADS_NAPPING.load(std::sync::atomic::Ordering::Relaxed) != 0;
        (queue.len(), napping)
    };
    // GetMessage waits on the condvar; MsgWaitForMultipleObjects naps in gil.
    THREAD_MESSAGE_POSTED.notify_all();
    if napping {
        #[cfg(test)]
        at_wake();
        crate::gil::signal();
    }
    depth
}

fn read_thread_message(ctx: &mut Context, hWnd: HWND, min: u32, max: u32) -> Option<WideMsg> {
    let thread_id = ctx.thread_id;
    loop {
        if !filter_window_ok(hWnd) {
            return None;
        }
        // Messages other threads sent this one run first, and a send ends the wait (sent.rs,
        // issue 2213; Wine: peek_message's sent messages, then the wait for QS_SENDMESSAGE too).
        super::sent::process(ctx);
        let seq = match peek_thread_message_with_seq(thread_id, &Filter::ALL, hWnd, min, max, true)
        {
            Ok(msg) => return Some(msg),
            Err(seq) => seq,
        };
        if super::sent::waiting(thread_id) {
            continue;
        }
        // While input is held for a hook the wait ends by itself: the next look (process) is
        // what sees the hook's time limit run out, also from inside the hook.
        let held = super::llkeys::holding();
        // Deterministic turns (the test bots, gil.rs): the wait looks again at each turn.
        if crate::gil::deterministic() {
            let _ = crate::gil::wait_until(
                held.then(|| host::host().time().wrapping_add(nap_ms())),
                || {
                    (THREAD_MSG_SEQ.load(std::sync::atomic::Ordering::Acquire) != seq
                        || super::sent::waiting(thread_id))
                    .then_some(())
                },
                || None,
            );
        } else {
            // Other threads run while this one waits (crate::gil); the queue's lock is dropped
            // before this thread takes its turn back. The sent-message queue's lock is taken
            // inside this one (the order THREAD_MESSAGES -> SENT; senders notify after their
            // push, under THREAD_MESSAGES: wake_thread_readers), so no send is missed.
            crate::gil::blocking(|| {
                let mut queue = thread_messages();
                while THREAD_MSG_SEQ.load(std::sync::atomic::Ordering::Acquire) == seq
                    && !super::sent::waiting(thread_id)
                {
                    if held {
                        let nap = std::time::Duration::from_millis(nap_ms().into());
                        drop(THREAD_MESSAGE_POSTED.wait_timeout(queue, nap));
                        break;
                    }
                    queue = THREAD_MESSAGE_POSTED
                        .wait(queue)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            });
        }
    }
}

/// A message was sent to a thread (sent.rs): wake the threads waiting in GetMessage for their
/// posted messages so the receiver runs it. Taken after the sender's push, under the lock its
/// waiters check under.
pub(super) fn wake_thread_readers() {
    let _queue = thread_messages();
    THREAD_MESSAGE_POSTED.notify_all();
}

/// Window `hwnd` is destroyed: the messages posted to it go, as its timers do (Wine:
/// server/queue.c queue_cleanup_window -> cleanup_msg_queue's per-window removal).
pub(crate) fn drop_window_messages(hwnd: u32) {
    lock()
        .message_queue
        .messages
        .retain(|m| m.msg.hwnd.to_raw() != hwnd);
    thread_messages().retain(|(_, m)| m.hwnd.to_raw() != hwnd);
    // And the messages other threads sent it (Wine: queue_cleanup_window's SEND_MESSAGE list).
    super::sent::window_destroyed(hwnd);
}

/// Queue the input the program synthesized (SendInput, keybd_event) now, from any thread (the
/// host's own events are read on the main thread only).
pub(super) fn take_injected_input() {
    if !super::input::has_injected() {
        return;
    }
    let mut notify = DinputNotify::default();
    {
        let mut st = lock();
        let injected = super::input::take_injected();
        if !injected.is_empty() {
            st.enqueue_injected(injected, &mut notify);
        }
    }
    notify.fire();
}

/// Thread `thread_id` has ended: the messages posted to it, and a quit it never read, go, and
/// its key state.
pub fn thread_exited(thread_id: u32) {
    // Its hooks go, also when TerminateThread ends it (thread_ended runs only for a thread
    // that ends itself), and the keys they held up.
    super::hooks::thread_ended(thread_id);
    super::llkeys::thread_gone(thread_id);
    nappers(|list| list.retain(|&t| t != thread_id));
    lock().input.thread_exited(thread_id);
    // What was sent to it fails, its senders going on with 0 (sent.rs).
    super::sent::receiver_gone(thread_id);
    super::extra::release_clipboard(thread_id);
    let mut queue = thread_messages();
    queue.retain(|(id, _)| *id != thread_id);
    THREAD_QUIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(id, _)| *id != thread_id);
}

fn thread_msg_matches(hWnd: HWND, min: u32, max: u32, msg: &WideMsg) -> bool {
    let in_range = (min == 0 && max == 0) || (min..=max).contains(&msg.message);
    if !in_range {
        return false;
    }
    hWnd.is_null()
        || (hWnd.is_invalid() && msg.hwnd.is_null())
        || (!hWnd.is_invalid()
            && !msg.hwnd.is_null()
            && super::paint::is_self_or_descendant(hWnd.to_raw(), msg.hwnd.to_raw()))
}

/// A message posted to `thread_id` matching `mask`, `hWnd` and `(min, max)`, taken if `remove`;
/// returns `Err(seq)` (the sequence counter observed under the lock) if none matched.
fn peek_thread_message_with_seq(
    thread_id: u32,
    mask: &Filter,
    hWnd: HWND,
    min: u32,
    max: u32,
    remove: bool,
) -> Result<WideMsg, u32> {
    let mut queue = thread_messages();
    let found = queue.iter().position(|(id, m)| {
        *id == thread_id && mask.takes_posted(m.message) && thread_msg_matches(hWnd, min, max, m)
    });
    if let Some(i) = found {
        let msg = if remove {
            queue.remove(i).1
        } else if let Some(&(_, m)) = queue.get(i) {
            m
        } else {
            return Err(THREAD_MSG_SEQ.load(std::sync::atomic::Ordering::Acquire));
        };
        return Ok(msg);
    }
    // Wine: server/queue.c get_message: the quit message only once no posted message is
    // waiting, whatever the range (get_quit_message doesn't check it).
    if mask.looks_at(QS_POSTED)
        && let Some(quit) = take_thread_quit(&queue, thread_id, remove)
    {
        return Ok(quit.into());
    }
    Err(THREAD_MSG_SEQ.load(std::sync::atomic::Ordering::Acquire))
}

/// PostQuitMessage's pending WM_QUIT for threads other than the main one: (thread, exit code).
/// Taken only with THREAD_MESSAGES held (the lock order), so a waiting reader can't miss it:
/// take_thread_quit asks for that guard.
static THREAD_QUIT: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

thread_local! {
    /// How many window procedures this thread is running (in_window_proc).
    static WNDPROC_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Run `f`, a call of a window procedure: while it runs, the thread acts as the window's
/// (PostQuitMessage).
pub(crate) fn in_window_proc<R>(f: impl FnOnce() -> R) -> R {
    struct Depth;
    impl Drop for Depth {
        fn drop(&mut self) {
            WNDPROC_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        }
    }
    WNDPROC_DEPTH.with(|d| d.set(d.get().saturating_add(1)));
    let _depth = Depth;
    f()
}

/// Whether this thread is running a window procedure (in_window_proc).
fn in_window_procedure() -> bool {
    WNDPROC_DEPTH.with(|d| d.get() != 0)
}

type ThreadMessages = std::sync::MutexGuard<'static, Vec<(u32, WideMsg)>>;

/// THREAD_MESSAGES, locked (a poisoned lock is taken as it is).
fn thread_messages() -> ThreadMessages {
    THREAD_MESSAGES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `thread_id`'s pending WM_QUIT (PostQuitMessage on that thread), cleared if `remove`.
/// `_posted`: THREAD_MESSAGES held (the lock order).
fn take_thread_quit(_posted: &ThreadMessages, thread_id: u32, remove: bool) -> Option<MSG> {
    let mut quit = THREAD_QUIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let i = quit.iter().position(|(id, _)| *id == thread_id)?;
    let code = quit.get(i)?.1;
    if remove {
        quit.remove(i);
    }
    Some(MSG {
        hwnd: HWND::null(),
        message: WM::QUIT as u32,
        wParam: code,
        lParam: 0,
        time: 0,
        pt: POINT::default(),
    })
}

/// Wine: dlls/user32/message.c PostThreadMessageA -> NtUserPostThreadMessage (the message in
/// the thread's queue; its WM_QUIT is PostQuitMessage's, take_thread_quit).
pub fn PostThreadMessageA(
    ctx: &mut Context,
    idThread: u32,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    // Wine: dlls/user32/message.c PostThreadMessageA (map_wparam_AtoW, then the W post).
    let wParam = char_wparam_a_to_w(Msg, wParam);
    PostThreadMessageW(ctx, idThread, Msg, wParam, lParam)
}

/// PostThreadMessage(W): the message as given.
pub(super) fn post_thread_message(idThread: u32, Msg: u32, wParam: u64, lParam: u64) -> bool {
    if idThread == MAIN_THREAD_ID {
        post_message_wide(HWND::null(), Msg, wParam, lParam);
        return true;
    }
    // A thread that never started (on the web) never reads its queue: kept, the messages would
    // pile up for good (Deus Ex's sound library posts to its thread about 50 times a second).
    // Accepted as if it read and ignored them.
    if crate::kernel32::unstarted(idThread) {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::warn!(
                "PostThreadMessage({idThread}, {Msg:#x}): thread never started, dropped (said once)"
            );
        }
        return true;
    }
    // Wine: dlls/win32u/message.c NtUserPostThreadMessage -> server send_message: an id that
    // isn't a thread (never was, or has exited) is FALSE with ERROR_INVALID_THREAD_ID
    // (get_thread_from_id's STATUS_INVALID_CID). Issue 1028: they were queued for good.
    if !crate::kernel32::thread_alive(idThread) {
        crate::kernel32::set_last_error(1444); // ERROR_INVALID_THREAD_ID
        return false;
    }
    log::debug!("PostThreadMessage({idThread}, {Msg:#x}, {wParam:#x}, {lParam:#x})");
    let (time, pt) = message_stamp();
    let msg = WideMsg {
        hwnd: HWND::null(),
        message: Msg,
        wParam,
        lParam,
        time,
        pt,
    };
    let depth = push_thread_message(idThread, msg);
    thread_stats(depth);
    true
}

/// THESEUS_THREAD_STATS=1: once a second (at a PostThreadMessage), the messages posted to
/// threads, the queue's depth, and the turns handed over and yields (crate::gil).
fn thread_stats(depth: usize) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| host::env_var("THESEUS_THREAD_STATS").as_deref() == Some("1")) {
        return;
    }
    static POSTS: AtomicU32 = AtomicU32::new(0);
    static LAST: AtomicU32 = AtomicU32::new(0);
    POSTS.fetch_add(1, Relaxed);
    let now = host::host().time();
    let last = LAST.load(Relaxed);
    if now.wrapping_sub(last) < 1000 {
        return;
    }
    LAST.store(now, Relaxed);
    log::info!(
        "thread stats: {} posts, queue {depth}, {} hand-overs, {} yields",
        POSTS.swap(0, Relaxed),
        crate::gil::HANDOVERS.swap(0, Relaxed),
        crate::gil::YIELDS.swap(0, Relaxed)
    );
}

/// PostThreadMessageW for code inside winapi; a program's call enters in wide.rs.
pub fn PostThreadMessageW(
    _ctx: &mut Context,
    idThread: u32,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    post_thread_message(idThread, Msg, wParam.into(), lParam.into())
}

/// One accelerator of a table (CreateAcceleratorTableA/W handle first, else RT_ACCELERATOR's
/// ACCELTABLEENTRY: fFlags, wAnsi, wId, padding; 0x80 in fFlags marks the last one).
pub(super) fn accelerators(ctx: &Context, table: u32) -> Vec<(u16, u16, u16)> {
    if let Some(entries) = super::resource::lookup_accel_table(table) {
        return entries;
    }
    read_resource_accelerators(ctx, table)
}

pub(super) fn read_resource_accelerators(ctx: &Context, table: u32) -> Vec<(u16, u16, u16)> {
    let mut out = Vec::new();
    let mut at = table;
    while table != 0 && out.len() < 0x1000 {
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 8) else {
            break;
        };
        let w = |i: usize| {
            b.get(i..i.saturating_add(2))
                .and_then(|c| c.try_into().ok())
                .map_or(0, u16::from_le_bytes)
        };
        let (flags, key, cmd) = (w(0), w(2), w(4));
        out.push((flags & 0x7f, key, cmd));
        if flags & 0x80 != 0 {
            break;
        }
        at = at.wrapping_add(8);
    }
    out
}

const FVIRTKEY: u16 = 0x01;
const FSHIFT: u16 = 0x04;
const FCONTROL: u16 = 0x08;
const FALT: u16 = 0x10;

/// TranslateAccelerator: a key message matching an accelerator of the table sends the window
/// WM_COMMAND (wParam 0x10000 | id) and returns nonzero; anything else returns 0.
/// The table is LoadAccelerators' resource. Wine: dlls/user32/menu.c TranslateAcceleratorA
/// (WM_CHAR's character converted from ANSI) and dlls/win32u/menu.c NtUserTranslateAccelerator /
/// translate_accelerator: the key must equal the entry's; a virtual-key entry needs exactly its
/// Shift/Ctrl/Alt; a character entry matches WM_CHAR with its Alt state, or WM_KEYDOWN with Alt
/// held (lParam bit 29) and not an extended key. There's no menu bar here, so no
/// WM_INITMENU/WM_INITMENUPOPUP is sent and no menu item's state (nor capture or a disabled
/// window, which Wine checks only for menu commands) holds the command back, reported.
// provenance: wine-informed dlls/win32u/menu.c translate_accelerator, NtUserTranslateAccelerator
fn translate_accelerator(
    ctx: &mut Context,
    hwnd: HWND,
    table: HACCEL,
    msg: u32,
    ansi: bool,
) -> i32 {
    let (message, mut wparam, lparam) = if ctx.cpu.long_mode() {
        let Some(m) = super::layout::read_msg(ctx, msg) else {
            return 0;
        };
        (m.message, m.wParam, m.lParam)
    } else {
        let Some(b) = crate::guest::bytes(&ctx.memory, msg, 16) else {
            return 0;
        };
        let d = |i: usize| {
            b.get(i..i.saturating_add(4))
                .and_then(|c| c.try_into().ok())
                .map_or(0, u32::from_le_bytes)
        };
        (d(4), u64::from(d(8)), u64::from(d(12)))
    };
    const WM_KEYDOWN: u32 = 0x100;
    const WM_CHAR: u32 = 0x102;
    const WM_SYSKEYDOWN: u32 = 0x104;
    const WM_SYSCHAR: u32 = 0x106;
    if hwnd.is_null() || !matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_CHAR | WM_SYSCHAR) {
        return 0;
    }
    let is_char = matches!(message, WM_CHAR | WM_SYSCHAR);
    if is_char && ansi {
        let ch = crate::kernel32::cp1252_to_unicode(wparam as u8);
        wparam = u64::from(ch) | (wparam & !0xffff);
    }
    let down = |ctx: &mut Context, vk: u32| super::GetKeyState(ctx, vk) as u16 & 0x8000 != 0;
    let mut mask = 0;
    if down(ctx, 0x11) {
        mask |= FCONTROL;
    }
    if down(ctx, 0x12) {
        mask |= FALT;
    }
    if down(ctx, 0x10) {
        mask |= FSHIFT;
    }
    for (virt, key, cmd) in accelerators(ctx, table) {
        // The whole value is the key ("accel.f5_high" in testdata/user32_64_values.w64.wine.txt).
        if wparam != u64::from(key) {
            continue;
        }
        let found = if is_char {
            virt & FVIRTKEY == 0 && (mask & FALT) == (virt & FALT)
        } else if virt & FVIRTKEY != 0 {
            mask == virt & (FSHIFT | FCONTROL | FALT)
        } else {
            lparam & 0x0100_0000 == 0 && virt & FALT != 0 && lparam & 0x2000_0000 != 0
        };
        if !found {
            continue;
        }
        // (Wine checks capture, a disabled window and the item's state only for a command found
        // in the window's or system menu; there are no menus here, so it is always sent.)
        crate::faked::faked!(
            "user32",
            "TranslateAccelerator: no menu, no WM_INITMENU and no menu item state check"
        );
        const WM_COMMAND: u32 = 0x111;
        super::send_message(ctx, hwnd.to_raw(), WM_COMMAND, 0x10000 | u32::from(cmd), 0);
        return 1;
    }
    0
}

// Wine: dlls/user32/menu.c TranslateAcceleratorA (NtUserTranslateAccelerator)
#[win32_derive::dllexport(nolock)]
pub fn TranslateAcceleratorA(
    ctx: &mut Context,
    hWnd: HWND,
    hAccTable: HACCEL,
    lpMsg: Ptr<MSG>,
) -> i32 {
    translate_accelerator(ctx, hWnd, hAccTable, lpMsg.addr, true)
}

// Wine: dlls/win32u/menu.c NtUserTranslateAccelerator
#[win32_derive::dllexport(nolock)]
pub fn TranslateAcceleratorW(
    ctx: &mut Context,
    hWnd: HWND,
    hAccTable: HACCEL,
    lpMsg: Ptr<MSG>,
) -> i32 {
    translate_accelerator(ctx, hWnd, hAccTable, lpMsg.addr, false)
}

#[win32_derive::dllexport(nolock)]
pub fn PostQuitMessage(ctx: &mut Context, nExitCode: i32) {
    // Wine: server/queue.c post_quit_message: the quit flag is the calling thread's queue's
    // (issue 1024: StarCraft's standard.snp ends its own thread's loop with it; that quit the
    // main thread's loop, and the game).
    // A window procedure runs here on the thread that sent its message, but on Windows it runs
    // on the window's thread, and every window here is the main thread's
    // (GetWindowThreadProcessId): a WM_DESTROY handler a worker's SendMessage or DestroyWindow
    // ran quits the main thread's loop, as there.
    let own_loop = ctx.thread_id != MAIN_THREAD_ID && !in_window_procedure();
    // Who asked the program to end, after which messages (deusex-web issue 1858).
    crate::crash::note_quit_posted(ctx, nExitCode, !own_loop);
    if own_loop {
        let posted = thread_messages(); // (lock order: see THREAD_QUIT)
        let mut quit = THREAD_QUIT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        quit.retain(|(id, _)| *id != ctx.thread_id);
        quit.push((ctx.thread_id, nExitCode as u32));
        THREAD_MSG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release);
        drop(quit);
        drop(posted);
        THREAD_MESSAGE_POSTED.notify_all();
        return;
    }
    lock().message_queue.set_quit(MSG {
        hwnd: HWND::null(),
        message: WM::QUIT as u32,
        wParam: nExitCode as u32,
        lParam: 0,
        time: 0,
        pt: POINT::default(),
    });
    wake_main();
}

/// Wine: dlls/win32u/message.c NtUserPostMessage: a null window posts to the thread
/// (NtUserPostThreadMessage); HWND_BROADCAST and HWND_TOPMOST post to every window a broadcast
/// reaches; a
/// handle that isn't a window is FALSE with ERROR_INVALID_WINDOW_HANDLE (get_window_thread).
/// The desktop window takes messages too (it belongs to another thread there; nobody reads
/// them here).
pub(super) fn post_window_message(ctx: &mut Context, hWnd: HWND, msg: u32, w: u64, l: u64) -> bool {
    let hwnd = hWnd.to_raw();
    if hwnd == 0 {
        // The W post: PostMessageA has already mapped a character (no second mapping).
        return post_thread_message(ctx.thread_id, msg, w, l);
    }
    if is_broadcast(hwnd) {
        if broadcastable(msg) {
            let legacy = super::wnd::legacy_host_window();
            for h in legacy.into_iter().chain(super::wnd::broadcast_windows()) {
                post_message_wide(HWND::from_raw(h), msg, w, l);
            }
        }
        return true;
    }
    if hwnd == super::DESKTOP_HWND {
        return true;
    }
    if !super::wnd::is_window(hwnd) {
        // Another process's window (issue 1463): queued there.
        let (low_w, low_l) = foreign_values(w, l);
        if crate::kernel32::xproc::post_foreign(hwnd, msg, low_w, low_l) {
            return true;
        }
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    if !try_post_message_wide(hWnd, msg, w, l) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    true
}

/// A message's values as another process gets them: its queue holds 32 bits of each.
pub(super) fn foreign_values(w: u64, l: u64) -> (u32, u32) {
    if w > u64::from(u32::MAX) || l > u64::from(u32::MAX) {
        crate::faked::faked!(
            "user32",
            "a message to another process's window: wParam and lParam are the low 32 bits"
        );
    }
    (w as u32, l as u32)
}

/// HWND_BROADCAST or HWND_TOPMOST, which name the same windows to a post or a send (Wine's
/// msg.c test_broadcast).
pub(super) fn is_broadcast(hwnd: u32) -> bool {
    hwnd == 0xffff || hwnd == 0xffff_ffff
}

/// Whether `msg` goes out in a broadcast: a system message (below WM_USER) or a registered one
/// (0xC000 and up), not a window class's own (Wine's msg.c test_broadcast).
pub(super) fn broadcastable(msg: u32) -> bool {
    !(0x400..0xc000).contains(&msg)
}

/// get_main_message's answer when other processes sent messages to this one's windows (not a
/// message: GetMessage runs them and waits on, as sent messages are on Windows).
const WM_FOREIGN_SENT: u32 = 0x8000_1463;

/// Messages other processes posted to this one's windows (kernel32 xproc.rs) join the queue;
/// one for a window gone since is dropped, as a destroyed window's posts are.
// Wine: server/queue.c send_message (a post from another process is queued as any post)
fn queue_foreign_posts() {
    for [hwnd, msg, w, l] in crate::kernel32::xproc::take_posts() {
        if super::wnd::is_window(hwnd) {
            post_message(HWND::from_raw(hwnd), msg, w, l);
        }
    }
}

/// Messages other processes sent to this one's windows: their window procedures run now, and
/// each sender gets the result (a window gone since: 0). Only on the main thread, whose
/// windows they are; another thread leaves them for it.
// Wine: dlls/win32u/message.c process_sent_messages (on GetMessage/PeekMessage, before posts)
pub(crate) fn run_foreign_sends(ctx: &mut Context) {
    if ctx.thread_id != MAIN_THREAD_ID {
        return;
    }
    crate::kernel32::xproc::run_sends(&mut |[hwnd, msg, w, l]| {
        super::send_message(ctx, hwnd, msg, w, l)
    });
}

/// A SendMessage to another process's window waiting for its reply: unless SMTO_BLOCK, the
/// messages other processes sent to this one run (run_foreign_sends) and those this process's
/// other threads sent to this thread (sent.rs), so a send cycle through another process and
/// another thread doesn't wait for good (review round 1 of issue 2213, finding 6); under
/// SMTO_BLOCK neither runs. (SendMessageTimeout refuses another process's window before this,
/// send_message_timeout_kind, so only SendMessage's flags 0 come here today.)
// Wine: dlls/win32u/message.c wait_message_reply (process_sent_messages, one queue for both,
// only without SMTO_BLOCK)
pub(crate) fn run_sends_while_waiting(ctx: &mut Context, flags: u32) {
    if flags & super::sent::SMTO_BLOCK != 0 {
        return;
    }
    run_foreign_sends(ctx);
    super::sent::process(ctx);
}

/// SendNotifyMessage to one window (or the desktop) of this process: this thread's gets the
/// message at once; another thread's is queued for its thread, nothing waits (sent.rs, issue
/// 2213); a window whose thread has ended: FALSE.
fn notify_one(ctx: &mut Context, hwnd: u32, msg: u32, w: u64, l: u64, wide: bool) -> bool {
    if let Some(owner) = super::wnd::with_window(HWND::from_raw(hwnd), |wi| wi.tid) {
        match super::sent::route(ctx, owner) {
            super::sent::Route::Queue => {
                super::sent::post(ctx, owner, hwnd, msg, w, l, Some(wide), None);
                return true;
            }
            // Wine: process_message's is_exiting_thread: FALSE.
            super::sent::Route::Gone => return false,
            super::sent::Route::Direct => {}
        }
    }
    super::wnd::send_kind(wide, || super::wnd::send_message_wide(ctx, hwnd, msg, w, l));
    true
}

/// SendNotifyMessage: a window of this thread gets the message at once (its procedure runs,
/// the result is dropped); another thread's is queued for that thread (sent.rs) and another
/// process's there, and nothing waits for either;
/// HWND_BROADCAST goes to every top-level window; no window: FALSE, ERROR_INVALID_WINDOW_HANDLE.
// Wine: dlls/win32u/message.c send_notify_message (NtUserSendNotifyMessage): is_pointer_message
// fails ERROR_MESSAGE_SYNC_ONLY; then process_message (MSG_NOTIFY): HWND_BROADCAST
// broadcast_message, this thread's window the window procedure at once, another thread's
// send_inter_thread_message with no reply wait.
pub(super) fn send_notify_message(
    ctx: &mut Context,
    hWnd: HWND,
    msg: u32,
    w: u64,
    l: u64,
    wide: bool,
) -> bool {
    if msg < 0x400 && l != 0 {
        // (Below WM_USER: a system message, some of which carry pointers.)
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "SendNotifyMessage: a message whose lParam may be a pointer isn't refused (Windows: ERROR_MESSAGE_SYNC_ONLY for pointer messages)"
        );
    }
    let hwnd = hWnd.to_raw();
    if is_broadcast(hwnd) {
        if broadcastable(msg) {
            // Each one as SendNotifyMessage to it: another thread's queued, nothing waits
            // (Wine: broadcast_message -> send_notify_message per window).
            for h in super::wnd::broadcast_windows() {
                notify_one(ctx, h, msg, w, l, wide);
            }
        }
        return true;
    }
    if hwnd == super::DESKTOP_HWND || super::wnd::is_window(hwnd) {
        return notify_one(ctx, hwnd, msg, w, l, wide);
    }
    // Another process's window (issue 1463): queued there.
    let (w, l) = foreign_values(w, l);
    if crate::kernel32::xproc::notify_foreign(hwnd, msg, w, l) {
        return true;
    }
    crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
    false
}

// The program's calls of these enter in wide.rs; what follows is for code inside winapi.

pub fn SendNotifyMessageW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    send_notify_message(ctx, hWnd, Msg, wParam.into(), lParam.into(), true)
}

#[allow(dead_code)]
pub fn SendNotifyMessageA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    let wParam = notify_a_wparam(hWnd, Msg, wParam.into());
    send_notify_message(ctx, hWnd, Msg, wParam, lParam.into(), false)
}

/// SendNotifyMessageA's wParam: a character goes to Unicode unless the window is this process's
/// (its procedure gets it as sent).
pub(super) fn notify_a_wparam(hwnd: HWND, msg: u32, w: u64) -> u64 {
    if super::wnd::is_window(hwnd.to_raw()) {
        w
    } else {
        char_wide(msg, w, char_wparam_a_to_w)
    }
}

pub fn PostMessageW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    post_window_message(ctx, hWnd, Msg, wParam.into(), lParam.into())
}

pub fn PostMessageA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    let wParam = char_wparam_a_to_w(Msg, wParam);
    post_window_message(ctx, hWnd, Msg, wParam.into(), lParam.into())
}

pub fn SendMessageW(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> u32 {
    super::wnd::send_kind(true, || {
        super::send_message(ctx, hWnd.to_raw(), Msg, wParam, lParam)
    })
}

pub fn SendMessageA(
    ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> u32 {
    log_edit_text(ctx, Msg, lParam.into());
    super::wnd::send_kind(false, || {
        super::send_message(ctx, hWnd.to_raw(), Msg, wParam, lParam)
    })
}

/// EM_REPLACESEL (or WM_SETTEXT) into a control: text a program shows in its own log window (id
/// Tech 4's console), to the log. Only a readable string is logged (issue 1022).
pub(super) fn log_edit_text(ctx: &Context, msg: u32, l: u64) {
    if let Some(text) = ((msg == 0xc2 || msg == 0x0c) && l != 0)
        .then(|| u32::try_from(l).ok())
        .flatten()
        .and_then(|at| super::guestmem::str_a(&ctx.memory, at))
    {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            log::info!("edit: {}", line.trim_end());
        }
    }
}

#[cfg(test)]
#[path = "edge_tests.rs"]
mod edge_tests;

/// A mouse message the program takes from its queue: where it saw the cursor, for test
/// harnesses (host::note_cursor; GetCursorPos reports the same).
fn note_consumed(msg: &MSG) {
    // The thread's message position and time (Wine: win32u/message.c peek_message:
    // thread_info->message_pos/message_time from the message taken).
    let pos = (msg.pt.x as u16 as u32) | ((msg.pt.y as u16 as u32) << 16);
    LAST_MESSAGE.with(|m| m.set((pos, msg.time)));
    if (WM::MOUSEMOVE as u32..=WM::MOUSEWHEEL as u32).contains(&msg.message)
        && msg.message != WM::MOUSEWHEEL as u32
    {
        // (In canvas coordinates: pt less the canvas origin.)
        let (ox, oy) = super::window::canvas_origin();
        host::note_cursor(msg.pt.x.wrapping_sub(ox), msg.pt.y.wrapping_sub(oy));
    }
}

/// THESEUS_DINPUT_ACCEL=k: the program moves its cursor by trunc(v + k·v·|v|) for a
/// GetDeviceState read of v counts (Halo: k = 0.05, its menu cursor at 0x495850), so a warp
/// can't be one read of (x, y) counts.
static DINPUT_ACCEL: LazyLock<f64> = LazyLock::new(|| {
    host::env_var("THESEUS_DINPUT_ACCEL")
        .and_then(|s| s.parse().ok())
        .filter(|&k: &f64| k >= 0.0)
        .unwrap_or(0.0)
});

/// How far a read of `v` counts moves a cursor accelerated by `k` (see DINPUT_ACCEL).
fn dinput_gain(v: i32, k: f64) -> i32 {
    (v as f64 * (1.0 + k * v.abs() as f64)) as i32
}

/// Reads (counts each, largest first) that move a cursor accelerated by `k` exactly `to`
/// pixels on from 0: each the largest whose gain still fits. Three at most for a 640x480
/// screen at Halo's k.
fn dinput_reads(to: i32, k: f64) -> Vec<i32> {
    let mut reads = Vec::new();
    let mut left = to.max(0);
    while left > 0 {
        let mut v = 1;
        while dinput_gain(v + 1, k) <= left {
            v += 1;
        }
        reads.push(v);
        left -= dinput_gain(v, k);
    }
    reads
}

#[cfg(test)]
mod dinput_reads_tests {
    use super::*;

    #[test]
    fn exact_for_every_target() {
        for to in 0..=640 {
            let reads = dinput_reads(to, 0.05);
            assert_eq!(reads.iter().map(|&v| dinput_gain(v, 0.05)).sum::<i32>(), to);
            assert!(reads.len() <= 3, "{to}: {reads:?}");
        }
    }
}
