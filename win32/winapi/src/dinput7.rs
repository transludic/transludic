//! DirectInput 7 (DirectInputCreateEx): IDirectInput7, the interface DirectInputCreateEx hands
//! out. It is IDirectInput2's eight methods plus FindDevice and CreateDeviceEx, so it can't be
//! served by the IDirectInput8 object DirectInputCreateA hands out: IDirectInput8's ninth and
//! tenth methods are FindDevice and EnumDevicesBySemantics. The object shares DirectInput 8's
//! code (dinput8.rs) and is one of dinput.rs's legacy objects, so its devices report DIDEVTYPE_*
//! types.
//!
//! Its methods are dynamic exports of the pseudo-DLL "dinput7" (lib.rs DYNAMIC_EXPORTS; a
//! program layout opts in with "dynamic dinput7"), so no other program's builtins renumber. The
//! factory, DirectInputCreateEx, is dinput.rs's.
//!
//! Semantics follow Wine's dlls/dinput/dinput.c.
// provenance-default: wine-informed dlls/dinput/dinput.c (DirectInputCreateEx, dinput7_*)

use runtime::Context;

use crate::{
    com::{self, com_methods, note},
    dinput8::IDirectInput8,
};

pub(crate) const DLL: &str = "dinput7";

const DI_OK: u32 = 0;
pub(crate) const E_POINTER: u32 = 0x8000_4003;
/// DIERR_NOINTERFACE (E_NOINTERFACE).
pub(crate) const DIERR_NOINTERFACE: u32 = 0x8000_4002;
/// DIERR_INVALIDPARAM (E_INVALIDARG).
pub(crate) const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
/// DIERR_NOTINITIALIZED (HRESULT_FROM_WIN32(ERROR_NOT_READY)).
pub(crate) const DIERR_NOTINITIALIZED: u32 = 0x8007_0015;
/// DIERR_OLDDIRECTINPUTVERSION (HRESULT_FROM_WIN32(ERROR_OLD_WIN_VERSION)).
pub(crate) const DIERR_OLDDIRECTINPUTVERSION: u32 = 0x8007_047e;
/// DIERR_BETADIRECTINPUTVERSION (HRESULT_FROM_WIN32(ERROR_RMODE_APP)).
pub(crate) const DIERR_BETADIRECTINPUTVERSION: u32 = 0x8007_0481;
/// DI_NOTATTACHED (S_FALSE).
pub(crate) const DI_NOTATTACHED: u32 = 1;
/// E_HANDLE.
pub(crate) const E_HANDLE: u32 = 0x8007_0006;
/// DIDEVTYPE_JOYSTICK: the highest device type EnumDevices takes.
const DIDEVTYPE_JOYSTICK: u32 = 4;
/// The DIEDFL_* flags IDirectInput7::EnumDevices takes (Wine: include/dinput.h): ATTACHEDONLY,
/// FORCEFEEDBACK, INCLUDEALIASES, INCLUDEPHANTOMS (not DirectInput 8's INCLUDEHIDDEN).
const DIEDFL_DI7: u32 = 0x0000_0001 | 0x0000_0100 | 0x0001_0000 | 0x0002_0000;

/// The interfaces one IDirectInput7 object answers (Wine: dlls/dinput/dinput.c
/// dinput7_QueryInterface): IDirectInputA, 2A and 7A; IUnknown and the W ones are the W
/// interface there, which this object stands in for (one object serves A and W, as dinput.rs's
/// do: a faked feature).
const A_IIDS: [&str; 3] = [
    "IID_IDirectInputA",
    "IID_IDirectInput2A",
    "IID_IDirectInput7A",
];
const W_IIDS: [&str; 4] = [
    "IID_IUnknown",
    "IID_IDirectInputW",
    "IID_IDirectInput2W",
    "IID_IDirectInput7W",
];

/// The name of the IID at `riid` (iids.rs), if known.
pub(crate) fn iid_name(ctx: &Context, riid: u32) -> Option<&'static str> {
    // A guest pointer: unreadable is no IID (never a panic).
    let Some(g) = crate::Ptr::<crate::ddraw::GUID>::new(riid).read(&ctx.memory) else {
        if riid != 0 {
            crate::guest::bad_pointer("dinput7: an IID", riid);
        }
        return None;
    };
    crate::faked::guid_name(&crate::dinput8::guid_bytes(&g))
}

/// Whether DirectInputCreateEx and QueryInterface hand this object out for `riid` (and whether
/// as a stand-in for a W interface).
pub(crate) fn answers(ctx: &Context, riid: u32) -> Option<bool> {
    answers_named(iid_name(ctx, riid)?)
}

/// `answers`, for the IID named `name`.
fn answers_named(name: &str) -> Option<bool> {
    if A_IIDS.contains(&name) {
        Some(false)
    } else if W_IIDS.contains(&name) {
        Some(true)
    } else {
        None
    }
}

/// The interfaces CreateDeviceEx hands a device out for (Wine: dlls/dinput/device.c
/// dinput_device_QueryInterface): IDirectInputDeviceA, 2A, 7A and 8A; IUnknown and the W ones
/// are the W interface there, which the A device stands in for (a faked feature). None for any
/// other IID (E_NOINTERFACE).
fn device_answers(name: Option<&str>) -> Option<bool> {
    const A: [&str; 4] = [
        "IID_IDirectInputDeviceA",
        "IID_IDirectInputDevice2A",
        "IID_IDirectInputDevice7A",
        "IID_IDirectInputDevice8A",
    ];
    const W: [&str; 5] = [
        "IID_IUnknown",
        "IID_IDirectInputDeviceW",
        "IID_IDirectInputDevice2W",
        "IID_IDirectInputDevice7W",
        "IID_IDirectInputDevice8W",
    ];
    let name = name?;
    if A.contains(&name) {
        Some(false)
    } else if W.contains(&name) {
        Some(true)
    } else {
        None
    }
}

/// Whether the program's layout opts in to IDirectInput7 objects: "dynamic dinput7" for the
/// object's methods and "dynamic dinput8" for its devices' (dinput8.rs), or vtables built
/// already (com::can_make).
pub(crate) fn opted_in(ctx: &Context) -> bool {
    com::can_make(
        DLL,
        com::built(
            ctx,
            std::ptr::addr_of!(IDirectInput7::VTABLE),
            DLL,
            IDirectInput7::EXPORTS,
        ),
        IDirectInput7::EXPORTS,
    ) && com::can_make(
        "dinput8",
        com::built(
            ctx,
            std::ptr::addr_of!(crate::dinput8::IDirectInputDevice8::VTABLE),
            "dinput8",
            crate::dinput8::IDirectInputDevice8::EXPORTS,
        ),
        crate::dinput8::IDirectInputDevice8::EXPORTS,
    )
}

/// The DirectInput versions Initialize accepts (Wine: dlls/dinput/dinput.c dinput7_Initialize:
/// DIRECTINPUT_VERSION_300 ... DIRECTINPUT_VERSION_700).
const VERSIONS: [u32; 7] = [0x300, 0x500, 0x50a, 0x5b2, 0x602, 0x61a, 0x700];

/// IDirectInput7A: 10 methods.
pub mod IDirectInput7 {
    use super::*;

    com_methods!(
        "IDirectInput7",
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
            "CreateDeviceEx",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object with one reference, uninitialized (Initialize sets its version), and one of
    /// dinput.rs's legacy objects (its devices report DIDEVTYPE_* types).
    pub fn new(ctx: &mut Context) -> u32 {
        let this = com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS);
        IDirectInput8::AddRef(ctx, this);
        crate::dinput::lock().legacy.insert(this);
        this
    }

    /// The version Initialize set (0: not initialized).
    fn version(this: u32) -> u32 {
        crate::dinput::lock()
            .di7_versions
            .get(&this)
            .copied()
            .unwrap_or(0)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/dinput/dinput.c dinput7_QueryInterface (NULL is E_POINTER; IDirectInput8 and
    // other IIDs E_NOINTERFACE with *out NULL)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirectInput7::QueryInterface");
        if riid == 0 || ppvObject == 0 {
            return E_POINTER;
        }
        match answers(ctx, riid) {
            Some(w) => {
                if w {
                    crate::faked::faked!(
                        "dinput",
                        "IDirectInput7::QueryInterface of a W interface: the A object"
                    );
                }
                IDirectInput8::AddRef(ctx, this);
                ctx.memory.write::<u32>(ppvObject, this);
                DI_OK
            }
            None => {
                // IID_IDirectInputJoyConfig8 too: Windows refuses it from a DirectInput 7 object
                // (Wine's tests/dinput.c test_QueryInterface, todo_wine_if(i == 2); Wine answers).
                ctx.memory.write::<u32>(ppvObject, 0);
                DIERR_NOINTERFACE
            }
        }
    }

    /// ULONG ()
    // Wine: dlls/dinput/dinput.c dinput7_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInput7::AddRef");
        IDirectInput8::AddRef(ctx, this)
    }

    /// ULONG (): the object goes with its last reference (Wine: dinput7_Release).
    // Wine: dlls/dinput/dinput.c dinput7_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirectInput7::Release");
        let left = IDirectInput8::Release(ctx, this);
        if left == 0 {
            crate::dinput::lock().di7_versions.remove(&this);
        }
        left
    }

    /// HRESULT (REFGUID rguid; LPDIRECTINPUTDEVICEA *lplpDirectInputDevice; LPUNKNOWN pUnkOuter)
    // Wine: dlls/dinput/ansi.c dinput7_a_CreateDevice (no out is E_POINTER) and dinput.c
    // dinput7_CreateDevice (dinput7_CreateDeviceEx with IID_IDirectInputDeviceW; the A one here)
    #[win32_derive::dllexport]
    pub fn CreateDevice(ctx: &mut Context, this: u32, rguid: u32, out: u32, outer: u32) -> u32 {
        note("IDirectInput7::CreateDevice");
        if out == 0 {
            return E_POINTER;
        }
        create_device_ex(
            ctx,
            this,
            rguid,
            Some("IID_IDirectInputDeviceA"),
            out,
            outer,
        )
    }

    /// HRESULT (DWORD dwDevType; LPDIENUMDEVICESCALLBACKA lpCallback; LPVOID pvRef; DWORD dwFlags)
    // Wine: dlls/dinput/ansi.c dinput7_a_EnumDevices (the legacy object's DIDEVTYPE_* types)
    #[win32_derive::dllexport]
    pub fn EnumDevices(
        ctx: &mut Context,
        this: u32,
        dwDevType: u32,
        lpCallback: u32,
        pvRef: u32,
        dwFlags: u32,
    ) -> u32 {
        note("IDirectInput7::EnumDevices");
        // Wine: dlls/dinput/dinput.c dinput7_EnumDevices: no callback, a type past
        // DIDEVTYPE_JOYSTICK or an unknown flag is DIERR_INVALIDPARAM; then dinput8_EnumDevices's
        // DIERR_NOTINITIALIZED for an object never initialized.
        if lpCallback == 0 || dwDevType > DIDEVTYPE_JOYSTICK || dwFlags & !DIEDFL_DI7 != 0 {
            return DIERR_INVALIDPARAM;
        }
        if version(this) == 0 {
            return DIERR_NOTINITIALIZED;
        }
        // DIEDFL_FORCEFEEDBACK: only force-feedback devices, and the keyboard and mouse aren't
        // (Wine's enumeration skips them: no FF driver either) -- nothing to call back for.
        const DIEDFL_FORCEFEEDBACK: u32 = 0x100;
        if dwFlags & DIEDFL_FORCEFEEDBACK != 0 {
            return DI_OK;
        }
        IDirectInput8::EnumDevices(ctx, this, dwDevType, lpCallback, pvRef.into(), dwFlags)
    }

    /// HRESULT (REFGUID rguidInstance)
    // Wine: dlls/dinput/dinput.c dinput7_GetDeviceStatus: no guid is E_POINTER, an object
    // never initialized DIERR_NOTINITIALIZED, a device CreateDevice can't make DI_NOTATTACHED.
    // Microsoft first (CLAUDE.md): Wine's tests/dinput.c test_GetDeviceStatus expects
    // DIERR_DEVICENOTREG for GUID_Unknown (todo_wine: what Windows answers), so a GUID that is
    // no device is DIERR_DEVICENOTREG here; other CreateDevice failures DI_NOTATTACHED.
    #[win32_derive::dllexport]
    pub fn GetDeviceStatus(ctx: &mut Context, this: u32, rguidInstance: u32) -> u32 {
        note("IDirectInput7::GetDeviceStatus");
        if rguidInstance == 0 {
            return E_POINTER;
        }
        if version(this) == 0 {
            return DIERR_NOTINITIALIZED;
        }
        // Which device the GUID names, without making one (Wine makes and releases a device;
        // the answer is the same, and a game polling every frame allocates nothing here).
        match crate::dinput8::IDirectInput8::device_kind(
            ctx,
            rguidInstance,
            "IDirectInput7::GetDeviceStatus",
        ) {
            Ok(_) => DI_OK,
            Err(crate::dinput::DIERR_DEVICENOTREG) => crate::dinput::DIERR_DEVICENOTREG,
            Err(_) => DI_NOTATTACHED,
        }
    }

    /// HRESULT (HWND hwndOwner; DWORD dwFlags)
    // Wine: dlls/dinput/dinput.c dinput7_RunControlPanel: an owner that is no window is
    // E_HANDLE, then flags DIERR_INVALIDPARAM, then an object never initialized
    // DIERR_NOTINITIALIZED; then dinput.rs's (no control panel to start).
    #[win32_derive::dllexport]
    pub fn RunControlPanel(ctx: &mut Context, this: u32, hwndOwner: u32, dwFlags: u32) -> u32 {
        note("IDirectInput7::RunControlPanel");
        // dinput.c:250 IsWindow, which the desktop window passes (win32u is_window).
        if hwndOwner != 0
            && hwndOwner != crate::user32::DESKTOP_HWND
            && !crate::user32::is_window(hwndOwner)
        {
            return E_HANDLE;
        }
        if dwFlags != 0 {
            return DIERR_INVALIDPARAM;
        }
        if version(this) == 0 {
            return DIERR_NOTINITIALIZED;
        }
        crate::dinput::IDirectInput::RunControlPanel(ctx, 0, hwndOwner, dwFlags)
    }

    /// HRESULT (HINSTANCE hinst; DWORD dwVersion)
    // Wine: dlls/dinput/dinput.c dinput7_Initialize: no instance is DIERR_INVALIDPARAM, version 0
    // DIERR_NOTINITIALIZED, one past 0x700 DIERR_OLDDIRECTINPUTVERSION, one between the known
    // releases DIERR_BETADIRECTINPUTVERSION; the first good one is kept.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, hinst: u32, dwVersion: u32) -> u32 {
        note("IDirectInput7::Initialize");
        // Microsoft first: Windows accepts no instance for DirectInput 3 (Wine's tests/dinput.c
        // test_Initialize, Initialize(NULL, 0x300) S_OK, todo_wine; test_DirectInputCreate rows
        // 3 with 0x300: DI_OK). Wine refuses it with DIERR_INVALIDPARAM.
        if hinst == 0 && dwVersion != 0x300 {
            return DIERR_INVALIDPARAM;
        }
        if dwVersion == 0 {
            return DIERR_NOTINITIALIZED;
        }
        if dwVersion > 0x700 {
            return DIERR_OLDDIRECTINPUTVERSION;
        }
        if !VERSIONS.contains(&dwVersion) {
            return DIERR_BETADIRECTINPUTVERSION;
        }
        crate::dinput::lock()
            .di7_versions
            .entry(this)
            .or_insert(dwVersion);
        DI_OK
    }

    /// HRESULT (REFGUID rguid; LPCSTR pszName; LPGUID pguidInstance)
    // Wine: dlls/dinput/dinput.c dinput7_FindDevice: a FIXME stub returning DI_OK, as here.
    #[win32_derive::dllexport]
    pub fn FindDevice(_ctx: &mut Context, _this: u32, _rguid: u32, _name: u32, _out: u32) -> u32 {
        note("IDirectInput7::FindDevice");
        crate::faked::faked!(
            "dinput",
            "IDirectInput7::FindDevice: DI_OK without a device (as Wine's stub)"
        );
        DI_OK
    }

    /// HRESULT (REFGUID rguid; REFIID riid; LPVOID *pvOut; LPUNKNOWN lpUnknownOuter)
    // Wine: dlls/dinput/dinput.c dinput7_CreateDeviceEx: no out is E_POINTER; *out is NULL
    // first; no guid E_POINTER; an uninitialized object DIERR_NOTINITIALIZED; then the device,
    // queried for riid.
    #[win32_derive::dllexport]
    pub fn CreateDeviceEx(
        ctx: &mut Context,
        this: u32,
        rguid: u32,
        riid: u32,
        pvOut: u32,
        lpUnknownOuter: u32,
    ) -> u32 {
        note("IDirectInput7::CreateDeviceEx");
        let name = iid_name(ctx, riid);
        create_device_ex(ctx, this, rguid, name, pvOut, lpUnknownOuter)
    }

    /// CreateDeviceEx's work, for the interface named `iid` (None: an IID not known here).
    // Wine: dlls/dinput/dinput.c dinput7_CreateDeviceEx: no out is E_POINTER; *out is NULL
    // first; no guid E_POINTER; an uninitialized object DIERR_NOTINITIALIZED; then the device,
    // queried for the interface (dlls/dinput/device.c dinput_device_QueryInterface: an IID that
    // is no device interface E_NOINTERFACE, *out NULL, the device released).
    pub(crate) fn create_device_ex(
        ctx: &mut Context,
        this: u32,
        rguid: u32,
        iid: Option<&str>,
        pvOut: u32,
        _lpUnknownOuter: u32,
    ) -> u32 {
        if pvOut == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<u32>(pvOut, 0);
        if rguid == 0 {
            return E_POINTER;
        }
        if version(this) == 0 {
            return DIERR_NOTINITIALIZED;
        }
        let device = match crate::dinput8::IDirectInput8::create_device(
            ctx,
            this,
            rguid,
            "IDirectInput7::CreateDeviceEx",
        ) {
            Ok(device) => device,
            Err(hr) => return hr,
        };
        match device_answers(iid) {
            Some(w) => {
                if w {
                    crate::faked::faked!(
                        "dinput",
                        "IDirectInput7::CreateDeviceEx of a W device interface: the A device"
                    );
                }
                ctx.memory.write::<u32>(pvOut, device);
                DI_OK
            }
            None => {
                crate::dinput8::IDirectInputDevice8::Release(ctx, device);
                DIERR_NOINTERFACE
            }
        }
    }
}

/// DirectInputCreateEx's work (Wine: dlls/dinput/dinput.c DirectInputCreateEx), for the IID
/// at `riid`.
pub fn create_ex(
    ctx: &mut Context,
    hinst: u32,
    version: u32,
    riid: u32,
    out: u32,
    outer: u32,
) -> u32 {
    let name = iid_name(ctx, riid);
    create_ex_named(ctx, hinst, version, name, out, outer)
}

/// DirectInputCreateEx's work for the interface named `iid` (DirectInputCreateA's is
/// IID_IDirectInput7A): an IID other than IDirectInputA/W, 2A/W, 7A/W is DIERR_NOINTERFACE
/// (*out untouched); no out E_POINTER; then the object, initialized with `hinst` and `version`
/// (failing that, its error, with *out NULL). With an outer object the answer is DI_OK and *out
/// NULL, as Wine does.
// Wine: dlls/dinput/dinput.c DirectInputCreateEx
pub(crate) fn create_ex_named(
    ctx: &mut Context,
    hinst: u32,
    version: u32,
    iid: Option<&str>,
    out: u32,
    outer: u32,
) -> u32 {
    let Some(w) = iid.filter(|n| *n != "IID_IUnknown").and_then(answers_named) else {
        return DIERR_NOINTERFACE;
    };
    if out == 0 {
        return E_POINTER;
    }
    // Without "dynamic dinput7" (and dinput8) in the program's layout the methods have no
    // addresses: refused, logged (as dsound_propset's IKsPropertySet), rather than a vtable of
    // nothing.
    if !opted_in(ctx) {
        crate::faked::faked!(
            "dinput",
            "DirectInputCreateEx without \"dynamic dinput7\" and \"dynamic dinput8\" in the layout: refused (DIERR_NOINTERFACE)"
        );
        return DIERR_NOINTERFACE;
    }
    if w {
        crate::faked::faked!(
            "dinput",
            "DirectInputCreateEx of a W interface: the A object"
        );
    }
    let di = IDirectInput7::new(ctx);
    let hr = if outer != 0 {
        DI_OK
    } else {
        IDirectInput7::Initialize(ctx, di, hinst, version)
    };
    if outer != 0 || hr != DI_OK {
        IDirectInput7::Release(ctx, di);
        ctx.memory.write::<u32>(out, 0);
        return hr;
    }
    ctx.memory.write::<u32>(out, di);
    DI_OK
}

#[cfg(test)]
#[path = "dinput7_tests.rs"]
mod tests;
