// provenance-default: wine-informed (dlls/win32u/rawinput.c, server/queue.c behaviour)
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
const ERROR_NOACCESS: u32 = 998;
/// sizeof(RAWINPUTDEVICE) (USHORT, USHORT, DWORD, HWND): 12, or 16 in a 64-bit program
/// (recorded: testdata/user32_64_input*.wine.txt).
fn device_size(long_mode: bool) -> u32 {
    if long_mode { 16 } else { 12 }
}

/// sizeof(RAWINPUTHEADER) (two DWORDs, HANDLE, WPARAM): 16, or 24 in a 64-bit program.
fn header_size(long_mode: bool) -> u32 {
    if long_mode { 24 } else { 16 }
}

/// A RAWINPUTHEADER in the program's layout.
fn header_bytes(long_mode: bool, kind: u32, size: u32, device: u32, wparam: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    if long_mode {
        out.extend_from_slice(&crate::guest::handle64(device).to_le_bytes());
        out.extend_from_slice(&u64::from(wparam).to_le_bytes());
    } else {
        out.extend_from_slice(&device.to_le_bytes());
        out.extend_from_slice(&wparam.to_le_bytes());
    }
    out
}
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
    /// The host pointer's latest absolute position (mouse_from_host).
    last_abs: Option<(i32, i32)>,
}

static RAW: Mutex<Raw> = Mutex::new(Raw {
    registered: Vec::new(),
    events: std::collections::VecDeque::new(),
    next_handle: 0,
    last_abs: None,
});

fn raw() -> std::sync::MutexGuard<'static, Raw> {
    RAW.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many WM_INPUT events are kept whose message is no longer queued (Wine keeps the data
/// of the message being processed; a program reads it while it handles that message). Events
/// whose WM_INPUT is still queued are always kept (prune), however many: GetRawInputData must
/// work on each when it's retrieved.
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
#[win32_derive::dllexport(nolock)]
pub fn RegisterRawInputDevices(
    ctx: &mut Context,
    pRawInputDevices: u32,
    uiNumDevices: u32,
    cbSize: u32,
) -> bool {
    let size = device_size(ctx.cpu.long_mode());
    if cbSize != size {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let mut devices = Vec::new();
    for i in 0..uiNumDevices {
        let at = pRawInputDevices.wrapping_add(i.wrapping_mul(size));
        let usage = ctx.memory.read::<u32>(at);
        let dev = Registered {
            page: usage as u16,
            usage: (usage >> 16) as u16,
            flags: ctx.memory.read::<u32>(at.wrapping_add(4)),
            // (hwndTarget is at 8 in both layouts; a window handle is its low 32 bits.)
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
#[win32_derive::dllexport(nolock)]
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
    // (The 32-bit layout only; a 64-bit program's size of 16 is refused.)
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "user32",
            "GetRegisteredRawInputDevices: a 64-bit program's list isn't given (error 87)"
        );
    }
    let Some(capacity) =
        asked.filter(|&n| cbSize == device_size(false) && !(pRawInputDevices != 0 && n == 0))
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
        let at = pRawInputDevices.wrapping_add((i as u32).wrapping_mul(device_size(false)));
        ctx.memory
            .write::<u32>(at, u32::from(d.page) | u32::from(d.usage) << 16);
        ctx.memory.write::<u32>(at.wrapping_add(4), d.flags);
        ctx.memory.write::<u32>(at.wrapping_add(8), d.target);
    }
    count
}

// Wine: dlls/win32u/rawinput.c NtUserGetRawInputData
#[win32_derive::dllexport(nolock)]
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
    let long_mode = ctx.cpu.long_mode();
    let head = header_size(long_mode);
    if cbSizeHeader != head || (uiCommand != RID_HEADER && uiCommand != RID_INPUT) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    let size = if uiCommand == RID_INPUT {
        event.data.len() as u32
    } else {
        0
    };
    if pData == 0 {
        ctx.memory.write::<u32>(pcbSize, head.wrapping_add(size));
        return 0;
    }
    if ctx.memory.read::<u32>(pcbSize) < head.wrapping_add(size) {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return u32::MAX;
    }
    let header = header_bytes(
        long_mode,
        event.kind,
        head.wrapping_add(event.data.len() as u32),
        event.device,
        event.wparam,
    );
    let body: &[u8] = if uiCommand == RID_INPUT {
        &event.data
    } else {
        &[]
    };
    for (i, b) in header.iter().chain(body).enumerate() {
        ctx.memory.write::<u8>(pData.wrapping_add(i as u32), *b);
    }
    head.wrapping_add(size)
}

/// sizeof(RAWINPUT): the header, then the largest of RAWMOUSE (24 bytes), RAWKEYBOARD and
/// RAWHID.
fn rawinput_size(long_mode: bool) -> u32 {
    header_size(long_mode).wrapping_add(24)
}

// Wine: dlls/win32u/rawinput.c NtUserGetRawInputBuffer and server/queue.c get_rawinput_buffer: a
// header size other than sizeof(RAWINPUTHEADER) or a NULL size is ERROR_INVALID_PARAMETER (-1).
// No buffer: *pcbSize is the first queued WM_INPUT's RAWINPUT size (0 for none), result 0.
// Otherwise the queued WM_INPUTs, oldest first, are removed into the buffer (each RAWINPUT
// DWORD-aligned on i386, 8-byte aligned in a 64-bit program) while they fit in *pcbSize rounded down to 4; the result is how many.
// One that doesn't fit stays; if it alone is as big as *pcbSize, the result is -1
// (ERROR_INSUFFICIENT_BUFFER) with *pcbSize its size. With none left, a buffer no bigger than
// sizeof(RAWINPUT) is ERROR_INSUFFICIENT_BUFFER too, and an empty queue sets *pcbSize to 0.
// Taking any sets GetMessageTime to the last one's time.
#[win32_derive::dllexport(nolock)]
pub fn GetRawInputBuffer(ctx: &mut Context, pData: u32, pcbSize: u32, cbSizeHeader: u32) -> u32 {
    let long_mode = ctx.cpu.long_mode();
    let head = header_size(long_mode);
    let align: u32 = if long_mode { 7 } else { 3 };
    if cbSizeHeader != head || pcbSize == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    let size_of = |handle: u32| {
        raw()
            .events
            .iter()
            .rev()
            .find(|e| e.handle == handle)
            .map(|e| e.clone())
    };
    if pData == 0 {
        let next = super::message::first_raw_input(ctx.thread_id)
            .and_then(size_of)
            .map_or(0, |e| head.wrapping_add(e.data.len() as u32));
        ctx.memory.write::<u32>(pcbSize, next);
        return 0;
    }
    let max = ctx.memory.read::<u32>(pcbSize);
    let buffer_size = max & !3;
    let (mut total, mut next) = (0u32, 0u32);
    let memory = &mut ctx.memory;
    let (count, time) = super::message::take_raw_inputs(ctx.thread_id, |handle| {
        // (A WM_INPUT whose event was forgotten has no data: an empty RAWINPUT.)
        let event = size_of(handle).unwrap_or(Event {
            handle,
            kind: 0,
            device: 0,
            wparam: 0,
            data: Vec::new(),
        });
        let size = head.saturating_add(event.data.len() as u32);
        if total.saturating_add(size) > buffer_size {
            next = size;
            return false;
        }
        let at = pData.wrapping_add(total);
        let header = header_bytes(long_mode, event.kind, size, event.device, event.wparam);
        if !crate::guest::write_bytes(memory, at, &header)
            || !crate::guest::write_bytes(memory, at.wrapping_add(head), &event.data)
        {
            crate::guest::bad_pointer("GetRawInputBuffer", at);
            return false;
        }
        total = total.saturating_add(size.saturating_add(align) & !align);
        true
    });
    if count != 0 {
        super::message::set_message_time(time);
    }
    let mut reply_size = max;
    if next == 0 {
        if count != 0 {
            next = rawinput_size(long_mode);
        } else {
            reply_size = 0;
        }
    }
    if next != 0 && max <= next {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        ctx.memory.write::<u32>(pcbSize, next);
        return u32::MAX;
    }
    ctx.memory.write::<u32>(pcbSize, reply_size);
    count
}

// Wine: dlls/user32/tests/input.c test_GetRawInputDeviceList (its checks). The list is the
// host's mouse and keyboard.
#[win32_derive::dllexport(nolock)]
pub fn GetRawInputDeviceList(
    ctx: &mut Context,
    pRawInputDeviceList: u32,
    puiNumDevices: u32,
    cbSize: u32,
) -> u32 {
    // RAWINPUTDEVICELIST: HANDLE hDevice, DWORD dwType.
    let long_mode = ctx.cpu.long_mode();
    let (size, type_at) = if long_mode { (16, 8) } else { (8, 4) };
    if cbSize != size {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    if puiNumDevices == 0 {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return u32::MAX;
    }
    let devices = [
        (MOUSE_DEVICE, RIM_TYPEMOUSE),
        (KEYBOARD_DEVICE, RIM_TYPEKEYBOARD),
    ];
    let count = devices.len() as u32;
    if pRawInputDeviceList == 0 {
        ctx.memory.write::<u32>(puiNumDevices, count);
        return 0;
    }
    if ctx.memory.read::<u32>(puiNumDevices) < count {
        ctx.memory.write::<u32>(puiNumDevices, count);
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return u32::MAX;
    }
    for (i, (device, kind)) in devices.iter().enumerate() {
        let at = pRawInputDeviceList.wrapping_add((i as u32).wrapping_mul(size));
        let handle = if long_mode {
            crate::guest::handle64(*device).to_le_bytes().to_vec()
        } else {
            device.to_le_bytes().to_vec()
        };
        if !crate::guest::write_user(&mut ctx.memory, at, &handle)
            || !crate::guest::write_user(
                &mut ctx.memory,
                at.wrapping_add(type_at),
                &kind.to_le_bytes(),
            )
        {
            crate::kernel32::set_last_error(ERROR_NOACCESS);
            return u32::MAX;
        }
    }
    count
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
    // Wine: either bit of RIDEV_NOLEGACY (0x30) counts.
    registration(usage).is_some_and(|d| d.flags & RIDEV_NOLEGACY != 0)
}

/// One input event's raw data (Wine: server/queue.c queue_mouse_message and
/// queue_keyboard_message build one per event, whatever legacy messages it makes).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum RawEvent {
    /// RAWMOUSE: usFlags (MOUSE_MOVE_RELATIVE 0, MOUSE_MOVE_ABSOLUTE 1), usButtonFlags,
    /// usButtonData, lLastX, lLastY, ulExtraInformation.
    Mouse {
        flags: u16,
        buttons: u16,
        data: u16,
        x: i32,
        y: i32,
        extra: u32,
    },
    /// RAWKEYBOARD: MakeCode, Flags (RI_KEY_BREAK 1, RI_KEY_E0 2), VKey, Message.
    Key {
        make: u16,
        flags: u16,
        vkey: u16,
        message: u32,
    },
}

/// RI_MOUSE_* button flags of a button going down or up (left, right, middle), and of the wheel.
pub(crate) fn button_flag(button: host::MouseButton, down: bool) -> u16 {
    use host::MouseButton as B;
    let base = if button == B::Left {
        0x0001
    } else if button == B::Right {
        0x0004
    } else if button == B::Middle {
        0x0010
    } else {
        return 0;
    };
    if down { base } else { base << 1 }
}
pub(crate) const RI_MOUSE_WHEEL: u16 = 0x0400;

/// A host mouse event's raw data, or None (none of the mouse's own: a still move). Its motion is
/// the device's: pointer-lock motion as it came, an absolute host position's distance from the
/// previous one (0 for the first, and after a rebase), never from user32's cursor, which
/// SetCursorPos warps (a program that re-centres the cursor would see its own warps as motion).
pub(crate) fn mouse_from_host(msg: &host::Message) -> Option<RawEvent> {
    let mut raw = raw();
    let (x, y, buttons, data) = match msg {
        host::Message::MouseMotion(dx, dy) => (*dx, *dy, 0, 0),
        host::Message::MouseMove(m) => {
            let at = (m.x as i32, m.y as i32);
            let (x, y) = raw.last_abs.map_or((0, 0), |(lx, ly)| {
                (at.0.wrapping_sub(lx), at.1.wrapping_sub(ly))
            });
            raw.last_abs = Some(at);
            (x, y, 0, 0)
        }
        host::Message::MouseDown(m) => (0, 0, button_flag(m.button, true), 0),
        host::Message::MouseUp(m) => (0, 0, button_flag(m.button, false), 0),
        host::Message::MouseWheel(delta) => (0, 0, RI_MOUSE_WHEEL, *delta as i16 as u16),
        _ => return None,
    };
    if (x, y, buttons) == (0, 0, 0) {
        return None;
    }
    Some(RawEvent::Mouse {
        flags: 0,
        buttons,
        data,
        x,
        y,
        extra: 0,
    })
}

/// Where the host pointer was is stale (host::Message::MouseRebase): its next position moves
/// nothing.
pub(crate) fn forget_position() {
    raw().last_abs = None;
}

/// A key's raw data from its legacy message (WM_KEYDOWN..WM_SYSKEYUP), wParam and lParam: the
/// legacy message's virtual key is already the generic one (VK_SHIFT, VK_CONTROL, VK_MENU), as
/// Wine's rawkeyboard_init makes RAWKEYBOARD's VKey, which also leaves RI_KEY_E0 off either
/// shift key.
// Wine: server/queue.c rawkeyboard_init
pub(crate) fn key_from_message(message: u32, vkey: u32, lp: u32) -> RawEvent {
    const VK_SHIFT: u32 = 0x10;
    let e0 = lp & (1 << 24) != 0 && vkey != VK_SHIFT;
    RawEvent::Key {
        make: ((lp >> 16) & 0xff) as u16,
        flags: u16::from(lp & (1 << 31) != 0) | u16::from(e0) << 1,
        vkey: vkey as u16,
        message,
    }
}

/// Note `event` for GetRawInputData and return its WM_INPUT (window, wParam, lParam), or None
/// when its device isn't registered. Wine: server/queue.c queue_rawinput_message (to the
/// registration's target, else the focus window, else `msg_hwnd`, the input's window here).
pub(crate) fn queue_event(msg_hwnd: u32, focus: u32, event: RawEvent) -> Option<(u32, u32, u32)> {
    let usage = match event {
        RawEvent::Mouse { .. } => USAGE_MOUSE,
        RawEvent::Key { .. } => USAGE_KEYBOARD,
    };
    // Every input event passes here: build nothing unless its device is registered.
    let reg = registration(usage)?;
    let mut d = Vec::with_capacity(24);
    let (kind, device) = match event {
        RawEvent::Mouse {
            flags,
            buttons,
            data,
            x,
            y,
            extra,
        } => {
            d.extend_from_slice(&flags.to_le_bytes());
            d.extend_from_slice(&0u16.to_le_bytes()); // (alignment of the button union)
            d.extend_from_slice(&buttons.to_le_bytes());
            d.extend_from_slice(&data.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes()); // ulRawButtons
            d.extend_from_slice(&x.to_le_bytes());
            d.extend_from_slice(&y.to_le_bytes());
            d.extend_from_slice(&extra.to_le_bytes());
            (RIM_TYPEMOUSE, MOUSE_DEVICE)
        }
        RawEvent::Key {
            make,
            flags,
            vkey,
            message,
        } => {
            d.extend_from_slice(&make.to_le_bytes());
            d.extend_from_slice(&flags.to_le_bytes());
            d.extend_from_slice(&0u16.to_le_bytes()); // Reserved
            d.extend_from_slice(&vkey.to_le_bytes());
            d.extend_from_slice(&message.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes()); // ExtraInformation
            (RIM_TYPEKEYBOARD, KEYBOARD_DEVICE)
        }
    };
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
    // RIM_INPUT (0): the program's one window has the input (no other application takes it).
    let wparam = 0;
    let mut raw = raw();
    raw.next_handle = raw.next_handle.wrapping_add(1).max(1);
    let handle = 0x0004_0000 | (raw.next_handle & 0xffff);
    raw.events.push_back(Event {
        handle,
        kind,
        device,
        wparam,
        data: d,
    });
    Some((hwnd, wparam, handle))
}

/// Past KEPT_EVENTS events, the oldest whose WM_INPUT is no longer queued go (`queued`: the
/// handles of the WM_INPUTs still in the queue, asked only then). Wine: server/queue.c frees a
/// raw input message's data with the message, once it's retrieved and done with.
pub(crate) fn prune(queued: impl FnOnce() -> std::collections::HashSet<u32>) {
    let mut raw = raw();
    let Some(mut excess) = raw.events.len().checked_sub(KEPT_EVENTS) else {
        return;
    };
    let queued = queued();
    raw.events.retain(|e| {
        if excess > 0 && !queued.contains(&e.handle) {
            excess = excess.saturating_sub(1);
            false
        } else {
            true
        }
    });
}

/// Forget the registrations (a test's fresh process state).
#[cfg(test)]
pub(crate) fn reset() {
    let mut raw = raw();
    raw.registered.clear();
    raw.events.clear();
    raw.last_abs = None;
}
