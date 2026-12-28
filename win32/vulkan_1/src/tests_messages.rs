//! Messages for the program (deusex-web issue 3674). Expected: the specification,
//! "vkDebugReportMessageEXT" ("pLayerPrefix is a null-terminated string", passed on to the
//! program's callbacks) and "vkSubmitDebugUtilsMessageEXT" (its pCallbackData is passed on).
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::{abi::tests::called_in, win64};
use core::ffi::{CStr, c_char, c_int, c_void};
use runtime::{Cont, ContFn, Context, RETURN_FROM_X86_ADDR32};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use vk_host::{Cmd, SLOTS, cmd, vk::*};

/// The test in a process of its own: the functions in the driver's place and the process heap are
/// for the whole process.
fn alone(name: &str, test: fn()) {
    const CHILD: &str = "VULKAN_1_MESSAGES";
    if std::env::var_os(CHILD).is_some() {
        winapi::trace::init("");
        crate::host_addresses();
        test();
        eprintln!("went on");
        std::process::exit(0);
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([&format!("tests_messages::{name}"), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    let fine = out.status.success() && said.contains("went on");
    assert!(fine, "{:?}: {said}", out.status);
}

/// Memory of the program's: below 4 GB, at the same address for it and the host, as on the direct
/// run.
fn programs<T>(value: T) -> *const T {
    unsafe extern "C" {
        fn mmap(at: *mut c_void, n: usize, prot: c_int, f: c_int, fd: c_int, o: i64)
        -> *mut c_void;
    }
    // PROT_READ | PROT_WRITE; MAP_PRIVATE | MAP_ANONYMOUS | MAP_32BIT.
    // SAFETY: a new mapping, large enough for each T here.
    unsafe {
        let p = mmap(std::ptr::null_mut(), 4096, 3, 0x62, -1, 0).cast::<T>();
        assert!(u32::try_from(p as u64).is_ok() && size_of::<T>() <= 4096);
        p.write(value);
        p
    }
}

fn string<const N: usize>(s: &[u8; N]) -> *const c_char {
    programs(*s).cast()
}

/// What the program's functions read.
static READ: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn read(at: u64) {
    assert!(u32::try_from(at).is_ok(), "{at:#x}: above 4 GB");
    // SAFETY: a string of `programs`, or null.
    let s = (at != 0).then(|| unsafe { CStr::from_ptr(at as _) });
    let s = s.map_or("", |s| s.to_str().unwrap());
    READ.lock().unwrap().push(s.into());
}

fn back(ctx: &mut Context) -> Cont {
    let sp = ctx.cpu64.regs.rsp as u32;
    ctx.cpu64.regs.rax = 0;
    ctx.cpu64.regs.rsp += 8;
    ctx.indirect32(ctx.memory.read::<u64>(sp) as u32)
}

/// PFN_vkDebugReportCallbackEXT: the sixth and seventh arguments are the strings.
fn reported(ctx: &mut Context) -> Cont {
    let sp = ctx.cpu64.regs.rsp as u32;
    for n in [48, 56] {
        read(ctx.memory.read::<u64>(sp + n));
    }
    back(ctx)
}

/// The structure that the program sends.
static SENT: AtomicU64 = AtomicU64::new(0);

/// PFN_vkDebugUtilsMessengerCallbackEXT.
fn told(ctx: &mut Context) -> Cont {
    let at = ctx.cpu64.regs.r8;
    if at != SENT.load(Relaxed) {
        // (Not read: only what `programs` made has the host's address here.)
        READ.lock().unwrap().push("another structure".into());
        return back(ctx);
    }
    // SAFETY: the structure of `send_utils`.
    let d = unsafe { *(at as *const VkDebugUtilsMessengerCallbackDataEXT) };
    read(d.pMessageIdName as u64);
    read(d.pMessage as u64);
    back(ctx)
}

fn never(_: &mut Context) -> Cont {
    unreachable!("the command's return address: no test runs the program")
}

static PROGRAM: [(u32, ContFn); 4] = [
    (0x4000, never),
    (0x5000, reported),
    (0x5010, told),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// The function and user data that the driver got.
static FUNCTION: AtomicU64 = AtomicU64::new(0);
static USER: AtomicU64 = AtomicU64::new(0);

fn install(cmd: Cmd, f: *mut ()) {
    SLOTS[cmd.index()].store(f, Relaxed);
}

unsafe extern "system" fn create_report(
    _: VkInstance,
    info: *const VkDebugReportCallbackCreateInfoEXT,
    _: *const VkAllocationCallbacks,
    _: *mut VkDebugReportCallbackEXT,
) -> VkResult {
    let info = unsafe { &*info };
    FUNCTION.store(info.pfnCallback.unwrap() as usize as u64, Relaxed);
    USER.store(info.pUserData as u64, Relaxed);
    VK_SUCCESS
}

/// vkDebugReportMessageEXT, as the loader does it: the program's pointers go on to its callback.
unsafe extern "system" fn send_report(
    _: VkInstance,
    flags: VkDebugReportFlagsEXT,
    kind: VkDebugReportObjectTypeEXT,
    object: u64,
    location: usize,
    code: i32,
    layer: *const c_char,
    message: *const c_char,
) {
    type Report = unsafe extern "system" fn(
        VkDebugReportFlagsEXT,
        VkDebugReportObjectTypeEXT,
        u64,
        usize,
        i32,
        *const c_char,
        *const c_char,
        *mut c_void,
    ) -> VkBool32;
    unsafe {
        let f = std::mem::transmute::<usize, Report>(FUNCTION.load(Relaxed) as usize);
        let user = USER.load(Relaxed) as usize as *mut c_void;
        f(flags, kind, object, location, code, layer, message, user);
    }
}

unsafe extern "system" fn create_messenger(
    _: VkInstance,
    info: *const VkDebugUtilsMessengerCreateInfoEXT,
    _: *const VkAllocationCallbacks,
    _: *mut VkDebugUtilsMessengerEXT,
) -> VkResult {
    let info = unsafe { &*info };
    FUNCTION.store(info.pfnUserCallback.unwrap() as usize as u64, Relaxed);
    USER.store(info.pUserData as u64, Relaxed);
    VK_SUCCESS
}

/// vkSubmitDebugUtilsMessageEXT, the same.
unsafe extern "system" fn send_utils(
    _: VkInstance,
    severity: VkDebugUtilsMessageSeverityFlagBitsEXT,
    kinds: VkDebugUtilsMessageTypeFlagsEXT,
    data: *const VkDebugUtilsMessengerCallbackDataEXT,
) {
    type Messenger = unsafe extern "system" fn(
        VkDebugUtilsMessageSeverityFlagBitsEXT,
        VkDebugUtilsMessageTypeFlagsEXT,
        *const VkDebugUtilsMessengerCallbackDataEXT,
        *mut c_void,
    ) -> VkBool32;
    unsafe {
        let f = std::mem::transmute::<usize, Messenger>(FUNCTION.load(Relaxed) as usize);
        f(severity, kinds, data, USER.load(Relaxed) as usize as _);
    }
}

fn with_heap() -> Context {
    use winapi::{heap::Heap, kernel32};
    kernel32::init_state(0x40_0000, 0..0);
    kernel32::lock().process_heap = Heap::new(0xa000, 0x4000);
    called_in(&PROGRAM)
}

/// A program whose process heap has no byte left.
fn without_memory() -> Context {
    use winapi::kernel32;
    let mut ctx = with_heap();
    let heap = kernel32::GetProcessHeap(&mut ctx);
    let none = kernel32::HEAP_FLAGS::empty();
    for size in [0x100, 0] {
        while kernel32::HeapAlloc(&mut ctx, heap, none, size) != 0 {}
    }
    ctx
}

/// The program calls a function with these arguments, from the first to the eighth.
fn calls(ctx: &mut Context, f: fn(&mut Context) -> Cont, args: [u64; 8]) {
    let [rcx, rdx, r8, r9, rest @ ..] = args;
    let r = &mut ctx.cpu64.regs;
    (r.rcx, r.rdx, r.r8, r.r9) = (rcx, rdx, r8, r9);
    let sp = crate::abi::tests::SP;
    r.rsp = u64::from(sp);
    ctx.memory.write::<u64>(sp, 0x4000);
    for (i, v) in rest.into_iter().enumerate() {
        ctx.memory.write::<u64>(sp + 40 + 8 * i as u32, v);
    }
    f(ctx);
}

/// A message that the program itself sends lies in its own memory. Nothing of it needs a copy, so
/// a full heap is no reason to leave it out: this may be the program's "out of memory".
#[test]
fn a_report_of_the_programs_own_needs_no_memory() {
    alone("a_report_of_the_programs_own_needs_no_memory", || {
        install(cmd::vkCreateDebugReportCallbackEXT, create_report as _);
        install(cmd::vkDebugReportMessageEXT, send_report as _);
        let mut ctx = without_memory();
        // SAFETY: a structure of numbers and pointers; a number that only the program calls.
        let mut info: VkDebugReportCallbackCreateInfoEXT = unsafe { std::mem::zeroed() };
        info.pfnCallback = unsafe { std::mem::transmute::<usize, PFN_vkVoidFunction>(0x5000) };
        let info = &raw const info as u64;
        let create = win64::vkCreateDebugReportCallbackEXT;
        calls(&mut ctx, create, [0, info, 0, 0, 0, 0, 0, 0]);
        let (layer, text) = (string(b"program\0"), string(b"out of memory\0"));
        let args = [0, 8, 0, 0, 0, 0, layer as u64, text as u64];
        calls(&mut ctx, win64::vkDebugReportMessageEXT, args);
        assert_eq!(*READ.lock().unwrap(), ["program", "out of memory"]);
    });
}

/// Registers `told` and sends a message with VK_EXT_debug_utils.
fn sends_a_message(ctx: &mut Context) {
    install(cmd::vkCreateDebugUtilsMessengerEXT, create_messenger as _);
    install(cmd::vkSubmitDebugUtilsMessageEXT, send_utils as _);
    // SAFETY: structures of numbers and pointers; a number that only the program calls.
    let mut info: VkDebugUtilsMessengerCreateInfoEXT = unsafe { std::mem::zeroed() };
    info.pfnUserCallback = unsafe { std::mem::transmute::<usize, PFN_vkVoidFunction>(0x5010) };
    let info = &raw const info as u64;
    let create = win64::vkCreateDebugUtilsMessengerEXT;
    calls(ctx, create, [0, info, 0, 0, 0, 0, 0, 0]);
    let mut data: VkDebugUtilsMessengerCallbackDataEXT = unsafe { std::mem::zeroed() };
    data.pMessageIdName = string(b"program\0");
    data.pMessage = string(b"out of memory\0");
    let data = programs(data) as u64;
    SENT.store(data, Relaxed);
    let args = [0, 0x1000, 1, data, 0, 0, 0, 0];
    calls(ctx, win64::vkSubmitDebugUtilsMessageEXT, args);
    assert_eq!(*READ.lock().unwrap(), ["program", "out of memory"]);
}

/// The same with VK_EXT_debug_utils: its structure is the program's too.
#[test]
fn a_message_of_the_programs_own_needs_no_memory() {
    alone("a_message_of_the_programs_own_needs_no_memory", || {
        sends_a_message(&mut without_memory());
    });
}

/// "The parameters are passed on to the callback": the pointer that the program gave, behind which
/// it may have more than Vulkan's structure. (A Linux program gets it back on lavapipe, Intel and
/// NVIDIA: `names` in win32/vk_host/so/tests/programs.)
#[test]
fn a_message_of_the_programs_own_is_the_one_it_sent() {
    alone("a_message_of_the_programs_own_is_the_one_it_sent", || {
        sends_a_message(&mut with_heap());
    });
}
