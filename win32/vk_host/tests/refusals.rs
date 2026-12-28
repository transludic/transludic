//! What is refused, changed or added, and that it is logged: on a host made of functions of this
//! file, whose devices have every feature but shaderCullDistance and depthBounds.
#![cfg(target_os = "linux")]
#![allow(non_snake_case)]

use std::ffi::{CStr, c_char};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use vk_host::{Caller, SLOTS, api, chain, cmd, loader, vk::*};

mod guest;
use guest::{Guest, Native, give, said, zeroed};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

unsafe extern "system" fn features(_: VkPhysicalDevice, out: *mut VkPhysicalDeviceFeatures) {
    unsafe {
        std::slice::from_raw_parts_mut(out.cast::<u32>(), 55).fill(1);
        (*out).shaderCullDistance = 0;
        (*out).depthBounds = 0;
    }
}

/// An instance of Vulkan 1.0 without VK_KHR_get_physical_device_properties2: the loader leaves what
/// is chained as it is (1.3.275, with Mesa's software driver and with NVIDIA's).
static CORE_ONLY: AtomicBool = AtomicBool::new(false);
/// Of Vulkan 1.2's features it has samplerMirrorClampToEdge only, of the portability ones
/// triangleFans.
unsafe extern "system" fn features2(p: VkPhysicalDevice, out: *mut VkPhysicalDeviceFeatures2) {
    unsafe {
        features(p, &mut (*out).features);
        if CORE_ONLY.load(Relaxed) {
            return;
        }
        for n in chain::nodes(out.cast_const().cast()) {
            if (*n).sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES {
                let n = n.cast_mut().cast::<VkPhysicalDeviceVulkan12Features>();
                let next = (*n).pNext;
                *n = zeroed();
                (*n).sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
                (*n).pNext = next;
                (*n).samplerMirrorClampToEdge = 1;
            } else if (*n).sType == PORTABLE_TYPE {
                let n = n
                    .cast_mut()
                    .cast::<VkPhysicalDevicePortabilitySubsetFeaturesKHR>();
                let next = (*n).pNext;
                *n = zeroed();
                (*n).sType = PORTABLE_TYPE;
                (*n).pNext = next;
                (*n).triangleFans = 1;
            }
        }
    }
}

unsafe extern "system" fn extensions(
    _: VkPhysicalDevice,
    _: *const c_char,
    count: *mut u32,
    out: *mut VkExtensionProperties,
) -> VkResult {
    let names = [
        c"VK_KHR_swapchain",
        c"VK_KHR_portability_subset",
        c"VK_KHR_external_memory_fd",
    ];
    unsafe { give(&names, count, out) }
}

static CREATE_SAYS: Mutex<VkResult> = Mutex::new(VK_SUCCESS);
const PORTABLE_TYPE: VkStructureType =
    VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PORTABILITY_SUBSET_FEATURES_KHR;
/// The portability features the last device was created with, 15 of them.
static PORTABLE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
unsafe fn portable_features(p: *const VkBaseInStructure) -> Vec<u32> {
    unsafe { std::slice::from_raw_parts(p.cast::<u32>().add(4), 15) }.to_vec()
}
unsafe extern "system" fn create_device(
    _: VkPhysicalDevice,
    info: *const VkDeviceCreateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkDevice,
) -> VkResult {
    unsafe {
        *out = DEVICE;
        let n = chain::nodes((*info).pNext.cast()).find(|n| (**n).sType == PORTABLE_TYPE);
        *lock(&PORTABLE) = n.map(|n| portable_features(n)).unwrap_or_default();
    }
    *lock(&CREATE_SAYS)
}

/// The allocators vkDestroyDevice was given.
static ALLOCATORS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
unsafe extern "system" fn destroy_device(_: VkDevice, a: *const VkAllocationCallbacks) {
    lock(&ALLOCATORS).push(a as usize);
}

/// The host has no memory for the first shader.
static SHADERS_FAIL: AtomicBool = AtomicBool::new(false);
/// The flags of the shaders of each call.
static SHADERS: Mutex<Vec<Vec<u32>>> = Mutex::new(Vec::new());
unsafe extern "system" fn create_shaders(
    _: VkDevice,
    n: u32,
    infos: *const VkShaderCreateInfoEXT,
    _: *const VkAllocationCallbacks,
    out: *mut VkShaderEXT,
) -> VkResult {
    let infos = unsafe { std::slice::from_raw_parts(infos, n as usize) };
    lock(&SHADERS).push(infos.iter().map(|s| s.flags).collect());
    if SHADERS_FAIL.load(Relaxed) {
        unsafe { std::slice::from_raw_parts_mut(out, infos.len()).fill(0) };
        return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    }
    for i in 0..infos.len() {
        unsafe { *out.add(i) = 100 + i as u64 };
    }
    VK_SUCCESS
}

/// What the host is told of a pipeline's base: derived?, its handle, its index.
type Base = (bool, u64, i32);
static PIPELINES: Mutex<Vec<Base>> = Mutex::new(Vec::new());
const NO_MEMORY: u32 = 99;
/// Handles from 100; a pipeline of subpass 99 fails.
unsafe extern "system" fn create_pipelines(
    _: VkDevice,
    _: VkPipelineCache,
    n: u32,
    infos: *const VkGraphicsPipelineCreateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkPipeline,
) -> VkResult {
    let mut r = VK_SUCCESS;
    for i in 0..n as usize {
        let p = unsafe { &*infos.add(i) };
        let mut flags = u64::from(p.flags);
        for n in unsafe { chain::nodes(p.pNext.cast()) } {
            if unsafe { (*n).sType } == VK_STRUCTURE_TYPE_PIPELINE_CREATE_FLAGS_2_CREATE_INFO_KHR {
                flags = unsafe { (*n.cast::<VkPipelineCreateFlags2CreateInfoKHR>()).flags };
            }
        }
        let derived = flags & VK_PIPELINE_CREATE_2_DERIVATIVE_BIT_KHR != 0;
        let mut all = lock(&PIPELINES);
        all.push((derived, p.basePipelineHandle, p.basePipelineIndex));
        let failed = p.subpass == NO_MEMORY;
        if failed {
            r = VK_ERROR_OUT_OF_DEVICE_MEMORY;
        }
        unsafe { *out.add(i) = if failed { 0 } else { 99 + all.len() as u64 } };
    }
    r
}

static VERSION: AtomicU32 = AtomicU32::new(0);
unsafe extern "system" fn properties(_: VkPhysicalDevice, out: *mut VkPhysicalDeviceProperties) {
    unsafe { (*out).apiVersion = VERSION.load(Relaxed) };
}
unsafe extern "system" fn properties2(_: VkPhysicalDevice, out: *mut VkPhysicalDeviceProperties2) {
    unsafe { (*out).properties.apiVersion = VERSION.load(Relaxed) };
}
unsafe extern "system" fn instance_version(out: *mut u32) -> VkResult {
    unsafe { *out = VERSION.load(Relaxed) };
    VK_SUCCESS
}

const PHYSICAL: VkPhysicalDevice = 8 as _;
const DEVICE: VkDevice = 16 as _;

/// Puts this file's host in the slots. One test at a time: the slots are the process's.
fn host() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = lock(&ONE);
    guest::keep_log();
    assert!(loader::open(), "this machine has no Vulkan loader");
    let extensions = extensions as *mut ();
    for (c, f) in [
        (cmd::vkGetPhysicalDeviceFeatures, features as *mut ()),
        (cmd::vkGetPhysicalDeviceFeatures2, features2 as *mut ()),
        (cmd::vkEnumerateDeviceExtensionProperties, extensions),
        (cmd::vkCreateDevice, create_device as *mut ()),
        (cmd::vkDestroyDevice, destroy_device as *mut ()),
        (cmd::vkCreateShadersEXT, create_shaders as *mut ()),
        (cmd::vkCreateGraphicsPipelines, create_pipelines as *mut ()),
        (cmd::vkGetPhysicalDeviceProperties, properties as *mut ()),
        (cmd::vkGetPhysicalDeviceProperties2, properties2 as *mut ()),
        (
            cmd::vkGetPhysicalDeviceProperties2KHR,
            properties2 as *mut (),
        ),
        (cmd::vkEnumerateInstanceVersion, instance_version as *mut ()),
    ] {
        SLOTS[c.index()].store(f, Relaxed);
    }
    *lock(&CREATE_SAYS) = VK_SUCCESS;
    CORE_ONLY.store(false, Relaxed);
    SHADERS_FAIL.store(false, Relaxed);
    lock(&ALLOCATORS).clear();
    lock(&SHADERS).clear();
    lock(&PIPELINES).clear();
    said();
    one
}

fn create(features: &VkPhysicalDeviceFeatures, chain: *const VkBaseInStructure) -> VkResult {
    let names = [c"VK_KHR_swapchain".as_ptr()];
    let info = VkDeviceCreateInfo {
        sType: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        pNext: chain.cast(),
        pEnabledFeatures: features,
        enabledExtensionCount: 1,
        ppEnabledExtensionNames: names.as_ptr(),
        ..zeroed()
    };
    let mut d = null_mut();
    unsafe { api::vkCreateDevice(&Guest, PHYSICAL, &info, null(), &mut d) }
}

/// A device whose program believes it has cull distances.
fn without_cull_distance() {
    let want = VkPhysicalDeviceFeatures {
        shaderCullDistance: 1,
        ..zeroed()
    };
    assert_eq!(create(&want, null()), VK_SUCCESS);
}

fn destroy() {
    unsafe { api::vkDestroyDevice(&Guest, DEVICE, null()) }
}

fn module(capability: u32) -> [u32; 7] {
    [0x0723_0203, 0x0001_0000, 0, 9, 0, 2 << 16 | 17, capability]
}
/// Shader, and CullDistance.
const PLAIN: u32 = 1;
const CULL: u32 = 33;

/// vkCreateShadersEXT: "whenever shader creation fails, the application can determine which shader
/// the returned error pertains to by locating the first VK_NULL_HANDLE element in pShaders."
#[test]
fn the_first_null_shader_is_the_refused_one() {
    let _host = host();
    without_cull_distance();
    let (plain, cull) = (module(PLAIN), module(CULL));
    let one = |code: &[u32; 7]| VkShaderCreateInfoEXT {
        sType: VK_STRUCTURE_TYPE_SHADER_CREATE_INFO_EXT,
        flags: VK_SHADER_CREATE_LINK_STAGE_BIT_EXT,
        codeType: VK_SHADER_CODE_TYPE_SPIRV_EXT,
        codeSize: 28,
        pCode: code.as_ptr().cast(),
        ..zeroed()
    };
    let make = |infos: &[VkShaderCreateInfoEXT]| {
        let mut out = [7u64; 3];
        let (n, p) = (infos.len() as u32, out.as_mut_ptr());
        let r = unsafe { api::vkCreateShadersEXT(&Guest, DEVICE, n, infos.as_ptr(), null(), p) };
        (r, out, std::mem::take(&mut *lock(&SHADERS)))
    };
    let (plain, cull) = (one(&plain), one(&cull));
    let linked = VK_SHADER_CREATE_LINK_STAGE_BIT_EXT;
    let all = make(&[plain, plain, plain]);
    assert_eq!(all, (VK_SUCCESS, [100, 101, 102], vec![vec![linked; 3]]));
    // What was to be linked with the refused one is created unlinked.
    let failed = VK_ERROR_INITIALIZATION_FAILED;
    let r = make(&[plain, cull, plain]);
    assert_eq!(r, (failed, [100, 0, 0], vec![vec![0]]));
    let r = make(&[cull, plain, cull]);
    assert_eq!(r, (failed, [0; 3], vec![]));
    // The first null one is the host's failure, so the result is, too.
    SHADERS_FAIL.store(true, Relaxed);
    let (r, out, _) = make(&[plain, cull]);
    assert_eq!((r, &out[..2]), (VK_ERROR_OUT_OF_DEVICE_MEMORY, &[0, 0][..]));
    destroy();
}

/// "Multiple Pipeline Creation": only those that fail are VK_NULL_HANDLE, and the result is that of
/// any one of them.
#[test]
fn only_the_refused_pipeline_is_null() {
    let _host = host();
    without_cull_distance();
    let (plain, cull) = (module(PLAIN), module(CULL));
    let inline = |code: &[u32; 7]| VkShaderModuleCreateInfo {
        sType: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        codeSize: 28,
        pCode: code.as_ptr(),
        ..zeroed()
    };
    let modules = [inline(&plain), inline(&cull)];
    let stage = |m: &VkShaderModuleCreateInfo| VkPipelineShaderStageCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
        pNext: (&raw const *m).cast(),
        ..zeroed()
    };
    let stages = [stage(&modules[0]), stage(&modules[1])];
    let pipeline = |stage: usize, flags: u32, base: i32| VkGraphicsPipelineCreateInfo {
        sType: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        flags,
        stageCount: 1,
        pStages: &stages[stage],
        basePipelineIndex: base,
        ..zeroed()
    };
    let make = |infos: &[VkGraphicsPipelineCreateInfo]| {
        let mut out = vec![7u64; infos.len()];
        let (n, infos, p) = (infos.len() as u32, infos.as_ptr(), out.as_mut_ptr());
        let r = unsafe { api::vkCreateGraphicsPipelines(&Guest, DEVICE, 0, n, infos, null(), p) };
        (r, out, std::mem::take(&mut *lock(&PIPELINES)))
    };
    let derived = VK_PIPELINE_CREATE_DERIVATIVE_BIT;
    let refused = VK_ERROR_INVALID_SHADER_NV;

    // Derived from the first, and from the refused one, whose flags stand in either place.
    let flags2 = VkPipelineCreateFlags2CreateInfoKHR {
        sType: VK_STRUCTURE_TYPE_PIPELINE_CREATE_FLAGS_2_CREATE_INFO_KHR,
        pNext: null(),
        flags: u64::from(derived),
    };
    let infos = [
        pipeline(0, VK_PIPELINE_CREATE_ALLOW_DERIVATIVES_BIT, -1),
        pipeline(1, 0, -1),
        pipeline(0, derived, 0),
        pipeline(0, derived, 1),
        VkGraphicsPipelineCreateInfo {
            pNext: (&raw const flags2).cast(),
            ..pipeline(0, 0, 1)
        },
    ];
    let host = vec![
        (false, 0, -1),
        (true, 100, -1),
        (false, 0, -1),
        (false, 0, -1),
    ];
    assert_eq!(make(&infos), (refused, vec![100, 0, 101, 102, 103], host));
    assert_eq!(flags2.flags, u64::from(derived));

    // Without a refusal the host gets the array as it is.
    let infos = [infos[0], infos[2]];
    let host = vec![(false, 0, -1), (true, 0, 0)];
    assert_eq!(make(&infos), (VK_SUCCESS, vec![100, 101], host));

    // The host's own failure is told, too, and the first of the two.
    let fails = VkGraphicsPipelineCreateInfo {
        subpass: NO_MEMORY,
        ..pipeline(0, 0, -1)
    };
    let (r, out, _) = make(&[fails, pipeline(1, 0, -1), pipeline(0, 0, -1)]);
    assert_eq!((r, out), (VK_ERROR_OUT_OF_DEVICE_MEMORY, vec![0, 0, 101]));

    // "... greater than or equal to that of the failing pipeline" are VK_NULL_HANDLE.
    let early = VK_PIPELINE_CREATE_EARLY_RETURN_ON_FAILURE_BIT;
    let infos = [
        pipeline(0, early, -1),
        pipeline(1, early, -1),
        pipeline(0, early, -1),
    ];
    let (r, out, _) = make(&infos);
    assert_eq!((r, out), (refused, vec![100, 0, 0]));
    destroy();
}

/// VUID-VkGraphicsPipelineCreateInfo-flags-06640: pStages has to be valid only for a pipeline with
/// pre-rasterization or fragment shader state.
#[test]
fn ignored_stages_are_not_followed() {
    let _host = host();
    without_cull_distance();
    // Memory that once held stages and now holds something else.
    let reused = [0xdead_bee8_u64; 6];
    let code = module(CULL);
    let inline = VkShaderModuleCreateInfo {
        sType: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        codeSize: 28,
        pCode: code.as_ptr(),
        ..zeroed()
    };
    let cull = VkPipelineShaderStageCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
        pNext: (&raw const inline).cast(),
        ..zeroed()
    };
    let make = |chain: *const VkBaseInStructure, flags, stages| {
        let p = VkGraphicsPipelineCreateInfo {
            pNext: chain.cast(),
            flags,
            stageCount: 1,
            pStages: stages,
            ..zeroed()
        };
        let mut out = 0;
        unsafe { api::vkCreateGraphicsPipelines(&Guest, DEVICE, 0, 1, &p, null(), &mut out) }
    };
    let part = |flags| VkGraphicsPipelineLibraryCreateInfoEXT {
        sType: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_LIBRARY_CREATE_INFO_EXT,
        flags,
        ..zeroed()
    };
    let library = VK_PIPELINE_CREATE_LIBRARY_BIT_KHR;
    let output = part(VK_GRAPHICS_PIPELINE_LIBRARY_FRAGMENT_OUTPUT_INTERFACE_BIT_EXT);
    let output = (&raw const output).cast();
    let reused = reused.as_ptr().cast();
    assert_eq!(make(output, library, reused), VK_SUCCESS);
    // "If this structure is omitted ... it is as if flags is 0": a library of no part.
    assert_eq!(make(null(), library, reused), VK_SUCCESS);
    // Libraries put together, without a part of its own.
    let link = VkPipelineLibraryCreateInfoKHR {
        sType: VK_STRUCTURE_TYPE_PIPELINE_LIBRARY_CREATE_INFO_KHR,
        libraryCount: 1,
        ..zeroed()
    };
    assert_eq!(make((&raw const link).cast(), 0, reused), VK_SUCCESS);
    // The parts with shaders are looked at.
    for flags in [
        VK_GRAPHICS_PIPELINE_LIBRARY_PRE_RASTERIZATION_SHADERS_BIT_EXT,
        VK_GRAPHICS_PIPELINE_LIBRARY_FRAGMENT_SHADER_BIT_EXT,
    ] {
        let part = part(flags);
        let r = make((&raw const part).cast(), library, &raw const cull);
        assert_eq!(r, VK_ERROR_INVALID_SHADER_NV);
    }
    destroy();
}

fn logged(what: &[&str]) {
    let log = said();
    let found = log.iter().any(|l| what.iter().all(|w| l.contains(w)));
    assert!(found, "{what:?} not in {log:#?}");
}

#[test]
fn an_extension_that_is_added_is_logged() {
    let _host = host();
    assert_eq!(create(&zeroed(), null()), VK_SUCCESS);
    let log = said().join("\n");
    assert!(log.contains("VK_KHR_portability_subset\" added"), "{log}");
    assert!(!log.contains("can't be asked"), "{log}");
    // As the device reports them.
    let fans = VkPhysicalDevicePortabilitySubsetFeaturesKHR {
        triangleFans: 1,
        ..zeroed()
    };
    let fans = unsafe { portable_features((&raw const fans).cast()) };
    assert_eq!(*lock(&PORTABLE), fans);

    // Nobody answers what the device has: off, valid values, and logged.
    CORE_ONLY.store(true, Relaxed);
    assert_eq!(create(&zeroed(), null()), VK_SUCCESS);
    logged(&["portability features", "can't be asked"]);
    assert_eq!(*lock(&PORTABLE), [0; 15]);
    destroy();
}

/// The host refuses though it lists each name (a layer's rule, a missing dependency).
#[test]
fn a_refusal_of_the_host_is_logged() {
    let _host = host();
    *lock(&CREATE_SAYS) = VK_ERROR_EXTENSION_NOT_PRESENT;
    assert_eq!(create(&zeroed(), null()), VK_ERROR_EXTENSION_NOT_PRESENT);
    logged(&["vkCreateDevice", "refuses", "VK_KHR_swapchain"]);
    *lock(&CREATE_SAYS) = VK_ERROR_TOO_MANY_OBJECTS;
    assert_eq!(create(&zeroed(), null()), VK_ERROR_TOO_MANY_OBJECTS);
    logged(&["vkCreateDevice failed", "-10"]);
}

/// Features asked for in a structure of the chain are the host's to refuse; the log names them.
#[test]
fn a_missing_feature_is_named() {
    let _host = host();
    *lock(&CREATE_SAYS) = VK_ERROR_FEATURE_NOT_PRESENT;
    let want = VkPhysicalDeviceVulkan12Features {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
        samplerMirrorClampToEdge: 1,
        shaderInt8: 1,
        subgroupBroadcastDynamicId: 1,
        ..zeroed()
    };
    let r = create(&zeroed(), (&raw const want).cast());
    assert_eq!(r, VK_ERROR_FEATURE_NOT_PRESENT);
    let log = said().join("\n");
    let in_structure = |n| format!("{n} (VkPhysicalDeviceVulkan12Features)");
    // The first and the last of its fields, and one that the device has.
    for name in ["shaderInt8", "subgroupBroadcastDynamicId"] {
        assert!(log.contains(&in_structure(name)), "{name}: {log}");
    }
    assert!(!log.contains("samplerMirrorClampToEdge"), "{log}");

    // Without an answer no feature is said to be missing.
    CORE_ONLY.store(true, Relaxed);
    let r = create(&zeroed(), (&raw const want).cast());
    assert_eq!(r, VK_ERROR_FEATURE_NOT_PRESENT);
    let log = said().join("\n");
    let whether = "whether it has the features of VkPhysicalDeviceVulkan12Features";
    assert!(
        log.contains(whether) && !log.contains("shaderInt8"),
        "{log}"
    );
}

#[test]
fn an_extension_the_host_lacks_is_named() {
    let _host = host();
    *lock(&CREATE_SAYS) = VK_ERROR_EXTENSION_NOT_PRESENT;
    let names = [c"VK_KHR_swapchain".as_ptr(), c"VK_EXT_robustness2".as_ptr()];
    let info = VkDeviceCreateInfo {
        enabledExtensionCount: 2,
        ppEnabledExtensionNames: names.as_ptr(),
        ..zeroed()
    };
    let mut d = null_mut();
    let r = unsafe { api::vkCreateDevice(&Guest, PHYSICAL, &info, null(), &mut d) };
    assert_eq!(r, VK_ERROR_EXTENSION_NOT_PRESENT);
    let log = said().join("\n");
    assert!(log.contains("no extension VK_EXT_robustness2"), "{log}");
    assert!(!log.contains("VK_KHR_swapchain"), "{log}");
}

#[test]
fn an_unknown_structure_left_out_is_logged() {
    let _host = host();
    let want = VkPhysicalDeviceFeatures2 {
        sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
        features: VkPhysicalDeviceFeatures {
            depthBounds: 1,
            ..zeroed()
        },
        ..zeroed()
    };
    let unknown = VkBaseInStructure {
        sType: 0x7f12_3457,
        pNext: (&raw const want).cast(),
    };
    let info = VkDeviceCreateInfo {
        pNext: (&raw const unknown).cast(),
        ..zeroed()
    };
    let mut d = null_mut();
    let r = unsafe { api::vkCreateDevice(&Guest, PHYSICAL, &info, null(), &mut d) };
    assert_eq!(r, VK_SUCCESS);
    logged(&["2131899479", "left out"]);
    destroy();
}

/// A destroy command without a result does its work without the program's allocator.
#[test]
fn an_allocator_of_the_program_on_a_destroy() {
    let _host = host();
    let own: VkAllocationCallbacks = zeroed();
    unsafe { api::vkDestroyDevice(&Guest, DEVICE, &own) };
    assert_eq!(*lock(&ALLOCATORS), [0]);
    logged(&["vkDestroyDevice", "VkAllocationCallbacks", "not used"]);
    unsafe { api::vkDestroyDevice(&Native, DEVICE, &own) };
    assert_eq!(*lock(&ALLOCATORS), [0, &raw const own as usize]);
}

fn told(caller: &impl Caller) -> Vec<String> {
    let mut v = [zeroed::<VkExtensionProperties>(); 4];
    let mut n = 4;
    let p = v.as_mut_ptr();
    let r =
        unsafe { api::vkEnumerateDeviceExtensionProperties(caller, PHYSICAL, null(), &mut n, p) };
    assert_eq!(r, VK_SUCCESS);
    let name = |x: &VkExtensionProperties| {
        unsafe { CStr::from_ptr(x.extensionName.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    v[..n as usize].iter().map(name).collect()
}

#[test]
fn an_extension_held_back_is_logged() {
    let _host = host();
    assert_eq!(told(&Guest), ["VK_KHR_swapchain"]);
    logged(&["isn't told", "VK_KHR_external_memory_fd"]);
    assert_eq!(told(&Native).len(), 3);
}

#[test]
fn the_version_told_is_capped() {
    let _host = host();
    let told = || unsafe {
        let mut p: VkPhysicalDeviceProperties = zeroed();
        api::vkGetPhysicalDeviceProperties(&Guest, PHYSICAL, &mut p);
        let mut p2: VkPhysicalDeviceProperties2 = zeroed();
        api::vkGetPhysicalDeviceProperties2(&Guest, PHYSICAL, &mut p2);
        let mut k: VkPhysicalDeviceProperties2 = zeroed();
        api::vkGetPhysicalDeviceProperties2KHR(&Guest, PHYSICAL, &mut k);
        let mut i = 0;
        assert_eq!(api::vkEnumerateInstanceVersion(&Guest, &mut i), VK_SUCCESS);
        [
            p.apiVersion,
            p2.properties.apiVersion,
            k.properties.apiVersion,
            i,
        ]
    };
    let v = |minor: u32, patch: u32| 1 << 22 | minor << 12 | patch;
    for (host, program) in [
        (v(4, 0), v(3, 275)),
        (v(4, 335), v(3, 275)),
        (v(3, 276), v(3, 275)),
        (v(3, 275), v(3, 275)),
        (v(3, 274), v(3, 274)),
        (v(1, 300), v(1, 300)),
        (v(0, 3), v(0, 3)),
    ] {
        VERSION.store(host, Relaxed);
        assert_eq!(told(), [program; 4], "{host:x}");
    }
    logged(&["the host has version 1.4.0", "told 1.3.275"]);
}
