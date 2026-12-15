//! Raw input: RegisterRawInputDevices, GetRegisteredRawInputDevices, GetRawInputData and the
//! WM_INPUT messages for the mouse and the keyboard. Written in this project's structure from
//! Wine's behaviour (dlls/win32u/rawinput.c NtUserRegisterRawInputDevices,
//! NtUserGetRegisteredRawInputDevices, NtUserGetRawInputData; server/queue.c
//! queue_rawinput_message), wine-informed.
//!
//! The host's mouse and keyboard are one device each (MOUSE_DEVICE, KEYBOARD_DEVICE); a
//! registration for them gets a WM_INPUT before each legacy message (none with
//! RIDEV_NOLEGACY), its lParam a handle GetRawInputData reads the event through. Other usages
//! (HID gamepads, joysticks) are registered and listed but have no devices, so they get no
//! messages.

use super::*;
use runtime::Context;
use std::sync::Mutex;

pub(crate) const WM_INPUT: u32 = 0x00ff;
const WM_INPUT_DEVICE_CHANGE: u32 = 0x00fe;
const GIDC_ARRIVAL: u32 = 1;
const RIDEV_REMOVE: u32 = 0x0000_0001;
const RIDEV_NOLEGACY: u32 = 0x0000_0030;
const RIDEV_INPUTSINK: u32 = 0x0000_0100;
const RIDEV_DEVNOTIFY: u32 = 0x0000_2000;
const RIM_TYPEMOUSE: u32 = 0;
const RIM_TYPEKEYBOARD: u32 = 1;
const RID_HEADER: u32 = 0x1000_0005;
const RID_INPUT: u32 = 0x1000_0003;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
/// sizeof(RAWINPUTDEVICE) (USHORT, USHORT, DWORD, HWND) and sizeof(RAWINPUTHEADER), 32-bit
/// (Wine: include/winuser.h; its input.c passes sizeof(rid) and expects TRUE).
const DEVICE_SIZE: u32 = 12;
const HEADER_SIZE: u32 = 16;
const PAGE_GENERIC: u16 = 1;
const USAGE_MOUSE: u16 = 2;
const USAGE_KEYBOARD: u16 = 6;
/// The device handles (GetRawInputData's hDevice, WM_INPUT_DEVICE_CHANGE's lParam).
pub(crate) const MOUSE_DEVICE: u32 = 0x0001_0002;
pub(crate) const KEYBOARD_DEVICE: u32 = 0x0001_0006;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Registered {
    page: u16,
    usage: u16,
    flags: u32,
    target: u32,
}

/// One WM_INPUT's event: GetRawInputData's RAWINPUT after the header.
#[derive(Clone)]
struct Event {
    handle: u32,
    kind: u32,
    device: u32,
    wparam: u32,
    data: Vec<u8>,
}

struct Raw {
    /// Sorted by usage page, then usage (Wine: register_rawinput_device).
    registered: Vec<Registered>,
    /// Recent WM_INPUT events, oldest first.
    events: std::collections::VecDeque<Event>,
    next_handle: u32,
}

static RAW: Mutex<Raw> = Mutex::new(Raw {
    registered: Vec::new(),
    events: std::collections::VecDeque::new(),
    next_handle: 0,
});

fn raw() -> std::sync::MutexGuard<'static, Raw> {
    RAW.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many WM_INPUT events GetRawInputData can still read (Wine keeps only the message being
/// processed; a program reads it while it handles that message).
const KEPT_EVENTS: usize = 256;

/// Wine: register_rawinput_device (insert or replace in usage order; RIDEV_REMOVE drops it).
fn register(list: &mut Vec<Registered>, dev: Registered) {
    let key = |d: &Registered| (d.page, d.usage);
    let at = list.partition_point(|d| key(d) < key(&dev));
    let same = list.get(at).is_some_and(|d| key(d) == key(&dev));
    if dev.flags & RIDEV_REMOVE != 0 {
        if same {
            list.remove(at);
        }
    } else if same {
        if let Some(d) = list.get_mut(at) {
            *d = dev;
        }
    } else {
        list.insert(at, dev);
    }
}

/// Wine: post_device_notifications: GIDC_ARRIVAL for each present device of the usage.
fn notify_devices(dev: &Registered, out: &mut Vec<(u32, u32)>) {
    let device = match (dev.page, dev.usage) {
        (PAGE_GENERIC, USAGE_MOUSE) => MOUSE_DEVICE,
        (PAGE_GENERIC, USAGE_KEYBOARD) => KEYBOARD_DEVICE,
        _ => return,
    };
    out.push((dev.target, device));
}

// Wine: dlls/win32u/rawinput.c NtUserRegisterRawInputDevices
#[win32_derive::dllexport]
pub fn RegisterRawInputDevices(
    ctx: &mut Context,
    pRawInputDevices: u32,
    uiNumDevices: u32,
    cbSize: u32,
) -> bool {
    if cbSize != DEVICE_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let mut devices = Vec::new();
    for i in 0..uiNumDevices {
        let at = pRawInputDevices.wrapping_add(i.wrapping_mul(DEVICE_SIZE));
        let usage = ctx.memory.read::<u32>(at);
        let dev = Registered {
            page: usage as u16,
            usage: (usage >> 16) as u16,
            flags: ctx.memory.read::<u32>(at.wrapping_add(4)),
            target: ctx.memory.read::<u32>(at.wrapping_add(8)),
        };
        if (dev.flags & RIDEV_INPUTSINK != 0 && dev.target == 0)
            || (dev.flags & RIDEV_REMOVE != 0 && dev.target != 0)
        {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        if dev.flags & !(RIDEV_REMOVE | RIDEV_NOLEGACY | RIDEV_INPUTSINK | RIDEV_DEVNOTIFY) != 0 {
            crate::faked::faked!(
                "user32",
                "RegisterRawInputDevices: flags other than REMOVE, NOLEGACY, INPUTSINK and DEVNOTIFY are ignored"
            );
        }
        devices.push(dev);
    }
    let mut notify = Vec::new();
    {
        let mut raw = raw();
        for dev in devices {
            if dev.flags & RIDEV_REMOVE == 0 && dev.flags & RIDEV_DEVNOTIFY != 0 && dev.target != 0
            {
                notify_devices(&dev, &mut notify);
            }
            register(&mut raw.registered, dev);
        }
    }
    for (target, device) in notify {
        super::message::post_message(
            HWND::from_raw(target),
            WM_INPUT_DEVICE_CHANGE,
            GIDC_ARRIVAL,
            device,
        );
    }
    true
}

// Wine: dlls/win32u/rawinput.c NtUserGetRegisteredRawInputDevices
#[win32_derive::dllexport]
pub fn GetRegisteredRawInputDevices(
    ctx: &mut Context,
    pRawInputDevices: u32,
    puiNumDevices: u32,
    cbSize: u32,
) -> u32 {
    let asked = if puiNumDevices == 0 {
        None
    } else {
        Some(ctx.memory.read::<u32>(puiNumDevices))
    };
    let Some(capacity) =
        asked.filter(|&n| cbSize == DEVICE_SIZE && !(pRawInputDevices != 0 && n == 0))
    else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    };
    let list = raw().registered.clone();
    let count = list.len() as u32;
    ctx.memory.write::<u32>(puiNumDevices, count);
    if pRawInputDevices == 0 {
        return 0;
    }
    if capacity < count {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return u32::MAX;
    }
    for (i, d) in list.iter().enumerate() {
        let at = pRawInputDevices.wrapping_add((i as u32).wrapping_mul(DEVICE_SIZE));
        ctx.memory
            .write::<u32>(at, u32::from(d.page) | u32::from(d.usage) << 16);
        ctx.memory.write::<u32>(at.wrapping_add(4), d.flags);
        ctx.memory.write::<u32>(at.wrapping_add(8), d.target);
        ctx.memory.write::<u32>(at.wrapping_add(12), 0);
    }
    count
}

// Wine: dlls/win32u/rawinput.c NtUserGetRawInputData
#[win32_derive::dllexport]
pub fn GetRawInputData(
    ctx: &mut Context,
    hRawInput: u32,
    uiCommand: u32,
    pData: u32,
    pcbSize: u32,
    cbSizeHeader: u32,
) -> u32 {
    let event = raw()
        .events
        .iter()
        .rev()
        .find(|e| e.handle == hRawInput && hRawInput != 0)
        .cloned();
    let Some(event) = event else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return u32::MAX;
    };
    if cbSizeHeader != HEADER_SIZE || (uiCommand != RID_HEADER && uiCommand != RID_INPUT) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    let size = if uiCommand == RID_INPUT {
        event.data.len() as u32
    } else {
        0
    };
    if pData == 0 {
        ctx.memory
            .write::<u32>(pcbSize, HEADER_SIZE.wrapping_add(size));
        return 0;
    }
    if ctx.memory.read::<u32>(pcbSize) < HEADER_SIZE.wrapping_add(size) {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return u32::MAX;
    }
    let header = [
        event.kind,
        HEADER_SIZE.wrapping_add(event.data.len() as u32),
        event.device,
        event.wparam,
    ];
    ctx.memory.write::<[u32; 4]>(pData, header);
    if uiCommand == RID_HEADER {
        return HEADER_SIZE;
    }
    for (i, b) in event.data.iter().enumerate() {
        ctx.memory
            .write::<u8>(pData.wrapping_add(HEADER_SIZE.wrapping_add(i as u32)), *b);
    }
    HEADER_SIZE.wrapping_add(size)
}

/// The registration of the host's mouse or keyboard, if any.
fn registration(usage: u16) -> Option<Registered> {
    raw()
        .registered
        .iter()
        .find(|d| d.page == PAGE_GENERIC && d.usage == usage)
        .copied()
}

/// The legacy message `message` is dropped: its device is registered with RIDEV_NOLEGACY
/// (Wine: server/queue.c queue_mouse_message, queue_keyboard_message).
pub(crate) fn no_legacy(message: u32) -> bool {
    let usage = match message {
        0x0200..=0x020e => USAGE_MOUSE,    // WM_MOUSEFIRST..WM_MOUSELAST
        0x0100..=0x0109 => USAGE_KEYBOARD, // WM_KEYFIRST..WM_KEYLAST
        _ => return false,
    };
    registration(usage).is_some_and(|d| d.flags & RIDEV_NOLEGACY == RIDEV_NOLEGACY)
}

/// The WM_INPUT (window, wParam, lParam) to queue before legacy message `message` (`motion`: the mouse's own movement,
/// device units), or None when its device isn't registered. Wine: server/queue.c
/// queue_rawinput_message (to the registration's target, else the focus window; RIM_INPUTSINK
/// when that isn't the foreground thread's).
pub(crate) fn for_message(
    msg_hwnd: u32,
    message: u32,
    msg_wparam: u32,
    lp: u32,
    motion: (i32, i32),
    wheel: i32,
) -> Option<(u32, u32, u32)> {
    const WM_MOUSEWHEEL: u32 = 0x020a;
    // Every input event passes here: build nothing unless its device is registered.
    let usage = match message {
        0x0100..=0x0109 => USAGE_KEYBOARD,
        0x0200..=0x020e => USAGE_MOUSE,
        _ => return None,
    };
    let reg = registration(usage)?;
    let (kind, device, data) = match message {
        0x0100..=0x0109 => {
            // RAWKEYBOARD: MakeCode, Flags (RI_KEY_BREAK 1, RI_KEY_E0 2), Reserved, VKey,
            // Message, ExtraInformation.
            let flags = u16::from(lp & (1 << 31) != 0) | u16::from(lp & (1 << 24) != 0) << 1;
            let mut d = Vec::with_capacity(16);
            d.extend_from_slice(&(((lp >> 16) & 0xff) as u16).to_le_bytes());
            d.extend_from_slice(&flags.to_le_bytes());
            d.extend_from_slice(&0u16.to_le_bytes());
            d.extend_from_slice(&(msg_wparam as u16).to_le_bytes());
            d.extend_from_slice(&message.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes());
            (RIM_TYPEKEYBOARD, KEYBOARD_DEVICE, d)
        }
        0x0200..=0x020e => {
            // RAWMOUSE: usFlags (MOUSE_MOVE_RELATIVE 0), usButtonFlags, usButtonData,
            // ulRawButtons, lLastX, lLastY, ulExtraInformation.
            let (buttons, button_data): (u16, u16) = match message {
                0x0201 => (0x0001, 0), // WM_LBUTTONDOWN: RI_MOUSE_LEFT_BUTTON_DOWN
                0x0202 => (0x0002, 0),
                0x0204 => (0x0004, 0), // RIGHT
                0x0205 => (0x0008, 0),
                0x0207 => (0x0010, 0), // MIDDLE
                0x0208 => (0x0020, 0),
                WM_MOUSEWHEEL => (0x0400, wheel as i16 as u16), // RI_MOUSE_WHEEL
                0x0200 => (0, 0),
                _ => return None, // (double clicks: a WM_INPUT went with the button down)
            };
            if message == 0x0200 && motion == (0, 0) {
                return None;
            }
            let (dx, dy) = if message == 0x0200 { motion } else { (0, 0) };
            let mut d = Vec::with_capacity(24);
            d.extend_from_slice(&0u16.to_le_bytes());
            d.extend_from_slice(&0u16.to_le_bytes()); // (alignment of the button union)
            d.extend_from_slice(&buttons.to_le_bytes());
            d.extend_from_slice(&button_data.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes());
            d.extend_from_slice(&dx.to_le_bytes());
            d.extend_from_slice(&dy.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes());
            (RIM_TYPEMOUSE, MOUSE_DEVICE, d)
        }
        _ => return None,
    };
    let focus = super::wnd::focus_window();
    let hwnd = if reg.target != 0 {
        reg.target
    } else if focus != 0 {
        focus
    } else {
        msg_hwnd
    };
    if hwnd == 0 {
        return None;
    }
    // RIM_INPUT (0) while the program is in front (its one window has the input); a sink's
    // target that isn't is RIM_INPUTSINK (1).
    let wparam = u32::from(reg.target != 0 && focus == 0 && reg.flags & RIDEV_INPUTSINK != 0);
    let mut raw = raw();
    raw.next_handle = raw.next_handle.wrapping_add(1).max(1);
    let handle = 0x0004_0000 | (raw.next_handle & 0xffff);
    raw.events.push_back(Event {
        handle,
        kind,
        device,
        wparam,
        data,
    });
    while raw.events.len() > KEPT_EVENTS {
        raw.events.pop_front();
    }
    Some((hwnd, wparam, handle))
}

/// Forget the registrations (a test's fresh process state).
#[cfg(test)]
pub(crate) fn reset() {
    let mut raw = raw();
    raw.registered.clear();
    raw.events.clear();
}
