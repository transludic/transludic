//! The lists Vulkan returns in two calls: first the count, then the elements.

use crate::vk;
use std::ffi::{CStr, c_char};

/// The host's whole list.
pub fn whole<T: Copy>(
    zero: T,
    mut call: impl FnMut(*mut u32, *mut T) -> vk::VkResult,
) -> Result<Vec<T>, vk::VkResult> {
    loop {
        let mut n = 0;
        match call(&mut n, std::ptr::null_mut()) {
            vk::VK_SUCCESS => {}
            e => return Err(e),
        }
        let mut v = vec![zero; n as usize];
        match call(&mut n, v.as_mut_ptr()) {
            vk::VK_SUCCESS => {
                v.truncate(n as usize);
                return Ok(v);
            }
            // It grew between the calls.
            vk::VK_INCOMPLETE => {}
            e => return Err(e),
        }
    }
}

/// Answers the program with a list of ours, as "vkEnumerateInstanceExtensionProperties" describes.
///
/// # Safety
/// `count` is valid; `out` is null or has room for `*count` elements.
pub unsafe fn answer<T: Copy>(list: &[T], count: *mut u32, out: *mut T) -> vk::VkResult {
    let have = u32::try_from(list.len()).unwrap_or(u32::MAX);
    unsafe {
        if out.is_null() {
            *count = have;
            return vk::VK_SUCCESS;
        }
        let n = have.min(*count);
        std::ptr::copy_nonoverlapping(list.as_ptr(), out, n as usize);
        *count = n;
        if n < have {
            vk::VK_INCOMPLETE
        } else {
            vk::VK_SUCCESS
        }
    }
}

/// The names of a `ppEnabled...Names` list.
///
/// # Safety
/// `names` holds `count` valid strings that outlive the result.
pub unsafe fn names<'a>(names: *const *const c_char, count: u32) -> Vec<&'a CStr> {
    if count == 0 {
        return Vec::new();
    }
    let list = unsafe { std::slice::from_raw_parts(names, count as usize) };
    list.iter().map(|p| unsafe { CStr::from_ptr(*p) }).collect()
}

/// An extension's name as its properties hold it.
pub fn extension_name(x: &vk::VkExtensionProperties) -> String {
    let bytes = x.extensionName.iter().map(|c| *c as u8);
    let bytes: Vec<u8> = bytes.take_while(|c| *c != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub const NO_EXTENSION: vk::VkExtensionProperties = vk::VkExtensionProperties {
    extensionName: [0; 256],
    specVersion: 0,
};
