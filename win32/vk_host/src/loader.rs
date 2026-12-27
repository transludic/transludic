//! The host's Vulkan loader: opened once, its functions put in the slots.
//!
//! A slot holds the loader's own entry point, which finds the device by the handle it is given, so
//! one slot serves all devices ("Architecture of the Vulkan Loader Interfaces": trampolines).
//! vkGetDeviceProcAddr's results serve one device only and never go into a slot.

use crate::generated::{NAMES, SLOTS, call};
use crate::{Caller, Cmd, vk};
use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// The loader library, or a driver that can stand in for it.
const LIBRARIES: &[&CStr] = if cfg!(target_os = "macos") {
    &[c"libvulkan.1.dylib", c"libMoltenVK.dylib"]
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

/// The instances alive, oldest first.
static INSTANCES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens the loader the first time. False: this machine has none (logged once).
pub fn open() -> bool {
    LIBRARY.get_or_init(load).is_some()
}

fn load() -> Option<Library> {
    for name in LIBRARIES {
        // SAFETY: runs the library's constructors, as any program linked with it does.
        let p = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if p.is_null() {
            continue;
        }
        let lib = Library(p);
        if lib.symbol("vkGetInstanceProcAddr").is_none() {
            log::error!("vulkan: {name:?} has no vkGetInstanceProcAddr, not used");
            continue;
        }
        for (name, slot) in NAMES.iter().zip(&SLOTS) {
            if let Some(f) = lib.symbol(name) {
                slot.store(f, Relaxed);
            }
        }
        return Some(lib);
    }
    // SAFETY: dlerror returns null or a string valid until this thread's next dl call.
    let why = unsafe {
        let e = libc::dlerror();
        (!e.is_null()).then(|| CStr::from_ptr(e).to_string_lossy().into_owned())
    };
    log::error!(
        "vulkan: no Vulkan loader on this machine ({}): no instance can be created",
        why.unwrap_or_default()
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

pub(crate) fn instance_created(instance: vk::VkInstance) {
    lock(&INSTANCES).push(instance as usize);
}

pub(crate) fn instance_destroyed(instance: vk::VkInstance) {
    lock(&INSTANCES).retain(|i| *i != instance as usize);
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
    let old = slot.load(Relaxed);
    // The loader hands out one entry a function; only for a device function newer than itself it
    // makes one for each instance, in the order they are asked for. Then two instances can't share
    // the slot.
    let taken = old != f && filled(cmd) && lock(&INSTANCES).len() > 1;
    if taken {
        log::error!(
            "vulkan: {} has another entry point in each instance: not available in the second",
            cmd.name()
        );
        return false;
    }
    note_filled(cmd);
    slot.store(f, Relaxed);
    true
}

static FILLED: [AtomicBool; NAMES.len()] = [const { AtomicBool::new(false) }; NAMES.len()];

fn filled(cmd: Cmd) -> bool {
    FILLED.get(cmd.index()).is_some_and(|f| f.load(Relaxed))
}

fn note_filled(cmd: Cmd) {
    if let Some(f) = FILLED.get(cmd.index()) {
        f.store(true, Relaxed);
    }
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
        // The loader's entry is the same for every instance (see fill), so any live one will do.
        let instance = lock(&INSTANCES).last().copied()?;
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
