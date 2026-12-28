//! Implementation of host interfaces using SDL.

use std::{
    ffi::CString,
    mem::MaybeUninit,
    sync::{
        LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sdl3_sys as sdl;

use crate::{self as host, SingleThreader};

fn check(res: bool) {
    if !res {
        let err = sdl::error::SDL_GetError();
        panic!(
            "SDL error: {}",
            unsafe { std::ffi::CStr::from_ptr(err) }.to_string_lossy()
        );
    }
}

fn check_ptr<T>(t: *mut T) -> *mut T {
    check(!t.is_null());
    t
}

/// The type of the user event `Host::wake` pushes (0: SDL has none left to give).
static WAKE_EVENT: LazyLock<u32> = LazyLock::new(|| unsafe { sdl::events::SDL_RegisterEvents(1) });

/// Set by `Host::wake`, cleared by the `wait` that returns for it. The event alone can be lost:
/// SDL_WaitEvent looks at its queue and only then makes itself wakeable (SDL 3.4.8
/// SDL_events.c SDL_WaitEventTimeout_Device; SDL_SendWakeupEvent does nothing until then), so
/// a push in between is queued and slept through, and a full queue takes no push at all.
static WOKEN: AtomicBool = AtomicBool::new(false);

/// The one-shot SDL timer that pushes the wake again while WOKEN stays set.
struct Repeat {
    armed: bool,
    /// How many more pushes it makes; each `wake` starts the count again.
    left: u32,
}
static REPEAT: Mutex<Repeat> = Mutex::new(Repeat {
    armed: false,
    left: 0,
});
const REPEAT_MS: u32 = 20;
/// The repeats end here when no `wait` follows a wake (5 s). WOKEN stays set, so a later
/// `wait` still returns for it.
const REPEATS: u32 = 250;

/// Tests: the next push is lost.
#[cfg(test)]
static LOSE_PUSH: AtomicBool = AtomicBool::new(false);
/// Tests: how many pushes of the wake event were tried.
#[cfg(test)]
static PUSHES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Push the wake event; false if SDL refused it.
fn push_wake() -> bool {
    #[cfg(test)]
    {
        PUSHES.fetch_add(1, Ordering::SeqCst);
        if LOSE_PUSH.swap(false, Ordering::SeqCst) {
            return true;
        }
    }
    let typ = *WAKE_EVENT;
    if typ == 0 {
        return false;
    }
    // SAFETY: all zeroes is a valid SDL_Event, and SDL copies what is pushed.
    unsafe {
        let mut event: sdl::events::SDL_Event = std::mem::zeroed();
        event.r#type = typ;
        sdl::events::SDL_PushEvent(&mut event)
    }
}

/// On SDL's timer thread. It touches nothing but the wake's own state.
unsafe extern "C" fn push_again(
    _userdata: *mut std::ffi::c_void,
    _id: sdl::timer::SDL_TimerID,
    _interval: u32,
) -> u32 {
    {
        let mut repeat = REPEAT.lock().unwrap_or_else(PoisonError::into_inner);
        if repeat.left == 0 || !WOKEN.load(Ordering::SeqCst) {
            repeat.armed = false;
            return 0;
        }
        repeat.left -= 1;
    }
    push_wake();
    REPEAT_MS
}

/// Have the wake pushed again until a `wait` has seen it.
fn arm_repeat() {
    let mut repeat = REPEAT.lock().unwrap_or_else(PoisonError::into_inner);
    repeat.left = REPEATS;
    if repeat.armed {
        return;
    }
    // SAFETY: the callback takes no userdata and lives as long as the program.
    let id = unsafe { sdl::timer::SDL_AddTimer(REPEAT_MS, Some(push_again), std::ptr::null_mut()) };
    repeat.armed = id.0 != 0;
    if !repeat.armed {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            log::warn!("wake: no SDL timer to repeat it; a wake can come late");
        }
    }
}

fn is_wake(event: &sdl::events::SDL_Event) -> bool {
    // (Every event begins with its type.)
    unsafe { event.r#type == *WAKE_EVENT }
}

pub struct MainThread {
    headless: bool,
    /// Mouse buttons currently held. Button events carry no mask of their own,
    /// so it is tracked as they arrive.
    buttons: std::cell::Cell<host::MouseButton>,
}

pub struct Host {
    pub main_thread: SingleThreader<MainThread>,
    /// THESEUS_HEADLESS: no window and no input device, so a window or a poll from another
    /// thread needs nothing of the main thread's (see `poll`, `create_window`).
    headless: bool,
}

impl Host {
    pub fn new() -> Self {
        let headless = envvar::var("THESEUS_HEADLESS").unwrap_or_default() != "";
        Self {
            main_thread: SingleThreader::new(MainThread::new(headless)),
            headless,
        }
    }

    /// Headless, on a thread other than the one SDL was set up on: SDL's video and event
    /// state belong to that thread, and there is none to read here (Wine's tests create
    /// windows and pump messages on threads of their own).
    fn headless_elsewhere(&self) -> bool {
        self.headless && self.elsewhere()
    }

    /// On a thread other than SDL's, headless or not: SDL's event queue is that thread's alone
    /// (issue 1588: the Curse of Monkey Island demo's input thread calls GetCursorPos). Such a
    /// thread reads no host input itself; user32's input state, which SDL's thread updates
    /// as it pumps, is shared by every thread, so its GetCursorPos still sees the cursor where
    /// the last pump left it: Windows' cursor position is the desktop's, not a thread's
    /// (Wine: dlls/win32u/input.c NtUserGetCursorPos reads the shared desktop cursor, for any
    /// thread).
    fn elsewhere(&self) -> bool {
        let elsewhere = !self.main_thread.is_current();
        if elsewhere && !self.headless {
            // Windowed, a program whose message loop runs on another thread gets no host input
            // there and may look hung: say so once (headless runs have no host input anyway).
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                log::warn!(
                    "host input polled on thread {:?}: host input is read only on SDL's thread; \
                     this thread sees user32's shared input state, never SDL events itself",
                    std::thread::current().id()
                )
            });
        }
        elsewhere
    }
}

fn mouse_buttons_from_sdl(state: sdl::mouse::SDL_MouseButtonFlags) -> host::MouseButton {
    let mut buttons = host::MouseButton::empty();
    if state.0 & sdl::mouse::SDL_BUTTON_LMASK.0 != 0 {
        buttons.insert(host::MouseButton::Left);
    }
    if state.0 & sdl::mouse::SDL_BUTTON_MMASK.0 != 0 {
        buttons.insert(host::MouseButton::Middle);
    }
    if state.0 & sdl::mouse::SDL_BUTTON_RMASK.0 != 0 {
        buttons.insert(host::MouseButton::Right);
    }
    buttons
}

/// SDL scan code -> (PC set-1 scan code, Windows VK_*, extended key).
///
/// SDL scan codes are USB HID usages, while Windows apps (and DirectInput's
/// DIK_* constants) speak PC/AT set 1, so the two need an explicit table.
/// Keys with no PC/AT equivalent are simply absent.
#[rustfmt::skip]
const KEY_MAP: &[(sdl::scancode::SDL_Scancode, u8, u8, bool)] = {
    use sdl::scancode::SDL_Scancode as SC;
    &[
        (SC::ESCAPE, 0x01, 0x1b, false),
        (SC::_1, 0x02, b'1', false),
        (SC::_2, 0x03, b'2', false),
        (SC::_3, 0x04, b'3', false),
        (SC::_4, 0x05, b'4', false),
        (SC::_5, 0x06, b'5', false),
        (SC::_6, 0x07, b'6', false),
        (SC::_7, 0x08, b'7', false),
        (SC::_8, 0x09, b'8', false),
        (SC::_9, 0x0a, b'9', false),
        (SC::_0, 0x0b, b'0', false),
        (SC::MINUS, 0x0c, 0xbd, false),        // VK_OEM_MINUS
        (SC::EQUALS, 0x0d, 0xbb, false),       // VK_OEM_PLUS
        (SC::BACKSPACE, 0x0e, 0x08, false),
        (SC::TAB, 0x0f, 0x09, false),
        (SC::Q, 0x10, b'Q', false),
        (SC::W, 0x11, b'W', false),
        (SC::E, 0x12, b'E', false),
        (SC::R, 0x13, b'R', false),
        (SC::T, 0x14, b'T', false),
        (SC::Y, 0x15, b'Y', false),
        (SC::U, 0x16, b'U', false),
        (SC::I, 0x17, b'I', false),
        (SC::O, 0x18, b'O', false),
        (SC::P, 0x19, b'P', false),
        (SC::LEFTBRACKET, 0x1a, 0xdb, false),  // VK_OEM_4
        (SC::RIGHTBRACKET, 0x1b, 0xdd, false), // VK_OEM_6
        (SC::RETURN, 0x1c, 0x0d, false),
        (SC::LCTRL, 0x1d, 0xa2, false),        // VK_LCONTROL
        (SC::A, 0x1e, b'A', false),
        (SC::S, 0x1f, b'S', false),
        (SC::D, 0x20, b'D', false),
        (SC::F, 0x21, b'F', false),
        (SC::G, 0x22, b'G', false),
        (SC::H, 0x23, b'H', false),
        (SC::J, 0x24, b'J', false),
        (SC::K, 0x25, b'K', false),
        (SC::L, 0x26, b'L', false),
        (SC::SEMICOLON, 0x27, 0xba, false),    // VK_OEM_1
        (SC::APOSTROPHE, 0x28, 0xde, false),   // VK_OEM_7
        (SC::GRAVE, 0x29, 0xc0, false),        // VK_OEM_3
        (SC::LSHIFT, 0x2a, 0xa0, false),       // VK_LSHIFT
        (SC::BACKSLASH, 0x2b, 0xdc, false),    // VK_OEM_5
        (SC::Z, 0x2c, b'Z', false),
        (SC::X, 0x2d, b'X', false),
        (SC::C, 0x2e, b'C', false),
        (SC::V, 0x2f, b'V', false),
        (SC::B, 0x30, b'B', false),
        (SC::N, 0x31, b'N', false),
        (SC::M, 0x32, b'M', false),
        (SC::COMMA, 0x33, 0xbc, false),        // VK_OEM_COMMA
        (SC::PERIOD, 0x34, 0xbe, false),       // VK_OEM_PERIOD
        (SC::SLASH, 0x35, 0xbf, false),        // VK_OEM_2
        (SC::RSHIFT, 0x36, 0xa1, false),       // VK_RSHIFT
        (SC::KP_MULTIPLY, 0x37, 0x6a, false),  // VK_MULTIPLY
        (SC::LALT, 0x38, 0xa4, false),         // VK_LMENU
        (SC::SPACE, 0x39, 0x20, false),
        (SC::CAPSLOCK, 0x3a, 0x14, false),
        (SC::F1, 0x3b, 0x70, false),
        (SC::F2, 0x3c, 0x71, false),
        (SC::F3, 0x3d, 0x72, false),
        (SC::F4, 0x3e, 0x73, false),
        (SC::F5, 0x3f, 0x74, false),
        (SC::F6, 0x40, 0x75, false),
        (SC::F7, 0x41, 0x76, false),
        (SC::F8, 0x42, 0x77, false),
        (SC::F9, 0x43, 0x78, false),
        (SC::F10, 0x44, 0x79, false),
        (SC::NUMLOCKCLEAR, 0x45, 0x90, false),
        (SC::SCROLLLOCK, 0x46, 0x91, false),
        (SC::KP_7, 0x47, 0x67, false),
        (SC::KP_8, 0x48, 0x68, false),
        (SC::KP_9, 0x49, 0x69, false),
        (SC::KP_MINUS, 0x4a, 0x6d, false),
        (SC::KP_4, 0x4b, 0x64, false),
        (SC::KP_5, 0x4c, 0x65, false),
        (SC::KP_6, 0x4d, 0x66, false),
        (SC::KP_PLUS, 0x4e, 0x6b, false),
        (SC::KP_1, 0x4f, 0x61, false),
        (SC::KP_2, 0x50, 0x62, false),
        (SC::KP_3, 0x51, 0x63, false),
        (SC::KP_0, 0x52, 0x60, false),
        (SC::KP_PERIOD, 0x53, 0x6e, false),
        (SC::F11, 0x57, 0x7a, false),
        (SC::F12, 0x58, 0x7b, false),
        // Extended keys: same scan code as their non-extended twin, but
        // prefixed with 0xe0 on the wire.
        (SC::KP_ENTER, 0x1c, 0x0d, true),
        (SC::RCTRL, 0x1d, 0xa3, true),         // VK_RCONTROL
        (SC::KP_DIVIDE, 0x35, 0x6f, true),     // VK_DIVIDE
        (SC::RALT, 0x38, 0xa5, true),          // VK_RMENU
        (SC::HOME, 0x47, 0x24, true),
        (SC::UP, 0x48, 0x26, true),
        (SC::PAGEUP, 0x49, 0x21, true),
        (SC::LEFT, 0x4b, 0x25, true),
        (SC::RIGHT, 0x4d, 0x27, true),
        (SC::END, 0x4f, 0x23, true),
        (SC::DOWN, 0x50, 0x28, true),
        (SC::PAGEDOWN, 0x51, 0x22, true),
        (SC::INSERT, 0x52, 0x2d, true),
        (SC::DELETE, 0x53, 0x2e, true),
        (SC::LGUI, 0x5b, 0x5b, true),          // VK_LWIN
        (SC::RGUI, 0x5c, 0x5c, true),          // VK_RWIN
        (SC::APPLICATION, 0x5d, 0x5d, true),   // VK_APPS
    ]
};

fn key_from_sdl(event: &sdl::events::SDL_KeyboardEvent) -> Option<host::KeyMessage> {
    let &(_, scancode, vkey, extended) = KEY_MAP.iter().find(|key| key.0 == event.scancode)?;
    Some(host::KeyMessage {
        scancode,
        vkey,
        extended,
        repeat: event.repeat,
        time: None,
    })
}

impl MainThread {
    fn msg_from_event(&self, event: &sdl::events::SDL_Event) -> Option<host::Message> {
        unsafe {
            use sdl::events::SDL_EventType;
            let typ: sdl::events::SDL_EventType = std::mem::transmute(event.r#type);
            match typ {
                SDL_EventType::WINDOW_EXPOSED => return Some(host::Message::Paint),
                // The window lost or got the keyboard focus (another application took it, or
                // the user switched back): user32 delivers the activation change (issue 1626).
                // user32 ignores a gain without a loss before it (the first show's).
                SDL_EventType::WINDOW_FOCUS_LOST => return Some(host::Message::Deactivate),
                SDL_EventType::WINDOW_FOCUS_GAINED => return Some(host::Message::Activate),
                SDL_EventType::MOUSE_MOTION => {
                    let event = &event.motion;
                    // Motion events do carry the mask, so resync from them.
                    self.buttons.set(mouse_buttons_from_sdl(event.state));
                    return Some(host::Message::MouseMove(host::MouseMessage {
                        x: event.x as u32,
                        y: event.y as u32,
                        button: host::MouseButton::empty(),
                        buttons: mouse_buttons_from_sdl(event.state),
                        time: None,
                    }));
                }
                SDL_EventType::MOUSE_BUTTON_DOWN | SDL_EventType::MOUSE_BUTTON_UP => {
                    let event = &event.button;
                    let button = match event.button as _ {
                        sdl::mouse::SDL_BUTTON_LEFT => host::MouseButton::Left,
                        sdl::mouse::SDL_BUTTON_MIDDLE => host::MouseButton::Middle,
                        sdl::mouse::SDL_BUTTON_RIGHT => host::MouseButton::Right,
                        _ => return None,
                    };
                    // `buttons` has to be the state right after this event: a
                    // release that reported its button as still held would leave
                    // it stuck down. Button events carry no mask, and the live
                    // state is the state now rather than when the event happened,
                    // so track it as events arrive.
                    let mut buttons = self.buttons.get();
                    if typ == SDL_EventType::MOUSE_BUTTON_DOWN {
                        buttons.insert(button);
                    } else {
                        buttons.remove(button);
                    }
                    self.buttons.set(buttons);
                    let message = host::MouseMessage {
                        x: event.x as u32,
                        y: event.y as u32,
                        button,
                        buttons,
                        time: None,
                    };
                    if typ == SDL_EventType::MOUSE_BUTTON_DOWN {
                        return Some(host::Message::MouseDown(message));
                    } else {
                        return Some(host::Message::MouseUp(message));
                    }
                }
                SDL_EventType::KEY_DOWN | SDL_EventType::KEY_UP => {
                    let key = key_from_sdl(&event.key)?;
                    if typ == SDL_EventType::KEY_DOWN {
                        return Some(host::Message::KeyDown(key));
                    } else {
                        return Some(host::Message::KeyUp(key));
                    }
                }
                SDL_EventType::QUIT => {
                    return Some(host::Message::Quit);
                }
                _ => {}
            }
            //log::warn!("todo: handle sdl event: {:#x?}", typ);
        }
        None
    }
}

impl MainThread {
    fn new(headless: bool) -> Self {
        unsafe {
            check(sdl::hints::SDL_SetHint(
                sdl::hints::SDL_HINT_NO_SIGNAL_HANDLERS,
                c"1".as_ptr(),
            ));
            // THESEUS_VSYNC=0: present without waiting for (or simulating, with the dummy
            // video driver) the display's refresh, e.g. to measure frame rates above 60.
            let vsync = if envvar::var("THESEUS_VSYNC").as_deref() == Ok("0") {
                c"0"
            } else {
                c"1"
            };
            check(sdl::hints::SDL_SetHint(
                sdl::hints::SDL_HINT_RENDER_VSYNC,
                vsync.as_ptr(),
            ));
            check(sdl::init::SDL_Init(if headless {
                sdl::init::SDL_INIT_EVENTS
            } else {
                sdl::init::SDL_INIT_VIDEO | sdl::init::SDL_INIT_AUDIO
            }));
            if !headless {
                let drv = sdl::video::SDL_GetCurrentVideoDriver();
                if !drv.is_null() {
                    if let Ok(name) = std::ffi::CStr::from_ptr(drv).to_str() {
                        if name.eq_ignore_ascii_case("dummy")
                            || name.eq_ignore_ascii_case("offscreen")
                        {
                            crate::refresh::note_dummy_video();
                        }
                    }
                }
            }
        }
        Self {
            headless,
            buttons: Default::default(),
        }
    }

    pub fn poll(&self) -> Option<host::Message> {
        show_new_ramp(RAMP_WAIT);
        let event = loop {
            let event = unsafe {
                let mut event = MaybeUninit::uninit();
                if !sdl::events::SDL_PollEvent(event.as_mut_ptr()) {
                    return None;
                };
                event.assume_init()
            };
            // A wake (Host::wake) is no input: on to what is queued behind it.
            if !is_wake(&event) {
                break event;
            }
        };
        let msg = self.msg_from_event(&event)?;
        Some(msg)
    }

    /// The next input, or None for a wake (Host::wake).
    pub fn wait(&self) -> Option<host::Message> {
        loop {
            // (With a ramp still to be shown, no longer than until its time.)
            let ramp = show_new_ramp(RAMP_WAIT);
            // Before each sleep: a wake's event may be lost (WOKEN).
            if WOKEN.swap(false, Ordering::SeqCst) {
                return None;
            }
            let event = unsafe {
                let mut event = MaybeUninit::uninit();
                if let Some(left) = ramp {
                    let ms = left.as_millis() as i32 + 1;
                    if !sdl::events::SDL_WaitEventTimeout(event.as_mut_ptr(), ms) {
                        continue;
                    }
                } else if !sdl::events::SDL_WaitEvent(event.as_mut_ptr()) {
                    panic!();
                };
                event.assume_init()
            };
            // The look at WOKEN above answers it; one already answered is nothing.
            if is_wake(&event) {
                continue;
            }
            if let Some(msg) = self.msg_from_event(&event) {
                return Some(msg);
            }
        }
    }
}

/// The gamma ramp in force (gamma.rs), looked up as a frame is shown.
static GAMMA: Mutex<Option<host::Lut>> = Mutex::new(None);

/// The program's last frame, for a ramp set while it draws nothing new. Neither pointer is ever
/// destroyed (`Surface`, `Window`), and only SDL's thread uses them.
struct Shown {
    renderer: *mut sdl::render::SDL_Renderer,
    texture: *mut sdl::render::SDL_Texture,
    /// When the program presented it.
    at: Instant,
    /// The ramp has changed since the window last showed it.
    old_ramp: bool,
}
unsafe impl Send for Shown {}
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// How long after a frame of the program's a new ramp waits for its next one, which shows it too.
/// Each present waits for the display's refresh, so showing the old frame again between two would
/// halve the frame rate of a program that fades with a ramp per frame. One that presents nothing
/// for this long has its ramps shown at once, as a display does.
const RAMP_WAIT: Duration = Duration::from_millis(100);

/// Show the last frame again if the ramp has changed and the program has presented nothing for
/// `wait`; else how long that still takes (None: nothing to show). On SDL's thread.
fn show_new_ramp(wait: Duration) -> Option<Duration> {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let frame = shown.as_mut().filter(|s| s.old_ramp)?;
    let left = wait.saturating_sub(frame.at.elapsed());
    if !left.is_zero() {
        return Some(left);
    }
    frame.old_ramp = false;
    unsafe { show(frame.renderer, frame.texture) };
    None
}

/// Draw `texture` as `renderer`'s next frame, through the gamma ramp if there is one, and show it.
unsafe fn show(renderer: *mut sdl::render::SDL_Renderer, texture: *mut sdl::render::SDL_Texture) {
    unsafe {
        // Ignore any alpha in the input when doing the final render copy.
        check(sdl::render::SDL_SetTextureBlendMode(
            texture,
            sdl::blendmode::SDL_BlendMode::NONE,
        ));
        check(sdl::render::SDL_RenderTexture(
            renderer,
            texture,
            std::ptr::null(),
            std::ptr::null(),
        ));
        let gamma = GAMMA.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(lut) = gamma {
            tone(renderer, &lut);
        }
        check(sdl::render::SDL_RenderPresent(renderer));
    }
}

/// `renderer`'s drawn frame through `lut`: SDL has no gamma ramp of its own (SDL 3 dropped
/// SDL_SetWindowGammaRamp), so its pixels are read back, looked up and drawn again.
unsafe fn tone(renderer: *mut sdl::render::SDL_Renderer, lut: &host::Lut) {
    unsafe {
        let frame = read_frame(renderer);
        if frame.is_null() {
            return;
        }
        lut.apply(std::slice::from_raw_parts_mut(
            (*frame).pixels as *mut u8,
            (*frame).pitch as usize * (*frame).h as usize,
        ));
        let texture = check_ptr(sdl::render::SDL_CreateTextureFromSurface(renderer, frame));
        sdl::surface::SDL_DestroySurface(frame);
        check(sdl::render::SDL_SetTextureBlendMode(
            texture,
            sdl::blendmode::SDL_BlendMode::NONE,
        ));
        check(sdl::render::SDL_RenderTexture(
            renderer,
            texture,
            std::ptr::null(),
            std::ptr::null(),
        ));
        sdl::render::SDL_DestroyTexture(texture);
    }
}

/// `renderer`'s frame as an RGBA surface, the caller's to destroy; null (logged) if it can't be
/// read.
unsafe fn read_frame(renderer: *mut sdl::render::SDL_Renderer) -> *mut sdl::surface::SDL_Surface {
    unsafe {
        let read = sdl::render::SDL_RenderReadPixels(renderer, std::ptr::null());
        let frame = if read.is_null() {
            read
        } else {
            sdl::surface::SDL_ConvertSurface(read, sdl::pixels::SDL_PIXELFORMAT_ABGR8888)
        };
        sdl::surface::SDL_DestroySurface(read); // (nothing for null)
        if frame.is_null() {
            let err = std::ffi::CStr::from_ptr(sdl::error::SDL_GetError()).to_string_lossy();
            log::warn!("the window's frame can't be read back (no gamma ramp on it): {err}");
        }
        frame
    }
}

pub struct Surface {
    /// null when running in headless mode
    texture: *mut sdl::render::SDL_Texture,
}

// SAFETY: `Surface` is only accessed while holding the subsystem mutex (`ddraw::API_LOCK` or
// `user32::STATE`); renderer operations are serialized through `user32`.
unsafe impl Send for Surface {}

impl Surface {
    /// As set_indexed (the web host's doesn't wait for the page: false when it's busy); here it is
    /// always taken.
    pub fn post_indexed(&mut self, pixels: &[u8], width: u32, palette: &[u8; 1024]) -> bool {
        self.set_indexed(pixels, width, palette);
        true
    }

    /// 8-bit pixels, `width` to a row, and their palette (256 entries of R, G, B and a flags
    /// byte), shown as RGBA (headless: not at all).
    pub fn set_indexed(&mut self, pixels: &[u8], width: u32, palette: &[u8; 1024]) {
        if self.texture.is_null() {
            return;
        }
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|&p| {
                let c = &palette[p as usize * 4..][..3];
                [c[0], c[1], c[2], 0xff]
            })
            .collect();
        self.set_pixels(&rgba, width * 4);
    }

    /// pixels are RGBA in memory
    pub fn set_pixels(&mut self, pixels: &[u8], stride: u32) {
        if self.texture.is_null() {
            return;
        }
        unsafe {
            check(sdl::render::SDL_UpdateTexture(
                self.texture,
                std::ptr::null(),
                pixels.as_ptr() as *const _,
                stride as i32,
            ));
        }
    }
}

pub struct Window {
    /// null when running in headless mode
    window: *mut sdl::video::SDL_Window,
    /// null when running in headless mode
    renderer: *mut sdl::render::SDL_Renderer,
}

// SAFETY: `Window` is owned inside `user32::STATE`'s mutex so all window/renderer calls are
// mutually excluded.
unsafe impl Send for Window {}

impl Window {
    pub fn create_surface(&mut self, width: u32, height: u32) -> Surface {
        if self.window.is_null() {
            return Surface {
                texture: std::ptr::null_mut(),
            };
        }
        unsafe {
            let texture = check_ptr(sdl::render::SDL_CreateTexture(
                self.renderer,
                // this means RGBA in memory order
                sdl::pixels::SDL_PIXELFORMAT_ABGR8888,
                sdl::render::SDL_TEXTUREACCESS_TARGET,
                width as i32,
                height as i32,
            ));
            Surface { texture }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.window.is_null() {
            return;
        }
        unsafe {
            check(sdl::video::SDL_SetWindowSize(
                self.window,
                width as i32,
                height as i32,
            ));
        }
    }

    pub fn render(&mut self, surface: &mut Surface) {
        if self.window.is_null() {
            return;
        }
        // (Before it is shown: a ramp another thread sets meanwhile is a new one.)
        *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shown {
            renderer: self.renderer,
            texture: surface.texture,
            at: Instant::now(),
            old_ramp: false,
        });
        unsafe {
            // For debugging, can verify that the flip covers the entire canvas by starting with red:
            // check(sdl::render::SDL_SetRenderDrawColor(
            //     self.renderer,
            //     255,
            //     0,
            //     0,
            //     255,
            // ));
            // check(sdl::render::SDL_RenderClear(self.renderer));

            show(self.renderer, surface.texture);
        }
    }
}

impl MainThread {
    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        if self.headless {
            return Window {
                window: std::ptr::null_mut(),
                renderer: std::ptr::null_mut(),
            };
        }
        unsafe {
            let window = sdl::video::SDL_CreateWindow(
                CString::new(title).unwrap().as_ptr(),
                width as i32,
                height as i32,
                sdl::video::SDL_WindowFlags::HIGH_PIXEL_DENSITY,
            );
            // The display's refresh rate, for pacing natively (refresh.rs).
            let mode =
                sdl::video::SDL_GetCurrentDisplayMode(sdl::video::SDL_GetDisplayForWindow(window));
            if !mode.is_null() {
                crate::refresh::note_display_hz((*mode).refresh_rate);
            }
            let renderer = sdl::render::SDL_CreateRenderer(window, std::ptr::null());
            check(sdl::render::SDL_RenderClear(renderer));
            check(sdl::render::SDL_SetDefaultTextureScaleMode(
                renderer,
                sdl::surface::SDL_ScaleMode::NEAREST,
            ));
            Window { window, renderer }
        }
    }
}

impl Host {
    #[allow(unused)] // todo
    pub fn print(&self, text: &[u8]) {
        use std::io::Write;
        std::io::stdout().write_all(text).unwrap();
    }
}

/// An audio output stream. Null when the host has no usable audio device, in which case
/// writes are discarded at the rate they would play (see `host::Drain`): a machine without
/// sound shouldn't stop a program from running.
pub struct AudioStream(
    *mut sdl::audio::SDL_AudioStream,
    std::sync::Mutex<host::Drain>,
);
unsafe impl Send for AudioStream {}

impl AudioStream {
    /// False when the host has no audio device.
    pub fn is_open(&self) -> bool {
        !self.0.is_null()
    }

    /// The stream's id in logs (its SDL stream's address).
    pub fn id(&self) -> u32 {
        self.0 as usize as u32
    }

    /// Whether the stream plays now (the web's may wait for a touch or be suspended).
    pub fn is_playing(&self) -> bool {
        self.is_open()
    }

    pub fn queued_bytes(&self) -> u32 {
        if self.0.is_null() {
            // Under the virtual clock time moves only when the program waits or reads a clock:
            // the play position is a clock too, read as one (winapi idle::clock_ns), so a
            // program spinning on it until a sound ends gets there (issue 964).
            if crate::vclock::on() {
                crate::vclock::advance(std::time::Duration::from_nanos(crate::vclock::QUERY_NS));
            }
            return self.1.lock().unwrap().queued(host::host().time());
        }
        unsafe { sdl::audio::SDL_GetAudioStreamQueued(self.0) as u32 }
    }

    pub fn put_data(&self, data: &[u8]) {
        if self.0.is_null() {
            self.1.lock().unwrap().put(host::host().time(), data.len());
            return;
        }
        unsafe {
            check(sdl::audio::SDL_PutAudioStreamData(
                self.0,
                data.as_ptr() as *const _,
                data.len() as i32,
            ))
        }
    }

    pub fn resume(&self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            check(sdl::audio::SDL_ResumeAudioStreamDevice(self.0));
        }
    }
}

impl Host {
    pub fn poll(&self) -> Option<host::Message> {
        if self.elsewhere() {
            return None;
        }
        self.main_thread.get().poll()
    }
    /// Blocks until there is host input (Some) or `wake` ends the wait (None).
    pub fn wait(&self) -> Option<host::Message> {
        if self.elsewhere() {
            // On another thread (headless or not): SDL's queue isn't this thread's to read, and
            // no host input ever comes here (see `poll`, `elsewhere`). A message that does nothing (no view scroll)
            // after a moment, so the caller looks at its own queue again (other threads' posts,
            // scripted input) rather than blocking for good (issue 962).
            // (A real sleep, also under the virtual clock: advancing it here would let a
            // thread in GetMessage push every thread's clock forward without bound.)
            std::thread::sleep(std::time::Duration::from_millis(10));
            return Some(host::Message::ViewScroll(0, 0));
        }
        self.main_thread.get().wait()
    }

    /// Ends the `wait` SDL's thread is in, or else its next one: that wait returns None, and
    /// `poll` skips the event. Any thread may call it (SDL_PushEvent and SDL_AddTimer are
    /// thread-safe), once SDL's thread has made the host.
    pub fn wake(&self) {
        // First: `wait` looks at this whatever becomes of the event.
        WOKEN.store(true, Ordering::SeqCst);
        if !push_wake() {
            // SAFETY: SDL's error string is valid until the next SDL call on this thread.
            let err = unsafe { std::ffi::CStr::from_ptr(sdl::error::SDL_GetError()) };
            log::warn!("wake: SDL_PushEvent: {}", err.to_string_lossy());
        }
        arm_repeat();
    }
    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        if self.headless_elsewhere() {
            return Window {
                window: std::ptr::null_mut(),
                renderer: std::ptr::null_mut(),
            };
        }
        self.main_thread.get().create_window(title, width, height)
    }

    /// The display's gamma ramp from now on (gamma.rs; None: levels shown as they are). The
    /// program's next frame has it. If none comes, the last one is shown again through it: at
    /// once if the program has been presenting nothing (`RAMP_WAIT`), else when it next reads its
    /// messages (`poll`, `wait`) after that time. From a thread other than SDL's it is always
    /// SDL's thread that shows it.
    pub fn set_gamma(&self, lut: Option<host::Lut>) {
        *GAMMA.lock().unwrap_or_else(PoisonError::into_inner) = lut;
        if let Some(shown) = &mut *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) {
            shown.old_ramp = true;
        }
        if self.main_thread.is_current() {
            show_new_ramp(RAMP_WAIT);
        }
    }

    /// The window's last frame as it stays if the program presents nothing more: its size and
    /// RGBA pixels (None: headless, or nothing shown yet). A new ramp is shown first, without the
    /// wait. For tests, on SDL's software renderer, which keeps a frame after presenting it.
    pub fn shown_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        self.main_thread.get();
        show_new_ramp(Duration::ZERO);
        self.window_pixels()
    }

    /// The pixels in the window now (`shown_pixels`, but no new ramp is shown for it).
    fn window_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        self.main_thread.get();
        let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let renderer = shown.as_ref()?.renderer;
        unsafe {
            let frame = read_frame(renderer);
            if frame.is_null() {
                return None;
            }
            let (w, h, pitch) = (
                (*frame).w as usize,
                (*frame).h as usize,
                (*frame).pitch as usize,
            );
            let bytes = std::slice::from_raw_parts((*frame).pixels as *const u8, pitch * h);
            let rgba = bytes
                .chunks(pitch)
                .flat_map(|row| &row[..w * 4])
                .copied()
                .collect();
            sdl::surface::SDL_DestroySurface(frame);
            Some((w as u32, h as u32, rgba))
        }
    }

    pub fn create_audio_stream(&self, spec: host::AudioSpec) -> AudioStream {
        // Under the virtual clock the stream drains by that clock, as a missing device's does:
        // a real device would drain by the wall clock, feeding it back into the program's timing
        // (and its thread would be lost in a fork, see winapi tfork.rs).
        if crate::vclock::on() {
            return AudioStream(
                std::ptr::null_mut(),
                std::sync::Mutex::new(host::Drain::new(spec)),
            );
        }
        unsafe {
            let stream = sdl::audio::SDL_OpenAudioDeviceStream(
                sdl::audio::SDL_AudioDeviceID::DEFAULT_PLAYBACK,
                &sdl::audio::SDL_AudioSpec {
                    freq: spec.sample_rate as i32,
                    channels: spec.channels as i32,
                    format: sdl::audio::SDL_AudioFormat::S16LE,
                },
                None,                 // no callback
                std::ptr::null_mut(), // no userdata
            );
            if stream.is_null() {
                let err = std::ffi::CStr::from_ptr(sdl::error::SDL_GetError());
                log::warn!("no audio output: {}", err.to_string_lossy());
            }
            AudioStream(stream, std::sync::Mutex::new(host::Drain::new(spec)))
        }
    }

    pub fn time(&self) -> u32 {
        if crate::vclock::on() {
            return (crate::vclock::now_ns() / 1_000_000) as u32;
        }
        unsafe { sdl::timer::SDL_GetTicks() as u32 }
    }

    /// Monotonic time in nanoseconds, real even under the virtual clock (crate::vclock).
    pub fn real_time_ns(&self) -> u64 {
        unsafe { sdl::timer::SDL_GetTicksNS() }
    }

    /// Monotonic time in nanoseconds (for rdtsc).
    pub fn time_ns(&self) -> u64 {
        if crate::vclock::on() {
            return crate::vclock::now_ns();
        }
        unsafe { sdl::timer::SDL_GetTicksNS() }
    }

    pub fn console_write(&self, text: &[u8]) {
        use std::io::Write;
        std::io::stdout().write_all(text).unwrap();
    }

    /// The guest memory in use: natively runtime logs it as it grows.
    pub fn guest_top(&self, _top: &'static std::sync::atomic::AtomicU32) {}

    /// The guest threads' latest calls (host::last_calls): only the page reads them.
    pub fn last_calls(&self, _addr: u32, _slots: u32) {}

    /// The last window messages delivered (host::last_messages): only the page reads them.
    pub fn last_messages(&self, _addr: u32, _slots: u32) {}

    /// The heartbeat count (host::heartbeat): only the page reads it.
    pub fn heartbeat_counter(&self, _count: &'static std::sync::atomic::AtomicU32) {}

    /// A named word for test harnesses on the page (see wasm.rs): none natively.
    pub fn word(&self, _name: &str, _word: &'static std::sync::atomic::AtomicU32) {}

    /// Runtime interrupts (see runtime::interrupt): store 0 to `*request` whenever the time in
    /// `*due` (this host's `time()` + 1, or 0 for none) is `grace_ms` past, from a thread of its
    /// own (under the virtual clock, by crate::vclock instead). The thread sleeps until then, or
    /// until `due` moves earlier (crate::set_ticker_due wakes it), and with nothing due until it
    /// is set: it used to look every millisecond, 1000 wakeups a second of an idle program.
    /// While an interrupt is overdue it asks again every millisecond, as before.
    pub fn start_ticker(
        &self,
        request: &'static std::sync::atomic::AtomicU32,
        due: &'static std::sync::atomic::AtomicU32,
        grace_ms: u32,
    ) {
        if crate::vclock::on() {
            return crate::vclock::add_ticker(request, due, grace_ms);
        }
        self.spawn_ticker(
            move || request.store(0, std::sync::atomic::Ordering::Relaxed),
            due,
            grace_ms,
        );
    }

    /// Runtime interrupts via a callback (signals per-thread attention words and legacy
    /// `MAX_DEPTH` together without depending on `runtime` in `host`).
    pub fn start_ticker_fn(
        &self,
        on_tick: fn(),
        due: &'static std::sync::atomic::AtomicU32,
        grace_ms: u32,
    ) {
        if crate::vclock::on() {
            return crate::vclock::add_ticker_fn(on_tick, due, grace_ms);
        }
        self.spawn_ticker(on_tick, due, grace_ms);
    }

    fn spawn_ticker(
        &self,
        fire: impl Fn() + Send + 'static,
        due: &'static std::sync::atomic::AtomicU32,
        grace_ms: u32,
    ) {
        use std::sync::atomic::Ordering::Relaxed;
        let ticker = move || loop {
            let d = due.load(Relaxed);
            let now = unsafe { sdl::timer::SDL_GetTicks() as u32 };
            let t = crate::refresh::now_ns();
            if d == 0 {
                // Nothing due: until something is (a long wait, looked at again once a second).
                crate::refresh::wait_word_until(due, 0, t + 1_000_000_000);
                continue;
            }
            let past = now.wrapping_sub(d.wrapping_sub(1)) as i32;
            if past >= grace_ms as i32 {
                fire();
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            // Until the due time plus the grace, or until `due` changes (moved earlier).
            let left_ms = (grace_ms as i32 - past) as u64;
            crate::refresh::wait_word_until(due, d, t + left_ms * 1_000_000);
        };
        if let Err(err) = std::thread::Builder::new()
            .name("ticker".into())
            .spawn(ticker)
        {
            log::warn!("no ticker thread: {err}");
        }
    }
}

#[cfg(test)]
#[path = "sdl_tests_headless.rs"]
mod tests_headless;

#[cfg(test)]
#[path = "sdl_tests_ticker.rs"]
mod tests_ticker;

#[cfg(test)]
#[path = "sdl_tests_elsewhere.rs"]
mod tests_elsewhere;

#[cfg(test)]
#[path = "sdl_tests_gamma.rs"]
mod tests_gamma;

#[cfg(test)]
#[path = "sdl_tests_gamma_wait.rs"]
mod tests_gamma_wait;

#[cfg(test)]
#[path = "sdl_tests_wake.rs"]
mod tests_wake;
