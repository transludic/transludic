// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// objects' key and mouse object tables, input_guid's GUIDs and constants, and the
// object_table_like_wine test carry data from Wine (dlls/dinput/keyboard.c, mouse.c,
// include/dinput.h; LGPL-2.1-or-later); the rest is Apache-2.0.
//! DirectInput keyboard and mouse.
//!
//! Device state comes from the shared input state in user32, which the host
//! message pump keeps up to date; see user32::input.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::{collections::HashMap, sync::Mutex};

use runtime::Context;

use crate::{ddraw::GUID, kernel32, locked_state::LockedState, user32};

pub(crate) const GUID_SysMouse: GUID = GUID((
    0x6F1D2B60,
    0xD5A0,
    0x11CF,
    [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
));

pub(crate) const GUID_SysKeyboard: GUID = GUID((
    0x6F1D2B61,
    0xD5A0,
    0x11CF,
    [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
));

const DI_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;

/// QueryInterface for an interface whose vtable is longer than this object's (`longer`, names
/// without IID_): refused with E_NOINTERFACE and *ppv cleared, logged as a refused interface
/// (Windows has them; a program asking falls back to the older interface). None for any other.
fn refuse_longer_iface(
    ctx: &mut Context,
    iface: &str,
    riid: u32,
    ppv: u32,
    longer: &[&str],
) -> Option<u32> {
    if riid == 0 {
        return None;
    }
    let g = ctx.memory.read::<[u8; 16]>(riid);
    let name = crate::faked::guid_name(&g)?;
    if !longer.contains(&name.strip_prefix("IID_").unwrap_or(name)) {
        return None;
    }
    crate::faked::qi_refused(&ctx.memory, "dinput", iface, riid);
    if ppv != 0 {
        ctx.memory.write::<u32>(ppv, 0);
    }
    Some(E_NOINTERFACE)
}
/// S_FALSE: the call changed nothing (a repeat Acquire). Wine: include/dinput.h.
const DI_NOEFFECT: u32 = 1;
/// More events were buffered than the app's buffer could hold.
const DI_BUFFEROVERFLOW: u32 = 1;
/// DirectInput reports plain win32 error codes as HRESULTs, which is what
/// MAKE_HRESULT with FACILITY_WIN32 comes out as.
const fn make_dierror(win32_code: u32) -> u32 {
    (1 << 31) | (7 << 16) | win32_code
}

/// REGDB_E_CLASSNOTREG, which is in a different facility to the rest.
pub(crate) const DIERR_DEVICENOTREG: u32 = 0x80040154;
const DIERR_NOTACQUIRED: u32 = make_dierror(0x0c); // ERROR_INVALID_ACCESS
const DIERR_INVALIDPARAM: u32 = make_dierror(0x57); // ERROR_INVALID_PARAMETER
const E_POINTER: u32 = 0x80004003;

/// One buffered event, as GetDeviceData reports it.
#[repr(C)]
#[derive(Debug, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct DIDEVICEOBJECTDATA {
    pub dwOfs: u32,
    pub dwData: u32,
    pub dwTimeStamp: u32,
    pub dwSequence: u32,
}

/// sizeof(DIMOUSESTATE): three i32 axes then four button bytes.
const DIMOUSESTATE_SIZE: usize = 16;
/// sizeof(DIMOUSESTATE2): the same with eight buttons (DirectInput 7 and 8).
const DIMOUSESTATE2_SIZE: usize = 20;

/// DIGDD_PEEK: leave the returned events in the buffer.
const DIGDD_PEEK: u32 = 0x00000001;

/// DirectInput property GUIDs are really small integers cast to a GUID pointer
/// (see MAKEDIPROP), so a property is identified by the pointer value itself.
const DIPROP_BUFFERSIZE: u32 = 1;
/// Offset of DIPROPDWORD::dwData, past the DIPROPHEADER.
const DIPROPDWORD_DWDATA: u32 = 16;
/// DIPROP_KEYNAME: a key's name (DIPROPSTRING: the header, then WCHAR wsz[MAX_PATH]).
const DIPROP_KEYNAME: u32 = 20;
/// DIPROP_APPDATA: the value GetDeviceData returns with an object's events (DIPROPPOINTER).
const DIPROP_APPDATA: u32 = 22;
/// DIPROP_SCANCODE: a key's scan code (DIPROPDWORD).
const DIPROP_SCANCODE: u32 = 21;
/// DIPROPHEADER::dwObj and dwHow, and the dwHow values that select one key.
const DIPROPHEADER_DWOBJ: u32 = 8;
const DIPROPHEADER_DWHOW: u32 = 12;
const DIPH_BYOFFSET: u32 = 1;
const DIPH_BYID: u32 = 2;
const DIPH_BYUSAGE: u32 = 3;
const DIERR_ACQUIRED: u32 = make_dierror(0xaa); // ERROR_BUSY
const DIERR_OBJECTNOTFOUND: u32 = make_dierror(0x02); // ERROR_FILE_NOT_FOUND
const DIERR_UNSUPPORTED: u32 = 0x80004001; // E_NOTIMPL

/// The name Windows gives a key (GetKeyNameText for the US layout, which DirectInput's
/// DIPROP_KEYNAME reports), by DIK code: the key's scan code, 0x80 set for extended keys.
/// Games show it in key bindings and prompts (Hitman: Blood Money's on-screen key hints).
fn key_name(dik: u8) -> Option<&'static str> {
    const PLAIN: [&str; 0x59] = [
        "",
        "Esc",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        "0",
        "-",
        "=",
        "Backspace",
        "Tab",
        "Q",
        "W",
        "E",
        "R",
        "T",
        "Y",
        "U",
        "I",
        "O",
        "P",
        "[",
        "]",
        "Enter",
        "Ctrl",
        "A",
        "S",
        "D",
        "F",
        "G",
        "H",
        "J",
        "K",
        "L",
        ";",
        "'",
        "`",
        "Shift",
        "\\",
        "Z",
        "X",
        "C",
        "V",
        "B",
        "N",
        "M",
        ",",
        ".",
        "/",
        "Right Shift",
        "Num *",
        "Alt",
        "Space",
        "Caps Lock",
        "F1",
        "F2",
        "F3",
        "F4",
        "F5",
        "F6",
        "F7",
        "F8",
        "F9",
        "F10",
        "Num Lock",
        "Scroll Lock",
        "Num 7",
        "Num 8",
        "Num 9",
        "Num -",
        "Num 4",
        "Num 5",
        "Num 6",
        "Num +",
        "Num 1",
        "Num 2",
        "Num 3",
        "Num 0",
        "Num Del",
        "",
        "",
        "\\",
        "F11",
        "F12",
    ];
    let name = match dik {
        0..=0x58 => PLAIN[dik as usize],
        0x9c => "Num Enter",
        0x9d => "Right Ctrl",
        0xb5 => "Num /",
        0xb7 => "Prnt Scrn",
        0xb8 => "Right Alt",
        0xc5 => "Pause",
        0xc7 => "Home",
        0xc8 => "Up",
        0xc9 => "Page Up",
        0xcb => "Left",
        0xcd => "Right",
        0xcf => "End",
        0xd0 => "Down",
        0xd1 => "Page Down",
        0xd2 => "Insert",
        0xd3 => "Delete",
        0xdb => "Left Windows",
        0xdc => "Right Windows",
        0xdd => "Application",
        _ => "",
    };
    (!name.is_empty()).then_some(name)
}

/// Which physical device a created IDirectInputDevice stands for.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DeviceKind {
    Keyboard,
    Mouse,
}

/// A parsed DIOBJECTDATAFORMAT entry from IDirectInputDevice::SetDataFormat.
#[derive(Debug, Clone)]
pub struct DataFormatObj {
    pub guid: Option<[u8; 16]>,
    pub ofs: usize,
    pub ty: u32,
    /// Default-layout byte offset of the device object matched by SetDataFormat (DIK scan code for
    /// keyboard; 0/4/8 for mouse axes, 12..=16 for mouse buttons), or None if optional & unmatched.
    pub matched_ofs: Option<u32>,
    /// What GetDeviceData reports as this object's uAppData: DIPROP_APPDATA's value, all ones
    /// until the program sets one.
    pub app_data: u64,
}

fn guid_bytes(g: &GUID) -> [u8; 16] {
    let (d1, d2, d3, d4) = g.0;
    let [a0, a1, a2, a3] = d1.to_le_bytes();
    let [b0, b1] = d2.to_le_bytes();
    let [c0, c1] = d3.to_le_bytes();
    let [e0, e1, e2, e3, e4, e5, e6, e7] = d4;
    [
        a0, a1, a2, a3, b0, b1, c0, c1, e0, e1, e2, e3, e4, e5, e6, e7,
    ]
}

/// Map a default-layout buffered event offset (DIK scan code for keyboard; DIMOUSESTATE byte
/// offset for mouse) to its `dwOfs` in a custom `DIDATAFORMAT`, or `None` if absent.
// Wine: dlls/dinput/device.c queue_event / dinput_device_init_user_format
fn map_event_ofs(fmt: &DataFormat, default_ofs: u32) -> Option<u32> {
    fmt.objs
        .iter()
        .find(|o| o.matched_ofs == Some(default_ofs))
        .and_then(|o| u32::try_from(o.ofs).ok())
}

/// Lock-free filter caches mirrored from `STATE.devices` on every `Acquire`, `Unacquire`,
/// `Release`, and `SetDataFormat` so `user32::input` (which holds `user32::STATE`, rank 35) can
/// query `event_mapped` without acquiring `dinput::STATE` (rank 34, preventing 35 -> 34 inversion).
static KBD_EVENTS_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static MOUSE_EVENTS_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static KBD_MAPPED_MASK: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(u64::MAX),
    std::sync::atomic::AtomicU64::new(u64::MAX),
    std::sync::atomic::AtomicU64::new(u64::MAX),
    std::sync::atomic::AtomicU64::new(u64::MAX),
];
static MOUSE_MAPPED_MASK: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(u32::MAX);

fn sync_event_masks(state: &State) {
    let mut any_kbd = false;
    let mut kbd_unfiltered = false;
    let mut kbd_mask = [0u64; 4];
    let mut any_mouse = false;
    let mut mouse_unfiltered = false;
    let mut mouse_mask = 0u32;

    for d in state.devices.values() {
        if !d.acquired {
            continue;
        }
        match d.kind {
            DeviceKind::Keyboard => {
                any_kbd = true;
                match &d.data_format {
                    None => kbd_unfiltered = true,
                    Some(fmt) => {
                        for obj in &fmt.objs {
                            if let Some(ofs) = obj.matched_ofs
                                && ofs < 256
                                && let Some(word) = kbd_mask.get_mut((ofs >> 6) as usize)
                            {
                                *word |= 1u64.wrapping_shl(ofs & 63);
                            }
                        }
                    }
                }
            }
            DeviceKind::Mouse => {
                any_mouse = true;
                match &d.data_format {
                    None => mouse_unfiltered = true,
                    Some(fmt) => {
                        for obj in &fmt.objs {
                            if let Some(ofs) = obj.matched_ofs
                                && ofs < 32
                            {
                                mouse_mask |= 1u32.wrapping_shl(ofs);
                            }
                        }
                    }
                }
            }
        }
    }

    let kbd_open = !any_kbd || kbd_unfiltered;
    if kbd_open {
        kbd_mask = [u64::MAX; 4];
    }
    for (dst, &bits) in KBD_MAPPED_MASK.iter().zip(kbd_mask.iter()) {
        dst.store(bits, std::sync::atomic::Ordering::Release);
    }
    KBD_EVENTS_OPEN.store(kbd_open, std::sync::atomic::Ordering::Release);

    let mouse_open = !any_mouse || mouse_unfiltered;
    if mouse_open {
        mouse_mask = u32::MAX;
    }
    MOUSE_MAPPED_MASK.store(mouse_mask, std::sync::atomic::Ordering::Release);
    MOUSE_EVENTS_OPEN.store(mouse_open, std::sync::atomic::Ordering::Release);
}

/// Whether buffered event `default_ofs` is mapped by at least one acquired device of this kind
/// (or no device of this kind is currently acquired). Mirrors Wine's `queue_event` dropping
/// unmapped objects before they consume buffer slots. Lock-free so `user32::input` can call it
/// while holding `user32::STATE` (rank 35) without inverting against `dinput::STATE` (rank 34).
// Wine: dlls/dinput/device.c queue_event
pub fn event_mapped(keyboard: bool, default_ofs: u32) -> bool {
    if keyboard {
        if KBD_EVENTS_OPEN.load(std::sync::atomic::Ordering::Acquire) {
            return true;
        }
        if default_ofs >= 256 {
            return false;
        }
        let Some(word) = KBD_MAPPED_MASK.get((default_ofs >> 6) as usize) else {
            return false;
        };
        word.load(std::sync::atomic::Ordering::Acquire) & 1u64.wrapping_shl(default_ofs & 63) != 0
    } else {
        if MOUSE_EVENTS_OPEN.load(std::sync::atomic::Ordering::Acquire) {
            return true;
        }
        if default_ofs >= 32 {
            return false;
        }
        MOUSE_MAPPED_MASK.load(std::sync::atomic::Ordering::Acquire)
            & 1u32.wrapping_shl(default_ofs)
            != 0
    }
}

/// A parsed DIDATAFORMAT stored by IDirectInputDevice::SetDataFormat.
#[derive(Debug, Clone)]
pub struct DataFormat {
    pub data_size: usize,
    pub objs: Vec<DataFormatObj>,
}

pub struct Device {
    pub kind: DeviceKind,
    pub acquired: bool,
    /// Made by a DirectInput 3-7 object (see State::legacy): it reports DIDEVTYPE_* device
    /// types, not DirectInput 8's DI8DEVTYPE_*.
    pub legacy: bool,
    /// A keyboard's GetDeviceState view (user32::KeyLatch): taps between its reads are seen.
    pub latch: user32::KeyLatch,
    /// SetEventNotification's event (0: none), set when the acquired device's state changes.
    pub event: u32,
    /// Custom data format set by SetDataFormat (None = default keyboard/mouse layout).
    pub data_format: Option<DataFormat>,
}

#[derive(Default)]
pub struct State {
    /// Maps an IDirectInputDevice interface pointer to the device it represents.
    pub devices: HashMap<u32, Device>,
    /// DirectInput 8 objects handed out for DirectInputCreateA (DirectInput 3 to 7): their
    /// devices report the older device types, as Wine's dinput does for a version below 0x800.
    pub legacy: std::collections::HashSet<u32>,
    /// IDirectInput7 objects (dinput7.rs) to the version their Initialize set (DirectInputCreateEx
    /// initializes them; Wine's dinput->dwVersion).
    pub di7_versions: HashMap<u32, u32>,
}

impl Device {
    /// Acquire: a device that becomes acquired starts its latch from the presses so far (DI_OK);
    /// one already acquired keeps it, and the call is DI_NOEFFECT (see
    /// IDirectInputDevice::Acquire). Wine: dlls/dinput/device.c:483-484 dinput_device_Acquire.
    pub fn acquire(&mut self, input: &user32::Input) -> u32 {
        if self.acquired {
            return DI_NOEFFECT;
        }
        self.latch.sync(input);
        self.acquired = true;
        DI_OK
    }
}

/// DIDEVTYPE_KEYBOARD with DIDEVTYPEKEYBOARD_PCENH, DIDEVTYPE_MOUSE with
/// DIDEVTYPEMOUSE_TRADITIONAL: what DirectInput 3 to 7 report (Wine's keyboard.c, mouse.c).
pub const LEGACY_DEVTYPE_KEYBOARD: u32 = 3 | (4 << 8);
pub const LEGACY_DEVTYPE_MOUSE: u32 = 2 | (2 << 8);

/// Whether the device `this` belongs to a DirectInput 3-7 object (see State::legacy).
pub fn is_legacy(this: u32) -> bool {
    lock().devices.get(&this).is_some_and(|d| d.legacy)
}

/// Install DirectInput's user32 input-sink hooks (idempotent).
pub fn register_hooks() {
    crate::hooks::install_dinput(
        |keyboard| {
            notify(if keyboard {
                DeviceKind::Keyboard
            } else {
                DeviceKind::Mouse
            })
        },
        event_mapped,
    );
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
type Lock = LockedState<State>;

pub(crate) fn lock() -> Lock {
    register_hooks();
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::DINPUT,
        "dinput::STATE",
        Default::default,
    )
}

/// Make the interface pointer `this` (another DirectInput version's device, dinput8.rs) a
/// device of `kind`, served by IDirectInputDevice's methods.
pub fn register_device(this: u32, kind: DeviceKind, legacy: bool) {
    lock().devices.insert(
        this,
        Device {
            kind,
            acquired: false,
            legacy,
            latch: Default::default(),
            event: 0,
            data_format: None,
        },
    );
}

/// The input state of `kind` changed (user32's queue took a key, button or motion): set the
/// notification event of each acquired device of that kind.
// Wine: dlls/dinput/keyboard.c keyboard_handle_event, mouse.c dinput_mouse_hook (SetEvent on
// the device's hEvent when its state changed; the hooks only run while it is acquired).
pub fn notify(kind: DeviceKind) {
    let events: Vec<u32> = lock()
        .devices
        .values()
        .filter(|d| d.kind == kind && d.acquired && d.event != 0)
        .map(|d| d.event)
        .collect();
    for event in events {
        kernel32::signal_event(crate::HANDLE::from_raw(event));
    }
}

/// A new interface pointer on the translator's vtable (a single translated exe). A program
/// translated whole (tc --layout) has none: DirectInputCreateA hands out DirectInput 8's
/// objects (dinput8.rs, "dynamic dinput8" in the layout), whose interfaces extend the older
/// ones' (IDirectInput8A's first eight methods are IDirectInputA's, IDirectInputDevice8A's
/// first 27 IDirectInputDevice2A's), so dinput's importers keep their builtin numbering.
fn new_interface(ctx: &mut Context, vtable: u32) -> u32 {
    let addr = kernel32::lock().process_heap.alloc(&mut ctx.memory, 4);
    ctx.memory.write(addr, vtable);
    addr
}

pub const VTABLES: [(&'static str, &[&str]); 2] = [
    ("IDirectInput", IDirectInput::VTABLE_ENTRIES.as_slice()),
    (
        "IDirectInputDevice",
        IDirectInputDevice::VTABLE_ENTRIES.as_slice(),
    ),
];

/// HRESULT (HINSTANCE hinst; DWORD dwVersion; LPDIRECTINPUTA *ppDI; LPUNKNOWN punkOuter).
/// With the "dynamic dinput7" opt-in (dinput7.rs), the IDirectInput7 object, as Wine makes it
/// (DirectInputCreateEx with IID_IDirectInput7A), so QueryInterface(IID_IDirectInput7A) and
/// CreateDeviceEx reach IDirectInput7's methods. Without it, this module's object, as before.
// Wine: dlls/dinput/dinput.c DirectInputCreateA
#[win32_derive::dllexport]
pub fn DirectInputCreateA(
    ctx: &mut Context,
    hinst: u32,
    dwVersion: u32,
    ppDI: u32,
    punkOuter: u32,
) -> u32 {
    if crate::dinput7::opted_in(ctx) {
        return crate::dinput7::create_ex_named(
            ctx,
            hinst,
            dwVersion,
            Some("IID_IDirectInput7A"),
            ppDI,
            punkOuter,
        );
    }
    let ptr = IDirectInput::new(ctx);
    ctx.memory.write::<u32>(ppDI, ptr);
    DI_OK
}

// Wine: dlls/dinput/dinput.c DirectInputCreateW
#[win32_derive::dllexport]
pub fn DirectInputCreateW(
    ctx: &mut Context,
    hinst: u32,
    dwVersion: u32,
    ppDI: u32,
    punkOuter: u32,
) -> u32 {
    if crate::dinput7::opted_in(ctx) {
        return crate::dinput7::create_ex_named(
            ctx,
            hinst,
            dwVersion,
            Some("IID_IDirectInput7W"),
            ppDI,
            punkOuter,
        );
    }
    if ppDI == 0 {
        return E_POINTER;
    }
    let ptr = IDirectInput::new(ctx);
    ctx.memory.write::<u32>(ppDI, ptr);
    DI_OK
}

/// DIERR_NOTFOUND (HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)).
const DIERR_NOTFOUND: u32 = make_dierror(0x02);
const HRESULT_FILE_NOT_FOUND: u32 = make_dierror(0x02);
/// sizeof(DIDEVICEOBJECTINSTANCE_DX3A) and sizeof(DIDEVICEOBJECTINSTANCEA).
const DIDEVICEOBJECTINSTANCE_DX3A_SIZE: u32 = 292;
const DIDEVICEOBJECTINSTANCEA_SIZE: u32 = 316;
/// sizeof(DIEFFECTINFOA).
const DIEFFECTINFOA_SIZE: u32 = 292;

// provenance: wine-data include/dinput.h (the GUID_XAxis.. object-type GUIDs, DIERR values, structure sizes) (LGPL-2.1-or-later)
const fn input_guid(d1: u32, d2: u16) -> GUID {
    GUID((
        d1,
        d2,
        0x11CF,
        [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
    ))
}
const GUID_XAXIS: GUID = input_guid(0xA36D02E0, 0xC9F3);
const GUID_YAXIS: GUID = input_guid(0xA36D02E1, 0xC9F3);
const GUID_ZAXIS: GUID = input_guid(0xA36D02E2, 0xC9F3);
const GUID_BUTTON: GUID = input_guid(0xA36D02F0, 0xC9F3);
const GUID_KEY: GUID = input_guid(0x55728220, 0xD33C);

/// One of a device's objects, as GetObjectInfo describes it.
pub(crate) struct Object {
    guid: GUID,
    /// Its offset in the device's standard data format (c_dfDIKeyboard: the DIK code;
    /// c_dfDIMouse: X 0, Y 4, Z 8, buttons from 12).
    pub(crate) ofs: u32,
    /// DIDFT_* | DIDFT_MAKEINSTANCE(n).
    pub(crate) ty: u32,
    flags: u32,
    name: String,
}

/// A device's objects. Wine: keyboard.c keyboard_enum_objects (each key with a name, as a
/// DIDFT_PSHBUTTON whose instance is its DIK code) and mouse.c mouse_enum_objects (three
/// relative axes, then five buttons).
// provenance: wine-data dlls/dinput/keyboard.c keyboard_enum_objects, mouse.c mouse_enum_objects (object tables, key names) (LGPL-2.1-or-later)
pub(crate) fn objects(kind: DeviceKind) -> Vec<Object> {
    const DIDFT_RELAXIS: u32 = 0x01;
    const DIDFT_PSHBUTTON: u32 = 0x04;
    const DIDOI_ASPECTPOSITION: u32 = 0x100;
    match kind {
        DeviceKind::Keyboard => (0..=255u8)
            .filter_map(|dik| {
                key_name(dik).map(|name| Object {
                    guid: GUID_KEY,
                    ofs: u32::from(dik),
                    ty: DIDFT_PSHBUTTON | (u32::from(dik) << 8),
                    flags: 0,
                    name: name.to_string(),
                })
            })
            .collect(),
        DeviceKind::Mouse => {
            let axes = [
                (GUID_XAXIS, "X-axis"),
                (GUID_YAXIS, "Y-axis"),
                (GUID_ZAXIS, "Wheel"),
            ];
            let mut v: Vec<Object> = axes
                .into_iter()
                .zip(0u32..)
                .map(|((guid, name), i)| Object {
                    guid,
                    ofs: i.wrapping_mul(4),
                    ty: DIDFT_RELAXIS | (i << 8),
                    flags: DIDOI_ASPECTPOSITION,
                    name: name.to_string(),
                })
                .collect();
            v.extend((0..5u32).map(|b| Object {
                guid: GUID_BUTTON,
                ofs: b.wrapping_add(12),
                ty: DIDFT_PSHBUTTON | (b.wrapping_add(3) << 8),
                flags: 0,
                name: format!("Button {b}"),
            }));
            v
        }
    }
}

pub mod IDirectInput {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 8] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "CreateDevice",
        "EnumDevices",
        "GetDeviceStatus",
        "RunControlPanel",
        "Initialize",
    ];

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        match crate::com::built(ctx, std::ptr::addr_of!(VTABLE), "dinput", &VTABLE_ENTRIES) {
            0 => {
                let di = crate::dinput8::IDirectInput8::new(ctx);
                lock().legacy.insert(di);
                di
            }
            vtable => new_interface(ctx, vtable),
        }
    }

    /// Any DirectInput interface (IDirectInputA, 2A, 7A): this object.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        // IDirectInput2 and 7 add FindDevice and CreateDeviceEx past this vtable's 8 entries:
        // handing this object out for them would send those calls through garbage (issue 1109).
        let longer = [
            "IDirectInput2A",
            "IDirectInput2W",
            "IDirectInput7A",
            "IDirectInput7W",
        ];
        if let Some(e) = refuse_longer_iface(ctx, "IDirectInput", riid, ppv, &longer) {
            return e;
        }
        crate::faked::qi_any(
            &ctx.memory,
            "dinput",
            "IDirectInput",
            riid,
            &["IDirectInputA", "IDirectInputW"],
        );
        let iid = if riid != 0 {
            ctx.memory.read::<u32>(riid)
        } else {
            0
        };
        log::info!("dinput: IDirectInput::QueryInterface({iid:#010x})");
        ctx.memory.write::<u32>(ppv, this);
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }

    // Wine: dlls/dinput/ansi.c dinput7_a_CreateDevice (dinput7_CreateDevice)
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        _this: u32,
        lpGUID: u32,
        lplpDirectInputDevice: u32,
        _pUnkOuter: u32,
    ) -> u32 {
        // Wine: dlls/dinput/dinput.c dinput7_CreateDeviceEx/dinput8_CreateDevice: a NULL guid is
        // E_POINTER; a bad one faults (guest::bad_pointer: E_POINTER here too).
        let Some(guid) = crate::Ptr::<GUID>::new(lpGUID).read(&ctx.memory) else {
            if lpGUID != 0 {
                crate::guest::bad_pointer("CreateDevice", lpGUID);
            }
            return 0x80004003; // E_POINTER
        };
        let kind = if guid == GUID_SysKeyboard {
            DeviceKind::Keyboard
        } else if guid == GUID_SysMouse {
            DeviceKind::Mouse
        } else {
            log::warn!("CreateDevice: unknown GUID {guid:?}");
            return DIERR_DEVICENOTREG;
        };
        let device = IDirectInputDevice::new(ctx);
        lock().devices.insert(
            device,
            Device {
                kind,
                acquired: false,
                legacy: true,
                latch: Default::default(),
                event: 0,
                data_format: None,
            },
        );
        ctx.memory.write::<u32>(lplpDirectInputDevice, device);
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn EnumDevices(
        _ctx: &mut Context,
        _this: u32,
        _dwDevType: u32,
        _callback: u32,
        _pvRef: u32,
        _dwFlags: u32,
    ) -> u32 {
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn GetDeviceStatus(_ctx: &mut Context, _this: u32, _rguid: u32) -> u32 {
        DI_OK
    }

    /// Wine: dlls/dinput/dinput.c dinput7_RunControlPanel: flags must be 0, then it starts
    /// control.exe. There is no control panel to start here: the error CreateProcess gives for
    /// a missing program (HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)), reported.
    // provenance: wine-informed dlls/dinput/dinput.c dinput7_RunControlPanel
    #[win32_derive::dllexport]
    pub fn RunControlPanel(_ctx: &mut Context, _this: u32, _hwnd: u32, dwFlags: u32) -> u32 {
        if dwFlags != 0 {
            return DIERR_INVALIDPARAM;
        }
        crate::faked::faked!(
            "dinput",
            "IDirectInput::RunControlPanel: no control panel (ERROR_FILE_NOT_FOUND)"
        );
        HRESULT_FILE_NOT_FOUND
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _hinst: u32, _dwVersion: u32) -> u32 {
        DI_OK
    }
}

/// A DIDEVICEINSTANCE of `size` bytes, as Wine fills one, for the sizes Wine accepts: A's
/// DIDEVICEINSTANCE_DX3A (560) and DIDEVICEINSTANCEA (580) (dlls/dinput/ansi.c
/// dinput_device_a_GetDeviceInfo), W's DIDEVICEINSTANCE_DX3W (1080) and DIDEVICEINSTANCEW
/// (1100) (device.c dinput_device_GetDeviceInfo). None for any other size (DIERR_INVALIDPARAM).
/// Our devices serve the A and W interfaces with one object (QueryInterface hands the A object
/// out for the W IIDs, a faked feature), so the size alone picks the layout: the strings as
/// CHAR[260] or WCHAR[260], then guidFFDriver (zero) and wUsagePage/wUsage in the full ones.
pub(crate) fn device_instance_bytes(
    size: u32,
    guid: &GUID,
    devtype: u32,
    name: &[u8],
    usage: u32,
) -> Option<Vec<u8>> {
    // (Offsets: tszProductName, and wUsagePage in the full structures.)
    let (wide, product, usage_at) = match size {
        560 | 580 => (false, 300, 576),
        1080 | 1100 => (true, 560, 1096),
        _ => return None,
    };
    let text: Vec<u8> = if wide {
        name.iter().flat_map(|&c| [c, 0]).collect()
    } else {
        name.to_vec()
    };
    let guid = crate::dinput8::guid_bytes(guid);
    let mut b = vec![0u8; size as usize];
    let fields: [(usize, &[u8]); 7] = [
        (0, &size.to_le_bytes()),
        (4, &guid),  // guidInstance
        (20, &guid), // guidProduct
        (36, &devtype.to_le_bytes()),
        (40, &text), // tszInstanceName
        (product, &text),
        (usage_at, &usage.to_le_bytes()), // wUsagePage, wUsage (past a DX3 structure's end)
    ];
    for (off, bytes) in fields {
        for (d, s) in b.iter_mut().skip(off).zip(bytes) {
            *d = *s;
        }
    }
    Some(b)
}

pub mod IDirectInputDevice {
    use super::*;

    // IDirectInputDevice2 layout; the game may call Poll() before reading state.
    pub const VTABLE_ENTRIES: [&str; 27] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetCapabilities",
        "EnumObjects",
        "GetProperty",
        "SetProperty",
        "Acquire",
        "Unacquire",
        "GetDeviceState",
        "GetDeviceData",
        "SetDataFormat",
        "SetEventNotification",
        "SetCooperativeLevel",
        "GetObjectInfo",
        "GetDeviceInfo",
        "RunControlPanel",
        "Initialize",
        "CreateEffect",
        "EnumEffects",
        "GetEffectInfo",
        "GetForceFeedbackState",
        "SendForceFeedbackCommand",
        "EnumCreatedEffectObjects",
        "Escape",
        "Poll",
        "SendDeviceData",
    ];

    pub static mut VTABLE: u32 = 0;
    pub fn new(ctx: &mut Context) -> u32 {
        match crate::com::built(ctx, std::ptr::addr_of!(VTABLE), "dinput", &VTABLE_ENTRIES) {
            0 => crate::dinput8::IDirectInputDevice8::new(ctx),
            vtable => new_interface(ctx, vtable),
        }
    }

    /// The device behind an interface pointer, and whether it's acquired.
    /// A device we never created reads as an unacquired keyboard.
    pub fn device(this: u32) -> (DeviceKind, bool) {
        lock()
            .devices
            .get(&this)
            .map(|device| (device.kind, device.acquired))
            .unwrap_or((DeviceKind::Keyboard, false))
    }

    fn set_acquired(this: u32, acquired: bool) {
        let mut st = lock();
        if let Some(device) = st.devices.get_mut(&this) {
            device.acquired = acquired;
        }
        sync_event_masks(&st);
    }

    /// IDirectInputDevice(2/7)A: this object (its vtable has IDirectInputDevice2's methods).
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        // IDirectInputDevice7 adds EnumEffectsInFile and WriteEffectToFile past this vtable's 27
        // entries (issue 1109).
        let longer = ["IDirectInputDevice7A", "IDirectInputDevice7W"];
        if let Some(e) = refuse_longer_iface(ctx, "IDirectInputDevice", riid, ppv, &longer) {
            return e;
        }
        crate::faked::qi_any(
            &ctx.memory,
            "dinput",
            "IDirectInputDevice",
            riid,
            &[
                "IDirectInputDeviceA",
                "IDirectInputDeviceW",
                "IDirectInputDevice2A",
                "IDirectInputDevice2W",
            ],
        );
        let iid = if riid != 0 {
            ctx.memory.read::<u32>(riid)
        } else {
            0
        };
        log::info!("dinput: IDirectInputDevice::QueryInterface({iid:#010x})");
        ctx.memory.write::<u32>(ppv, this);
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    // Wine: dlls/dinput/device.c dinput_device_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        let mut st = lock();
        st.devices.remove(&this);
        sync_event_masks(&st);
        0
    }

    /// DIDEVCAPS { dwSize, dwFlags, dwDevType, dwAxes, dwButtons, dwPOVs, ... }: an attached
    /// keyboard (LEGACY_DEVTYPE_KEYBOARD, 128 keys) or mouse (LEGACY_DEVTYPE_MOUSE, 3 axes, 4
    /// buttons).
    // Wine: dlls/dinput/device.c dinput_device_GetCapabilities (dwDevType by the object's version:
    // keyboard.c, mouse.c)
    #[win32_derive::dllexport]
    // Wine: device.c dinput_device_GetCapabilities: NULL is E_POINTER; a dwSize that is neither
    // DIDEVCAPS_DX3's (24) nor DIDEVCAPS' (44) is DIERR_INVALIDPARAM (tests/joystick8.c); a bad
    // pointer faults (guest::bad_pointer, E_POINTER).
    pub fn GetCapabilities(ctx: &mut Context, this: u32, lpCaps: u32) -> u32 {
        if lpCaps == 0 {
            return E_POINTER;
        }
        let Some(size) = crate::Ptr::<u32>::new(lpCaps).read(&ctx.memory) else {
            crate::guest::bad_pointer("IDirectInputDevice::GetCapabilities", lpCaps);
            return E_POINTER;
        };
        if size != 24 && size != 44 {
            return DIERR_INVALIDPARAM;
        }
        let (ty, axes, buttons) = match device(this).0 {
            DeviceKind::Keyboard => (LEGACY_DEVTYPE_KEYBOARD, 0, 128),
            DeviceKind::Mouse => (LEGACY_DEVTYPE_MOUSE, 3, 4),
        };
        // dwSize, dwFlags (DIDC_ATTACHED), dwDevType, dwAxes, dwButtons; the rest 0.
        let mut caps = [0u8; 44];
        for (field, v) in caps.chunks_exact_mut(4).zip([size, 1, ty, axes, buttons]) {
            for (d, s) in field.iter_mut().zip(v.to_le_bytes()) {
                *d = s;
            }
        }
        if !crate::guest::write_user(
            &mut ctx.memory,
            lpCaps,
            caps.get(..size as usize).unwrap_or(&[]),
        ) {
            crate::guest::bad_pointer("IDirectInputDevice::GetCapabilities", lpCaps);
            return E_POINTER;
        }
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn EnumObjects(
        _ctx: &mut Context,
        _this: u32,
        _lpCallback: u32,
        _pvRef: u32,
        _dwFlags: u32,
    ) -> u32 {
        // (Here, not left to dllexport's wrapper: dinput8.rs's EnumObjects calls this directly.)
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice::EnumObjects: calls back for no object, so the program finds no axis, button or key on the device"
        );
        DI_OK
    }

    // Wine: dlls/dinput/device.c dinput_device_GetProperty
    #[win32_derive::dllexport]
    pub fn GetProperty(ctx: &mut Context, this: u32, rguidProp: u32, pdiph: u32) -> u32 {
        if rguidProp == DIPROP_APPDATA && ctx.cpu.long_mode() {
            return app_data_property(ctx, this, pdiph, false);
        }
        if rguidProp == DIPROP_KEYNAME || rguidProp == DIPROP_SCANCODE {
            return key_property(ctx, this, rguidProp, pdiph);
        }
        if rguidProp != DIPROP_BUFFERSIZE {
            log::warn!("dinput GetProperty: unhandled property {rguidProp:#x}");
            return DIERR_INVALIDPARAM;
        }
        let (kind, _) = device(this);
        let size = user32::lock()
            .input
            .buffer_size(kind == DeviceKind::Keyboard);
        ctx.memory
            .write::<u32>(pdiph + DIPROPDWORD_DWDATA, size as u32);
        DI_OK
    }

    /// A 64-bit program's DIPROP_APPDATA (a 32-bit one's is ignored): DIPROPPOINTER's uData,
    /// kept with the object of the data format that dwObj and dwHow choose.
    fn app_data_property(ctx: &mut Context, this: u32, pdiph: u32, set: bool) -> u32 {
        // DIPROPPOINTER: the DIPROPHEADER (16 bytes), then UINT_PTR uData.
        let Some(header) = crate::guest::user_bytes(&ctx.memory, pdiph, 24) else {
            crate::guest::bad_pointer("IDirectInputDevice DIPROP_APPDATA", pdiph);
            return E_POINTER;
        };
        let field = |at: usize| {
            header
                .get(at..at.saturating_add(4))
                .and_then(|s| <[u8; 4]>::try_from(s).ok())
                .map_or(0, u32::from_le_bytes)
        };
        let (size, header_size) = (field(0), field(4));
        let (obj, how) = (field(DIPROPHEADER_DWOBJ as usize), field(12));
        if size != 24 || header_size != 16 {
            return DIERR_INVALIDPARAM;
        }
        let value = ctx.memory.read::<u64>(pdiph.wrapping_add(16));
        let (kind, acquired) = device(this);
        if set && acquired {
            return DIERR_ACQUIRED;
        }
        match how {
            DIPH_BYOFFSET | DIPH_BYID => {}
            DIPH_BYUSAGE => return DIERR_UNSUPPORTED,
            // DIPH_DEVICE: the device as a whole has no such value, to read or to write.
            0 => return DIERR_UNSUPPORTED,
            _ => return DIERR_INVALIDPARAM,
        }
        let dev_objs = objects(kind);
        let mut st = lock();
        let found = st
            .devices
            .get_mut(&this)
            .and_then(|d| d.data_format.as_mut())
            .and_then(|f| {
                f.objs.iter_mut().find(|o| {
                    let Some(matched) = o.matched_ofs else {
                        return false;
                    };
                    if how == DIPH_BYOFFSET {
                        u32::try_from(o.ofs) == Ok(obj)
                    } else {
                        dev_objs
                            .iter()
                            .any(|d| d.ofs == matched && d.ty & 0x00ff_ffff == obj & 0x00ff_ffff)
                    }
                })
            });
        let Some(object) = found else {
            return DIERR_OBJECTNOTFOUND;
        };
        if set {
            object.app_data = value;
        } else {
            let app_data = object.app_data;
            drop(st);
            ctx.memory.write::<u64>(pdiph.wrapping_add(16), app_data);
        }
        DI_OK
    }

    /// DIPROP_KEYNAME and DIPROP_SCANCODE: a keyboard key's name or scan code, the key chosen
    /// by its offset in the keyboard's data format (its DIK code) or by its object ID
    /// (DIDFT_MAKEINSTANCE(DIK code)).
    fn key_property(ctx: &mut Context, this: u32, prop: u32, pdiph: u32) -> u32 {
        let (kind, _) = device(this);
        if kind != DeviceKind::Keyboard {
            return DIERR_UNSUPPORTED;
        }
        let obj = ctx.memory.read::<u32>(pdiph + DIPROPHEADER_DWOBJ);
        let dik = match ctx.memory.read::<u32>(pdiph + DIPROPHEADER_DWHOW) {
            DIPH_BYOFFSET => obj,
            DIPH_BYID => (obj >> 8) & 0xffff,
            _ => return DIERR_INVALIDPARAM,
        };
        let Some(name) = u8::try_from(dik).ok().and_then(key_name) else {
            return DIERR_OBJECTNOTFOUND;
        };
        if prop == DIPROP_SCANCODE {
            ctx.memory.write::<u32>(pdiph + DIPROPDWORD_DWDATA, dik);
            return DI_OK;
        }
        // WCHAR wsz[MAX_PATH], NUL-terminated.
        let mut at = pdiph + 16;
        for unit in name.encode_utf16().chain(std::iter::once(0)) {
            ctx.memory.write::<u16>(at, unit);
            at += 2;
        }
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn SetProperty(ctx: &mut Context, this: u32, rguidProp: u32, pdiph: u32) -> u32 {
        if rguidProp == DIPROP_APPDATA && ctx.cpu.long_mode() {
            return app_data_property(ctx, this, pdiph, true);
        }
        if rguidProp != DIPROP_BUFFERSIZE {
            // Axis mode, dead zone and the force feedback properties don't
            // apply to the plain keyboard/mouse we emulate.
            log::warn!("dinput SetProperty: ignoring property {rguidProp:#x}");
            const NAMES: [&str; 11] = [
                "?",
                "DIPROP_BUFFERSIZE",
                "DIPROP_AXISMODE",
                "DIPROP_GRANULARITY",
                "DIPROP_RANGE",
                "DIPROP_DEADZONE",
                "DIPROP_SATURATION",
                "DIPROP_FFGAIN",
                "DIPROP_FFLOAD",
                "DIPROP_AUTOCENTER",
                "DIPROP_CALIBRATIONMODE",
            ];
            static SITES: crate::faked::Sites<64> = crate::faked::Sites::new();
            SITES.hit(rguidProp.min(63) as usize, "flag", "dinput", || {
                let name = NAMES
                    .get(rguidProp as usize)
                    .copied()
                    .unwrap_or("a property");
                format!("IDirectInputDevice::SetProperty {name} ({rguidProp:#x}) ignored")
            });
            return DI_OK;
        }
        let (kind, _) = device(this);
        let size = ctx.memory.read::<u32>(pdiph + DIPROPDWORD_DWDATA);
        user32::lock()
            .input
            .set_buffer_size(kind == DeviceKind::Keyboard, size as usize);
        DI_OK
    }

    #[win32_derive::dllexport]
    // Wine: dlls/dinput/device.c dinput_device_Acquire (an acquired device is left as it is),
    // keyboard.c keyboard_acquire/keyboard_unacquire (the device sees keys only while acquired):
    // the latch starts from the presses so far when the device becomes acquired, not at a repeat
    // provenance: wine-informed dlls/dinput/device.c dinput_device_Acquire (LGPL-2.1-or-later)
    // Acquire, which some programs make before every read; that repeat is DI_NOEFFECT, as
    // Wine's (device.c:483-484).
    pub fn Acquire(_ctx: &mut Context, this: u32) -> u32 {
        let mut st = lock();
        let hr = match st.devices.get_mut(&this) {
            Some(device) => device.acquire(&user32::lock().input),
            None => DI_OK,
        };
        sync_event_masks(&st);
        let is_mouse = st
            .devices
            .get(&this)
            .is_some_and(|d| d.kind == DeviceKind::Mouse);
        drop(st);
        if is_mouse {
            user32::lock().input.mouse.dinput = true;
        }
        hr
    }

    // provenance: wine-informed dlls/dinput/device.c dinput_device_Unacquire (LGPL-2.1-or-later)
    // Wine: dlls/dinput/device.c dinput_device_Unacquire (a device that isn't acquired:
    // DI_NOEFFECT; tests/device8.c test_sys_mouse checks it before the first Acquire)
    #[win32_derive::dllexport]
    pub fn Unacquire(_ctx: &mut Context, this: u32) -> u32 {
        if !device(this).1 {
            return DI_NOEFFECT;
        }
        set_acquired(this, false);
        if device(this).0 == DeviceKind::Mouse {
            user32::lock().input.mouse.dinput = false;
        }
        DI_OK
    }

    #[cfg(test)]
    // provenance: wine-data dlls/dinput/tests/device8.c test_sys_mouse (its Acquire/Unacquire checks) (LGPL-2.1-or-later)
    mod acquire_tests {
        //! IDirectInputDevice::Acquire and Unacquire as Jedi Knight (DirectInput 3) calls them, in the
        //! order Wine's dlls/dinput/tests/device8.c test_sys_mouse checks them: Unacquire before any
        //! Acquire is DI_NOEFFECT, Acquire DI_OK, a repeat Acquire DI_NOEFFECT, Unacquire DI_OK, and
        //! GetDeviceState after it DIERR_NOTACQUIRED (dinput_device_GetDeviceState). Expected values:
        //! those checks (Wine's device.c dinput_device_Acquire/Unacquire).
        use super::*;

        const DI_OK: u32 = 0;
        const DI_NOEFFECT: u32 = 1;

        #[test]
        fn acquire_unacquire_as_wine() {
            crate::test_util::in_own_process(
                concat!(module_path!(), "::acquire_unacquire_as_wine"),
                || {
                    let mut ctx = crate::test_util::context();
                    let ctx = &mut ctx;
                    for (this, kind) in
                        [(0x5000, DeviceKind::Keyboard), (0x5100, DeviceKind::Mouse)]
                    {
                        super::super::lock().devices.insert(
                            this,
                            super::super::Device {
                                kind,
                                acquired: false,
                                legacy: true,
                                latch: Default::default(),
                                event: 0,
                                data_format: None,
                            },
                        );
                        assert_eq!(
                            Unacquire(ctx, this),
                            DI_NOEFFECT,
                            "{kind:?}: not acquired yet"
                        );
                        assert_eq!(Acquire(ctx, this), DI_OK, "{kind:?}");
                        assert!(device(this).1);
                        assert_eq!(
                            Acquire(ctx, this),
                            DI_NOEFFECT,
                            "{kind:?}: already acquired"
                        );
                        assert_eq!(Unacquire(ctx, this), DI_OK, "{kind:?}");
                        assert!(!device(this).1);
                        assert_eq!(Unacquire(ctx, this), DI_NOEFFECT, "{kind:?}: again");
                        assert_eq!(
                            GetDeviceState(ctx, this, 256, 0x2000),
                            super::super::DIERR_NOTACQUIRED,
                            "{kind:?}: read after Unacquire"
                        );
                        assert_eq!(Acquire(ctx, this), DI_OK, "{kind:?}: reacquired");
                    }
                },
            );
        }
    }

    /// Read immediate device state into the caller's buffer.
    ///
    /// Keyboard: a byte array indexed by DIK scan code (0x80 = pressed), with a key tapped since
    /// this device's last read reported down for this read (user32::KeyLatch).
    /// Mouse: a DIMOUSESTATE — lX/lY/lZ relative to the last read, then one
    /// byte per button, a button clicked since the last read reported down for this read
    /// (user32::Mouse::pressed).
    // Wine: dlls/dinput/device.c dinput_device_GetDeviceState; the tap latch is ours (KeyLatch).
    #[win32_derive::dllexport]
    pub fn GetDeviceState(ctx: &mut Context, this: u32, cbData: u32, lpvData: u32) -> u32 {
        // Wine: no buffer is DIERR_INVALIDPARAM, before anything else.
        if lpvData == 0 {
            return DIERR_INVALIDPARAM;
        }
        let (kind, acquired) = device(this);
        if !acquired {
            return DIERR_NOTACQUIRED;
        }
        user32::pump_host_input();

        const DIDFT_POV: u32 = 0x0000_0010;

        let fmt = lock()
            .devices
            .get(&this)
            .and_then(|d| d.data_format.clone());

        // cbData comes straight from the app; a garbage value would otherwise
        // ask for a multi-gigabyte allocation.
        let len = match &fmt {
            Some(f) => f.data_size,
            None => match kind {
                DeviceKind::Keyboard => 256,
                // DIMOUSESTATE: lX, lY, lZ, then four buttons (DIMOUSESTATE2: eight).
                DeviceKind::Mouse if cbData as usize == DIMOUSESTATE2_SIZE => DIMOUSESTATE2_SIZE,
                DeviceKind::Mouse => DIMOUSESTATE_SIZE,
            },
        };
        if cbData as usize != len {
            log::warn!("GetDeviceState: cbData {cbData} does not match {kind:?}");
            return DIERR_INVALIDPARAM;
        }
        static SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
        let bit = 1 << (kind == DeviceKind::Mouse) as u8;
        if SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
            log::info!("dinput: the program reads the {kind:?} with GetDeviceState");
        }
        let mut buf = vec![0u8; len];
        if let Some(fmt) = fmt {
            // Wine: dlls/dinput/device.c dinput_device_GetDeviceState: zero-fill buffer, write
            // each SetDataFormat-matched device object at its dwOfs, then write 0xffffffff for
            // unmatched optional POVs.
            match kind {
                DeviceKind::Keyboard => {
                    // Acquire dinput::STATE (rank 34) before user32::STATE (rank 35).
                    let state = {
                        let mut di = lock();
                        let u32_st = user32::lock();
                        match di.devices.get_mut(&this) {
                            Some(device) => device.latch.read(&u32_st.input, host::host().time()),
                            None => *u32_st.input.dik_state(),
                        }
                    };
                    for obj in &fmt.objs {
                        if let Some(dik) = obj.matched_ofs
                            && let (Some(&val), Some(dst)) =
                                (state.get(dik as usize), buf.get_mut(obj.ofs))
                        {
                            *dst = val;
                        }
                    }
                }
                DeviceKind::Mouse => {
                    let ((dx, dy), buttons) = user32::lock().input.mouse.take_state();
                    let axes = [dx, dy, 0];
                    for obj in &fmt.objs {
                        let Some(def_ofs) = obj.matched_ofs else {
                            continue;
                        };
                        match def_ofs {
                            0 | 4 | 8 => {
                                let axis = (def_ofs >> 2) as usize;
                                if let Some(&val) = axes.get(axis)
                                    && let Some(dst) =
                                        buf.get_mut(obj.ofs..obj.ofs.saturating_add(4))
                                {
                                    for (d, s) in dst.iter_mut().zip(val.to_le_bytes()) {
                                        *d = s;
                                    }
                                }
                            }
                            12..=16 => {
                                let btn = def_ofs.saturating_sub(12) as usize;
                                if let (Some(&val), Some(dst)) =
                                    (buttons.get(btn), buf.get_mut(obj.ofs))
                                {
                                    *dst = val;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // Unmatched optional POVs default to 0xffffffff (Wine: device.c:1482-1484).
            for obj in &fmt.objs {
                if obj.matched_ofs.is_none()
                    && obj.ty & DIDFT_POV != 0
                    && let Some(dst) = buf.get_mut(obj.ofs..obj.ofs.saturating_add(4))
                {
                    dst.fill(0xff);
                }
            }
        } else {
            match kind {
                DeviceKind::Keyboard => {
                    // Acquire dinput::STATE (rank 34) before user32::STATE (rank 35).
                    let state = {
                        let mut di = lock();
                        let u32_st = user32::lock();
                        match di.devices.get_mut(&this) {
                            Some(device) => device.latch.read(&u32_st.input, host::host().time()),
                            None => *u32_st.input.dik_state(),
                        }
                    };
                    for (byte, key) in buf.iter_mut().zip(state.iter()) {
                        *byte = *key;
                    }
                }
                DeviceKind::Mouse => {
                    let ((dx, dy), buttons) = user32::lock().input.mouse.take_state();
                    // DIMOUSESTATE: lX, lY, lZ, then rgbButtons.
                    for (ofs, value) in [(0usize, dx), (4, dy), (8, 0)] {
                        if let Some(dst) = buf.get_mut(ofs..ofs.saturating_add(4)) {
                            for (d, s) in dst.iter_mut().zip(value.to_le_bytes()) {
                                *d = s;
                            }
                        }
                    }
                    for (index, &button) in buttons.iter().enumerate() {
                        if let Some(dst) = buf.get_mut(12 + index) {
                            *dst = button;
                        }
                    }
                }
            }
        }
        // Wine copies the state into the buffer, which faults on one outside the memory
        // (guest::bad_pointer, E_POINTER).
        if !crate::guest::write_user(&mut ctx.memory, lpvData, &buf) {
            crate::guest::bad_pointer("IDirectInputDevice::GetDeviceState", lpvData);
            return E_POINTER;
        }
        DI_OK
    }

    /// Read buffered events into the caller's DIDEVICEOBJECTDATA array.
    #[win32_derive::dllexport]
    pub fn GetDeviceData(
        ctx: &mut Context,
        this: u32,
        cbObjectData: u32,
        rgdod: u32,
        pdwInOut: u32,
        dwFlags: u32,
    ) -> u32 {
        if pdwInOut == 0 {
            return DIERR_INVALIDPARAM;
        }
        let (kind, acquired) = device(this);
        if !acquired {
            return DIERR_NOTACQUIRED;
        }
        user32::pump_host_input();

        // Wine: dlls/dinput/device.c dinput_device_GetDeviceData honors *pdwInOut unless it is
        // INFINITE (u32::MAX), even when rgdod is NULL (e.g. *pdwInOut = 0 checks overflow
        // without draining; *pdwInOut = INFINITE flushes or counts every queued event).
        let raw_cap = ctx.memory.read::<u32>(pdwInOut);
        let capacity = if raw_cap == u32::MAX {
            usize::MAX
        } else {
            raw_cap as usize
        };
        let peek = dwFlags & DIGDD_PEEK != 0;
        static SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
        let bit = 1 << (kind == DeviceKind::Mouse) as u8;
        if SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
            log::info!("dinput: the program reads the {kind:?} with GetDeviceData");
        }
        let fmt = lock()
            .devices
            .get(&this)
            .and_then(|d| d.data_format.clone());
        let is_kbd = kind == DeviceKind::Keyboard;
        // Wine: dlls/dinput/device.c dinput_device_GetDeviceData returns every queued event that
        // fits; a read into an array here ends before a tap's release (user32 tap_split), which
        // the next read returns. A flush (null array) takes them all.
        let (events, overflowed) = if let Some(ref fmt) = fmt {
            let mut u32_st = user32::lock();
            let input = &mut u32_st.input;
            let split = rgdod != 0;
            let (raw, overflowed) = if peek {
                input.take_events(is_kbd, usize::MAX, true, split)
            } else if capacity == 0 {
                input.take_events(is_kbd, 0, false, false)
            } else if rgdod == 0 && capacity >= u32::MAX as usize {
                input.take_events(is_kbd, usize::MAX, false, false)
            } else {
                let (preview, _) = input.take_events(is_kbd, usize::MAX, true, split);
                let mut raw_take = 0usize;
                let mut kept = 0usize;
                for ev in &preview {
                    raw_take = raw_take.saturating_add(1);
                    if map_event_ofs(fmt, ev.ofs).is_some() {
                        kept = kept.saturating_add(1);
                        if kept >= capacity {
                            break;
                        }
                    }
                }
                input.take_events(is_kbd, raw_take, false, false)
            };
            drop(u32_st);
            let mut mapped = Vec::new();
            for mut ev in raw {
                if mapped.len() >= capacity {
                    break;
                }
                if let Some(ofs) = map_event_ofs(fmt, ev.ofs) {
                    ev.ofs = ofs;
                    mapped.push(ev);
                }
            }
            (mapped, overflowed)
        } else {
            user32::lock()
                .input
                .take_events(is_kbd, capacity, peek, rgdod != 0)
        };

        if rgdod != 0 {
            for (i, event) in events.iter().enumerate() {
                // The stride comes from the caller rather than from the struct,
                // in case it passes the larger DirectInput 8 version.
                let addr = rgdod.wrapping_add((i as u32).wrapping_mul(cbObjectData));
                ctx.memory.write(
                    addr,
                    DIDEVICEOBJECTDATA {
                        dwOfs: event.ofs,
                        dwData: event.data,
                        dwTimeStamp: event.time,
                        dwSequence: event.sequence,
                    },
                );
            }
        }
        // DirectInput 8's DIDEVICEOBJECTDATA ends in UINT_PTR uAppData: written for a 64-bit
        // program, whose structure is 24 bytes.
        if ctx.cpu.long_mode() && rgdod != 0 && cbObjectData >= 24 {
            for (i, event) in events.iter().enumerate() {
                let app_data = fmt
                    .as_ref()
                    .and_then(|f| {
                        f.objs.iter().find(|o| {
                            o.matched_ofs.is_some() && u32::try_from(o.ofs) == Ok(event.ofs)
                        })
                    })
                    .map_or(u64::MAX, |o| o.app_data);
                let addr = rgdod.wrapping_add((i as u32).wrapping_mul(cbObjectData));
                ctx.memory.write::<u64>(addr.wrapping_add(16), app_data);
            }
        }
        ctx.memory.write::<u32>(pdwInOut, events.len() as u32);
        if !events.is_empty() && log::log_enabled!(log::Level::Debug) {
            // (Each event's offset/data@time: how a tap was split across reads, and when.)
            let list: Vec<String> = events
                .iter()
                .map(|e| format!("{:x}/{:x}@{}", e.ofs, e.data, e.time))
                .collect();
            log::debug!(
                "dinput: {kind:?}: {} events (of {capacity}): {} now {}",
                events.len(),
                list.join(" "),
                host::host().time()
            );
        }

        data_result(overflowed, is_legacy(this))
    }

    /// GetDeviceData's success code: DI_BUFFEROVERFLOW when events were dropped, but only for a
    /// DirectInput 8 device.
    // Wine: dlls/dinput/device.c dinput_device_GetDeviceData (DI_BUFFEROVERFLOW only when
    // This->dinput->dwVersion == 0x0800; DI_OK for DirectInput 3 to 7).
    pub fn data_result(overflowed: bool, legacy: bool) -> u32 {
        if overflowed && !legacy {
            DI_BUFFEROVERFLOW
        } else {
            DI_OK
        }
    }

    // Wine: dlls/dinput/device.c dinput_device_SetDataFormat / dinput_device_init_user_format
    #[win32_derive::dllexport]
    pub fn SetDataFormat(ctx: &mut Context, this: u32, lpdf: u32) -> u32 {
        const DIDF_ABSAXIS: u32 = 0x0000_0001;
        const DIDFT_OPTIONAL: u32 = 0x8000_0000;
        if lpdf == 0 {
            return E_POINTER;
        }
        // DIDATAFORMAT: five DWORDs, then the rgodf pointer. DIOBJECTDATAFORMAT: the pguid
        // pointer, then dwOfs, dwType and dwFlags.
        let (format_size, rgodf_at, object_size, pointer) = if ctx.cpu.long_mode() {
            (32, 24, 24, 8)
        } else {
            (24, 20, 16, 4)
        };
        let Some(raw) = crate::guest::bytes(&ctx.memory, lpdf, format_size) else {
            return E_POINTER;
        };
        let u32_at = |b: &[u8], off: usize| -> u32 {
            b.get(off..off.saturating_add(4))
                .and_then(|s| <[u8; 4]>::try_from(s).ok())
                .map_or(0, u32::from_le_bytes)
        };
        // A pointer field; None above 4 GB, where none of the program's memory is.
        let pointer_at = |b: &[u8], off: usize| -> Option<u32> {
            let mut whole = [0u8; 8];
            for (d, s) in whole.iter_mut().zip(b.iter().skip(off).take(pointer)) {
                *d = *s;
            }
            u32::try_from(u64::from_le_bytes(whole)).ok()
        };
        let dw_size = u32_at(raw, 0);
        let dw_obj_size = u32_at(raw, 4);
        let dw_flags = u32_at(raw, 8);
        let dw_data_size = u32_at(raw, 12);
        let dw_num_objs = u32_at(raw, 16);
        let Some(rgodf) = pointer_at(raw, rgodf_at) else {
            return E_POINTER;
        };
        if dw_size as usize != format_size
            || dw_obj_size as usize != object_size
            || dw_data_size > 65536
            || (dw_data_size == 0 && dw_num_objs != 0)
        {
            return DIERR_INVALIDPARAM;
        }
        let (kind, acquired) = device(this);
        if acquired {
            return DIERR_ACQUIRED;
        }
        let dev_objs = objects(kind);
        let mut matched = vec![false; dev_objs.len()];
        let legacy = is_legacy(this);
        let mut objs = Vec::new();
        let count = dw_num_objs.min(1024);
        if count > 0 {
            if rgodf == 0 {
                return DIERR_INVALIDPARAM;
            }
            for i in 0..count {
                let entry_addr = rgodf.wrapping_add(i.wrapping_mul(object_size as u32));
                let Some(eb) = crate::guest::bytes(&ctx.memory, entry_addr, object_size) else {
                    return E_POINTER;
                };
                let Some(pguid) = pointer_at(eb, 0) else {
                    return E_POINTER;
                };
                let dw_ofs = u32_at(eb, pointer) as usize;
                let dw_type = u32_at(eb, pointer.wrapping_add(4));
                let guid = if pguid != 0 {
                    let Some(gb) = crate::guest::bytes(&ctx.memory, pguid, 16) else {
                        return E_POINTER;
                    };
                    <[u8; 16]>::try_from(gb).ok()
                } else {
                    None
                };
                // Wine: dlls/dinput/device.c match_device_object — match each entry to a distinct
                // device object; reject required objects that the device lacks.
                let mut inst = (dw_type >> 8) & 0xffff;
                if legacy && inst == 0xff {
                    inst = 0xffff;
                }
                let req_type = dw_type & 0xff;
                let found = dev_objs.iter().enumerate().position(|(idx, dev_obj)| {
                    !matched.get(idx).copied().unwrap_or(true)
                        && guid.is_none_or(|g| g == guid_bytes(&dev_obj.guid))
                        && (inst == 0xffff || inst == ((dev_obj.ty >> 8) & 0xffff))
                        && (req_type & (dev_obj.ty & 0xff)) != 0
                });
                let matched_ofs = if let Some(idx) = found {
                    if let Some(m) = matched.get_mut(idx) {
                        *m = true;
                    }
                    dev_objs.get(idx).map(|o| o.ofs)
                } else if dw_type & DIDFT_OPTIONAL == 0 {
                    return DIERR_INVALIDPARAM;
                } else {
                    None
                };
                objs.push(DataFormatObj {
                    guid,
                    ofs: dw_ofs,
                    ty: dw_type,
                    matched_ofs,
                    app_data: u64::MAX,
                });
            }
        }
        if kind == DeviceKind::Mouse && dw_flags & DIDF_ABSAXIS != 0 {
            crate::faked::faked!(
                "dinput",
                "IDirectInputDevice::SetDataFormat: DIDF_ABSAXIS on mouse ignored (relative deltas reported)"
            );
        }
        let mut st = lock();
        if let Some(d) = st.devices.get_mut(&this) {
            d.data_format = Some(DataFormat {
                data_size: dw_data_size as usize,
                objs,
            });
        }
        sync_event_masks(&st);
        DI_OK
    }

    // Wine: dlls/dinput/device.c dinput_device_SetEventNotification (the handle is kept as it
    // is; NULL turns notification off). See `notify`.
    #[win32_derive::dllexport]
    pub fn SetEventNotification(_ctx: &mut Context, this: u32, hEvent: u32) -> u32 {
        if let Some(device) = lock().devices.get_mut(&this) {
            device.event = hEvent;
        }
        DI_OK
    }

    // Wine: dlls/dinput/device.c dinput_device_SetCooperativeLevel: flags without exactly one
    // of DISCL_EXCLUSIVE/NONEXCLUSIVE and one of DISCL_FOREGROUND/BACKGROUND are
    // DIERR_INVALIDPARAM; no window (but NONEXCLUSIVE|BACKGROUND, which takes the desktop) or
    // a handle that is no window E_HANDLE; EXCLUSIVE|BACKGROUND on the system keyboard or
    // mouse DIERR_UNSUPPORTED; an acquired device DIERR_ACQUIRED (tests/device8.c
    // test_sys_keyboard and test_sys_mouse). Wine's E_HANDLE for a WS_CHILD window isn't
    // checked here (faked).
    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(_ctx: &mut Context, this: u32, hwnd: u32, dwFlags: u32) -> u32 {
        const DISCL_EXCLUSIVE: u32 = 1;
        const DISCL_NONEXCLUSIVE: u32 = 2;
        const DISCL_FOREGROUND: u32 = 4;
        const DISCL_BACKGROUND: u32 = 8;
        if !matches!(dwFlags & 3, DISCL_EXCLUSIVE | DISCL_NONEXCLUSIVE)
            || !matches!(dwFlags & 0xc, DISCL_FOREGROUND | DISCL_BACKGROUND)
        {
            return DIERR_INVALIDPARAM;
        }
        // device.c:568-570: no window with NONEXCLUSIVE|BACKGROUND takes GetDesktopWindow(),
        // then IsWindow, which the desktop window passes (win32u is_window).
        let hwnd = if hwnd == 0 && dwFlags == DISCL_NONEXCLUSIVE | DISCL_BACKGROUND {
            crate::user32::DESKTOP_HWND
        } else {
            hwnd
        };
        if hwnd != crate::user32::DESKTOP_HWND && !crate::user32::is_window(hwnd) {
            return 0x8007_0006; // E_HANDLE
        }
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice::SetCooperativeLevel: a WS_CHILD window isn't refused (Wine: E_HANDLE)"
        );
        if dwFlags & DISCL_EXCLUSIVE != 0 && dwFlags & DISCL_BACKGROUND != 0 {
            return DIERR_UNSUPPORTED;
        }
        if device(this).1 {
            return 0x8007_00aa; // DIERR_ACQUIRED
        }
        DI_OK
    }

    /// HRESULT (DIDEVICEOBJECTINSTANCEA *pdidoi, DWORD dwObj, DWORD dwHow). Wine: device.c
    /// dinput_device_GetObjectInfo (ansi.c checks the A sizes) over keyboard.c's and mouse.c's
    /// enum_objects: the object chosen by offset or by ID, else DIERR_NOTFOUND.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_GetObjectInfo
    #[win32_derive::dllexport]
    pub fn GetObjectInfo(ctx: &mut Context, this: u32, pdidoi: u32, dwObj: u32, dwHow: u32) -> u32 {
        if pdidoi == 0 {
            return E_POINTER;
        }
        let size = ctx.memory.read::<u32>(pdidoi);
        if size != DIDEVICEOBJECTINSTANCE_DX3A_SIZE && size != DIDEVICEOBJECTINSTANCEA_SIZE {
            return DIERR_INVALIDPARAM;
        }
        if dwHow != DIPH_BYOFFSET && dwHow != DIPH_BYID {
            // DIPH_DEVICE (Wine: DIERR_INVALIDPARAM); DIPH_BYUSAGE matches no HID usage here.
            return if dwHow == 0 {
                DIERR_INVALIDPARAM
            } else {
                DIERR_NOTFOUND
            };
        }
        let found = objects(device(this).0).into_iter().find(|o| match dwHow {
            DIPH_BYOFFSET => o.ofs == dwObj,
            _ => (o.ty & 0x00ff_ffff) == (dwObj & 0x00ff_ffff),
        });
        let Some(o) = found else {
            return DIERR_NOTFOUND;
        };
        // The whole structure (as Wine's get_object_info copies it), its size kept.
        for off in (4..size).step_by(4) {
            ctx.memory.write::<u32>(pdidoi.wrapping_add(off), 0);
        }
        let (d1, d2, d3, d4) = o.guid.0;
        ctx.memory.write::<u32>(pdidoi.wrapping_add(4), d1);
        ctx.memory.write::<u16>(pdidoi.wrapping_add(8), d2);
        ctx.memory.write::<u16>(pdidoi.wrapping_add(10), d3);
        ctx.memory.write::<[u8; 8]>(pdidoi.wrapping_add(12), d4);
        ctx.memory.write::<u32>(pdidoi.wrapping_add(20), o.ofs);
        ctx.memory.write::<u32>(pdidoi.wrapping_add(24), o.ty);
        ctx.memory.write::<u32>(pdidoi.wrapping_add(28), o.flags);
        // CHAR tszName[MAX_PATH], NUL-terminated.
        for (i, b) in o
            .name
            .bytes()
            .take(259)
            .chain(std::iter::once(0))
            .enumerate()
        {
            ctx.memory
                .write::<u8>(pdidoi.wrapping_add(32).wrapping_add(i as u32), b);
        }
        DI_OK
    }

    /// DIDEVICEINSTANCEA { dwSize, guidInstance, guidProduct, dwDevType, tszInstanceName[260],
    /// tszProductName[260], guidFFDriver, wUsagePage, wUsage }: the system keyboard or mouse.
    // Wine: dlls/dinput/ansi.c dinput_device_a_GetDeviceInfo (A: 580 or DX3's 560) and device.c
    // dinput_device_GetDeviceInfo (W: 1100 or DX3's 1080): NULL is E_POINTER; any other dwSize
    // is DIERR_INVALIDPARAM (tests/joystick8.c); a bad pointer faults (guest::bad_pointer,
    // E_POINTER). The layout by size: device_instance_bytes.
    #[win32_derive::dllexport]
    pub fn GetDeviceInfo(ctx: &mut Context, this: u32, pdidi: u32) -> u32 {
        if pdidi == 0 {
            return E_POINTER;
        }
        let Some(size) = crate::Ptr::<u32>::new(pdidi).read(&ctx.memory) else {
            crate::guest::bad_pointer("IDirectInputDevice::GetDeviceInfo", pdidi);
            return E_POINTER;
        };
        let (guid, ty, name, usage) = match device(this).0 {
            DeviceKind::Keyboard => (
                GUID_SysKeyboard,
                3 | (1 << 8),
                &b"Keyboard"[..],
                0x0006_0001,
            ),
            DeviceKind::Mouse => (GUID_SysMouse, 2 | (1 << 8), &b"Mouse"[..], 0x0002_0001),
        };
        let Some(info) = device_instance_bytes(size, &guid, ty, name, usage) else {
            return DIERR_INVALIDPARAM;
        };
        if !crate::guest::write_user(&mut ctx.memory, pdidi, &info) {
            crate::guest::bad_pointer("IDirectInputDevice::GetDeviceInfo", pdidi);
            return E_POINTER;
        }
        DI_OK
    }

    /// Wine: device.c dinput_device_RunControlPanel, a FIXME stub returning DI_OK. The same,
    /// reported.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_RunControlPanel
    #[win32_derive::dllexport]
    pub fn RunControlPanel(_ctx: &mut Context, this: u32, _hwnd: u32, _dwFlags: u32) -> u32 {
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice::RunControlPanel: nothing shown (DI_OK, as Wine's stub)"
        );
        log::trace!("IDirectInputDevice::RunControlPanel({this:#x})");
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _hinst: u32,
        _dwVersion: u32,
        _rguid: u32,
    ) -> u32 {
        DI_OK
    }

    /// HRESULT (REFGUID rguid, LPCDIEFFECT lpeff, LPDIRECTINPUTEFFECT *ppdeff, LPUNKNOWN outer).
    /// Wine: device.c dinput_device_CreateEffect: E_POINTER without `ppdeff`, else NULL and
    /// DIERR_UNSUPPORTED for a device without force feedback (the keyboard and mouse).
    // provenance: wine-informed dlls/dinput/device.c dinput_device_CreateEffect
    #[win32_derive::dllexport]
    pub fn CreateEffect(
        ctx: &mut Context,
        _this: u32,
        _rguid: u32,
        _lpeff: u32,
        ppdeff: u32,
        _punkOuter: u32,
    ) -> u32 {
        if ppdeff == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<u32>(ppdeff, 0);
        DIERR_UNSUPPORTED
    }

    /// HRESULT (LPDIENUMEFFECTSCALLBACKA callback, LPVOID pvRef, DWORD dwEffType). Wine:
    /// device.c dinput_device_EnumEffects: GetEffectInfo answers DIERR_DEVICENOTREG for each
    /// effect of a device without force feedback, so nothing is enumerated.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_EnumEffects
    #[win32_derive::dllexport]
    pub fn EnumEffects(
        _ctx: &mut Context,
        _this: u32,
        lpCallback: u32,
        _pvRef: u32,
        _dwEffType: u32,
    ) -> u32 {
        crate::wine_noop!("dlls/dinput/device.c dinput_device_EnumEffects");
        if lpCallback == 0 {
            return DIERR_INVALIDPARAM;
        }
        DI_OK
    }

    /// HRESULT (LPDIEFFECTINFOA pdei, REFGUID rguid). Wine: device.c dinput_device_GetEffectInfo
    /// (ansi.c checks the A size): DIERR_DEVICENOTREG without force feedback.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_GetEffectInfo
    #[win32_derive::dllexport]
    pub fn GetEffectInfo(ctx: &mut Context, _this: u32, pdei: u32, _rguid: u32) -> u32 {
        crate::wine_noop!("dlls/dinput/device.c dinput_device_GetEffectInfo");
        if pdei == 0 {
            return E_POINTER;
        }
        if ctx.memory.read::<u32>(pdei) != DIEFFECTINFOA_SIZE {
            return DIERR_INVALIDPARAM;
        }
        DIERR_DEVICENOTREG
    }

    /// HRESULT (LPDWORD pdwOut). Wine: device.c dinput_device_GetForceFeedbackState: 0 and
    /// DIERR_UNSUPPORTED without force feedback.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_GetForceFeedbackState
    #[win32_derive::dllexport]
    pub fn GetForceFeedbackState(ctx: &mut Context, _this: u32, pdwOut: u32) -> u32 {
        if pdwOut == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<u32>(pdwOut, 0);
        DIERR_UNSUPPORTED
    }

    /// HRESULT (DWORD dwFlags). Wine: device.c dinput_device_SendForceFeedbackCommand: an
    /// unknown command is DIERR_INVALIDPARAM, a known one DIERR_UNSUPPORTED without force
    /// feedback.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_SendForceFeedbackCommand
    #[win32_derive::dllexport]
    pub fn SendForceFeedbackCommand(_ctx: &mut Context, _this: u32, dwFlags: u32) -> u32 {
        crate::wine_noop!("dlls/dinput/device.c dinput_device_SendForceFeedbackCommand");
        // DISFFC_RESET, STOPALL, PAUSE, CONTINUE, SETACTUATORSON, SETACTUATORSOFF.
        if ![0x01, 0x02, 0x04, 0x08, 0x10, 0x20].contains(&dwFlags) {
            return DIERR_INVALIDPARAM;
        }
        DIERR_UNSUPPORTED
    }

    /// HRESULT (LPDIENUMCREATEDEFFECTOBJECTSCALLBACK callback, LPVOID pvRef, DWORD fl). Wine:
    /// device.c dinput_device_EnumCreatedEffectObjects: no effects without force feedback.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_EnumCreatedEffectObjects
    #[win32_derive::dllexport]
    pub fn EnumCreatedEffectObjects(
        _ctx: &mut Context,
        _this: u32,
        lpCallback: u32,
        _pvRef: u32,
        fl: u32,
    ) -> u32 {
        crate::wine_noop!("dlls/dinput/device.c dinput_device_EnumCreatedEffectObjects");
        if lpCallback == 0 || fl != 0 {
            return DIERR_INVALIDPARAM;
        }
        DI_OK
    }

    /// HRESULT (LPDIEFFESCAPE pesc). Wine: device.c dinput_device_Escape returns
    /// DIERR_UNSUPPORTED.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_Escape
    #[win32_derive::dllexport]
    pub fn Escape(_ctx: &mut Context, _this: u32, _pesc: u32) -> u32 {
        DIERR_UNSUPPORTED
    }

    #[win32_derive::dllexport]
    pub fn Poll(_ctx: &mut Context, _this: u32) -> u32 {
        DI_OK
    }

    /// HRESULT (DWORD cbObjectData, LPCDIDEVICEOBJECTDATA rgdod, LPDWORD pdwInOut, DWORD fl).
    /// Wine: device.c dinput_device_SendDeviceData, a FIXME stub returning DI_OK. The same
    /// (keyboards and mice take no output data here), reported.
    // provenance: wine-informed dlls/dinput/device.c dinput_device_SendDeviceData
    #[win32_derive::dllexport]
    pub fn SendDeviceData(
        _ctx: &mut Context,
        this: u32,
        _cbObjectData: u32,
        _rgdod: u32,
        _pdwInOut: u32,
        _fl: u32,
    ) -> u32 {
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice::SendDeviceData: nothing sent (DI_OK, as Wine's stub)"
        );
        log::trace!("IDirectInputDevice::SendDeviceData({this:#x})");
        DI_OK
    }
}

/// HRESULT (HINSTANCE hinst; DWORD dwVersion; REFIID riidltf; LPVOID *ppvOut; LPUNKNOWN punkOuter):
/// an IDirectInput7 object (dinput7.rs), for IDirectInputA/W, 2A/W and 7A/W.
// Wine: dlls/dinput/dinput.c DirectInputCreateEx
#[win32_derive::dllexport]
pub fn DirectInputCreateEx(
    ctx: &mut Context,
    hinst: u32,
    dwVersion: u32,
    riidltf: u32,
    ppvOut: u32,
    punkOuter: u32,
) -> u32 {
    crate::dinput7::create_ex(ctx, hinst, dwVersion, riidltf, ppvOut, punkOuter)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GetObjectInfo as Wine's keyboard.c/mouse.c enumerate objects: keys by DIK code (offset
    /// or ID), mouse axes then buttons; the A structure's sizes only.
    // provenance: wine-data dlls/dinput/keyboard.c, mouse.c (expected object tables) (LGPL-2.1-or-later)
    #[test]
    fn object_table_like_wine() {
        let keys = objects(DeviceKind::Keyboard);
        let esc = keys.iter().find(|o| o.ofs == 0x01).unwrap();
        assert_eq!(esc.ty, 0x04 | (0x01 << 8));
        assert_eq!(esc.guid, GUID_KEY);
        let mouse = objects(DeviceKind::Mouse);
        assert_eq!(mouse.len(), 8);
        assert_eq!(
            (mouse[2].ofs, mouse[2].ty, mouse[2].name.as_str()),
            (8, 0x01 | (2 << 8), "Wheel")
        );
        assert_eq!(
            (mouse[3].ofs, mouse[3].ty, mouse[3].name.as_str()),
            (12, 0x04 | (3 << 8), "Button 0")
        );
    }

    /// DI_BUFFEROVERFLOW only for a DirectInput 8 device (Wine's dwVersion == 0x0800).
    #[test]
    fn overflow_result_by_version() {
        use IDirectInputDevice::data_result;
        assert_eq!(data_result(true, false), DI_BUFFEROVERFLOW);
        assert_eq!(data_result(true, true), DI_OK);
        assert_eq!(data_result(false, false), DI_OK);
    }

    /// A tap, then Acquire again on the acquired device (some programs acquire before every
    /// read): the next read still sees the tap. Acquired anew (after Unacquire), it doesn't.
    #[test]
    fn repeat_acquire_keeps_latch() {
        let mut input = user32::Input::default();
        let mut device = Device {
            kind: DeviceKind::Keyboard,
            acquired: false,
            legacy: false,
            latch: Default::default(),
            event: 0,
            data_format: None,
        };
        assert_eq!(device.acquire(&input), DI_OK);
        let key = host::KeyMessage {
            scancode: 0x1e,
            vkey: b'A',
            extended: false,
            repeat: false,
            time: None,
        };
        input.on_key(&key, true);
        input.on_key(&key, false);
        // Wine: device.c:483-484, a repeat Acquire is DI_NOEFFECT.
        assert_eq!(device.acquire(&input), DI_NOEFFECT);
        let now = host::host().time();
        assert_eq!(device.latch.read(&input, now)[0x1e], user32::KEY_DOWN);
        input.on_key(&key, true);
        input.on_key(&key, false);
        device.acquired = false; // Unacquire
        device.acquire(&input);
        assert_eq!(device.latch.read(&input, now)[0x1e], 0);
    }

    /// GetCapabilities and GetDeviceInfo check their structure as Wine's device.c and ansi.c do
    /// (tests/joystick8.c): NULL is E_POINTER; a dwSize that isn't one of the structure's sizes
    /// is DIERR_INVALIDPARAM, nothing written; the sizes it knows are filled up to dwSize. A
    /// structure running past the guest memory fails (it sliced past the memory: dwSize was
    /// clamped, not checked).
    #[test]
    fn caps_and_info_sizes() {
        let mut ctx = crate::test_util::context();
        let this = 0xD1_0000; // no device: the keyboard
        let at = 0x2000;
        let end = ctx.memory.bytes.len() as u32;
        use IDirectInputDevice::{GetCapabilities, GetDeviceInfo, GetDeviceState};
        assert_eq!(GetCapabilities(&mut ctx, this, 0), E_POINTER);
        assert_eq!(GetDeviceInfo(&mut ctx, this, 0), E_POINTER);
        assert_eq!(GetDeviceState(&mut ctx, this, 256, 0), DIERR_INVALIDPARAM);
        for size in [0, 23, 25, 43, 45, 0xffff_ffff] {
            ctx.memory.write::<u32>(at, size);
            ctx.memory.write::<u32>(at + 4, 0x5a5a_5a5a);
            assert_eq!(
                GetCapabilities(&mut ctx, this, at),
                DIERR_INVALIDPARAM,
                "{size}"
            );
            assert_eq!(ctx.memory.read::<u32>(at + 4), 0x5a5a_5a5a);
        }
        for size in [
            0,
            4,
            559,
            561,
            579,
            581,
            1079,
            1081,
            1099,
            1101,
            0xffff_ffff,
        ] {
            ctx.memory.write::<u32>(at, size);
            assert_eq!(
                GetDeviceInfo(&mut ctx, this, at),
                DIERR_INVALIDPARAM,
                "{size}"
            );
        }
        // DIDEVCAPS_DX3 (24, older programs) and DIDEVCAPS (44): nothing past dwSize written.
        for size in [24, 44] {
            ctx.memory.write::<u32>(at + size, 0x5a5a_5a5a);
            ctx.memory.write::<u32>(at, size);
            assert_eq!(GetCapabilities(&mut ctx, this, at), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(at + size), 0x5a5a_5a5a);
            assert_eq!(ctx.memory.read::<u32>(at + 16), 128); // dwButtons
            assert_eq!(ctx.memory.read::<u32>(at), size);
            assert_eq!(ctx.memory.read::<u32>(at + 4), 1); // DIDC_ATTACHED
        }
        // DX3's sizes (older programs pass them) and the full ones, A and W (Wine's ansi.c and
        // device.c; tests/joystick8.c checks DIDEVICEINSTANCE_DX3W succeeds): the layout by size,
        // nothing written past dwSize.
        for size in [560, 580] {
            ctx.memory.write::<u32>(at + size, 0x5a5a_5a5a);
            ctx.memory.write::<u32>(at, size);
            assert_eq!(GetDeviceInfo(&mut ctx, this, at), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(at), size);
            assert_eq!(ctx.memory.read::<[u8; 9]>(at + 40), *b"Keyboard\0");
            assert_eq!(ctx.memory.read::<[u8; 9]>(at + 300), *b"Keyboard\0");
            assert_eq!(ctx.memory.read::<u32>(at + size), 0x5a5a_5a5a);
        }
        assert_eq!(ctx.memory.read::<u32>(at + 576), 0x0006_0001); // wUsagePage 1, wUsage 6
        for size in [1080, 1100] {
            ctx.memory.write::<u32>(at + size, 0x5a5a_5a5a);
            ctx.memory.write::<u32>(at, size);
            assert_eq!(GetDeviceInfo(&mut ctx, this, at), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(at), size);
            assert_eq!(
                ctx.memory.read::<[u16; 4]>(at + 40),
                [b'K' as u16, b'e' as u16, b'y' as u16, b'b' as u16]
            );
            assert_eq!(ctx.memory.read::<[u16; 2]>(at + 560 + 14), [b'd' as u16, 0]);
            assert_eq!(ctx.memory.read::<u32>(at + size), 0x5a5a_5a5a);
        }
        assert_eq!(ctx.memory.read::<u32>(at + 1096), 0x0006_0001);
        // dwSize readable, the rest past the memory: fails, as Windows faults.
        ctx.memory.write::<u32>(end - 8, 44);
        crate::kernel32::set_last_error(0);
        assert_eq!(GetCapabilities(&mut ctx, this, end - 8), E_POINTER);
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 998);
        ctx.memory.write::<u32>(end - 8, 580);
        assert_eq!(GetDeviceInfo(&mut ctx, this, end - 8), E_POINTER);
        assert_eq!(GetCapabilities(&mut ctx, this, end + 0x100), E_POINTER);
    }

    /// Regression test for the lock-rank inversion (`user32::STATE` 35 -> `dinput::STATE` 34)
    /// when `user32::input` calls `dinput::event_mapped` while holding `user32::lock()`.
    #[test]
    fn nolock_dinput_event_mapped_under_user32_lock() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::nolock_dinput_event_mapped_under_user32_lock"
            ),
            || {
                let mut ctx = crate::test_util::context_with(0x2_0000);
                let dev = 0xD1_4000;
                lock().devices.insert(
                    dev,
                    Device {
                        kind: DeviceKind::Keyboard,
                        acquired: false,
                        legacy: false,
                        latch: user32::KeyLatch::default(),
                        event: 0,
                        data_format: None,
                    },
                );
                // Custom format mapping only DIK_D (0x20) at ofs 2.
                const GUID_KEY_AT: u32 = 0x1000;
                const OBJS: u32 = 0x1100;
                const DF: u32 = 0x1200;
                const DIDFT_BUTTON: u32 = 0x0c;
                ctx.memory
                    .write::<[u8; 16]>(GUID_KEY_AT, guid_bytes(&GUID_KEY));
                ctx.memory
                    .write::<[u32; 4]>(OBJS, [GUID_KEY_AT, 2, DIDFT_BUTTON | (0x20 << 8), 0]);
                ctx.memory.write::<[u32; 6]>(DF, [24, 16, 1, 4, 1, OBJS]);
                assert_eq!(IDirectInputDevice::SetDataFormat(&mut ctx, dev, DF), DI_OK);
                assert_eq!(IDirectInputDevice::Acquire(&mut ctx, dev), DI_OK);

                // Calling user32::input::on_key while holding user32::lock() (rank 35) must not
                // trip lock_audit (rank 35 -> 34) and must filter unmapped keys.
                {
                    let mut u32_st = user32::lock();
                    u32_st.input.set_buffer_size(true, 16);
                    u32_st.input.on_key(
                        &host::KeyMessage {
                            scancode: 0x1e, // DIK_A (unmapped)
                            vkey: b'A',
                            extended: false,
                            repeat: false,
                            time: Some(10),
                        },
                        true,
                    );
                    u32_st.input.on_key(
                        &host::KeyMessage {
                            scancode: 0x20, // DIK_D (mapped)
                            vkey: b'D',
                            extended: false,
                            repeat: false,
                            time: Some(11),
                        },
                        true,
                    );
                    assert!(!event_mapped(true, 0x1e));
                    assert!(event_mapped(true, 0x20));
                    let (ev, _) = u32_st.input.take_events(true, 8, false, false);
                    assert_eq!(ev.len(), 1);
                    assert_eq!(ev[0].ofs, 0x20);
                }

                // Parallel stress: GetDeviceState (rank 34 -> 35) concurrent with user32::lock()
                // -> input.on_key (rank 35 -> lock-free event_mapped) must never deadlock.
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let stop2 = stop.clone();
                let t = std::thread::spawn(move || {
                    while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                        let mut u32_st = user32::lock();
                        u32_st.input.on_key(
                            &host::KeyMessage {
                                scancode: 0x20,
                                vkey: b'D',
                                extended: false,
                                repeat: false,
                                time: Some(12),
                            },
                            true,
                        );
                    }
                });
                const STATE: u32 = 0x1300;
                for _ in 0..200 {
                    assert_eq!(
                        IDirectInputDevice::GetDeviceState(&mut ctx, dev, 4, STATE),
                        DI_OK
                    );
                }
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                t.join().unwrap();

                // Releasing the device restores open event mapping.
                assert_eq!(IDirectInputDevice::Release(&mut ctx, dev), 0);
                assert!(event_mapped(true, 0x1e));
            },
        );
    }
}

#[cfg(test)]
#[path = "dinput_qi_tests.rs"]
mod qi_tests;

#[cfg(test)]
#[path = "dinput_createw_tests.rs"]
mod createw_tests;

#[cfg(test)]
#[path = "dinput_dataformat_tests.rs"]
mod dataformat_tests;

#[cfg(test)]
#[path = "dinput_mouse_inst_tests.rs"]
mod mouse_inst_tests;

#[cfg(test)]
#[path = "dinput_buffered_format_tests.rs"]
mod buffered_format_tests;

#[cfg(test)]
#[path = "dinput_set_data_format_tests.rs"]
mod set_data_format_tests;
