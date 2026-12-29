//! DirectInput 8 (DirectInput8Create): IDirectInput8 and IDirectInputDevice8 for the system
//! keyboard and mouse. A device is registered with dinput.rs, whose methods serve the calls the
//! two versions share (state, buffered data, properties, acquisition). Interface layouts are
//! generated from Wine's include/dinput.h (deusex-web hitmanbm/gen_com.py). Action maps:
//! dinput8_semantics.rs; the keyboard and the mouse have no force feedback.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::{
    com::{self, com_methods, note},
    ddraw::GUID,
    dinput::{self, DeviceKind, GUID_SysKeyboard, GUID_SysMouse},
    kernel32,
};

const DLL: &str = "dinput8";

const S_OK: u32 = 0;
const E_POINTER: u32 = 0x8000_4003;
/// DIERR_UNSUPPORTED is E_NOTIMPL (include/dinput.h).
const DIERR_UNSUPPORTED: u32 = 0x8000_4001;

/// DI8DEVTYPE_KEYBOARD with DI8DEVTYPEKEYBOARD_PCENH, DI8DEVTYPE_MOUSE with
/// DI8DEVTYPEMOUSE_TRADITIONAL.
const DEVTYPE_KEYBOARD: u32 = 0x13 | (4 << 8);
const DEVTYPE_MOUSE: u32 = 0x12 | (2 << 8);

pub(crate) fn guid_bytes(g: &GUID) -> [u8; 16] {
    let (a, b, c, d) = g.0;
    let mut out = [0u8; 16];
    out[..4].copy_from_slice(&a.to_le_bytes());
    out[4..6].copy_from_slice(&b.to_le_bytes());
    out[6..8].copy_from_slice(&c.to_le_bytes());
    out[8..].copy_from_slice(&d);
    out
}

/// Reference counts of the objects made here (IDirectInput8 and IDirectInputDevice8), by
/// interface pointer: 1 when made, one more per AddRef or QueryInterface, one less per Release.
static REFS: std::sync::Mutex<Option<std::collections::HashMap<u32, u32>>> =
    std::sync::Mutex::new(None);

fn refs<T>(f: impl FnOnce(&mut std::collections::HashMap<u32, u32>) -> T) -> T {
    f(REFS.lock().unwrap().get_or_insert_default())
}

/// A new object starts with one reference.
fn made(this: u32) -> u32 {
    refs(|r| r.insert(this, 1));
    this
}

fn add_ref(this: u32) -> u32 {
    refs(|r| {
        let n = r.entry(this).or_insert(0);
        *n += 1;
        *n
    })
}

/// The references left; at 0 the object is forgotten (and the caller releases what it holds).
fn release(this: u32) -> u32 {
    refs(|r| match r.get_mut(&this) {
        Some(n) if *n > 1 => {
            *n -= 1;
            *n
        }
        Some(_) => {
            r.remove(&this);
            0
        }
        None => {
            log::warn!("dinput8: Release of {this:#x}, which has no references");
            0
        }
    })
}

/// A device's dwDevType: DI8DEVTYPE_*, or DIDEVTYPE_* for a device of a DirectInput 3-7 object
/// (`legacy`, see dinput::State::legacy), as Wine's dinput reports by the object's version.
fn devtype(kind: DeviceKind, legacy: bool) -> u32 {
    match (kind, legacy) {
        (DeviceKind::Keyboard, false) => DEVTYPE_KEYBOARD,
        (DeviceKind::Mouse, false) => DEVTYPE_MOUSE,
        (DeviceKind::Keyboard, true) => dinput::LEGACY_DEVTYPE_KEYBOARD,
        (DeviceKind::Mouse, true) => dinput::LEGACY_DEVTYPE_MOUSE,
    }
}

fn device_kind(this: u32) -> DeviceKind {
    dinput::IDirectInputDevice::device(this).0
}

/// The DIDEVICEINSTANCE at `at`, of the size its dwSize gives (dinput::device_instance_bytes:
/// A's 580 or 560, W's 1100 or 1080).
fn device_instance(ctx: &mut Context, at: u32, kind: DeviceKind, legacy: bool) {
    let (guid, devtype, name, usage): (&GUID, u32, &[u8], u32) = match kind {
        DeviceKind::Keyboard => (
            &GUID_SysKeyboard,
            devtype(kind, legacy),
            b"Keyboard",
            0x0006_0001,
        ),
        DeviceKind::Mouse => (&GUID_SysMouse, devtype(kind, legacy), b"Mouse", 0x0002_0001),
    };
    let size = crate::Ptr::<u32>::new(at).read(&ctx.memory).unwrap_or(0);
    // (`at` is EnumDevices' heap block of 580, or GetDeviceInfo's checked structure: a size or
    // range that isn't one is logged, nothing written.)
    let Some(buf) = dinput::device_instance_bytes(size, guid, devtype, name, usage) else {
        log::error!("DIDEVICEINSTANCE at {at:#x}: dwSize {size}");
        return;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, at, &buf) {
        log::error!("DIDEVICEINSTANCE at {at:#x}: not guest memory");
    }
}

/// E_NOINTERFACE (DIERR_NOINTERFACE).
const E_NOINTERFACE: u32 = 0x8000_4002;

/// Clear a program's out pointer at `at`, all of its size: our objects are below 4 GB, so a later
/// store of the low half leaves it whole. False if it can't be written.
fn clear_out(ctx: &mut Context, at: u32) -> bool {
    let size = crate::guest::ptr_size(ctx) as usize;
    crate::guest::write_user(&mut ctx.memory, at, [0u8; 8].get(..size).unwrap_or(&[]))
}

/// A QueryInterface answer: S_OK with `this` (one more reference) for the `ok` interfaces,
/// those in `a_for_w` also logged as a fake (the W interface gets this ANSI object: the methods
/// that take strings or W structures would misread them); E_NOINTERFACE with `*ppv` cleared
/// otherwise, logged as a refused interface unless Windows refuses it too (`windows_refuses`).
/// A NULL riid or ppv is E_POINTER (an unreadable riid also, reported as a bad pointer).
// Wine: dlls/dinput/dinput.c dinput7_QueryInterface (NULL iid or out: E_POINTER; *out = NULL
// first) and dlls/dinput/device.c dinput_device_QueryInterface (E_NOINTERFACE otherwise).
fn query(
    ctx: &mut Context,
    this: u32,
    (riid, ppv): (u32, u32),
    iface: &str,
    ok: &[&str],
    a_for_w: &[&str],
    windows_refuses: &[&str],
) -> u32 {
    if riid == 0 || ppv == 0 {
        return E_POINTER;
    }
    let Some(g) = crate::Ptr::<[u8; 16]>::new(riid).read(&ctx.memory) else {
        crate::guest::bad_pointer("dinput8 QueryInterface", riid);
        return E_POINTER;
    };
    if !clear_out(ctx, ppv) {
        crate::guest::bad_pointer("dinput8 QueryInterface", ppv);
        return E_POINTER;
    }
    let name = crate::faked::guid_name(&g).map(|n| n.strip_prefix("IID_").unwrap_or(n));
    match name {
        Some(n) if n == "IUnknown" || ok.contains(&n) || a_for_w.contains(&n) => {
            if a_for_w.contains(&n) {
                crate::faked::hit_dyn(
                    "qi",
                    "dinput",
                    &format!("{iface}::QueryInterface(IID_{n}) answered with the ANSI interface"),
                );
            }
            add_ref(this);
            ctx.memory.write::<u32>(ppv, this);
            S_OK
        }
        Some(n) if windows_refuses.contains(&n) => {
            log::info!("dinput8: {iface}::QueryInterface(IID_{n}): E_NOINTERFACE, as Windows");
            E_NOINTERFACE
        }
        _ => {
            crate::faked::qi_refused(&ctx.memory, "dinput", iface, riid);
            E_NOINTERFACE
        }
    }
}

/// HRESULT (HINSTANCE hinst; DWORD dwVersion; REFIID riidltf; LPVOID *ppvOut; LPUNKNOWN
/// punkOuter).
// Wine: dlls/dinput/dinput.c DirectInput8Create: a NULL out is E_POINTER; an iid other than
// IDirectInput8A/W or IUnknown is DIERR_NOINTERFACE with *out NULL; then Initialize(hinst,
// version), whose failure is returned with *out NULL; an outer unknown gives DI_OK with *out
// NULL (tests/dinput.c test_DirectInput8Create).
#[win32_derive::dllexport]
pub fn DirectInput8Create(
    ctx: &mut Context,
    hinst: u32,
    dwVersion: u32,
    riidltf: u32,
    ppvOut: u32,
    punkOuter: u32,
) -> u32 {
    note("DirectInput8Create");
    log::info!("dinput8: DirectInput8Create(version {dwVersion:#x})");
    if ppvOut == 0 {
        return E_POINTER;
    }
    let Some(g) = crate::Ptr::<[u8; 16]>::new(riidltf).read(&ctx.memory) else {
        if riidltf != 0 {
            crate::guest::bad_pointer("DirectInput8Create", riidltf);
        }
        return E_POINTER;
    };
    if !clear_out(ctx, ppvOut) {
        crate::guest::bad_pointer("DirectInput8Create", ppvOut);
        return E_POINTER;
    }
    let name = crate::faked::guid_name(&g).map(|n| n.strip_prefix("IID_").unwrap_or(n));
    if !matches!(name, Some("IDirectInput8A" | "IDirectInput8W" | "IUnknown")) {
        return E_NOINTERFACE;
    }
    if name == Some("IDirectInput8W") {
        crate::faked::faked!(
            kind: "qi",
            "dinput",
            "DirectInput8Create(IID_IDirectInput8W) answered with the ANSI interface"
        );
    }
    if punkOuter != 0 {
        return S_OK;
    }
    let hr = IDirectInput8::Initialize(ctx, 0, hinst, dwVersion);
    if hr != S_OK {
        return hr;
    }
    let di = IDirectInput8::new(ctx);
    ctx.memory.write::<u32>(ppvOut, di);
    S_OK
}

// Interfaces: generated by deusex-web hitmanbm/gen_com.py from Wine's include/dinput.h.

/// IDirectInput8A: 11 methods.
pub mod IDirectInput8 {
    use super::*;

    com_methods!(
        "IDirectInput8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateDevice",
            "EnumDevices",
            "GetDeviceStatus",
            "RunControlPanel",
            "Initialize",
            "FindDevice",
            "EnumDevicesBySemantics",
            "ConfigureDevices",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        made(com::new_object_ptr(
            ctx,
            DLL,
            std::ptr::addr_of_mut!(VTABLE),
            EXPORTS,
        ))
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    // Wine: dlls/dinput/dinput.c dinput7_QueryInterface. DirectInput 8's object (dinput8.dll,
    // DIRECTINPUT_VERSION 0x800) answers IDirectInput8A/W and IUnknown; DirectInputCreateA's
    // (here an IDirectInput8 marked legacy: dinput.rs) answers IDirectInputA/W, 2A/W and 7A/W
    // and refuses IDirectInput8A/W (tests/dinput.c test_QueryInterface). IDirectInputJoyConfig8
    // isn't here (refused and logged; Windows and Wine have it).
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectInput8::QueryInterface");
        let legacy = dinput::lock().legacy.contains(&this);
        let (ok, a_for_w, refuses): (&[&str], &[&str], &[&str]) = if legacy {
            (
                &["IDirectInputA", "IDirectInput2A", "IDirectInput7A"],
                &["IDirectInputW", "IDirectInput2W", "IDirectInput7W"],
                &["IDirectInput8A", "IDirectInput8W"],
            )
        } else {
            (
                &["IDirectInput8A"],
                &["IDirectInput8W"],
                &[
                    "IDirectInputA",
                    "IDirectInputW",
                    "IDirectInput2A",
                    "IDirectInput2W",
                    "IDirectInput7A",
                    "IDirectInput7W",
                ],
            )
        };
        query(
            ctx,
            this,
            (riid, ppvObject),
            "IDirectInput8",
            ok,
            a_for_w,
            refuses,
        )
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInput8::AddRef");
        add_ref(this)
    }

    /// ULONG ()
    // provenance: wine-informed dlls/dinput/dinput.c dinput8_Release (LGPL-2.1-or-later)
    // Wine: dlls/dinput/dinput.c dinput8_Release (the object goes with its last reference)
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInput8::Release");
        let left = release(this);
        if left == 0 {
            // Gone: an object made later at this address is not DirectInputCreateA's.
            dinput::lock().legacy.remove(&this);
        }
        left
    }

    /// HRESULT (REFGUID rguid; LPDIRECTINPUTDEVICE8A *lplpDirectInputDevice; LPUNKNOWN pUnkOuter)
    // Wine: dlls/dinput/ansi.c dinput8_a_CreateDevice (dinput8_CreateDevice)
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        this: u32,
        rguid: u32,
        lplpDirectInputDevice: u32,
        _pUnkOuter: u32,
    ) -> u32 {
        note("IDirectInput8::CreateDevice");
        match create_device(ctx, this, rguid, "IDirectInput8::CreateDevice") {
            Ok(device) => {
                crate::guest::write_ptr(ctx, lplpDirectInputDevice, device.into());
                S_OK
            }
            Err(hr) => hr,
        }
    }

    /// CreateDevice's work: the device for the GUID at `rguid`, with one reference, or the
    /// error (dinput7.rs's CreateDeviceEx and GetDeviceStatus make devices through this too).
    // Wine: dlls/dinput/dinput.c dinput7_CreateDeviceEx/dinput8_CreateDevice: a NULL guid is
    // E_POINTER; a bad one faults (guest::bad_pointer: E_POINTER here too); a GUID that is no
    // device DIERR_DEVICENOTREG.
    pub(crate) fn create_device(
        ctx: &mut Context,
        this: u32,
        rguid: u32,
        caller: &'static str,
    ) -> Result<u32, u32> {
        let kind = device_kind(ctx, rguid, caller).inspect_err(|&hr| {
            if hr == dinput::DIERR_DEVICENOTREG {
                log::warn!("{caller}: unknown device GUID");
            }
        })?;
        let device = IDirectInputDevice8::new(ctx);
        let legacy = dinput::lock().legacy.contains(&this);
        dinput::register_device(device, kind, legacy);
        Ok(device)
    }

    /// The device the GUID at `rguid` names, without making one: NULL or unreadable is
    /// E_POINTER (a bad pointer reported under `caller`), a GUID that is no device
    /// DIERR_DEVICENOTREG.
    // Wine: dlls/dinput/dinput.c dinput7_CreateDeviceEx (the GUID_SysKeyboard/GUID_SysMouse tests)
    pub(crate) fn device_kind(
        ctx: &Context,
        rguid: u32,
        caller: &'static str,
    ) -> Result<DeviceKind, u32> {
        let Some(guid) = crate::Ptr::<GUID>::new(rguid).read(&ctx.memory) else {
            if rguid != 0 {
                crate::guest::bad_pointer(caller, rguid);
            }
            return Err(0x80004003); // E_POINTER
        };
        if guid == GUID_SysKeyboard {
            Ok(DeviceKind::Keyboard)
        } else if guid == GUID_SysMouse {
            Ok(DeviceKind::Mouse)
        } else {
            Err(dinput::DIERR_DEVICENOTREG)
        }
    }

    /// HRESULT (DWORD dwDevType; LPDIENUMDEVICESCALLBACKA lpCallback; LPVOID pvRef; DWORD dwFlags)
    // Wine: dlls/dinput/ansi.c dinput8_a_EnumDevices (dinput8_EnumDevices; DirectInput 3-7's
    // dinput7_EnumDevices reports DIDEVTYPE_* types)
    #[win32_derive::dllexport]
    pub fn EnumDevices(
        ctx: &mut Context,
        this: u32,
        dwDevType: u32,
        lpCallback: u32,
        pvRef: crate::Uptr,
        _dwFlags: u32,
    ) -> u32 {
        note("IDirectInput8::EnumDevices");
        // Wine: dlls/dinput/dinput.c dinput8_EnumDevices and ansi.c dinput8_a_EnumDevices /
        // dinput7_a_EnumDevices: no callback is DIERR_INVALIDPARAM (never a call through
        // address 0; issue 1209).
        if lpCallback == 0 {
            return 0x8007_0057; // DIERR_INVALIDPARAM
        }
        // The keyboard and the mouse, for DI8DEVCLASS_ALL (0), POINTER (2) and KEYBOARD (3), or
        // their DI8DEVTYPE_*. The callback gets a DIDEVICEINSTANCEA and returns DIENUM_CONTINUE (1).
        let mut kinds = Vec::new();
        // DIEDFL_FORCEFEEDBACK (0x100): only force-feedback devices, which the keyboard and the
        // mouse aren't, so nothing is listed. Wine: dlls/dinput/dinput.c try_enum_device skips a
        // device without DIDC_FORCEFEEDBACK under that flag.
        let force_feedback_only = _dwFlags & 0x100 != 0;
        if force_feedback_only {
        } else if matches!(dwDevType & 0xff, 0 | 3 | 0x13) {
            kinds.push(DeviceKind::Keyboard);
        }
        if !force_feedback_only && matches!(dwDevType & 0xff, 0 | 2 | 0x12) {
            kinds.push(DeviceKind::Mouse);
        }
        let legacy = dinput::lock().legacy.contains(&this);
        let inst = kernel32::lock().process_heap.alloc(&mut ctx.memory, 580);
        for kind in kinds {
            ctx.memory.write::<u32>(inst, 580);
            device_instance(ctx, inst, kind, legacy);
            let f = ctx.indirect32(lpCallback);
            // A BOOL: the low 32 bits.
            if crate::user32::call_whole(ctx, f, [inst.into(), pvRef.0]) as u32 == 0 {
                break;
            }
        }
        kernel32::lock().process_heap.free(&mut ctx.memory, inst);
        S_OK
    }

    /// HRESULT (REFGUID rguidInstance)
    #[win32_derive::dllexport]
    // Wine: dlls/dinput/dinput.c dinput8_GetDeviceStatus -> dinput7_GetDeviceStatus: no guid is
    // E_POINTER, a device CreateDevice can't make DI_NOTATTACHED. Microsoft first (CLAUDE.md):
    // tests/dinput.c test_GetDeviceStatus expects DIERR_DEVICENOTREG for GUID_Unknown
    // (todo_wine), as dinput7.rs answers. An IDirectInput8 here is always initialized
    // (DirectInput8Create initializes it), so DIERR_NOTINITIALIZED never applies.
    pub fn GetDeviceStatus(ctx: &mut Context, _this: u32, rguidInstance: u32) -> u32 {
        note("IDirectInput8::GetDeviceStatus");
        if rguidInstance == 0 {
            return E_POINTER;
        }
        match device_kind(ctx, rguidInstance, "IDirectInput8::GetDeviceStatus") {
            Ok(_) => S_OK,
            Err(dinput::DIERR_DEVICENOTREG) => dinput::DIERR_DEVICENOTREG,
            Err(_) => crate::dinput7::DI_NOTATTACHED,
        }
    }

    /// HRESULT (HWND hwndOwner; DWORD dwFlags)
    // Wine: dlls/dinput/dinput.c dinput8_RunControlPanel (dinput7_RunControlPanel): an owner
    // that is no window is E_HANDLE, flags DIERR_INVALIDPARAM (tests/dinput.c
    // test_RunControlPanel), then control.exe, which isn't here (dinput.rs reports that). An
    // IDirectInput8 here always comes from DirectInput8Create, which initializes it, so
    // DIERR_NOTINITIALIZED never applies.
    #[win32_derive::dllexport]
    pub fn RunControlPanel(ctx: &mut Context, _this: u32, hwndOwner: u32, dwFlags: u32) -> u32 {
        note("IDirectInput8::RunControlPanel");
        // dinput.c:250 IsWindow, which the desktop window passes (win32u is_window).
        if hwndOwner != 0
            && hwndOwner != crate::user32::DESKTOP_HWND
            && !crate::user32::is_window(hwndOwner)
        {
            return 0x8007_0006; // E_HANDLE
        }
        if dwFlags != 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        dinput::IDirectInput::RunControlPanel(ctx, 0, hwndOwner, dwFlags)
    }

    /// HRESULT (HINSTANCE hinst; DWORD dwVersion)
    // Wine: dlls/dinput/dinput.c dinput8_Initialize: no instance is DIERR_INVALIDPARAM, version
    // 0 DIERR_NOTINITIALIZED, below 0x800 DIERR_BETADIRECTINPUTVERSION, above it
    // DIERR_OLDDIRECTINPUTVERSION (tests/dinput.c test_Initialize(0x800)).
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, hinst: u32, dwVersion: u32) -> u32 {
        note("IDirectInput8::Initialize");
        if hinst == 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        match dwVersion {
            0 => crate::dinput7::DIERR_NOTINITIALIZED,
            0x800 => S_OK,
            v if v < 0x800 => crate::dinput7::DIERR_BETADIRECTINPUTVERSION,
            _ => crate::dinput7::DIERR_OLDDIRECTINPUTVERSION,
        }
    }

    /// HRESULT (REFGUID rguid; LPCSTR pszName; LPGUID pguidInstance)
    // Wine: dlls/dinput/dinput.c dinput8_FindDevice -> dinput7_FindDevice: a FIXME stub
    // returning DI_OK, as here.
    #[win32_derive::dllexport]
    pub fn FindDevice(
        _ctx: &mut Context,
        _this: u32,
        _rguid: u32,
        _pszName: u32,
        _pguidInstance: u32,
    ) -> u32 {
        note("IDirectInput8::FindDevice");
        crate::faked::faked!(
            "dinput",
            "IDirectInput8::FindDevice: DI_OK without a device (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (LPCSTR ptszUserName; LPDIACTIONFORMATA lpdiActionFormat; LPDIENUMDEVICESBYSEMANTICSCBA lpCallback; LPVOID pvRef; DWORD dwFlags)
    // Wine: dlls/dinput/ansi.c dinput8_a_EnumDevicesBySemantics (no callback
    // DIERR_INVALIDPARAM) and dinput.c dinput8_EnumDevicesBySemantics (no format
    // DIERR_INVALIDPARAM; Wine's A wrapper reads a NULL format first and faults, refused here).
    // Each listed device is made, passed with its DIEDBS_* flags and the count still to come,
    // and released after the callback (tests/dinput.c test_EnumDevicesBySemantics).
    #[win32_derive::dllexport]
    pub fn EnumDevicesBySemantics(
        ctx: &mut Context,
        this: u32,
        _ptszUserName: u32,
        lpdiActionFormat: u32,
        lpCallback: u32,
        pvRef: crate::Uptr,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInput8::EnumDevicesBySemantics");
        if lpCallback == 0 || lpdiActionFormat == 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        let format_size = semantics::layout(ctx).format_size;
        if crate::guest::user_bytes(&ctx.memory, lpdiActionFormat, format_size as usize).is_none() {
            crate::guest::bad_pointer("IDirectInput8::EnumDevicesBySemantics", lpdiActionFormat);
            return semantics::E_POINTER;
        }
        let kinds: Vec<DeviceKind> = if semantics::listed(dwFlags) {
            vec![DeviceKind::Keyboard, DeviceKind::Mouse]
        } else {
            Vec::new()
        };
        let legacy = dinput::lock().legacy.contains(&this);
        let inst = kernel32::lock().process_heap.alloc(&mut ctx.memory, 580);
        let mut remaining = kinds.len() as u32;
        for kind in kinds {
            remaining = remaining.saturating_sub(1);
            let device = IDirectInputDevice8::new(ctx);
            dinput::register_device(device, kind, legacy);
            ctx.memory.write::<u32>(inst, 580);
            device_instance(ctx, inst, kind, legacy);
            let flags = semantics::semantics_flags(ctx, kind, lpdiActionFormat);
            let f = ctx.indirect32(lpCallback);
            let args = [
                inst.into(),
                device.into(),
                flags.into(),
                remaining.into(),
                pvRef.0,
            ];
            let go_on = crate::user32::call_whole(ctx, f, args) as u32;
            IDirectInputDevice8::Release(ctx, device);
            if go_on == 0 {
                break;
            }
        }
        kernel32::lock().process_heap.free(&mut ctx.memory, inst);
        S_OK
    }

    /// HRESULT (LPDICONFIGUREDEVICESCALLBACK lpdiCallback; LPDICONFIGUREDEVICESPARAMSA lpdiCDParams; DWORD dwFlags; LPVOID pvRefData)
    // Wine: dlls/dinput/dinput.c dinput8_ConfigureDevices -> config.c _configure_devices: shows
    // the configuration dialog, DI_OK. No dialog here (faked). Wine's A wrapper reads a NULL
    // params first and faults; refused here with DIERR_INVALIDPARAM.
    #[win32_derive::dllexport]
    pub fn ConfigureDevices(
        _ctx: &mut Context,
        _this: u32,
        _lpdiCallback: u32,
        lpdiCDParams: u32,
        _dwFlags: u32,
        _pvRefData: u32,
    ) -> u32 {
        note("IDirectInput8::ConfigureDevices");
        if lpdiCDParams == 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        crate::faked::faked!(
            "dinput",
            "IDirectInput8::ConfigureDevices: no device configuration dialog, DI_OK"
        );
        S_OK
    }
}

/// IDirectInputDevice8A: 32 methods.
pub mod IDirectInputDevice8 {
    use super::*;

    com_methods!(
        "IDirectInputDevice8",
        [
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
            "EnumEffectsInFile",
            "WriteEffectToFile",
            "BuildActionMap",
            "SetActionMap",
            "GetImageInfo",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        made(com::new_object_ptr(
            ctx,
            DLL,
            std::ptr::addr_of_mut!(VTABLE),
            EXPORTS,
        ))
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dinput/device.c dinput_device_QueryInterface answers the A and W device
    // interfaces and IUnknown, else E_NOINTERFACE. Microsoft first (CLAUDE.md): Wine's
    // tests/device8.c test_device_input (213-228, todo_wine) expects a DirectInput 8 device to
    // answer only IDirectInputDevice8A/W, and a DirectInput 3-7 device (legacy) only
    // IDirectInputDevice(2/7)A/W. The W interfaces get this ANSI object (logged).
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectInputDevice8::QueryInterface");
        const OLD_A: [&str; 3] = [
            "IDirectInputDeviceA",
            "IDirectInputDevice2A",
            "IDirectInputDevice7A",
        ];
        const OLD_W: [&str; 3] = [
            "IDirectInputDeviceW",
            "IDirectInputDevice2W",
            "IDirectInputDevice7W",
        ];
        const NEW: [&str; 2] = ["IDirectInputDevice8A", "IDirectInputDevice8W"];
        let both = [OLD_A, OLD_W].concat();
        let (ok, a_for_w, refuses): (&[&str], &[&str], &[&str]) = if dinput::is_legacy(this) {
            (&OLD_A, &OLD_W, &NEW)
        } else {
            (&NEW[..1], &NEW[1..], &both)
        };
        query(
            ctx,
            this,
            (riid, ppvObject),
            "IDirectInputDevice8",
            ok,
            a_for_w,
            refuses,
        )
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInputDevice8::AddRef");
        add_ref(this)
    }

    /// ULONG (): the device is unregistered with its last reference.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInputDevice8::Release");
        let left = release(this);
        if left == 0 {
            dinput::IDirectInputDevice::Release(ctx, this);
        }
        left
    }

    /// HRESULT (LPDIDEVCAPS lpDIDevCaps)
    // Wine: dlls/dinput/device.c dinput_device_GetCapabilities
    #[win32_derive::dllexport]
    pub fn GetCapabilities(ctx: &mut Context, this: u32, lpDIDevCaps: u32) -> u32 {
        note("IDirectInputDevice8::GetCapabilities");
        // DIDEVCAPS: dwSize, dwFlags (DIDC_ATTACHED), dwDevType, dwAxes, dwButtons, dwPOVs, then
        // force feedback and versions (zero).
        let kind = device_kind(this);
        let ty = devtype(kind, dinput::is_legacy(this));
        let caps = match kind {
            DeviceKind::Keyboard => [1, ty, 0, 128, 0],
            DeviceKind::Mouse => [1, ty, 3, 8, 0],
        };
        // Wine: NULL is E_POINTER; a dwSize that is neither DIDEVCAPS_DX3's (24) nor
        // DIDEVCAPS' (44) is DIERR_INVALIDPARAM (tests/joystick8.c); a bad pointer faults
        // (guest::bad_pointer, E_POINTER).
        if lpDIDevCaps == 0 {
            return E_POINTER;
        }
        let Some(size) = crate::Ptr::<u32>::new(lpDIDevCaps).read(&ctx.memory) else {
            crate::guest::bad_pointer("IDirectInputDevice8::GetCapabilities", lpDIDevCaps);
            return E_POINTER;
        };
        if size != 24 && size != 44 {
            return semantics::DIERR_INVALIDPARAM;
        }
        // 11 DWORDs (DIDEVCAPS); a DIDEVCAPS_DX3 caller gets the first 6.
        let buf: Vec<u8> = [size]
            .into_iter()
            .chain(caps)
            .chain(std::iter::repeat(0))
            .take(11)
            .flat_map(u32::to_le_bytes)
            .collect();
        if !crate::guest::write_user(
            &mut ctx.memory,
            lpDIDevCaps,
            buf.get(..size as usize).unwrap_or(&[]),
        ) {
            crate::guest::bad_pointer("IDirectInputDevice8::GetCapabilities", lpDIDevCaps);
            return E_POINTER;
        }
        S_OK
    }

    /// HRESULT (LPDIENUMDEVICEOBJECTSCALLBACKA lpCallback; LPVOID pvRef; DWORD dwFlags)
    #[win32_derive::dllexport]
    pub fn EnumObjects(
        ctx: &mut Context,
        this: u32,
        lpCallback: u32,
        pvRef: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::EnumObjects");
        dinput::IDirectInputDevice::EnumObjects(ctx, this, lpCallback, pvRef, dwFlags)
    }

    /// HRESULT (REFGUID rguidProp; LPDIPROPHEADER pdiph)
    #[win32_derive::dllexport]
    pub fn GetProperty(ctx: &mut Context, this: u32, rguidProp: u32, pdiph: u32) -> u32 {
        note("IDirectInputDevice8::GetProperty");
        dinput::IDirectInputDevice::GetProperty(ctx, this, rguidProp, pdiph)
    }

    /// HRESULT (REFGUID rguidProp; LPCDIPROPHEADER pdiph)
    #[win32_derive::dllexport]
    pub fn SetProperty(ctx: &mut Context, this: u32, rguidProp: u32, pdiph: u32) -> u32 {
        note("IDirectInputDevice8::SetProperty");
        dinput::IDirectInputDevice::SetProperty(ctx, this, rguidProp, pdiph)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Acquire(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInputDevice8::Acquire");
        dinput::IDirectInputDevice::Acquire(ctx, this)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Unacquire(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInputDevice8::Unacquire");
        dinput::IDirectInputDevice::Unacquire(ctx, this)
    }

    /// HRESULT (DWORD cbData; LPVOID lpvData)
    #[win32_derive::dllexport]
    pub fn GetDeviceState(ctx: &mut Context, this: u32, cbData: u32, lpvData: u32) -> u32 {
        note("IDirectInputDevice8::GetDeviceState");
        dinput::IDirectInputDevice::GetDeviceState(ctx, this, cbData, lpvData)
    }

    /// HRESULT (DWORD cbObjectData; LPDIDEVICEOBJECTDATA rgdod; LPDWORD pdwInOut; DWORD dwFlags)
    #[win32_derive::dllexport]
    pub fn GetDeviceData(
        ctx: &mut Context,
        this: u32,
        cbObjectData: u32,
        rgdod: u32,
        pdwInOut: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::GetDeviceData");
        dinput::IDirectInputDevice::GetDeviceData(ctx, this, cbObjectData, rgdod, pdwInOut, dwFlags)
    }

    /// HRESULT (LPCDIDATAFORMAT lpdf)
    #[win32_derive::dllexport]
    pub fn SetDataFormat(ctx: &mut Context, this: u32, lpdf: u32) -> u32 {
        note("IDirectInputDevice8::SetDataFormat");
        dinput::IDirectInputDevice::SetDataFormat(ctx, this, lpdf)
    }

    /// HRESULT (HANDLE hEvent)
    #[win32_derive::dllexport]
    pub fn SetEventNotification(ctx: &mut Context, this: u32, hEvent: u32) -> u32 {
        note("IDirectInputDevice8::SetEventNotification");
        dinput::IDirectInputDevice::SetEventNotification(ctx, this, hEvent)
    }

    /// HRESULT (HWND hwnd; DWORD dwFlags)
    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(ctx: &mut Context, this: u32, hwnd: u32, dwFlags: u32) -> u32 {
        note("IDirectInputDevice8::SetCooperativeLevel");
        dinput::IDirectInputDevice::SetCooperativeLevel(ctx, this, hwnd, dwFlags)
    }

    /// HRESULT (LPDIDEVICEOBJECTINSTANCEA pdidoi; DWORD dwObj; DWORD dwHow)
    // Wine: dlls/dinput/ansi.c dinput_device_a_GetObjectInfo (-> device.c
    // dinput_device_GetObjectInfo), as IDirectInputDevice's
    // provenance: wine-informed dlls/dinput/ansi.c dinput_device_a_GetObjectInfo
    #[win32_derive::dllexport]
    pub fn GetObjectInfo(ctx: &mut Context, this: u32, pdidoi: u32, dwObj: u32, dwHow: u32) -> u32 {
        note("IDirectInputDevice8::GetObjectInfo");
        dinput::IDirectInputDevice::GetObjectInfo(ctx, this, pdidoi, dwObj, dwHow)
    }

    /// HRESULT (LPDIDEVICEINSTANCEA pdidi)
    // Wine: dlls/dinput/device.c dinput_device_GetDeviceInfo (keyboard.c and mouse.c fill
    // dwDevType by version; W: 1100 or DX3's 1080) and ansi.c dinput_device_a_GetDeviceInfo (A:
    // 580 or DX3's 560): NULL is E_POINTER, any other dwSize DIERR_INVALIDPARAM
    // (tests/joystick8.c); a bad pointer faults (guest::bad_pointer, E_POINTER).
    #[win32_derive::dllexport]
    pub fn GetDeviceInfo(ctx: &mut Context, this: u32, pdidi: u32) -> u32 {
        note("IDirectInputDevice8::GetDeviceInfo");
        if pdidi == 0 {
            return 0x80004003; // E_POINTER
        }
        let size = match crate::Ptr::<u32>::new(pdidi).read(&ctx.memory) {
            Some(size @ (580 | 560 | 1100 | 1080)) => size,
            Some(_) => return 0x80070057, // DIERR_INVALIDPARAM
            None => 0,
        };
        if crate::guest::user_bytes(&ctx.memory, pdidi, size as usize).is_none() || size == 0 {
            crate::guest::bad_pointer("IDirectInputDevice8::GetDeviceInfo", pdidi);
            return 0x80004003; // E_POINTER
        }
        let kind = device_kind(this);
        device_instance(ctx, pdidi, kind, dinput::is_legacy(this));
        S_OK
    }

    /// HRESULT (HWND hwndOwner; DWORD dwFlags)
    // Wine: dlls/dinput/device.c dinput_device_RunControlPanel: a FIXME stub returning DI_OK.
    #[win32_derive::dllexport]
    pub fn RunControlPanel(_ctx: &mut Context, _this: u32, _hwndOwner: u32, _dwFlags: u32) -> u32 {
        note("IDirectInputDevice8::RunControlPanel");
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::RunControlPanel: no control panel, DI_OK (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (HINSTANCE hinst; DWORD dwVersion; REFGUID rguid)
    // Wine: dlls/dinput/device.c dinput_device_Initialize: a FIXME stub returning DI_OK.
    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _hinst: u32,
        _dwVersion: u32,
        _rguid: u32,
    ) -> u32 {
        note("IDirectInputDevice8::Initialize");
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::Initialize: DI_OK without re-initializing (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (REFGUID rguid; LPCDIEFFECT lpeff; LPDIRECTINPUTEFFECT *ppdeff; LPUNKNOWN punkOuter)
    // Wine: dlls/dinput/device.c dinput_device_CreateEffect: no out is E_POINTER; *out is
    // NULL; a device without DIDC_FORCEFEEDBACK (the keyboard, the mouse) DIERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn CreateEffect(
        ctx: &mut Context,
        _this: u32,
        _rguid: u32,
        _lpeff: u32,
        ppdeff: u32,
        _punkOuter: u32,
    ) -> u32 {
        note("IDirectInputDevice8::CreateEffect");
        if ppdeff == 0 {
            return semantics::E_POINTER;
        }
        crate::guest::write_ptr(ctx, ppdeff, 0);
        DIERR_UNSUPPORTED
    }

    /// HRESULT (LPDIENUMEFFECTSCALLBACKA lpCallback; LPVOID pvRef; DWORD dwEffType)
    // Wine: dlls/dinput/ansi.c dinput_device_a_EnumEffects and device.c
    // dinput_device_EnumEffects: no callback is DIERR_INVALIDPARAM; GetEffectInfo is
    // DIERR_DEVICENOTREG for every effect of a device without force feedback, so nothing is
    // listed and the call is DI_OK.
    #[win32_derive::dllexport]
    pub fn EnumEffects(
        _ctx: &mut Context,
        _this: u32,
        lpCallback: u32,
        _pvRef: u32,
        _dwEffType: u32,
    ) -> u32 {
        note("IDirectInputDevice8::EnumEffects");
        if lpCallback == 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        S_OK
    }

    /// HRESULT (LPDIEFFECTINFOA pdei; REFGUID rguid)
    // Wine: dlls/dinput/ansi.c dinput_device_a_GetEffectInfo: NULL is E_POINTER, a dwSize but
    // sizeof(DIEFFECTINFOA) (292) DIERR_INVALIDPARAM; then device.c dinput_device_GetEffectInfo
    // is DIERR_DEVICENOTREG without force feedback, and the empty W info is copied back
    // (dieffectinfo_wtoa: GUID, type, parameters and name zeroed).
    #[win32_derive::dllexport]
    pub fn GetEffectInfo(ctx: &mut Context, _this: u32, pdei: u32, _rguid: u32) -> u32 {
        note("IDirectInputDevice8::GetEffectInfo");
        if pdei == 0 {
            return semantics::E_POINTER;
        }
        let Some(info) = crate::guest::user_bytes_mut(&mut ctx.memory, pdei, 292) else {
            crate::guest::bad_pointer("IDirectInputDevice8::GetEffectInfo", pdei);
            return semantics::E_POINTER;
        };
        if info.get(..4) != Some(&292u32.to_le_bytes()[..]) {
            return semantics::DIERR_INVALIDPARAM;
        }
        if let Some(rest) = info.get_mut(4..) {
            rest.fill(0);
        }
        dinput::DIERR_DEVICENOTREG
    }

    /// HRESULT (LPDWORD pdwOut)
    // Wine: dlls/dinput/device.c dinput_device_GetForceFeedbackState: NULL is E_POINTER; *out
    // is 0; without force feedback DIERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn GetForceFeedbackState(ctx: &mut Context, _this: u32, pdwOut: u32) -> u32 {
        note("IDirectInputDevice8::GetForceFeedbackState");
        if pdwOut == 0 {
            return semantics::E_POINTER;
        }
        ctx.memory.write::<u32>(pdwOut, 0);
        DIERR_UNSUPPORTED
    }

    /// HRESULT (DWORD dwFlags)
    // Wine: dlls/dinput/device.c dinput_device_SendForceFeedbackCommand: a command but one
    // DISFFC_* value is DIERR_INVALIDPARAM; without force feedback DIERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn SendForceFeedbackCommand(_ctx: &mut Context, _this: u32, dwFlags: u32) -> u32 {
        note("IDirectInputDevice8::SendForceFeedbackCommand");
        if !matches!(dwFlags, 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20) {
            return semantics::DIERR_INVALIDPARAM;
        }
        DIERR_UNSUPPORTED
    }

    /// HRESULT (LPDIENUMCREATEDEFFECTOBJECTSCALLBACK lpCallback; LPVOID pvRef; DWORD fl)
    // Wine: dlls/dinput/device.c dinput_device_EnumCreatedEffectObjects: no callback or any
    // flag is DIERR_INVALIDPARAM; without force feedback there are none: DI_OK.
    #[win32_derive::dllexport]
    pub fn EnumCreatedEffectObjects(
        _ctx: &mut Context,
        _this: u32,
        lpCallback: u32,
        _pvRef: u32,
        fl: u32,
    ) -> u32 {
        note("IDirectInputDevice8::EnumCreatedEffectObjects");
        if lpCallback == 0 || fl != 0 {
            return semantics::DIERR_INVALIDPARAM;
        }
        S_OK
    }

    /// HRESULT (LPDIEFFESCAPE pesc)
    // Wine: dlls/dinput/device.c dinput_device_Escape: a FIXME stub, DIERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn Escape(_ctx: &mut Context, _this: u32, _pesc: u32) -> u32 {
        note("IDirectInputDevice8::Escape");
        DIERR_UNSUPPORTED
    }

    /// HRESULT ()
    // Wine: dlls/dinput/device.c:1762-1775 dinput_device_Poll: a device not acquired is
    // DIERR_NOTACQUIRED; an acquired one returns its poll callback's result, and both
    // keyboard.c:232-236 keyboard_poll and mouse.c:336-342 mouse_poll return DI_OK (the
    // DI_NOEFFECT default is only for a device without a poll callback, none here).
    #[win32_derive::dllexport]
    pub fn Poll(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInputDevice8::Poll");
        if dinput::IDirectInputDevice::device(this).1 {
            0 // DI_OK
        } else {
            0x8007_000c // DIERR_NOTACQUIRED
        }
    }

    /// HRESULT (DWORD cbObjectData; LPCDIDEVICEOBJECTDATA rgdod; LPDWORD pdwInOut; DWORD fl)
    // Wine: dlls/dinput/device.c dinput_device_SendDeviceData: a FIXME stub returning DI_OK.
    #[win32_derive::dllexport]
    pub fn SendDeviceData(
        _ctx: &mut Context,
        _this: u32,
        _cbObjectData: u32,
        _rgdod: u32,
        _pdwInOut: u32,
        _fl: u32,
    ) -> u32 {
        note("IDirectInputDevice8::SendDeviceData");
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::SendDeviceData: nothing sent, DI_OK (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (LPCSTR lpszFileName; LPDIENUMEFFECTSINFILECALLBACK pec; LPVOID pvRef; DWORD dwFlags)
    // Wine: dlls/dinput/device.c dinput_device_EnumEffectsInFile: a FIXME stub returning DI_OK.
    #[win32_derive::dllexport]
    pub fn EnumEffectsInFile(
        _ctx: &mut Context,
        _this: u32,
        _lpszFileName: u32,
        _pec: u32,
        _pvRef: u32,
        _dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::EnumEffectsInFile");
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::EnumEffectsInFile: no file read, DI_OK (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (LPCSTR lpszFileName; DWORD dwEntries; LPDIFILEEFFECT rgDiFileEft; DWORD dwFlags)
    // Wine: dlls/dinput/device.c dinput_device_WriteEffectToFile: a FIXME stub returning DI_OK.
    #[win32_derive::dllexport]
    pub fn WriteEffectToFile(
        _ctx: &mut Context,
        _this: u32,
        _lpszFileName: u32,
        _dwEntries: u32,
        _rgDiFileEft: u32,
        _dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::WriteEffectToFile");
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::WriteEffectToFile: no file written, DI_OK (as Wine's stub)"
        );
        S_OK
    }

    /// HRESULT (LPDIACTIONFORMATA lpdiaf; LPCSTR lpszUserName; DWORD dwFlags)
    // Wine: dlls/dinput/ansi.c dinput_device_a_BuildActionMap, device.c
    // dinput_device_BuildActionMap (dinput8_semantics.rs).
    #[win32_derive::dllexport]
    pub fn BuildActionMap(
        ctx: &mut Context,
        this: u32,
        lpdiaf: u32,
        _lpszUserName: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::BuildActionMap");
        semantics::build_action_map(ctx, device_kind(this), lpdiaf, dwFlags)
    }

    /// HRESULT (LPDIACTIONFORMATA lpdiaf; LPCSTR lpszUserName; DWORD dwFlags)
    // Wine: dlls/dinput/ansi.c dinput_device_a_SetActionMap, device.c
    // dinput_device_SetActionMap (dinput8_semantics.rs).
    #[win32_derive::dllexport]
    pub fn SetActionMap(
        ctx: &mut Context,
        this: u32,
        lpdiaf: u32,
        _lpszUserName: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInputDevice8::SetActionMap");
        let (kind, acquired) = dinput::IDirectInputDevice::device(this);
        semantics::set_action_map(ctx, kind, acquired, lpdiaf, dwFlags)
    }

    /// HRESULT (LPDIDEVICEIMAGEINFOHEADERA lpdiDevImageInfoHeader)
    // Wine: dlls/dinput/ansi.c dinput_device_a_GetImageInfo: NULL is E_POINTER, a dwSize but
    // sizeof(DIDEVICEIMAGEINFOHEADERA) (36; 40 for a 64-bit program) or a dwSizeImageInfo but sizeof(DIDEVICEIMAGEINFOA)
    // (352) DIERR_INVALIDPARAM; device.c dinput_device_GetImageInfo is a FIXME stub (DI_OK) whose
    // empty header is copied back (dideviceimageinfoheader_wtoa: no views, buttons, axes, POVs
    // or images).
    #[win32_derive::dllexport]
    pub fn GetImageInfo(ctx: &mut Context, _this: u32, lpdiDevImageInfoHeader: u32) -> u32 {
        note("IDirectInputDevice8::GetImageInfo");
        let at = lpdiDevImageInfoHeader;
        if at == 0 {
            return semantics::E_POINTER;
        }
        // DIDEVICEIMAGEINFOHEADERA: eight DWORDs, then lprgImageInfoArray.
        let header: u32 = if ctx.cpu.long_mode() { 40 } else { 36 };
        if crate::guest::user_bytes(&ctx.memory, at, header as usize).is_none() {
            crate::guest::bad_pointer("IDirectInputDevice8::GetImageInfo", at);
            return semantics::E_POINTER;
        }
        if ctx.memory.read::<u32>(at) != header || ctx.memory.read::<u32>(at.wrapping_add(4)) != 352
        {
            return semantics::DIERR_INVALIDPARAM;
        }
        // dwcViews, dwcButtons, dwcAxes, dwcPOVs; dwBufferUsed.
        for off in [8, 12, 16, 20, 28] {
            ctx.memory.write::<u32>(at.wrapping_add(off), 0);
        }
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::GetImageInfo: no device images, DI_OK (as Wine's stub)"
        );
        S_OK
    }
}

#[path = "dinput8_semantics.rs"]
pub(crate) mod semantics;

#[cfg(test)]
#[path = "dinput8_device_tests.rs"]
mod device_tests;

#[cfg(test)]
#[path = "dinput8_enum_tests.rs"]
mod enum_tests;
#[cfg(test)]
#[path = "dinput8_qi_tests.rs"]
mod qi_tests;

#[cfg(all(test, feature = "x64"))]
#[path = "dinput8_x64_tests.rs"]
mod x64_tests;

#[cfg(all(test, feature = "x64"))]
#[path = "dinput8_app_data_tests.rs"]
mod app_data_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// An object lives until its last reference goes: AddRef and QueryInterface each add one,
    /// and only the Release that reaches 0 frees it.
    #[test]
    fn refcount() {
        let this = 0x7e57_0000;
        made(this);
        assert_eq!(add_ref(this), 2); // AddRef
        assert_eq!(add_ref(this), 3); // QueryInterface
        assert_eq!(release(this), 2);
        assert_eq!(release(this), 1);
        assert!(refs(|r| r.contains_key(&this)));
        assert_eq!(release(this), 0);
        assert!(!refs(|r| r.contains_key(&this)));
        // An object made again at the same address starts over.
        made(this);
        assert_eq!(release(this), 0);
    }

    /// A DirectInputCreateA object (dinput::State::legacy) released to 0 is forgotten: a
    /// DirectInput 8 object made later at its address reports DI8DEVTYPE_* (Wine: the device
    /// types come from each object's own version, dinput.c/keyboard.c:181, mouse.c:81).
    #[test]
    fn legacy_forgotten_on_release() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::legacy_forgotten_on_release"),
            || {
                let mut ctx = crate::test_util::context();
                let this = 0x7e58_0000;
                made(this);
                dinput::lock().legacy.insert(this);
                assert_eq!(IDirectInput8::AddRef(&mut ctx, this), 2);
                assert_eq!(IDirectInput8::Release(&mut ctx, this), 1);
                assert!(dinput::lock().legacy.contains(&this), "still referenced");
                assert_eq!(IDirectInput8::Release(&mut ctx, this), 0);
                assert!(!dinput::lock().legacy.contains(&this));
            },
        );
    }

    /// QueryInterface of a device for IDirectInputDevice2A (the Dark Engine's joystick setup
    /// asks for it, for Poll) is answered with the device itself and isn't reported as a fake:
    /// Wine's device answers it with its IDirectInputDevice8A interface too.
    #[test]
    fn device2a_is_the_device() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::device2a_is_the_device"),
            || {
                let mut ctx = crate::test_util::context();
                let (dev, riid, out) = (0x5000, 0x2000, 0x2100);
                made(dev);
                // A DirectInput 3-7 device (DirectInputCreateA's, as the Dark Engine makes).
                dinput::register_device(dev, DeviceKind::Keyboard, true);
                let g = crate::iids::KNOWN
                    .iter()
                    .find(|(n, _, _)| *n == "IID_IDirectInputDevice2A")
                    .unwrap()
                    .1;
                ctx.memory.write::<[u8; 16]>(riid, g);
                assert_eq!(
                    IDirectInputDevice8::QueryInterface(&mut ctx, dev, riid, out),
                    S_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), dev);
                assert!(
                    !crate::faked::snapshot()
                        .iter()
                        .any(|(kind, _, what, _)| *kind == "qi" && what.contains("Device2A")),
                    "IDirectInputDevice2A reported as faked"
                );
            },
        );
    }

    /// A device of a DirectInput 3-7 object (DirectInputCreateA's, handed DirectInput 8's
    /// objects) reports DIDEVTYPE_KEYBOARD / DIDEVTYPE_MOUSE (3, 2) in GetCapabilities and
    /// GetDeviceInfo, as Wine's dinput below version 0x800; DirectInput 8's own devices report
    /// DI8DEVTYPE_KEYBOARD / DI8DEVTYPE_MOUSE (0x13, 0x12).
    #[test]
    fn legacy_devices_report_didevtype() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::legacy_devices_report_didevtype"),
            || {
                let mut ctx = crate::test_util::context();
                let (kb3, mouse3, kb8) = (0x5000, 0x5004, 0x5008);
                dinput::register_device(kb3, DeviceKind::Keyboard, true);
                dinput::register_device(mouse3, DeviceKind::Mouse, true);
                dinput::register_device(kb8, DeviceKind::Keyboard, false);
                let (caps, inst) = (0x2000, 0x3000);
                let devtype_of = |ctx: &mut Context, dev: u32| {
                    ctx.memory.write::<u32>(caps, 44);
                    IDirectInputDevice8::GetCapabilities(ctx, dev, caps);
                    ctx.memory.write::<u32>(inst, 580);
                    IDirectInputDevice8::GetDeviceInfo(ctx, dev, inst);
                    let (a, b) = (
                        ctx.memory.read::<u32>(caps + 8),
                        ctx.memory.read::<u32>(inst + 36),
                    );
                    assert_eq!(a, b, "GetCapabilities and GetDeviceInfo agree");
                    a & 0xff
                };
                assert_eq!(devtype_of(&mut ctx, kb3), 3);
                assert_eq!(devtype_of(&mut ctx, mouse3), 2);
                assert_eq!(devtype_of(&mut ctx, kb8), 0x13);
            },
        );
    }
}
