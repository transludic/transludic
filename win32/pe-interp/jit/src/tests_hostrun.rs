//! This host's processor as the oracle for instruction forms that are allowed in user mode and
//! mean the same in 32-bit and in 64-bit code (no REX prefix, no 64-bit-only default): `run`
//! executes the form's bytes here, from given general registers and flags, and hands back the
//! registers and flags after them. The expected values of the tc form tests that use it are
//! the processor's, not the interpreter's.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::ffi::{c_int, c_void};

use iced_x86::IcedError;
use iced_x86::code_asm::*;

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
