//! Devices: extensions and features at creation, and what follows from a feature that is missing.
//!
//! DOOM enables 13 features without asking whether the device has them. Two of them some hosts
//! lack, and a program can do without: they are taken out of the request, and later uses of them
//! are undone (depth bounds) or refused (cull distances). Every other missing feature is refused.

use crate::chain::{self, Chain, nodes};
use crate::generated::{FEATURE_FIELDS, FEATURES, call, cmd};
use crate::shader::code_declares_cull_distance;
use crate::{Caller, instance, list, loader, vk};
use std::ffi::c_char;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Features the program asked for, the device lacks, and the program believes to have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub depth_bounds: bool,
    pub cull_distance: bool,
}

/// The devices with a cleared feature.
static DEVICES: Mutex<Vec<(usize, Cleared)>> = Mutex::new(Vec::new());
/// How many of them lack depth bounds.
static NO_DEPTH_BOUNDS: AtomicU32 = AtomicU32::new(0);

fn cleared(device: vk::VkDevice) -> Cleared {
    let devices = loader::lock(&DEVICES);
    let found = devices.iter().find(|(d, _)| *d == device as usize);
    found.map(|(_, c)| *c).unwrap_or_default()
}

const _: () = assert!(size_of::<vk::VkPhysicalDeviceFeatures>() == 4 * FEATURES.len());

fn flags(f: &vk::VkPhysicalDeviceFeatures) -> &[vk::VkBool32; FEATURES.len()] {
    // SAFETY: the structure is that many VkBool32 and nothing else (asserted above).
    unsafe { &*(&raw const *f).cast() }
}

/// Takes out of `want` what `have` lacks and a program can do without; returns that, and the names
/// of the missing features it can't.
pub fn settle_features(
    want: &mut vk::VkPhysicalDeviceFeatures,
    have: &vk::VkPhysicalDeviceFeatures,
) -> (Cleared, Vec<&'static str>) {
    let mut c = Cleared::default();
    if want.depthBounds != 0 && have.depthBounds == 0 {
        want.depthBounds = 0;
        c.depth_bounds = true;
    }
    if want.shaderCullDistance != 0 && have.shaderCullDistance == 0 {
        want.shaderCullDistance = 0;
        c.cull_distance = true;
    }
    let pairs = flags(want).iter().zip(flags(have)).zip(FEATURES);
    let missing = pairs.filter(|((want, have), _)| **want != 0 && **have == 0);
    (c, missing.map(|(_, name)| name).collect())
}

pub unsafe fn host_extensions(
    device: vk::VkPhysicalDevice,
    layer: *const c_char,
) -> Result<Vec<vk::VkExtensionProperties>, vk::VkResult> {
    list::whole(list::NO_EXTENSION, |n, p| unsafe {
        call::vkEnumerateDeviceExtensionProperties(device, layer, n, p)
    })
}

pub unsafe fn create<C: Caller>(
    caller: &C,
    physical: vk::VkPhysicalDevice,
    info: *const vk::VkDeviceCreateInfo,
    allocator: *const vk::VkAllocationCallbacks,
    out: *mut vk::VkDevice,
) -> vk::VkResult {
    const WHAT: &str = "vkCreateDevice";
    unsafe {
        let mut info = *info;
        let names = list::names(info.ppEnabledExtensionNames, info.enabledExtensionCount);
        if !instance::may_enable(caller, &names, WHAT) {
            return vk::VK_ERROR_EXTENSION_NOT_PRESENT;
        }
        let mut chain = Chain::new(info.pNext.cast());
        if let Err(e) = chain.function_pointers(caller, cmd::vkCreateDevice) {
            return e;
        }

        // The core features, in pEnabledFeatures or in a VkPhysicalDeviceFeatures2 of the chain.
        let mut have = std::mem::zeroed();
        call::vkGetPhysicalDeviceFeatures(physical, &mut have);
        let mut clear = Cleared::default();
        let mut missing = Vec::new();
        let mut settle = |want: &mut vk::VkPhysicalDeviceFeatures| {
            let (c, mut m) = settle_features(want, &have);
            clear.depth_bounds |= c.depth_bounds;
            clear.cull_distance |= c.cull_distance;
            missing.append(&mut m);
            c != Cleared::default()
        };
        let mut features;
        if !info.pEnabledFeatures.is_null() {
            features = *info.pEnabledFeatures;
            if settle(&mut features) {
                info.pEnabledFeatures = &raw const features;
            }
        }
        // Each copy stays while the chain may point to it: the chain should have one, but may not.
        let mut features2: Vec<Box<vk::VkPhysicalDeviceFeatures2>> = Vec::new();
        let settled = chain.replace(|p| {
            if (*p).sType != vk::VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2 {
                return Ok(p);
            }
            let mut copy = Box::new(*p.cast::<vk::VkPhysicalDeviceFeatures2>());
            if !settle(&mut copy.features) {
                return Ok(p);
            }
            let p = &raw const *copy;
            features2.push(copy);
            Ok(p.cast())
        });
        if let Err(e) = settled {
            return e;
        }
        if !missing.is_empty() {
            log::warn!(
                "vulkan: {WHAT} refused, this device lacks: {}",
                missing.join(", ")
            );
            return vk::VK_ERROR_FEATURE_NOT_PRESENT;
        }
        info.pNext = chain.head().cast();

        // A driver that isn't conformant (MoltenVK) lists VK_KHR_portability_subset, and then it has
        // to be enabled. A Windows program doesn't know of it.
        let host = host_extensions(physical, std::ptr::null()).unwrap_or_default();
        let mut enable: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
        let subset = c"VK_KHR_portability_subset";
        let listed = |x| list::extension_name(x).as_bytes() == subset.to_bytes();
        let mut portable: vk::VkPhysicalDevicePortabilitySubsetFeaturesKHR;
        if !names.contains(&subset) && host.iter().any(listed) {
            // What this structure doesn't enable is off once the extension is on, and the program
            // counts on it, as plain Vulkan has it: whatever the device can do is enabled.
            portable = std::mem::zeroed();
            portable.sType = vk::VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PORTABILITY_SUBSET_FEATURES_KHR;
            let size = size_of_val(&portable);
            if !ask(physical, (&raw mut portable).cast(), size) {
                log::warn!(
                    "vulkan: {WHAT}: what this driver has of plain Vulkan (its portability features) can't be asked of this instance: those features stay off"
                );
            }
            portable.pNext = info.pNext.cast_mut();
            info.pNext = (&raw const portable).cast();
            log::info!("vulkan: {WHAT}: {subset:?} added, which this driver wants enabled");
            enable.push(subset.as_ptr());
            info.enabledExtensionCount = u32::try_from(enable.len()).unwrap_or(u32::MAX);
            info.ppEnabledExtensionNames = enable.as_ptr();
        }

        let r = call::vkCreateDevice(physical, &info, allocator, out);
        match r {
            vk::VK_SUCCESS => {
                loader::device_created(physical, *out);
                created(*out, clear);
            }
            vk::VK_ERROR_EXTENSION_NOT_PRESENT => instance::log_absent(&names, &host, WHAT),
            vk::VK_ERROR_FEATURE_NOT_PRESENT => {
                log::warn!(
                    "vulkan: {WHAT} refused by the host, which doesn't report: {}",
                    unreported(physical, chain.head()).join(", ")
                );
            }
            e => log::warn!("vulkan: {WHAT} failed: {e}"),
        }
        r
    }
}

/// sType and pNext, in words of 32 bits.
const HEAD: usize = 4;

/// Has the device fill in the features of `p`, a structure of that many bytes whose sType is set.
/// False: nobody answered, and they are zeros. That is a structure the driver doesn't know, or an
/// instance of Vulkan 1.0 without VK_KHR_get_physical_device_properties2, for which the loader asks
/// for VkPhysicalDeviceFeatures alone.
unsafe fn ask(physical: vk::VkPhysicalDevice, p: *mut vk::VkBaseOutStructure, size: usize) -> bool {
    /// No VkBool32: a field that still has it wasn't written.
    const UNWRITTEN: u32 = u32::MAX;
    // SAFETY: the caller's structure is its head and VkBool32 up to that size.
    unsafe {
        (*p).pNext = std::ptr::null_mut();
        let first = p.cast::<u32>();
        let fields = (4 * HEAD..size).step_by(4).map(|i| first.byte_add(i));
        fields.clone().for_each(|f| *f = UNWRITTEN);
        let mut all = vk::VkPhysicalDeviceFeatures2 {
            sType: vk::VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
            pNext: p.cast(),
            features: std::mem::zeroed(),
        };
        call::vkGetPhysicalDeviceFeatures2(physical, &mut all);
        let mut answered = false;
        for f in fields {
            if *f == UNWRITTEN {
                *f = 0;
            } else {
                answered = true;
            }
        }
        answered
    }
}

/// The features a chain asks for in structures of their own that the device doesn't report.
unsafe fn unreported(physical: vk::VkPhysicalDevice, head: chain::Node) -> Vec<String> {
    let mut names = Vec::new();
    // SAFETY: each structure in FEATURE_FIELDS is its head and that many VkBool32 (gen/emit.rs).
    unsafe {
        for n in nodes(head) {
            let ty = (*n).sType;
            let Ok(i) = FEATURE_FIELDS.binary_search_by_key(&ty, |f| f.0) else {
                continue;
            };
            let (Some((_, fields)), Some((name, size))) = (FEATURE_FIELDS.get(i), chain::known(ty))
            else {
                continue;
            };
            let mut have = vec![0u64; size.div_ceil(8)];
            let p = have.as_mut_ptr();
            (*p.cast::<vk::VkBaseOutStructure>()).sType = ty;
            if !ask(physical, p.cast(), size) {
                names.push(format!("whether it has the features of {name}"));
                continue;
            }
            let (want, have) = (n.cast::<u32>().add(HEAD), p.cast::<u32>().add(HEAD));
            for (i, field) in fields.iter().enumerate() {
                if *want.add(i) != 0 && *have.add(i) == 0 {
                    names.push(format!("{field} ({name})"));
                }
            }
        }
    }
    names
}

fn created(device: vk::VkDevice, clear: Cleared) {
    if clear == Cleared::default() {
        return;
    }
    if clear.depth_bounds {
        log::warn!(
            "vulkan: the device has no depthBounds, which the program enables: created without; its depth bounds tests always pass"
        );
        NO_DEPTH_BOUNDS.fetch_add(1, Relaxed);
    }
    if clear.cull_distance {
        log::warn!(
            "vulkan: the device has no shaderCullDistance, which the program enables: created without; a shader that needs it is refused"
        );
    }
    loader::lock(&DEVICES).push((device as usize, clear));
}

pub fn destroyed(device: vk::VkDevice) {
    let mut devices = loader::lock(&DEVICES);
    if let Some(i) = devices.iter().position(|(d, _)| *d == device as usize) {
        let (_, clear) = devices.swap_remove(i);
        if clear.depth_bounds {
            NO_DEPTH_BOUNDS.fetch_sub(1, Relaxed);
        }
    }
}

/// vkCmdSetDepthBoundsTestEnable: off, while a device without depth bounds is in use. (Which device
/// the command buffer belongs to isn't known here. A program that uses two cards at once, one
/// without depth bounds, loses them on both; it is logged.)
pub fn depth_bounds_test(enable: vk::VkBool32) -> vk::VkBool32 {
    if enable == vk::VK_FALSE || NO_DEPTH_BOUNDS.load(Relaxed) == 0 {
        return enable;
    }
    log_depth_bounds();
    vk::VK_FALSE
}

fn log_depth_bounds() {
    if loader::once("depth bounds test") {
        log::warn!(
            "vulkan: the program tests depth bounds, which this device can't: the test is off, pixels it would reject are drawn"
        );
    }
}

fn refuse_cull_distance(what: &str) {
    log::warn!("vulkan: {what}: the shader needs CullDistance, which this device lacks: refused");
}

/// Reads a structure the specification may let the program leave dangling: in a graphics pipeline,
/// state that the rest of it makes irrelevant. The kernel does the reading, so a bad pointer is an
/// answer and not a crash.
fn peek<T: Copy>(p: *const T) -> Option<T> {
    static PIPE: Mutex<Option<[libc::c_int; 2]>> = Mutex::new(None);
    const {
        assert!(
            size_of::<T>() <= 512,
            "more than a pipe surely takes at once"
        )
    };
    if p.is_null() {
        return None;
    }
    let size = size_of::<T>();
    let mut copy = std::mem::MaybeUninit::<T>::uninit();
    let mut pipe = loader::lock(&PIPE);
    // SAFETY: `write` and `read` get a pipe of this function's and sizes that fit; `write` returns
    // EFAULT for memory that can't be read. What it wrote is read back before the lock goes.
    unsafe {
        let [from, to] = match *pipe {
            Some(p) => p,
            None => {
                let mut p = [0; 2];
                if libc::pipe(p.as_mut_ptr()) != 0 {
                    log::error!("vulkan: no pipe: {}", std::io::Error::last_os_error());
                    return None;
                }
                for fd in p {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                *pipe.insert(p)
            }
        };
        let wrote = libc::write(to, p.cast(), size);
        let Ok(wrote) = usize::try_from(wrote) else {
            return None;
        };
        let read = libc::read(from, copy.as_mut_ptr().cast(), wrote);
        (wrote == size && usize::try_from(read) == Ok(size)).then(|| copy.assume_init())
    }
}

pub unsafe fn create_shader_module(
    device: vk::VkDevice,
    info: *const vk::VkShaderModuleCreateInfo,
    allocator: *const vk::VkAllocationCallbacks,
    out: *mut vk::VkShaderModule,
) -> vk::VkResult {
    unsafe {
        if cleared(device).cull_distance
            && code_declares_cull_distance((*info).pCode, (*info).codeSize)
        {
            refuse_cull_distance("vkCreateShaderModule");
            return vk::VK_ERROR_INVALID_SHADER_NV;
        }
        call::vkCreateShaderModule(device, info, allocator, out)
    }
}

/// vkCreateShadersEXT: "the application can determine which shader the returned error pertains to by
/// locating the first VK_NULL_HANDLE element in pShaders". So those before the refused one are
/// created, and none after it.
pub unsafe fn create_shaders(
    device: vk::VkDevice,
    count: u32,
    infos: *const vk::VkShaderCreateInfoEXT,
    allocator: *const vk::VkAllocationCallbacks,
    out: *mut vk::VkShaderEXT,
) -> vk::VkResult {
    unsafe {
        let refused = || {
            let infos = std::slice::from_raw_parts(infos, count as usize);
            infos.iter().position(|s| {
                s.codeType == vk::VK_SHADER_CODE_TYPE_SPIRV_EXT
                    && code_declares_cull_distance(s.pCode.cast(), s.codeSize)
            })
        };
        let refused = (count > 0 && cleared(device).cull_distance)
            .then(refused)
            .flatten();
        let Some(refused) = refused else {
            return call::vkCreateShadersEXT(device, count, infos, allocator, out);
        };
        refuse_cull_distance("vkCreateShadersEXT");
        std::ptr::write_bytes(out, 0, count as usize);
        let mut before = std::slice::from_raw_parts(infos, refused).to_vec();
        for s in &mut before {
            // Linked shaders are created together, and one of them is missing. Unlinked ones do the
            // same, slower.
            s.flags &= !vk::VK_SHADER_CREATE_LINK_STAGE_BIT_EXT;
        }
        if let Ok(n @ 1..) = u32::try_from(before.len()) {
            let r = call::vkCreateShadersEXT(device, n, before.as_ptr(), allocator, out);
            if r != vk::VK_SUCCESS {
                return r;
            }
        }
        // The specification names no shader error for this command.
        vk::VK_ERROR_INITIALIZATION_FAILED
    }
}

/// The flags in force: VkPipelineCreateFlags2CreateInfoKHR's, if the chain has it.
unsafe fn pipeline_flags(p: &vk::VkGraphicsPipelineCreateInfo) -> u64 {
    unsafe {
        nodes(p.pNext.cast())
            .find(|n| (**n).sType == vk::VK_STRUCTURE_TYPE_PIPELINE_CREATE_FLAGS_2_CREATE_INFO_KHR)
            .map_or(u64::from(p.flags), |n| {
                (*n.cast::<vk::VkPipelineCreateFlags2CreateInfoKHR>()).flags
            })
    }
}

/// Whether pStages counts. In a library it may be left dangling
/// (VUID-VkGraphicsPipelineCreateInfo-flags-06640; what holds without a
/// VkGraphicsPipelineLibraryCreateInfoEXT is in that structure's description).
unsafe fn has_shaders(p: &vk::VkGraphicsPipelineCreateInfo) -> bool {
    let shaders = vk::VK_GRAPHICS_PIPELINE_LIBRARY_PRE_RASTERIZATION_SHADERS_BIT_EXT
        | vk::VK_GRAPHICS_PIPELINE_LIBRARY_FRAGMENT_SHADER_BIT_EXT;
    unsafe {
        let mut complete = pipeline_flags(p) & vk::VK_PIPELINE_CREATE_2_LIBRARY_BIT_KHR == 0;
        for n in nodes(p.pNext.cast()) {
            match (*n).sType {
                vk::VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_LIBRARY_CREATE_INFO_EXT => {
                    let l = n.cast::<vk::VkGraphicsPipelineLibraryCreateInfoEXT>();
                    return (*l).flags & shaders != 0;
                }
                vk::VK_STRUCTURE_TYPE_PIPELINE_LIBRARY_CREATE_INFO_KHR => {
                    let l = n.cast::<vk::VkPipelineLibraryCreateInfoKHR>();
                    complete &= (*l).libraryCount == 0;
                }
                _ => {}
            }
        }
        complete
    }
}

/// A shader given in the pipeline itself, without a module of its own.
unsafe fn inline_cull_distance(p: &vk::VkGraphicsPipelineCreateInfo) -> bool {
    unsafe {
        if p.stageCount == 0 || p.pStages.is_null() || !has_shaders(p) {
            return false;
        }
        let stages = std::slice::from_raw_parts(p.pStages, p.stageCount as usize);
        stages.iter().any(|stage| {
            nodes(stage.pNext.cast()).any(|n| {
                (*n).sType == vk::VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO && {
                    let m = &*n.cast::<vk::VkShaderModuleCreateInfo>();
                    code_declares_cull_distance(m.pCode, m.codeSize)
                }
            })
        })
    }
}

pub unsafe fn create_graphics_pipelines(
    device: vk::VkDevice,
    cache: vk::VkPipelineCache,
    count: u32,
    infos: *const vk::VkGraphicsPipelineCreateInfo,
    allocator: *const vk::VkAllocationCallbacks,
    out: *mut vk::VkPipeline,
) -> vk::VkResult {
    let clear = cleared(device);
    unsafe {
        if clear == Cleared::default() || count == 0 {
            return call::vkCreateGraphicsPipelines(device, cache, count, infos, allocator, out);
        }
        let mut infos = std::slice::from_raw_parts(infos, count as usize).to_vec();
        // Each copy stays where it is while `infos` points to it.
        let mut states = Vec::new();
        if clear.depth_bounds {
            for p in &mut infos {
                let state = peek(p.pDepthStencilState);
                if let Some(mut s) = state
                    && s.sType == vk::VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO
                    && s.depthBoundsTestEnable != vk::VK_FALSE
                {
                    log_depth_bounds();
                    s.depthBoundsTestEnable = vk::VK_FALSE;
                    let s = Box::new(s);
                    p.pDepthStencilState = &raw const *s;
                    states.push(s);
                }
            }
        }
        if !clear.cull_distance || !infos.iter().any(|p| inline_cull_distance(p)) {
            let infos = infos.as_ptr();
            return call::vkCreateGraphicsPipelines(device, cache, count, infos, allocator, out);
        }
        // "Multiple Pipeline Creation": only those that fail are VK_NULL_HANDLE. So the host gets the
        // others, one by one: their base pipelines are given by their places in the whole array.
        let out = std::slice::from_raw_parts_mut(out, infos.len());
        out.fill(0);
        let mut result = vk::VK_SUCCESS;
        for (i, p) in infos.iter().enumerate() {
            let mut pipeline = 0;
            let r = if inline_cull_distance(p) {
                refuse_cull_distance("vkCreateGraphicsPipelines");
                vk::VK_ERROR_INVALID_SHADER_NV
            } else {
                create_alone(device, cache, p, allocator, out, &mut pipeline)
            };
            if let Some(o) = out.get_mut(i) {
                *o = pipeline;
            }
            if r == vk::VK_SUCCESS {
                continue;
            }
            // Any one of the failures; a real error before VK_PIPELINE_COMPILE_REQUIRED.
            if result >= 0 {
                result = r;
            }
            let early = vk::VK_PIPELINE_CREATE_2_EARLY_RETURN_ON_FAILURE_BIT_KHR;
            if pipeline_flags(p) & early != 0 {
                break;
            }
        }
        result
    }
}

/// Creates one pipeline of an array of which `made` are there already.
unsafe fn create_alone(
    device: vk::VkDevice,
    cache: vk::VkPipelineCache,
    p: &vk::VkGraphicsPipelineCreateInfo,
    allocator: *const vk::VkAllocationCallbacks,
    made: &[vk::VkPipeline],
    out: &mut vk::VkPipeline,
) -> vk::VkResult {
    const DERIVED: u64 = vk::VK_PIPELINE_CREATE_2_DERIVATIVE_BIT_KHR;
    let mut p = *p;
    unsafe {
        let mut chain = Chain::new(p.pNext.cast());
        if pipeline_flags(&p) & DERIVED != 0
            && let Ok(base) = usize::try_from(p.basePipelineIndex)
        {
            p.basePipelineHandle = made.get(base).copied().unwrap_or(0);
            p.basePipelineIndex = -1;
            if p.basePipelineHandle == 0 {
                // Its base failed. Being derived only makes a pipeline quicker to create.
                p.flags &= !vk::VK_PIPELINE_CREATE_DERIVATIVE_BIT;
                let mut flags2 = Vec::new();
                let replaced = chain.replace(|n| {
                    if (*n).sType != vk::VK_STRUCTURE_TYPE_PIPELINE_CREATE_FLAGS_2_CREATE_INFO_KHR {
                        return Ok(n);
                    }
                    let mut f = Box::new(*n.cast::<vk::VkPipelineCreateFlags2CreateInfoKHR>());
                    f.flags &= !DERIVED;
                    let p = &raw const *f;
                    flags2.push(f);
                    Ok(p.cast())
                });
                if let Err(e) = replaced {
                    return e;
                }
                p.pNext = chain.head().cast();
            }
        }
        call::vkCreateGraphicsPipelines(device, cache, 1, &p, allocator, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_pointer_is_not_read() {
        let (seven, nine) = (7u64, 9u64);
        assert_eq!(peek(&raw const seven), Some(7));
        assert_eq!(peek(std::ptr::null::<u64>()), None);
        assert_eq!(peek(0xdead_bee8 as *const u64), None);
        assert_eq!(peek(&raw const nine), Some(9), "the pipe is empty again");
    }
}
