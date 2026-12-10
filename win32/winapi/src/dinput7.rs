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
    let g = crate::Ptr::<crate::ddraw::GUID>::new(riid).read(&ctx.memory)?;
    crate::faked::guid_name(&crate::dinput8::guid_bytes(&g))
}

/// Whether DirectInputCreateEx and QueryInterface hand this object out for `riid` (and whether
/// as a stand-in for a W interface).
pub(crate) fn answers(ctx: &Context, riid: u32) -> Option<bool> {
    let name = iid_name(ctx, riid)?;
    if A_IIDS.contains(&name) {
        Some(false)
    } else if W_IIDS.contains(&name) {
        Some(true)
    } else {
        None
    }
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
        let this = com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        );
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
    // Wine: dlls/dinput/dinput.c dinput7_CreateDevice (dinput7_CreateDeviceEx with
    // IID_IDirectInputDeviceW)
    #[win32_derive::dllexport]
    pub fn CreateDevice(ctx: &mut Context, this: u32, rguid: u32, out: u32, outer: u32) -> u32 {
        note("IDirectInput7::CreateDevice");
        IDirectInput8::CreateDevice(ctx, this, rguid, out, outer)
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
        IDirectInput8::EnumDevices(ctx, this, dwDevType, lpCallback, pvRef, dwFlags)
    }

    /// HRESULT (REFGUID rguidInstance)
    // Wine: dlls/dinput/dinput.c dinput7_GetDeviceStatus
    #[win32_derive::dllexport]
    pub fn GetDeviceStatus(ctx: &mut Context, this: u32, rguidInstance: u32) -> u32 {
        note("IDirectInput7::GetDeviceStatus");
        IDirectInput8::GetDeviceStatus(ctx, this, rguidInstance)
    }

    /// HRESULT (HWND hwndOwner; DWORD dwFlags)
    // Wine: dlls/dinput/dinput.c dinput7_RunControlPanel
    #[win32_derive::dllexport]
    pub fn RunControlPanel(ctx: &mut Context, _this: u32, hwndOwner: u32, dwFlags: u32) -> u32 {
        note("IDirectInput7::RunControlPanel");
        crate::dinput::IDirectInput::RunControlPanel(ctx, 0, hwndOwner, dwFlags)
    }

    /// HRESULT (HINSTANCE hinst; DWORD dwVersion)
    // Wine: dlls/dinput/dinput.c dinput7_Initialize: no instance is DIERR_INVALIDPARAM, version 0
    // DIERR_NOTINITIALIZED, one past 0x700 DIERR_OLDDIRECTINPUTVERSION, one between the known
    // releases DIERR_BETADIRECTINPUTVERSION; the first good one is kept.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, hinst: u32, dwVersion: u32) -> u32 {
        note("IDirectInput7::Initialize");
        if hinst == 0 {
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
        let hr = IDirectInput8::CreateDevice(ctx, this, rguid, pvOut, lpUnknownOuter);
        if hr != DI_OK {
            return hr;
        }
        let device = ctx.memory.read::<u32>(pvOut);
        let hr = crate::dinput8::IDirectInputDevice8::QueryInterface(ctx, device, riid, pvOut);
        crate::dinput8::IDirectInputDevice8::Release(ctx, device);
        hr
    }
}

/// DirectInputCreateEx's work (Wine: dlls/dinput/dinput.c DirectInputCreateEx): an IID other
/// than IDirectInputA/W, 2A/W, 7A/W is DIERR_NOINTERFACE (*out untouched); no out E_POINTER;
/// then the object, initialized with `hinst` and `version` (failing that, its error, with *out
/// NULL). With an outer object the answer is DI_OK and *out NULL, as Wine does.
pub fn create_ex(
    ctx: &mut Context,
    hinst: u32,
    version: u32,
    riid: u32,
    out: u32,
    outer: u32,
) -> u32 {
    let Some(w) = answers(ctx, riid).filter(|_| iid_name(ctx, riid) != Some("IID_IUnknown")) else {
        return DIERR_NOINTERFACE;
    };
    if out == 0 {
        return E_POINTER;
    }
    // Without "dynamic dinput7" (and dinput8) in the program's layout the methods have no
    // addresses: refused,
    // logged (as dsound_propset's IKsPropertySet), rather than a vtable of nothing.
    // Its devices are DirectInput 8's (dinput8.rs): "dynamic dinput8" too.
    let registered = |dll: &str, methods: &[&str], built: bool| {
        built
            || methods
                .iter()
                .all(|m| crate::kernel32::lookup_export(dll, m).is_some())
    };
    let ok = registered(
        DLL,
        IDirectInput7::EXPORTS,
        unsafe { *std::ptr::addr_of!(IDirectInput7::VTABLE) } != 0,
    ) && registered(
        "dinput8",
        crate::dinput8::IDirectInputDevice8::EXPORTS,
        unsafe { *std::ptr::addr_of!(crate::dinput8::IDirectInputDevice8::VTABLE) } != 0,
    );
    if !ok {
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
