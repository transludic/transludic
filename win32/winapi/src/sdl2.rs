//! SDL2 (SDL2.dll, SDL264.dll) as builtins: the window, OpenGL context and input of an SDL2
//! game on top of winapi's own layers, so SDL2 games get what Win32 games get: user32's host
//! window and input (including THESEUS_INPUT scripts) and opengl32 (GL 1.x over GLES3 natively
//! and WebGL2 in the browser). Audio, joysticks and game controllers report none for now.
//! Structures follow SDL2's public headers (SDL_events.h, SDL_video.h, SDL_keycode.h).

#![allow(non_snake_case, unused_variables)]

use crate::Context;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

// Event types.
const SDL_QUIT: u32 = 0x100;
const SDL_KEYDOWN: u32 = 0x300;
const SDL_KEYUP: u32 = 0x301;
const SDL_TEXTINPUT: u32 = 0x303;
const SDL_MOUSEMOTION: u32 = 0x400;
const SDL_MOUSEBUTTONDOWN: u32 = 0x401;
const SDL_MOUSEBUTTONUP: u32 = 0x402;
const SDL_MOUSEWHEEL: u32 = 0x403;

// Window flags: an OpenGL window that is shown and has the input and mouse focus.
const WINDOW_FLAGS: u32 = 0x2 | 0x4 | 0x200 | 0x400;

const EVENT_SIZE: usize = 56;
type Event = [u8; EVENT_SIZE];

#[derive(Default)]
struct State {
    inited: u32,
    window: u32,
    width: i32,
    height: i32,
    relative: bool,
    text_input: bool,
    mouse: Option<(i32, i32)>,
    /// Shift, ctrl, alt as SDL_Keymod bits.
    keymod: u16,
    events: VecDeque<Event>,
    /// NUL-terminated strings handed to the program (names, error text), by content.
    strings: HashMap<String, u32>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut s = STATE.lock().unwrap();
    f(s.get_or_insert_with(Default::default))
}

/// A zeroed block of `size` bytes; 0 (NULL, as SDL_malloc's SDL_OutOfMemory) if the heap can't
/// give one (it panicked).
fn alloc(ctx: &mut Context, size: u32) -> u32 {
    let Some(addr) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size.max(1))
    else {
        log::warn!("SDL: out of memory for {size:#x} bytes");
        return 0;
    };
    // (The heap's block is guest memory: a range outside it is a heap bug.)
    if !crate::guest::fill(&mut ctx.memory, addr, size as usize, 0) {
        log::error!("SDL: block {addr:#x}+{size:#x} isn't guest memory");
        free(ctx, addr);
        return 0;
    }
    addr
}

fn free(ctx: &mut Context, addr: u32) {
    if addr != 0 {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, addr);
    }
}

/// A string that stays valid for the life of the program (SDL returns const char* names).
fn static_str(ctx: &mut Context, s: &str) -> u32 {
    if let Some(addr) = with(|st| st.strings.get(s).copied()) {
        return addr;
    }
    let addr = alloc(ctx, s.len() as u32 + 1);
    // (alloc's zeroed block holds the text and its nul; NULL when the heap is full.)
    if addr == 0 || !crate::guest::write_bytes(&mut ctx.memory, addr, s.as_bytes()) {
        return 0;
    }
    with(|st| st.strings.insert(s.to_string(), addr));
    addr
}

/// memmove: false (nothing copied) if either range isn't guest memory.
fn copy(ctx: &mut Context, dst: u32, src: u32, len: u32) -> bool {
    crate::guest::copy(&mut ctx.memory, dst, src, len as usize)
}

fn put32(e: &mut [u8], off: usize, v: u32) {
    e[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn event(ty: u32) -> Event {
    let mut e = [0; EVENT_SIZE];
    put32(&mut e, 0, ty);
    put32(&mut e, 4, host::host().time()); // timestamp, ms
    put32(&mut e, 8, 1); // windowID
    e
}

// ---- Keyboard: Windows virtual keys to SDL scancodes (USB HID usages) and keycodes.

/// The SDL scancode of a key message: its virtual key, with the scan code and extended bit
/// telling the left and right modifiers and the keypad's Enter apart.
fn sdl_scancode(vkey: u32, scancode: u32, extended: bool) -> u32 {
    match vkey {
        0x41..=0x5a => 4 + (vkey - 0x41),  // A-Z
        0x31..=0x39 => 30 + (vkey - 0x31), // 1-9
        0x30 => 39,
        0x0d if extended => 88, // keypad Enter
        0x0d => 40,
        0x1b => 41,
        0x08 => 42,
        0x09 => 43,
        0x20 => 44,
        0xbd => 45,                        // -
        0xbb => 46,                        // =
        0xdb => 47,                        // [
        0xdd => 48,                        // ]
        0xdc => 49,                        // backslash
        0xba => 51,                        // ;
        0xde => 52,                        // '
        0xc0 => 53,                        // `
        0xbc => 54,                        // ,
        0xbe => 55,                        // .
        0xbf => 56,                        // /
        0x14 => 57,                        // caps lock
        0x70..=0x7b => 58 + (vkey - 0x70), // F1-F12
        0x2c => 70,
        0x91 => 71,
        0x13 => 72,
        0x2d => 73,
        0x24 => 74,
        0x21 => 75,
        0x2e => 76,
        0x23 => 77,
        0x22 => 78,
        0x27 => 79,
        0x25 => 80,
        0x28 => 81,
        0x26 => 82,
        0x90 => 83,
        0x6f => 84,
        0x6a => 85,
        0x6d => 86,
        0x6b => 87,
        0x61..=0x69 => 89 + (vkey - 0x61), // keypad 1-9
        0x60 => 98,
        0x6e => 99,
        0x10 | 0xa0 | 0xa1 if scancode == 0x36 || vkey == 0xa1 => 229, // right shift
        0x10 | 0xa0 => 225,
        0x11 | 0xa2 | 0xa3 if extended || vkey == 0xa3 => 228, // right ctrl
        0x11 | 0xa2 => 224,
        0x12 | 0xa4 | 0xa5 if extended || vkey == 0xa5 => 230, // right alt
        0x12 | 0xa4 => 226,
        0x5b => 227,
        0x5c => 231,
        _ => 0,
    }
}

/// SDL_Keycode of an SDL scancode on a US layout: the character for keys that type one,
/// else the scancode with bit 30 set (SDL_SCANCODE_TO_KEYCODE).
fn sdl_keycode(sc: u32) -> u32 {
    const CHARS: &[u8] = b"\r\x1b\x08\t -=[]\\#;'`,./";
    match sc {
        4..=29 => b'a' as u32 + (sc - 4),
        30..=38 => b'1' as u32 + (sc - 30),
        39 => b'0' as u32,
        40..=56 => CHARS[(sc - 40) as usize] as u32,
        76 => 0x7f, // delete
        _ => sc | 1 << 30,
    }
}

fn key_name(key: u32) -> String {
    let sc = if key & 1 << 30 != 0 {
        key & !(1 << 30)
    } else {
        0
    };
    let named = match (key, sc) {
        (0x0d, _) => "Return",
        (0x1b, _) => "Escape",
        (0x08, _) => "Backspace",
        (0x09, _) => "Tab",
        (0x20, _) => "Space",
        (0x7f, _) => "Delete",
        (_, 57) => "CapsLock",
        (_, 70) => "PrintScreen",
        (_, 71) => "ScrollLock",
        (_, 72) => "Pause",
        (_, 73) => "Insert",
        (_, 74) => "Home",
        (_, 75) => "PageUp",
        (_, 77) => "End",
        (_, 78) => "PageDown",
        (_, 79) => "Right",
        (_, 80) => "Left",
        (_, 81) => "Down",
        (_, 82) => "Up",
        (_, 224) => "Left Ctrl",
        (_, 225) => "Left Shift",
        (_, 226) => "Left Alt",
        (_, 228) => "Right Ctrl",
        (_, 229) => "Right Shift",
        (_, 230) => "Right Alt",
        _ => "",
    };
    if !named.is_empty() {
        return named.into();
    }
    match sc {
        58..=69 => format!("F{}", sc - 57),
        89..=97 => format!("Keypad {}", sc - 88),
        98 => "Keypad 0".into(),
        0 => char::from_u32(key)
            .filter(|c| c.is_ascii_graphic())
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn keymod_bit(sc: u32) -> u16 {
    match sc {
        225 => 0x1,   // KMOD_LSHIFT
        229 => 0x2,   // KMOD_RSHIFT
        224 => 0x40,  // KMOD_LCTRL
        228 => 0x80,  // KMOD_RCTRL
        226 => 0x100, // KMOD_LALT
        230 => 0x200, // KMOD_RALT
        _ => 0,
    }
}

/// Turn the window messages user32 has queued into SDL events.
fn pump(ctx: &mut Context) {
    while let Some((message, wparam, lparam)) = crate::user32::take_input_message(ctx) {
        with(|st| translate(st, message, wparam, lparam));
    }
}

fn translate(st: &mut State, message: u32, wparam: u32, lparam: u32) {
    let x = lparam as u16 as i16 as i32;
    let y = (lparam >> 16) as u16 as i16 as i32;
    match message {
        // WM_KEYDOWN, WM_SYSKEYDOWN, WM_KEYUP, WM_SYSKEYUP
        0x100 | 0x104 | 0x101 | 0x105 => {
            let down = message == 0x100 || message == 0x104;
            let sc = sdl_scancode(wparam, lparam >> 16 & 0xff, lparam & 1 << 24 != 0);
            if sc == 0 {
                return;
            }
            if down {
                st.keymod |= keymod_bit(sc);
            } else {
                st.keymod &= !keymod_bit(sc);
            }
            let mut e = event(if down { SDL_KEYDOWN } else { SDL_KEYUP });
            e[12] = down as u8; // state
            e[13] = (down && lparam & 1 << 30 != 0) as u8; // repeat
            put32(&mut e, 16, sc);
            put32(&mut e, 20, sdl_keycode(sc));
            e[24..26].copy_from_slice(&st.keymod.to_le_bytes());
            st.events.push_back(e);
            if down && st.text_input {
                if let Some(ch) = crate::user32::char_for_key(wparam as u8) {
                    if (0x20..0x7f).contains(&ch) {
                        let mut t = event(SDL_TEXTINPUT);
                        t[12] = ch;
                        st.events.push_back(t);
                    }
                }
            }
        }
        // WM_MOUSEMOVE
        0x200 => {
            let (lx, ly) = st.mouse.unwrap_or((x, y));
            st.mouse = Some((x, y));
            let mut e = event(SDL_MOUSEMOTION);
            put32(&mut e, 16, sdl_button_mask(wparam));
            put32(&mut e, 20, x as u32);
            put32(&mut e, 24, y as u32);
            put32(&mut e, 28, (x - lx) as u32);
            put32(&mut e, 32, (y - ly) as u32);
            st.events.push_back(e);
        }
        // WM_[LRM]BUTTON(DOWN|UP)
        0x201 | 0x202 | 0x204 | 0x205 | 0x207 | 0x208 => {
            let down = matches!(message, 0x201 | 0x204 | 0x207);
            let button = match message {
                0x201 | 0x202 => 1, // SDL_BUTTON_LEFT
                0x207 | 0x208 => 2, // SDL_BUTTON_MIDDLE
                _ => 3,             // SDL_BUTTON_RIGHT
            };
            let mut e = event(if down {
                SDL_MOUSEBUTTONDOWN
            } else {
                SDL_MOUSEBUTTONUP
            });
            e[16] = button;
            e[17] = down as u8;
            e[18] = 1; // clicks
            put32(&mut e, 20, x as u32);
            put32(&mut e, 24, y as u32);
            st.events.push_back(e);
        }
        // WM_MOUSEWHEEL: notches of 120 in the high word.
        0x20a => {
            let delta = (wparam >> 16) as u16 as i16 as i32 / 120;
            let mut e = event(SDL_MOUSEWHEEL);
            // SDL_MouseWheelEvent: x at 16, y at 20, direction at 24, preciseX (float) at 28,
            // preciseY at 32. A vertical wheel moves y and preciseY only.
            put32(&mut e, 20, delta as u32);
            e[32..36].copy_from_slice(&(delta as f32).to_le_bytes()); // preciseY
            st.events.push_back(e);
        }
        // WM_QUIT, WM_CLOSE
        0x12 | 0x10 => st.events.push_back(event(SDL_QUIT)),
        _ => {}
    }
}

/// The buttons held, from a mouse message's MK_* bits (wparam) to SDL's button mask:
/// MK_LBUTTON (1) is SDL_BUTTON_LMASK (1), MK_MBUTTON (0x10) SDL_BUTTON_MMASK (2), MK_RBUTTON (2)
/// SDL_BUTTON_RMASK (4), MK_XBUTTON1/2 (0x20/0x40) SDL_BUTTON_X1MASK/X2MASK (8/16).
/// MK_SHIFT and MK_CONTROL aren't buttons.
fn sdl_button_mask(wparam: u32) -> u32 {
    [(0x01, 1), (0x10, 2), (0x02, 4), (0x20, 8), (0x40, 16)]
        .iter()
        .filter(|&&(mk, _)| wparam & mk != 0)
        .map(|&(_, sdl)| sdl)
        .sum()
}

fn event_type(e: &Event) -> u32 {
    u32::from_le_bytes(e[0..4].try_into().unwrap())
}

// ---- Initialization and errors.

#[win32_derive::dllexport]
pub fn SDL_Init(_ctx: &mut Context, flags: u32) -> i32 {
    with(|st| st.inited |= flags);
    0
}

#[win32_derive::dllexport]
pub fn SDL_WasInit(_ctx: &mut Context, flags: u32) -> u32 {
    with(|st| {
        if flags == 0 {
            st.inited
        } else {
            st.inited & flags
        }
    })
}

#[win32_derive::dllexport]
pub fn SDL_QuitSubSystem(_ctx: &mut Context, flags: u32) {
    with(|st| st.inited &= !flags);
}

#[win32_derive::dllexport]
pub fn SDL_Quit(_ctx: &mut Context) {
    with(|st| st.inited = 0);
}

#[win32_derive::dllexport]
pub fn SDL_SetMainReady(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn SDL_GetError(ctx: &mut Context) -> u32 {
    static_str(ctx, "")
}

#[win32_derive::dllexport]
pub fn SDL_GetVersion(ctx: &mut Context, ver: u32) {
    // SDL_version {major, minor, patch}: the 2.x API this module follows.
    ctx.memory[ver..][..3].copy_from_slice(&[2, 30, 0]);
}

#[win32_derive::dllexport]
pub fn SDL_ShowSimpleMessageBox(
    ctx: &mut Context,
    flags: u32,
    title: u32,
    message: u32,
    window: u32,
) -> i32 {
    let (t, m) = (ctx.memory.read_str(title), ctx.memory.read_str(message));
    log::error!("SDL_ShowSimpleMessageBox: {t}: {m}");
    0
}

// ---- CPU features (what cpuid reports to translated code).

#[win32_derive::dllexport]
pub fn SDL_HasMMX(_ctx: &mut Context) -> u32 {
    1
}
#[win32_derive::dllexport]
pub fn SDL_HasSSE(_ctx: &mut Context) -> u32 {
    1
}
#[win32_derive::dllexport]
pub fn SDL_HasSSE2(_ctx: &mut Context) -> u32 {
    1
}
#[win32_derive::dllexport]
pub fn SDL_HasRDTSC(_ctx: &mut Context) -> u32 {
    1
}
#[win32_derive::dllexport]
pub fn SDL_Has3DNow(_ctx: &mut Context) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_HasAltiVec(_ctx: &mut Context) -> u32 {
    0
}

// ---- Video: one window, the host window.

#[win32_derive::dllexport]
pub fn SDL_GetCurrentVideoDriver(ctx: &mut Context) -> u32 {
    static_str(ctx, "theseus")
}

/// SDL_DisplayMode {format, w, h, refresh_rate, driverdata}: the mode of the window's display.
fn write_mode(ctx: &mut Context, mode: u32) {
    let (w, h) = with(|st| (st.width, st.height));
    let (w, h) = if w > 0 { (w, h) } else { (1024, 768) };
    ctx.memory.write::<u32>(mode, 0x1616_1804); // SDL_PIXELFORMAT_RGB888
    ctx.memory.write::<i32>(mode + 4, w);
    ctx.memory.write::<i32>(mode + 8, h);
    ctx.memory.write::<i32>(mode + 12, 60);
}

#[win32_derive::dllexport]
pub fn SDL_GetDesktopDisplayMode(ctx: &mut Context, displayIndex: i32, mode: u32) -> i32 {
    write_mode(ctx, mode);
    0
}

#[win32_derive::dllexport]
pub fn SDL_GetNumDisplayModes(_ctx: &mut Context, displayIndex: i32) -> i32 {
    1
}

#[win32_derive::dllexport]
pub fn SDL_GetDisplayMode(ctx: &mut Context, displayIndex: i32, modeIndex: i32, mode: u32) -> i32 {
    write_mode(ctx, mode);
    0
}

#[win32_derive::dllexport]
pub fn SDL_GetWindowDisplayMode(ctx: &mut Context, window: u32, mode: u32) -> i32 {
    write_mode(ctx, mode);
    0
}

#[win32_derive::dllexport]
pub fn SDL_SetWindowDisplayMode(_ctx: &mut Context, window: u32, mode: u32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn SDL_GetWindowDisplayIndex(_ctx: &mut Context, window: u32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn SDL_CreateWindow(
    ctx: &mut Context,
    title: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    flags: u32,
) -> u32 {
    let title = ctx.memory.read_str(title);
    let window = with(|st| st.window);
    if window == 0 {
        crate::user32::create_host_window(&title, w.max(1) as u32, h.max(1) as u32);
    }
    // SDL_Window is opaque: any distinct pointer will do.
    let window = if window != 0 { window } else { alloc(ctx, 16) };
    with(|st| {
        st.window = window;
        st.width = w;
        st.height = h;
    });
    window
}

#[win32_derive::dllexport]
pub fn SDL_DestroyWindow(_ctx: &mut Context, window: u32) {
    // The host window stays: a game recreating its window (vid_restart) gets it back.
}

#[win32_derive::dllexport]
pub fn SDL_GetWindowFlags(_ctx: &mut Context, window: u32) -> u32 {
    WINDOW_FLAGS
}

#[win32_derive::dllexport]
pub fn SDL_GetWindowPosition(ctx: &mut Context, window: u32, x: u32, y: u32) {
    for p in [x, y] {
        if p != 0 {
            ctx.memory.write::<i32>(p, 0);
        }
    }
}

#[win32_derive::dllexport]
pub fn SDL_SetWindowFullscreen(_ctx: &mut Context, window: u32, flags: u32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn SDL_MinimizeWindow(_ctx: &mut Context, window: u32) {}

#[win32_derive::dllexport]
pub fn SDL_SetWindowGrab(_ctx: &mut Context, window: u32, grabbed: u32) {}

#[win32_derive::dllexport]
pub fn SDL_SetWindowIcon(_ctx: &mut Context, window: u32, icon: u32) {}

/// Hardware gamma isn't available: games then adjust their textures instead.
#[win32_derive::dllexport]
pub fn SDL_SetWindowGammaRamp(_ctx: &mut Context, window: u32, r: u32, g: u32, b: u32) -> i32 {
    -1
}

#[win32_derive::dllexport]
pub fn SDL_SetWindowBrightness(_ctx: &mut Context, window: u32, brightness: f32) -> i32 {
    -1
}

/// Surfaces only serve window icons here: an opaque block.
#[win32_derive::dllexport]
pub fn SDL_CreateRGBSurfaceFrom(
    ctx: &mut Context,
    pixels: u32,
    width: i32,
    height: i32,
    depth: i32,
    pitch: i32,
    Rmask: u32,
    Gmask: u32,
    Bmask: u32,
    Amask: u32,
) -> u32 {
    alloc(ctx, 96)
}

#[win32_derive::dllexport]
pub fn SDL_FreeSurface(ctx: &mut Context, surface: u32) {
    free(ctx, surface);
}

// ---- OpenGL: opengl32's context, presented in the host window.

/// SDL_GL_CONTEXT_MAJOR_VERSION, _MINOR_VERSION, _FLAGS, _PROFILE_MASK as the program set them:
/// they pick opengl32's GL 1.x context or the 4.6 core profile (opengl32_core).
static GL_CONTEXT_ATTRS: Mutex<[i32; 4]> = Mutex::new([2, 1, 0, 0]);

fn gl_context_attr(attr: u32) -> Option<usize> {
    match attr {
        17 => Some(0),
        18 => Some(1),
        20 => Some(2),
        21 => Some(3),
        _ => None,
    }
}

#[win32_derive::dllexport]
pub fn SDL_GL_SetAttribute(_ctx: &mut Context, attr: u32, value: i32) -> i32 {
    if let Some(i) = gl_context_attr(attr) {
        GL_CONTEXT_ATTRS.lock().unwrap()[i] = value;
    }
    0
}

#[win32_derive::dllexport]
pub fn SDL_GL_ResetAttributes(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn SDL_GL_GetAttribute(ctx: &mut Context, attr: u32, value: u32) -> i32 {
    // SDL_GLattr: RED/GREEN/BLUE/ALPHA_SIZE 0-3, BUFFER_SIZE 4, DOUBLEBUFFER 5, DEPTH_SIZE 6,
    // STENCIL_SIZE 7; the rest (accumulation, stereo, multisampling, profile) are 0.
    let v = match attr {
        a if gl_context_attr(a).is_some() => {
            GL_CONTEXT_ATTRS.lock().unwrap()[gl_context_attr(a).unwrap()]
        }
        0..=3 => 8,
        4 => 32,
        5 => 1,
        6 => 24,
        7 => 8,
        _ => 0,
    };
    ctx.memory.write::<i32>(value, v);
    0
}

// Wine: none (SDL2 isn't a Wine DLL). SDL_GL_CreateContext as SDL2's documentation gives it:
// a context for the window, made current; no Win32 DC is involved.
// provenance: clean (SDL2 API documentation, SDL_GL_CreateContext)
#[win32_derive::dllexport]
pub fn SDL_GL_CreateContext(ctx: &mut Context, window: u32) -> u32 {
    let [major, minor, ..] = *GL_CONTEXT_ATTRS.lock().unwrap();
    let hglrc = crate::opengl32_core::create_context(ctx, None, major as u32, minor as u32);
    // SDL makes the new context current.
    crate::opengl32_core::make_current(hglrc);
    hglrc
}

#[win32_derive::dllexport]
pub fn SDL_GL_MakeCurrent(_ctx: &mut Context, window: u32, context: u32) -> i32 {
    crate::opengl32_core::make_current(context);
    0
}

// Wine: none (SDL2 isn't a Wine DLL). SDL_GL_DeleteContext as SDL2's documentation gives it:
// the context is deleted (the WGL backend's wglDeleteContext).
// provenance: clean (SDL2 API documentation, SDL_GL_DeleteContext)
#[win32_derive::dllexport]
pub fn SDL_GL_DeleteContext(ctx: &mut Context, context: u32) {
    if context != 0 {
        crate::opengl32::wglDeleteContext(ctx, context);
    }
}

#[win32_derive::dllexport]
pub fn SDL_GL_SetSwapInterval(_ctx: &mut Context, interval: i32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn SDL_GL_SwapWindow(ctx: &mut Context, window: u32) {
    crate::opengl32::swap_buffers(ctx);
}

/// opengl32's entry points by name (the program's layout lists them: `dynamic opengl32`).
#[win32_derive::dllexport]
pub fn SDL_GL_GetProcAddress(ctx: &mut Context, proc: u32) -> u32 {
    let name = ctx.memory.read_str(proc);
    // The core profile's entry points first (layouts with `dynamic opengl32_core`).
    let addr = Some(crate::opengl32_core::get_proc_address(&name))
        .filter(|&a| a != 0)
        .or_else(|| crate::kernel32::lookup_export("opengl32", &name))
        .unwrap_or(0);
    if addr == 0 {
        log::info!("SDL_GL_GetProcAddress({name}): not available");
    }
    addr
}

#[win32_derive::dllexport]
pub fn SDL_GL_ExtensionSupported(ctx: &mut Context, extension: u32) -> u32 {
    // opengl32's GL 1.x context reports no extensions; the core profile its list.
    if crate::opengl32_core::active() {
        let name = ctx.memory.read_str(extension);
        return crate::opengl32_core::has_extension(&name) as u32;
    }
    0
}

// ---- Events.

#[win32_derive::dllexport]
pub fn SDL_PumpEvents(ctx: &mut Context) {
    pump(ctx);
}

#[win32_derive::dllexport]
pub fn SDL_PollEvent(ctx: &mut Context, event: u32) -> i32 {
    pump(ctx);
    let e = with(|st| {
        if event == 0 {
            st.events.front().copied()
        } else {
            st.events.pop_front()
        }
    });
    let Some(e) = e else { return 0 };
    if event != 0 {
        ctx.memory[event..][..EVENT_SIZE].copy_from_slice(&e);
    }
    1
}

/// SDL_PeepEvents: add (0), peek at (1) or get (2) up to `numevents` events of types
/// minType..=maxType.
#[win32_derive::dllexport]
pub fn SDL_PeepEvents(
    ctx: &mut Context,
    events: u32,
    numevents: i32,
    action: u32,
    minType: u32,
    maxType: u32,
) -> i32 {
    if action == 0 {
        for i in 0..numevents.max(0) as u32 {
            let mut e = [0; EVENT_SIZE];
            e.copy_from_slice(&ctx.memory[events + i * EVENT_SIZE as u32..][..EVENT_SIZE]);
            with(|st| st.events.push_back(e));
        }
        return numevents;
    }
    let found: Vec<Event> = with(|st| {
        let mut found = vec![];
        let mut i = 0;
        while i < st.events.len() && (found.len() as i32) < numevents.max(0) {
            if (minType..=maxType).contains(&event_type(&st.events[i])) {
                found.push(if action == 2 {
                    st.events.remove(i).unwrap()
                } else {
                    i += 1;
                    st.events[i - 1]
                });
            } else {
                i += 1;
            }
        }
        found
    });
    if events != 0 {
        for (i, e) in found.iter().enumerate() {
            ctx.memory[events + (i * EVENT_SIZE) as u32..][..EVENT_SIZE].copy_from_slice(e);
        }
    }
    found.len() as i32
}

// ---- Keyboard and mouse.

#[win32_derive::dllexport]
pub fn SDL_StartTextInput(_ctx: &mut Context) {
    with(|st| st.text_input = true);
}

#[win32_derive::dllexport]
pub fn SDL_StopTextInput(_ctx: &mut Context) {
    with(|st| st.text_input = false);
}

#[win32_derive::dllexport]
pub fn SDL_GetKeyName(ctx: &mut Context, key: u32) -> u32 {
    static_str(ctx, &key_name(key))
}

#[win32_derive::dllexport]
pub fn SDL_GetScancodeName(ctx: &mut Context, scancode: u32) -> u32 {
    static_str(ctx, &key_name(sdl_keycode(scancode)))
}

#[win32_derive::dllexport]
pub fn SDL_ShowCursor(_ctx: &mut Context, toggle: i32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn SDL_SetRelativeMouseMode(_ctx: &mut Context, enabled: u32) -> i32 {
    with(|st| st.relative = enabled != 0);
    0
}

#[win32_derive::dllexport]
pub fn SDL_WarpMouseInWindow(_ctx: &mut Context, window: u32, x: i32, y: i32) {}

#[win32_derive::dllexport]
pub fn SDL_GetClipboardText(ctx: &mut Context) -> u32 {
    alloc(ctx, 1)
}

// ---- Joysticks and game controllers: none.

#[win32_derive::dllexport]
pub fn SDL_NumJoysticks(_ctx: &mut Context) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_IsGameController(_ctx: &mut Context, index: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickEventState(_ctx: &mut Context, state: i32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_GameControllerEventState(_ctx: &mut Context, state: i32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickOpen(_ctx: &mut Context, index: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickClose(_ctx: &mut Context, joystick: u32) {}
#[win32_derive::dllexport]
pub fn SDL_JoystickNameForIndex(_ctx: &mut Context, index: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickNumAxes(_ctx: &mut Context, joystick: u32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickNumBalls(_ctx: &mut Context, joystick: u32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickNumButtons(_ctx: &mut Context, joystick: u32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickNumHats(_ctx: &mut Context, joystick: u32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickGetAxis(_ctx: &mut Context, joystick: u32, axis: i32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickGetBall(_ctx: &mut Context, joystick: u32, ball: i32, dx: u32, dy: u32) -> i32 {
    -1
}
#[win32_derive::dllexport]
pub fn SDL_JoystickGetButton(_ctx: &mut Context, joystick: u32, button: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickGetHat(_ctx: &mut Context, joystick: u32, hat: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_JoystickUpdate(_ctx: &mut Context) {}
#[win32_derive::dllexport]
pub fn SDL_GameControllerOpen(_ctx: &mut Context, index: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_GameControllerClose(_ctx: &mut Context, controller: u32) {}
#[win32_derive::dllexport]
pub fn SDL_GameControllerGetAxis(_ctx: &mut Context, controller: u32, axis: i32) -> i32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_GameControllerGetButton(_ctx: &mut Context, controller: u32, button: i32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_GameControllerUpdate(_ctx: &mut Context) {}

// ---- Audio: no device yet (games run with their sound off, e.g. s_initsound 0).

#[win32_derive::dllexport]
pub fn SDL_GetCurrentAudioDriver(_ctx: &mut Context) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_OpenAudioDevice(
    ctx: &mut Context,
    device: u32,
    iscapture: i32,
    desired: u32,
    obtained: u32,
    allowed_changes: i32,
) -> u32 {
    log::warn!("SDL_OpenAudioDevice: no audio");
    0
}
#[win32_derive::dllexport]
pub fn SDL_CloseAudioDevice(_ctx: &mut Context, dev: u32) {}
#[win32_derive::dllexport]
pub fn SDL_PauseAudioDevice(_ctx: &mut Context, dev: u32, pause_on: i32) {}
#[win32_derive::dllexport]
pub fn SDL_LockAudioDevice(_ctx: &mut Context, dev: u32) {}
#[win32_derive::dllexport]
pub fn SDL_UnlockAudioDevice(_ctx: &mut Context, dev: u32) {}
#[win32_derive::dllexport]
pub fn SDL_GetQueuedAudioSize(_ctx: &mut Context, dev: u32) -> u32 {
    0
}
#[win32_derive::dllexport]
pub fn SDL_ClearQueuedAudio(_ctx: &mut Context, dev: u32) {}
#[win32_derive::dllexport]
pub fn SDL_DequeueAudio(_ctx: &mut Context, dev: u32, data: u32, len: u32) -> u32 {
    0
}

// ---- Shared objects: the program's translated modules (LoadLibrary/GetProcAddress).

#[win32_derive::dllexport]
pub fn SDL_LoadObject(ctx: &mut Context, sofile: u32) -> u32 {
    crate::kernel32::LoadLibraryA(ctx, crate::Ptr::new(sofile))
}

#[win32_derive::dllexport]
pub fn SDL_LoadFunction(ctx: &mut Context, handle: u32, name: u32) -> u32 {
    crate::kernel32::GetProcAddress(ctx, handle, crate::Ptr::new(name))
}

#[win32_derive::dllexport]
pub fn SDL_UnloadObject(_ctx: &mut Context, handle: u32) {}

// ---- Memory and strings (SDL's stdlib).

#[win32_derive::dllexport]
pub fn SDL_calloc(ctx: &mut Context, nmemb: u32, size: u32) -> u32 {
    alloc(ctx, nmemb.saturating_mul(size))
}

#[win32_derive::dllexport]
pub fn SDL_free(ctx: &mut Context, mem: u32) {
    free(ctx, mem);
}

// Wine: none (SDL2 isn't a Wine DLL). SDL2's SDL_memcpy (src/stdlib/SDL_string.c; SDL's
// source isn't checked out here) is the C library's memcpy, which faults on a range outside
// the memory: here nothing is copied (guest::bad_pointer logs it).
#[win32_derive::dllexport]
pub fn SDL_memcpy(ctx: &mut Context, dst: u32, src: u32, len: u32) -> u32 {
    if !copy(ctx, dst, src, len) {
        crate::guest::bad_pointer("SDL_memcpy", dst);
    }
    dst
}

// Wine: none (SDL2 isn't a Wine DLL). SDL2's SDL_memset (src/stdlib/SDL_string.c, not
// checked out here) is the C library's memset (as SDL_memcpy: nothing written on a bad range).
#[win32_derive::dllexport]
pub fn SDL_memset(ctx: &mut Context, dst: u32, c: i32, len: u32) -> u32 {
    if !crate::guest::fill(&mut ctx.memory, dst, len as usize, c as u8) {
        crate::guest::bad_pointer("SDL_memset", dst);
    }
    dst
}

#[win32_derive::dllexport]
pub fn SDL_strlen(ctx: &mut Context, s: u32) -> u32 {
    ctx.memory[s..].iter().position(|&b| b == 0).unwrap_or(0) as u32
}

#[win32_derive::dllexport]
pub fn SDL_wcslen(ctx: &mut Context, s: u32) -> u32 {
    // wchar_t is 16 bits on Windows.
    (0..)
        .find(|&i| ctx.memory.read::<u16>(s + 2 * i) == 0)
        .unwrap()
}

/// SDL_iconv_string between the encodings games use: UTF-8/ASCII and UTF-16LE/UCS-2 (SDL2main
/// converts the wide command line with it). The result ends in a 4-byte terminator, as SDL's.
// Wine: none (SDL2 isn't a Wine DLL); SDL2's src/stdlib/SDL_iconv.c SDL_iconv_string (not
// checked out here)
#[win32_derive::dllexport]
pub fn SDL_iconv_string(
    ctx: &mut Context,
    tocode: u32,
    fromcode: u32,
    inbuf: u32,
    inbytesleft: u32,
) -> u32 {
    let wide = |code: &str| {
        let c = code.to_ascii_uppercase();
        c.starts_with("UTF-16") || c.starts_with("UCS-2") || c == "WCHAR_T"
    };
    let (to, from) = (ctx.memory.read_str(tocode), ctx.memory.read_str(fromcode));
    // SDL: src/stdlib/SDL_iconv.c SDL_iconv_string reads the input with SDL_iconv, which
    // faults on a range outside the memory: here NULL (its result for a failed conversion).
    let Some(input) =
        crate::guest::user_bytes(&ctx.memory, inbuf, inbytesleft as usize).map(|b| b.to_vec())
    else {
        crate::guest::bad_pointer("SDL_iconv_string", inbuf);
        return 0;
    };
    let text: String = if wide(&from) {
        let units: Vec<u16> = input
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&input).into_owned()
    };
    let text = text.trim_end_matches('\0');
    let bytes: Vec<u8> = if wide(&to) {
        text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    } else {
        text.as_bytes().to_vec()
    };
    let out = alloc(ctx, bytes.len() as u32 + 4);
    // (alloc's zeroed block ends in the terminator; NULL when the heap is full, as SDL's.)
    if out == 0 || !crate::guest::write_bytes(&mut ctx.memory, out, &bytes) {
        return 0;
    }
    out
}

#[cfg(test)]
mod tests {
    /// MK_* bits map to SDL's button mask bits, not copied through.
    #[test]
    fn mouse_button_mask() {
        assert_eq!(super::sdl_button_mask(0x01), 1); // left
        assert_eq!(super::sdl_button_mask(0x10), 2); // middle
        assert_eq!(super::sdl_button_mask(0x02), 4); // right
        assert_eq!(super::sdl_button_mask(0x20 | 0x40), 8 | 16); // X1, X2
        assert_eq!(super::sdl_button_mask(0x01 | 0x02 | 0x04 | 0x08), 1 | 4); // shift/ctrl dropped
    }
}
