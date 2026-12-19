//! Hot-path replay corpus (native Linux only): capture the inputs of real calls of hot translated
//! functions once, during a game run, then replay them forever without the game: no window, GPU,
//! audio or Wine. For evaluating code generation (tc's Rust and IR modes, the JIT) on identical
//! inputs. Notes: deusex-web traces/jit-NOTES.md, "Hot-path replay".
//!
//! THESEUS_REPLAY_CAPTURE=<dir>[,k=<per function>][,after=<frame>][,gap=<frames>][,site=<per site>]
//! with tc TC_HOOK=<the functions in <dir>/functions.txt> (one hex address first on each line):
//! from presented frame `after` (default 0), at most every `gap` frames (default 30) per function
//! and up to `k` (default 8) per function, at most `site` (default k/2, at least 1) per return
//! address, a hooked call forks a child that
//!   1. protects all guest memory and runs the function to its return with rdtsc frozen,
//!      recording every page it touches as it was before (the inputs), every builtin it calls
//!      (target, esp, the state after it and the guest bytes it wrote), and the state after it
//!      (where it returned, registers, written bytes);
//!   2. puts the inputs back and runs it again with the builtins stubbed from the record, with
//!      only the recorded pages accessible: the outputs must match (`check`) and it must touch
//!      no other page;
//!   3. writes the entry: `<dir>/entries/<addr>-<n>.txt` and the touched pages, deduplicated by
//!      content, under `<dir>/pages/`. A dropped sample is a line in `<dir>/capture.log`.
//!
//! Every 600 frames `<dir>/counts.txt` gets a line of calls per function so far (weights).
//! Calls nested inside a sampled call to other listed functions are in its entry (`nested`).
//!
//! THESEUS_REPLAY=<dir>[,reps=<R>][,fn=<hex addr>][,out=<file>]: once the program's modules are
//! mapped (before any DllMain or its entry point), run every entry of the corpus instead: in a
//! child per entry, R times (default 11) from its inputs, builtins stubbed; the first run's outputs
//! are checked, and user cycles and instructions on the performance cores are counted for each.
//! Prints a line per entry and a table per function (medians of runs 2..R), then exits.
//!
//! What a check compares (as THESEUS_DIFFTEST does): where the function returned, eax ebx esi edi
//! ebp esp, the x87 stack, DF, and the bytes of every recorded page except the dead stack below
//! the entry esp. Flags, ecx/edx and xmm aren't compared (code generators may leave them
//! differently: tc's Rust mode doesn't write flags at `ret`), but are recorded.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use runtime::{ContFn, Context};

/// Below the entry esp: the callee's own frames, left out of the comparison.
const DEAD_STACK: u32 = 1 << 16;
/// Pages one sample may touch.
const TOUCH_MAX: usize = 4096;

// ------------------------------------------------------------------------------- the format

/// The architectural state a corpus entry records (32-bit code: GPRs, EFLAGS, fs base, x87,
/// MMX; xmm0-15 in builds with the x64 feature, else zeros).
#[derive(Clone, Default, Debug, PartialEq)]
pub struct State {
    /// eax ecx edx ebx esp ebp esi edi
    pub r: [u32; 8],
    pub eflags: u32,
    pub fs_base: u32,
    pub fpu_control: u16,
    pub fpu_cc: u16,
    pub st_top: u32,
    /// st[0..8] as f64 bits (physical order; the stack is st[st_top..8])
    pub st: [u64; 8],
    pub mm: [u64; 8],
    pub xmm: [u128; 16],
}

pub const EAX: usize = 0;
pub const ESP: usize = 4;

/// A builtin call the function made: where from, which builtin (its program-wide address), esp
/// before the call (the return address not pushed yet), six stack words there, the state after,
/// and the guest bytes it wrote.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Call {
    pub from: u32,
    pub builtin: u32,
    pub esp: u32,
    pub args: [u32; 6],
    pub post: State,
    pub writes: Vec<(u32, Vec<u8>)>,
}

/// One sampled call of a function.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Entry {
    pub addr: u32,
    pub n: u32,
    /// The thread's rdtsc state at entry (runtime::tsc_state).
    pub tsc: (u32, u64),
    /// Presented frames when it was taken, and the function's calls so far.
    pub frame: u64,
    pub calls_before: u64,
    pub input: State,
    /// The recorded guest ranges (offset, length, content hash of the page file).
    pub pages: Vec<(u32, u32, u64)>,
    pub calls: Vec<Call>,
    /// Where it returned, and the state then.
    pub ret: u32,
    pub output: State,
    /// Bytes the run changed (outside the dead stack).
    pub writes: Vec<(u32, Vec<u8>)>,
    /// Listed functions it called (address, calls).
    pub nested: Vec<(u32, u32)>,
}

fn hex_bytes(out: &mut String, b: &[u8]) {
    for x in b {
        let _ = write!(out, "{x:02x}");
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    b.chunks_exact(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

fn write_state(out: &mut String, tag: &str, s: &State) {
    let _ = write!(out, "{tag} r");
    for v in s.r {
        let _ = write!(out, " {v:x}");
    }
    let _ = write!(
        out,
        " fl {:x} fs {:x} fpu {:x} {:x} {:x} st",
        s.eflags, s.fs_base, s.fpu_control, s.fpu_cc, s.st_top
    );
    for v in s.st {
        let _ = write!(out, " {v:x}");
    }
    out.push_str(" mm");
    for v in s.mm {
        let _ = write!(out, " {v:x}");
    }
    out.push_str(" xmm");
    for v in s.xmm {
        let _ = write!(out, " {v:x}");
    }
    out.push('\n');
}

fn parse_state(words: &[&str]) -> Option<State> {
    let mut it = words.iter().copied();
    let mut s = State::default();
    let num = |it: &mut dyn Iterator<Item = &str>| u128::from_str_radix(it.next()?, 16).ok();
    let expect = |it: &mut dyn Iterator<Item = &str>, w: &str| (it.next() == Some(w)).then_some(());
    expect(&mut it, "r")?;
    for v in s.r.iter_mut() {
        *v = num(&mut it)? as u32;
    }
    expect(&mut it, "fl")?;
    s.eflags = num(&mut it)? as u32;
    expect(&mut it, "fs")?;
    s.fs_base = num(&mut it)? as u32;
    expect(&mut it, "fpu")?;
    s.fpu_control = num(&mut it)? as u16;
    s.fpu_cc = num(&mut it)? as u16;
    s.st_top = num(&mut it)? as u32;
    expect(&mut it, "st")?;
    for v in s.st.iter_mut() {
        *v = num(&mut it)? as u64;
    }
    expect(&mut it, "mm")?;
    for v in s.mm.iter_mut() {
        *v = num(&mut it)? as u64;
    }
    expect(&mut it, "xmm")?;
    for v in s.xmm.iter_mut() {
        *v = num(&mut it)?;
    }
    Some(s)
}

fn write_runs(out: &mut String, tag: &str, runs: &[(u32, Vec<u8>)]) {
    for (a, b) in runs {
        let _ = write!(out, "{tag} {a:x} ");
        hex_bytes(out, b);
        out.push('\n');
    }
}

impl Entry {
    /// The entry as text (entries/<addr>-<n>.txt); `parse` reads it back.
    pub fn to_text(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(
            o,
            "entry {:x} {} arch 32 tsc {:x} {:x} frame {} calls {}",
            self.addr, self.n, self.tsc.0, self.tsc.1, self.frame, self.calls_before
        );
        write_state(&mut o, "in", &self.input);
        for (a, l, h) in &self.pages {
            let _ = writeln!(o, "page {a:x} {l:x} {h:016x}");
        }
        for c in &self.calls {
            let _ = write!(o, "call {:x} {:x} {:x}", c.from, c.builtin, c.esp);
            for a in c.args {
                let _ = write!(o, " {a:x}");
            }
            o.push('\n');
            write_state(&mut o, "post", &c.post);
            write_runs(&mut o, "cw", &c.writes);
        }
        for (a, k) in &self.nested {
            let _ = writeln!(o, "nested {a:x} {k}");
        }
        let _ = writeln!(o, "ret {:x}", self.ret);
        write_state(&mut o, "out", &self.output);
        write_runs(&mut o, "w", &self.writes);
        o.push_str("end\n");
        o
    }

    pub fn parse(text: &str) -> Option<Entry> {
        let mut e = Entry::default();
        let mut ended = false;
        for line in text.lines() {
            let w: Vec<&str> = line.split(' ').collect();
            let h = |i: usize| -> Option<u64> { u64::from_str_radix(w.get(i)?, 16).ok() };
            match *w.first()? {
                "entry" => {
                    e.addr = h(1)? as u32;
                    e.n = w.get(2)?.parse().ok()?;
                    // entry <addr> <n> arch 32 tsc <calls> <last> frame <f> calls <c>
                    e.tsc = (h(6)? as u32, h(7)?);
                    e.frame = w.get(9)?.parse().ok()?;
                    e.calls_before = w.get(11)?.parse().ok()?;
                }
                "in" => e.input = parse_state(w.get(1..)?)?,
                "page" => e.pages.push((h(1)? as u32, h(2)? as u32, h(3)?)),
                "call" => {
                    let mut c = Call {
                        from: h(1)? as u32,
                        builtin: h(2)? as u32,
                        esp: h(3)? as u32,
                        ..Default::default()
                    };
                    for (j, a) in c.args.iter_mut().enumerate() {
                        *a = h(4usize.wrapping_add(j))? as u32;
                    }
                    e.calls.push(c);
                }
                "post" => e.calls.last_mut()?.post = parse_state(w.get(1..)?)?,
                "cw" => e
                    .calls
                    .last_mut()?
                    .writes
                    .push((h(1)? as u32, unhex(w.get(2)?)?)),
                "nested" => e.nested.push((h(1)? as u32, w.get(2)?.parse().ok()?)),
                "ret" => e.ret = h(1)? as u32,
                "out" => e.output = parse_state(w.get(1..)?)?,
                "w" => e.writes.push((h(1)? as u32, unhex(w.get(2)?)?)),
                "end" => ended = true,
                _ => return None,
            }
        }
        ended.then_some(e)
    }
}

/// FNV-1a over the bytes: names a page file (with its length).
pub fn page_hash(b: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in b {
        h = (h ^ *x as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

pub fn page_file(dir: &str, len: u32, hash: u64) -> String {
    format!("{dir}/pages/{hash:016x}-{len:x}.bin")
}

/// The runs of bytes where `after` differs from `before` (same length), at `base` + offset;
/// differences closer than 8 bytes join one run.
pub fn diff_runs(base: u32, before: &[u8], after: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut runs: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut open: Option<(usize, usize)> = None; // [start, end) of the current run
    for (i, (x, y)) in before.iter().zip(after).enumerate() {
        if x == y {
            continue;
        }
        open = match open {
            Some((s, e)) if i <= e.wrapping_add(8) => Some((s, i.wrapping_add(1))),
            Some((s, e)) => {
                runs.push((
                    base.wrapping_add(s as u32),
                    after.get(s..e).unwrap_or(&[]).to_vec(),
                ));
                Some((i, i.wrapping_add(1)))
            }
            None => Some((i, i.wrapping_add(1))),
        };
    }
    if let Some((s, e)) = open {
        runs.push((
            base.wrapping_add(s as u32),
            after.get(s..e).unwrap_or(&[]).to_vec(),
        ));
    }
    runs
}

/// Write runs of bytes into `mem` (guest memory) at their offsets; runs past its end are cut.
pub fn apply_runs(mem: &mut [u8], runs: &[(u32, Vec<u8>)]) {
    for (a, b) in runs {
        let a = *a as usize;
        let n = b.len().min(mem.len().saturating_sub(a));
        if let (Some(d), Some(s)) = (mem.get_mut(a..a.wrapping_add(n)), b.get(..n)) {
            for (x, y) in d.iter_mut().zip(s) {
                *x = *y;
            }
        }
    }
}

/// The range of guest memory a check leaves out: the dead stack below the entry esp.
pub fn dead_range(esp: u32) -> std::ops::Range<u32> {
    esp.saturating_sub(DEAD_STACK)..esp
}

/// Compare a run's result with the entry's: where it returned, the compared registers, the x87
/// stack, DF, and `mem` (guest memory) over every recorded page, whose expected bytes are
/// `pre` (the page contents before, as recorded, same order as `e.pages`) with `e.writes`
/// applied, outside the dead stack. None when everything matches, else what differs first.
pub fn check(e: &Entry, pre: &[Vec<u8>], ret: u32, out: &State, mem: &[u8]) -> Option<String> {
    if ret != e.ret {
        return Some(format!("returned to {ret:x}, expected {:x}", e.ret));
    }
    const NAMES: [&str; 8] = ["eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi"];
    for i in [0usize, 3, 4, 5, 6, 7] {
        let (a, b) = (out.r.get(i), e.output.r.get(i));
        if a != b {
            let name = NAMES.get(i).copied().unwrap_or("?");
            return Some(format!("{name} {:x?}, expected {:x?}", a, b));
        }
    }
    if out.st_top != e.output.st_top {
        return Some(format!(
            "x87 top {}, expected {}",
            out.st_top, e.output.st_top
        ));
    }
    let live = (out.st_top as usize).min(8);
    if out.st.get(live..) != e.output.st.get(live..) {
        return Some(format!(
            "x87 stack {:x?}, expected {:x?}",
            out.st.get(live..),
            e.output.st.get(live..)
        ));
    }
    const DF: u32 = 1 << 10;
    if out.eflags & DF != e.output.eflags & DF {
        return Some("DF differs".to_string());
    }
    let dead = dead_range(e.input.r[ESP]);
    for ((a, l, _), p) in e.pages.iter().zip(pre) {
        let mut want = p.clone();
        for (wa, wb) in &e.writes {
            // The part of the run inside this page.
            for (k, b) in wb.iter().enumerate() {
                let x = wa.wrapping_add(k as u32);
                if x >= *a && x < a.wrapping_add(*l) {
                    if let Some(slot) = want.get_mut(x.wrapping_sub(*a) as usize) {
                        *slot = *b;
                    }
                }
            }
        }
        let got = mem.get(*a as usize..(*a as usize).wrapping_add(*l as usize));
        let Some(got) = got else {
            return Some(format!("page {a:x} outside guest memory"));
        };
        for (k, (g, w)) in got.iter().zip(&want).enumerate() {
            let x = a.wrapping_add(k as u32);
            if g != w && !dead.contains(&x) {
                return Some(format!("memory {x:x}: {g:02x}, expected {w:02x}"));
            }
        }
    }
    None
}

/// Median of the values (the lower middle one for an even count); 0 for none.
pub fn median(v: &[u64]) -> u64 {
    let mut s = v.to_vec();
    s.sort_unstable();
    s.get(s.len().saturating_sub(1) >> 1).copied().unwrap_or(0)
}

// ------------------------------------------------------------------------------- state access

fn state_of(ctx: &Context) -> State {
    let c = &ctx.cpu;
    let g = &c.regs;
    #[allow(unused_mut)]
    let mut xmm = [0u128; 16];
    #[cfg(feature = "x64")]
    {
        xmm = ctx.cpu64.xmm;
    }
    State {
        r: [g.eax, g.ecx, g.edx, g.ebx, g.esp, g.ebp, g.esi, g.edi],
        eflags: c.flags.bits(),
        fs_base: g.fs_base,
        fpu_control: c.fpu.control,
        fpu_cc: c.fpu.cc,
        st_top: c.fpu.st_top as u32,
        st: c.fpu.st.map(f64::to_bits),
        mm: [
            c.mmx.mm0, c.mmx.mm1, c.mmx.mm2, c.mmx.mm3, c.mmx.mm4, c.mmx.mm5, c.mmx.mm6, c.mmx.mm7,
        ],
        xmm,
    }
}

fn set_state(ctx: &mut Context, s: &State) {
    let c = &mut ctx.cpu;
    let g = &mut c.regs;
    [g.eax, g.ecx, g.edx, g.ebx, g.esp, g.ebp, g.esi, g.edi] = s.r;
    g.fs_base = s.fs_base;
    c.flags = runtime::Flags::from_bits_retain(s.eflags);
    c.fpu.control = s.fpu_control;
    c.fpu.cc = s.fpu_cc;
    c.fpu.st_top = (s.st_top as usize).min(8);
    c.fpu.st = s.st.map(f64::from_bits);
    let m = &mut c.mmx;
    [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7] = s.mm;
    #[cfg(feature = "x64")]
    {
        ctx.cpu64.xmm = s.xmm;
    }
}

/// Builtin implementations to their program-wide addresses (ctx.blocks).
fn builtin_addrs(ctx: &Context) -> &'static HashMap<usize, u32> {
    static MAP: std::sync::OnceLock<HashMap<usize, u32>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| ctx.blocks.iter().map(|&(a, f)| (f as usize, a)).collect())
}

// ------------------------------------------------------------------------------- page tracking

/// The child's page tracking (one thread: the forked one). Host page addresses touched, and
/// each one's bytes before the first touch.
static mut T_BASE: usize = 0;
static mut T_LEN: usize = 0;
static mut T_N: usize = 0;
static mut T_ADDR: [usize; TOUCH_MAX] = [0; TOUCH_MAX];
static mut T_BUF: *mut u8 = std::ptr::null_mut();
/// Set when a page is touched while `T_STRICT` (the verifying run: only recorded pages may be).
static T_STRICT: AtomicBool = AtomicBool::new(false);
static T_ESCAPED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_touch(_sig: i32, info: *mut libc::siginfo_t, _uctx: *mut libc::c_void) {
    unsafe {
        let at = (*info).si_addr() as usize;
        let lo = T_BASE & !0xfff;
        if at < lo || at.wrapping_sub(T_BASE) >= T_LEN.wrapping_add(4096) || T_N >= TOUCH_MAX {
            // Not ours (or too many pages): die of it as without the handler.
            libc::signal(libc::SIGSEGV, libc::SIG_DFL);
            libc::signal(libc::SIGBUS, libc::SIG_DFL);
            return;
        }
        let page = at & !0xfff;
        libc::mprotect(
            page as *mut libc::c_void,
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
        );
        std::ptr::copy_nonoverlapping(page as *const u8, T_BUF.wrapping_add(T_N << 12), 4096);
        #[allow(static_mut_refs)]
        if let Some(slot) = T_ADDR.get_mut(T_N) {
            *slot = page;
        }
        T_N = T_N.wrapping_add(1);
        if T_STRICT.load(Relaxed) {
            T_ESCAPED.store(true, Relaxed);
        }
    }
}

/// The whole guest allocation, host-page aligned: (start, length).
fn guest_span() -> (usize, usize) {
    unsafe {
        let lo = T_BASE & !0xfff;
        let hi = T_BASE.wrapping_add(T_LEN).wrapping_add(0xfff) & !0xfff;
        (lo, hi.wrapping_sub(lo))
    }
}

fn protect_all(prot: i32) {
    let (lo, len) = guest_span();
    unsafe { libc::mprotect(lo as *mut libc::c_void, len, prot) };
}

/// Touched page j: its guest range [glo, ghi) and its bytes before (from the buffer).
fn touched(j: usize) -> Option<(u32, u32, &'static [u8])> {
    unsafe {
        #[allow(static_mut_refs)]
        let host = *T_ADDR.get(j)?;
        let glo = host.max(T_BASE).wrapping_sub(T_BASE);
        let ghi = host
            .wrapping_add(4096)
            .min(T_BASE.wrapping_add(T_LEN))
            .wrapping_sub(T_BASE);
        if glo >= ghi {
            return None;
        }
        let from = (j << 12).wrapping_add(glo.wrapping_add(T_BASE).wrapping_sub(host));
        let b = std::slice::from_raw_parts(T_BUF.wrapping_add(from), ghi.wrapping_sub(glo));
        Some((glo as u32, ghi as u32, b))
    }
}

fn touched_n() -> usize {
    unsafe { T_N }
}

// ------------------------------------------------------------------------------- builtin hooks

/// The capture child's record of builtin calls; also, in a verifying or replaying run, the calls
/// to stand in for and how far it got.
struct Calls {
    rec: Vec<Call>,
    next: usize,
    diverged: Option<String>,
    inside: bool,
    callback: bool,
    redirect: bool,
    /// Copies of the touched pages before a recorded call.
    cur: Vec<u8>,
}

static mut CALLS: Calls = Calls {
    rec: Vec::new(),
    next: 0,
    diverged: None,
    inside: false,
    callback: false,
    redirect: false,
    cur: Vec::new(),
};

#[allow(static_mut_refs)]
fn calls() -> &'static mut Calls {
    // Safety: only the forked child (one thread) uses it.
    unsafe { &mut CALLS }
}

/// Capture: run the builtin, recording what it did.
fn record_hook(ctx: &mut Context, from: u32, func: ContFn) -> bool {
    let c = calls();
    if c.inside {
        // A builtin called from guest code a builtin called back: not replayable.
        c.callback = true;
        return false;
    }
    let builtin = builtin_addrs(ctx)
        .get(&(func as usize))
        .copied()
        .unwrap_or(0);
    let esp = ctx.cpu.regs.esp;
    let mut args = [0u32; 6];
    for (j, a) in args.iter_mut().enumerate() {
        *a = ctx
            .memory
            .read::<u32>(esp.wrapping_add((j as u32).wrapping_mul(4)));
    }
    let n0 = touched_n();
    c.cur.clear();
    for j in 0..n0 {
        if let Some((lo, hi, _)) = touched(j) {
            c.cur.extend_from_slice(
                ctx.memory
                    .bytes
                    .get(lo as usize..hi as usize)
                    .unwrap_or(&[]),
            );
        }
    }
    c.inside = true;
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    ctx.cpu.regs.eip_context = from;
    func(ctx);
    c.inside = false;
    if ctx.redirect != 0 {
        c.redirect = true;
    }
    let mut writes = Vec::new();
    let mut off = 0usize;
    for j in 0..touched_n() {
        let Some((lo, hi, pre)) = touched(j) else {
            continue;
        };
        let len = hi.wrapping_sub(lo) as usize;
        let before = if j < n0 {
            off = off.wrapping_add(len);
            c.cur.get(off.wrapping_sub(len)..off).unwrap_or(&[])
        } else {
            pre
        };
        let now = ctx
            .memory
            .bytes
            .get(lo as usize..hi as usize)
            .unwrap_or(&[]);
        writes.extend(diff_runs(lo, before, now));
    }
    c.rec.push(Call {
        from,
        builtin,
        esp,
        args,
        post: state_of(ctx),
        writes,
    });
    true
}

/// Replay: stand in for the builtin with the recorded call's effects.
fn replay_hook(ctx: &mut Context, from: u32, func: ContFn) -> bool {
    let c = calls();
    let builtin = builtin_addrs(ctx)
        .get(&(func as usize))
        .copied()
        .unwrap_or(0);
    let Some(r) = c.rec.get(c.next) else {
        c.diverged
            .get_or_insert_with(|| format!("extra builtin call {builtin:x} from {from:x}"));
        return false;
    };
    if r.from != from || r.builtin != builtin || r.esp != ctx.cpu.regs.esp {
        c.diverged.get_or_insert_with(|| {
            format!(
                "builtin call {}: {builtin:x} from {from:x} esp {:x}, recorded {:x} from {:x} esp {:x}",
                c.next, ctx.cpu.regs.esp, r.builtin, r.from, r.esp
            )
        });
    }
    c.next = c.next.wrapping_add(1);
    apply_runs(ctx.memory.bytes, &r.writes);
    set_state(ctx, &r.post);
    true
}

// ------------------------------------------------------------------------------- running

/// Run the function at `addr` to its own ret (hookbench's run_to_return), catching panics.
fn run(ctx: &mut Context, addr: u32, ret_addr: u32) -> Option<u32> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::hookbench::run_to_return(ctx, addr, ret_addr)
    }))
    .ok()
}

// ------------------------------------------------------------------------------- capture

struct CaptureCfg {
    dir: String,
    k: u32,
    after: u64,
    gap: u64,
    site: u32,
    /// The listed functions, sorted.
    fns: Vec<u32>,
}

struct FnState {
    calls: AtomicU64,
    taken: AtomicU32,
    next_frame: AtomicU64,
}

static CAPTURE: std::sync::OnceLock<(CaptureCfg, Vec<FnState>)> = std::sync::OnceLock::new();
/// In a capture child: hooked calls go straight to the translation (counted in NESTED).
static CHILD: AtomicBool = AtomicBool::new(false);
static NESTED: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
static SITES: std::sync::Mutex<Option<HashMap<(u32, u32), u32>>> = std::sync::Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
static COUNTS_AT: AtomicU64 = AtomicU64::new(600);

fn frames() -> u64 {
    crate::user32::script::FRAMES.load(Relaxed)
}

/// THESEUS_REPLAY_CAPTURE: install the entry hook (instead of hookbench's).
pub fn install() -> bool {
    let Ok(v) = envvar::var("THESEUS_REPLAY_CAPTURE") else {
        return false;
    };
    let mut it = v.split(',');
    let dir = it.next().unwrap_or(".").to_string();
    let mut cfg = CaptureCfg {
        dir,
        k: 8,
        after: 0,
        gap: 30,
        site: 0,
        fns: Vec::new(),
    };
    for kv in it {
        let (key, val) = kv.split_once('=').unwrap_or((kv, ""));
        let n: u64 = val.parse().unwrap_or(0);
        match key {
            "k" => cfg.k = n as u32,
            "after" => cfg.after = n,
            "gap" => cfg.gap = n,
            "site" => cfg.site = n as u32,
            _ => log::warn!("THESEUS_REPLAY_CAPTURE: unknown setting {kv}"),
        }
    }
    if cfg.site == 0 {
        cfg.site = (cfg.k >> 1).max(1);
    }
    let list = std::fs::read_to_string(format!("{}/functions.txt", cfg.dir)).unwrap_or_default();
    cfg.fns = list
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|w| u32::from_str_radix(w.trim_start_matches("0x"), 16).ok())
        .collect();
    cfg.fns.sort_unstable();
    cfg.fns.dedup();
    let _ = std::fs::create_dir_all(format!("{}/entries", cfg.dir));
    let _ = std::fs::create_dir_all(format!("{}/pages", cfg.dir));
    log::info!(
        "THESEUS_REPLAY_CAPTURE: {} functions into {} (k {}, after frame {}, gap {}, site {})",
        cfg.fns.len(),
        cfg.dir,
        cfg.k,
        cfg.after,
        cfg.gap,
        cfg.site
    );
    let st = cfg
        .fns
        .iter()
        .map(|_| FnState {
            calls: AtomicU64::new(0),
            taken: AtomicU32::new(0),
            next_frame: AtomicU64::new(cfg.after),
        })
        .collect();
    let _ = CAPTURE.set((cfg, st));
    runtime::set_entry_hook(capture_hook);
    true
}

fn log_line(dir: &str, file: &str, line: &str) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("{dir}/{file}"))
    {
        let _ = f.write_all(line.as_bytes());
    }
}

fn capture_hook(ctx: &mut Context, addr: u32) -> Option<u32> {
    let Some((cfg, st)) = CAPTURE.get() else {
        return None;
    };
    let Ok(i) = cfg.fns.binary_search(&addr) else {
        return None;
    };
    if CHILD.load(Relaxed) {
        if let Ok(mut n) = NESTED.lock() {
            match n.iter_mut().find(|(a, _)| *a == addr) {
                Some(x) => x.1 = x.1.wrapping_add(1),
                None => n.push((addr, 1)),
            }
        }
        return None;
    }
    let s = st.get(i)?;
    let calls = s.calls.fetch_add(1, Relaxed);
    let frame = frames();
    let at = COUNTS_AT.load(Relaxed);
    if frame >= at
        && COUNTS_AT
            .compare_exchange(at, at.wrapping_add(600), Relaxed, Relaxed)
            .is_ok()
    {
        let mut line = format!("frame {frame}");
        for (a, x) in cfg.fns.iter().zip(st) {
            let _ = write!(line, " {a:x}:{}", x.calls.load(Relaxed));
        }
        line.push('\n');
        log_line(&cfg.dir, "counts.txt", &line);
    }
    if frame < s.next_frame.load(Relaxed) || s.taken.load(Relaxed) >= cfg.k {
        return None;
    }
    if BUSY.swap(true, Relaxed) {
        return None;
    }
    let ret_addr = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let site_ok = SITES.lock().is_ok_and(|mut m| {
        let n = m
            .get_or_insert_with(HashMap::new)
            .entry((addr, ret_addr))
            .or_insert(0);
        *n = n.wrapping_add(1);
        *n <= cfg.site
    });
    if site_ok {
        s.next_frame.store(frame.wrapping_add(cfg.gap), Relaxed);
        let n = s.taken.load(Relaxed);
        let report = capture(ctx, cfg, addr, ret_addr, n, frame, calls);
        let ok = report.starts_with("ok");
        if ok {
            s.taken.fetch_add(1, Relaxed);
        }
        log_line(
            &cfg.dir,
            "capture.log",
            &format!(
                "frame {frame} {addr:x} ret {ret_addr:x} {}\n",
                report.trim_end()
            ),
        );
    }
    BUSY.store(false, Relaxed);
    None
}

/// Fork; the child takes the sample. Returns its report: "ok ..." or "drop <reason>".
fn capture(
    ctx: &mut Context,
    cfg: &CaptureCfg,
    addr: u32,
    ret_addr: u32,
    n: u32,
    frame: u64,
    calls: u64,
) -> String {
    let tsc = runtime::tsc_state();
    let out = crate::hookbench::in_child(|fd| {
        CHILD.store(true, Relaxed);
        let r = capture_child(ctx, cfg, addr, ret_addr, n, frame, calls, tsc);
        crate::hookbench::write_all(fd, r.as_bytes());
    });
    let s = String::from_utf8_lossy(&out).to_string();
    if s.is_empty() {
        "drop crash or timeout".to_string()
    } else {
        s
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_child(
    ctx: &mut Context,
    cfg: &CaptureCfg,
    addr: u32,
    ret_addr: u32,
    n: u32,
    frame: u64,
    calls_before: u64,
    tsc: (u32, u64),
) -> String {
    std::panic::set_hook(Box::new(|_| {}));
    let input = state_of(ctx);
    let saved = ctx.cpu.clone();
    unsafe {
        T_BASE = ctx.memory.as_ptr() as usize;
        T_LEN = ctx.memory.bytes.len();
        T_N = 0;
        T_BUF = Box::leak(vec![0u8; TOUCH_MAX * 4096].into_boxed_slice()).as_mut_ptr();
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_touch as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
    }
    runtime::set_tsc_frozen(true);
    runtime::set_tsc_state(tsc);
    let _ = builtin_addrs(ctx);
    calls().cur.reserve(TOUCH_MAX * 4096);
    runtime::set_builtin_hook(Some(record_hook));
    // 1. The recording run.
    protect_all(libc::PROT_NONE);
    let r1 = run(ctx, addr, ret_addr);
    protect_all(libc::PROT_READ | libc::PROT_WRITE);
    runtime::set_builtin_hook(None);
    let c = calls();
    let Some(ret) = r1 else {
        return "drop panic".into();
    };
    if ret != ret_addr {
        return format!("drop returned to {ret:x}");
    }
    if c.callback {
        return "drop builtin called back into guest code".into();
    }
    if c.redirect {
        return "drop builtin redirected control".into();
    }
    if touched_n() >= TOUCH_MAX {
        return "drop too many pages".into();
    }
    let output = state_of(ctx);
    let dead = dead_range(input.r[ESP]);
    let mut e = Entry {
        addr,
        n,
        tsc,
        frame,
        calls_before,
        input: input.clone(),
        ret,
        output,
        nested: NESTED.lock().map(|v| v.clone()).unwrap_or_default(),
        ..Default::default()
    };
    let mut pre: Vec<Vec<u8>> = Vec::new();
    for j in 0..touched_n() {
        let Some((lo, hi, p)) = touched(j) else {
            continue;
        };
        let now = ctx
            .memory
            .bytes
            .get(lo as usize..hi as usize)
            .unwrap_or(&[]);
        e.writes
            .extend(diff_runs(lo, p, now).into_iter().filter(|(a, b)| {
                !(dead.contains(a)
                    && dead.contains(&a.wrapping_add(b.len() as u32).wrapping_sub(1)))
            }));
        e.pages.push((lo, hi.wrapping_sub(lo), page_hash(p)));
        pre.push(p.to_vec());
    }
    e.calls = std::mem::take(&mut c.rec);
    // 2. The verifying run: inputs back, builtins stubbed, only the recorded pages accessible.
    for ((a, _, _), p) in e.pages.iter().zip(&pre) {
        apply_runs(ctx.memory.bytes, &[(*a, p.clone())]);
    }
    protect_all(libc::PROT_NONE);
    for j in 0..touched_n() {
        unsafe {
            #[allow(static_mut_refs)]
            if let Some(&h) = T_ADDR.get(j) {
                libc::mprotect(
                    h as *mut libc::c_void,
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                );
            }
        }
    }
    ctx.cpu = saved;
    set_state(ctx, &input);
    runtime::set_tsc_state(tsc);
    c.rec = e.calls.clone();
    c.next = 0;
    c.diverged = None;
    T_STRICT.store(true, Relaxed);
    runtime::set_builtin_hook(Some(replay_hook));
    let r2 = run(ctx, addr, ret_addr);
    runtime::set_builtin_hook(None);
    T_STRICT.store(false, Relaxed);
    protect_all(libc::PROT_READ | libc::PROT_WRITE);
    let Some(ret2) = r2 else {
        return "drop verify panic".into();
    };
    if T_ESCAPED.load(Relaxed) {
        return "drop verify touched an unrecorded page".into();
    }
    if let Some(d) = &c.diverged {
        return format!("drop verify diverged: {d}");
    }
    if c.next != e.calls.len() {
        return format!(
            "drop verify made {} of {} builtin calls",
            c.next,
            e.calls.len()
        );
    }
    if let Some(why) = check(&e, &pre, ret2, &state_of(ctx), ctx.memory.bytes) {
        return format!("drop verify mismatch: {why}");
    }
    // 3. Write it.
    for ((_, l, h), p) in e.pages.iter().zip(&pre) {
        let f = page_file(&cfg.dir, *l, *h);
        if std::fs::metadata(&f).is_err() {
            let tmp = format!("{f}.{}", std::process::id());
            if std::fs::write(&tmp, p).is_err() || std::fs::rename(&tmp, &f).is_err() {
                return "drop page write failed".into();
            }
        }
    }
    let path = format!("{}/entries/{addr:08x}-{n}.txt", cfg.dir);
    if std::fs::write(&path, e.to_text()).is_err() {
        return "drop entry write failed".into();
    }
    format!(
        "ok {n}: {} pages, {} builtin calls, {} bytes written",
        e.pages.len(),
        e.calls.len(),
        e.writes.iter().map(|(_, b)| b.len()).sum::<usize>()
    )
}

// ------------------------------------------------------------------------------- replay

pub fn active() -> bool {
    envvar::var_os("THESEUS_REPLAY").is_some()
}

/// Load an entry and its pages' bytes.
pub fn load(dir: &str, file: &str) -> Result<(Entry, Vec<Vec<u8>>), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let e = Entry::parse(&text).ok_or_else(|| format!("{file}: bad entry"))?;
    let mut pre = Vec::new();
    for (_, l, h) in &e.pages {
        let f = page_file(dir, *l, *h);
        let b = std::fs::read(&f).map_err(|x| format!("{f}: {x}"))?;
        if b.len() != *l as usize || page_hash(&b) != *h {
            return Err(format!("{f}: wrong length or hash"));
        }
        pre.push(b);
    }
    Ok((e, pre))
}

/// THESEUS_REPLAY: run the corpus and exit.
pub fn run_corpus(ctx: &mut Context) -> ! {
    let v = envvar::var("THESEUS_REPLAY").unwrap_or_default();
    let mut it = v.split(',');
    let dir = it.next().unwrap_or(".").to_string();
    let (mut reps, mut only, mut out) = (11u32, None, None);
    for kv in it {
        let (key, val) = kv.split_once('=').unwrap_or((kv, ""));
        match key {
            "reps" => reps = val.parse().unwrap_or(11).max(1),
            "fn" => only = u32::from_str_radix(val.trim_start_matches("0x"), 16).ok(),
            "out" => out = Some(val.to_string()),
            _ => eprintln!("THESEUS_REPLAY: unknown setting {kv}"),
        }
    }
    let mut files: Vec<String> = std::fs::read_dir(format!("{dir}/entries"))
        .map(|d| {
            d.filter_map(|x| x.ok())
                .map(|x| x.path().to_string_lossy().to_string())
                .filter(|p| p.ends_with(".txt"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let _ = builtin_addrs(ctx);
    let mut report = String::new();
    // Per function: (entries, ok, sum of median cycles, sum of median instructions)
    let mut per: std::collections::BTreeMap<u32, (u32, u32, u64, u64)> = Default::default();
    for f in &files {
        let name = f.rsplit('/').next().unwrap_or(f);
        let fa = name
            .split('-')
            .next()
            .and_then(|a| u32::from_str_radix(a, 16).ok());
        if only.is_some() && fa != only {
            continue;
        }
        let res = crate::hookbench::in_child(|fd| {
            let line = replay_child(ctx, &dir, f, reps);
            crate::hookbench::write_all(fd, line.as_bytes());
        });
        let line = String::from_utf8_lossy(&res).to_string();
        let line = if line.is_empty() {
            format!("{name} FAIL crash or timeout")
        } else {
            line
        };
        println!("replay {}", line.trim_end());
        let _ = writeln!(report, "{}", line.trim_end());
        // "<name> ok <cycles> <instructions> ..." or "<name> FAIL ..."
        let w: Vec<&str> = line.split_whitespace().collect();
        let p = per.entry(fa.unwrap_or(0)).or_default();
        p.0 = p.0.wrapping_add(1);
        if w.get(1) == Some(&"ok") {
            p.1 = p.1.wrapping_add(1);
            p.2 =
                p.2.wrapping_add(w.get(2).and_then(|x| x.parse().ok()).unwrap_or(0));
            p.3 =
                p.3.wrapping_add(w.get(3).and_then(|x| x.parse().ok()).unwrap_or(0));
        }
    }
    let mut table = String::from("function  entries  ok  mean_cycles  mean_instr  ipc\n");
    for (a, (k, ok, cy, ins)) in &per {
        let d = (*ok).max(1) as u64;
        let (c, i) = (
            cy.checked_div(d).unwrap_or(0),
            ins.checked_div(d).unwrap_or(0),
        );
        let ipc = if c > 0 { i as f64 / c as f64 } else { 0.0 };
        let _ = writeln!(table, "{a:08x}  {k:7}  {ok:2}  {c:11}  {i:10}  {ipc:.2}");
    }
    print!("{table}");
    if let Some(o) = out {
        let _ = std::fs::write(&o, format!("{report}{table}"));
    }
    std::process::exit(0);
}

/// One entry, in a forked child: "<name> ok <median cycles> <median instructions> <min cycles>
/// <reps> <builtin calls>" or "<name> FAIL <why>".
fn replay_child(ctx: &mut Context, dir: &str, file: &str, reps: u32) -> String {
    std::panic::set_hook(Box::new(|_| {}));
    let name = file
        .rsplit('/')
        .next()
        .unwrap_or(file)
        .trim_end_matches(".txt")
        .to_string();
    let (e, pre) = match load(dir, file) {
        Ok(x) => x,
        Err(m) => return format!("{name} FAIL {m}"),
    };
    let cycles = crate::hookbench::Counter::new(0 /* CPU_CYCLES */);
    let instrs = crate::hookbench::Counter::new(1 /* INSTRUCTIONS */);
    runtime::set_tsc_frozen(true);
    calls().rec = e.calls.clone();
    runtime::set_builtin_hook(Some(replay_hook));
    let saved = ctx.cpu.clone();
    let (mut cy, mut ins) = (Vec::new(), Vec::new());
    for rep in 0..reps {
        for ((a, _, _), p) in e.pages.iter().zip(&pre) {
            apply_runs(ctx.memory.bytes, &[(*a, p.clone())]);
        }
        ctx.cpu = saved.clone();
        set_state(ctx, &e.input);
        runtime::set_tsc_state(e.tsc);
        let c = calls();
        c.next = 0;
        c.diverged = None;
        if let (Some(a), Some(b)) = (&cycles, &instrs) {
            a.start();
            b.start();
        }
        let r = run(ctx, e.addr, e.ret);
        let (c1, i1) = match (&cycles, &instrs) {
            (Some(a), Some(b)) => (a.stop(), b.stop()),
            _ => (0, 0),
        };
        let Some(ret) = r else {
            return format!("{name} FAIL panic (run {rep})");
        };
        let c = calls();
        if let Some(d) = &c.diverged {
            return format!("{name} FAIL diverged: {d}");
        }
        if rep == 0 {
            if c.next != e.calls.len() {
                return format!(
                    "{name} FAIL made {} of {} builtin calls",
                    c.next,
                    e.calls.len()
                );
            }
            if let Some(why) = check(&e, &pre, ret, &state_of(ctx), ctx.memory.bytes) {
                return format!("{name} FAIL mismatch: {why}");
            }
        }
        cy.push(c1);
        ins.push(i1);
    }
    // The first run warms caches (and a JIT's compiles): the medians of the others.
    let (cs, is) = if cy.len() > 1 {
        (cy.get(1..).unwrap_or(&[]), ins.get(1..).unwrap_or(&[]))
    } else {
        (&cy[..], &ins[..])
    };
    format!(
        "{name} ok {} {} {} {} {}",
        median(cs),
        median(is),
        cs.iter().min().copied().unwrap_or(0),
        reps,
        e.calls.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(seed: u32) -> State {
        let mut s = State::default();
        for (j, r) in s.r.iter_mut().enumerate() {
            *r = seed.wrapping_mul(0x1000).wrapping_add(j as u32);
        }
        s.eflags = 0x246;
        s.fs_base = 0x7ffd_f000;
        s.fpu_control = 0x27f;
        s.fpu_cc = 0x4000;
        s.st_top = 6;
        s.st[6] = 1.5f64.to_bits();
        s.st[7] = (-0.0f64).to_bits();
        s.mm[3] = 0xdead_beef_0000_0001;
        s.xmm[15] = u128::MAX - 7;
        s
    }

    fn entry() -> Entry {
        let mut input = state(1);
        input.r[ESP] = 0x0019_f000;
        let mut output = state(2);
        output.r[ESP] = 0x0019_f004;
        Entry {
            addr: 0x0040_1000,
            n: 3,
            tsc: (5, 0x1234_5678_9abc),
            frame: 2400,
            calls_before: 99,
            input,
            pages: vec![(0x19e000, 0x1000, 0), (0x50_0010, 0xff0, 0)],
            calls: vec![Call {
                from: 0x40_1234,
                builtin: 0xf000_0010,
                esp: 0x19_efd0,
                args: [1, 2, 3, 4, 5, 6],
                post: state(3),
                writes: vec![(0x50_0020, vec![1, 2, 3])],
            }],
            ret: 0x40_2000,
            output,
            writes: vec![(0x50_0100, vec![0xaa, 0xbb])],
            nested: vec![(0x40_3000, 2)],
        }
    }

    #[test]
    fn text_round_trip() {
        let e = entry();
        let t = e.to_text();
        assert_eq!(Entry::parse(&t), Some(e));
        // A truncated entry (no "end") doesn't parse.
        let cut = t.trim_end_matches("end\n");
        assert_eq!(Entry::parse(cut), None);
    }

    #[test]
    fn diff_and_apply() {
        let a = vec![0u8; 64];
        let mut b = a.clone();
        b[3] = 1;
        b[9] = 2; // within 8 of 3: one run
        b[40] = 3; // a run of its own
        let runs = diff_runs(0x100, &a, &b);
        assert_eq!(
            runs,
            vec![(0x103, vec![1, 0, 0, 0, 0, 0, 2]), (0x128, vec![3])]
        );
        let mut mem = vec![0u8; 0x200];
        apply_runs(&mut mem, &runs);
        assert_eq!(&mem[0x100..0x140], &b[..]);
        // Runs past the end are cut, not a panic.
        apply_runs(&mut mem, &[(0x1ff, vec![9, 9, 9])]);
        assert_eq!(mem[0x1ff], 9);
    }

    /// The memory and state of a run that matches `e` exactly.
    fn matching(e: &Entry) -> (Vec<Vec<u8>>, Vec<u8>) {
        let mut mem = vec![0u8; 0x60_0000];
        let mut pre = Vec::new();
        for (a, l, _) in &e.pages {
            let p: Vec<u8> = (0..*l).map(|x| (x as u8).wrapping_mul(7)).collect();
            apply_runs(&mut mem, &[(*a, p.clone())]);
            pre.push(p);
        }
        apply_runs(&mut mem, &e.writes);
        (pre, mem)
    }

    #[test]
    fn check_matches_and_masks() {
        let e = entry();
        let (pre, mut mem) = matching(&e);
        let mut out = e.output.clone();
        assert_eq!(check(&e, &pre, e.ret, &out, &mem), None);
        // Not compared: flags (except DF), ecx, edx, xmm, the x87 slots below the top.
        out.eflags ^= 0x8d5;
        out.r[1] ^= 1;
        out.r[2] ^= 1;
        out.xmm[0] = 1;
        out.st[0] = 7;
        assert_eq!(check(&e, &pre, e.ret, &out, &mem), None);
        // The dead stack below the entry esp isn't compared; the live stack above it is.
        mem[0x19efff] ^= 1;
        assert_eq!(check(&e, &pre, e.ret, &out, &mem), None);
    }

    #[test]
    fn check_finds_differences() {
        let e = entry();
        let (pre, mem) = matching(&e);
        let out = e.output.clone();
        assert!(
            check(&e, &pre, e.ret + 1, &out, &mem)
                .unwrap()
                .starts_with("returned")
        );
        for i in [0usize, 3, 4, 5, 6, 7] {
            let mut o = out.clone();
            o.r[i] ^= 0x10;
            assert!(check(&e, &pre, e.ret, &o, &mem).is_some(), "register {i}");
        }
        let mut o = out.clone();
        o.st[7] ^= 1;
        assert!(
            check(&e, &pre, e.ret, &o, &mem)
                .unwrap()
                .starts_with("x87 stack")
        );
        let mut o = out.clone();
        o.st_top = 5;
        assert!(
            check(&e, &pre, e.ret, &o, &mem)
                .unwrap()
                .starts_with("x87 top")
        );
        let mut o = out.clone();
        o.eflags ^= 1 << 10;
        assert_eq!(
            check(&e, &pre, e.ret, &o, &mem).as_deref(),
            Some("DF differs")
        );
        // A recorded write missing, and a stray write in a recorded page.
        let mut m = mem.clone();
        m[0x50_0100] = 0;
        assert_eq!(
            check(&e, &pre, e.ret, &out, &m).as_deref(),
            Some("memory 500100: 00, expected aa")
        );
        let mut m = mem.clone();
        m[0x50_0ff0] ^= 0xff;
        assert!(
            check(&e, &pre, e.ret, &out, &m)
                .unwrap()
                .starts_with("memory 500ff0")
        );
        // The stack page above the entry esp is live... but this page (0x19e000..0x19f000) is
        // all below esp 0x19f000: dead.
        let mut m = mem.clone();
        m[0x19e000] ^= 1;
        assert_eq!(check(&e, &pre, e.ret, &out, &m), None);
    }

    #[test]
    fn median_of_runs() {
        assert_eq!(median(&[]), 0);
        assert_eq!(median(&[5]), 5);
        assert_eq!(median(&[9, 1, 5]), 5);
        assert_eq!(median(&[4, 1, 3, 2]), 2);
    }

    #[test]
    fn page_names() {
        let h = page_hash(&[1, 2, 3]);
        assert_ne!(h, page_hash(&[1, 2, 4]));
        assert_eq!(
            page_file("/c", 0xff0, 0xab),
            "/c/pages/00000000000000ab-ff0.bin"
        );
    }
}
