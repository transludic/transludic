//! Per-function differential test against a CPU emulator (native Linux only): the translated
//! side of deusex-web tools/difftest (whose other side runs the same guest bytes under Unicorn).
//!
//! THESEUS_UCDIFF=<dir>: once the program's modules are mapped and the process is set up (before
//! any DllMain or the entry point run), write the guest memory image and the facts the emulator
//! needs (`image.txt`, `image.bin`), then run every case of `<dir>/cases.txt` and write
//! `<dir>/results.txt`, and exit. Without a cases file only the image is written.
//!
//! A case is a CPU state (general registers, EFLAGS, x87 stack and control word, xmm0-7) and
//! memory patches (the stack with the return address MARK on top, snapshot pages), entered at a
//! translated block (a function's entry, or any block when bisecting). Each runs in a forked
//! child, so cases start from the same memory. The function runs to its `ret` to MARK.
//!
//! Calls out of the function are boundaries, stubbed identically on both sides: the bound on
//! nested translated calls (Context::depth) is set so that the function under test runs and
//! every function it calls refuses entry and hands its address back here; builtins called
//! directly (call_builtin_at) reach stubs that replace the program's builtins. A stub records
//! the call (target, esp, eax ecx edx and six stack words), pops the return address and the
//! target's stdcall bytes (`<dir>/stubs.txt`: `<addr> <pop bytes> <float result> <x87 pops>`), returns
//! STUB_EAX + 16n in eax (n: the call's number in the case; a page of the stub heap, so code
//! may use it as a pointer), STUB_EDX + 16n in edx, n + 0.5 on the x87 stack for a float result,
//! and continues at the return address. Control reaching a block of another chunk of the same
//! function (`<dir>/funcs.map`, tc's, merged) continues there.
//!
//! The result: where it stopped (`ok`, `fault`, `panic <message>`, `timeout`), the registers,
//! the x87 stack, xmm0-7, the calls, and every byte of guest memory the run changed (soft-dirty
//! pages compared with the case's starting memory).

use std::collections::HashMap;
use std::io::Write;

use runtime::{Cont, ContFn, Context};

/// The return address of a case: outside guest memory, never code.
const MARK: u32 = 0xffff_fff0;
/// Pages of zeros a stub's eax points into (the stub heap): STUB_EAX's page is mapped there.
const STUB_HEAP_SIZE: u32 = 0x10_0000;
const STUB_EDX: u32 = 0x5cd0_0000;
const STACK_SIZE: u32 = 0x10_0000;

/// What the harness needs in the child (set before the fork).
#[derive(Default)]
struct Env {
    /// stub table: target -> (bytes popped besides the return address, float result, x87
    /// values popped first: the C runtime's _CI* helpers take theirs on the x87 stack)
    stubs: HashMap<u32, (u32, bool, u32)>,
    /// block start -> the function groups (tc's split chunks share one) it is a block of
    groups: HashMap<u32, Vec<u32>>,
    /// The groups that make calls (funcs.map's F lines): a leaf can fall or jump into another
    /// function, which then runs as part of the case (difftest.py on_block does the same).
    calls: std::collections::HashSet<u32>,
    /// funcs.map's `x` lines: return address -> the x87 depth change the plan assumes.
    x87_sites: HashMap<u32, i32>,
    /// The builtins' addresses, in the program's table order (index = stub number).
    builtins: Vec<u32>,
    stub_heap: u32,
}

static mut ENV: Option<Env> = None;

/// The harness's Env: set by run/snap before any case runs (an empty one otherwise, which stubs
/// every call as unknown).
#[allow(static_mut_refs)]
fn env() -> &'static Env {
    static EMPTY: std::sync::OnceLock<Env> = std::sync::OnceLock::new();
    match unsafe { ENV.as_ref() } {
        Some(e) => e,
        None => EMPTY.get_or_init(Env::default),
    }
}

/// A call out of the function, in order.
struct Event {
    target: u32,
    esp: u32,
    regs: [u32; 3],
    args: [u32; 6],
    unknown_pop: bool,
}

thread_local! {
    static EV0: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static EVENTS: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn active() -> bool {
    envvar::var_os("THESEUS_UCDIFF").is_some()
}

/// Stub `n`: builtin number n of the program, called directly (call_builtin_at pushed a marker
/// return address, which the stub pops as the builtin would).
fn bstub<const N: usize>(ctx: &mut Context) -> Cont {
    let addr = env().builtins.get(N).copied().unwrap_or(0);
    stub(ctx, addr, false);
    Cont(Context::return_from_x86, 0)
}

macro_rules! row {
    ($a:literal, $b:literal) => {
        [
            bstub::<{ 256 * $a + 16 * $b }> as ContFn,
            bstub::<{ 256 * $a + 16 * $b + 1 }>,
            bstub::<{ 256 * $a + 16 * $b + 2 }>,
            bstub::<{ 256 * $a + 16 * $b + 3 }>,
            bstub::<{ 256 * $a + 16 * $b + 4 }>,
            bstub::<{ 256 * $a + 16 * $b + 5 }>,
            bstub::<{ 256 * $a + 16 * $b + 6 }>,
            bstub::<{ 256 * $a + 16 * $b + 7 }>,
            bstub::<{ 256 * $a + 16 * $b + 8 }>,
            bstub::<{ 256 * $a + 16 * $b + 9 }>,
            bstub::<{ 256 * $a + 16 * $b + 10 }>,
            bstub::<{ 256 * $a + 16 * $b + 11 }>,
            bstub::<{ 256 * $a + 16 * $b + 12 }>,
            bstub::<{ 256 * $a + 16 * $b + 13 }>,
            bstub::<{ 256 * $a + 16 * $b + 14 }>,
            bstub::<{ 256 * $a + 16 * $b + 15 }>,
        ]
    };
}
macro_rules! plane {
    ($a:literal) => {
        [
            row!($a, 0),
            row!($a, 1),
            row!($a, 2),
            row!($a, 3),
            row!($a, 4),
            row!($a, 5),
            row!($a, 6),
            row!($a, 7),
            row!($a, 8),
            row!($a, 9),
            row!($a, 10),
            row!($a, 11),
            row!($a, 12),
            row!($a, 13),
            row!($a, 14),
            row!($a, 15),
        ]
    };
}
static STUBS: [[[ContFn; 16]; 16]; 16] = [
    plane!(0),
    plane!(1),
    plane!(2),
    plane!(3),
    plane!(4),
    plane!(5),
    plane!(6),
    plane!(7),
    plane!(8),
    plane!(9),
    plane!(10),
    plane!(11),
    plane!(12),
    plane!(13),
    plane!(14),
    plane!(15),
];

/// The stub's effect (see the module comment). `popped_ret`: the return address is a guest
/// one (a call out through dispatch), not call_builtin's marker. Returns the return address.
fn stub(ctx: &mut Context, target: u32, guest_ret: bool) -> u32 {
    let e = env();
    let r = &mut ctx.cpu.regs;
    let esp = r.esp;
    let mut args = [0u32; 6];
    for (a, off) in args.iter_mut().zip((4u32..).step_by(4)) {
        *a = ctx.memory.read::<u32>(esp.wrapping_add(off));
    }
    let (pop, fret, fpop, unknown) = match e.stubs.get(&target) {
        Some(&(p, f, k)) => (p, f, k, false),
        None => (0, false, 0, true),
    };
    let n = EVENTS.with(|ev| {
        let mut ev = ev.borrow_mut();
        ev.push(Event {
            target,
            esp,
            regs: [r.eax, r.ecx, r.edx],
            args,
            unknown_pop: unknown,
        });
        EV0.with(|c| c.get())
            .wrapping_add(ev.len() as u32)
            .wrapping_sub(1)
    });
    let ret = ctx.memory.read::<u32>(esp);
    let r = &mut ctx.cpu.regs;
    r.esp = esp.wrapping_add(4).wrapping_add(pop);
    r.eax = e.stub_heap.wrapping_add((n & 0xff).wrapping_shl(12));
    r.edx = STUB_EDX.wrapping_add(n.wrapping_mul(16));
    // The x87: what the translation's static plan assumes for this call, if it has one (the
    // return address's `x` line in funcs.map), else the target's own effect.
    let site = if guest_ret {
        ret
    } else {
        ctx.cpu.regs.eip_context
    };
    let (fpop, fpush) = match e.x87_sites.get(&site) {
        Some(&d) => match d.saturating_add(fpop as i32) {
            net if net >= 0 => (fpop, net as u32),
            _ => (d.unsigned_abs(), 0),
        },
        None => (fpop, fret as u32),
    };
    for _ in 0..fpop {
        ctx.cpu.fpu.pop();
    }
    for k in 0..fpush {
        ctx.cpu.fpu.push(n as f64 + 0.5 + k as f64);
    }
    ret
}

/// A case from cases.txt.
#[derive(Default)]
struct Case {
    id: String,
    pc: u32,
    group: u32,
    /// The number of the case's first call out (a case resumed mid-function counts on).
    ev0: u32,
    regs: [u32; 8],
    eflags: u32,
    cw: u16,
    /// st(0) first, as f64 bits
    fpu: Vec<u64>,
    xmm: [u128; 8],
    /// mm0-7 (kept apart from the x87 stack here; the reference aliases them).
    mm: Option<[u64; 8]>,
    mem: Vec<(u32, Vec<u8>)>,
}

fn hex(s: &str) -> u64 {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).unwrap_or(0)
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks_exact(2)
        .map(|p| {
            std::str::from_utf8(p)
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .unwrap_or(0)
        })
        .collect()
}

fn parse_cases(text: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut c = Case::default();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        // A missing field reads as 0 (a malformed line makes a wrong case, not a crash).
        let at = |i: usize| w.get(i).copied().unwrap_or("0");
        let rest = w.get(1..).unwrap_or(&[]);
        match w.first().copied() {
            Some("case") => {
                c = Case {
                    id: at(1).to_string(),
                    pc: hex(at(2)) as u32,
                    group: hex(at(3)) as u32,
                    ev0: hex(at(4)) as u32,
                    cw: 0x27f,
                    ..Default::default()
                }
            }
            Some("r") => {
                for (r, v) in c.regs.iter_mut().zip(rest) {
                    *r = hex(v) as u32;
                }
                c.eflags = hex(at(9)) as u32;
            }
            Some("f") => {
                c.cw = hex(at(1)) as u16;
                c.fpu = w.get(2..).unwrap_or(&[]).iter().map(|v| hex(v)).collect();
            }
            Some("x") => {
                for (x, v) in c.xmm.iter_mut().zip(rest) {
                    *x = u128::from_str_radix(v, 16).unwrap_or(0);
                }
            }
            Some("mm") => {
                let mut mm = [0u64; 8];
                for (m, v) in mm.iter_mut().zip(rest) {
                    *m = hex(v);
                }
                c.mm = Some(mm);
            }
            Some("m") => c.mem.push((hex(at(1)) as u32, unhex(at(2)))),
            Some("end") => cases.push(std::mem::take(&mut c)),
            _ => {}
        }
    }
    cases
}

/// A pipe and a fork, for a child that reports through the pipe's write end: (pid, [read, write]),
/// pid 0 in the child. None, logged, if either fails: a failed fork has no child to wait for
/// (issues 2363/2364: hookbench's in_child went on to waitpid(-1), which reaps whichever child
/// of the process ends next, and a test thread's Command::output() then failed with ECHILD;
/// this file's two forks did the same).
fn fork_with_pipe(what: &str) -> Option<(libc::pid_t, [i32; 2])> {
    let mut fds = [0i32; 2];
    // SAFETY: fds has room for the two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        log::warn!("{what}: pipe: {}", std::io::Error::last_os_error());
        return None;
    }
    // SAFETY: the child only runs its caller's single-threaded code and exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        let e = std::io::Error::last_os_error();
        // SAFETY: both ends are ours and nothing else holds them.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        log::warn!("{what}: fork: {e}");
        return None;
    }
    Some((pid, fds))
}

/// Wait for `pid`, a child fork_with_pipe made, once. Only a real pid: waitpid with -1 or 0 takes
/// any child of the process (or of its group), someone else's.
fn reap(pid: libc::pid_t) {
    if pid <= 0 {
        return;
    }
    loop {
        // SAFETY: a plain wait on our own child.
        let r = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
}

fn write_all(fd: i32, mut b: &[u8]) {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n <= 0 {
            return;
        }
        b = b.get(n as usize..).unwrap_or(&[]);
    }
}

static mut CHILD_FD: i32 = -1;

extern "C" fn on_fault(_sig: i32) {
    fault_exit(0, false);
}

/// A guest fault in the child: report where (the guest address, when it is one) and exit.
static mut GUEST_BASE: usize = 0;

extern "C" fn on_fault_info(sig: i32, info: *mut libc::siginfo_t, _uctx: *mut libc::c_void) {
    let at = unsafe { (*info).si_addr() } as usize;
    let base = unsafe { GUEST_BASE };
    let known = sig == libc::SIGSEGV || sig == libc::SIGBUS;
    fault_exit(
        at.wrapping_sub(base),
        known && at >= base && at.wrapping_sub(base) < 1 << 33,
    );
}

fn fault_exit(addr: usize, known: bool) {
    unsafe {
        let mut msg = *b"\nstop fault 0000000000\n";
        let n = if known {
            // The 10 hex digits after "stop fault ", most significant first.
            for (k, slot) in msg.iter_mut().skip(13).take(10).enumerate() {
                let shift = 36usize.wrapping_sub(k.wrapping_mul(4));
                let d = addr.wrapping_shr(shift as u32) & 15;
                *slot = b"0123456789abcdef".get(d).copied().unwrap_or(b'?');
            }
            msg.len()
        } else {
            if let Some(m) = msg.get_mut(12) {
                *m = b'\n';
            }
            13
        };
        libc::write(CHILD_FD, msg.as_ptr().cast(), n);
        libc::_exit(3);
    }
}

/// The child's run of one case: writes its report to `fd`.
fn run_case(ctx: &mut Context, c: &Case, fd: i32, guest_len: usize) {
    unsafe {
        CHILD_FD = fd;
        GUEST_BASE = ctx.memory.as_ptr() as usize;
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_fault_info as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
        libc::signal(libc::SIGALRM, on_timeout as *const () as libc::sighandler_t);
        libc::alarm(3);
    }
    std::panic::set_hook(Box::new(|_| {}));
    runtime::set_tsc_frozen(true);
    EV0.set(c.ev0);
    for (addr, bytes) in &c.mem {
        let a = *addr as usize;
        // (A patch past guest memory is dropped; the case then differs, not the harness.)
        let dst = ctx.memory.bytes.get_mut(a..).unwrap_or_default();
        dst.iter_mut().zip(bytes).for_each(|(d, s)| *d = *s);
    }
    let r = &mut ctx.cpu.regs;
    [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = c.regs;
    ctx.cpu.flags = runtime::Flags::from_bits_retain(c.eflags);
    let f = &mut ctx.cpu.fpu;
    *f = Default::default();
    // Status 0, as after fninit (the reference's prelude); the runtime starts with C3 set.
    f.cc = 0;
    f.control = c.cw;
    for &v in c.fpu.iter().rev() {
        f.push(f64::from_bits(v));
    }
    #[cfg(feature = "x64")]
    ctx.cpu64.xmm[..8].copy_from_slice(&c.xmm);
    let mm = c.mm.unwrap_or_default();
    let x = &mut ctx.cpu.mmx;
    [x.mm0, x.mm1, x.mm2, x.mm3, x.mm4, x.mm5, x.mm6, x.mm7] = mm.map(runtime::m64);
    prepare(ctx);
    // Writes from here on are the run's.
    let _ = std::fs::write("/proc/self/clear_refs", "4");
    let mut out = String::new();
    let stop = run_from(ctx, c.pc, c.group);
    use std::fmt::Write as _;
    let r = &ctx.cpu.regs;
    let _ = writeln!(
        out,
        "r {:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
        r.eax,
        r.ecx,
        r.edx,
        r.ebx,
        r.esp,
        r.ebp,
        r.esi,
        r.edi,
        ctx.cpu.flags.bits()
    );
    let f = &ctx.cpu.fpu;
    let _ = write!(out, "f {:x}", f.control);
    for k in 0..8usize.saturating_sub(f.st_top) {
        let _ = write!(out, " {:x}", f.get(k).to_bits());
    }
    out.push('\n');
    let x = &ctx.cpu.mmx;
    out.push_str("mm");
    for v in [x.mm0, x.mm1, x.mm2, x.mm3, x.mm4, x.mm5, x.mm6, x.mm7] {
        let _ = write!(out, " {:x}", runtime::m64_to_u64(v));
    }
    out.push('\n');
    #[cfg(feature = "x64")]
    {
        out.push('x');
        for k in 0..8 {
            let _ = write!(out, " {:x}", ctx.cpu64.xmm[k]);
        }
        out.push('\n');
    }
    EVENTS.with(|ev| {
        for (k, e) in ev.borrow().iter().enumerate() {
            let n = (c.ev0 as usize).wrapping_add(k);
            let _ = write!(
                out,
                "e {n} {:x} {:x} {:x} {:x} {:x}",
                e.target, e.esp, e.regs[0], e.regs[1], e.regs[2]
            );
            for a in e.args {
                let _ = write!(out, " {a:x}");
            }
            let _ = writeln!(out, "{}", if e.unknown_pop { " ?" } else { "" });
        }
    });
    write_all(fd, out.as_bytes());
    let stop = if dirty_pages(ctx, fd, guest_len) {
        stop
    } else {
        // A run over guest memory (a loop with a wild count): inconclusive, as a time limit.
        "bigwrite".to_string()
    };
    write_all(fd, format!("stop {stop}\n").as_bytes());
}

/// In a child about to run a case: builtins called directly go to the stubs, nothing cached from
/// the parent's run, and the depth bound set.
fn prepare(ctx: &mut Context) {
    let e = env();
    let table: Vec<(u32, ContFn)> = ctx
        .blocks
        .iter()
        .map(|(a, f)| {
            let stub = e.builtins.iter().position(|&b| b == a).and_then(|n| {
                STUBS
                    .get(n >> 8)
                    .and_then(|p| p.get((n >> 4) & 15))
                    .and_then(|r| r.get(n & 15))
            });
            (a, stub.copied().unwrap_or(f))
        })
        .collect();
    ctx.blocks = runtime::CodeMap::made(&table);
    ctx.func_cache = Context::new_func_cache();
    *ctx.cache.borrow_mut() = Default::default();
    // The function under test runs at depth 1 of a bound of 2: it enters, and what it calls
    // (a non-leaf function's callees) refuses and comes back here.
    runtime::interrupt::set_max_depth(2);
}

/// Translated code or a builtin: where a call or return may go. Anything else ends a case as
/// `escape` (both sides stop there: a return to a garbage address after a stub's guess).
/// Whether the return address on the stack follows a call (direct to `a`, or indirect): the
/// depth bound refused a call, rather than code jumping to `a`.
fn called(ctx: &Context, a: u32) -> bool {
    let mem = &ctx.memory.bytes;
    let word = |at: usize| -> Option<u32> {
        let b = mem.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([
            *b.first()?,
            *b.get(1)?,
            *b.get(2)?,
            *b.get(3)?,
        ]))
    };
    let Some(ret) = word(ctx.cpu.regs.esp as usize) else {
        return false;
    };
    // The byte k before the return address (0 when there is none).
    let b = |k: u32| {
        ret.checked_sub(k)
            .and_then(|at| mem.get(at as usize))
            .copied()
            .unwrap_or(0)
    };
    let rel = ret.checked_sub(4).and_then(|at| word(at as usize));
    let direct = b(5) == 0xe8 && rel.is_some_and(|rel| ret.wrapping_add(rel) == a);
    // ff /2 with a modrm and 0, 1, 4 or 5 bytes after it (sib, disp8, disp32).
    let indirect = [(2u32, 1u32), (3, 2), (4, 3), (6, 5), (7, 6)]
        .iter()
        .any(|&(k, m)| b(k) == 0xff && (b(m) >> 3) & 7 == 2);
    direct || indirect
}

fn is_code(ctx: &Context, a: u32) -> bool {
    ctx.find_func_raw(a).is_some() || env().builtins.contains(&a)
}

/// Run from `pc` until the return to MARK: "ok", "timeout" or "panic <message>".
fn run_from(ctx: &mut Context, pc: u32, group: u32) -> String {
    let e = env();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut pc = pc;
        let mut cur = group;
        let group_of = |a: u32| e.groups.get(&a).and_then(|g| g.first().copied());
        for _ in 0..100_000 {
            ctx.depth = 1;
            let a = ctx.dispatch(pc);
            if a == MARK {
                return "ok".to_string();
            }
            // Another chunk of the function continues it; its own entry is a (recursive) call
            // the depth bound refused.
            let internal = a != cur && e.groups.get(&a).is_some_and(|g| g.contains(&cur));
            if !internal && !is_code(ctx, a) {
                return format!("escape {a:x}");
            }
            if internal {
                pc = a;
                continue;
            }
            // A leaf going on into another function by a jump or by falling through (not a
            // call): that function is now the one under test.
            if !e.calls.contains(&cur) && !called(ctx, a) {
                if let Some(g) = group_of(a) {
                    cur = g;
                    pc = a;
                    continue;
                }
            }
            let ret = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
            // A call from code a leaf fell into: that code's function goes on after it.
            if !e.calls.contains(&cur) {
                if let Some(g) = group_of(ret) {
                    cur = g;
                }
            }
            pc = stub(ctx, a, true);
            if pc == MARK {
                return "ok".to_string();
            }
            if !is_code(ctx, pc) {
                return format!("escape {pc:x}");
            }
        }
        "timeout".to_string()
    }));
    match res {
        Ok(s) => s,
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            format!("panic {}", msg.replace('\n', " "))
        }
    }
}

extern "C" fn on_timeout(_sig: i32) {
    unsafe {
        let msg = b"\nstop timeout\n";
        libc::write(CHILD_FD, msg.as_ptr().cast(), msg.len());
        libc::_exit(4);
    }
}

/// `p <page address> <4096 bytes as hex>` for every guest page written since clear_refs.
/// Pages written: at most MAX_DIRTY_PAGES are reported (false if there were more).
const MAX_DIRTY_PAGES: usize = 256;

fn dirty_pages(ctx: &Context, fd: i32, guest_len: usize) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let base = ctx.memory.as_ptr() as usize;
    let Ok(mut pm) = std::fs::File::open("/proc/self/pagemap") else {
        return true;
    };
    let mut dirty = Vec::new();
    let first = base >> 12;
    let pages = guest_len.div_ceil(4096);
    let mut buf = vec![0u8; 8 * 4096];
    let mut k = 0usize;
    while k < pages {
        let n = pages.saturating_sub(k).min(4096);
        let Some(chunk) = buf.get_mut(..n.saturating_mul(8)) else {
            break;
        };
        let at = first.saturating_add(k).saturating_mul(8) as u64;
        if pm.seek(SeekFrom::Start(at)).is_err() || pm.read_exact(chunk).is_err() {
            break;
        }
        for (j, e) in chunk.chunks_exact(8).enumerate() {
            let v = e
                .iter()
                .rev()
                .fold(0u64, |v, &b| v.wrapping_shl(8) | b as u64);
            if v >> 55 & 1 == 1 {
                // A host page of the guest memory: its guest address (the base is page aligned
                // or not; take the whole host page clipped to the guest).
                let host = first.saturating_add(k).saturating_add(j).wrapping_shl(12);
                let lo = host.saturating_sub(base);
                let hi = host
                    .saturating_add(4096)
                    .saturating_sub(base)
                    .min(guest_len);
                if lo >= hi {
                    continue;
                }
                if dirty.len() == MAX_DIRTY_PAGES {
                    return false;
                }
                dirty.push((lo, hi));
            }
        }
        k = k.saturating_add(n);
    }
    for (lo, hi) in dirty {
        let mut line = format!("p {lo:x} ");
        for b in ctx.memory.bytes.get(lo..hi).unwrap_or(&[]) {
            line.push_str(&format!("{b:02x}"));
        }
        line.push('\n');
        write_all(fd, line.as_bytes());
    }
    true
}

/// Fork, run the case in the child, return what it wrote.
fn in_child(ctx: &mut Context, c: &Case, guest_len: usize) -> String {
    let Some((pid, fds)) = fork_with_pipe("ucdiff") else {
        return String::new();
    };
    if pid == 0 {
        unsafe { libc::close(fds[0]) };
        run_case(ctx, c, fds[1], guest_len);
        unsafe { libc::_exit(0) };
    }
    unsafe { libc::close(fds[1]) };
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = unsafe { libc::read(fds[0], buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(buf.get(..n as usize).unwrap_or(&[]));
    }
    unsafe { libc::close(fds[0]) };
    reap(pid);
    String::from_utf8_lossy(&out).into_owned()
}

/// The run's memory writes: changed bytes of the dirty pages against the case's starting memory
/// (the image with the case's patches), as runs `w <addr> <hex>`.
fn diff_pages(ctx: &Context, c: &Case, report: &str, out: &mut String) {
    use std::fmt::Write as _;
    for line in report.lines() {
        let Some(rest) = line.strip_prefix("p ") else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let Some((addr, bytes)) = rest.split_once(' ') else {
            continue;
        };
        let lo = hex(addr) as usize;
        let after = unhex(bytes);
        let end = lo.saturating_add(after.len());
        let Some(mem) = ctx.memory.bytes.get(lo..end) else {
            continue;
        };
        // The case's starting memory over this page: the image, then the case's patches.
        let mut before = mem.to_vec();
        for (a, b) in &c.mem {
            let a = *a as usize;
            for (off, &v) in b.iter().enumerate() {
                let at = a.saturating_add(off);
                if let Some(slot) = at.checked_sub(lo).and_then(|i| before.get_mut(i)) {
                    *slot = v;
                }
            }
        }
        // Runs of changed bytes: `w <addr> <hex>`.
        let mut run: Option<usize> = None;
        for (i, (&x, &y)) in after.iter().zip(&before).chain([(&0, &0)]).enumerate() {
            let changed = i < after.len() && x != y;
            match (changed, run) {
                (true, None) => {
                    let _ = write!(out, "w {:x} ", lo.saturating_add(i));
                    run = Some(i);
                }
                (false, Some(_)) => {
                    out.push('\n');
                    run = None;
                }
                _ => {}
            }
            if changed {
                let _ = write!(out, "{x:02x}");
            }
        }
    }
}

fn load_env(dir: &str, ctx: &Context, stub_heap: u32) -> Env {
    let mut stubs = HashMap::new();
    if let Ok(t) = std::fs::read_to_string(format!("{dir}/stubs.txt")) {
        for l in t.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            if let [addr, pop, fret, rest @ ..] = w.as_slice() {
                if !l.starts_with('#') {
                    let fpop = rest.first().map_or(0, |v| hex(v) as u32);
                    stubs.insert(hex(addr) as u32, (hex(pop) as u32, *fret == "1", fpop));
                }
            }
        }
    }
    let mut groups: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut calls = std::collections::HashSet::new();
    let mut x87_sites = HashMap::new();
    if let Ok(t) = std::fs::read_to_string(format!("{dir}/funcs.map")) {
        let mut group = 0;
        for l in t.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            let at = |i: usize| w.get(i).copied().unwrap_or("0");
            match w.first().copied() {
                Some("F") => {
                    group = hex(at(2)) as u32;
                    if w.get(5) == Some(&"1") {
                        calls.insert(group);
                    }
                }
                Some("x") => {
                    x87_sites.insert(hex(at(1)) as u32, at(2).parse().unwrap_or(0));
                }
                Some("b") => {
                    let g = groups.entry(hex(at(1)) as u32).or_default();
                    if !g.contains(&group) {
                        g.push(group);
                    }
                }
                _ => {}
            }
        }
    }
    // Builtins: the program's table entries outside its translated modules (all of them in a
    // function-mode program, but the trampoline's own markers).
    let builtins: Vec<u32> = ctx
        .blocks
        .iter()
        .map(|(a, _)| a)
        .filter(|&a| a != runtime::RETURN_FROM_X86_ADDR32)
        .collect();
    assert!(builtins.len() <= 4096, "ucdiff: more than 4096 builtins");
    Env {
        stubs,
        groups,
        calls,
        x87_sites,
        builtins,
        stub_heap,
    }
}

/// Verify the binary was built with checked-depth compiled functions (portable `.ll` via
/// `TCIR_CHECKED_DEPTH=1` or Rust mode), because `ucdiff` bounds callees with `max_depth(2)`.
fn require_checked_depth(funcs: runtime::CodeMap<runtime::FuncFn>) -> Result<(), &'static str> {
    if funcs.has_ir_bodies() {
        Err(
            "ucdiff: THESEUS_UCDIFF requires checked-depth compiled code (rebuild with TCIR_CHECKED_DEPTH=1)",
        )
    } else {
        Ok(())
    }
}

/// Run the harness (see the module comment) and exit.
pub fn run(ctx: &mut Context) -> ! {
    if let Err(msg) = require_checked_depth(ctx.funcs) {
        eprintln!("{msg}");
        std::process::exit(2);
    }
    let dir = envvar::var("THESEUS_UCDIFF").unwrap_or_else(|_| ".".into());
    let create = |name: &str| -> std::fs::File {
        match std::fs::File::create(format!("{dir}/{name}")) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("ucdiff: can't write {dir}/{name}: {e}");
                std::process::exit(2);
            }
        }
    };
    let (stack, heap) = {
        let mut m = crate::hooks::mappings();
        (
            m.alloc("ucdiff stack".into(), STACK_SIZE),
            m.alloc("ucdiff stub heap".into(), STUB_HEAP_SIZE),
        )
    };
    let guest_len = ctx.memory.bytes.len();
    // The image: every mapping's bytes.
    {
        let maps = crate::hooks::mappings().vec().clone();
        let mut txt = create("image.txt");
        let mut bin = std::io::BufWriter::new(create("image.bin"));
        let _ = writeln!(txt, "guest_size {guest_len:x}");
        let _ = writeln!(txt, "fs_base {:x}", ctx.cpu.regs.fs_base);
        let _ = writeln!(txt, "stack {stack:x} {STACK_SIZE:x}");
        let _ = writeln!(txt, "stub_heap {heap:x} {STUB_HEAP_SIZE:x}");
        let _ = writeln!(txt, "stub_edx {STUB_EDX:x}");
        let _ = writeln!(txt, "mark {MARK:x}");
        let _ = writeln!(txt, "xmm {}", cfg!(feature = "x64") as u8);
        let mut off = 0u64;
        for m in &maps {
            let (a, s) = (m.addr as usize, m.size as usize);
            let Some(bytes) = ctx.memory.bytes.get(a..a.saturating_add(s)) else {
                continue; // past guest memory
            };
            if bytes.iter().all(|&b| b == 0) {
                continue;
            }
            let _ = writeln!(txt, "map {a:x} {s:x} {off:x} {}", m.desc.replace(' ', "_"));
            let _ = bin.write_all(bytes);
            off = off.wrapping_add(s as u64);
        }
        for (a, _) in ctx.blocks.iter() {
            let _ = writeln!(txt, "builtin {a:x}");
        }
    }
    let env = load_env(&dir, ctx, heap);
    unsafe { ENV = Some(env) };
    let Ok(text) = std::fs::read_to_string(format!("{dir}/cases.txt")) else {
        eprintln!("ucdiff: image written to {dir}; no cases.txt");
        std::process::exit(0);
    };
    let cases = parse_cases(&text);
    let mut res = std::io::BufWriter::new(create("results.txt"));
    let t0 = std::time::Instant::now();
    for c in &cases {
        let report = in_child(ctx, c, guest_len);
        let mut out = format!("case {}\n", c.id);
        diff_pages(ctx, c, &report, &mut out);
        if !out.contains("\nstop ") {
            out.push_str("stop fault\n");
        }
        out.push_str("end\n");
        let _ = res.write_all(out.as_bytes());
    }
    let _ = res.flush();
    eprintln!(
        "ucdiff: {} cases in {:.1}s",
        cases.len(),
        t0.elapsed().as_secs_f64()
    );
    std::process::exit(0);
}

// ---------------------------------------------------------------------------------------------
// THESEUS_UCSNAP=<work dir>[,<per site>[,<total>[,<every>]]]: during a normal run of the program,
// sample real states for the differential test. After every `every`-th builtin call (default
// 50) that returns into translated code, while fewer than `total` (default 2000) samples are
// taken and fewer than `per site` (default 4) at that return address, fork: the child runs the
// rest of the calling function from the return address as a case would (calls out stubbed, the
// stub table and funcs map from the work dir of an earlier difftest run), with guest memory
// protected so that every page it touches is recorded as it was before, and appends the state
// and those pages as a case to <work dir>/snap.txt. The program itself goes on unchanged.

pub static SNAP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct SnapCfg {
    dir: String,
    per_site: u32,
    total: u32,
    every: u32,
}

static SNAP_CFG: std::sync::OnceLock<SnapCfg> = std::sync::OnceLock::new();

pub fn install_snap() {
    let Ok(v) = envvar::var("THESEUS_UCSNAP") else {
        return;
    };
    let mut it = v.split(',');
    let dir = it.next().unwrap_or(".").to_string();
    let mut num = |d: u32| it.next().and_then(|s| s.parse().ok()).unwrap_or(d);
    let cfg = SnapCfg {
        dir,
        per_site: num(4),
        total: num(2000),
        every: num(50).max(1),
    };
    let _ = SNAP_CFG.set(cfg);
    SNAP_ON.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Pages a snapshot child touched: guest offset of the host page and its bytes before.
const TOUCH_MAX: usize = 2048;
static mut TOUCH_BASE: usize = 0;
static mut TOUCH_LEN: usize = 0;
static mut TOUCH_N: usize = 0;
static mut TOUCH_ADDR: [usize; TOUCH_MAX] = [0; TOUCH_MAX];
static mut TOUCH_BUF: *mut u8 = std::ptr::null_mut();

extern "C" fn on_touch(_sig: i32, info: *mut libc::siginfo_t, _uctx: *mut libc::c_void) {
    unsafe {
        let at = (*info).si_addr() as usize;
        let (base, len) = (TOUCH_BASE, TOUCH_LEN);
        let page = at & !0xfff;
        let n = TOUCH_N;
        #[allow(static_mut_refs)]
        let Some(slot) = TOUCH_ADDR.get_mut(n) else {
            on_fault(0); // more pages than TOUCH_MAX: the sample is dropped
            return;
        };
        if at < base || at.wrapping_sub(base) >= len {
            on_fault(0);
            return;
        }
        libc::mprotect(
            page as *mut libc::c_void,
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
        );
        std::ptr::copy_nonoverlapping(
            page as *const u8,
            TOUCH_BUF.wrapping_add(n.wrapping_shl(12)),
            4096,
        );
        *slot = page;
        TOUCH_N = n.wrapping_add(1);
    }
}

pub fn snap(ctx: &mut Context, return_addr: u32) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    static TAKEN: AtomicU32 = AtomicU32::new(0);
    static SITES: std::sync::Mutex<Option<HashMap<u32, u32>>> = std::sync::Mutex::new(None);
    let Some(cfg) = SNAP_CFG.get() else { return };
    if CALLS.fetch_add(1, Relaxed).checked_rem(cfg.every) != Some(0) {
        return;
    }
    if TAKEN.load(Relaxed) >= cfg.total {
        SNAP_ON.store(false, Relaxed);
        return;
    }
    let r = if return_addr == runtime::RETURN_FROM_X86_ADDR32 {
        ctx.cpu.regs.eip_context
    } else {
        return_addr
    };
    if r == 0 || ctx.find_func_raw(r).is_none() {
        return;
    }
    {
        let Ok(mut sites) = SITES.lock() else {
            return;
        };
        let n = sites.get_or_insert_with(HashMap::new).entry(r).or_insert(0);
        if *n >= cfg.per_site {
            return;
        }
        *n = n.saturating_add(1);
    }
    #[allow(static_mut_refs)]
    if unsafe { ENV.is_none() } {
        let heap = std::fs::read_to_string(format!("{}/image.txt", cfg.dir))
            .ok()
            .and_then(|t| {
                t.lines().find_map(|l| {
                    l.strip_prefix("stub_heap ")
                        .and_then(|v| v.split(' ').next())
                        .map(|v| hex(v) as u32)
                })
            });
        let Some(heap) = heap else {
            log::warn!(
                "THESEUS_UCSNAP: no image.txt in {} (run tools/difftest.sh first)",
                cfg.dir
            );
            SNAP_ON.store(false, Relaxed);
            return;
        };
        let env = load_env(&cfg.dir, ctx, heap);
        unsafe { ENV = Some(env) };
    }
    let k = TAKEN.fetch_add(1, Relaxed);
    let saved = ctx.cpu.clone();
    #[allow(unused_mut)]
    let mut xmm = [0u128; 8];
    #[cfg(feature = "x64")]
    for (d, s) in xmm.iter_mut().zip(ctx.cpu64.xmm.iter()) {
        *d = *s;
    }
    let guest_len = ctx.memory.bytes.len();
    // The child runs on a copy of everything; restore ours after (the child changes nothing here,
    // but the fork's return comes back through this frame in both).
    let Some((pid, fds)) = fork_with_pipe("THESEUS_UCSNAP") else {
        return;
    };
    if pid == 0 {
        unsafe {
            libc::close(fds[0]);
            CHILD_FD = fds[1];
            libc::signal(libc::SIGALRM, on_timeout as *const () as libc::sighandler_t);
            libc::alarm(5);
            TOUCH_BASE = ctx.memory.as_ptr() as usize;
            TOUCH_LEN = guest_len;
            TOUCH_BUF = Box::leak(vec![0u8; TOUCH_MAX * 4096].into_boxed_slice()).as_mut_ptr();
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_touch as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO;
            libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
            libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
        }
        std::panic::set_hook(Box::new(|_| {}));
        runtime::set_tsc_frozen(true);
        prepare(ctx);
        let base = ctx.memory.as_ptr() as usize;
        let lo = base & !0xfff;
        let hi = base.wrapping_add(guest_len).wrapping_add(0xfff) & !0xfff;
        let len = hi.wrapping_sub(lo);
        let esp = ctx.cpu.regs.esp;
        unsafe { libc::mprotect(lo as *mut libc::c_void, len, libc::PROT_NONE) };
        let (stop, ret) = snap_run(ctx, r);
        unsafe {
            libc::mprotect(
                lo as *mut libc::c_void,
                len,
                libc::PROT_READ | libc::PROT_WRITE,
            )
        };
        // The slot the function's return address was popped from: MARK goes there in the case.
        let slot = ret.and_then(|(c, esp1)| {
            (esp.max(esp1.saturating_sub(0x1004))..esp1)
                .rev()
                .step_by(1)
                .filter(|a| esp1.wrapping_sub(*a) & 3 == 0)
                .find(|&a| ctx.memory.read::<u32>(a) == c)
        });
        let Some(slot) = slot else {
            unsafe { libc::_exit(0) };
        };
        use std::fmt::Write as _;
        let mut out = String::new();
        let rr = &saved.regs;
        let _ = writeln!(out, "case snap.{k} {r:x} 0 0");
        let _ = writeln!(
            out,
            "r {:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            rr.eax,
            rr.ecx,
            rr.edx,
            rr.ebx,
            rr.esp,
            rr.ebp,
            rr.esi,
            rr.edi,
            saved.flags.bits()
        );
        let f = &saved.fpu;
        let _ = write!(out, "f {:x}", f.control);
        for j in 0..8usize.saturating_sub(f.st_top) {
            let _ = write!(out, " {:x}", f.get(j).to_bits());
        }
        out.push('\n');
        out.push('x');
        for v in xmm {
            let _ = write!(out, " {v:x}");
        }
        out.push('\n');
        let _ = writeln!(out, "# stop {stop}");
        #[allow(static_mut_refs)]
        let touched = unsafe { TOUCH_ADDR.get(..TOUCH_N).unwrap_or(&[]) };
        for (j, &host) in touched.iter().enumerate() {
            // The guest part of the host page: [glo, ghi) in guest offsets.
            let glo = host.max(base).wrapping_sub(base);
            let ghi = host
                .wrapping_add(4096)
                .min(base.wrapping_add(guest_len))
                .wrapping_sub(base);
            if glo >= ghi {
                continue;
            }
            let from = j
                .wrapping_shl(12)
                .wrapping_add(glo.wrapping_add(base).wrapping_sub(host));
            let bytes = unsafe {
                std::slice::from_raw_parts(TOUCH_BUF.wrapping_add(from), ghi.wrapping_sub(glo))
            };
            out.push_str(&format!("m {glo:x} "));
            for b in bytes {
                let _ = write!(out, "{b:02x}");
            }
            out.push('\n');
        }
        let _ = writeln!(out, "m {slot:x} {}", hexle(MARK));
        out.push_str("end\n");
        write_all(fds[1], out.as_bytes());
        unsafe { libc::_exit(0) };
    }
    unsafe { libc::close(fds[1]) };
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 1 << 16];
    loop {
        let n = unsafe { libc::read(fds[0], chunk.as_mut_ptr().cast(), chunk.len()) };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(chunk.get(..n as usize).unwrap_or(&[]));
    }
    unsafe { libc::close(fds[0]) };
    reap(pid);
    if buf.ends_with(b"end\n") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(format!("{}/snap.txt", cfg.dir))
        {
            let _ = f.write_all(&buf);
        }
    }
}

/// A snapshot child's run: from the return address until the function returns to its caller
/// (esp above where it started), calls out stubbed. The return: (address, esp after it).
fn snap_run(ctx: &mut Context, pc: u32) -> (String, Option<(u32, u32)>) {
    let e0 = ctx.cpu.regs.esp;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut pc = pc;
        for _ in 0..10_000 {
            ctx.depth = 1;
            let a = ctx.dispatch(pc);
            if ctx.cpu.regs.esp > e0 {
                return ("ok".to_string(), Some((a, ctx.cpu.regs.esp)));
            }
            pc = stub(ctx, a, true);
        }
        ("timeout".to_string(), None)
    }));
    res.unwrap_or_else(|_| ("panic".to_string(), None))
}

fn hexle(v: u32) -> String {
    v.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use crate::test_util::in_own_process;

    /// Issues 2363/2364: a fork that fails leaves the process's other children alone (in a
    /// full test run fork fails with ENOMEM; here RLIMIT_NPROC makes it fail with EAGAIN, as
    /// this user runs more than one process). In a process of its own: the limit holds for
    /// all its threads.
    #[test]
    fn failed_fork_leaves_other_children_alone() {
        in_own_process(
            concat!(module_path!(), "::failed_fork_leaves_other_children_alone"),
            || {
                let mut sibling = std::process::Command::new("sleep")
                    .arg("0.5")
                    .spawn()
                    .unwrap();
                let mut old = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                // SAFETY: plain rlimit calls on this process.
                assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut old) }, 0);
                let low = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: old.rlim_max,
                };
                assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &low) }, 0);
                let forked = super::fork_with_pipe("test");
                assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &old) }, 0);
                match forked {
                    // The child of a fork that worked (root isn't held to the limit).
                    Some((0, _)) => unsafe { libc::_exit(0) },
                    Some((pid, _)) if pid < 0 => panic!("a failed fork handed back pid {pid}"),
                    Some((pid, fds)) => {
                        eprintln!("fork not limited by RLIMIT_NPROC here (root?)");
                        unsafe {
                            libc::close(fds[0]);
                            libc::close(fds[1]);
                        }
                        super::reap(pid);
                    }
                    None => {}
                }
                // What the callers do with a pid they didn't get: nothing.
                super::reap(-1);
                super::reap(0);
                let status = sibling.wait();
                assert!(
                    status.as_ref().is_ok_and(|s| s.success()),
                    "the sibling's wait: {status:?}"
                );
            },
        );
    }

    /// H3: `ucdiff` requires checked-depth compiled code and refuses unchecked native `IrBodies`.
    #[test]
    fn require_checked_depth_rejects_ir_bodies() {
        unsafe extern "C-unwind" fn dummy_enter(
            _: *mut u8,
            _: *mut u8,
            _: u32,
            _: *const u8,
        ) -> u64 {
            0
        }
        static OFFSETS: [i32; 1] = [0];
        static BODIES: runtime::codemap::IrBodies = runtime::codemap::IrBodies {
            enter: dummy_enter,
            table: OFFSETS.as_ptr(),
            len: 1,
            clear_flags_end: 1,
            clear_df_end: 1,
        };
        static STARTS: [u32; 2] = [0, 1];
        static ROWS: [u32; 1] = [0];
        static TABLES_IR: [runtime::CodeTable<runtime::FuncFn>; 1] = [runtime::CodeTable {
            first: 0x10,
            starts: &STARTS,
            rows: &ROWS,
            fns: &[],
            ir: Some(&BODIES),
        }];
        static TABLES_PORT: [runtime::CodeTable<runtime::FuncFn>; 1] = [runtime::CodeTable {
            first: 0x10,
            starts: &STARTS,
            rows: &ROWS,
            fns: &[],
            ir: None,
        }];
        let ir_map = runtime::CodeMap(&TABLES_IR);
        let port_map = runtime::CodeMap(&TABLES_PORT);
        assert!(super::require_checked_depth(ir_map).is_err());
        assert!(super::require_checked_depth(port_map).is_ok());
    }
}
