//! Instances: which extensions a program is told of, creation, the reported version.

use crate::chain::Chain;
use crate::generated::{LEFT_OUT, call, cmd};
use crate::{Caller, Extension, list, loader, vk};
use std::ffi::{CStr, c_char};

/// The part of the host's list this caller may see. What is held back is logged once.
pub fn offered<C: Caller>(
    caller: &C,
    host: Vec<vk::VkExtensionProperties>,
) -> Vec<vk::VkExtensionProperties> {
    let mut hidden = Vec::new();
    let mut keep = host;
    keep.retain(|x| {
        let name = list::extension_name(x);
        let yes = Extension::by_name(&name).is_some_and(|x| caller.offers(x));
        if !yes && loader::once(&format!("hidden {name}")) {
            hidden.push(name);
        }
        yes
    });
    if !hidden.is_empty() {
        log::info!(
            "vulkan: the host has these extensions, the program isn't told of them: {}",
            hidden.join(", ")
        );
    }
    keep
}

/// Whether every requested extension is one this caller may use; the first others are logged.
pub fn may_enable<C: Caller>(caller: &C, names: &[&CStr], what: &str) -> bool {
    let mut ok = true;
    for name in names {
        let name = name.to_string_lossy();
        if Extension::by_name(&name).is_some_and(|x| caller.offers(x)) {
            continue;
        }
        ok = false;
        let why = LEFT_OUT.iter().find(|(n, _)| *n == name);
        let why = why.map_or("not known here, or not for this program", |(_, why)| why);
        log::warn!("vulkan: {what}: extension {name} refused ({why})");
    }
    ok
}

/// After the host's refusal: which of the requested it doesn't have, or that it lists them all.
pub fn log_absent(names: &[&CStr], host: &[vk::VkExtensionProperties], what: &str) {
    let mut absent = false;
    for name in names {
        let name = name.to_string_lossy();
        if !host.iter().any(|x| list::extension_name(x) == name) {
            absent = true;
            log::warn!("vulkan: {what}: this machine has no extension {name}");
        }
    }
    if !absent {
        log::warn!("vulkan: {what}: the host refuses the extensions {names:?}, all of them listed");
    }
}

pub unsafe fn host_extensions(
    layer: *const c_char,
) -> Result<Vec<vk::VkExtensionProperties>, vk::VkResult> {
    list::whole(list::NO_EXTENSION, |n, p| unsafe {
        call::vkEnumerateInstanceExtensionProperties(layer, n, p)
    })
}

/// What the host has for the extensions of the layers named, too: those can be enabled as well.
unsafe fn extensions_with_layers(layers: &[&CStr]) -> Vec<vk::VkExtensionProperties> {
    unsafe {
        let mut all = host_extensions(std::ptr::null()).unwrap_or_default();
        for l in layers {
            all.append(&mut host_extensions(l.as_ptr()).unwrap_or_default());
        }
        all
    }
}

pub unsafe fn create<C: Caller>(
    caller: &C,
    info: *const vk::VkInstanceCreateInfo,
    allocator: *const vk::VkAllocationCallbacks,
    out: *mut vk::VkInstance,
) -> vk::VkResult {
    const WHAT: &str = "vkCreateInstance";
    if !loader::open() {
        return vk::VK_ERROR_INCOMPATIBLE_DRIVER;
    }
    unsafe {
        let mut info = *info;
        let names = list::names(info.ppEnabledExtensionNames, info.enabledExtensionCount);
        if !may_enable(caller, &names, WHAT) {
            return vk::VK_ERROR_EXTENSION_NOT_PRESENT;
        }
        let mut chain = Chain::new(info.pNext.cast());
        if let Err(e) = chain.function_pointers(caller, cmd::vkCreateInstance) {
            return e;
        }
        info.pNext = chain.head().cast();

        // MoltenVK isn't a conformant driver: the loader lists it only to who asks
        // (VK_KHR_portability_enumeration). A Windows program doesn't know to ask. The extension of
        // its devices depends on VK_KHR_get_physical_device_properties2: without that nobody
        // answers what such a device lacks (device.rs ask).
        let mut enable: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
        let portability = c"VK_KHR_portability_enumeration";
        if cfg!(target_os = "macos")
            && !names.contains(&portability)
            && let Ok(host) = host_extensions(std::ptr::null())
            && host
                .iter()
                .any(|x| list::extension_name(x).as_bytes() == portability.to_bytes())
        {
            log::info!(
                "vulkan: {WHAT}: {portability:?} and its flag added, to be told of MoltenVK"
            );
            enable.push(portability.as_ptr());
            let features = c"VK_KHR_get_physical_device_properties2";
            let listed = |x| list::extension_name(x).as_bytes() == features.to_bytes();
            if !names.contains(&features) && host.iter().any(listed) {
                log::info!("vulkan: {WHAT}: {features:?} added, to ask what MoltenVK lacks");
                enable.push(features.as_ptr());
            }
            info.flags |= vk::VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR;
            info.enabledExtensionCount = u32::try_from(enable.len()).unwrap_or(u32::MAX);
            info.ppEnabledExtensionNames = enable.as_ptr();
        }

        let r = call::vkCreateInstance(&info, allocator, out);
        match r {
            vk::VK_SUCCESS => {}
            vk::VK_ERROR_EXTENSION_NOT_PRESENT => {
                let layers = list::names(info.ppEnabledLayerNames, info.enabledLayerCount);
                log_absent(&names, &extensions_with_layers(&layers), WHAT);
            }
            vk::VK_ERROR_LAYER_NOT_PRESENT => {
                let layers = list::names(info.ppEnabledLayerNames, info.enabledLayerCount);
                log::warn!("{WHAT}: this machine lacks one of the layers {layers:?}");
            }
            e => log::warn!("vulkan: {WHAT} failed: {e}"),
        }
        r
    }
}

/// The version told to the program: no later than the registry this crate is made from. A later
/// one has functions that nothing here knows, and a program would call what it can't look up.
pub fn cap(version: u32) -> u32 {
    let ours = vk::VK_HEADER_VERSION_COMPLETE;
    if version > ours && loader::once("version cap") {
        let v = |v: u32| format!("{}.{}.{}", (v >> 22) & 0x7f, (v >> 12) & 0x3ff, v & 0xfff);
        log::info!(
            "vulkan: the host has version {}, the program is told {}",
            v(version),
            v(ours)
        );
    }
    version.min(ours)
}
