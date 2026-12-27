//! The commands that do more than call the host. Which they are: HOOKS in gen/emit.rs; `api` calls
//! them by these names, with the program's allocator already settled by the front end.
#![allow(non_snake_case)]

use crate::generated::{call, cmd};
use crate::{Caller, device, instance, list, loader, vk::*};
use std::ffi::{CStr, c_char};

pub unsafe fn vkCreateInstance<C: Caller>(
    caller: &C,
    info: *const VkInstanceCreateInfo,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkInstance,
) -> VkResult {
    unsafe { instance::create(caller, info, allocator, out) }
}

pub unsafe fn vkDestroyInstance<C: Caller>(
    _: &C,
    instance: VkInstance,
    allocator: *const VkAllocationCallbacks,
) {
    loader::instance_destroyed(instance);
    unsafe { call::vkDestroyInstance(instance, allocator) }
}

pub unsafe fn vkEnumerateInstanceVersion<C: Caller>(_: &C, version: *mut u32) -> VkResult {
    unsafe {
        // A loader without it is a 1.0 loader; one that is absent has no instance of any version.
        if !loader::open() || !loader::exports(cmd::vkEnumerateInstanceVersion) {
            *version = 1 << 22;
            return VK_SUCCESS;
        }
        let r = call::vkEnumerateInstanceVersion(version);
        if r == VK_SUCCESS {
            *version = instance::cap(*version);
        }
        r
    }
}

pub unsafe fn vkEnumerateInstanceExtensionProperties<C: Caller>(
    caller: &C,
    layer: *const c_char,
    count: *mut u32,
    out: *mut VkExtensionProperties,
) -> VkResult {
    unsafe {
        if !loader::open() {
            return list::answer(&[], count, out);
        }
        match instance::host_extensions(layer) {
            Ok(l) => list::answer(&instance::offered(caller, l), count, out),
            Err(e) => e,
        }
    }
}

pub unsafe fn vkEnumerateInstanceLayerProperties<C: Caller>(
    _: &C,
    count: *mut u32,
    out: *mut VkLayerProperties,
) -> VkResult {
    unsafe {
        if !loader::open() {
            return list::answer(&[], count, out);
        }
        call::vkEnumerateInstanceLayerProperties(count, out)
    }
}

pub unsafe fn vkGetInstanceProcAddr<C: Caller>(
    caller: &C,
    instance: VkInstance,
    name: *const c_char,
) -> PFN_vkVoidFunction {
    if !loader::open() {
        return None;
    }
    unsafe { loader::instance_function(caller, instance, CStr::from_ptr(name)) }
}

pub unsafe fn vkGetDeviceProcAddr<C: Caller>(
    caller: &C,
    device: VkDevice,
    name: *const c_char,
) -> PFN_vkVoidFunction {
    unsafe { loader::device_function(caller, device, CStr::from_ptr(name)) }
}

pub unsafe fn vkGetPhysicalDeviceProperties<C: Caller>(
    _: &C,
    physical: VkPhysicalDevice,
    out: *mut VkPhysicalDeviceProperties,
) {
    unsafe {
        call::vkGetPhysicalDeviceProperties(physical, out);
        (*out).apiVersion = instance::cap((*out).apiVersion);
    }
}

pub unsafe fn vkGetPhysicalDeviceProperties2<C: Caller>(
    _: &C,
    physical: VkPhysicalDevice,
    out: *mut VkPhysicalDeviceProperties2,
) {
    unsafe {
        call::vkGetPhysicalDeviceProperties2(physical, out);
        (*out).properties.apiVersion = instance::cap((*out).properties.apiVersion);
    }
}

pub unsafe fn vkGetPhysicalDeviceProperties2KHR<C: Caller>(
    _: &C,
    physical: VkPhysicalDevice,
    out: *mut VkPhysicalDeviceProperties2,
) {
    unsafe {
        call::vkGetPhysicalDeviceProperties2KHR(physical, out);
        (*out).properties.apiVersion = instance::cap((*out).properties.apiVersion);
    }
}

pub unsafe fn vkEnumerateDeviceExtensionProperties<C: Caller>(
    caller: &C,
    physical: VkPhysicalDevice,
    layer: *const c_char,
    count: *mut u32,
    out: *mut VkExtensionProperties,
) -> VkResult {
    unsafe {
        match device::host_extensions(physical, layer) {
            Ok(l) => list::answer(&instance::offered(caller, l), count, out),
            Err(e) => e,
        }
    }
}

pub unsafe fn vkCreateDevice<C: Caller>(
    caller: &C,
    physical: VkPhysicalDevice,
    info: *const VkDeviceCreateInfo,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkDevice,
) -> VkResult {
    unsafe { device::create(caller, physical, info, allocator, out) }
}

pub unsafe fn vkDestroyDevice<C: Caller>(
    _: &C,
    device: VkDevice,
    allocator: *const VkAllocationCallbacks,
) {
    device::destroyed(device);
    unsafe { call::vkDestroyDevice(device, allocator) }
}

pub unsafe fn vkCreateShaderModule<C: Caller>(
    _: &C,
    device: VkDevice,
    info: *const VkShaderModuleCreateInfo,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkShaderModule,
) -> VkResult {
    unsafe { device::create_shader_module(device, info, allocator, out) }
}

pub unsafe fn vkCreateShadersEXT<C: Caller>(
    _: &C,
    device: VkDevice,
    count: u32,
    infos: *const VkShaderCreateInfoEXT,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkShaderEXT,
) -> VkResult {
    unsafe { device::create_shaders(device, count, infos, allocator, out) }
}

pub unsafe fn vkCreateGraphicsPipelines<C: Caller>(
    _: &C,
    device: VkDevice,
    cache: VkPipelineCache,
    count: u32,
    infos: *const VkGraphicsPipelineCreateInfo,
    allocator: *const VkAllocationCallbacks,
    out: *mut VkPipeline,
) -> VkResult {
    unsafe { device::create_graphics_pipelines(device, cache, count, infos, allocator, out) }
}

pub unsafe fn vkCmdSetDepthBoundsTestEnable<C: Caller>(
    _: &C,
    commands: VkCommandBuffer,
    enable: VkBool32,
) {
    unsafe { call::vkCmdSetDepthBoundsTestEnable(commands, device::depth_bounds_test(enable)) }
}

pub unsafe fn vkCmdSetDepthBoundsTestEnableEXT<C: Caller>(
    _: &C,
    commands: VkCommandBuffer,
    enable: VkBool32,
) {
    unsafe { call::vkCmdSetDepthBoundsTestEnableEXT(commands, device::depth_bounds_test(enable)) }
}
