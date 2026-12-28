//! The structures that hold functions of the program: allocators, and what gets the driver's
//! messages. A driver can't call those as they are: they have Windows's calling convention, and
//! need the program's registers and stack. It gets functions of this file instead, whose user data
//! is a record of the program's. They run the program's on the thread that is in a command, with
//! the context of that command.
//!
//! The driver's frames lie between the command and such a function, and nothing may unwind through
//! them: a function of the program that doesn't return ends the run.

use crate::low::Low;
use core::ffi::{CStr, c_char, c_void};
use core::mem::offset_of;
use runtime::Context;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{LazyLock, Mutex};
use vk_host::{Cmd, FunctionPointers, vk::*};

thread_local! {
    /// The context of the command this thread is in; null on the driver's own threads.
    static CALLING: Cell<*mut Context> = const { Cell::new(std::ptr::null_mut()) };
}

/// The program during one of its commands.
pub struct Program {
    /// The command around this one: a function of the program that a driver calls may call Vulkan.
    outer: *mut Context,
    /// Structures the driver reads during the command.
    kept: RefCell<Vec<Box<dyn Any>>>,
}

impl Program {
    /// `ctx` isn't to be used while the result lives.
    #[inline(always)]
    pub fn calling(ctx: &mut Context) -> Program {
        Program {
            outer: CALLING.replace(ctx),
            kept: RefCell::default(),
        }
    }

    fn keep<T: 'static>(&self, value: T) -> *const T {
        let b = Box::new(value);
        let p: *const T = &*b;
        self.kept.borrow_mut().push(b);
        p
    }
}

impl Drop for Program {
    #[inline(always)]
    fn drop(&mut self) {
        CALLING.set(self.outer);
    }
}

/// Functions of the program's and the user data that goes with them. 0: no function there.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Theirs<const N: usize> {
    functions: [u32; N],
    user: u64,
}

type Records<const N: usize> = HashSet<&'static Theirs<N>>;

/// The record as the driver's user data. A driver keeps it for the life of the object made with it
/// (a device's allocator serves the objects made without one), so each stays for good, once.
fn record<const N: usize>(list: &Mutex<Records<N>>, theirs: Theirs<N>) -> *mut c_void {
    let mut list = list.lock().unwrap_or_else(|e| e.into_inner());
    let found = list.get(&theirs).copied();
    let r = found.unwrap_or_else(|| {
        let new: &'static Theirs<N> = Box::leak(Box::new(theirs));
        list.insert(new);
        new
    });
    std::ptr::from_ref(r).cast_mut().cast()
}

/// A function of the program's as its address there.
fn address(cmd: Cmd, f: PFN_vkVoidFunction) -> Result<u32, VkResult> {
    let at = f.map_or(0, |f| f as usize);
    u32::try_from(at).map_err(|_| {
        log::error!(
            "vulkan: {}: {at:#x} is no function of the program's",
            cmd.name()
        );
        VK_ERROR_FEATURE_NOT_PRESENT
    })
}

/// Ends the run, without the exit handlers: the driver is in the middle of something.
fn end(what: &str) -> ! {
    log::error!("vulkan: {what}");
    winapi::crash::report_failure("vulkan", &format!(",\"msg\":\"{what}\""));
    std::process::abort()
}

/// Calls the program's function; its result. None: this is a thread of the driver's own, which has
/// no registers and no stack of the program's.
fn call(f: u32, what: &str, args: &[u64]) -> Option<u64> {
    let ctx = CALLING.get();
    if ctx.is_null() {
        return None;
    }
    // SAFETY: the command that set it is waiting for the driver, and doesn't touch it meanwhile.
    let ctx = unsafe { &mut *ctx };
    let returned = catch_unwind(AssertUnwindSafe(|| {
        let to = ctx.indirect32(f);
        ctx.call_x64(to, args);
        !ctx.terminating && !ctx.unwinding && ctx.redirect == 0
    }));
    match returned {
        Ok(true) => Some(ctx.cpu64.regs.rax),
        Ok(false) => end(&format!(
            "the program's {what}, called by the driver, left it by a jump or the end of its thread"
        )),
        Err(_) => end(&format!(
            "the program's {what}, called by the driver, didn't return"
        )),
    }
}

/// As `call`, with copies in the program's memory if any of it lies above 4 GB: `places` has the
/// arguments that point to them. `lost` says what the program misses when there is no room for
/// them.
fn call_with(
    f: u32,
    what: &str,
    args: &mut [u64],
    low: Low,
    places: &[(usize, Option<usize>)],
    lost: impl FnOnce() -> String,
) -> Option<u64> {
    let ctx = CALLING.get();
    if ctx.is_null() {
        skipped(what, &lost());
        return None;
    }
    if !low.above {
        return call(f, what, args);
    }
    // SAFETY: as in `call`.
    let Some(placed) = low.place(unsafe { &mut *ctx }) else {
        log::error!(
            "vulkan: no memory for the program's {what}, left out: {}",
            lost()
        );
        return None;
    };
    for &(n, at) in places {
        if let (Some(arg), Some(at)) = (args.get_mut(n), at) {
            *arg = placed.address(at);
        }
    }
    let result = call(f, what, args);
    // SAFETY: as in `call`.
    placed.free(unsafe { &mut *ctx });
    result
}

/// `f`, a function here, under the type vk.xml's structures have for all.
macro_rules! driver {
    ($f:ident: fn($($t:ty),*) $(-> $r:ty)?) => {
        // SAFETY: the driver calls it with the right type, which is this one.
        Some(unsafe {
            std::mem::transmute::<
                unsafe extern "system" fn($($t),*) $(-> $r)?,
                unsafe extern "system" fn(),
            >($f)
        })
    };
}

const ALLOCATION: usize = 0;
const REALLOCATION: usize = 1;
const FREE: usize = 2;
const INTERNAL_ALLOCATION: usize = 3;
const INTERNAL_FREE: usize = 4;

/// The program's function number `n` and its user data.
///
/// # Safety
/// `user` is `record`'s, of a `Theirs<N>`.
unsafe fn theirs<const N: usize>(user: *mut c_void, n: usize) -> (u32, u64) {
    let r = unsafe { &*user.cast::<Theirs<N>>() };
    (r.functions.get(n).copied().unwrap_or(0), r.user)
}

/// An allocator's work can't be left out.
fn allocator(f: u32, what: &str, args: &[u64]) -> u64 {
    call(f, what, args).unwrap_or_else(|| {
        end(&format!(
            "a thread of the driver's own calls the program's {what}: not possible"
        ))
    })
}

unsafe extern "system" fn allocation(
    user: *mut c_void,
    size: usize,
    alignment: usize,
    scope: VkSystemAllocationScope,
) -> *mut c_void {
    let (f, user) = unsafe { theirs::<5>(user, ALLOCATION) };
    let args = [user, size as u64, alignment as u64, scope as u64];
    allocator(f, "pfnAllocation", &args) as usize as *mut c_void
}

unsafe extern "system" fn reallocation(
    user: *mut c_void,
    original: *mut c_void,
    size: usize,
    alignment: usize,
    scope: VkSystemAllocationScope,
) -> *mut c_void {
    let (f, user) = unsafe { theirs::<5>(user, REALLOCATION) };
    let args = [
        user,
        original as u64,
        size as u64,
        alignment as u64,
        scope as u64,
    ];
    allocator(f, "pfnReallocation", &args) as usize as *mut c_void
}

unsafe extern "system" fn free(user: *mut c_void, memory: *mut c_void) {
    let (f, user) = unsafe { theirs::<5>(user, FREE) };
    allocator(f, "pfnFree", &[user, memory as u64]);
}

unsafe extern "system" fn internal_allocation(
    user: *mut c_void,
    size: usize,
    kind: VkInternalAllocationType,
    scope: VkSystemAllocationScope,
) {
    let (f, user) = unsafe { theirs::<5>(user, INTERNAL_ALLOCATION) };
    let args = [user, size as u64, kind as u64, scope as u64];
    if call(f, "pfnInternalAllocation", &args).is_none() {
        skipped("pfnInternalAllocation", &format!("{size} bytes"));
    }
}

unsafe extern "system" fn internal_free(
    user: *mut c_void,
    size: usize,
    kind: VkInternalAllocationType,
    scope: VkSystemAllocationScope,
) {
    let (f, user) = unsafe { theirs::<5>(user, INTERNAL_FREE) };
    let args = [user, size as u64, kind as u64, scope as u64];
    if call(f, "pfnInternalFree", &args).is_none() {
        skipped("pfnInternalFree", &format!("{size} bytes"));
    }
}

/// A message for the program on a thread of the driver's own.
fn skipped(what: &str, message: &str) {
    log::warn!(
        "vulkan: a thread of the driver's own calls the program's {what}: not possible, left out: {message}"
    );
}

/// # Safety
/// `p` is null or a string.
unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

unsafe extern "system" fn debug_report(
    flags: VkDebugReportFlagsEXT,
    kind: VkDebugReportObjectTypeEXT,
    object: u64,
    location: usize,
    code: i32,
    layer: *const c_char,
    message: *const c_char,
    user: *mut c_void,
) -> VkBool32 {
    let (f, user) = unsafe { theirs::<1>(user, 0) };
    let mut args = [
        u64::from(flags),
        kind as u64,
        object,
        location as u64,
        code as u64,
        layer as u64,
        message as u64,
        user,
    ];
    let mut low = Low::default();
    let places = unsafe { [(5, low.string(layer)), (6, low.string(message))] };
    let lost = || unsafe { text(message) };
    call_with(f, "debug report callback", &mut args, low, &places, lost)
        .map_or(VK_FALSE, |r| r as u32)
}

/// A copy of a message's structure and what it points to.
///
/// # Safety
/// `data` is valid.
unsafe fn message(data: *const VkDebugUtilsMessengerCallbackDataEXT) -> (Low, Option<usize>) {
    type Data = VkDebugUtilsMessengerCallbackDataEXT;
    let mut low = Low::default();
    let Some(at) = (unsafe { low.array(data, 1) }) else {
        return (low, None);
    };
    let d = unsafe { &*data };
    // (Each offset is within a copy.)
    let field = |offset: usize| at.saturating_add(offset);
    unsafe {
        low.chain(at, d.pNext);
        for (offset, p) in [
            (offset_of!(Data, pMessageIdName), d.pMessageIdName),
            (offset_of!(Data, pMessage), d.pMessage),
        ] {
            let to = low.string(p);
            low.point(field(offset), to);
        }
        for (offset, p, n) in [
            (
                offset_of!(Data, pQueueLabels),
                d.pQueueLabels,
                d.queueLabelCount,
            ),
            (
                offset_of!(Data, pCmdBufLabels),
                d.pCmdBufLabels,
                d.cmdBufLabelCount,
            ),
        ] {
            let name = offset_of!(VkDebugUtilsLabelEXT, pLabelName);
            low.named(field(offset), p, n, name, |l| l.pLabelName);
        }
        let name = offset_of!(VkDebugUtilsObjectNameInfoEXT, pObjectName);
        low.named(
            field(offset_of!(Data, pObjects)),
            d.pObjects,
            d.objectCount,
            name,
            |o| o.pObjectName,
        );
    }
    (low, Some(at))
}

unsafe extern "system" fn debug_utils(
    severity: VkDebugUtilsMessageSeverityFlagBitsEXT,
    kinds: VkDebugUtilsMessageTypeFlagsEXT,
    data: *const VkDebugUtilsMessengerCallbackDataEXT,
    user: *mut c_void,
) -> VkBool32 {
    let (f, user) = unsafe { theirs::<1>(user, 0) };
    let mut args = [severity as u64, u64::from(kinds), data as u64, user];
    let (low, at) = unsafe { message(data) };
    let lost = || unsafe { text((*data).pMessage) };
    call_with(f, "debug messenger", &mut args, low, &[(2, at)], lost).map_or(VK_FALSE, |r| r as u32)
}

unsafe extern "system" fn memory_report(
    data: *const VkDeviceMemoryReportCallbackDataEXT,
    user: *mut c_void,
) {
    let (f, user) = unsafe { theirs::<1>(user, 0) };
    let mut low = Low::default();
    let at = unsafe { low.array(data, 1) };
    let lost = || {
        let (what, size) = unsafe { ((*data).r#type, (*data).size) };
        format!("event {what}, {size} bytes")
    };
    let mut args = [data as u64, user];
    call_with(
        f,
        "device memory report callback",
        &mut args,
        low,
        &[(0, at)],
        lost,
    );
}

/// The record of a structure's one function.
fn one(cmd: Cmd, f: PFN_vkVoidFunction, user: *mut c_void) -> Result<*mut c_void, VkResult> {
    static LIST: LazyLock<Mutex<Records<1>>> = LazyLock::new(Mutex::default);
    let theirs = Theirs {
        functions: [address(cmd, f)?],
        user: user as u64,
    };
    Ok(record(&LIST, theirs))
}

macro_rules! refused {
    ($($name:ident)*) => {
        $(unsafe fn $name(&self, cmd: Cmd, _: *const $name) -> Result<*const $name, VkResult> {
            log::error!(
                "vulkan: {}: {}: a driver that the program brings along can't run here",
                cmd.name(),
                stringify!($name)
            );
            Err(VK_ERROR_FEATURE_NOT_PRESENT)
        })*
    };
}

#[allow(non_snake_case)]
impl FunctionPointers for Program {
    unsafe fn VkAllocationCallbacks(
        &self,
        cmd: Cmd,
        p: *const VkAllocationCallbacks,
    ) -> Result<*const VkAllocationCallbacks, VkResult> {
        static LIST: LazyLock<Mutex<Records<5>>> = LazyLock::new(Mutex::default);
        let a = unsafe { &*p };
        let theirs = Theirs {
            functions: [
                address(cmd, a.pfnAllocation)?,
                address(cmd, a.pfnReallocation)?,
                address(cmd, a.pfnFree)?,
                address(cmd, a.pfnInternalAllocation)?,
                address(cmd, a.pfnInternalFree)?,
            ],
            user: a.pUserData as u64,
        };
        Ok(self.keep(VkAllocationCallbacks {
            pUserData: record(&LIST, theirs),
            pfnAllocation: driver!(allocation: fn(*mut c_void, usize, usize, VkSystemAllocationScope) -> *mut c_void),
            pfnReallocation: driver!(reallocation: fn(*mut c_void, *mut c_void, usize, usize, VkSystemAllocationScope) -> *mut c_void),
            pfnFree: driver!(free: fn(*mut c_void, *mut c_void)),
            // The two that a program may leave out.
            pfnInternalAllocation: a.pfnInternalAllocation.and(driver!(internal_allocation: fn(*mut c_void, usize, VkInternalAllocationType, VkSystemAllocationScope))),
            pfnInternalFree: a.pfnInternalFree.and(driver!(internal_free: fn(*mut c_void, usize, VkInternalAllocationType, VkSystemAllocationScope))),
        }))
    }

    unsafe fn VkDebugReportCallbackCreateInfoEXT(
        &self,
        cmd: Cmd,
        p: *const VkDebugReportCallbackCreateInfoEXT,
    ) -> Result<*const VkDebugReportCallbackCreateInfoEXT, VkResult> {
        let mut info = unsafe { *p };
        info.pUserData = one(cmd, info.pfnCallback, info.pUserData)?;
        info.pfnCallback = driver!(debug_report: fn(VkDebugReportFlagsEXT, VkDebugReportObjectTypeEXT, u64, usize, i32, *const c_char, *const c_char, *mut c_void) -> VkBool32);
        Ok(self.keep(info))
    }

    unsafe fn VkDebugUtilsMessengerCreateInfoEXT(
        &self,
        cmd: Cmd,
        p: *const VkDebugUtilsMessengerCreateInfoEXT,
    ) -> Result<*const VkDebugUtilsMessengerCreateInfoEXT, VkResult> {
        let mut info = unsafe { *p };
        info.pUserData = one(cmd, info.pfnUserCallback, info.pUserData)?;
        info.pfnUserCallback = driver!(debug_utils: fn(VkDebugUtilsMessageSeverityFlagBitsEXT, VkDebugUtilsMessageTypeFlagsEXT, *const VkDebugUtilsMessengerCallbackDataEXT, *mut c_void) -> VkBool32);
        Ok(self.keep(info))
    }

    unsafe fn VkDeviceDeviceMemoryReportCreateInfoEXT(
        &self,
        cmd: Cmd,
        p: *const VkDeviceDeviceMemoryReportCreateInfoEXT,
    ) -> Result<*const VkDeviceDeviceMemoryReportCreateInfoEXT, VkResult> {
        let mut info = unsafe { *p };
        info.pUserData = one(cmd, info.pfnUserCallback, info.pUserData)?;
        info.pfnUserCallback =
            driver!(memory_report: fn(*const VkDeviceMemoryReportCallbackDataEXT, *mut c_void));
        Ok(self.keep(info))
    }

    refused! {
        VkDirectDriverLoadingInfoLUNARG
        VkDirectDriverLoadingListLUNARG
    }
}

#[cfg(test)]
#[path = "tests_functions.rs"]
mod tests;
