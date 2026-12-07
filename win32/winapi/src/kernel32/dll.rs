use runtime::Context;

use crate::{Ptr, kernel32::lock, stub};

pub type HMODULE = u32;

/// DLLs provides LoadLibrary and GetProcAddress implementations.
/// It's a trait so it can be hooked by unpackers that want to implement custom logic.
pub trait DLLs: Send {
    /// Register a function as available through GetProcAddress. Called from
    /// generated init code, once per function the translator reserved an
    /// address for.
    fn register_export(&mut self, dll: &str, func: &str, addr: u32);

    /// Count a DLL as loaded (GetModuleHandle and LoadLibrary find it) without registering
    /// any of its functions: a system DLL the program imports only unimplemented functions of.
    /// Nothing by default: an implementation that hooks loading (the unpackers) decides itself.
    fn register_module(&mut self, _dll: &str) {}

    fn load_library(&mut self, filename: &str) -> HMODULE;
    fn module_handle(&self, dll: &str) -> Option<HMODULE>;
    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32;

    /// The DLL name (lowercase, without ".dll") a handle from `module_handle` stands for. None
    /// by default (an implementation without such handles).
    fn module_name(&self, _hmodule: HMODULE) -> Option<String> {
        None
    }
}

/// Default implementation of DLLs.
/// Functions the translated program can look up by name at runtime.
///
/// A statically linked import is dispatched by the translator, but a program
/// that goes through LoadLibrary/GetProcAddress needs an actual address to
/// call. The translator picks one per function (the same synthetic addresses it
/// uses for imports, so they resolve through the block table) and registers it
/// here from the generated init code.
#[derive(Default)]
pub struct Exports {
    /// (dll, function) -> address, with dll lowercased and without ".dll".
    functions: Vec<(String, String, u32)>,
    /// Module handles handed out by LoadLibrary, in registration order.
    modules: Vec<String>,
}

/// Module handles are synthetic; the value only has to be non-null and
/// distinguishable.
const MODULE_HANDLE_BASE: HMODULE = 0xd11_0000;

fn normalize_module_name(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap();
    // Lowercase first: stripping ".dll" before folding case misses "Foo.Dll".
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".dll").unwrap_or(&name).to_string()
}

impl DLLs for Exports {
    /// Register a function as available through GetProcAddress. Called from
    /// generated init code, once per function the translator reserved an
    /// address for.
    fn register_export(&mut self, dll: &str, func: &str, addr: u32) {
        let dll = normalize_module_name(dll);
        if !self.modules.contains(&dll) {
            self.modules.push(dll.clone());
        }
        self.functions.push((dll, func.to_string(), addr));
    }

    fn register_module(&mut self, dll: &str) {
        let dll = normalize_module_name(dll);
        if !self.modules.contains(&dll) {
            self.modules.push(dll);
        }
    }

    fn load_library(&mut self, filename: &str) -> HMODULE {
        let Some(hmodule) = self.module_handle(filename) else {
            return 0;
        };
        hmodule
    }

    fn module_handle(&self, name: &str) -> Option<HMODULE> {
        let name = normalize_module_name(name);
        let index = self.modules.iter().position(|module| *module == name)?;
        Some(MODULE_HANDLE_BASE + index as u32)
    }

    fn module_name(&self, hmodule: HMODULE) -> Option<String> {
        let index = hmodule.checked_sub(MODULE_HANDLE_BASE)?;
        self.modules.get(usize::try_from(index).ok()?).cloned()
    }

    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32 {
        let Some(index) = hmodule.checked_sub(MODULE_HANDLE_BASE) else {
            return 0;
        };
        let Some(module) = self.modules.get(index as usize) else {
            return 0;
        };
        let Some((_, _, addr)) = self
            .functions
            .iter()
            .find(|(dll, name, _)| dll == module && name == proc_name)
        else {
            return 0;
        };

        *addr
    }
}

/// Register a function as available through GetProcAddress; the entry point
/// the generated init code calls.
pub fn register_export(dll: &str, func: &str, addr: u32) {
    lock().dlls.register_export(dll, func, addr);
}

/// Count a DLL as loaded without exporting anything from it; the entry point the generated
/// init code calls.
pub fn register_module(dll: &str) {
    lock().dlls.register_module(dll);
}

/// The address registered for a function with `register_export`, if any.
pub fn lookup_export(dll: &str, func: &str) -> Option<u32> {
    let mut state = lock();
    let hmodule = state.dlls.module_handle(dll)?;
    Some(state.dlls.get_proc_address(hmodule, func)).filter(|&addr| addr != 0)
}

/// The Windows path of a translated module of the program (null = the exe).
/// A translated module's Windows path; for a builtin DLL's handle (LoadLibrary of a winapi
/// DLL), its file in the system directory, where Windows keeps its own DLLs.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameW (the loader's path of the module; builtins
// are in system32)
fn module_path(hModule: HMODULE) -> Option<std::borrow::Cow<'static, str>> {
    let base = if hModule == 0 {
        lock().image_base
    } else {
        hModule
    };
    if let Some(m) = crate::program::find_by_base(base) {
        return Some(m.path.into());
    }
    let name = lock().dlls.module_name(base)?;
    Some(format!("{}\\{name}.dll", super::wide::SYSTEM_DIR).into())
}

/// Copy `units` (without terminator) into a buffer of `size` units, as GetModuleFileName does:
/// truncated output still gets a terminator and returns `size`.
fn copy_module_path<T: Copy + Default>(units: &[T], size: u32) -> (Vec<T>, u32) {
    if size == 0 {
        return (Vec::new(), 0);
    }
    let n = units.len().min(size as usize - 1);
    let mut out = units[..n].to_vec();
    out.push(T::default());
    let ret = if units.len() >= size as usize {
        size
    } else {
        n as u32
    };
    (out, ret)
}

/// A module's path (`module_path`); 0 with ERROR_MOD_NOT_FOUND for an unknown handle.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameA
#[win32_derive::dllexport]
pub fn GetModuleFileNameA(
    ctx: &mut Context,
    hModule: HMODULE,
    lpFilename: Ptr<u8>,
    nSize: u32,
) -> u32 {
    let Some(path) = module_path(hModule) else {
        crate::kernel32::set_last_error(126); // ERROR_MOD_NOT_FOUND
        return stub!(0);
    };
    let (out, ret) = copy_module_path(path.as_bytes(), nSize);
    for (i, b) in out.iter().enumerate() {
        ctx.memory.write::<u8>(lpFilename.addr + i as u32, *b);
    }
    ret
}

/// A module's path (`module_path`); 0 with ERROR_MOD_NOT_FOUND for an unknown handle.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameW
#[win32_derive::dllexport]
pub fn GetModuleFileNameW(
    ctx: &mut Context,
    hModule: HMODULE,
    lpFilename: Ptr<u16>,
    nSize: u32,
) -> u32 {
    let Some(path) = module_path(hModule) else {
        crate::kernel32::set_last_error(126); // ERROR_MOD_NOT_FOUND
        return stub!(0);
    };
    let units: Vec<u16> = path.encode_utf16().collect();
    let (out, ret) = copy_module_path(&units, nSize);
    for (i, u) in out.iter().enumerate() {
        ctx.memory.write::<u16>(lpFilename.addr + 2 * i as u32, *u);
    }
    ret
}

fn module_handle(name: Option<String>) -> HMODULE {
    let kernel32 = lock();
    let Some(name) = name else {
        // A null name asks for the running executable itself.
        return kernel32.image_base;
    };
    if let Some(data) = crate::program::find_by_name(&name) {
        return if crate::program::is_loaded(data) {
            data.base
        } else {
            0
        };
    }
    match kernel32.dlls.module_handle(&name) {
        Some(handle) => handle,
        None => {
            warn_once(format!("GetModuleHandle({name}): not loaded"));
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn GetModuleHandleW(ctx: &mut Context, lpModuleName: Ptr<u16>) -> HMODULE {
    let name =
        (lpModuleName.addr != 0).then(|| ctx.memory.read_wstr(lpModuleName.addr).to_string_lossy());
    module_handle(name)
}

#[win32_derive::dllexport]
pub fn GetModuleHandleA(ctx: &mut Context, lpModuleName: Ptr<u8>) -> HMODULE {
    if lpModuleName.addr != 0 {
        let name = ctx.memory.read_str(lpModuleName.addr);
        if crate::program::find_by_name(&name).is_some() {
            return module_handle(Some(name));
        }
    }
    let kernel32 = lock();
    let Some(name) = (lpModuleName.addr != 0).then(|| ctx.memory.read_str(lpModuleName.addr))
    else {
        // A null name asks for the running executable itself.
        return kernel32.image_base;
    };
    match kernel32.dlls.module_handle(&name) {
        Some(handle) => handle,
        None => {
            warn_once(format!("GetModuleHandleA({name}): not loaded"));
            0
        }
    }
}

/// Log a warning once per message: some programs retry a missing DLL every frame (WC2R: a
/// LoadLibraryW each frame, whose warning, a console call on the web, was 8% of its main thread).
fn warn_once(msg: String) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
        std::sync::Mutex::new(None);
    if SEEN
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(msg.clone())
    {
        log::warn!("{msg}");
    }
}

fn load_library(ctx: &mut Context, filename: &str) -> HMODULE {
    // A translated module of the program: run its DllMain (with no lock held).
    if let Some(base) = crate::program::load(ctx, filename) {
        return base;
    }
    let addr = lock().dlls.load_library(filename);
    if addr == 0 {
        warn_once(format!(
            "LoadLibrary({filename}): not supported, returning null"
        ));
    }
    addr
}

#[win32_derive::dllexport]
pub fn LoadLibraryW(ctx: &mut Context, lpLibFileName: Ptr<u16>) -> HMODULE {
    let filename = ctx.memory.read_wstr(lpLibFileName.addr).to_string_lossy();
    load_library(ctx, &filename)
}

#[win32_derive::dllexport]
pub fn LoadLibraryA(ctx: &mut Context, lpLibFileName: Ptr<u8>) -> HMODULE {
    let filename = ctx.memory.read_str(lpLibFileName.addr);
    if crate::program::find_by_name(&filename).is_some() {
        return load_library(ctx, &filename);
    }
    let addr = lock().dlls.load_library(&filename);
    if addr == 0 {
        warn_once(format!(
            "LoadLibrary({filename}): not supported, returning null"
        ));
    }
    addr
}

#[win32_derive::dllexport]
pub fn FreeLibrary(_ctx: &mut Context, _hLibModule: HMODULE) -> bool {
    // Our modules are always resident.
    true
}

#[win32_derive::dllexport]
pub fn GetProcAddress(ctx: &mut Context, hModule: HMODULE, lpProcName: Ptr<u8>) -> u32 {
    // A name below 0x1000 is really an ordinal, per the API's convention.
    let name = if lpProcName.addr < 0x1000 {
        format!("ordinal{}", lpProcName.addr)
    } else {
        ctx.memory.read_str(lpProcName.addr)
    };
    if crate::program::find_by_base(hModule).is_some() {
        let addr = crate::program::get_proc_address(hModule, &name).unwrap_or(0);
        if addr == 0 {
            warn_once(format!(
                "GetProcAddress({hModule:#x}, {name}): no such export"
            ));
        }
        return addr;
    }
    let addr = lock().dlls.get_proc_address(hModule, &name);
    if addr == 0 {
        warn_once(format!(
            "GetProcAddress({hModule:#x}, {name}): not supported, returning null"
        ));
    }
    addr
}

#[cfg(test)]
mod module_file_name_tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    /// A builtin DLL's handle (LoadLibrary("d3d9.dll")) names its file in the system
    /// directory, as Windows' own DLLs are; an unknown handle is 0 with ERROR_MOD_NOT_FOUND.
    #[test]
    fn builtin_module_path() {
        in_own_process(concat!(module_path!(), "::builtin_module_path"), || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("D3D9.DLL", "Direct3DCreate9", 0x100);
            let h = lock().dlls.module_handle("d3d9").unwrap_or(0);
            assert_ne!(h, 0);
            let buf = 0x2000;
            let want = "C:\\WINDOWS\\SYSTEM\\d3d9.dll";
            let n = GetModuleFileNameA(&mut ctx, h, Ptr::new(buf), 260);
            assert_eq!(n as usize, want.len());
            let got: Vec<u8> = (0..n).map(|i| ctx.memory.read::<u8>(buf + i)).collect();
            assert_eq!(got, want.as_bytes());
            let n = GetModuleFileNameW(&mut ctx, h, Ptr::new(buf), 260);
            assert_eq!(n as usize, want.len());
            assert_eq!(
                GetModuleFileNameA(&mut ctx, h + 0x100, Ptr::new(buf), 260),
                0
            );
            assert_eq!(crate::kernel32::last_error(), 126);
        });
    }
}
