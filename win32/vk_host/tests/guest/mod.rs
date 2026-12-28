//! Front ends for the tests of the rules, and what the library logs.
#![allow(dead_code)]

use std::ffi::{CStr, c_char};
use std::sync::{Mutex, PoisonError};
use vk_host::{Caller, Cmd, FunctionPointers, vk::*};

/// A front end for a program whose functions can't be called.
pub struct Guest;
/// One whose functions are the host's.
pub struct Native;

macro_rules! function_pointers {
    ($for:ident, $answer:expr, $($name:ident)*) => {
        impl FunctionPointers for $for {
            $(unsafe fn $name(&self, _: Cmd, p: *const $name) -> Result<*const $name, VkResult> {
                let answer: fn(*const $name) -> Result<*const $name, VkResult> = $answer;
                answer(p)
            })*
        }
    };
}
macro_rules! both {
    ($($name:ident)*) => {
        function_pointers!(Guest, |_| Err(VK_ERROR_OUT_OF_HOST_MEMORY), $($name)*);
        function_pointers!(Native, Ok, $($name)*);
    };
}
both! {
    VkAllocationCallbacks VkDebugReportCallbackCreateInfoEXT VkDebugUtilsMessengerCreateInfoEXT
    VkDeviceDeviceMemoryReportCreateInfoEXT VkDirectDriverLoadingInfoLUNARG
    VkDirectDriverLoadingListLUNARG
}
impl Caller for Guest {
    const NATIVE: bool = false;
    fn entry(&self, _: Cmd) -> PFN_vkVoidFunction {
        None
    }
}
impl Caller for Native {
    const NATIVE: bool = true;
    fn entry(&self, _: Cmd) -> PFN_vkVoidFunction {
        Some(nothing)
    }
}

unsafe extern "system" fn nothing() {}

pub fn zeroed<T>() -> T {
    // SAFETY: only used for Vulkan's structures, which allow zeros.
    unsafe { std::mem::zeroed() }
}

/// An instance's or a device's extension list, as the host answers it in two calls.
pub unsafe fn give(names: &[&CStr], count: *mut u32, out: *mut VkExtensionProperties) -> VkResult {
    unsafe {
        if out.is_null() {
            *count = names.len() as u32;
            return VK_SUCCESS;
        }
        let n = names.len().min(*count as usize);
        for (i, name) in names.iter().take(n).enumerate() {
            let x = &mut *out.add(i);
            x.extensionName = [0; 256];
            for (to, from) in x.extensionName.iter_mut().zip(name.to_bytes()) {
                *to = *from as c_char;
            }
        }
        *count = n as u32;
        if n < names.len() {
            VK_INCOMPLETE
        } else {
            VK_SUCCESS
        }
    }
}

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
struct Keep;
impl log::Log for Keep {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
        log.push(r.args().to_string());
    }
    fn flush(&self) {}
}

pub fn keep_log() {
    let _ = log::set_logger(&Keep);
    log::set_max_level(log::LevelFilter::Info);
}

/// What was logged since the last call.
pub fn said() -> Vec<String> {
    std::mem::take(&mut *LOG.lock().unwrap_or_else(PoisonError::into_inner))
}
