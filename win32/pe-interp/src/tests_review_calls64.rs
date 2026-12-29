//! Review of ab492846c (deusex-web issue 3490): the end of the run when one of our functions gets
//! memory that Vulkan mapped (issue 3571), on functions of this file in the driver's place.
use super::*;
use runtime::{CPU, CodeMap, Memory};
use std::process::{Command, Output};
use winapi::vulkan_1::win64;

const SP: u32 = 0x8000;
const RET: u32 = 0x4000;
const SIZE: u64 = 0x1000;
const CHILD: &str = "VK1_REVIEW_CALL";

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

mod driver {
    use vk_host::{SLOTS, cmd, vk::*};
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
        unsafe { *out = 0x7f12_3456_0000usize as *mut _ };
        VK_SUCCESS
    }
    pub fn install() {
        use std::sync::atomic::Ordering::Relaxed;
        SLOTS[cmd::vkAllocateMemory.index()].store(allocate as *mut (), Relaxed);
        SLOTS[cmd::vkMapMemory.index()].store(map as *mut (), Relaxed);
    }
}

/// The program maps SIZE bytes: their address.
fn mapped(ctx: &mut Context) -> u64 {
    winapi::vulkan_1::host_addresses();
    driver::install();
    let (mut memory, mut at) = (0u64, 0u64);
    // VkMemoryAllocateInfo: sType, pNext, allocationSize, memoryTypeIndex.
    let info = [5u64, 0, SIZE, 0];
    ctx.cpu64.regs.rcx = 0x40;
    ctx.cpu64.regs.rdx = info.as_ptr() as u64;
    ctx.cpu64.regs.r8 = 0;
    ctx.cpu64.regs.r9 = &raw mut memory as u64;
    win64::vkAllocateMemory(ctx);
    ctx.cpu64.regs.rsp = u64::from(SP);
    ctx.cpu64.regs.rcx = 0x40;
    ctx.cpu64.regs.rdx = memory;
    ctx.cpu64.regs.r8 = 0;
    ctx.cpu64.regs.r9 = SIZE;
    ctx.memory.write::<u64>(SP + 40, 0);
    ctx.memory.write::<u64>(SP + 48, &raw mut at as u64);
    win64::vkMapMemory(ctx);
    ctx.cpu64.regs.rsp = u64::from(SP);
    assert_eq!(at, 0x7f12_3456_0000);
    at
}

/// The program calls `api` with argument `n` (from 0) in the middle of mapped memory: how the run
/// ends, in a process of its own.
fn call(test: &str, api: &str, n: usize) -> Output {
    if let Ok(what) = std::env::var(CHILD) {
        let (api, n) = what.split_once(' ').expect("two words");
        winapi::trace::init("");
        let mut ctx = program();
        let at = mapped(&mut ctx) + SIZE / 2;
        let r = &mut ctx.cpu64.regs;
        (r.rcx, r.rdx, r.r8, r.r9) = (0x9000, 0x9100, 16, 0);
        match n {
            "0" => r.rcx = at,
            "1" => r.rdx = at,
            _ => r.r8 = at,
        }
        let call = calls().iter().find(|c| c.name == api).expect("a builtin");
        note(&ctx, call);
        eprintln!("went on");
        std::process::exit(0);
    }
    Command::new(std::env::current_exe().expect("the test's own program"))
        .args([
            &format!("calls64::tests_review::{test}"),
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, format!("{api} {n}"))
        .output()
        .expect("runs")
}

fn stopped(o: &Output) -> bool {
    o.status.code() == Some(2)
        && String::from_utf8_lossy(&o.stderr).contains("memory mapped by Vulkan")
}

/// plans/VULKAN.md, "Step 4 before CORE.md Step 3", limits: "a driver pointer given to one of OUR
/// functions (`WriteFile` or `memcpy` out of mapped memory) is cut to 32 bits today and the run
/// goes on"; with the report of mapped ranges, the run ends when an argument lies in one.
#[test]
fn write_file_out_of_mapped_memory_ends_the_run() {
    let o = call(
        "write_file_out_of_mapped_memory_ends_the_run",
        "kernel32::WriteFile",
        1,
    );
    assert!(stopped(&o), "{o:?}");
}

/// As above, `memcpy`: how a program fills a staging buffer. Its arguments are pointers in rcx and
/// rdx (Microsoft, "x64 calling convention"), cdecl or not: there is one convention.
#[test]
fn memcpy_into_mapped_memory_ends_the_run() {
    let o = call(
        "memcpy_into_mapped_memory_ends_the_run",
        "msvcrt::memcpy",
        0,
    );
    assert!(stopped(&o), "{o:?}");
}

#[test]
fn memcpy_out_of_mapped_memory_ends_the_run() {
    let o = call(
        "memcpy_out_of_mapped_memory_ends_the_run",
        "msvcrt::memcpy",
        1,
    );
    assert!(stopped(&o), "{o:?}");
}

/// SetWindowLongPtrW's dwNewLong is a LONG_PTR, kept whole for 64-bit programs (8 of the 16 bytes
/// it would pop): nothing is cut and nothing read through it, so the run goes on.
#[test]
fn a_value_that_is_kept_whole_does_not_end_the_run() {
    let name = "user32::SetWindowLongPtrW";
    let pops = winapi::EXPORT_POPS.iter().find(|(n, _)| *n == name);
    assert_eq!(pops.map(|p| p.1), Some(16), "not kept whole");
    let o = call("a_value_that_is_kept_whole_does_not_end_the_run", name, 2);
    assert!(o.status.success(), "{o:?}");
}
