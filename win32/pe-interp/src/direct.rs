//! 64-bit programs on the processor itself (Linux x86-64 only): one engine behind
//! `runtime::interp_api::Engine64`, temporary until 64-bit code is translated and interpreted in
//! full (deusex-web plans/NATIVE64.md, section 2). Everything it doesn't do ends the run with a
//! line naming it.
//!
//! The program's memory is mapped twice: at its own addresses, for the program, and at a high
//! address, for our functions (runtime memory.rs). `enter` loads the program's registers from an
//! `Area` on the host stack and jumps; each builtin's address, and the address callbacks return
//! to, holds a stub that stores them back and returns to `run` with the address. Nothing of the
//! program stays on the host stack, and call_x64's nesting is all that callbacks need.

use std::arch::{asm, global_asm};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use runtime::{Context, Memory};

/// The program's registers and the host's, between `enter` and a stub. Offsets are in the
/// assembly below.
#[repr(C, align(16))]
struct Area {
    /// rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8..r15.
    gpr: [u64; 16],
    xmm: [u128; 16],
    host_rsp: u64,
    target: u64,
    left: u64,
    mxcsr: u32,
    host_mxcsr: u32,
    fpu_control: u16,
}

const _: () = {
    assert!(std::mem::offset_of!(Area, xmm) == 128);
    assert!(std::mem::offset_of!(Area, host_rsp) == 384);
    assert!(std::mem::offset_of!(Area, target) == 392);
    assert!(std::mem::offset_of!(Area, left) == 400);
    assert!(std::mem::offset_of!(Area, mxcsr) == 408);
    assert!(std::mem::offset_of!(Area, host_mxcsr) == 412);
    assert!(std::mem::offset_of!(Area, fpu_control) == 416);
};

// `direct64_leave` is reached from a stub, with the stub's address in r11. r10 and r11 are the
// two registers a function may change that carry neither arguments nor results, at a call and
// at a return alike, so losing them there is within the convention. gs:[0x1f00] is in the
// TEB64's second page, which nothing of the program's or ours uses.
global_asm!(
    r#"
    .globl theseus_direct64_enter
    .hidden theseus_direct64_enter
    theseus_direct64_enter:
        push rbx
        push rbp
        push r12
        push r13
        push r14
        push r15
        mov [rdi+384], rsp
        stmxcsr [rdi+412]
        mov gs:[0x1f00], rdi
        ldmxcsr [rdi+408]
        fldcw [rdi+416]
        mov r11, rdi
        movaps xmm0, [r11+128]
        movaps xmm1, [r11+144]
        movaps xmm2, [r11+160]
        movaps xmm3, [r11+176]
        movaps xmm4, [r11+192]
        movaps xmm5, [r11+208]
        movaps xmm6, [r11+224]
        movaps xmm7, [r11+240]
        movaps xmm8, [r11+256]
        movaps xmm9, [r11+272]
        movaps xmm10, [r11+288]
        movaps xmm11, [r11+304]
        movaps xmm12, [r11+320]
        movaps xmm13, [r11+336]
        movaps xmm14, [r11+352]
        movaps xmm15, [r11+368]
        mov rax, [r11]
        mov rcx, [r11+8]
        mov rdx, [r11+16]
        mov rbx, [r11+24]
        mov rsp, [r11+32]
        mov rbp, [r11+40]
        mov rsi, [r11+48]
        mov rdi, [r11+56]
        mov r8, [r11+64]
        mov r9, [r11+72]
        mov r10, [r11+80]
        mov r12, [r11+96]
        mov r13, [r11+104]
        mov r14, [r11+112]
        mov r15, [r11+120]
        jmp qword ptr [r11+392]

    .globl theseus_direct64_leave
    .hidden theseus_direct64_leave
    theseus_direct64_leave:
        mov r10, gs:[0x1f00]
        mov [r10+400], r11
        mov [r10], rax
        mov [r10+8], rcx
        mov [r10+16], rdx
        mov [r10+24], rbx
        mov [r10+32], rsp
        mov [r10+40], rbp
        mov [r10+48], rsi
        mov [r10+56], rdi
        mov [r10+64], r8
        mov [r10+72], r9
        mov [r10+96], r12
        mov [r10+104], r13
        mov [r10+112], r14
        mov [r10+120], r15
        movaps [r10+128], xmm0
        movaps [r10+144], xmm1
        movaps [r10+160], xmm2
        movaps [r10+176], xmm3
        movaps [r10+192], xmm4
        movaps [r10+208], xmm5
        movaps [r10+224], xmm6
        movaps [r10+240], xmm7
        movaps [r10+256], xmm8
        movaps [r10+272], xmm9
        movaps [r10+288], xmm10
        movaps [r10+304], xmm11
        movaps [r10+320], xmm12
        movaps [r10+336], xmm13
        movaps [r10+352], xmm14
        movaps [r10+368], xmm15
        stmxcsr [r10+408]
        fnstcw [r10+416]
        fninit
        ldmxcsr [r10+412]
        cld
        mov rsp, [r10+384]
        pop r15
        pop r14
        pop r13
        pop r12
        pop rbp
        pop rbx
        ret
    "#
);

unsafe extern "C" {
    fn theseus_direct64_enter(area: *mut Area);
    fn theseus_direct64_leave();
}

/// Where our functions see the program's address 0.
static ALIAS: AtomicUsize = AtomicUsize::new(0);
/// Every address the program may leave at (`install`).
static STUBS: OnceLock<Vec<u32>> = OnceLock::new();

/// A page of ours for the jump every stub shares, out of reach of the stubs' own.
const LEAVE_PAGE: u32 = 0xfae0_0000;
const STUB_SIZE: usize = 16;
const FOUR_GIB: usize = 1 << 32;

fn stop(why: &str) -> ! {
    eprintln!("pe-interp: a 64-bit program can't run here: {why}");
    std::process::exit(2);
}

/// Take 64-bit code: `stubs` are the addresses that are ours (the builtins' and the missing
/// imports'). Before winapi::program::run.
pub fn install(stubs: Vec<u32>) {
    // Linux: arch/x86/include/uapi/asm/hwcap2.h HWCAP2_FSGSBASE.
    const HWCAP2_FSGSBASE: u64 = 1 << 1;
    // Safety: no preconditions.
    if unsafe { libc::getauxval(libc::AT_HWCAP2) } & HWCAP2_FSGSBASE == 0 {
        stop("this kernel or processor has no wrgsbase");
    }
    let _ = STUBS.set(stubs);
    let ok = runtime::interp_api::set_engine64(runtime::interp_api::Engine64 {
        run,
        code: code_added,
    });
    if !ok || !winapi::program::set_memory_hooks(allocate, guarded) {
        stop("another engine is installed");
    }
    winapi::vulkan_1::host_addresses();
}

/// The guest memory at the program's own addresses and at a high alias, ours.
fn allocate(size: usize) -> Memory<'static> {
    match Memory::try_leak_new_zero_base(size) {
        Ok(mut m) => {
            // Our functions go through the alias (memory.rs), whose first 64 KiB
            // `close_low_memory` closes: a small bad pointer faults there as it does in the
            // program.
            m.disable_zero_base();
            m
        }
        Err(e) => stop(&format!("its memory can't be at its own addresses: {e}")),
    }
}

fn protect(at: usize, len: usize, prot: i32) {
    // Safety: whole pages of the program's memory, or of its alias.
    if unsafe { libc::mprotect(at as *mut libc::c_void, len, prot) } != 0 {
        stop(&format!(
            "mprotect({at:#x}, {len:#x}): {}",
            std::io::Error::last_os_error()
        ));
    }
}

/// After winapi's guard: close what isn't the program's, put the stubs in place, and report
/// faults.
fn guarded(memory: &Memory) {
    let size = memory.bytes.len().next_multiple_of(0x1000);
    protect(
        size,
        FOUR_GIB + runtime::NATIVE_GUARD - size,
        libc::PROT_NONE,
    );
    close_low_memory(memory);

    let leave = theseus_direct64_leave as *const () as u64;
    let mut jump = vec![0xff, 0x25, 0, 0, 0, 0]; // jmp [rip+0]
    jump.extend_from_slice(&leave.to_le_bytes());
    let mut code = vec![(LEAVE_PAGE, jump)];
    let marker = runtime::RETURN_FROM_X86_ADDR32;
    let stubs = STUBS.get().map_or(&[][..], Vec::as_slice);
    code.extend(stubs.iter().map(|&at| (at, stub(at, at))));
    // The return address is two bytes from the end of the space: a short jump back to its stub.
    let far = marker - 0x5e;
    code.push((far, stub(far, marker)));
    code.push((
        marker,
        vec![0xeb, far.wrapping_sub(marker.wrapping_add(2)) as u8],
    ));
    put_code(&code);
    report_faults();
}

/// The same of the interpreter's runs, whose own accesses are checked before they are made: a
/// small bad pointer a program gives one of our functions ends the run there too.
pub fn guard_interpreted() {
    if !winapi::program::set_memory_hooks(Memory::leak_new, guarded_interpreted) {
        stop("another engine is installed");
    }
}

fn guarded_interpreted(memory: &Memory) {
    close_low_memory(memory);
    report_faults();
}

/// Close the program's first 64 KiB to our functions.
fn close_low_memory(memory: &Memory) {
    let base = memory.as_ptr() as usize;
    ALIAS.store(base, Ordering::Relaxed);
    // `leak_new`'s memory starts 16 bytes into a page, the rest of which is its reserve: that
    // page is closed too, and the last one isn't, which has the first bytes above 64 KiB.
    let end = (base + runtime::ZERO_BASE_MIN) & !0xfff;
    let start = base & !0xfff;
    protect(start, end - start, libc::PROT_NONE);
}

fn report_faults() {
    for sig in [
        libc::SIGSEGV,
        libc::SIGBUS,
        libc::SIGILL,
        libc::SIGFPE,
        libc::SIGTRAP,
    ] {
        // Safety: a handler with this signature; OLD is written before the handler can run.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(sig, std::ptr::null(), &mut old);
            (*(&raw mut OLD))[sig as usize] = Some(old);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

/// `mov r11d, address; jmp LEAVE_PAGE`, at `at`.
fn stub(at: u32, address: u32) -> Vec<u8> {
    let mut v = vec![0x41, 0xbb];
    v.extend_from_slice(&address.to_le_bytes());
    v.push(0xe9);
    v.extend_from_slice(&LEAVE_PAGE.wrapping_sub(at.wrapping_add(11)).to_le_bytes());
    debug_assert!(v.len() <= STUB_SIZE);
    v
}

/// Write `code` at its low addresses, in pages of their own filled with int3.
fn put_code(code: &[(u32, Vec<u8>)]) {
    let mut pages: Vec<usize> = code
        .iter()
        .flat_map(|(at, b)| {
            let (lo, hi) = (*at as usize, *at as usize + b.len() - 1);
            [lo >> 12, hi >> 12]
        })
        .collect();
    pages.sort_unstable();
    pages.dedup();
    for run in pages.chunk_by(|a, b| a + 1 == *b) {
        let (at, len) = (run[0] << 12, run.len() << 12);
        // Safety: these pages are above the program's memory, in the range `guarded` closed,
        // which only the program's side of the mapping has: nothing else is there.
        unsafe {
            let p = libc::mmap(
                at as *mut libc::c_void,
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                -1,
                0,
            );
            if p as usize != at {
                stop(&format!("no room for its entry points at {at:#x}"));
            }
            std::ptr::write_bytes(p.cast::<u8>(), 0xcc, len);
        }
    }
    for (at, b) in code {
        // Safety: in the pages mapped above.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), *at as usize as *mut u8, b.len()) };
    }
    for run in pages.chunk_by(|a, b| a + 1 == *b) {
        protect(
            run[0] << 12,
            run.len() << 12,
            libc::PROT_READ | libc::PROT_EXEC,
        );
    }
}

/// Engine64::code: these pages of the program are executable from now on (and stay so).
fn code_added(lo: u32, hi: u32) {
    let (lo, hi) = (lo as usize & !0xfff, (hi as usize).next_multiple_of(0x1000));
    protect(
        lo,
        hi - lo,
        libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
    );
}

/// Engine64::run: the program from `pc`, its calls of our functions included, until the
/// callback (or thread) it is in returns or something redirects it.
fn run(ctx: &mut Context, mut pc: u32) -> u32 {
    if !winapi::gil::parallel() {
        panic!("a 64-bit program runs with THESEUS_THREADS=parallel only (no turns, no replay)");
    }
    if ctx.depth >= runtime::interrupt::max_depth() {
        return pc;
    }
    ctx.depth += 1;
    let mut area = Area {
        gpr: [0; 16],
        xmm: [0; 16],
        host_rsp: 0,
        target: 0,
        left: 0,
        mxcsr: 0,
        host_mxcsr: 0,
        fpu_control: 0,
    };
    loop {
        load(&mut area, ctx, pc);
        // Safety: `area` is what `enter` and the stubs read and write; the program's own memory
        // accesses are the program's.
        unsafe {
            asm!("wrgsbase {}", in(reg) ctx.cpu64.regs.gs_base, options(nostack, preserves_flags));
            theseus_direct64_enter(&mut area);
        }
        store(&area, ctx);
        let at = area.left as u32;
        // Returned from the callback, or left it (longjmp): call_x64's to handle.
        if at == runtime::RETURN_FROM_X86_ADDR32 || ctx.left_callback64() {
            pc = at;
            break;
        }
        // Our functions take the lower half of rsp, which would be another place.
        let rsp = area.gpr[4];
        if rsp >> 32 != 0 {
            panic!(
                "{} called with rsp = {rsp:#x}: no stack there",
                crate::calls64::name_at(at)
            );
        }
        pc = crate::calls64::builtin(ctx, at);
        if ctx.unwinding
            || ctx.terminating
            || pc == runtime::RETURN_FROM_X86_ADDR32
            || ctx.left_callback64()
        {
            break;
        }
    }
    ctx.depth -= 1;
    pc
}

fn load(area: &mut Area, ctx: &Context, pc: u32) {
    let r = &ctx.cpu64.regs;
    area.gpr = [
        r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11, r.r12,
        r.r13, r.r14, r.r15,
    ];
    area.xmm = ctx.cpu64.xmm;
    area.target = u64::from(pc);
    area.mxcsr = ctx.cpu.mxcsr;
    area.fpu_control = ctx.cpu.fpu.control;
}

fn store(area: &Area, ctx: &mut Context) {
    let r = &mut ctx.cpu64.regs;
    [
        r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11, r.r12,
        r.r13, r.r14, r.r15,
    ] = area.gpr;
    ctx.cpu64.xmm = area.xmm;
    ctx.cpu.mxcsr = area.mxcsr;
    ctx.cpu.fpu.control = area.fpu_control;
}

static mut OLD: [Option<libc::sigaction>; 32] = [None; 32];

/// A line for stderr that needs no memory of malloc's: the thread it is about may hold the heap's
/// lock. What doesn't fit is left out.
struct Line {
    text: [u8; 1024],
    len: usize,
}

impl Line {
    fn push(&mut self, bytes: impl Iterator<Item = u8>) {
        for (to, from) in self.text.iter_mut().skip(self.len).zip(bytes) {
            *to = from;
            self.len += 1;
        }
    }

    /// Write it, with its end.
    fn say(mut self) {
        self.len = self.len.min(self.text.len() - 1);
        self.push(std::iter::once(b'\n'));
        // Safety: `text` has `len` bytes. (An error has nowhere to go.)
        unsafe { libc::write(2, self.text.as_ptr().cast(), self.len) };
    }
}

impl std::fmt::Write for Line {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push(s.bytes());
        Ok(())
    }
}

/// Add the library that a host address is in, and where in it. (dladdr allocates nothing.)
fn host_place(line: &mut Line, at: usize) {
    use std::fmt::Write;
    // Safety: dladdr fills `info`, whose name is the loader's and stays.
    let base = unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(at as *const _, &mut info) == 0 || info.dli_fname.is_null() {
            0
        } else {
            let path = std::ffi::CStr::from_ptr(info.dli_fname).to_bytes();
            let name = path.rsplit(|c| *c == b'/').next().unwrap_or_default();
            line.push(name.iter().map(|&c| match c {
                b'"' | b'\\' | 0..0x20 => b'?',
                c => c,
            }));
            line.push(std::iter::once(b'+'));
            info.dli_fbase as usize
        }
    };
    let _ = write!(line, "{:#x}", at.wrapping_sub(base));
}

/// A fault in the program's code, or of ours on an address the program gave: say where and end
/// the run. (No exception is raised in the program.) Others go to the handler before ours.
extern "C" fn on_signal(sig: i32, info: *mut libc::siginfo_t, uctx: *mut libc::c_void) {
    // Safety: the kernel's arguments of an SA_SIGINFO handler.
    let (at, regs) = unsafe {
        (
            (*info).si_addr() as usize,
            &(*uctx.cast::<libc::ucontext_t>()).uc_mcontext.gregs,
        )
    };
    let reg = |r: i32| regs[r as usize] as u64;
    let rip = reg(libc::REG_RIP);
    let alias = ALIAS.load(Ordering::Relaxed);
    let last = crate::calls64::last();
    if rip < FOUR_GIB as u64 {
        // This thread is in the program's code, so it holds none of our locks.
        let whence = winapi::modules::module_of(rip as u32).map_or(String::new(), |m| {
            format!(" ({}+{:#x})", m.name, rip as u32 - m.base)
        });
        let names = [
            "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11",
            "r12", "r13", "r14", "r15",
        ];
        use libc::*;
        let order = [
            REG_RAX, REG_RCX, REG_RDX, REG_RBX, REG_RSP, REG_RBP, REG_RSI, REG_RDI, REG_R8, REG_R9,
            REG_R10, REG_R11, REG_R12, REG_R13, REG_R14, REG_R15,
        ];
        let all: Vec<String> = names
            .iter()
            .zip(order)
            .map(|(n, r)| format!("{n}={:x}", reg(r)))
            .collect();
        eprintln!(
            "THESEUS_FAIL {{\"kind\":\"exception\",\"signal\":{sig},\"at\":\"{rip:#x}{whence}\",\
             \"address\":\"{at:#x}\",\"last\":\"{}\"}}\n{}",
            crate::calls64::name_at(last),
            all.join(" ")
        );
        crate::calls64::say_read();
        // Safety: ends the process.
        unsafe { libc::_exit(101) };
    }
    if alias != 0 && (alias..alias + FOUR_GIB).contains(&at) {
        eprintln!(
            "THESEUS_FAIL {{\"kind\":\"exception\",\"signal\":{sig},\"at\":\"our code\",\
             \"address\":\"{:#x}\",\"last\":\"{}\"}}",
            at - alias,
            crate::calls64::name_at(last)
        );
        crate::calls64::say_read();
        // Safety: ends the process.
        unsafe { libc::_exit(101) };
    }
    // Host code: a driver's, a library's or ours. (Its own message has a thread out of stack, from
    // the handlers before ours.)
    if !host::stack::is_host_stack_guard(at) {
        use std::fmt::Write;
        let mut line = Line {
            text: [0; 1024],
            len: 0,
        };
        // (`Line` never refuses.)
        let _ = write!(
            line,
            "THESEUS_FAIL {{\"kind\":\"exception\",\"signal\":{sig},\"at\":\"host code "
        );
        host_place(&mut line, rip as usize);
        let _ = write!(
            line,
            "\",\"address\":\"{at:#x}\",\"last\":\"{}\"}}",
            crate::calls64::running().unwrap_or("none on this thread")
        );
        line.say();
        // (No say_read: it allocates, and the fault may be in malloc itself.)
    }
    // Safety: OLD was filled before this handler was installed and isn't written since.
    unsafe {
        match (*(&raw const OLD))[sig as usize] {
            Some(old) if old.sa_sigaction != libc::SIG_DFL && old.sa_sigaction != libc::SIG_IGN => {
                if old.sa_flags & libc::SA_SIGINFO != 0 {
                    let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
                        std::mem::transmute(old.sa_sigaction);
                    f(sig, info, uctx);
                } else {
                    let f: extern "C" fn(i32) = std::mem::transmute(old.sa_sigaction);
                    f(sig);
                }
            }
            _ => {
                libc::signal(sig, libc::SIG_DFL);
            }
        }
    }
}

#[cfg(test)]
#[path = "tests_review2_direct.rs"]
mod tests_review2;

#[cfg(test)]
mod tests {
    use super::*;

    /// In an interpreted run a function of ours that is given a small bad pointer ends the
    /// process, saying so as in a direct run; the first address of the program's is open.
    #[test]
    fn small_pointers_fault_in_interpreted_runs() {
        const AT: &str = "GUARD_INTERPRETED_AT";
        if let Ok(at) = std::env::var(AT) {
            let mut memory = Memory::leak_new(1 << 20);
            guarded_interpreted(&memory);
            let _alt = winapi::program::install_altstack().unwrap();
            memory.write::<u32>(runtime::ZERO_BASE_MIN as u32, 1);
            let v = memory.read::<u32>(at.parse().unwrap());
            println!("read {v}");
            return;
        }
        let run = |at: u32| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "direct::tests::small_pointers_fault_in_interpreted_runs",
                    "--exact",
                ])
                .arg("--nocapture")
                .env(AT, at.to_string())
                .output()
                .unwrap()
        };
        for at in [0, 8, 0xffe0] {
            let out = run(at);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(101), "{at:#x}: {err}");
            let want = format!("\"signal\":11,\"at\":\"our code\",\"address\":\"{at:#x}\"");
            assert!(err.contains(&want), "{at:#x}: {err}");
        }
        let out = run(0x1_0000);
        assert!(String::from_utf8_lossy(&out.stdout).contains("read 1"));
    }
}
