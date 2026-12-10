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

/// Call method `slot` of the guest COM object `obj` with `args` after `this`; None if its vtable
/// entry isn't code.
fn call_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let vtable = ctx.memory.read::<u32>(obj);
    let method = ctx
        .memory
        .read::<u32>(vtable.wrapping_add(slot.wrapping_mul(4)));
    let f = ctx.try_indirect32(method)?;
    let all: Vec<u32> = std::iter::once(obj).chain(args.iter().copied()).collect();
    Some(ctx.call_guest(f, &all))
}

/// CoCreateInstance of a registered in-process server: None when the class isn't one (see
/// class_object); else the HRESULT, with *ppv the object (NULL on failure).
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
) -> Option<u32> {
    if clsctx & CLSCTX_INPROC_SERVER == 0 {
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
    let hr = class_object(ctx, rclsid, clsctx, scratch.wrapping_add(8), scratch);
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
