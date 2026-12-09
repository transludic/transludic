// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// objects' key and mouse object tables, input_guid's GUIDs and constants, and the
// object_table_like_wine test carry data from Wine (dlls/dinput/keyboard.c, mouse.c,
// include/dinput.h; LGPL-2.1-or-later); the rest is Apache-2.0.
//! DirectInput keyboard and mouse.
//!
//! Device state comes from the shared input state in user32, which the host
//! message pump keeps up to date; see user32::input.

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
/// DIPROP_SCANCODE: a key's scan code (DIPROPDWORD).
const DIPROP_SCANCODE: u32 = 21;
/// DIPROPHEADER::dwObj and dwHow, and the dwHow values that select one key.
const DIPROPHEADER_DWOBJ: u32 = 8;
const DIPROPHEADER_DWHOW: u32 = 12;
const DIPH_BYOFFSET: u32 = 1;
const DIPH_BYID: u32 = 2;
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
}

#[derive(Default)]
pub struct State {
    /// Maps an IDirectInputDevice interface pointer to the device it represents.
    pub devices: HashMap<u32, Device>,
    /// DirectInput 8 objects handed out for DirectInputCreateA (DirectInput 3 to 7): their
    /// devices report the older device types, as Wine's dinput does for a version below 0x800.
    pub legacy: std::collections::HashSet<u32>,
}

impl Device {
    /// Acquire: a device that becomes acquired starts its latch from the presses so far; one
    /// already acquired keeps it (see IDirectInputDevice::Acquire).
    pub fn acquire(&mut self, input: &user32::Input) {
        if !self.acquired {
            self.latch.sync(input);
            self.acquired = true;
        }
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

static STATE: Mutex<Option<State>> = Mutex::new(None);
type Lock = LockedState<State>;

pub(crate) fn lock() -> Lock {
    LockedState::from_or_init(&STATE, Default::default)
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

#[win32_derive::dllexport]
pub fn DirectInputCreateA(
    ctx: &mut Context,
    _hinst: u32,
    _dwVersion: u32,
    ppDI: u32,
    _punkOuter: u32,
) -> u32 {
    let ptr = IDirectInput::new(ctx);
    ctx.memory.write::<u32>(ppDI, ptr);
    DI_OK
}

const E_POINTER: u32 = 0x80004003;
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
    ofs: u32,
    /// DIDFT_* | DIDFT_MAKEINSTANCE(n).
    ty: u32,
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
        match unsafe { VTABLE } {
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
        crate::faked::qi_any(
            &ctx.memory,
            "dinput",
            "IDirectInput",
            riid,
            &[
                "IDirectInputA",
                "IDirectInputW",
                "IDirectInput2A",
                "IDirectInput2W",
                "IDirectInput7A",
                "IDirectInput7W",
            ],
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
        match unsafe { VTABLE } {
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
        if let Some(device) = lock().devices.get_mut(&this) {
            device.acquired = acquired;
        }
    }

    /// IDirectInputDevice(2/7)A: this object (its vtable has IDirectInputDevice2's methods).
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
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
                "IDirectInputDevice7A",
                "IDirectInputDevice7W",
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

    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        lock().devices.remove(&this);
        0
    }

    /// DIDEVCAPS { dwSize, dwFlags, dwDevType, dwAxes, dwButtons, dwPOVs, ... }: an attached
    /// keyboard (LEGACY_DEVTYPE_KEYBOARD, 128 keys) or mouse (LEGACY_DEVTYPE_MOUSE, 3 axes, 4
    /// buttons).
    // Wine: dlls/dinput/device.c dinput_device_GetCapabilities (dwDevType by the object's version:
    // keyboard.c, mouse.c)
    #[win32_derive::dllexport]
    pub fn GetCapabilities(ctx: &mut Context, this: u32, lpCaps: u32) -> u32 {
        let size = ctx.memory.read::<u32>(lpCaps).clamp(8, 44);
        ctx.memory[lpCaps + 4..][..size as usize - 4].fill(0);
        let (ty, axes, buttons) = match device(this).0 {
            DeviceKind::Keyboard => (LEGACY_DEVTYPE_KEYBOARD, 0, 128),
            DeviceKind::Mouse => (LEGACY_DEVTYPE_MOUSE, 3, 4),
        };
        // DIDC_ATTACHED
        for (off, v) in [(4, 1), (8, ty), (12, axes), (16, buttons)] {
            if off + 4 <= size {
                ctx.memory.write::<u32>(lpCaps + off, v);
            }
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
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn GetProperty(ctx: &mut Context, this: u32, rguidProp: u32, pdiph: u32) -> u32 {
        if rguidProp == DIPROP_KEYNAME || rguidProp == DIPROP_SCANCODE {
            return key_property(ctx, this, rguidProp, pdiph);
        }
        if rguidProp != DIPROP_BUFFERSIZE {
            log::warn!("dinput GetProperty: unhandled property {rguidProp:#x}");
            return DIERR_INVALIDPARAM;
        }
        let (kind, _) = device(this);
        let size = user32::state()
            .input
            .borrow()
            .buffer_size(kind == DeviceKind::Keyboard);
        ctx.memory
            .write::<u32>(pdiph + DIPROPDWORD_DWDATA, size as u32);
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
        user32::state()
            .input
            .borrow_mut()
            .set_buffer_size(kind == DeviceKind::Keyboard, size as usize);
        DI_OK
    }

    #[win32_derive::dllexport]
    // Wine: dlls/dinput/device.c dinput_device_Acquire (an acquired device is left as it is),
    // keyboard.c keyboard_acquire/keyboard_unacquire (the device sees keys only while acquired):
    // the latch starts from the presses so far when the device becomes acquired, not at a repeat
    // Acquire, which some programs make before every read. (Wine returns DI_NOEFFECT for that
    // repeat; this returns DI_OK as before.)
    pub fn Acquire(_ctx: &mut Context, this: u32) -> u32 {
        if let Some(device) = lock().devices.get_mut(&this) {
            device.acquire(&user32::state().input.borrow());
        }
        if device(this).0 == DeviceKind::Mouse {
            user32::state().input.borrow_mut().mouse.dinput = true;
        }
        DI_OK
    }

    #[win32_derive::dllexport]
    pub fn Unacquire(_ctx: &mut Context, this: u32) -> u32 {
        set_acquired(this, false);
        if device(this).0 == DeviceKind::Mouse {
            user32::state().input.borrow_mut().mouse.dinput = false;
        }
        DI_OK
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
        let (kind, acquired) = device(this);
        if !acquired {
            return DIERR_NOTACQUIRED;
        }
        user32::pump_host_input();

        // cbData comes straight from the app; a garbage value would otherwise
        // ask for a multi-gigabyte allocation.
        let len = match kind {
            DeviceKind::Keyboard => 256,
            // DIMOUSESTATE: lX, lY, lZ, then four buttons (DIMOUSESTATE2: eight).
            DeviceKind::Mouse if cbData as usize == DIMOUSESTATE2_SIZE => DIMOUSESTATE2_SIZE,
            DeviceKind::Mouse => DIMOUSESTATE_SIZE,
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
        let mut input = user32::state().input.borrow_mut();
        match kind {
            DeviceKind::Keyboard => {
                let state = match lock().devices.get_mut(&this) {
                    Some(device) => device.latch.read(&input, host::host().time()),
                    None => *input.dik_state(),
                };
                for (byte, key) in buf.iter_mut().zip(state.iter()) {
                    *byte = *key;
                }
            }
            DeviceKind::Mouse => {
                let ((dx, dy), buttons) = input.mouse.take_state();
                // DIMOUSESTATE: lX, lY, lZ, then rgbButtons.
                for (ofs, value) in [(0, dx), (4, dy), (8, 0)] {
                    if ofs + 4 <= len {
                        buf[ofs..ofs + 4].copy_from_slice(&value.to_le_bytes());
                    }
                }
                for (index, &button) in buttons.iter().enumerate() {
                    if 12 + index < len {
                        buf[12 + index] = button;
                    }
                }
            }
        }
        drop(input);
        ctx.memory[lpvData..][..len].copy_from_slice(&buf);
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

        // A null array means the caller wants the pending events discarded,
        // or, with DIGDD_PEEK, just counted.
        let capacity = if rgdod == 0 {
            usize::MAX
        } else {
            ctx.memory.read::<u32>(pdwInOut) as usize
        };
        let peek = dwFlags & DIGDD_PEEK != 0;
        static SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
        let bit = 1 << (kind == DeviceKind::Mouse) as u8;
        if SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
            log::info!("dinput: the program reads the {kind:?} with GetDeviceData");
        }
        // Wine: dlls/dinput/device.c dinput_device_GetDeviceData returns every queued event that
        // fits; a read into an array here ends before a tap's release (user32 tap_split), which
        // the next read returns. A flush (null array) takes them all.
        let (events, overflowed) = user32::state().input.borrow_mut().take_events(
            kind == DeviceKind::Keyboard,
            capacity,
            peek,
            rgdod != 0,
        );

        if rgdod != 0 {
            for (i, event) in events.iter().enumerate() {
                // The stride comes from the caller rather than from the struct,
                // in case it passes the larger DirectInput 8 version.
                let addr = rgdod + i as u32 * cbObjectData;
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

    #[win32_derive::dllexport]
    pub fn SetDataFormat(_ctx: &mut Context, _this: u32, _lpdf: u32) -> u32 {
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

    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(_ctx: &mut Context, _this: u32, _hwnd: u32, _dwFlags: u32) -> u32 {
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
    /// tszProductName[260], ... }: the system keyboard or mouse.
    #[win32_derive::dllexport]
    pub fn GetDeviceInfo(ctx: &mut Context, this: u32, pdidi: u32) -> u32 {
        let size = ctx.memory.read::<u32>(pdidi).clamp(4, 580);
        ctx.memory[pdidi + 4..][..size as usize - 4].fill(0);
        let (guid, ty, name) = match device(this).0 {
            DeviceKind::Keyboard => (GUID_SysKeyboard, 3 | (1 << 8), &b"Keyboard"[..]),
            DeviceKind::Mouse => (GUID_SysMouse, 2 | (1 << 8), &b"Mouse"[..]),
        };
        if size >= 44 {
            // guidInstance and guidProduct: the device's GUID.
            let (d1, d2, d3, d4) = guid.0;
            for at in [pdidi + 4, pdidi + 20] {
                ctx.memory.write::<u32>(at, d1);
                ctx.memory.write::<u16>(at + 4, d2);
                ctx.memory.write::<u16>(at + 6, d3);
                ctx.memory[at + 8..][..8].copy_from_slice(&d4);
            }
            ctx.memory.write::<u32>(pdidi + 36, ty);
        }
        if size >= 40 + 260 + 260 {
            ctx.memory[pdidi + 40..][..name.len()].copy_from_slice(name);
            ctx.memory[pdidi + 300..][..name.len()].copy_from_slice(name);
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
        };
        device.acquire(&input);
        let key = host::KeyMessage {
            scancode: 0x1e,
            vkey: b'A',
            extended: false,
            repeat: false,
            time: None,
        };
        input.on_key(&key, true);
        input.on_key(&key, false);
        device.acquire(&input);
        let now = host::host().time();
        assert_eq!(device.latch.read(&input, now)[0x1e], user32::KEY_DOWN);
        input.on_key(&key, true);
        input.on_key(&key, false);
        device.acquired = false; // Unacquire
        device.acquire(&input);
        assert_eq!(device.latch.read(&input, now)[0x1e], 0);
    }
}
