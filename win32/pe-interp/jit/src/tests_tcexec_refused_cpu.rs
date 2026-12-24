//! The host's own CPU as the oracle for whole 32-bit functions (deusex-web issue 3010): `run`
//! executes guest code in compatibility mode, through a code and a data segment whose base is a
//! 1 MiB copy of the guest's memory, so its addresses are the guest's. Included by theseus-jit's
//! and by tc's tests.
//!
//! x86-64 Linux only: `run` gives None on other hosts, and fails the test on one that should be
//! able to and isn't (no modify_ldt, no memory below 4 GB that may be executed).

/// The size of the guest memory a run sees, from address 0.
pub const SIZE: usize = 1 << 20;

/// A division by zero goes on at the address here, with the registers it had, which are put
/// after it (eax, ecx, edx, ebx, esp, ebp, esi, edi): what an exception handler gets to see.
pub const FAULT: u32 = 0xc_01c0;

/// The registers a run starts from, or ends with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Regs {
    /// eax, ecx, edx, ebx, esp, ebp, esi, edi.
    pub gpr: [u32; 8],
    pub flags: u32,
    /// The x87 control word, and the stack from ST(0) down.
    pub cw: u16,
    pub st: Vec<f64>,
}

/// Equal values: the same bits, or two NaNs.
pub fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan()
}

/// What differs between a run's end (`got`, and the bytes of memory to compare) and the CPU's:
/// never the stack below ESP or popped x87 values, and the flags only if `flags`.
pub fn differences(
    got: &Regs,
    bytes: impl Iterator<Item = (u32, u8)>,
    cpu: &Regs,
    mem: &[u8],
    stack: std::ops::Range<u32>,
    flags: bool,
) -> Vec<String> {
    let mut bad = Vec::new();
    if got.gpr != cpu.gpr {
        bad.push(format!(
            "registers {:x?}, the CPU's {:x?}",
            got.gpr, cpu.gpr
        ));
    }
    let same_stack = got.st.len() == cpu.st.len();
    if !same_stack || got.st.iter().zip(&cpu.st).any(|(a, b)| !same(*a, *b)) {
        bad.push(format!("x87 {:?}, the CPU's {:?}", got.st, cpu.st));
    }
    if got.cw != cpu.cw {
        let (a, b) = (got.cw, cpu.cw);
        bad.push(format!("control word {a:#x}, the CPU's {b:#x}"));
    }
    // CF, PF, ZF, SF, OF.
    if flags && (got.flags ^ cpu.flags) & 0x8c5 != 0 {
        let (a, b) = (got.flags, cpu.flags);
        bad.push(format!("flags {a:#x}, the CPU's {b:#x}"));
    }
    for (a, x) in bytes {
        let y = mem[a as usize];
        if x != y && !(stack.contains(&a) && a < cpu.gpr[4]) {
            bad.push(format!("byte {a:#x}: {x:#x}, the CPU's {y:#x}"));
            break;
        }
    }
    bad
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod host {
    use super::{FAULT, Regs, SIZE};
    use std::ffi::{c_int, c_long, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    // Copied to a page below 4 GB, where the far jump out of 32-bit code can reach
    // `refused_cpu_land`. The slots are the fields of `Slots`, in its order.
    std::arch::global_asm!(
        r#"
        .pushsection .text.refused_cpu, "ax", @progbits
        .globl refused_cpu_code, refused_cpu_land, refused_cpu_slots, refused_cpu_end
        .p2align 4
    refused_cpu_code:
        push rbx
        push rbp
        push r12
        push r13
        push r14
        push r15
        mov qword ptr [rip + 20f], rsp
        mov word ptr [rip + 21f], ss
        mov word ptr [rip + 22f], ds
        mov word ptr [rip + 23f], es
        frstor [rip + 30f]
        push qword ptr [rip + 28f]
        popfq
        mov ds, word ptr [rip + 24f]
        mov es, word ptr [rip + 24f]
        mov fs, word ptr [rip + 24f]
        mov eax, dword ptr [rip + 27f]
        mov ecx, dword ptr [rip + 27f + 4]
        mov edx, dword ptr [rip + 27f + 8]
        mov ebx, dword ptr [rip + 27f + 12]
        mov ebp, dword ptr [rip + 27f + 20]
        mov esi, dword ptr [rip + 27f + 24]
        mov edi, dword ptr [rip + 27f + 28]
        mov ss, word ptr [rip + 24f]
        mov esp, dword ptr [rip + 27f + 16]
        .byte 0xff, 0x2d
        .long 26f - . - 4
    refused_cpu_land:
        mov dword ptr [rip + 27f], eax
        mov dword ptr [rip + 27f + 4], ecx
        mov dword ptr [rip + 27f + 8], edx
        mov dword ptr [rip + 27f + 12], ebx
        mov dword ptr [rip + 27f + 16], esp
        mov dword ptr [rip + 27f + 20], ebp
        mov dword ptr [rip + 27f + 24], esi
        mov dword ptr [rip + 27f + 28], edi
        mov rsp, qword ptr [rip + 20f]
        pushfq
        pop qword ptr [rip + 28f]
        cld
        mov ss, word ptr [rip + 21f]
        mov ds, word ptr [rip + 22f]
        mov es, word ptr [rip + 23f]
        mov eax, 158
        mov edi, 0x1002
        mov rsi, qword ptr [rip + 25f]
        syscall
        fnsave [rip + 30f]
        pop r15
        pop r14
        pop r13
        pop r12
        pop rbp
        pop rbx
        ret
        .p2align 4
    refused_cpu_slots:
    20: .quad 0
    21: .short 0
    22: .short 0
    23: .short 0
    24: .short 0
    26: .long 0
        .short 0
        .short 0
    27: .space 32
    28: .quad 0
    25: .quad 0
    30: .space 108
    refused_cpu_end:
        .popsection
        "#
    );

    #[repr(C)]
    struct Slots {
        rsp: u64,
        /// ss, ds, es: the host's.
        host: [u16; 3],
        data: u16,
        entry: u32,
        code: u16,
        _pad: u16,
        gpr: [u32; 8],
        flags: u64,
        /// The host's fs base, put back by arch_prctl(ARCH_SET_FS): the thread's own data.
        fs: u64,
        fpu: [u8; 108],
    }

    unsafe extern "C" {
        static refused_cpu_code: u8;
        static refused_cpu_land: u8;
        static refused_cpu_slots: u8;
        static refused_cpu_end: u8;
        fn mmap(a: *mut c_void, n: usize, prot: c_int, fl: c_int, fd: c_int, o: i64)
        -> *mut c_void;
        fn syscall(n: c_long, ...) -> c_long;
        fn sigfillset(set: *mut [u64; 16]) -> c_int;
        fn sigdelset(set: *mut [u64; 16], signal: c_int) -> c_int;
        fn pthread_sigmask(how: c_int, set: *const [u64; 16], old: *mut [u64; 16]) -> c_int;
        fn sigaction(signal: c_int, act: *const Action, old: *mut Action) -> c_int;
        fn sigaltstack(new: *const Stack, old: *mut Stack) -> c_int;
    }

    /// struct sigaction and stack_t.
    #[repr(C)]
    #[derive(Default)]
    struct Action {
        handler: usize,
        mask: [u64; 16],
        flags: c_int,
        restorer: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Stack {
        sp: usize,
        flags: c_int,
        size: usize,
    }

    const SIGFPE: c_int = 8;
    /// The guest's memory, for `on_fault`: set while a run is on.
    static GUEST: AtomicUsize = AtomicUsize::new(0);

    /// SIGFPE during a run: the exception dispatch FAULT describes. fs is still the guest's:
    /// nothing here may use the thread's own data.
    unsafe extern "C" fn on_fault(_: c_int, _: *mut c_void, context: *mut c_void) {
        // ucontext_t: the registers (r8-r15, rdi, rsi, rbp, rbx, rdx, rax, rcx, rsp, rip)
        // from byte 40.
        unsafe {
            let regs = context.cast::<u8>().add(40).cast::<u64>();
            let fault = (GUEST.load(Ordering::Relaxed) + FAULT as usize) as *mut u32;
            for (n, at) in [13, 14, 12, 11, 15, 10, 9, 8].into_iter().enumerate() {
                fault.add(1 + n).write(regs.add(at).read() as u32);
            }
            regs.add(16).write(fault.read() as u64);
        }
    }

    /// The segments' memory and the page of code after it, both below 4 GB.
    struct Machine {
        base: usize,
    }
    static MACHINE: OnceLock<Mutex<Machine>> = OnceLock::new();

    /// LDT entries: any the process doesn't use.
    const CODE: u32 = 200;
    const DATA: u32 = 201;
    const fn selector(entry: u32) -> u16 {
        (entry << 3 | 7) as u16
    }

    fn machine() -> Mutex<Machine> {
        // PROT_READ | WRITE | EXEC, MAP_PRIVATE | ANONYMOUS | 32BIT.
        let p = unsafe { mmap(std::ptr::null_mut(), SIZE + 4096, 7, 0x62, -1, 0) };
        let base = p as usize;
        assert!(
            base != usize::MAX && base >> 32 == 0,
            "no memory for 32-bit code: mmap gave {base:#x}"
        );
        // struct user_desc: entry, base, limit in pages; 32-bit, (code,) pages, usable.
        for (entry, bits) in [(CODE, 0b101_0101u32), (DATA, 0b101_0001)] {
            let desc = [entry, base as u32, (SIZE / 4096 - 1) as u32, bits];
            const MODIFY_LDT: c_long = 154;
            let r = unsafe { syscall(MODIFY_LDT, 0x11 as c_long, desc.as_ptr(), 16 as c_long) };
            assert_eq!(r, 0, "no 32-bit segment: modify_ldt failed");
        }
        unsafe {
            let (from, end) = (&raw const refused_cpu_code, &raw const refused_cpu_end);
            let n = end as usize - from as usize;
            assert!(n <= 4096);
            std::ptr::copy_nonoverlapping(from, (base + SIZE) as *mut u8, n);
        }
        Mutex::new(Machine { base })
    }

    /// `x` as the 80-bit register image, exactly.
    fn f80(x: f64) -> [u8; 10] {
        let mut b = [0u8; 10];
        unsafe {
            std::arch::asm!("fld qword ptr [{}]", "fstp tbyte ptr [{}]", in(reg) &x,
                in(reg) &mut b, out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _);
        }
        b
    }

    /// The register image as an f64, rounded to nearest.
    fn f64_of(b: &[u8]) -> f64 {
        let mut x = 0f64;
        assert_eq!(b.len(), 10);
        unsafe {
            std::arch::asm!("fld tbyte ptr [{}]", "fstp qword ptr [{}]", in(reg) b.as_ptr(),
                in(reg) &mut x, out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _);
        }
        x
    }

    pub fn run(mem: &mut [u8], entry: u32, done: u32, s: &Regs) -> Regs {
        assert_eq!(mem.len(), SIZE);
        let m = MACHINE.get_or_init(machine);
        let m = m.lock().unwrap_or_else(|e| e.into_inner());
        let page = (m.base + SIZE) as *mut u8;
        let offset = |p: *const u8| p as usize - (&raw const refused_cpu_code) as usize;
        // Safety: this thread holds the machine; nothing else refers to its memory.
        let guest = unsafe { std::slice::from_raw_parts_mut(m.base as *mut u8, SIZE) };
        let slots = unsafe {
            &mut *page
                .add(offset(&raw const refused_cpu_slots))
                .cast::<Slots>()
        };
        guest.copy_from_slice(mem);
        // Where the function returns to: a far jump to the 64-bit landing.
        let land = page as usize + offset(&raw const refused_cpu_land);
        let at = &mut guest[done as usize..][..7];
        let kept: [u8; 7] = (*at).try_into().unwrap();
        at[0] = 0xea;
        at[1..5].copy_from_slice(&(land as u32).to_le_bytes());
        at[5..].copy_from_slice(&0x33u16.to_le_bytes());

        let n = s.st.len();
        assert!(n <= 8);
        slots.data = selector(DATA);
        slots.code = selector(CODE);
        slots.entry = entry;
        slots.gpr = s.gpr;
        slots.flags = s.flags as u64 | 0x202;
        let old_fs = &raw mut slots.fs;
        // arch_prctl(ARCH_GET_FS).
        assert_eq!(unsafe { syscall(158, 0x1003 as c_long, old_fs) }, 0);
        let top = (8 - n) % 8;
        let mut tags = 0xffffu32;
        slots.fpu = [0; 108];
        for (i, &x) in s.st.iter().enumerate() {
            tags &= !(3 << (2 * ((top + i) % 8)));
            slots.fpu[28 + 10 * i..][..10].copy_from_slice(&f80(x));
        }
        slots.fpu[0..4].copy_from_slice(&(0xffff_0000 | s.cw as u32).to_le_bytes());
        slots.fpu[4..8].copy_from_slice(&(0xffff_0000 | (top as u32) << 11).to_le_bytes());
        slots.fpu[8..12].copy_from_slice(&(0xffff_0000 | tags).to_le_bytes());
        // Safety: the guest's code can reach only its segments' megabyte. No signal may be
        // delivered meanwhile but the guest's own SIGFPE, on a stack of its own: the frame would
        // go to the guest's ESP, and a handler of the host's would find the guest's fs.
        unsafe {
            let code: extern "sysv64" fn() = std::mem::transmute(page);
            let (mut all, mut old) = ([0u64; 16], [0u64; 16]);
            sigfillset(&mut all);
            sigdelset(&mut all, SIGFPE);
            let mut room = vec![0u8; 1 << 16];
            let stack = Stack {
                sp: room.as_mut_ptr() as usize,
                size: room.len(),
                ..Default::default()
            };
            // SA_SIGINFO | SA_ONSTACK.
            let action = Action {
                handler: on_fault as *const () as usize,
                flags: 0x0800_0004,
                ..Default::default()
            };
            let (mut old_stack, mut old_action) = (Stack::default(), Action::default());
            assert_eq!(pthread_sigmask(0, &all, &mut old), 0);
            assert_eq!(sigaltstack(&stack, &mut old_stack), 0);
            assert_eq!(sigaction(SIGFPE, &action, &mut old_action), 0);
            GUEST.store(m.base, Ordering::Relaxed);
            code();
            assert_eq!(sigaction(SIGFPE, &old_action, std::ptr::null_mut()), 0);
            assert_eq!(sigaltstack(&old_stack, std::ptr::null_mut()), 0);
            assert_eq!(pthread_sigmask(2, &old, std::ptr::null_mut()), 0);
        }
        let slots = unsafe { std::ptr::read_volatile(slots) };
        guest[done as usize..][..7].copy_from_slice(&kept);
        mem.copy_from_slice(guest);
        let word = |at: usize| u16::from_le_bytes([slots.fpu[at], slots.fpu[at + 1]]);
        let (status, tags) = (word(4), word(8));
        let top = (status >> 11 & 7) as usize;
        let live = |i: usize| tags >> (2 * ((top + i) % 8)) & 3 != 3;
        let n = (0..8).take_while(|&i| live(i)).count();
        assert!(
            (n..8).all(|i| !live(i)),
            "x87 registers in use below ST({n})"
        );
        Regs {
            gpr: slots.gpr,
            flags: slots.flags as u32,
            cw: word(0),
            st: (0..n)
                .map(|i| f64_of(&slots.fpu[28 + 10 * i..][..10]))
                .collect(),
        }
    }
}

/// Runs the guest code at `entry` over `mem` (SIZE bytes, changed as the code changes it) until
/// it goes to `done`, where 7 bytes of `mem` are its own meanwhile. fs is the data segment too,
/// as in translated code with fs_base 0. None: not x86-64 Linux.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub fn run(mem: &mut [u8], entry: u32, done: u32, s: &Regs) -> Option<Regs> {
    Some(host::run(mem, entry, done, s))
}
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub fn run(_: &mut [u8], _: u32, _: u32, _: &Regs) -> Option<Regs> {
    None
}

/// The oracle against results worked out by hand: registers, memory, the stack, x87 values, the
/// control word and flags go in and come out.
#[test]
fn the_cpu_runs_32_bit_code() {
    let mut mem = vec![0u8; SIZE];
    // add eax, [ecx]; push eax; pop [ecx+4]; faddp st(1), st; fnstcw [ecx+8]; stc; inc edx; ret 4
    let code = [
        0x03, 0x01, 0x50, 0x8f, 0x41, 0x04, 0xde, 0xc1, 0xd9, 0x79, 0x08, 0xf9, 0x42, 0xc2, 4, 0,
    ];
    mem[0x1000..][..code.len()].copy_from_slice(&code);
    mem[0x2000] = 5;
    mem[0x8000..0x8004].copy_from_slice(&0x3000u32.to_le_bytes());
    let s = Regs {
        gpr: [7, 0x2000, u32::MAX, 3, 0x8000, 5, 6, 0xffff_fff8],
        cw: 0x027f,
        st: vec![1.25, 2.5, -8.0],
        ..Default::default()
    };
    let Some(e) = run(&mut mem, 0x1000, 0x3000, &s) else {
        eprintln!("not x86-64 Linux: no hardware to compare with");
        return;
    };
    assert_eq!(e.gpr, [12, 0x2000, 0, 3, 0x8008, 5, 6, 0xffff_fff8]);
    assert_eq!((e.cw, &e.st[..]), (0x027f, &[3.75, -8.0][..]));
    // inc: zero, parity, no sign; the carry is stc's.
    assert_eq!(e.flags & 0x8c5, 0x45);
    assert_eq!(mem[0x2004], 12);
    assert_eq!(mem[0x2008..0x200a], [0x7f, 0x02]);
    assert_eq!(mem[0x3000..0x3007], [0; 7]);
}

/// A division by zero and one of a quotient that doesn't fit go on where FAULT says; fs:[0] is
/// address 0.
#[test]
fn the_cpus_divide_error_goes_to_the_handler() {
    let mut mem = vec![0u8; SIZE];
    // mov edx, fs:[0]; stc; idiv ecx; hlt
    let code = [0x64, 0x8b, 0x15, 0, 0, 0, 0, 0xf9, 0xf7, 0xf9, 0xf4];
    mem[0x1000..][..code.len()].copy_from_slice(&code);
    // The handler: sbb ebx, ebx; ret
    mem[0x1100..0x1103].copy_from_slice(&[0x19, 0xdb, 0xc3]);
    mem[..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    mem[0x8000..0x8004].copy_from_slice(&0x3000u32.to_le_bytes());
    let word = |mem: &[u8], n: u32| {
        let at = (FAULT + 4 * n) as usize;
        u32::from_le_bytes(mem[at..at + 4].try_into().unwrap())
    };
    for ecx in [0, 1] {
        mem[FAULT as usize..][..4].copy_from_slice(&0x1100u32.to_le_bytes());
        let s = Regs {
            gpr: [7, ecx, 0, 3, 0x8000, 5, 6, 8],
            cw: 0x027f,
            st: vec![1.5],
            ..Default::default()
        };
        let Some(e) = run(&mut mem, 0x1000, 0x3000, &s) else {
            eprintln!("not x86-64 Linux: no hardware to compare with");
            return;
        };
        let (seen, end) = (0x1234_5678, u32::MAX);
        assert_eq!(e.gpr, [7, ecx, seen, end, 0x8004, 5, 6, 8]);
        assert_eq!(e.st, [1.5]);
        let at: Vec<u32> = (1..9).map(|n| word(&mem, n)).collect();
        assert_eq!(at, [7, ecx, seen, 3, 0x8000, 5, 6, 8]);
    }
}
