//! wbemprox.dll: WMI's COM objects, as far as Prey (2006) asks them for the video memory:
//! CoCreateInstance(CLSID_WbemLocator), IWbemLocator::ConnectServer("\\.\root\CIMV2"),
//! CoSetProxyBlanket, IWbemServices::CreateInstanceEnum("Win32_VideoController"),
//! IEnumWbemClassObject::Next, IWbemClassObject::Get("AdapterRAM").
//!
//! There is one namespace, root\CIMV2, with one class, Win32_VideoController, of one instance:
//! the adapter our Direct3D reports, with AdapterRAM, Name, Description and DeviceID. Every
//! other method of the four interfaces has its slot and answers WBEM_E_NOT_SUPPORTED.
//!
//! Interfaces and method order: include/wbemcli.idl. Behaviour: Microsoft Learn's pages for
//! the methods and for Win32_VideoController, and Wine 12's dlls/wbemprox/tests.

// provenance-default: clean (Microsoft Learn's WMI pages and include/wbemcli.idl; no Wine implementation)

#![allow(non_snake_case)]

use std::{collections::BTreeMap, sync::Mutex};

use runtime::Context;

use crate::{
    com::{self, com_methods},
    guest,
};

const DLL: &str = "wbemprox";
/// The only class there is.
const CLASS: &str = "Win32_VideoController";
/// The longest name read from the program, in UTF-16 units.
const NAME_LIMIT: u32 = 1024;

const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
// HRESULT_FROM_WIN32(RPC_S_SERVER_UNAVAILABLE)
const SERVER_UNAVAILABLE: u32 = 0x8007_06ba;
// include/wbemcli.idl (WBEMSTATUS)
const WBEM_S_FALSE: u32 = 1;
const WBEM_E_FAILED: u32 = 0x8004_1001;
const WBEM_E_NOT_FOUND: u32 = 0x8004_1002;
const WBEM_E_OUT_OF_MEMORY: u32 = 0x8004_1006;
const WBEM_E_INVALID_PARAMETER: u32 = 0x8004_1008;
const WBEM_E_INVALID_NAMESPACE: u32 = 0x8004_100e;
const WBEM_E_INVALID_CLASS: u32 = 0x8004_1010;
const WBEM_E_INVALID_OPERATION: u32 = 0x8004_1016;
const WBEM_E_LOCAL_CREDENTIALS: u32 = 0x8004_1064;
/// WBEM_E_NOT_SUPPORTED. The E_ name is what dllexport reads as a refusal: a method that only
/// returns it is listed as one, and a call to it logged by name.
const E_NOT_SUPPORTED: u32 = 0x8004_100c;

const WBEM_FLAG_RETURN_IMMEDIATELY: u32 = 0x10;
const WBEM_FLAG_FORWARD_ONLY: u32 = 0x20;
const CIM_STRING: u32 = 8;
const CIM_UINT32: u32 = 19;
const VT_I4: u32 = 3;
const VT_BSTR: u32 = 8;

const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_IWBEMLOCATOR: u128 = 0xdc12a687_737f_11cf_884d_00aa004b2e24;
const IID_IWBEMSERVICES: u128 = 0x9556dc99_828c_11cf_a37e_00aa003240c7;
const IID_IENUMWBEMCLASSOBJECT: u128 = 0x027947e1_d731_11ce_a357_000000000001;
const IID_IWBEMCLASSOBJECT: u128 = 0xdc12a681_737f_11cf_884d_00aa004b2e24;

/// What an object is beyond its table. None refers to another, so any release order is safe.
#[derive(Clone, Copy)]
struct Object {
    refs: u32,
    /// An enumerator: its one instance has been handed out.
    taken: bool,
    /// An enumerator made with WBEM_FLAG_FORWARD_ONLY.
    forward_only: bool,
    /// An enumerator of a class there isn't: Next tells the error.
    unknown_class: bool,
}

const NEW: Object = Object {
    refs: 1,
    taken: false,
    forward_only: false,
    unknown_class: false,
};

static OBJECTS: Mutex<BTreeMap<u32, Object>> = Mutex::new(BTreeMap::new());

/// The lock is held for `f` alone: never across another DLL's code or the heap.
fn objects<R>(f: impl FnOnce(&mut BTreeMap<u32, Object>) -> R) -> R {
    f(&mut OBJECTS.lock().unwrap_or_else(|e| e.into_inner()))
}

fn guid(ctx: &Context, addr: u32) -> Option<u128> {
    let bytes = guest::user_bytes(&ctx.memory, addr, 16)?;
    Some(crate::dxdiagn::guid_value(bytes.try_into().ok()?))
}

/// The NUL-terminated wide string at `addr`. The idl says BSTR, but programs pass plain strings
/// (Prey does), so no length before it is read. None for a NULL or bad pointer, or no NUL within
/// NAME_LIMIT.
fn name_at(ctx: &Context, addr: u32) -> Option<String> {
    let mut units = Vec::new();
    for i in 0..NAME_LIMIT {
        let at = addr.checked_add(i.checked_mul(2)?)?;
        let unit = guest::user_bytes(&ctx.memory, at, 2)?;
        match u16::from_le_bytes(unit.try_into().ok()?) {
            0 => return Some(String::from_utf16_lossy(&units)),
            u => units.push(u),
        }
    }
    None
}

fn put(ctx: &mut Context, at: u32, value: u32) -> bool {
    guest::write_user(&mut ctx.memory, at, &value.to_le_bytes())
}

/// Free a property's value nobody took.
fn free_value(ctx: &mut Context, vt: u32, value: u32) {
    if vt == VT_BSTR {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, value.wrapping_sub(4));
    }
}

/// Get's type and flavor, each where the caller gave a place.
fn tell_type(ctx: &mut Context, cim: u32, pType: u32, plFlavor: u32) -> u32 {
    if pType != 0 {
        put(ctx, pType, cim);
    }
    if plFlavor != 0 {
        put(ctx, plFlavor, 0);
    }
    S_OK
}

fn add_ref(this: u32) -> u32 {
    objects(|all| {
        all.get_mut(&this).map_or(0, |o| {
            o.refs = o.refs.saturating_add(1);
            o.refs
        })
    })
}

/// The count after one Release; at 0 the object is freed.
fn release(ctx: &mut Context, this: u32) -> u32 {
    let left = objects(|all| {
        let o = all.get_mut(&this)?;
        o.refs = o.refs.saturating_sub(1);
        let left = o.refs;
        if left == 0 {
            all.remove(&this);
        }
        Some(left)
    });
    if left == Some(0) {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, this);
    }
    left.unwrap_or(0)
}

fn query_interface(
    ctx: &mut Context,
    this: u32,
    riid: u32,
    ppv: u32,
    iid: u128,
    iface: &str,
) -> u32 {
    if ppv == 0 || !put(ctx, ppv, 0) {
        return E_POINTER;
    }
    let Some(asked) = guid(ctx, riid) else {
        return E_POINTER;
    };
    if asked != IID_IUNKNOWN && asked != iid {
        crate::faked::qi_refused(&ctx.memory, DLL, iface, riid);
        return E_NOINTERFACE;
    }
    add_ref(this);
    put(ctx, ppv, this);
    S_OK
}

/// Register a new object and write its pointer to `out`.
fn hand_out(ctx: &mut Context, out: u32, made: Result<u32, u32>, object: Object) -> u32 {
    let obj = match made {
        Ok(obj) => obj,
        Err(hr) => return hr,
    };
    objects(|all| all.insert(obj, object));
    if !put(ctx, out, obj) {
        release(ctx, obj);
        return WBEM_E_INVALID_PARAMETER;
    }
    S_OK
}

/// A new locator for CoCreateInstance, as the interface `riid` asks.
pub fn create(ctx: &mut Context, outer: u32, riid: u32) -> Result<u32, u32> {
    if outer != 0 {
        return Err(CLASS_E_NOAGGREGATION);
    }
    let Some(asked) = guid(ctx, riid) else {
        return Err(E_POINTER);
    };
    if asked != IID_IUNKNOWN && asked != IID_IWBEMLOCATOR {
        crate::faked::qi_refused(&ctx.memory, DLL, "IWbemLocator", riid);
        return Err(E_NOINTERFACE);
    }
    let obj = IWbemLocator::try_new(ctx)?;
    objects(|all| all.insert(obj, NEW));
    Ok(obj)
}

/// Whether `path` names this machine's root\CIMV2; if not, what ConnectServer returns. The
/// forms are those of Wine 12's dlls/wbemprox/tests/services.c:106-132.
fn namespace(path: &str) -> Result<(), u32> {
    let separator = ['\\', '/'];
    let rest = match path.strip_prefix(separator) {
        None => path,
        Some(after) => {
            // \\server\namespace: one leading separator alone names nothing, three are a
            // malformed parameter.
            let Some(after) = after.strip_prefix(separator) else {
                return Err(WBEM_E_INVALID_NAMESPACE);
            };
            if after.starts_with(separator) {
                return Err(WBEM_E_INVALID_PARAMETER);
            }
            let (server, rest) = match after.split_once(separator) {
                Some((server, rest)) => (server, Some(rest)),
                None => (after, None),
            };
            let local = server == "."
                || server.eq_ignore_ascii_case("localhost")
                || server.eq_ignore_ascii_case(crate::kernel32::COMPUTER_NAME);
            if !local && !server.is_empty() {
                crate::faked::faked!(
                    "wbemprox",
                    "ConnectServer to another machine: RPC server unavailable"
                );
                return Err(SERVER_UNAVAILABLE);
            }
            match rest {
                Some(rest) if local => rest,
                _ => return Err(WBEM_E_INVALID_NAMESPACE),
            }
        }
    };
    let mut parts = rest.split(separator);
    let root = parts.next().is_some_and(|p| p.eq_ignore_ascii_case("root"));
    match (root, parts.next(), parts.next()) {
        (true, Some(p), None) if p.eq_ignore_ascii_case("cimv2") => Ok(()),
        (true, ..) => {
            crate::faked::faked!("wbemprox", "ConnectServer: no namespace but root\\CIMV2");
            Err(WBEM_E_INVALID_NAMESPACE)
        }
        _ => Err(WBEM_E_INVALID_NAMESPACE),
    }
}

/// Win32_VideoController.AdapterRAM for `bytes` of video memory. The property is 32 bits, and
/// Prey reads it signed: 2 GB and more is limited to just below.
pub(crate) fn adapter_ram(bytes: u32) -> u32 {
    bytes.min(i32::MAX as u32)
}

/// The adapter's description as our Direct3D reports it (D3DADAPTER_IDENTIFIER9.Description),
/// read through scratch memory on the process heap.
fn adapter_description(ctx: &mut Context) -> Option<String> {
    const ID_SIZE: u32 = 1100; // sizeof(D3DADAPTER_IDENTIFIER9)
    let buf = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, ID_SIZE)?;
    let ok = crate::d3d9::IDirect3D9::GetAdapterIdentifier(ctx, 0, 0, 0, buf) == S_OK;
    // Description follows Driver[512].
    let text: [u8; 512] = ctx.memory.read(buf.wrapping_add(512));
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, buf);
    ok.then(|| {
        text.iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as char)
            .collect()
    })
}

pub mod IWbemLocator {
    use super::*;

    com_methods!(
        "IWbemLocator",
        ["QueryInterface", "AddRef", "Release", "ConnectServer"]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_interface(ctx, this, riid, ppvObject, IID_IWBEMLOCATOR, "IWbemLocator")
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }

    /// The locale, the security flags and the context change nothing here.
    // Wine: dlls/wbemprox/tests/services.c test_IWbemLocator
    #[win32_derive::dllexport]
    pub fn ConnectServer(
        ctx: &mut Context,
        _this: u32,
        strNetworkResource: u32,
        strUser: u32,
        strPassword: u32,
        _strLocale: u32,
        _lSecurityFlags: u32,
        strAuthority: u32,
        _pCtx: u32,
        ppNamespace: u32,
    ) -> u32 {
        // Microsoft, ConnectServer: the pointer is NULL on an error.
        if ppNamespace == 0 || !put(ctx, ppNamespace, 0) {
            return WBEM_E_INVALID_PARAMETER;
        }
        let Some(path) = name_at(ctx, strNetworkResource) else {
            return WBEM_E_INVALID_PARAMETER;
        };
        if let Err(hr) = namespace(&path) {
            return hr;
        }
        // Microsoft, "WMI Error Constants": "User specified a username/password/authority on a
        // local connection." (learn.microsoft.com/en-us/windows/win32/wmisdk/wmi-error-constants)
        // Wine 12's run of tools/wineprobe/wbemprox_chain.c gives S_OK for a user and password.
        // An empty string names nobody (wbemprox_review1.c, "ConnectServer empty user").
        let names = |p: u32| p != 0 && name_at(ctx, p).as_deref() != Some("");
        if names(strUser) || names(strPassword) || names(strAuthority) {
            return WBEM_E_LOCAL_CREDENTIALS;
        }
        let made = IWbemServices::try_new(ctx);
        hand_out(ctx, ppNamespace, made, NEW)
    }
}

pub mod IWbemServices {
    use super::*;

    com_methods!(
        "IWbemServices",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "OpenNamespace",
            "CancelAsyncCall",
            "QueryObjectSink",
            "GetObject",
            "GetObjectAsync",
            "PutClass",
            "PutClassAsync",
            "DeleteClass",
            "DeleteClassAsync",
            "CreateClassEnum",
            "CreateClassEnumAsync",
            "PutInstance",
            "PutInstanceAsync",
            "DeleteInstance",
            "DeleteInstanceAsync",
            "CreateInstanceEnum",
            "CreateInstanceEnumAsync",
            "ExecQuery",
            "ExecQueryAsync",
            "ExecNotificationQuery",
            "ExecNotificationQueryAsync",
            "ExecMethod",
            "ExecMethodAsync"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// IClientSecurity, which Windows' proxy also has, is refused: CoSetProxyBlanket is how
    /// programs reach it.
    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_interface(
            ctx,
            this,
            riid,
            ppvObject,
            IID_IWBEMSERVICES,
            "IWbemServices",
        )
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }

    /// The instances are there at once. With WBEM_FLAG_RETURN_IMMEDIATELY (a semisynchronous
    /// call) an unknown class is the enumerator's to tell, at Next.
    // Wine: include/wbemcli.idl IWbemServices::CreateInstanceEnum
    #[win32_derive::dllexport]
    pub fn CreateInstanceEnum(
        ctx: &mut Context,
        _this: u32,
        strFilter: u32,
        lFlags: u32,
        _pCtx: u32,
        ppEnum: u32,
    ) -> u32 {
        if ppEnum == 0 || !put(ctx, ppEnum, 0) {
            return WBEM_E_INVALID_PARAMETER;
        }
        let Some(class) = name_at(ctx, strFilter) else {
            return WBEM_E_INVALID_PARAMETER;
        };
        let unknown_class = !class.eq_ignore_ascii_case(CLASS);
        if unknown_class {
            crate::faked::hit_dyn(
                "faked",
                DLL,
                &format!("CreateInstanceEnum of {class}: the only class is {CLASS}"),
            );
            if lFlags & WBEM_FLAG_RETURN_IMMEDIATELY == 0 {
                return WBEM_E_INVALID_CLASS;
            }
        }
        let made = IEnumWbemClassObject::try_new(ctx);
        let object = Object {
            forward_only: lFlags & WBEM_FLAG_FORWARD_ONLY != 0,
            unknown_class,
            ..NEW
        };
        hand_out(ctx, ppEnum, made, object)
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn OpenNamespace(
        _ctx: &mut Context,
        _this: u32,
        _strNamespace: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppWorkingNamespace: u32,
        _ppResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn CancelAsyncCall(_ctx: &mut Context, _this: u32, _pSink: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn QueryObjectSink(
        _ctx: &mut Context,
        _this: u32,
        _lFlags: u32,
        _ppResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetObject(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppObject: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetObjectAsync(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn PutClass(
        _ctx: &mut Context,
        _this: u32,
        _pObject: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn PutClassAsync(
        _ctx: &mut Context,
        _this: u32,
        _pObject: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn DeleteClass(
        _ctx: &mut Context,
        _this: u32,
        _strClass: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn DeleteClassAsync(
        _ctx: &mut Context,
        _this: u32,
        _strClass: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn CreateClassEnum(
        _ctx: &mut Context,
        _this: u32,
        _strSuperclass: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppEnum: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn CreateClassEnumAsync(
        _ctx: &mut Context,
        _this: u32,
        _strSuperclass: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn PutInstance(
        _ctx: &mut Context,
        _this: u32,
        _pInst: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn PutInstanceAsync(
        _ctx: &mut Context,
        _this: u32,
        _pInst: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn DeleteInstance(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn DeleteInstanceAsync(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn CreateInstanceEnumAsync(
        _ctx: &mut Context,
        _this: u32,
        _strFilter: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecQuery(
        _ctx: &mut Context,
        _this: u32,
        _strQueryLanguage: u32,
        _strQuery: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppEnum: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecQueryAsync(
        _ctx: &mut Context,
        _this: u32,
        _strQueryLanguage: u32,
        _strQuery: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecNotificationQuery(
        _ctx: &mut Context,
        _this: u32,
        _strQueryLanguage: u32,
        _strQuery: u32,
        _lFlags: u32,
        _pCtx: u32,
        _ppEnum: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecNotificationQueryAsync(
        _ctx: &mut Context,
        _this: u32,
        _strQueryLanguage: u32,
        _strQuery: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecMethod(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _strMethodName: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pInParams: u32,
        _ppOutParams: u32,
        _ppCallResult: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn ExecMethodAsync(
        _ctx: &mut Context,
        _this: u32,
        _strObjectPath: u32,
        _strMethodName: u32,
        _lFlags: u32,
        _pCtx: u32,
        _pInParams: u32,
        _pResponseHandler: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }
}

pub mod IEnumWbemClassObject {
    use super::*;

    com_methods!(
        "IEnumWbemClassObject",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Reset",
            "Next",
            "NextAsync",
            "Clone",
            "Skip"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        let iid = IID_IENUMWBEMCLASSOBJECT;
        query_interface(ctx, this, riid, ppvObject, iid, "IEnumWbemClassObject")
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }

    /// Microsoft, Reset: it fails for a forward-only enumerator (the code isn't given).
    // Wine: dlls/wbemprox/tests/query.c test_IEnumWbemClassObject_Next
    #[win32_derive::dllexport]
    pub fn Reset(_ctx: &mut Context, this: u32) -> u32 {
        objects(|all| match all.get_mut(&this) {
            None => WBEM_E_FAILED,
            Some(o) if o.forward_only => WBEM_E_INVALID_OPERATION,
            Some(o) => {
                o.taken = false;
                S_OK
            }
        })
    }

    /// Nothing is waited for, whatever the timeout. At most the one instance is written.
    // Wine: dlls/wbemprox/tests/query.c test_IEnumWbemClassObject_Next
    #[win32_derive::dllexport]
    pub fn Next(
        ctx: &mut Context,
        this: u32,
        _lTimeout: u32,
        uCount: u32,
        apObjects: u32,
        puReturned: u32,
    ) -> u32 {
        if apObjects == 0 || puReturned == 0 || !put(ctx, puReturned, 0) {
            return WBEM_E_INVALID_PARAMETER;
        }
        if uCount == 0 {
            return S_OK;
        }
        if objects(|all| all.get(&this).is_some_and(|o| o.unknown_class)) {
            return WBEM_E_INVALID_CLASS;
        }
        // Claimed under the lock, so that two threads don't both get it.
        let claimed = objects(|all| {
            all.get_mut(&this)
                .map(|o| !std::mem::replace(&mut o.taken, true))
        });
        match claimed {
            None => return WBEM_E_FAILED,
            Some(false) => return WBEM_S_FALSE,
            Some(true) => {}
        }
        let made = IWbemClassObject::try_new(ctx);
        let hr = hand_out(ctx, apObjects, made, NEW);
        if hr != S_OK {
            objects(|all| {
                if let Some(o) = all.get_mut(&this) {
                    o.taken = false;
                }
            });
            return hr;
        }
        put(ctx, puReturned, 1);
        if uCount == 1 { S_OK } else { WBEM_S_FALSE }
    }

    /// Microsoft, Clone: a copy at the same position; not for a forward-only enumerator.
    // Wine: include/wbemcli.idl IEnumWbemClassObject::Clone
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, this: u32, ppEnum: u32) -> u32 {
        if ppEnum == 0 || !put(ctx, ppEnum, 0) {
            return WBEM_E_INVALID_PARAMETER;
        }
        let Some(object) = objects(|all| all.get(&this).copied()) else {
            return WBEM_E_FAILED;
        };
        if object.forward_only {
            return WBEM_E_INVALID_OPERATION;
        }
        let made = try_new(ctx);
        hand_out(ctx, ppEnum, made, Object { refs: 1, ..object })
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn NextAsync(_ctx: &mut Context, _this: u32, _uCount: u32, _pSink: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn Skip(_ctx: &mut Context, _this: u32, _lTimeout: u32, _nCount: u32) -> u32 {
        E_NOT_SUPPORTED
    }
}

pub mod IWbemClassObject {
    use super::*;

    com_methods!(
        "IWbemClassObject",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetQualifierSet",
            "Get",
            "Put",
            "Delete",
            "GetNames",
            "BeginEnumeration",
            "Next",
            "EndEnumeration",
            "GetPropertyQualifierSet",
            "Clone",
            "GetObjectText",
            "SpawnDerivedClass",
            "SpawnInstance",
            "CompareTo",
            "GetPropertyOrigin",
            "InheritsFrom",
            "GetMethod",
            "PutMethod",
            "DeleteMethod",
            "BeginMethodEnumeration",
            "NextMethod",
            "EndMethodEnumeration",
            "GetMethodQualifierSet",
            "GetMethodOrigin"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        let iid = IID_IWBEMCLASSOBJECT;
        query_interface(ctx, this, riid, ppvObject, iid, "IWbemClassObject")
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/wbemprox/tests/services.c test_IClientSecurity
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        release(ctx, this)
    }

    /// The VARIANT is the caller's to clear; it isn't written on an error.
    // Wine: dlls/wbemprox/tests/query.c test_Win32_ComputerSystem
    #[win32_derive::dllexport]
    pub fn Get(
        ctx: &mut Context,
        _this: u32,
        wszName: u32,
        lFlags: u32,
        pVal: u32,
        pType: u32,
        plFlavor: u32,
    ) -> u32 {
        // Microsoft, Get: lFlags must be 0. Without a pVal the type and flavor are still told
        // (tools/wineprobe/wbemprox_review1.c, "Get AdapterRAM, no VARIANT": type 0x13; "Get
        // Name, no VARIANT": 0x8; flavor 0).
        if lFlags != 0 {
            return WBEM_E_INVALID_PARAMETER;
        }
        let Some(name) = name_at(ctx, wszName) else {
            return WBEM_E_INVALID_PARAMETER;
        };
        let is = |property: &str| name.eq_ignore_ascii_case(property);
        let (vt, cim, value) = if is("AdapterRAM") {
            // A fixed size, not what is still available: tools/wineprobe/wbemprox_review1.wine.txt,
            // "AdapterRAM: same" while "GetAvailableTextureMem: less". The amount is the video
            // memory our d3d9 reports, not a recorded number.
            (
                VT_I4,
                CIM_UINT32,
                adapter_ram(crate::cpu_info::video_memory()),
            )
        } else {
            let text = if is("Name") || is("Description") {
                let Some(text) = adapter_description(ctx) else {
                    return WBEM_E_FAILED;
                };
                text
            } else if is("DeviceID") {
                "VideoController1".to_string()
            } else {
                crate::faked::hit_dyn("faked", DLL, &format!("{CLASS} has no property {name}"));
                return WBEM_E_NOT_FOUND;
            };
            match crate::dxdiagn::alloc_bstr(ctx, &text) {
                0 => return WBEM_E_OUT_OF_MEMORY,
                bstr => (VT_BSTR, CIM_STRING, bstr),
            }
        };
        if pVal == 0 {
            free_value(ctx, vt, value);
            return tell_type(ctx, cim, pType, plFlavor);
        }
        // VARIANT: vt, three reserved words, the value, four unused bytes.
        let variant = [vt, 0, value, 0].map(u32::to_le_bytes).concat();
        if !guest::write_user(&mut ctx.memory, pVal, &variant) {
            free_value(ctx, vt, value);
            return WBEM_E_INVALID_PARAMETER;
        }
        tell_type(ctx, cim, pType, plFlavor)
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetQualifierSet(_ctx: &mut Context, _this: u32, _ppQualSet: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn Put(
        _ctx: &mut Context,
        _this: u32,
        _wszName: u32,
        _lFlags: u32,
        _pVal: u32,
        _Type: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn Delete(_ctx: &mut Context, _this: u32, _wszName: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetNames(
        _ctx: &mut Context,
        _this: u32,
        _wszQualifierName: u32,
        _lFlags: u32,
        _pQualifierVal: u32,
        _pNames: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn BeginEnumeration(_ctx: &mut Context, _this: u32, _lEnumFlags: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn Next(
        _ctx: &mut Context,
        _this: u32,
        _lFlags: u32,
        _strName: u32,
        _pVal: u32,
        _pType: u32,
        _plFlavor: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn EndEnumeration(_ctx: &mut Context, _this: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetPropertyQualifierSet(
        _ctx: &mut Context,
        _this: u32,
        _wszProperty: u32,
        _ppQualSet: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn Clone(_ctx: &mut Context, _this: u32, _ppCopy: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetObjectText(
        _ctx: &mut Context,
        _this: u32,
        _lFlags: u32,
        _pstrObjectText: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn SpawnDerivedClass(
        _ctx: &mut Context,
        _this: u32,
        _lFlags: u32,
        _ppNewClass: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn SpawnInstance(_ctx: &mut Context, _this: u32, _lFlags: u32, _ppNewInstance: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn CompareTo(_ctx: &mut Context, _this: u32, _lFlags: u32, _pCompareTo: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetPropertyOrigin(
        _ctx: &mut Context,
        _this: u32,
        _wszName: u32,
        _pstrClassName: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn InheritsFrom(_ctx: &mut Context, _this: u32, _strAncestor: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetMethod(
        _ctx: &mut Context,
        _this: u32,
        _wszName: u32,
        _lFlags: u32,
        _ppInSignature: u32,
        _ppOutSignature: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn PutMethod(
        _ctx: &mut Context,
        _this: u32,
        _wszName: u32,
        _lFlags: u32,
        _pInSignature: u32,
        _pOutSignature: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn DeleteMethod(_ctx: &mut Context, _this: u32, _wszName: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn BeginMethodEnumeration(_ctx: &mut Context, _this: u32, _lEnumFlags: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn NextMethod(
        _ctx: &mut Context,
        _this: u32,
        _lFlags: u32,
        _pstrName: u32,
        _ppInSignature: u32,
        _ppOutSignature: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn EndMethodEnumeration(_ctx: &mut Context, _this: u32) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetMethodQualifierSet(
        _ctx: &mut Context,
        _this: u32,
        _wszMethod: u32,
        _ppQualSet: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }

    // Not implemented: the wrapper logs the call by name (faked::builtin).
    #[win32_derive::dllexport]
    pub fn GetMethodOrigin(
        _ctx: &mut Context,
        _this: u32,
        _wszMethodName: u32,
        _pstrClassName: u32,
    ) -> u32 {
        E_NOT_SUPPORTED
    }
}

#[cfg(test)]
#[path = "wbemprox_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "wbemprox_review_tests.rs"]
mod tests_review;
