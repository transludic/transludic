//! This host's processor as the oracle for 32-bit instructions (tests only; x86-64 Linux): the
//! bytes are run in 32-bit compatibility mode, which a 64-bit Linux process reaches with a far
//! return to the kernel's 32-bit user code segment (__USER32_CS, selector 0x23; the kernel
//! needs CONFIG_IA32_EMULATION, which every distribution kernel has).
//!
//! The low megabyte of the process (LO..HI) is mapped once, readable, writable and executable,
//! at the addresses the tests' guest memory uses, so the same bytes at the same addresses run
//! in both. A run:
//! - a 64-bit stub saves the callee-saved registers and the stack pointer, moves to a low
//!   stack and far-returns to 32-bit code;
//! - that loads DS and ES (flat), GS (none, or a test's descriptor: `thread_segment`), the
//!   flags (popfd) and the eight registers from the state block and jumps to the instruction;
//! - the instruction ends on a landing pad, written by the test wherever it can go (the next
//!   address, a branch's target): the pad notes its own address and jumps to the tail;
//! - the tail stores the registers and the flags, clears DF and far-returns to 64-bit code,
//!   which restores what the first stub saved and returns.
//!
//! Signals are blocked for the run: a handler would get a frame on the test's stack, in the
//! bytes the test compares.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, Once};

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn pthread_sigmask(how: i32, set: *const [u64; 16], old: *mut [u64; 16]) -> i32;
}

/// The mapped range: the tests' guest addresses (tests.rs CODE, DATA, STACK are inside).
const LO: u32 = 0x1_0000;
const HI: u32 = 0x10_0000;
/// The harness's own code, state block and stacks: guest addresses the tests leave alone.
const H: u32 = 0x9_0000;
const S: u32 = 0x9_1000;
const LOW_STACK: u32 = 0x9_c000;
const ENTER64: u32 = H;
const ENTRY32: u32 = H + 0x100;
const TAIL32: u32 = H + 0x200;
const BACK64: u32 = H + 0x300;
/// State block offsets: the registers in (eax ecx edx ebx esp ebp esi edi), the flags in, the
/// registers out, the flags out, where the instruction went, the saved 64-bit stack pointer.
const IN_FLAGS: u32 = 32;
const OUT: u32 = 64;
const OUT_FLAGS: u32 = OUT + 32;
const OUT_PC: u32 = OUT + 36;
const SAVE_RSP: u8 = 120;
/// And a segment descriptor (`thread_segment`).
const DESC: u32 = 128;
/// A landing pad's size.
pub(super) const PAD: u32 = 15;

/// What a run left: the registers (eax ecx edx ebx esp ebp esi edi), EFLAGS, and the landing
/// pad it ended on.
pub(super) struct Out {
    pub regs: [u32; 8],
    pub flags: u32,
    pub pc: u32,
}

/// The low memory, held by one test at a time.
pub(super) struct Native {
    #[allow(dead_code)]
    held: MutexGuard<'static, ()>,
    /// The selector GS has while an instruction runs.
    gs: Cell<u16>,
}

static HELD: Mutex<()> = Mutex::new(());
static MAPPED: Once = Once::new();

fn le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// The low memory, mapped at first use. Panics where it can't be had (the range taken, or
/// vm.mmap_min_addr above it): a test that needs the processor must not pass without it.
pub(super) fn native() -> Native {
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    MAPPED.call_once(|| {
        // PROT_READ | PROT_WRITE | PROT_EXEC; MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE.
        let p = unsafe {
            mmap(
                LO as usize as *mut c_void,
                (HI - LO) as usize,
                1 | 2 | 4,
                0x2 | 0x20 | 0x10_0000,
                -1,
                0,
            )
        };
        assert_eq!(
            p as usize, LO as usize,
            "can't map {LO:#x}..{HI:#x} for 32-bit code (vm.mmap_min_addr, or the range is taken)"
        );
    });
    let n = Native {
        held,
        gs: Cell::new(0),
    };
    n.stubs();
    n
}

impl Native {
    pub(super) fn put(&self, at: u32, b: &[u8]) {
        assert!(at >= LO && at as usize + b.len() <= HI as usize);
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), at as usize as *mut u8, b.len()) }
    }

    pub(super) fn get(&self, at: u32, len: usize) -> Vec<u8> {
        assert!(at >= LO && at as usize + len <= HI as usize);
        unsafe { std::slice::from_raw_parts(at as usize as *const u8, len) }.to_vec()
    }

    fn rd(&self, at: u32) -> u32 {
        u32::from_le_bytes(self.get(at, 4).try_into().unwrap_or_default())
    }

    /// The four stubs (the module comment), except the jump to the instruction, which `run`
    /// writes.
    fn stubs(&self) {
        // push rbx, rbp, r12..r15; mov eax, S; mov [rax+SAVE_RSP], rsp; mov esp, LOW_STACK;
        // sub rsp, 8; mov dword [rsp], ENTRY32; mov dword [rsp+4], 0x23; retf
        let mut c = vec![0x53, 0x55, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57];
        c.extend([&[0xb8][..], &le(S), &[0x48, 0x89, 0x60, SAVE_RSP]].concat());
        c.extend([&[0xbc][..], &le(LOW_STACK), &[0x48, 0x83, 0xec, 0x08]].concat());
        c.extend([&[0xc7, 0x04, 0x24][..], &le(ENTRY32)].concat());
        c.extend([0xc7, 0x44, 0x24, 0x04, 0x23, 0, 0, 0, 0xcb]);
        self.put(ENTER64, &c);
        // mov eax, [S+OUT]...: mov [S+OUT], eax; mov [S+OUT+4k], reg; mov esp, LOW_STACK-0x100;
        // pushfd; pop dword [S+OUT_FLAGS]; cld; push 0x33; push BACK64; retf
        let mut c = [&[0xa3][..], &le(S + OUT)].concat();
        for (modrm, off) in [
            (0x0d, 4),
            (0x15, 8),
            (0x1d, 12),
            (0x25, 16),
            (0x2d, 20),
            (0x35, 24),
            (0x3d, 28),
        ] {
            c.extend([&[0x89, modrm][..], &le(S + OUT + off)].concat());
        }
        c.extend([&[0xbc][..], &le(LOW_STACK - 0x100), &[0x9c, 0x8f, 0x05]].concat());
        c.extend([&le(S + OUT_FLAGS)[..], &[0xfc, 0x6a, 0x33, 0x68]].concat());
        c.extend([&le(BACK64)[..], &[0xcb]].concat());
        self.put(TAIL32, &c);
        // mov eax, S; mov rsp, [rax+SAVE_RSP]; xor eax, eax; mov ds, es, gs, eax;
        // pop r15..r12, rbp, rbx; ret
        let mut c = [&[0xb8][..], &le(S), &[0x48, 0x8b, 0x60, SAVE_RSP]].concat();
        c.extend([0x31, 0xc0, 0x8e, 0xd8, 0x8e, 0xc0, 0x8e, 0xe8]);
        c.extend([
            0x41, 0x5f, 0x41, 0x5e, 0x41, 0x5d, 0x41, 0x5c, 0x5d, 0x5b, 0xc3,
        ]);
        self.put(BACK64, &c);
    }

    /// A landing pad at `at` (PAD bytes): `mov dword [S+OUT_PC], at; jmp TAIL32`.
    pub(super) fn pad(&self, at: u32) {
        let c = [
            &[0xc7, 0x05][..],
            &le(S + OUT_PC),
            &le(at),
            &[0xe9],
            &le(TAIL32.wrapping_sub(at.wrapping_add(PAD))),
        ]
        .concat();
        self.put(at, &c);
    }

    /// A flat writable data segment at `base` for this thread, as Windows and Linux both give a
    /// thread one, in GS while an instruction runs; its selector. set_thread_area (man 2) is a
    /// 32-bit system call, which a 64-bit process makes with int 0x80.
    pub(super) fn thread_segment(&self, base: u32) -> u16 {
        // struct user_desc (asm/ldt.h): the GDT entry (GDT_ENTRY_TLS_MIN, the thread's own),
        // the base, the limit in pages, and seg_32bit | limit_in_pages | useable.
        const ENTRY: u32 = 12;
        let desc = [ENTRY, base, 0xf_ffff, 1 | 1 << 4 | 1 << 6];
        for (k, w) in desc.iter().enumerate() {
            self.put(S + DESC + 4 * k as u32, &le(*w));
        }
        let mut eax = 243i32; // set_thread_area
        // rbx is the compiler's: the argument goes there around the call.
        unsafe {
            std::arch::asm!(
                "xchg rbx, {d}",
                "int 0x80",
                "xchg rbx, {d}",
                d = inout(reg) (S + DESC) as u64 => _,
                inout("eax") eax,
                out("r8") _, out("r9") _, out("r10") _, out("r11") _,
            );
        }
        assert_eq!(eax, 0, "set_thread_area");
        let sel = (ENTRY * 8 + 3) as u16;
        self.gs.set(sel);
        sel
    }

    /// Run the instruction at `ins` from `regs` and `flags` (the arithmetic flags and DF; the
    /// rest as the process has them) until a landing pad.
    pub(super) fn run(&self, ins: u32, regs: [u32; 8], flags: u32) -> Out {
        // mov ax, 0x2b; mov ds, eax; mov es, eax; mov ax, gs's; mov gs, eax;
        // push dword [S+IN_FLAGS]; popfd; mov eax, [S]; mov reg, [S+4k] (esp last); jmp ins
        let mut c = vec![0x66, 0xb8, 0x2b, 0x00, 0x8e, 0xd8, 0x8e, 0xc0];
        let gs = self.gs.get().to_le_bytes();
        c.extend([0x66, 0xb8, gs[0], gs[1], 0x8e, 0xe8]);
        c.extend([&[0xff, 0x35][..], &le(S + IN_FLAGS), &[0x9d]].concat());
        c.extend([&[0xa1][..], &le(S)].concat());
        for (modrm, off) in [
            (0x0d, 4),
            (0x15, 8),
            (0x1d, 12),
            (0x2d, 20),
            (0x35, 24),
            (0x3d, 28),
            (0x25, 16),
        ] {
            c.extend([&[0x8b, modrm][..], &le(S + off)].concat());
        }
        let after = ENTRY32 + c.len() as u32 + 5;
        c.extend([&[0xe9][..], &le(ins.wrapping_sub(after))].concat());
        self.put(ENTRY32, &c);
        for (k, r) in regs.iter().enumerate() {
            self.put(S + 4 * k as u32, &le(*r));
        }
        // Bit 1 always reads 1; IF stays on (popfd can't change it in user mode).
        self.put(S + IN_FLAGS, &le(flags & 0xcd5 | 0x202));
        self.put(S + OUT_PC, &le(0));
        let all = [!0u64; 16];
        let mut old = [0u64; 16];
        let enter: extern "C" fn() = unsafe { std::mem::transmute(ENTER64 as usize) };
        // SIG_SETMASK
        assert_eq!(unsafe { pthread_sigmask(2, &all, &mut old) }, 0);
        enter();
        assert_eq!(unsafe { pthread_sigmask(2, &old, std::ptr::null_mut()) }, 0);
        let mut out = [0u32; 8];
        for (k, r) in out.iter_mut().enumerate() {
            *r = self.rd(S + OUT + 4 * k as u32);
        }
        Out {
            regs: out,
            flags: self.rd(S + OUT_FLAGS),
            pc: self.rd(S + OUT_PC),
        }
    }
}

/// The harness itself, on instructions whose results are known without it (Intel SDM vol. 2:
/// ADD, PUSH, CALL, STD), so that a broken harness doesn't pass for a wrong interpreter.
#[test]
fn the_processor_runs_32_bit_code() {
    const INS: u32 = 0x1_2000;
    const DATA: u32 = 0x3_0100;
    const STACK: u32 = 0x7_ff00;
    let n = native();
    let regs = [0xffff_ffff, 2, 3, 1, STACK, 6, DATA, 8];
    let run = |code: &[u8], target: u32| {
        n.put(INS, code);
        n.pad(INS + code.len() as u32);
        n.pad(target);
        n.run(INS, regs, 0)
    };
    // add eax, ebx: 0xffffffff + 1 = 0, CF ZF PF set (and AF), SF OF clear.
    let o = run(&[0x01, 0xd8], INS + 0x40);
    assert_eq!((o.regs[0], o.pc, o.flags & 0x8c5), (0, INS + 2, 0x45));
    assert_eq!(o.regs[1..], regs[1..]);
    // inc eax is one byte here (0x40): a REX prefix in 64-bit mode, so this ran as 32-bit code.
    let o = run(&[0x40], INS + 0x40);
    assert_eq!((o.regs[0], o.pc), (0, INS + 1));
    // push ecx
    let o = run(&[0x51], INS + 0x40);
    assert_eq!((o.regs[4], n.rd(STACK - 4), o.pc), (STACK - 4, 2, INS + 1));
    // call +0x3b: the return address pushed, on at the target.
    let o = run(&[0xe8, 0x3b, 0, 0, 0], INS + 0x40);
    assert_eq!(
        (o.regs[4], n.rd(STACK - 4), o.pc),
        (STACK - 4, INS + 5, INS + 0x40)
    );
    // std: DF set, and the tail cleared it again before Rust code ran.
    let o = run(&[0xfd], INS + 0x40);
    assert_eq!(o.flags & 0x400, 0x400);
}
