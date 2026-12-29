//! Second review of lane/vulkan-calls (deusex-web issue 3490): the arguments of a call that `note`
//! looks at besides the registers. Memory mapped by Vulkan, from a function in the driver's place.
use super::*;
use runtime::{CPU, CodeMap, Memory};
use std::process::{Command, Output};
use vk_host::{SLOTS, cmd, vk::*};
use winapi::vulkan_1::win64;

const SP: u32 = 0x8000;
const RET: u32 = 0x4000;
const AT: u64 = 0x7f12_3456_0000;
const CHILD: &str = "VK1_REVIEW2";

fn back(_: &mut Context) -> runtime::Cont {
    unreachable!("no test runs the program")
}

fn program() -> Context {
    static BLOCKS: [(u32, runtime::ContFn); 1] = [(RET, back)];
    let mut memory = Memory::leak_new(0x1_0000);
    memory.null_page = false;
    let blocks = CodeMap::made(&BLOCKS);
    let mut ctx = Context::new(CPU::default(), 0, 1, memory, blocks, CodeMap::EMPTY);
    ctx.cpu.long_mode = true;
    ctx.cpu64.regs.rsp = u64::from(SP);
    ctx.memory.write::<u64>(SP, u64::from(RET));
    ctx
}

unsafe extern "system" fn allocate(
    _: VkDevice,
    _: *const VkMemoryAllocateInfo,
    _: *const VkAllocationCallbacks,
    out: *mut VkDeviceMemory,
) -> VkResult {
    unsafe { *out = 7 as VkDeviceMemory };
    VK_SUCCESS
}

unsafe extern "system" fn map(
    _: VkDevice,
    _: VkDeviceMemory,
    _: VkDeviceSize,
    _: VkDeviceSize,
    _: VkMemoryMapFlags,
    out: *mut *mut core::ffi::c_void,
) -> VkResult {
    unsafe { *out = AT as usize as *mut _ };
    VK_SUCCESS
}

/// The program maps 0x1000 bytes at AT.
fn mapped(ctx: &mut Context) {
    winapi::vulkan_1::host_addresses();
    SLOTS[cmd::vkAllocateMemory.index()].store(allocate as *mut (), Ordering::Relaxed);
    SLOTS[cmd::vkMapMemory.index()].store(map as *mut (), Ordering::Relaxed);
    let (mut memory, mut at) = (0u64, 0u64);
    // VkMemoryAllocateInfo: sType, pNext, allocationSize, memoryTypeIndex.
    let info = [5u64, 0, 0x1000, 0];
    let r = &mut ctx.cpu64.regs;
    (r.rcx, r.rdx, r.r8, r.r9) = (0x40, info.as_ptr() as u64, 0, &raw mut memory as u64);
    win64::vkAllocateMemory(ctx);
    let r = &mut ctx.cpu64.regs;
    (r.rsp, r.rcx, r.rdx, r.r8, r.r9) = (u64::from(SP), 0x40, memory, 0, 0x1000);
    ctx.memory.write::<u64>(SP + 40, 0);
    ctx.memory.write::<u64>(SP + 48, &raw mut at as u64);
    win64::vkMapMemory(ctx);
    ctx.cpu64.regs.rsp = u64::from(SP);
    assert_eq!(at, AT);
}

/// The program calls `api`: `set` puts its arguments there.
fn call(test: &str, api: &str, set: fn(&mut Context)) -> Output {
    if std::env::var_os(CHILD).is_some() {
        winapi::trace::init("");
        let mut ctx = program();
        mapped(&mut ctx);
        let r = &mut ctx.cpu64.regs;
        (r.rcx, r.rdx, r.r8, r.r9) = (0x9000, 0x9100, 16, 0);
        for i in 0..8 {
            ctx.memory.write::<u64>(SP + 8 + 8 * i, 0);
        }
        set(&mut ctx);
        let call = calls().iter().find(|c| c.name == api).expect("a builtin");
        note(&ctx, call);
        eprintln!("went on");
        std::process::exit(0);
    }
    Command::new(std::env::current_exe().expect("the test's own program"))
        .args([
            &format!("calls64::tests_review2::{test}"),
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .expect("runs")
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// WideCharToMultiByte's lpMultiByteStr, the fifth argument, in mapped memory. Microsoft, "x64
/// calling convention": the fifth is on the stack, above the return address and the 32 bytes of
/// shadow space.
#[test]
fn an_argument_on_the_stack_ends_the_run() {
    let o = call(
        "an_argument_on_the_stack_ends_the_run",
        "kernel32::WideCharToMultiByte",
        |ctx| ctx.memory.write::<u64>(SP + 40, AT + 8),
    );
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(said(&o).contains("argument 5 is memory mapped"), "{o:?}");
}

/// What lies there beyond the arguments isn't one: GetTickCount has none, and WriteFile five.
#[test]
fn what_is_no_argument_does_not_end_the_run() {
    let test = "what_is_no_argument_does_not_end_the_run";
    let o = call(test, "kernel32::WriteFile", |ctx| {
        ctx.memory.write::<u64>(SP + 48, AT);
        ctx.memory.write::<u64>(SP + 32, AT);
    });
    assert!(o.status.success() && said(&o).contains("went on"), "{o:?}");
}

/// plans/VULKAN.md, limits: printf's family "get a line only, for the first four arguments".
#[test]
fn printf_gets_a_line_and_goes_on() {
    let o = call("printf_gets_a_line_and_goes_on", "msvcrt::printf", |ctx| {
        ctx.cpu64.regs.rdx = AT
    });
    assert!(o.status.success(), "{o:?}");
    let line = "msvcrt::printf: argument 2 is memory mapped by Vulkan";
    assert!(said(&o).contains(line), "{o:?}");
}

/// glUniform4f(GLint, GLfloat, GLfloat, GLfloat, GLfloat): "x64 calling convention", the fifth
/// argument on the stack, a float there too. win32/derive: a float isn't in the mask.
#[test]
fn a_float_on_the_stack_is_not_cut() {
    let call = calls()
        .iter()
        .find(|c| c.name == "opengl32_core::glUniform4f");
    assert_eq!(call.expect("a builtin").cut, 0b1);
}
