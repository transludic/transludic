//! The rules for instances and devices, on a host made of functions of this file: what reaches the
//! host, and what the program is told. The programs of so/tests run on a real driver.
#![cfg(target_os = "linux")]
#![allow(non_snake_case)]

use std::ffi::{CStr, c_char};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard, PoisonError};
use vk_host::{Caller, Cleared, SLOTS, api, chain, cmd, loader, settle_features, vk::*};

mod guest;
use guest::{Guest, Native, zeroed};

/// What the host was given since the last look.
#[derive(Default)]
struct Seen {
    extensions: Vec<String>,
    /// sTypes of the chain, the added portability structure left out.
    chain: Vec<i32>,
    /// Its triangleFans and events.
    portable: Option<(u32, u32)>,
    depth_bounds: Vec<u32>,
    cull_distance: Vec<u32>,
    calls: usize,
}
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn seen<T>(f: impl FnOnce(&mut Seen) -> T) -> T {
    let mut s = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    f(s.get_or_insert_default())
}
fn last() -> Seen {
    seen(std::mem::take)
}

unsafe fn strings(p: *const *const c_char, n: u32) -> Vec<String> {
    let one = |i| unsafe { CStr::from_ptr(*p.add(i)).to_str().unwrap().to_string() };
    (0..n as usize).map(one).collect()
}

/// The host has every feature but the two that may be cleared, sparseBinding and logicOp.
unsafe extern "system" fn features(_: VkPhysicalDevice, out: *mut VkPhysicalDeviceFeatures) {
    unsafe {
        std::slice::from_raw_parts_mut(out.cast::<u32>(), 55).fill(1);
        (*out).depthBounds = 0;
        (*out).shaderCullDistance = 0;
        (*out).sparseBinding = 0;
        (*out).logicOp = 0;
    }
}

/// The device can draw triangle fans and has no shaderInt8.
unsafe extern "system" fn features2(p: VkPhysicalDevice, out: *mut VkPhysicalDeviceFeatures2) {
    unsafe {
        features(p, &mut (*out).features);
        for n in chain::nodes(out.cast_const().cast()) {
            let n = n.cast_mut();
            match (*n).sType {
                VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PORTABILITY_SUBSET_FEATURES_KHR => {
                    let n = n.cast::<VkPhysicalDevicePortabilitySubsetFeaturesKHR>();
                    (*n).triangleFans = 1;
                }
                VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES => {
                    (*n.cast::<VkPhysicalDeviceVulkan12Features>()).samplerMirrorClampToEdge = 1;
                }
                _ => {}
            }
        }
    }
}

const HOST: [&str; 4] = [
    "VK_KHR_swapchain",
    "VK_KHR_portability_subset",
    "VK_KHR_external_memory_win32",
    "VK_VT_from_the_future",
];

unsafe extern "system" fn extensions(
    _: VkPhysicalDevice,
    _: *const c_char,
    count: *mut u32,
    out: *mut VkExtensionProperties,
) -> VkResult {
    unsafe {
        *count = HOST.len() as u32;
        if out.is_null() {
            return VK_SUCCESS;
        }
        for (i, name) in HOST.iter().enumerate() {
            let x = &mut *out.add(i);
            x.extensionName = [0; 256];
            for (to, from) in x.extensionName.iter_mut().zip(name.bytes()) {
                *to = from as c_char;
            }
        }
    }
    VK_SUCCESS
}

unsafe extern "system" fn create_device(
    _: VkPhysicalDevice,
    info: *const VkDeviceCreateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkDevice,
) -> VkResult {
    unsafe {
        let info = &*info;
        seen(|s| {
            s.calls += 1;
            s.extensions = strings(info.ppEnabledExtensionNames, info.enabledExtensionCount);
            let mut f = Vec::new();
            if !info.pEnabledFeatures.is_null() {
                f.push(*info.pEnabledFeatures);
            }
            for n in chain::nodes(info.pNext.cast()) {
                if (*n).sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PORTABILITY_SUBSET_FEATURES_KHR {
                    let n = &*n.cast::<VkPhysicalDevicePortabilitySubsetFeaturesKHR>();
                    s.portable = Some((n.triangleFans, n.events));
                    continue;
                }
                s.chain.push((*n).sType);
                if (*n).sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2 {
                    f.push((*n.cast::<VkPhysicalDeviceFeatures2>()).features);
                }
            }
            s.depth_bounds = f.iter().map(|f| f.depthBounds).collect();
            s.cull_distance = f.iter().map(|f| f.shaderCullDistance).collect();
        });
        *out = DEVICE;
    }
    VK_SUCCESS
}

unsafe extern "system" fn destroy_device(_: VkDevice, _: *const VkAllocationCallbacks) {}

unsafe extern "system" fn create_shader_module(
    _: VkDevice,
    _: *const VkShaderModuleCreateInfo,
    _: *const VkAllocationCallbacks,
    _: *mut VkShaderModule,
) -> VkResult {
    seen(|s| s.calls += 1);
    VK_SUCCESS
}

unsafe extern "system" fn create_pipelines(
    _: VkDevice,
    _: VkPipelineCache,
    count: u32,
    infos: *const VkGraphicsPipelineCreateInfo,
    _: *const VkAllocationCallbacks,
    _: *mut VkPipeline,
) -> VkResult {
    seen(|s| {
        s.calls += 1;
        for i in 0..count as usize {
            // As a driver: only looked at by pipelines that need it, here those with a stage.
            let p = unsafe { &*infos.add(i) };
            if p.stageCount > 0 {
                let state = unsafe { &*p.pDepthStencilState };
                s.depth_bounds.push(state.depthBoundsTestEnable);
            }
        }
    });
    VK_SUCCESS
}

unsafe extern "system" fn set_depth_bounds_test(_: VkCommandBuffer, enable: VkBool32) {
    seen(|s| s.depth_bounds.push(enable));
}

const PHYSICAL: VkPhysicalDevice = 8 as _;
const DEVICE: VkDevice = 16 as _;

/// Puts this file's host in the slots. One test at a time: the slots are the process's.
fn host() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(loader::open(), "this machine has no Vulkan loader");
    for (c, f) in [
        (cmd::vkGetPhysicalDeviceFeatures, features as *mut ()),
        (cmd::vkGetPhysicalDeviceFeatures2, features2 as *mut ()),
        (
            cmd::vkEnumerateDeviceExtensionProperties,
            extensions as *mut (),
        ),
        (cmd::vkCreateDevice, create_device as *mut ()),
        (cmd::vkDestroyDevice, destroy_device as *mut ()),
        (cmd::vkCreateShaderModule, create_shader_module as *mut ()),
        (cmd::vkCreateGraphicsPipelines, create_pipelines as *mut ()),
        (
            cmd::vkCmdSetDepthBoundsTestEnable,
            set_depth_bounds_test as *mut (),
        ),
        (
            cmd::vkCmdSetDepthBoundsTestEnableEXT,
            set_depth_bounds_test as *mut (),
        ),
    ] {
        SLOTS[c.index()].store(f, Relaxed);
    }
    last();
    one
}

fn device_info() -> VkDeviceCreateInfo {
    VkDeviceCreateInfo {
        sType: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        ..zeroed()
    }
}

fn create(caller: &impl Caller, info: &VkDeviceCreateInfo) -> VkResult {
    let mut d = null_mut();
    unsafe { api::vkCreateDevice(caller, PHYSICAL, info, null(), &mut d) }
}

fn destroy() {
    unsafe { api::vkDestroyDevice(&Guest, DEVICE, null()) }
}

#[test]
fn features_the_program_can_do_without() {
    let have = VkPhysicalDeviceFeatures {
        samplerAnisotropy: 1,
        ..zeroed()
    };
    let mut want = VkPhysicalDeviceFeatures {
        samplerAnisotropy: 1,
        depthBounds: 1,
        shaderCullDistance: 1,
        ..zeroed()
    };
    let both = Cleared {
        depth_bounds: true,
        cull_distance: true,
    };
    assert_eq!(settle_features(&mut want, &have), (both, vec![]));
    let left = (
        want.samplerAnisotropy,
        want.depthBounds,
        want.shaderCullDistance,
    );
    assert_eq!(left, (1, 0, 0));

    want.wideLines = 1;
    want.robustBufferAccess = 1;
    let missing = vec!["robustBufferAccess", "wideLines"];
    let none = Cleared::default();
    assert_eq!(settle_features(&mut want, &have), (none, missing));
    // All of them there: nothing to say.
    let mut all = have;
    assert_eq!(settle_features(&mut all, &have), (none, vec![]));
}

#[test]
fn a_device_without_what_can_be_done_without() {
    let _host = host();
    let want = VkPhysicalDeviceFeatures {
        depthBounds: 1,
        shaderCullDistance: 1,
        geometryShader: 1,
        ..zeroed()
    };
    let info = VkDeviceCreateInfo {
        pEnabledFeatures: &want,
        ..device_info()
    };
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    let s = last();
    assert_eq!((s.depth_bounds, s.cull_distance), (vec![0], vec![0]));
    assert_eq!(want.depthBounds, 1, "the program's memory isn't written");
    destroy();
}

#[test]
fn features_in_the_chain() {
    let _host = host();
    let mut end = VkPhysicalDeviceVulkan13Features {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
        ..zeroed()
    };
    let mut features = VkPhysicalDeviceFeatures2 {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
        pNext: (&raw mut end).cast(),
        features: VkPhysicalDeviceFeatures {
            depthBounds: 1,
            ..zeroed()
        },
    };
    // The chain points to it, so it is changed and read through this only.
    let features = &raw mut features;
    let mut unknown = VkBaseOutStructure {
        sType: 0x7f12_3456,
        pNext: features.cast(),
    };
    let first = VkPhysicalDeviceVulkan11Features {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES,
        pNext: (&raw mut unknown).cast(),
        ..zeroed()
    };
    let info = VkDeviceCreateInfo {
        pNext: (&raw const first).cast(),
        ..device_info()
    };
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    let s = last();
    assert_eq!(s.depth_bounds, [0]);
    // The unknown one stands before the change and can't be copied.
    assert_eq!(
        s.chain,
        [first.sType, unsafe { (*features).sType }, end.sType]
    );
    assert_eq!(unsafe { (*features).features.depthBounds }, 1);
    destroy();

    // Nothing to change: the chain is the program's own.
    unsafe { (*features).features.depthBounds = 0 };
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    let all = [
        first.sType,
        unknown.sType,
        unsafe { (*features).sType },
        end.sType,
    ];
    assert_eq!(last().chain, all);

    unsafe { (*features).features.sparseBinding = 1 };
    assert_eq!(create(&Guest, &info), VK_ERROR_FEATURE_NOT_PRESENT);
    assert_eq!(last().calls, 0);
}

#[test]
fn other_missing_features_are_refused() {
    let _host = host();
    let want = VkPhysicalDeviceFeatures {
        depthBounds: 1,
        logicOp: 1,
        ..zeroed()
    };
    let info = VkDeviceCreateInfo {
        pEnabledFeatures: &want,
        ..device_info()
    };
    assert_eq!(create(&Guest, &info), VK_ERROR_FEATURE_NOT_PRESENT);
    assert_eq!(last().calls, 0);
}

/// The device extensions a program is told of.
fn listed(caller: &impl Caller) -> Vec<String> {
    let mut n = 0;
    let mut v = [zeroed::<VkExtensionProperties>(); 8];
    unsafe {
        let call = |n: &mut u32, p| {
            let r = api::vkEnumerateDeviceExtensionProperties(caller, PHYSICAL, null(), n, p);
            assert_eq!(r, VK_SUCCESS);
        };
        call(&mut n, null_mut());
        let count = n;
        n = 8;
        call(&mut n, v.as_mut_ptr());
        assert_eq!(n, count);
        let names = v[..n as usize].iter();
        let names = names.map(|x| CStr::from_ptr(x.extensionName.as_ptr()).to_str().unwrap());
        names.map(str::to_string).collect()
    }
}

/// VkPhysicalDevicePortabilitySubsetFeaturesKHR: with the extension on, what it doesn't enable is
/// off. A program that doesn't know it counts on plain Vulkan.
#[test]
fn what_a_portable_device_has_is_enabled() {
    let _host = host();
    assert_eq!(create(&Guest, &device_info()), VK_SUCCESS);
    assert_eq!(last().portable, Some((1, 0)));
    // A program that asks for the extension says itself what it wants of it.
    let names = [c"VK_KHR_portability_subset".as_ptr()];
    let info = VkDeviceCreateInfo {
        enabledExtensionCount: 1,
        ppEnabledExtensionNames: names.as_ptr(),
        ..device_info()
    };
    assert_eq!(create(&Native, &info), VK_SUCCESS);
    assert_eq!(last().portable, None);
}

#[test]
fn device_extensions_told() {
    let _host = host();
    assert_eq!(listed(&Guest), ["VK_KHR_swapchain"]);
    let both = ["VK_KHR_swapchain", "VK_KHR_portability_subset"];
    assert_eq!(listed(&Native), both);
    // Too little room.
    let mut one = [zeroed::<VkExtensionProperties>(); 1];
    let mut n = 1;
    let p = one.as_mut_ptr();
    let r =
        unsafe { api::vkEnumerateDeviceExtensionProperties(&Native, PHYSICAL, null(), &mut n, p) };
    assert_eq!((r, n), (VK_INCOMPLETE, 1));
}

/// Creates a device with these extensions: the result, and the extensions the host was asked for.
fn enable(caller: &impl Caller, names: &[&CStr]) -> (VkResult, Vec<String>) {
    let names: Vec<_> = names.iter().map(|n| n.as_ptr()).collect();
    let info = VkDeviceCreateInfo {
        enabledExtensionCount: names.len() as u32,
        ppEnabledExtensionNames: names.as_ptr(),
        ..device_info()
    };
    let r = create(caller, &info);
    (r, last().extensions)
}

#[test]
fn device_extensions_enabled() {
    let _host = host();
    let both = ["VK_KHR_swapchain", "VK_KHR_portability_subset"];
    let yes = (VK_SUCCESS, both.map(str::to_string).to_vec());
    // What a driver that lists it wants enabled is added, once.
    assert_eq!(enable(&Guest, &[c"VK_KHR_swapchain"]), yes);
    let names = [c"VK_KHR_swapchain", c"VK_KHR_portability_subset"];
    assert_eq!(enable(&Native, &names), yes);
    // Refused before the host is asked, though it has them.
    for name in [
        c"VK_KHR_external_memory_win32",
        c"VK_VT_from_the_future",
        c"VK_KHR_portability_subset",
    ] {
        let no = (VK_ERROR_EXTENSION_NOT_PRESENT, vec![]);
        assert_eq!(enable(&Guest, &[c"VK_KHR_swapchain", name]), no, "{name:?}");
    }
}

fn module(capability: u32) -> [u32; 7] {
    [0x0723_0203, 0x0001_0000, 0, 9, 0, 2 << 16 | 17, capability]
}

fn module_info(code: &[u32; 7]) -> VkShaderModuleCreateInfo {
    VkShaderModuleCreateInfo {
        sType: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        codeSize: 28,
        pCode: code.as_ptr(),
        ..zeroed()
    }
}

#[test]
fn shaders_that_need_cull_distances() {
    let _host = host();
    let make = |capability| {
        let code = module(capability);
        let mut m = 0;
        let r = unsafe {
            api::vkCreateShaderModule(&Guest, DEVICE, &module_info(&code), null(), &mut m)
        };
        (r, last().calls)
    };
    let want = VkPhysicalDeviceFeatures {
        shaderCullDistance: 1,
        ..zeroed()
    };
    let mut info = device_info();
    // Without the feature asked for it's the driver's to judge.
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    last();
    assert_eq!(make(33), (VK_SUCCESS, 1));
    destroy();

    info.pEnabledFeatures = &want;
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    last();
    assert_eq!(make(33), (VK_ERROR_INVALID_SHADER_NV, 0));
    assert_eq!(make(1), (VK_SUCCESS, 1));

    // Given in the pipeline, without a module.
    let code = module(33);
    let inline = module_info(&code);
    let stage = VkPipelineShaderStageCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
        pNext: (&raw const inline).cast(),
        ..zeroed()
    };
    let p = VkGraphicsPipelineCreateInfo {
        stageCount: 1,
        pStages: &stage,
        ..zeroed()
    };
    let mut out = [7];
    let r = unsafe {
        api::vkCreateGraphicsPipelines(&Guest, DEVICE, 0, 1, &p, null(), out.as_mut_ptr())
    };
    let no = (VK_ERROR_INVALID_SHADER_NV, [0], 0);
    assert_eq!((r, out, last().calls), no);
    destroy();
}

#[test]
fn depth_bounds_tests_are_switched_off() {
    let _host = host();
    let state = VkPipelineDepthStencilStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
        depthBoundsTestEnable: 1,
        ..zeroed()
    };
    let uses = VkGraphicsPipelineCreateInfo {
        stageCount: 1,
        pDepthStencilState: &state,
        ..zeroed()
    };
    // Where the specification says it is ignored, it may point nowhere.
    let ignores = VkGraphicsPipelineCreateInfo {
        pDepthStencilState: 0xdead_bee8_usize as _,
        ..zeroed()
    };
    let draw = || {
        let infos = [uses, ignores, uses].as_ptr();
        let mut out = [0; 3];
        let out = out.as_mut_ptr();
        unsafe {
            let r = api::vkCreateGraphicsPipelines(&Guest, DEVICE, 0, 3, infos, null(), out);
            assert_eq!(r, VK_SUCCESS);
            api::vkCmdSetDepthBoundsTestEnable(&Guest, null_mut(), 1);
            api::vkCmdSetDepthBoundsTestEnableEXT(&Guest, null_mut(), 1);
        }
        last().depth_bounds
    };
    let want = VkPhysicalDeviceFeatures {
        depthBounds: 1,
        ..zeroed()
    };
    let mut info = device_info();
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    last();
    assert_eq!(draw(), [1, 1, 1, 1], "a device not asked for it");
    destroy();
    info.pEnabledFeatures = &want;
    assert_eq!(create(&Guest, &info), VK_SUCCESS);
    last();
    assert_eq!(draw(), [0, 0, 0, 0]);
    assert_eq!(state.depthBoundsTestEnable, 1);
    destroy();
    assert_eq!(draw(), [1, 1, 1, 1], "after that device is gone");
}

#[test]
fn functions_of_the_program() {
    let _host = host();
    // An allocator: the front end's refusal is the command's result, and the host isn't called.
    let mut d = null_mut();
    let own: VkAllocationCallbacks = zeroed();
    let info = device_info();
    let r = unsafe { api::vkCreateDevice(&Guest, PHYSICAL, &info, &own, &mut d) };
    assert_eq!((r, last().calls), (VK_ERROR_OUT_OF_HOST_MEMORY, 0));
    let r = unsafe { api::vkCreateDevice(&Native, PHYSICAL, &info, &own, &mut d) };
    assert_eq!((r, last().calls), (VK_SUCCESS, 1));

    // A callback in the chain, behind another structure.
    let mut report = VkDeviceDeviceMemoryReportCreateInfoEXT {
        sType: VK_STRUCTURE_TYPE_DEVICE_DEVICE_MEMORY_REPORT_CREATE_INFO_EXT,
        ..zeroed()
    };
    let first = VkPhysicalDeviceVulkan11Features {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES,
        pNext: (&raw mut report).cast(),
        ..zeroed()
    };
    let info = VkDeviceCreateInfo {
        pNext: (&raw const first).cast(),
        ..device_info()
    };
    assert_eq!(create(&Guest, &info), VK_ERROR_OUT_OF_HOST_MEMORY);
    assert_eq!(last().calls, 0);
    assert_eq!(create(&Native, &info), VK_SUCCESS);
    assert_eq!(last().chain, [first.sType, report.sType]);
}

#[test]
fn window_systems_of_the_host_are_not_the_programs() {
    let _host = host();
    for name in [c"VK_KHR_xlib_surface", c"VK_KHR_xcb_surface", c"VK_VT_none"] {
        let names = [name.as_ptr()];
        let info = VkInstanceCreateInfo {
            sType: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            enabledExtensionCount: 1,
            ppEnabledExtensionNames: names.as_ptr(),
            ..zeroed()
        };
        let r = unsafe { api::vkCreateInstance(&Guest, &info, null(), &mut null_mut()) };
        assert_eq!(r, VK_ERROR_EXTENSION_NOT_PRESENT, "{name:?}");
    }
}

#[test]
fn a_function_the_host_lacks_fails() {
    let _host = host();
    // Empty slots: extension functions no test of this file looks up.
    let none = null_mut();
    unsafe {
        // (Nothing to return: only that it comes back.)
        api::vkSetHdrMetadataEXT(&Guest, none, 0, null(), null());
        assert_eq!(
            api::vkGetBufferDeviceAddressEXT(&Guest, none, null()),
            0,
            "no address"
        );
        let r = api::vkGetFenceFdKHR(&Guest, none, null(), &mut 0);
        assert_eq!(r, VK_ERROR_EXTENSION_NOT_PRESENT);
    }
}
