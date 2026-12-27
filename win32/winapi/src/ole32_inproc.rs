//! In-process COM servers that are modules of the program: a class registered under
//! HKCR\CLSID\{clsid}\InprocServer32 (THESEUS_REGISTRY) whose DLL the program translated, as a
//! game's own copy of a Microsoft COM DLL (Civilization IV's msxml3; deusex-web
//! plans/BUNDLED_MS_DLLS.md, issue 0952). CoGetClassObject loads the DLL and asks its
//! DllGetClassObject; CoCreateInstance then has the class factory make the object.
// provenance: wine-informed dlls/combase/combase.c com_get_class_object, CoCreateInstanceEx; dlls/combase/apartment.c apartment_add_dll

use runtime::Context;

const HKEY_CLASSES_ROOT: u32 = 0x8000_0000;
/// Wine: apartment.c apartment_add_dll: a DLL that won't load ("FIXME: or should this be
/// CO_E_DLLNOTFOUND?").
const E_ACCESSDENIED: u32 = 0x8007_0005;
const CO_E_DLLNOTFOUND: u32 = 0x8004_01f8;
const IID_ICLASSFACTORY: [u8; 16] = [0x01, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

/// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` of the GUID at `addr`, as registry keys name classes.
pub(crate) fn clsid_key(ctx: &Context, addr: u32) -> String {
    let g: [u8; 16] = ctx.memory.read(addr);
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    let tail: String = g[10..].iter().map(|b| format!("{b:02X}")).collect();
    format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{tail}}}",
        g[8], g[9]
    )
}

/// CLSCTX_INPROC_SERVER: only a request with it reads InprocServer32.
const CLSCTX_INPROC_SERVER: u32 = 0x1;
const E_UNEXPECTED: u32 = 0x8000_ffff;
const E_OUTOFMEMORY: u32 = 0x8007_000e;

/// FAILED(hr): the severity bit.
fn failed(hr: u32) -> bool {
    hr & 0x8000_0000 != 0
}

/// A refusal of a registered class, reported as a faked feature (CLSID and why).
fn refused(key: &str, why: &str) {
    crate::faked::hit_dyn("class", "ole32", &format!("{key}: {why}"));
}

/// The InprocServer32 path as Wine reads it (apartment.c get_object_dll_path): the default value,
/// between its quotes when it has a pair. (REG_EXPAND_SZ would be expanded first; winapi's
/// ExpandEnvironmentStrings expands nothing, so neither does this.)
fn dll_path(value: &str) -> String {
    if let Some((_, rest)) = value.split_once('"')
        && let Some((inner, _)) = rest.split_once('"')
    {
        return inner.to_string();
    }
    value.to_string()
}

/// The class object of a registered in-process server: None when the request has no
/// CLSCTX_INPROC_SERVER or the class has no InprocServer32 key (the caller goes on to its own
/// classes or REGDB_E_CLASSNOTREG); else the HRESULT, with *ppv written by the server's
/// DllGetClassObject on success.
// Wine: combase.c com_get_class_object (with CLSCTX_INPROC_SERVER: open_key_for_clsid
// "InprocServer32", then apartment_get_inproc_class_object -> apartment_add_dll: LoadLibraryExW
// fails E_ACCESSDENIED, no DllGetClassObject export CO_E_DLLNOTFOUND; else the export's result).
pub(crate) fn class_object(
    ctx: &mut Context,
    rclsid: u32,
    clsctx: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    if clsctx & CLSCTX_INPROC_SERVER == 0 {
        return None;
    }
    let key = format!("CLSID\\{}\\InprocServer32", clsid_key(ctx, rclsid));
    let dll = dll_path(&crate::advapi32::registry_string(
        HKEY_CLASSES_ROOT,
        &key,
        "",
    )?);
    // Only a translated module can serve: a registered system DLL the program doesn't have fails
    // to load, as on Windows without the file.
    let base = match crate::program::load(ctx, &dll) {
        Some(Ok(base)) => base,
        Some(Err(_)) => {
            log::warn!("CoGetClassObject: {key}: {dll} didn't load");
            refused(&key, &format!("{dll} didn't load (E_ACCESSDENIED)"));
            return Some(E_ACCESSDENIED);
        }
        None => {
            log::warn!("CoGetClassObject: {key}: {dll} isn't one of the program's modules");
            refused(
                &key,
                &format!("{dll} isn't one of the program's modules (E_ACCESSDENIED)"),
            );
            return Some(E_ACCESSDENIED);
        }
    };
    let Some(get) = crate::program::get_proc_address(base, "DllGetClassObject") else {
        refused(
            &key,
            &format!("{dll} has no DllGetClassObject (CO_E_DLLNOTFOUND)"),
        );
        return Some(CO_E_DLLNOTFOUND);
    };
    let Some(f) = ctx.try_indirect32(get) else {
        log::error!("CoGetClassObject: {dll}!DllGetClassObject at {get:#x} isn't code");
        return Some(E_UNEXPECTED);
    };
    Some(ctx.call_guest(f, &[rclsid, riid, ppv]))
}

/// A class object the program registered with CoRegisterClassObject (issue 1342).
struct Registered {
    clsid: [u8; 16],
    /// The apartment it was registered in (ole32::apartment_id).
    apartment: u64,
    clsctx: u32,
    cookie: u32,
    object: u32,
}

/// Registered class objects, oldest first, and the last cookie handed out.
static REGISTERED: std::sync::Mutex<(Vec<Registered>, u32)> =
    std::sync::Mutex::new((Vec::new(), 0));

fn registered<R>(f: impl FnOnce(&mut (Vec<Registered>, u32)) -> R) -> R {
    f(&mut REGISTERED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The first object registered for `clsid` in `apartment` with a context in `clsctx`, AddRef'd
/// (IUnknown slot 1); 0 if none.
// Wine: dlls/combase/combase.c com_get_registered_class_object
fn registered_object(ctx: &mut Context, clsid: &[u8; 16], apartment: u64, clsctx: u32) -> u32 {
    let object = registered(|(list, _)| {
        list.iter()
            .find(|r| r.apartment == apartment && r.clsctx & clsctx != 0 && &r.clsid == clsid)
            .map_or(0, |r| r.object)
    });
    if object != 0 {
        call_method(ctx, object, 1, &[]);
    }
    object
}

/// Whether a class object is registered for the class at `rclsid` in `apartment` with a
/// context in `clsctx`.
pub(crate) fn is_registered(
    ctx: &Context,
    rclsid: u32,
    apartment: Option<u64>,
    clsctx: u32,
) -> bool {
    let clsid: [u8; 16] = ctx.memory.read(rclsid);
    apartment.is_some_and(|apt| {
        registered(|(list, _)| {
            list.iter()
                .any(|r| r.apartment == apt && r.clsctx & clsctx != 0 && r.clsid == clsid)
        })
    })
}

/// REGCLS_MULTIPLEUSE: also an in-process server.
const REGCLS_MULTIPLEUSE: u32 = 1;
const CLSCTX_LOCAL_SERVER: u32 = 0x4;
const CO_E_OBJISREG: u32 = 0x8004_01fb;
const RPC_E_WRONG_THREAD: u32 = 0x8001_010e;
const E_INVALIDARG: u32 = 0x8007_0057;

/// CoRegisterClassObject in `apartment` (the caller checked the cookie and object pointers and
/// the apartment, and zeroed *cookie): S_OK with the new cookie written; a class already
/// registered there for an overlapping context CO_E_OBJISREG, or S_OK and no new entry with
/// REGCLS_MULTIPLEUSE.
// Wine: dlls/combase/combase.c CoRegisterClassObject. A CLSCTX_LOCAL_SERVER class isn't offered
// to other processes (rpc_register_local_server): there are none.
pub(crate) fn register_class(
    ctx: &mut Context,
    rclsid: u32,
    object: u32,
    clsctx: u32,
    flags: u32,
    cookie: u32,
    apartment: u64,
) -> u32 {
    let clsctx = if flags & REGCLS_MULTIPLEUSE != 0 {
        clsctx | CLSCTX_INPROC_SERVER
    } else {
        clsctx
    };
    let clsid: [u8; 16] = ctx.memory.read(rclsid);
    let found = registered_object(ctx, &clsid, apartment, clsctx);
    if found != 0 {
        call_method(ctx, found, 2, &[]);
        return if flags & REGCLS_MULTIPLEUSE != 0 {
            0
        } else {
            CO_E_OBJISREG
        };
    }
    if clsctx & CLSCTX_LOCAL_SERVER != 0 {
        crate::faked::hit_dyn(
            "differs",
            "ole32",
            "CoRegisterClassObject(CLSCTX_LOCAL_SERVER): not offered to other processes",
        );
    }
    let id = registered(|(list, next)| {
        *next = next.wrapping_add(1);
        if *next == 0 {
            *next = 1;
        }
        list.push(Registered {
            clsid,
            apartment,
            clsctx,
            cookie: *next,
            object,
        });
        *next
    });
    call_method(ctx, object, 1, &[]);
    ctx.memory.write::<u32>(cookie, id);
    0
}

/// CoRevokeClassObject from `apartment`: S_OK and the object released; a cookie of another
/// apartment RPC_E_WRONG_THREAD; an unknown one E_INVALIDARG.
// Wine: dlls/combase/combase.c CoRevokeClassObject, com_revoke_class_object
pub(crate) fn revoke_class(ctx: &mut Context, cookie: u32, apartment: u64) -> u32 {
    let taken = registered(|(list, _)| {
        let i = list.iter().position(|r| r.cookie == cookie)?;
        if list.get(i)?.apartment != apartment {
            return Some(Err(()));
        }
        Some(Ok(list.remove(i).object))
    });
    match taken {
        None => E_INVALIDARG,
        Some(Err(())) => RPC_E_WRONG_THREAD,
        Some(Ok(object)) => {
            call_method(ctx, object, 2, &[]);
            0
        }
    }
}

/// An apartment ended: its classes are revoked, their objects released.
// Wine: dlls/combase/apartment.c apartment_revoke_all_classes (from apartment_release)
pub(crate) fn revoke_apartment(ctx: &mut Context, apartment: u64) {
    let objects: Vec<u32> = registered(|(list, _)| {
        let (gone, kept) = std::mem::take(list)
            .into_iter()
            .partition(|r| r.apartment == apartment);
        *list = kept;
        gone.into_iter().map(|r| r.object).collect()
    });
    for object in objects {
        call_method(ctx, object, 2, &[]);
    }
}

/// The class object of a class registered in `apartment` for a context in `clsctx`, as
/// `riid` (its QueryInterface into *ppv): None when there is none.
// Wine: dlls/combase/combase.c com_get_class_object (registered classes first:
// IUnknown_QueryInterface(registered_obj, riid, obj), then its Release)
pub(crate) fn registered_class_object(
    ctx: &mut Context,
    rclsid: u32,
    apartment: Option<u64>,
    clsctx: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    let clsid: [u8; 16] = ctx.memory.read(rclsid);
    let object = registered_object(ctx, &clsid, apartment?, clsctx);
    if object == 0 {
        return None;
    }
    let hr = call_method(ctx, object, 0, &[riid, ppv]).unwrap_or(E_UNEXPECTED);
    call_method(ctx, object, 2, &[]);
    Some(hr)
}

/// Call method `slot` of the guest COM object `obj` with `args` after `this`; None if its vtable
/// entry isn't code.
pub(crate) fn call_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let vtable = ctx.memory.read::<u32>(obj);
    let method = ctx
        .memory
        .read::<u32>(vtable.wrapping_add(slot.wrapping_mul(4)));
    let f = ctx.try_indirect32(method)?;
    let all: Vec<u32> = std::iter::once(obj).chain(args.iter().copied()).collect();
    Some(ctx.call_guest(f, &all))
}

/// CoCreateInstance of a class object the program registered in `apartment` (issue 1342) or a
/// registered in-process server: None when the class is neither (see class_object); else the
/// HRESULT, with *ppv the object (NULL on failure).
// Wine: combase.c CoCreateInstanceEx: the class object as IClassFactory (FAILED: returned),
// CreateInstance(outer, riid), the factory released either way; FAILED: returned, else the object
// (return_multi_qi with the one interface asked for).
pub(crate) fn create_instance(
    ctx: &mut Context,
    rclsid: u32,
    outer: u32,
    clsctx: u32,
    riid: u32,
    ppv: u32,
    apartment: Option<u64>,
) -> Option<u32> {
    let mine = is_registered(ctx, rclsid, apartment, clsctx);
    if !mine && clsctx & CLSCTX_INPROC_SERVER == 0 {
        return None;
    }
    // Guest scratch: the factory's slot, the created object's slot, IID_IClassFactory.
    let Some(scratch) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, 24)
    else {
        ctx.memory.write::<u32>(ppv, 0);
        return Some(E_OUTOFMEMORY);
    };
    ctx.memory.write::<u32>(scratch, 0);
    ctx.memory.write::<u32>(scratch.wrapping_add(4), 0);
    ctx.memory
        .write::<[u8; 16]>(scratch.wrapping_add(8), IID_ICLASSFACTORY);
    let hr = if mine {
        registered_class_object(
            ctx,
            rclsid,
            apartment,
            clsctx,
            scratch.wrapping_add(8),
            scratch,
        )
    } else {
        class_object(ctx, rclsid, clsctx, scratch.wrapping_add(8), scratch)
    };
    let hr = match hr {
        None => {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, scratch);
            return None;
        }
        Some(hr) if failed(hr) => hr,
        Some(_) => match ctx.memory.read::<u32>(scratch) {
            0 => E_UNEXPECTED,
            factory => {
                // IClassFactory: QueryInterface, AddRef, Release, CreateInstance, LockServer.
                let hr = call_method(ctx, factory, 3, &[outer, riid, scratch.wrapping_add(4)]);
                let released = call_method(ctx, factory, 2, &[]);
                match (hr, released) {
                    (Some(hr), Some(_)) => hr,
                    _ => {
                        log::error!("CoCreateInstance: a class factory method isn't code");
                        E_UNEXPECTED
                    }
                }
            }
        },
    };
    let obj = if failed(hr) {
        0
    } else {
        ctx.memory.read::<u32>(scratch.wrapping_add(4))
    };
    ctx.memory.write::<u32>(ppv, obj);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);
    Some(hr)
}

#[cfg(test)]
#[path = "ole32_apartment_race_tests.rs"]
mod ole32_apartment_race_tests;
#[cfg(test)]
#[path = "ole32_regclass_tests.rs"]
mod ole32_regclass_tests;
