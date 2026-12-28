//! Functions of the program called by a driver, which functions of this file stand for. Expected:
//! the specification, "Memory Allocation" and "Debugging" (what the functions get and return);
//! Microsoft's "x64 calling convention"; plans/VULKAN.md, step 4 on the direct run (threads of the
//! driver's own, and functions that don't return).
use crate::{abi::tests::called_in, win64};
use core::ffi::c_void;
use runtime::{Cont, ContFn, Context, RETURN_FROM_X86_ADDR32};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use vk_host::{SLOTS, cmd, vk::*};

const DEVICE: VkDevice = 0x40 as _;
const USER: u64 = 0x1_2345_6789;

struct Log;
impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        eprintln!("{} {}", r.level(), r.args());
    }
    fn flush(&self) {}
}

/// A test in a process of its own: the functions in the driver's place and what `host_addresses`
/// says are for the whole process, and some of these end it.
fn alone(name: &str, test: fn()) -> Output {
    const CHILD: &str = "VULKAN_1_CHILD";
    if std::env::var_os(CHILD).is_some() {
        winapi::trace::init("");
        log::set_logger(&Log).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
        crate::host_addresses();
        test();
        eprintln!("went on");
        std::process::exit(0);
    }
    Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("functions::tests::{name}"),
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap()
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn passes(name: &str, test: fn()) -> String {
    let o = alone(name, test);
    let said = said(&o);
    assert!(
        o.status.success() && said.contains("went on"),
        "{:?}: {said}",
        o.status
    );
    said
}

fn ends_the_run(name: &str, test: fn(), why: &str) {
    let o = alone(name, test);
    let said = said(&o);
    assert!(
        !o.status.success() && !said.contains("went on"),
        "{:?}: {said}",
        o.status
    );
    assert!(
        said.contains("THESEUS_FAIL") && said.contains(why),
        "{said}"
    );
}

/// The program's functions. Each notes its arguments.
static GOT: Mutex<Vec<Vec<u64>>> = Mutex::new(Vec::new());

fn got() -> Vec<Vec<u64>> {
    std::mem::take(&mut GOT.lock().unwrap())
}

fn note(ctx: &mut Context, n: u32) {
    let r = &ctx.cpu64.regs;
    let sp = r.rsp as u32;
    let mut args = vec![r.rcx, r.rdx, r.r8, r.r9];
    args.extend((4..n).map(|i| ctx.memory.read::<u64>(sp + 8 + 8 * i)));
    args.truncate(n as usize);
    GOT.lock().unwrap().push(args);
}

fn back(ctx: &mut Context, rax: u64) -> Cont {
    // What a function may change by the convention.
    let r = &mut ctx.cpu64.regs;
    (r.rcx, r.rdx, r.r8, r.r9) = (1, 2, 3, 4);
    r.rax = rax;
    let to = ctx.memory.read::<u64>(ctx.cpu64.regs.rsp as u32);
    ctx.cpu64.regs.rsp += 8;
    ctx.indirect32(to as u32)
}

fn four(ctx: &mut Context) -> Cont {
    note(ctx, 4);
    back(ctx, 0x7000)
}
fn five(ctx: &mut Context) -> Cont {
    note(ctx, 5);
    back(ctx, 0x7100)
}
fn two(ctx: &mut Context) -> Cont {
    note(ctx, 2);
    back(ctx, 0)
}
fn eight(ctx: &mut Context) -> Cont {
    note(ctx, 8);
    back(ctx, 0xffff_ffff_0000_0001)
}
/// It calls Vulkan itself.
fn nested(ctx: &mut Context) -> Cont {
    let sp = ctx.cpu64.regs.rsp;
    ctx.cpu64.regs.rsp = sp - 0x48;
    ctx.memory.write::<u64>(sp as u32 - 0x48, 0x4000);
    ctx.cpu64.regs.rcx = DEVICE as u64;
    win64::vkDeviceWaitIdle(ctx);
    assert_eq!(ctx.cpu64.regs.rsp, sp - 0x40);
    ctx.cpu64.regs.rsp = sp;
    four(ctx)
}
fn redirects(ctx: &mut Context) -> Cont {
    ctx.redirect = 0x5000;
    back(ctx, 0)
}
fn ends_its_thread(ctx: &mut Context) -> Cont {
    ctx.terminating = true;
    Cont(Context::return_from_x86, 0)
}
fn panics(_: &mut Context) -> Cont {
    std::panic::resume_unwind(Box::new(0))
}

fn never(_: &mut Context) -> Cont {
    unreachable!("the command's return address: no test runs the program")
}

static PROGRAM: [(u32, ContFn); 10] = [
    (0x4000, never),
    (0x5000, four),
    (0x5010, five),
    (0x5020, two),
    (0x5030, eight),
    (0x5040, nested),
    (0x5050, redirects),
    (0x5060, ends_its_thread),
    (0x5070, panics),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

fn at(n: usize) -> PFN_vkVoidFunction {
    // SAFETY: a number; nothing calls it as a function.
    unsafe { std::mem::transmute::<usize, PFN_vkVoidFunction>(n) }
}

fn callbacks(allocation: usize) -> VkAllocationCallbacks {
    VkAllocationCallbacks {
        pUserData: USER as usize as *mut c_void,
        pfnAllocation: at(allocation),
        pfnReallocation: at(0x5010),
        pfnFree: at(0x5020),
        pfnInternalAllocation: None,
        pfnInternalFree: at(0x5000),
    }
}

/// The driver: what a device made with an allocator keeps of it, as specified for its other
/// objects ("Memory Allocation", the parent's callbacks).
static KEPT: Mutex<Option<Allocator>> = Mutex::new(None);
#[derive(Clone, Copy)]
struct Allocator(VkAllocationCallbacks);
unsafe impl Send for Allocator {}

type Allocate = unsafe extern "system" fn(*mut c_void, usize, usize, i32) -> *mut c_void;
type Reallocate =
    unsafe extern "system" fn(*mut c_void, *mut c_void, usize, usize, i32) -> *mut c_void;
type Free = unsafe extern "system" fn(*mut c_void, *mut c_void);
type Internal = unsafe extern "system" fn(*mut c_void, usize, i32, i32);

fn kept() -> VkAllocationCallbacks {
    KEPT.lock().unwrap().unwrap().0
}

unsafe fn allocate(a: &VkAllocationCallbacks, size: usize) -> u64 {
    unsafe {
        let f = std::mem::transmute::<PFN_vkVoidFunction, Allocate>(a.pfnAllocation);
        f(a.pUserData, size, 16, VK_SYSTEM_ALLOCATION_SCOPE_OBJECT) as u64
    }
}

unsafe extern "system" fn create_buffer(
    _: VkDevice,
    _: *const VkBufferCreateInfo,
    a: *const VkAllocationCallbacks,
    _: *mut VkBuffer,
) -> VkResult {
    *KEPT.lock().unwrap() = Some(Allocator(unsafe { *a }));
    VK_SUCCESS
}

static WAITS: AtomicU32 = AtomicU32::new(0);
static ANSWER: AtomicU64 = AtomicU64::new(0);

/// A command that takes no allocator.
unsafe extern "system" fn wait(_: VkDevice) -> VkResult {
    // (Not in the program's function `nested`, which calls this again.)
    if WAITS.fetch_add(1, Relaxed) == 0 {
        let a = kept();
        ANSWER.store(unsafe { allocate(&a, 100) }, Relaxed);
        ANSWER.store(unsafe { allocate(&a, 101) }, Relaxed);
    }
    VK_SUCCESS
}

fn install(cmd: vk_host::Cmd, f: *mut ()) {
    SLOTS[cmd.index()].store(f, Relaxed);
}

/// The program creates a buffer with these functions, and its structure is gone afterwards.
fn create(ctx: &mut Context, a: VkAllocationCallbacks) {
    install(cmd::vkCreateBuffer, create_buffer as *mut ());
    install(cmd::vkDeviceWaitIdle, wait as *mut ());
    let mut a = Box::new(a);
    let r = &mut ctx.cpu64.regs;
    r.rcx = DEVICE as u64;
    r.r8 = &raw const *a as u64;
    let sp = r.rsp;
    win64::vkCreateBuffer(ctx);
    assert_eq!(ctx.cpu64.regs.rax, 0);
    ctx.cpu64.regs.rsp = sp;
    a.pUserData = 0xbad as *mut c_void;
    a.pfnAllocation = at(0x4000);
}

fn wait_idle(ctx: &mut Context) {
    let sp = ctx.cpu64.regs.rsp;
    ctx.cpu64.regs.rcx = DEVICE as u64;
    win64::vkDeviceWaitIdle(ctx);
    // The command's own result, and the stack as it was.
    assert_eq!((ctx.cpu64.regs.rax, ctx.cpu64.regs.rsp), (0, sp + 8));
    ctx.cpu64.regs.rsp = sp;
}

/// The driver calls the functions in a later command, one without an allocator, on the thread and
/// with the registers and stack of that one.
#[test]
fn a_later_command_calls_the_allocator() {
    passes("a_later_command_calls_the_allocator", || {
        // (Its context is gone by the time of the later command.)
        create(&mut called_in(&PROGRAM), callbacks(0x5000));
        let mut ctx = called_in(&PROGRAM);
        std::thread::scope(|s| {
            s.spawn(|| wait_idle(&mut ctx));
        });
        assert_eq!(ANSWER.load(Relaxed), 0x7000);
        let object = VK_SYSTEM_ALLOCATION_SCOPE_OBJECT as u64;
        assert_eq!(got(), [[USER, 100, 16, object], [USER, 101, 16, object]]);
    });
}

/// After a command that a function of the program's calls, the outer command's context is there
/// again; after the outermost there is none.
#[test]
fn a_command_inside_a_function() {
    passes("a_command_inside_a_function", || {
        let mut ctx = called_in(&PROGRAM);
        create(&mut ctx, callbacks(0x5040));
        wait_idle(&mut ctx);
        assert_eq!(WAITS.load(Relaxed), 3);
        assert_eq!(got().len(), 2);
        assert!(super::CALLING.get().is_null());
    });
}

/// Every function of VkAllocationCallbacks: "Memory Allocation".
#[test]
fn what_an_allocators_functions_get() {
    unsafe extern "system" fn destroy(_: VkDevice, _: VkBuffer, a: *const VkAllocationCallbacks) {
        unsafe {
            let a = &*a;
            // The program gave none.
            assert!(a.pfnInternalAllocation.is_none());
            let f = std::mem::transmute::<PFN_vkVoidFunction, Reallocate>(a.pfnReallocation);
            let p = f(a.pUserData, 0x7f00_0000_0010u64 as _, 1 << 33, 64, 3);
            assert_eq!(p as u64, 0x7100);
            let f = std::mem::transmute::<PFN_vkVoidFunction, Internal>(a.pfnInternalFree);
            f(a.pUserData, 4096, 0, 4);
            let f = std::mem::transmute::<PFN_vkVoidFunction, Free>(a.pfnFree);
            f(a.pUserData, p);
        }
    }
    passes("what_an_allocators_functions_get", || {
        install(cmd::vkDestroyBuffer, destroy as *mut ());
        let mut ctx = called_in(&PROGRAM);
        let a = callbacks(0x5000);
        ctx.cpu64.regs.r8 = &raw const a as u64;
        win64::vkDestroyBuffer(&mut ctx);
        let want: [&[u64]; 3] = [
            &[USER, 0x7f00_0000_0010, 1 << 33, 64, 3],
            &[USER, 4096, 0, 4],
            &[USER, 0x7100],
        ];
        assert_eq!(got(), want);
    });
}

/// Two threads of the program in commands at the same time, each with its own stack.
#[test]
fn each_thread_has_its_own_context() {
    unsafe extern "system" fn destroy(d: VkDevice, _: VkBuffer, a: *const VkAllocationCallbacks) {
        static BOTH: std::sync::Barrier = std::sync::Barrier::new(2);
        BOTH.wait();
        for _ in 0..1000 {
            unsafe { allocate(&*a, d as usize) };
        }
    }
    fn stack(ctx: &mut Context) -> Cont {
        assert_eq!(
            ctx.cpu64.regs.rbx, ctx.cpu64.regs.rdx,
            "another thread's registers"
        );
        back(ctx, 0)
    }
    static BLOCKS: [(u32, ContFn); 3] = [
        (0x4000, never),
        (0x5000, stack),
        (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
    ];
    passes("each_thread_has_its_own_context", || {
        install(cmd::vkDestroyBuffer, destroy as *mut ());
        std::thread::scope(|s| {
            for n in [0x40, 0x80] {
                s.spawn(move || {
                    let mut ctx = called_in(&BLOCKS);
                    let a = callbacks(0x5000);
                    ctx.cpu64.regs.rbx = n;
                    ctx.cpu64.regs.rcx = n;
                    ctx.cpu64.regs.r8 = &raw const a as u64;
                    win64::vkDestroyBuffer(&mut ctx);
                });
            }
        });
    });
}

unsafe extern "system" fn wait_on_a_thread(_: VkDevice) -> VkResult {
    let a = Allocator(kept());
    let driver = std::thread::spawn(move || {
        let a = a;
        unsafe { allocate(&a.0, 100) };
    });
    let _ = driver.join();
    VK_SUCCESS
}

#[test]
fn an_allocation_on_the_drivers_thread_ends_the_run() {
    ends_the_run(
        "an_allocation_on_the_drivers_thread_ends_the_run",
        || {
            let mut ctx = called_in(&PROGRAM);
            create(&mut ctx, callbacks(0x5000));
            install(cmd::vkDeviceWaitIdle, wait_on_a_thread as *mut ());
            wait_idle(&mut ctx);
        },
        "a thread of the driver's own calls the program's pfnAllocation",
    );
}

fn in_an_allocation(function: usize) {
    let mut ctx = called_in(&PROGRAM);
    create(&mut ctx, callbacks(function));
    wait_idle(&mut ctx);
}

#[test]
fn a_jump_out_of_a_function_ends_the_run() {
    let test = || in_an_allocation(0x5050);
    let why = "pfnAllocation, called by the driver, left it by a jump";
    ends_the_run("a_jump_out_of_a_function_ends_the_run", test, why);
}

#[test]
fn the_end_of_the_thread_in_a_function_ends_the_run() {
    let test = || in_an_allocation(0x5060);
    let why = "pfnAllocation, called by the driver, left it by a jump or the end of its thread";
    ends_the_run(
        "the_end_of_the_thread_in_a_function_ends_the_run",
        test,
        why,
    );
}

#[test]
fn an_unwinding_function_ends_the_run() {
    let test = || in_an_allocation(0x5070);
    let why = "pfnAllocation, called by the driver, didn't return";
    ends_the_run("an_unwinding_function_ends_the_run", test, why);
}

type Messenger = unsafe extern "system" fn(
    u32,
    u32,
    *const VkDebugUtilsMessengerCallbackDataEXT,
    *mut c_void,
) -> VkBool32;

/// The message the driver sends: once on the program's thread, once on one of its own.
unsafe extern "system" fn create_messenger(
    _: VkInstance,
    info: *const VkDebugUtilsMessengerCreateInfoEXT,
    _: *const VkAllocationCallbacks,
    _: *mut VkDebugUtilsMessengerEXT,
) -> VkResult {
    // SAFETY: a structure of numbers and pointers.
    let mut data: VkDebugUtilsMessengerCallbackDataEXT = unsafe { std::mem::zeroed() };
    data.pMessage = c"from the driver".as_ptr();
    unsafe {
        let f = std::mem::transmute::<PFN_vkVoidFunction, Messenger>((*info).pfnUserCallback);
        let user = (*info).pUserData as usize;
        ANSWER.store(f(0x1000, 1, &data, user as _).into(), Relaxed);
        let data = &raw const data as usize;
        let own = std::thread::spawn(move || f(0x100, 2, data as _, user as _));
        assert_eq!(own.join().unwrap(), VK_FALSE);
    }
    VK_SUCCESS
}

#[test]
fn messages_come_on_the_programs_threads_only() {
    let log = passes("messages_come_on_the_programs_threads_only", || {
        install(
            cmd::vkCreateDebugUtilsMessengerEXT,
            create_messenger as *mut (),
        );
        let mut ctx = called_in(&PROGRAM);
        // SAFETY: a structure of numbers and pointers.
        let mut info: VkDebugUtilsMessengerCreateInfoEXT = unsafe { std::mem::zeroed() };
        info.pfnUserCallback = at(0x5000);
        info.pUserData = USER as usize as *mut c_void;
        ctx.cpu64.regs.rcx = 0x40;
        ctx.cpu64.regs.rdx = &raw const info as u64;
        ctx.cpu64.regs.r8 = 0;
        win64::vkCreateDebugUtilsMessengerEXT(&mut ctx);
        assert_eq!(ctx.cpu64.regs.rax, 0);
        let got = got();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0][0], got[0][1], got[0][3]), (0x1000, 1, USER));
        assert_ne!(got[0][2], 0);
        assert_eq!(ANSWER.load(Relaxed), 0x7000);
        // The program's own structure isn't written to.
        assert_eq!(info.pfnUserCallback.map(|f| f as usize), Some(0x5000));
    });
    let line = "a thread of the driver's own calls the program's debug messenger";
    assert_eq!(log.matches(line).count(), 1, "{log}");
    assert!(log.contains("left out: from the driver"), "{log}");
}

/// VkDebugReportCallbackEXT's eight arguments, and its result, a VkBool32.
#[test]
fn a_debug_report() {
    type Report = unsafe extern "system" fn(
        u32,
        i32,
        u64,
        usize,
        i32,
        *const i8,
        *const i8,
        *mut c_void,
    ) -> VkBool32;
    unsafe extern "system" fn create(
        _: VkInstance,
        info: *const VkDebugReportCallbackCreateInfoEXT,
        _: *const VkAllocationCallbacks,
        _: *mut VkDebugReportCallbackEXT,
    ) -> VkResult {
        unsafe {
            let f = std::mem::transmute::<PFN_vkVoidFunction, Report>((*info).pfnCallback);
            let (layer, message) = (0x7f00_0000_0100u64 as _, 0x7f00_0000_0200u64 as _);
            let user = (*info).pUserData;
            let r = f(8, 9, 0x123_4567_89ab, 1 << 32, -5, layer, message, user);
            assert_eq!(r, VK_TRUE);
        }
        VK_SUCCESS
    }
    passes("a_debug_report", || {
        install(cmd::vkCreateDebugReportCallbackEXT, create as *mut ());
        let mut ctx = called_in(&PROGRAM);
        // SAFETY: a structure of numbers and pointers.
        let mut info: VkDebugReportCallbackCreateInfoEXT = unsafe { std::mem::zeroed() };
        info.pfnCallback = at(0x5030);
        info.pUserData = USER as usize as *mut c_void;
        ctx.cpu64.regs.rdx = &raw const info as u64;
        ctx.cpu64.regs.r8 = 0;
        win64::vkCreateDebugReportCallbackEXT(&mut ctx);
        let mut got = got();
        assert_eq!(got.len(), 1);
        // The upper half of an INT32's slot means nothing.
        got[0][4] &= 0xffff_ffff;
        let (layer, message) = (0x7f00_0000_0100, 0x7f00_0000_0200);
        let code = 0xffff_fffb;
        assert_eq!(
            got[0],
            [8, 9, 0x123_4567_89ab, 1 << 32, code, layer, message, USER]
        );
    });
}

/// A function's address is below 4 GiB on the direct run; another one is refused, not cut.
#[test]
fn no_function_of_the_programs() {
    let log = passes("no_function_of_the_programs", || {
        install(cmd::vkCreateBuffer, create_buffer as *mut ());
        let mut ctx = called_in(&PROGRAM);
        let a = callbacks(0x1_0000_5000);
        ctx.cpu64.regs.r8 = &raw const a as u64;
        win64::vkCreateBuffer(&mut ctx);
        let result = ctx.cpu64.regs.rax as u32 as i32;
        assert_eq!(result, VK_ERROR_FEATURE_NOT_PRESENT);
        assert!(KEPT.lock().unwrap().is_none());
    });
    assert!(
        log.contains("0x100005000 is no function of the program's"),
        "{log}"
    );
}
