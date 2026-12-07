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

#[allow(static_mut_refs)]
fn env() -> &'static Env {
    unsafe { ENV.as_ref().unwrap() }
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
    std::env::var_os("THESEUS_UCDIFF").is_some()
}

/// Stub `n`: builtin number n of the program, called directly (call_builtin_at pushed a marker
/// return address, which the stub pops as the builtin would).
fn bstub<const N: usize>(ctx: &mut Context) -> Cont {
    let addr = env().builtins[N];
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
    for (k, a) in args.iter_mut().enumerate() {
        *a = ctx.memory.read::<u32>(esp.wrapping_add(4 + 4 * k as u32));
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
        EV0.with(|c| c.get()) + ev.len() as u32 - 1
    });
    let ret = ctx.memory.read::<u32>(esp);
    let r = &mut ctx.cpu.regs;
    r.esp = esp.wrapping_add(4 + pop);
    r.eax = e.stub_heap + (n % 256) * 0x1000;
    r.edx = STUB_EDX + 16 * n;
    // The x87: what the translation's static plan assumes for this call, if it has one (the
    // return address's `x` line in funcs.map), else the target's own effect.
    let site = if guest_ret {
        ret
    } else {
        ctx.cpu.regs.eip_context
    };
    let (fpop, fpush) = match e.x87_sites.get(&site) {
        Some(&d) if d + fpop as i32 >= 0 => (fpop, (d + fpop as i32) as u32),
        Some(&d) => ((-d) as u32, 0),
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
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect()
}

fn parse_cases(text: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut c = Case::default();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.first().copied() {
            Some("case") => {
                c = Case {
                    id: w[1].to_string(),
                    pc: hex(w[2]) as u32,
                    group: hex(w[3]) as u32,
                    ev0: w.get(4).map_or(0, |v| hex(v) as u32),
                    cw: 0x27f,
                    ..Default::default()
                }
            }
            Some("r") => {
                for k in 0..8 {
                    c.regs[k] = hex(w[1 + k]) as u32;
                }
                c.eflags = hex(w[9]) as u32;
            }
            Some("f") => {
                c.cw = hex(w[1]) as u16;
                c.fpu = w[2..].iter().map(|v| hex(v)).collect();
            }
            Some("x") => {
                for k in 0..8 {
                    c.xmm[k] = u128::from_str_radix(w[1 + k], 16).unwrap_or(0);
                }
            }
            Some("mm") => {
                let mut mm = [0u64; 8];
                for (k, v) in mm.iter_mut().enumerate() {
                    *v = w.get(1 + k).map_or(0, |v| hex(v));
                }
                c.mm = Some(mm);
            }
            Some("m") => c.mem.push((hex(w[1]) as u32, unhex(w[2]))),
            Some("end") => cases.push(std::mem::take(&mut c)),
            _ => {}
        }
    }
    cases
}

fn write_all(fd: i32, mut b: &[u8]) {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n <= 0 {
            return;
        }
        b = &b[n as usize..];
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
        known && at >= base && at - base < 1 << 33,
    );
}

fn fault_exit(addr: usize, known: bool) {
    unsafe {
        let mut msg = *b"\nstop fault 0000000000\n";
        let n = if known {
            for k in 0..10 {
                let d = ((addr >> (4 * (9 - k))) & 15) as u8;
                msg[13 + k] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
            }
            msg.len()
        } else {
            msg[12] = b'\n';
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
        ctx.memory.bytes[a..a + bytes.len()].copy_from_slice(bytes);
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
    for k in 0..(8 - f.st_top.min(8)) {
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
            let n = c.ev0 as usize + k;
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
        .map(|&(a, f)| match e.builtins.iter().position(|&b| b == a) {
            Some(n) => (a, STUBS[n >> 8][(n >> 4) & 15][n & 15]),
            None => (a, f),
        })
        .collect();
    ctx.blocks = Box::leak(table.into_boxed_slice());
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
    let esp = ctx.cpu.regs.esp as usize;
    let mem = &ctx.memory.bytes;
    if esp + 4 > mem.len() {
        return false;
    }
    let ret = u32::from_le_bytes(mem[esp..esp + 4].try_into().unwrap()) as usize;
    if ret < 7 || ret > mem.len() {
        return false;
    }
    let b = |k: usize| mem[ret - k];
    let direct = b(5) == 0xe8
        && (ret as u32).wrapping_add(u32::from_le_bytes(mem[ret - 4..ret].try_into().unwrap()))
            == a;
    // ff /2 with a modrm and 0, 1, 4 or 5 bytes after it (sib, disp8, disp32).
    let indirect = [2usize, 3, 4, 6, 7]
        .iter()
        .any(|&k| b(k) == 0xff && (b(k - 1) >> 3) & 7 == 2);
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
    let mut k = 0;
    while k < pages {
        let n = (pages - k).min(4096);
        if pm.seek(SeekFrom::Start(((first + k) * 8) as u64)).is_err()
            || pm.read_exact(&mut buf[..8 * n]).is_err()
        {
            break;
        }
        for j in 0..n {
            let v = u64::from_le_bytes(buf[8 * j..8 * j + 8].try_into().unwrap());
            if v >> 55 & 1 == 1 {
                // A host page of the guest memory: its guest address (the base is page aligned
                // or not; take the whole host page clipped to the guest).
                let host = (first + k + j) << 12;
                let lo = host.saturating_sub(base);
                let hi = (host + 4096 - base).min(guest_len);
                if lo >= hi {
                    continue;
                }
                if dirty.len() == MAX_DIRTY_PAGES {
                    return false;
                }
                dirty.push((lo, hi));
            }
        }
        k += n;
    }
    for (lo, hi) in dirty {
        let mut line = format!("p {lo:x} ");
        for b in &ctx.memory.bytes[lo..hi] {
            line.push_str(&format!("{b:02x}"));
        }
        line.push('\n');
        write_all(fd, line.as_bytes());
    }
    true
}

/// Fork, run the case in the child, return what it wrote.
fn in_child(ctx: &mut Context, c: &Case, guest_len: usize) -> String {
    let mut fds = [0i32; 2];
    unsafe { libc::pipe(fds.as_mut_ptr()) };
    let pid = unsafe { libc::fork() };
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
        out.extend_from_slice(&buf[..n as usize]);
    }
    unsafe {
        libc::close(fds[0]);
        libc::waitpid(pid, std::ptr::null_mut(), 0);
    }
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
        let mut before = ctx.memory.bytes[lo..lo + after.len()].to_vec();
        for (a, b) in &c.mem {
            let (a, end) = (*a as usize, *a as usize + b.len());
            let (s, e) = (a.max(lo), end.min(lo + before.len()));
            if s < e {
                before[s - lo..e - lo].copy_from_slice(&b[s - a..e - a]);
            }
        }
        let mut i = 0;
        while i < after.len() {
            if after[i] == before[i] {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < after.len() && after[j] != before[j] {
                j += 1;
            }
            let _ = write!(out, "w {:x} ", lo + i);
            for b in &after[i..j] {
                let _ = write!(out, "{b:02x}");
            }
            out.push('\n');
            i = j;
        }
    }
}

fn load_env(dir: &str, ctx: &Context, stub_heap: u32) -> Env {
    let mut stubs = HashMap::new();
    if let Ok(t) = std::fs::read_to_string(format!("{dir}/stubs.txt")) {
        for l in t.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            if w.len() >= 3 && !l.starts_with('#') {
                let fpop = w.get(3).map_or(0, |v| hex(v) as u32);
                stubs.insert(hex(w[0]) as u32, (hex(w[1]) as u32, w[2] == "1", fpop));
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
            match w.first().copied() {
                Some("F") => {
                    group = hex(w[2]) as u32;
                    if w.get(5) == Some(&"1") {
                        calls.insert(group);
                    }
                }
                Some("x") if w.len() >= 3 => {
                    x87_sites.insert(hex(w[1]) as u32, w[2].parse().unwrap_or(0));
                }
                Some("b") => {
                    let g = groups.entry(hex(w[1]) as u32).or_default();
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
        .map(|&(a, _)| a)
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

/// Run the harness (see the module comment) and exit.
pub fn run(ctx: &mut Context) -> ! {
    let dir = std::env::var("THESEUS_UCDIFF").unwrap();
    let (stack, heap) = {
        let mut m = crate::kernel32::mappings();
        (
            m.alloc("ucdiff stack".into(), STACK_SIZE),
            m.alloc("ucdiff stub heap".into(), STUB_HEAP_SIZE),
        )
    };
    let guest_len = ctx.memory.bytes.len();
    // The image: every mapping's bytes.
    {
        let maps = crate::kernel32::mappings().vec().clone();
        let mut txt = std::fs::File::create(format!("{dir}/image.txt")).unwrap();
        let mut bin =
            std::io::BufWriter::new(std::fs::File::create(format!("{dir}/image.bin")).unwrap());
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
            if a + s > guest_len {
                continue;
            }
            let bytes = &ctx.memory.bytes[a..a + s];
            if bytes.iter().all(|&b| b == 0) {
                continue;
            }
            let _ = writeln!(txt, "map {a:x} {s:x} {off:x} {}", m.desc.replace(' ', "_"));
            let _ = bin.write_all(bytes);
            off += s as u64;
        }
        for &(a, _) in ctx.blocks.iter() {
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
    let mut res =
        std::io::BufWriter::new(std::fs::File::create(format!("{dir}/results.txt")).unwrap());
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
    let Ok(v) = std::env::var("THESEUS_UCSNAP") else {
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
        if at < base || at >= base + len || TOUCH_N >= TOUCH_MAX {
            on_fault(0);
        }
        libc::mprotect(
            page as *mut libc::c_void,
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
        );
        std::ptr::copy_nonoverlapping(page as *const u8, TOUCH_BUF.add(TOUCH_N * 4096), 4096);
        TOUCH_ADDR[TOUCH_N] = page;
        TOUCH_N += 1;
    }
}

pub fn snap(ctx: &mut Context, return_addr: u32) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    static TAKEN: AtomicU32 = AtomicU32::new(0);
    static SITES: std::sync::Mutex<Option<HashMap<u32, u32>>> = std::sync::Mutex::new(None);
    let Some(cfg) = SNAP_CFG.get() else { return };
    if CALLS.fetch_add(1, Relaxed) % cfg.every != 0 {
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
        let mut sites = SITES.lock().unwrap();
        let n = sites.get_or_insert_with(HashMap::new).entry(r).or_insert(0);
        if *n >= cfg.per_site {
            return;
        }
        *n += 1;
    }
    #[allow(static_mut_refs)]
    if unsafe { ENV.is_none() } {
        let heap = std::fs::read_to_string(format!("{}/image.txt", cfg.dir))
            .ok()
            .and_then(|t| {
                t.lines().find_map(|l| {
                    l.strip_prefix("stub_heap ")
                        .map(|v| hex(v.split(' ').next().unwrap()) as u32)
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
    #[cfg(feature = "x64")]
    let xmm: [u128; 8] = ctx.cpu64.xmm[..8].try_into().unwrap();
    #[cfg(not(feature = "x64"))]
    let xmm = [0u128; 8];
    let guest_len = ctx.memory.bytes.len();
    // The child runs on a copy of everything; restore ours after (the child changes nothing here,
    // but the fork's return comes back through this frame in both).
    let mut fds = [0i32; 2];
    unsafe { libc::pipe(fds.as_mut_ptr()) };
    let pid = unsafe { libc::fork() };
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
        let hi = (base + guest_len + 0xfff) & !0xfff;
        let esp = ctx.cpu.regs.esp;
        unsafe { libc::mprotect(lo as *mut libc::c_void, hi - lo, libc::PROT_NONE) };
        let (stop, ret) = snap_run(ctx, r);
        unsafe {
            libc::mprotect(
                lo as *mut libc::c_void,
                hi - lo,
                libc::PROT_READ | libc::PROT_WRITE,
            )
        };
        // The slot the function's return address was popped from: MARK goes there in the case.
        let slot = ret.and_then(|(c, esp1)| {
            (esp.max(esp1.saturating_sub(0x1004))..esp1)
                .rev()
                .step_by(1)
                .filter(|a| (esp1 - a) % 4 == 0)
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
        for j in 0..(8 - f.st_top.min(8)) {
            let _ = write!(out, " {:x}", f.get(j).to_bits());
        }
        out.push('\n');
        out.push('x');
        for v in xmm {
            let _ = write!(out, " {v:x}");
        }
        out.push('\n');
        let _ = writeln!(out, "# stop {stop}");
        let n = unsafe { TOUCH_N };
        for j in 0..n {
            let host = unsafe { TOUCH_ADDR[j] };
            let (glo, ghi) = (
                host.max(base) - base,
                (host + 4096).min(base + guest_len) - base,
            );
            if glo >= ghi {
                continue;
            }
            let bytes = unsafe {
                std::slice::from_raw_parts(TOUCH_BUF.add(j * 4096 + (glo + base - host)), ghi - glo)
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
        buf.extend_from_slice(&chunk[..n as usize]);
    }
    unsafe {
        libc::close(fds[0]);
        libc::waitpid(pid, std::ptr::null_mut(), 0);
    }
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
