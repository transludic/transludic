//! Which instance a function is looked up on, with several alive, and what an instance is told, on
//! a host made of functions of this file.
#![cfg(target_os = "linux")]
#![allow(non_snake_case)]

use std::ffi::{CStr, c_char};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use vk_host::{SLOTS, api, cmd, loader, vk::*};

mod guest;
use guest::{Guest, Native, give, zeroed};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Instances get rising handles; an instance's physical devices are its own plus 1 and 2, a
/// device's handle is its physical device's plus 0x100.
static NEXT: AtomicUsize = AtomicUsize::new(0x1000);
/// The instances whose functions were asked for, since the last look.
static ASKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

unsafe extern "system" fn create_instance(
    _: *const VkInstanceCreateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkInstance,
) -> VkResult {
    unsafe { *out = NEXT.fetch_add(0x1000, Relaxed) as _ };
    VK_SUCCESS
}
unsafe extern "system" fn destroy_instance(_: VkInstance, _: *const VkAllocationCallbacks) {}

/// Not 0: every instance's physical device.
static SAME: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn physical_devices(
    i: VkInstance,
    count: *mut u32,
    out: *mut VkPhysicalDevice,
) -> VkResult {
    unsafe {
        *count = 1;
        if !out.is_null() {
            let same = SAME.load(Relaxed);
            *out = if same != 0 { same } else { i as usize + 1 } as _;
        }
    }
    VK_SUCCESS
}
unsafe extern "system" fn groups(
    i: VkInstance,
    count: *mut u32,
    out: *mut VkPhysicalDeviceGroupProperties,
) -> VkResult {
    unsafe {
        *count = 1;
        if !out.is_null() {
            (*out).physicalDeviceCount = 1;
            (*out).physicalDevices[0] = (i as usize + 2) as _;
        }
    }
    VK_SUCCESS
}

unsafe extern "system" fn features(_: VkPhysicalDevice, _: *mut VkPhysicalDeviceFeatures) {}
unsafe extern "system" fn no_extensions(
    _: VkPhysicalDevice,
    _: *const c_char,
    n: *mut u32,
    _: *mut VkExtensionProperties,
) -> VkResult {
    unsafe { *n = 0 };
    VK_SUCCESS
}
unsafe extern "system" fn create_device(
    p: VkPhysicalDevice,
    _: *const VkDeviceCreateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkDevice,
) -> VkResult {
    unsafe { *out = (p as usize + 0x100) as _ };
    VK_SUCCESS
}
unsafe extern "system" fn destroy_device(_: VkDevice, _: *const VkAllocationCallbacks) {}

unsafe extern "system" fn one() {}
unsafe extern "system" fn other() -> u32 {
    2
}
unsafe extern "system" fn device_address(_: VkDevice, _: *const c_char) -> PFN_vkVoidFunction {
    Some(one)
}

/// The same entry point for every instance.
const SHARED: &CStr = c"vkCmdPushDescriptorSetKHR";
/// Only instances at 0x1000 times an odd number have the extension.
const ODD: &CStr = c"vkSetDebugUtilsObjectNameEXT";
/// Another entry point for the odd and the even ones.
const OWN: &CStr = c"vkCmdSetRasterizationSamplesEXT";

unsafe extern "system" fn instance_address(
    i: VkInstance,
    name: *const c_char,
) -> PFN_vkVoidFunction {
    lock(&ASKED).push(i as usize);
    let odd = (i as usize >> 12) & 1 == 1;
    match unsafe { CStr::from_ptr(name) } {
        n if n == ODD && !odd => None,
        n if n == OWN && !odd => {
            // SAFETY: never called.
            Some(unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> u32, unsafe extern "system" fn()>(
                    other,
                )
            })
        }
        _ => Some(one),
    }
}

/// The count told is too small until this is off, as if the list grew between the calls.
static GROWS: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn instance_extensions(
    _: *const c_char,
    count: *mut u32,
    out: *mut VkExtensionProperties,
) -> VkResult {
    let names = [
        c"VK_KHR_surface",
        c"VK_KHR_xlib_surface",
        c"VK_KHR_display",
        c"VK_VT_from_the_future",
        c"VK_EXT_debug_utils",
    ];
    unsafe {
        if out.is_null() && GROWS.swap(false, Relaxed) {
            *count = 1;
            return VK_SUCCESS;
        }
        give(&names, count, out)
    }
}

fn host() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = lock(&ONE);
    assert!(loader::open(), "this machine has no Vulkan loader");
    let instance_extensions = instance_extensions as *mut ();
    for (c, f) in [
        (cmd::vkCreateInstance, create_instance as *mut ()),
        (cmd::vkDestroyInstance, destroy_instance as *mut ()),
        (cmd::vkEnumeratePhysicalDevices, physical_devices as *mut ()),
        (cmd::vkEnumeratePhysicalDeviceGroups, groups as *mut ()),
        (cmd::vkEnumeratePhysicalDeviceGroupsKHR, groups as *mut ()),
        (cmd::vkGetPhysicalDeviceFeatures, features as *mut ()),
        (
            cmd::vkEnumerateDeviceExtensionProperties,
            no_extensions as *mut (),
        ),
        (cmd::vkCreateDevice, create_device as *mut ()),
        (cmd::vkDestroyDevice, destroy_device as *mut ()),
        (cmd::vkGetDeviceProcAddr, device_address as *mut ()),
        (cmd::vkGetInstanceProcAddr, instance_address as *mut ()),
        (
            cmd::vkEnumerateInstanceExtensionProperties,
            instance_extensions,
        ),
    ] {
        SLOTS[c.index()].store(f, Relaxed);
    }
    one
}

/// An instance whose handle is an odd multiple of 0x1000, or an even one.
fn instance(odd: usize) -> VkInstance {
    while (NEXT.load(Relaxed) >> 12) & 1 != odd {
        NEXT.fetch_add(0x1000, Relaxed);
    }
    let info = VkInstanceCreateInfo {
        sType: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        ..zeroed()
    };
    let mut i = null_mut();
    let r = unsafe { api::vkCreateInstance(&Native, &info, null(), &mut i) };
    assert_eq!(r, VK_SUCCESS);
    i
}

fn destroy(i: VkInstance) {
    unsafe { api::vkDestroyInstance(&Native, i, null()) }
}

#[derive(Clone, Copy, Debug)]
enum From {
    List,
    Groups,
    GroupsKHR,
}

fn device(i: VkInstance, from: From) -> VkDevice {
    let info = VkDeviceCreateInfo {
        sType: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        ..zeroed()
    };
    let (mut n, mut p, mut d) = (1, null_mut(), null_mut());
    let mut g = zeroed::<VkPhysicalDeviceGroupProperties>();
    unsafe {
        let r = match from {
            From::List => api::vkEnumeratePhysicalDevices(&Native, i, &mut n, &mut p),
            From::Groups => api::vkEnumeratePhysicalDeviceGroups(&Native, i, &mut n, &mut g),
            From::GroupsKHR => api::vkEnumeratePhysicalDeviceGroupsKHR(&Native, i, &mut n, &mut g),
        };
        assert_eq!(r, VK_SUCCESS);
        if p.is_null() {
            p = g.physicalDevices[0];
        }
        let r = api::vkCreateDevice(&Native, p, &info, null(), &mut d);
        assert_eq!(r, VK_SUCCESS);
    }
    d
}

/// Whether the function is found for the device, and the instances asked.
fn look_up(d: VkDevice, name: &CStr) -> (bool, Vec<usize>) {
    lock(&ASKED).clear();
    let f = unsafe { api::vkGetDeviceProcAddr(&Native, d, name.as_ptr()) };
    (f.is_some(), std::mem::take(&mut *lock(&ASKED)))
}

/// A lookup asks the device's own instance: another may lack the extension, or be destroyed by
/// another thread at that moment, and then the loader aborts the process.
#[test]
fn a_device_function_is_asked_of_the_devices_instance() {
    let _host = host();
    for from in [From::List, From::Groups, From::GroupsKHR] {
        let (a, b, c) = (instance(1), instance(0), instance(1));
        let d = device(b, From::List);
        assert_eq!(look_up(d, ODD), (false, vec![b as usize]));
        let d = device(a, from);
        assert_eq!(look_up(d, ODD), (true, vec![a as usize]), "{from:?}");
        assert_eq!(look_up(d, SHARED), (true, vec![a as usize]));
        destroy(b);
        destroy(c);
        assert_eq!(look_up(d, ODD), (true, vec![a as usize]));
        unsafe { api::vkDestroyDevice(&Native, d, null()) };
        // Nobody's device: nobody is asked.
        assert_eq!(look_up(d, ODD), (false, vec![]));
        destroy(a);
    }
}

#[test]
fn two_devices_of_two_instances() {
    let _host = host();
    let (a, b) = (instance(1), instance(1));
    let (of_a, of_b) = (device(a, From::List), device(b, From::List));
    for (d, i) in [(of_a, a), (of_b, b), (of_a, a)] {
        assert_eq!(look_up(d, SHARED), (true, vec![i as usize]));
    }
    for (d, i) in [(of_b, b), (of_a, a)] {
        unsafe { api::vkDestroyDevice(&Native, d, null()) };
        destroy(i);
    }
}

/// The host may give a destroyed instance's physical device to the next one again.
#[test]
fn a_physical_device_handle_comes_back() {
    let _host = host();
    let a = instance(1);
    SAME.store(0x9000_0001, Relaxed);
    let d = device(a, From::List);
    unsafe { api::vkDestroyDevice(&Native, d, null()) };
    destroy(a);
    let b = instance(1);
    let again = device(b, From::List);
    SAME.store(0, Relaxed);
    assert_eq!(d, again);
    assert_eq!(look_up(again, SHARED), (true, vec![b as usize]));
    unsafe { api::vkDestroyDevice(&Native, again, null()) };
    destroy(b);
}

/// One slot serves all instances: a function with an entry point of its own in each is there for the
/// first only, and for another once that is gone.
#[test]
fn an_entry_point_that_differs_between_instances() {
    let _host = host();
    let (a, b) = (instance(1), instance(0));
    let look_up = |i| unsafe { api::vkGetInstanceProcAddr(&Native, i, OWN.as_ptr()) }.is_some();
    let slot = || SLOTS[cmd::vkCmdSetRasterizationSamplesEXT.index()].load(Relaxed);
    assert!(look_up(a));
    assert_eq!(slot(), one as *mut ());
    assert!(!look_up(b));
    assert_eq!(slot(), one as *mut ());
    assert!(look_up(a));
    destroy(a);
    // Another instance that never asked for it isn't in the way.
    let c = instance(1);
    assert!(look_up(b));
    assert_eq!(slot(), other as *mut ());
    assert!(!look_up(c));
    destroy(b);
    destroy(c);
}

#[test]
fn instance_extensions_told() {
    let _host = host();
    let told = |native: bool| {
        let mut v = [zeroed::<VkExtensionProperties>(); 8];
        let mut n = 8;
        let p = v.as_mut_ptr();
        let r = unsafe {
            if native {
                api::vkEnumerateInstanceExtensionProperties(&Native, null(), &mut n, p)
            } else {
                api::vkEnumerateInstanceExtensionProperties(&Guest, null(), &mut n, p)
            }
        };
        assert_eq!(r, VK_SUCCESS);
        let name = |x: &VkExtensionProperties| {
            unsafe { CStr::from_ptr(x.extensionName.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        };
        let all = v[..n as usize].iter().map(name);
        all.collect::<Vec<_>>()
    };
    let windows = ["VK_KHR_surface", "VK_EXT_debug_utils"];
    assert_eq!(told(false), windows);
    GROWS.store(true, Relaxed);
    assert_eq!(told(false), windows, "the list grew between two calls");
    let native = [
        "VK_KHR_surface",
        "VK_KHR_xlib_surface",
        "VK_KHR_display",
        "VK_EXT_debug_utils",
    ];
    assert_eq!(told(true), native);
}
