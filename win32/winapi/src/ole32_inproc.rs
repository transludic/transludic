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

/// The class object of a registered in-process server: None when the class has no
/// InprocServer32 key (the caller goes on to its own classes or REGDB_E_CLASSNOTREG); else the
/// HRESULT, with *ppv written by the server's DllGetClassObject on success.
// Wine: combase.c com_get_class_object (open_key_for_clsid "InprocServer32", then
// apartment_get_inproc_class_object -> apartment_add_dll: LoadLibraryExW fails E_ACCESSDENIED,
// no DllGetClassObject export CO_E_DLLNOTFOUND; else the export's result).
pub(crate) fn class_object(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> Option<u32> {
    let key = format!("CLSID\\{}\\InprocServer32", clsid_key(ctx, rclsid));
    let dll = crate::advapi32::registry_string(HKEY_CLASSES_ROOT, &key, "")?;
    // Only a translated module can serve: a registered system DLL the program doesn't have fails
    // to load, as on Windows without the file.
    let base = match crate::program::load(ctx, &dll) {
        Some(Ok(base)) => base,
        _ => {
            log::warn!("CoGetClassObject: {key}: {dll} isn't one of the program's modules");
            return Some(E_ACCESSDENIED);
        }
    };
    let Some(get) = crate::program::get_proc_address(base, "DllGetClassObject") else {
        return Some(CO_E_DLLNOTFOUND);
    };
    let f = ctx.indirect32(get);
    Some(ctx.call_guest(f, &[rclsid, riid, ppv]))
}

/// CoCreateInstance of a registered in-process server: None when the class has no
/// InprocServer32 key; else the HRESULT, with *ppv the object (NULL on failure).
// Wine: combase.c CoCreateInstanceEx: the class object as IClassFactory, CreateInstance(outer,
// riid), the factory released; return_multi_qi with the one interface asked for.
pub(crate) fn create_instance(
    ctx: &mut Context,
    rclsid: u32,
    outer: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    // Guest scratch: the factory's slot, the created object's slot, IID_IClassFactory.
    let scratch = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 24);
    ctx.memory.write::<u32>(scratch, 0);
    ctx.memory.write::<u32>(scratch + 4, 0);
    ctx.memory.write::<[u8; 16]>(scratch + 8, IID_ICLASSFACTORY);
    let hr = match class_object(ctx, rclsid, scratch + 8, scratch) {
        None => {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, scratch);
            return None;
        }
        Some(hr) => hr,
    };
    let hr = if hr != 0 {
        hr
    } else {
        let factory = ctx.memory.read::<u32>(scratch);
        let vtable = ctx.memory.read::<u32>(factory);
        // IClassFactory: QueryInterface, AddRef, Release, CreateInstance, LockServer.
        let create = ctx.indirect32(ctx.memory.read::<u32>(vtable + 12));
        let hr = ctx.call_guest(create, &[factory, outer, riid, scratch + 4]);
        let release = ctx.indirect32(ctx.memory.read::<u32>(vtable + 8));
        ctx.call_guest(release, &[factory]);
        hr
    };
    let obj = if hr == 0 {
        ctx.memory.read::<u32>(scratch + 4)
    } else {
        0
    };
    ctx.memory.write::<u32>(ppv, obj);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);
    Some(hr)
}
