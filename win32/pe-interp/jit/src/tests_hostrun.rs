//! This host's processor as the oracle for instruction forms that are allowed in user mode and
//! mean the same in 32-bit and in 64-bit code (no REX prefix, no 64-bit-only default): `run`
//! executes the form's bytes here, from given general registers and flags, and hands back the
//! registers and flags after them. The expected values of the tc form tests that use it are
//! the processor's, not the interpreter's.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::{Mutex, MutexGuard, OnceLock};

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_tcexec_fns::{
    DATA, DATA_LEN, DONE, Hooks, Out, STACK, STACK_LO, b, check_both, fun, out,
};

unsafe extern "C" {
    fn mmap(
        at: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        off: i64,
    ) -> *mut c_void;
    fn munmap(at: *mut c_void, len: usize) -> c_int;
}

/// The general registers in the order of their numbers in an encoding (eax, ecx, edx, ebx,
/// esp, ebp, esi, edi), then the flags.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Regs {
    /// In: the low 32 bits of each but `r[4]`, the whole stack pointer the bytes run with:
    /// memory of the caller's with room below it. Out: all 64 bits.
    pub(crate) r: [u64; 8],
    /// In: of CF PF AF ZF SF DF OF (`SETTABLE`), the ones to set; the others start clear.
    /// Out: RFLAGS.
    pub(crate) flags: u64,
}

/// CF, PF, AF, ZF, SF, DF and OF. Not TF (the processor would trap after the next instruction),
/// nor IF and IOPL, which user mode cannot change.
pub(crate) const SETTABLE: u64 = 0xcd5;

/// The function around `body`: the callee-saved registers and the stack pointer kept, the
/// flags and the eight registers loaded from *rdi, `body`, all of them stored back.
fn thunk(body: &[u8]) -> Result<Vec<u8>, IcedError> {
    let mut a = CodeAssembler::new(64)?;
    a.push(rbx)?;
    a.push(rbp)?;
    a.push(r12)?;
    a.push(r13)?;
    a.mov(r12, rdi)?;
    a.push(qword_ptr(r12 + 64))?;
    a.popfq()?;
    // mov changes no flag.
    a.mov(r13, rsp)?;
    a.mov(eax, dword_ptr(r12))?;
    a.mov(ecx, dword_ptr(r12 + 8))?;
    a.mov(edx, dword_ptr(r12 + 16))?;
    a.mov(ebx, dword_ptr(r12 + 24))?;
    a.mov(ebp, dword_ptr(r12 + 40))?;
    a.mov(esi, dword_ptr(r12 + 48))?;
    a.mov(edi, dword_ptr(r12 + 56))?;
    a.mov(rsp, qword_ptr(r12 + 32))?;
    if !body.is_empty() {
        a.db(body)?;
    }
    a.mov(qword_ptr(r12), rax)?;
    a.mov(qword_ptr(r12 + 8), rcx)?;
    a.mov(qword_ptr(r12 + 16), rdx)?;
    a.mov(qword_ptr(r12 + 24), rbx)?;
    a.mov(qword_ptr(r12 + 32), rsp)?;
    a.mov(qword_ptr(r12 + 40), rbp)?;
    a.mov(qword_ptr(r12 + 48), rsi)?;
    a.mov(qword_ptr(r12 + 56), rdi)?;
    a.mov(rsp, r13)?;
    a.pushfq()?;
    a.pop(qword_ptr(r12 + 64))?;
    // The calling convention's direction flag.
    a.cld()?;
    a.pop(r13)?;
    a.pop(r12)?;
    a.pop(rbp)?;
    a.pop(rbx)?;
    a.ret()?;
    a.assemble(0)
}

/// `body` executed on this processor from `start`: the registers and flags after it.
/// `body` must be whole instructions that leave through their end, touch no memory but the
/// stack `start.r[4]` points into, and leave the stack pointer inside that memory.
pub(crate) fn run(body: &[u8], start: Regs) -> Regs {
    assert_eq!(start.flags & !SETTABLE, 0, "flags {:#x}", start.flags);
    let code = thunk(body).expect("the thunk assembles");
    let len = code.len().next_multiple_of(0x1000);
    // PROT_READ|WRITE|EXEC, MAP_PRIVATE|MAP_ANONYMOUS.
    let at = unsafe { mmap(std::ptr::null_mut(), len, 7, 0x22, -1, 0) };
    assert!(
        at as isize != -1,
        "mmap: {}",
        std::io::Error::last_os_error()
    );
    let mut regs = start;
    // Bit 1 reads as 1, and IF is on in user mode (popfq at IOPL 0 leaves it).
    regs.flags |= 0x202;
    // SAFETY: `code` is a SysV function of one pointer that keeps the callee-saved registers
    // and its caller's stack pointer and touches *rdi and, by `body`'s contract, the caller's
    // stack memory only.
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), at.cast::<u8>(), code.len());
        let f = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut Regs)>(at);
        f(&mut regs);
        munmap(at, len);
    }
    regs
}

/// The guest's data window and stack (tests_tcexec_fns: DATA.., ..STACK + 4) at their own
/// addresses in this process, so that a form run here reads and writes the bytes the guest's
/// run does, with the guest's stack pointer. One holder at a time; zeroed for each.
pub(crate) struct Window {
    _held: MutexGuard<'static, ()>,
}

const WINDOW: std::ops::Range<usize> = 0xc_0000..0x10_0000;

impl Window {
    pub(crate) fn zeroed() -> Window {
        static LOCK: Mutex<()> = Mutex::new(());
        static MAPPED: OnceLock<()> = OnceLock::new();
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        MAPPED.get_or_init(|| {
            // PROT_READ|WRITE; MAP_PRIVATE|MAP_ANONYMOUS|MAP_FIXED_NOREPLACE: at this address
            // or not at all.
            let at = unsafe {
                mmap(
                    WINDOW.start as *mut c_void,
                    WINDOW.len(),
                    3,
                    0x22 | 0x10_0000,
                    -1,
                    0,
                )
            };
            assert_eq!(
                at as usize,
                WINDOW.start,
                "the guest's addresses {WINDOW:x?} aren't free in this process: {}",
                std::io::Error::last_os_error()
            );
        });
        // SAFETY: mapped above, and the lock makes this the only user.
        unsafe { std::ptr::write_bytes(WINDOW.start as *mut u8, 0, WINDOW.len()) };
        Window { _held: guard }
    }

    pub(crate) fn bytes(&mut self, at: u32, len: usize) -> &mut [u8] {
        let at = at as usize;
        assert!(WINDOW.start <= at && at + len <= WINDOW.end);
        // SAFETY: inside the mapping, which this holder alone uses.
        unsafe { std::slice::from_raw_parts_mut(at as *mut u8, len) }
    }
}

/// Where the guest function around a body stores the stack pointer the body left.
pub(crate) const ESP_AT: u32 = 0x1f0;

/// The guest function around `body`: the body, then esp stored at DATA + ESP_AT and set back
/// to the return address.
fn guest(body: &'static [u8]) -> crate::tests_exec::Asm {
    b(move |a| {
        a.db(body)?;
        a.mov(dword_ptr(DATA + ESP_AT), esp)?;
        a.mov(esp, STACK)?;
        a.ret()
    })
}

/// What `guest(body)` must end with, from `body` run on this processor: the registers (in
/// `Out`'s order: eax, ecx, edx, ebx, esi, edi, esp, ebp) and memory (`Out::mem`) the run
/// started with go in, the flags start clear (as a tc function's do), and the registers,
/// RFLAGS and memory after the body come out, with the guest epilogue's stored esp.
pub(crate) fn expected(body: &[u8], start: &([u32; 8], Vec<u8>)) -> ([u32; 8], u32, Vec<u8>) {
    let (s, mem0) = start;
    let n = DATA_LEN as usize;
    let mut w = Window::zeroed();
    w.bytes(DATA, n).copy_from_slice(&mem0[..n]);
    w.bytes(STACK_LO, mem0.len() - n)
        .copy_from_slice(&mem0[n..]);
    let r = [s[0], s[1], s[2], s[3], s[6], s[7], s[4], s[5]].map(u64::from);
    let end = run(body, Regs { r, flags: 0 });
    assert!(
        end.r.iter().all(|&x| x >> 32 == 0) && (STACK_LO..=STACK).contains(&(end.r[4] as u32)),
        "{body:x?} leaves {:x?}",
        end.r
    );
    let e = end.r.map(|x| x as u32);
    w.bytes(DATA + ESP_AT, 4)
        .copy_from_slice(&e[4].to_le_bytes());
    let mut mem = w.bytes(DATA, n).to_vec();
    mem.extend_from_slice(w.bytes(STACK_LO, mem0.len() - n));
    let regs = [e[0], e[1], e[2], e[3], e[6], e[7], STACK + 4, e[5]];
    (regs, end.flags as u32, mem)
}

/// Each body as a tc function (`guest`), compiled as both of tc's modules (check_both) and in
/// the interpreter, from `runs` starting states, against the same bytes run on this processor
/// from the same registers and memory: the registers, the flags of `flags_mask`, the data
/// window and the stack must be the processor's. The bodies must mean the same in 64-bit code
/// and touch no memory but the stack.
pub(crate) fn check_bodies(
    name: &str,
    bodies: &[(&str, &'static [u8])],
    runs: usize,
    flags_mask: u32,
) {
    let cases: Vec<_> = bodies
        .iter()
        .map(|&(case, body)| fun(case, guest(body), Vec::new()))
        .collect();
    let pre: RefCell<HashMap<usize, ([u32; 8], Vec<u8>)>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let start = out(ctx, 0);
        pre.borrow_mut().insert(k, (start.regs, start.mem));
    };
    let oracle = |case: &str, k: usize, c: &Out, i: &Out| {
        let body = bodies.iter().find(|(n, _)| *n == case).expect("a case").1;
        let (regs, flags, mem) = expected(body, &pre.borrow()[&k]);
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, here {regs:x?}", o.regs));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
            if (o.flags ^ flags) & flags_mask != 0 {
                bad.push(format!("{who}: flags {:#x}, here {flags:#x}", o.flags));
            }
            if let Some(at) = (0..mem.len()).find(|&at| o.mem[at] != mem[at]) {
                let a = if at < DATA_LEN as usize {
                    DATA + at as u32
                } else {
                    STACK_LO + (at as u32 - DATA_LEN)
                };
                bad.push(format!(
                    "{who}: byte {a:#x} is {:#x}, here {:#x}",
                    o.mem[at], mem[at]
                ));
            }
        }
        bad
    };
    check_both(
        name,
        &cases,
        runs,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}

/// The thunk hands the registers and flags through an empty body and a nop unchanged, runs an
/// instruction (`add eax, ecx`, 01 c8: 0x7fffffff + 1 = 0x80000000, which sets OF, SF and AF
/// and clears CF and ZF; PF is set, the low byte 0 having no bits: Intel SDM vol. 1, 3.4.3.1),
/// and the stack pointer is the given one (`push rax`, 50, moves it down 8 and stores there).
#[test]
fn the_thunk_runs_the_bytes_here() {
    let mut stack = vec![0u64; 64];
    let top = stack.as_mut_ptr() as u64 + 8 * 32;
    let start = Regs {
        r: [0x7fff_ffff, 1, 0x2222, 0x3333, top, 0x5555, 0x6666, 0x7777],
        flags: 0x4c1,
    };
    for body in [&[][..], &[0x90]] {
        let end = run(body, start);
        assert_eq!(end.r, start.r);
        assert_eq!(end.flags & SETTABLE, 0x4c1);
    }
    let end = run(&[0x01, 0xc8], start);
    assert_eq!(end.r[0], 0x8000_0000);
    assert_eq!(end.r[1..], start.r[1..]);
    // DF as loaded (0x400); OF, SF, AF and PF set, ZF and CF clear.
    assert_eq!(end.flags & SETTABLE, 0xc94);
    let end = run(&[0x50], start);
    assert_eq!(end.r[4], top - 8);
    assert_eq!(stack[31], 0x7fff_ffff);
    assert_eq!(stack[32], 0);
}
