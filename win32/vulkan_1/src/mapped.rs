//! Where the driver's memory is that the program has mapped (issue 3571: only for the direct run,
//! and goes with it). The program's own code reaches it, but our functions, which take 32-bit
//! addresses until plans/CORE.md, would cut such a pointer: pe-interp asks `contains` about their
//! arguments. The commands here stand in for `api`'s of the same names.
#![allow(non_snake_case)]

use core::ffi::c_void;
use std::sync::{Mutex, MutexGuard};
use vk_host::{Caller, api, vk::*};

struct Memory {
    device: VkDevice,
    memory: VkDeviceMemory,
    size: u64,
    /// The mapped part: its first address and size.
    mapped: Option<(u64, u64)>,
}

/// SAFETY of the Send: the device is a number here, never read through.
struct List(Vec<Memory>);
unsafe impl Send for List {}

static LIST: Mutex<List> = Mutex::new(List(Vec::new()));

fn list() -> MutexGuard<'static, List> {
    LIST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether an address is in memory the program has mapped.
pub fn contains(at: u64) -> bool {
    let inside = |m: &Memory| {
        m.mapped
            .is_some_and(|(from, size)| at.checked_sub(from).is_some_and(|n| n < size))
    };
    list().0.iter().any(inside)
}

fn set(device: VkDevice, memory: VkDeviceMemory, f: impl FnOnce(&mut Memory)) {
    let mut list = list();
    if let Some(m) = list
        .0
        .iter_mut()
        .find(|m| m.device == device && m.memory == memory)
    {
        f(m)
    }
}

fn map(device: VkDevice, memory: VkDeviceMemory, offset: u64, size: u64, at: u64) {
    set(device, memory, |m| {
        let size = match size {
            VK_WHOLE_SIZE => m.size.saturating_sub(offset),
            n => n,
        };
        m.mapped = Some((at, size));
    });
}

pub unsafe fn vkAllocateMemory<C: Caller>(
    caller: &C,
    device: VkDevice,
    info: *const VkMemoryAllocateInfo,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkDeviceMemory,
) -> VkResult {
    unsafe {
        let result = api::vkAllocateMemory(caller, device, info, allocator, out);
        if result == VK_SUCCESS {
            list().0.push(Memory {
                device,
                memory: *out,
                size: (*info).allocationSize,
                mapped: None,
            });
        }
        result
    }
}

pub unsafe fn vkFreeMemory<C: Caller>(
    caller: &C,
    device: VkDevice,
    memory: VkDeviceMemory,
    allocator: *const VkAllocationCallbacks,
) {
    // First: the driver may give another thread the same handle as soon as this one is free.
    list()
        .0
        .retain(|m| m.device != device || m.memory != memory);
    unsafe { api::vkFreeMemory(caller, device, memory, allocator) }
}

pub unsafe fn vkMapMemory<C: Caller>(
    caller: &C,
    device: VkDevice,
    memory: VkDeviceMemory,
    offset: VkDeviceSize,
    size: VkDeviceSize,
    flags: VkMemoryMapFlags,
    out: *mut *mut c_void,
) -> VkResult {
    unsafe {
        let result = api::vkMapMemory(caller, device, memory, offset, size, flags, out);
        if result == VK_SUCCESS {
            map(device, memory, offset, size, *out as u64);
        }
        result
    }
}

pub unsafe fn vkMapMemory2KHR<C: Caller>(
    caller: &C,
    device: VkDevice,
    info: *const VkMemoryMapInfoKHR,
    out: *mut *mut c_void,
) -> VkResult {
    unsafe {
        let result = api::vkMapMemory2KHR(caller, device, info, out);
        if result == VK_SUCCESS {
            let i = &*info;
            map(device, i.memory, i.offset, i.size, *out as u64);
        }
        result
    }
}

pub unsafe fn vkUnmapMemory<C: Caller>(caller: &C, device: VkDevice, memory: VkDeviceMemory) {
    set(device, memory, |m| m.mapped = None);
    unsafe { api::vkUnmapMemory(caller, device, memory) }
}

pub unsafe fn vkUnmapMemory2KHR<C: Caller>(
    caller: &C,
    device: VkDevice,
    info: *const VkMemoryUnmapInfoKHR,
) -> VkResult {
    unsafe {
        let memory = (*info).memory;
        let result = api::vkUnmapMemory2KHR(caller, device, info);
        if result == VK_SUCCESS {
            set(device, memory, |m| m.mapped = None);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The specification, vkMapMemory: `size` bytes from the pointer on; VK_WHOLE_SIZE is the
    /// memory from `offset` to its end.
    #[test]
    fn ranges() {
        let device = 0x40usize as VkDevice;
        let memory = 7 as VkDeviceMemory;
        list().0.push(Memory {
            device,
            memory,
            size: 0x1000,
            mapped: None,
        });
        let at = 0x7f00_0000_0000;
        assert!(!contains(at));
        map(device, memory, 0x100, VK_WHOLE_SIZE, at);
        assert!(!contains(at - 1) && contains(at) && contains(at + 0xeff));
        assert!(!contains(at + 0xf00));
        map(device, memory, 0x100, 16, at);
        assert!(contains(at + 15) && !contains(at + 16));
        set(device, memory, |m| m.mapped = None);
        assert!(!contains(at));
    }

    /// "vkMapMemory": VK_ERROR_MEMORY_MAP_FAILED where no address range is free. The program gets
    /// the error, and no range is taken for the driver's. (A stand-in for the driver: 64-bit
    /// address space for a real one to run out of there is none.)
    #[test]
    fn a_failed_map() {
        unsafe extern "system" fn fails(
            _: VkDevice,
            _: VkDeviceMemory,
            _: VkDeviceSize,
            _: VkDeviceSize,
            _: VkMemoryMapFlags,
            out: *mut *mut c_void,
        ) -> VkResult {
            // Nothing says what is there after an error.
            unsafe { *out = 0x7e00_0000_0000usize as *mut c_void };
            VK_ERROR_MEMORY_MAP_FAILED
        }
        let slot = &vk_host::SLOTS[vk_host::cmd::vkMapMemory.index()];
        slot.store(fails as *mut (), std::sync::atomic::Ordering::Relaxed);
        let (device, memory) = (0x80usize as VkDevice, 8 as VkDeviceMemory);
        list().0.push(Memory {
            device,
            memory,
            size: 0x1000,
            mapped: None,
        });
        let mut ctx = crate::abi::tests::called();
        let caller = crate::functions::Program::calling(&mut ctx);
        let mut at = std::ptr::null_mut();
        let r = unsafe { vkMapMemory(&caller, device, memory, 0, VK_WHOLE_SIZE, 0, &mut at) };
        assert_eq!(r, VK_ERROR_MEMORY_MAP_FAILED);
        assert!(!contains(0x7e00_0000_0000));
    }
}
