//! The host's Vulkan loader: opened once, its functions put in the slots.
//!
//! A slot holds the loader's own entry point, which finds the device by the handle it is given, so
//! one slot serves all devices ("Architecture of the Vulkan Loader Interfaces": trampolines).
//! vkGetDeviceProcAddr's results serve one device only and never go into a slot.

use crate::generated::{NAMES, SLOTS, call};
use crate::{Caller, Cmd, vk};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// The loader library, or a driver that can stand in for it. macOS finds neither by its name alone
/// where Homebrew puts them: /opt/homebrew on Apple silicon, /usr/local on Intel.
const LIBRARIES: &[&CStr] = if cfg!(target_os = "macos") {
    &[
        c"libvulkan.1.dylib",
        c"/opt/homebrew/lib/libvulkan.1.dylib",
        c"/usr/local/lib/libvulkan.1.dylib",
        c"libMoltenVK.dylib",
        c"/opt/homebrew/lib/libMoltenVK.dylib",
        c"/usr/local/lib/libMoltenVK.dylib",
    ]
} else {
    &[c"libvulkan.so.1"]
};

struct Library(*mut c_void);

// SAFETY: a dlopen handle: every thread may use it, and it is never closed.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    fn symbol(&self, name: &str) -> Option<*mut ()> {
        let name = CString::new(name).ok()?;
        // SAFETY: the handle is open, the name ends in a zero.
        let p = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!p.is_null()).then_some(p.cast())
    }
}

static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();

/// Which instance each living handle belongs to. A physical device belongs to the instance that
/// listed it, a device to its physical device's.
struct Owners {
    /// (physical device, instance)
    physical: Vec<(usize, usize)>,
    /// (device, instance)
    devices: Vec<(usize, usize)>,
    /// The living instances whose entry point a slot holds, for the commands looked up by name.
    filled: BTreeMap<u16, Vec<usize>>,
}

static OWNERS: Mutex<Owners> = Mutex::new(Owners {
    physical: Vec::new(),
    devices: Vec::new(),
    filled: BTreeMap::new(),
});

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens the loader the first time. False: this machine has none (logged once).
pub fn open() -> bool {
    LIBRARY.get_or_init(load).is_some()
}

fn load() -> Option<Library> {
    open_first(LIBRARIES)
}

/// The first of these that is a Vulkan library, its functions put in the slots.
fn open_first(names: &[&CStr]) -> Option<Library> {
    let mut why = Vec::new();
    for name in names {
        // SAFETY: runs the library's constructors, as any program linked with it does.
        let p = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if p.is_null() {
            // SAFETY: dlerror returns null or a string valid until this thread's next dl call.
            let e = unsafe {
                let e = libc::dlerror();
                (!e.is_null()).then(|| CStr::from_ptr(e).to_string_lossy().into_owned())
            };
            why.push(e.unwrap_or_else(|| format!("{name:?} not opened")));
            continue;
        }
        let lib = Library(p);
        if lib.symbol("vkGetInstanceProcAddr").is_none() {
            log::error!("vulkan: {name:?} has no vkGetInstanceProcAddr, not used");
            why.push(format!("{name:?} isn't Vulkan"));
            continue;
        }
        for (name, slot) in NAMES.iter().zip(&SLOTS) {
            if let Some(f) = lib.symbol(name) {
                slot.store(f, Relaxed);
            }
        }
        log::info!("vulkan: {name:?} opened");
        return Some(lib);
    }
    log::error!(
        "vulkan: no Vulkan loader on this machine ({}): no instance can be created",
        why.join("; ")
    );
    None
}

/// True once per key: for messages that would repeat.
pub(crate) fn once(key: &str) -> bool {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut said = lock(&SAID);
    // The keys can hold a program's strings: no more of them than anyone reads.
    if said.len() >= 4096 || said.contains(key) {
        return false;
    }
    said.insert(key.to_string())
}

/// What an empty slot calls.
pub(crate) fn missing(cmd: Cmd) {
    static SAID: [AtomicBool; NAMES.len()] = [const { AtomicBool::new(false) }; NAMES.len()];
    if SAID
        .get(cmd.index())
        .is_some_and(|s| !s.swap(true, Relaxed))
    {
        log::error!(
            "vulkan: {} called, which this machine's Vulkan hasn't provided: it fails",
            cmd.name()
        );
    }
}

/// A front end refused a function of the program that this command can do without.
pub(crate) fn callbacks_ignored(cmd: Cmd, what: &str, why: vk::VkResult) {
    if once(&format!("ignored {}", cmd.name())) {
        log::warn!(
            "vulkan: {}: the program's {what} not used ({why})",
            cmd.name()
        );
    }
}

/// These physical devices were listed for this instance.
pub(crate) fn listed(
    instance: vk::VkInstance,
    devices: impl Iterator<Item = vk::VkPhysicalDevice>,
) {
    let mut o = lock(&OWNERS);
    for d in devices {
        let pair = (d as usize, instance as usize);
        if !o.physical.contains(&pair) {
            o.physical.push(pair);
        }
    }
}

/// Before the host destroys it: its handles may come back as another instance's at once.
pub(crate) fn instance_destroyed(instance: vk::VkInstance) {
    let instance = instance as usize;
    let mut o = lock(&OWNERS);
    o.physical.retain(|(_, i)| *i != instance);
    o.devices.retain(|(_, i)| *i != instance);
    for by in o.filled.values_mut() {
        by.retain(|i| *i != instance);
    }
}

pub(crate) fn device_created(physical: vk::VkPhysicalDevice, device: vk::VkDevice) {
    let mut o = lock(&OWNERS);
    let found = o.physical.iter().find(|(p, _)| *p == physical as usize);
    if let Some((_, instance)) = found.copied() {
        o.devices.push((device as usize, instance));
    }
}

/// Before the host destroys it.
pub(crate) fn device_destroyed(device: vk::VkDevice) {
    lock(&OWNERS).devices.retain(|(d, _)| *d != device as usize);
}

/// Puts what the loader answers for this instance in the command's slot, if the library doesn't
/// export the function by name. False: the command can't be called.
unsafe fn fill(cmd: Cmd, name: &CStr, instance: vk::VkInstance) -> bool {
    let Some(Some(library)) = LIBRARY.get() else {
        return false;
    };
    if library.symbol(cmd.name()).is_some() {
        return true;
    }
    // SAFETY: the caller's instance is alive.
    let Some(f) = (unsafe { call::vkGetInstanceProcAddr(instance, name.as_ptr()) }) else {
        return false;
    };
    let Some(slot) = SLOTS.get(cmd.index()) else {
        return false;
    };
    let f = f as *mut ();
    let instance = instance as usize;
    let mut owners = lock(&OWNERS);
    let by = owners.filled.entry(cmd.0).or_default();
    // The loader hands out one entry a function; only for a device function newer than itself it
    // makes one for each instance, in the order they are asked for. Then two instances can't share
    // the slot.
    if slot.load(Relaxed) != f && by.iter().any(|i| *i != instance) {
        log::error!(
            "vulkan: {} has another entry point in each instance: not available in the second",
            cmd.name()
        );
        return false;
    }
    if !by.contains(&instance) {
        by.push(instance);
    }
    slot.store(f, Relaxed);
    true
}

/// The command of that name; an unknown one is logged once.
unsafe fn known(name: &CStr) -> Option<Cmd> {
    let name = name.to_string_lossy();
    let cmd = Cmd::by_name(&name);
    if cmd.is_none() && once(&format!("function {name}")) {
        log::warn!("vulkan: the program looks up {name}, a function not known here: gets NULL");
    }
    cmd
}

/// vkGetInstanceProcAddr: the host decides whether there is such a function, the program gets the
/// front end's.
pub(crate) unsafe fn instance_function<C: Caller>(
    caller: &C,
    instance: vk::VkInstance,
    name: &CStr,
) -> vk::PFN_vkVoidFunction {
    unsafe {
        let cmd = known(name)?;
        call::vkGetInstanceProcAddr(instance, name.as_ptr())?;
        if !instance.is_null() && !fill(cmd, name, instance) {
            return None;
        }
        caller.entry(cmd)
    }
}

/// vkGetDeviceProcAddr, the same.
pub(crate) unsafe fn device_function<C: Caller>(
    caller: &C,
    device: vk::VkDevice,
    name: &CStr,
) -> vk::PFN_vkVoidFunction {
    unsafe {
        let cmd = known(name)?;
        call::vkGetDeviceProcAddr(device, name.as_ptr())?;
        // Asked of the device's own instance: another may not have the extension the function comes
        // from, or be destroyed by another thread meanwhile. This one can't be: a program destroys
        // an instance after its devices ("vkDestroyInstance", valid usage).
        let owners = lock(&OWNERS);
        let found = owners.devices.iter().find(|(d, _)| *d == device as usize);
        let found = found.map(|(_, i)| *i);
        drop(owners);
        let Some(instance) = found else {
            log::error!("vulkan: {name:?} looked up for a device not created here: gets NULL");
            return None;
        };
        if !fill(cmd, name, instance as vk::VkInstance) {
            if once(&format!("entry {name:?}")) {
                log::error!("vulkan: the loader has no entry point for {name:?}: gets NULL");
            }
            return None;
        }
        caller.entry(cmd)
    }
}

/// Whether the library has the command, for the few that an old one may lack.
pub(crate) fn exports(cmd: Cmd) -> bool {
    matches!(LIBRARY.get(), Some(Some(l)) if l.symbol(cmd.name()).is_some())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn libraries_that_are_missing_or_not_vulkan_are_passed_over() {
        let useless: [&CStr; 2] = [c"/nowhere/libvulkan.so.1", c"libc.so.6"];
        assert!(open_first(&useless).is_none());
        let [missing, not_vulkan] = useless;
        // (libvulkan1 is needed by tests/layout.rs too.)
        assert!(open_first(&[missing, not_vulkan, c"libvulkan.so.1"]).is_some());
    }
}
