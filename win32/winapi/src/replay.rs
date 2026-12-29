//! Hot-path replay corpus (native Linux only): capture the inputs of real calls of hot translated
//! functions once, during a game run, then replay them forever without the game: no window, GPU,
//! audio or Wine. For evaluating code generation (tc's Rust and IR modes, the JIT) on identical
//! inputs. Notes: deusex-web traces/jit-NOTES.md, "Hot-path replay".
//!
//! THESEUS_REPLAY_CAPTURE=<dir>[,k=<per function>][,after=<frame>][,gap=<frames>][,site=<per site>]
//! with tc TC_HOOK=<the functions in <dir>/functions.txt> (one hex address first on each line):
//! from presented frame `after` (default 0), at most every `gap` frames (default 30) per function
//! and up to `k` (default 8) per function, at most `site` (default k/2, at least 1) per return
//! address (failed samples have their own cap per site, `site` doubled, so a site whose samples
//! keep failing stops costing forks but doesn't use up the function's quota), a hooked call forks
//! a child that
//!   1. protects all guest memory and runs the function to its return with rdtsc frozen,
//!      recording every page it touches as it was before (the inputs), every builtin it calls
//!      (target, esp, the state after it and the guest bytes it wrote), and the state after it
//!      (where it returned, registers, written bytes);
//!   2. puts the inputs back and runs it again with the builtins stubbed from the record, with
//!      only the recorded pages accessible: the outputs must match (`check`) and it must touch
//!      no other page;
//!   3. writes the entry: `<dir>/entries/<addr>-<n>.txt` (the first n not taken yet, so a second
//!      capture into the same dir adds to it) and the touched pages, deduplicated by content,
//!      under `<dir>/pages/`. A dropped sample is a line in `<dir>/capture.log`.
//!
//! Builtins in a capture child: only those in `PURE_BUILTINS` run (no file, socket, GPU or audio
//! I/O, no waiting on another thread); a call to any other is a dropped sample ("impure builtin
//! <address>"), and the builtin never runs. That is what makes sharing the game's open file
//! descriptions and shared mappings with the child safe: nothing in it uses them, so a ReadFile
//! can't move the game's file offset or a GPU call write to its command stream. Grow the list
//! from capture.log. A builtin runs with all guest memory closed, and the pages it touches are
//! copied on their first touch, so recording a call costs the pages it touches, not every page
//! the sample has touched. A syscall that fails with EFAULT (a guest buffer the kernel found
//! closed) drops the sample too.
//!
//! Every 600 frames `<dir>/counts.txt` gets a line of calls per function so far (weights).
//! Calls nested inside a sampled call to other listed functions are in its entry (`nested`; the
//! sampled call itself isn't one).
//!
//! THESEUS_REPLAY=<dir>[,reps=<R>][,fn=<hex addr>][,out=<file>][,code=0]: once the program's
//! modules are mapped (before any DllMain or its entry point), run every entry of the corpus
//! instead: in a child per entry, R times (default 11) from its inputs, builtins stubbed, the
//! translations run (never a lifted replacement: as in capture). Only the entry's pages are open
//! (read-write), plus the modules' executable sections read-only (a JIT or the interpreter reads
//! code; `code=0` closes them too); a read of any other guest page fails the entry ("unrecorded
//! page at <addr>"), and so does a write to a page it didn't record ("stray write"). A builtin
//! call the record doesn't have, or one from another place, to another builtin, with another esp
//! or other stack arguments, fails it at once (the real builtin never runs). Every run is
//! checked, not only the first: a check costs about what putting the inputs back does, runs after
//! the counters stop, and a JIT may tier up to new code on any run. User cycles and instructions
//! on the performance cores are counted for each run. Prints a line per entry and a table per
//! function (medians of runs 2..R), then exits.
//!
//! What a check compares (as THESEUS_DIFFTEST does): where the function returned, eax ebx esi edi
//! ebp esp, the x87 stack, DF, and the bytes of every recorded page except the dead stack below
//! the entry esp. Flags, ecx/edx and xmm aren't compared (code generators may leave them
//! differently: tc's Rust mode doesn't write flags at `ret`), but are recorded. The dead stack
//! is left out because each code generator leaves its own scratch there; the stack arguments of
//! a builtin call, which sit there, are compared at the call instead: as many words as the
//! builtin popped (stdcall; at most the 6 recorded), none for a builtin that pops none (cdecl:
//! its argument count isn't known, and the words past the arguments are generator scratch).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed,
};

use runtime::{ContFn, Context};

/// Below the entry esp: the callee's own frames, left out of the comparison.
const DEAD_STACK: u32 = 1 << 16;
/// Pages one sample may touch.
const TOUCH_MAX: usize = 4096;

// ------------------------------------------------------------------------------- the format

/// The architectural state a corpus entry records (32-bit code: GPRs, EFLAGS, fs base, x87 in
/// plain form, MMX; xmm0-15 in builds with the x64 feature, else zeros; MXCSR).
#[derive(Clone, Debug, PartialEq)]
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
    pub mxcsr: u32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            r: [0; 8],
            eflags: 0,
            fs_base: 0,
            fpu_control: 0,
            fpu_cc: 0,
            st_top: 0,
            st: [0; 8],
            mm: [0; 8],
            xmm: [0; 16],
            mxcsr: 0x1f80,
        }
    }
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
    if s.mxcsr != 0x1f80 {
        let _ = write!(out, " mxcsr {:x}", s.mxcsr);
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
    if let Some(tag) = it.next() {
        if tag != "mxcsr" {
            return None;
        }
        s.mxcsr = num(&mut it)? as u32;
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
    // The expected bytes: the pages before, with the written runs placed by binary search over
    // the pages sorted by address (each run costs its own length, not pages x length).
    let mut want: Vec<Vec<u8>> = pre.to_vec();
    let mut order: Vec<usize> = (0..e.pages.len().min(want.len())).collect();
    let lo_of = |i: usize| e.pages.get(i).map_or(0u64, |p| p.0 as u64);
    order.sort_unstable_by_key(|&i| lo_of(i));
    for (wa, wb) in &e.writes {
        // An entry is read from a file: a run that would wrap is a corrupt entry, not a panic.
        let start = *wa as u64;
        let Some(end) = u64::try_from(wb.len())
            .ok()
            .and_then(|n| start.checked_add(n))
        else {
            return Some(format!("write run at {wa:x} (+{:x}) overflows", wb.len()));
        };
        let first = order
            .partition_point(|&i| lo_of(i) <= start)
            .saturating_sub(1);
        for &i in order.get(first..).unwrap_or(&[]) {
            let (Some(&(lo, l, _)), Some(page)) = (e.pages.get(i), want.get_mut(i)) else {
                continue;
            };
            let lo = lo as u64;
            let Some(hi) = lo.checked_add(l as u64) else {
                return Some(format!("page {lo:x} (+{l:x}) overflows"));
            };
            if lo >= end {
                break;
            }
            let (from, to) = (start.max(lo), end.min(hi));
            if from >= to {
                continue;
            }
            // from >= start and from >= lo (from is their max), so these never fail; checked
            // rather than trusted all the same.
            let (Some(s0), Some(s1), Some(d0), Some(d1)) = (
                from.checked_sub(start),
                to.checked_sub(start),
                from.checked_sub(lo),
                to.checked_sub(lo),
            ) else {
                continue;
            };
            let src = wb.get(s0 as usize..s1 as usize);
            let dst = page.get_mut(d0 as usize..d1 as usize);
            if let (Some(src), Some(dst)) = (src, dst) {
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = *s;
                }
            }
        }
    }
    for ((a, l, _), want) in e.pages.iter().zip(&want) {
        let got = mem.get(*a as usize..(*a as usize).wrapping_add(*l as usize));
        let Some(got) = got else {
            return Some(format!("page {a:x} outside guest memory"));
        };
        if got == want.as_slice() {
            continue;
        }
        for (k, (g, w)) in got.iter().zip(want).enumerate() {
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

fn state_of(ctx: &mut Context) -> State {
    ctx.cpu.fpu.to_plain();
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
        mxcsr: c.mxcsr,
    }
}

fn set_state(ctx: &mut Context, s: &State) {
    let c = &mut ctx.cpu;
    let g = &mut c.regs;
    [g.eax, g.ecx, g.edx, g.ebx, g.esp, g.ebp, g.esi, g.edi] = s.r;
    g.fs_base = s.fs_base;
    c.flags = runtime::Flags::from_bits_retain(s.eflags);
    c.fpu.init();
    c.fpu.control = s.fpu_control;
    c.fpu.cc = s.fpu_cc;
    c.fpu.st_top = (s.st_top as usize).min(8);
    c.fpu.st = s.st.map(f64::from_bits);
    c.mxcsr = s.mxcsr & runtime::MXCSR_MASK;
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
    MAP.get_or_init(|| ctx.blocks.iter().map(|(a, f)| (f as usize, a)).collect())
}

// ------------------------------------------------------------------------------- page tracking

/// The child's page tracking (one thread: the forked one). Host page addresses touched, and
/// each one's bytes before the first touch.
static mut T_BASE: usize = 0;
static mut T_LEN: usize = 0;
static mut T_N: usize = 0;
static mut T_ADDR: [usize; TOUCH_MAX] = [0; TOUCH_MAX];
static mut T_BUF: *mut u8 = std::ptr::null_mut();
/// A byte per host page of the guest span: nonzero once the page is touched (in T_ADDR).
static mut T_MAP: *mut u8 = std::ptr::null_mut();
/// While a builtin runs in a capture child: the pages it touches, each one's bytes before.
static mut D_N: usize = 0;
static mut D_ADDR: [usize; TOUCH_MAX] = [0; TOUCH_MAX];
static mut D_BUF: *mut u8 = std::ptr::null_mut();
static T_IN_BUILTIN: AtomicBool = AtomicBool::new(false);
/// A verifying or replaying run: only the recorded pages are open, and a fault on any other
/// page of the guest span ends the child with "unrecorded page" or "stray write".
static T_STRICT: AtomicBool = AtomicBool::new(false);

// ------------------------------------------------------------------------------- failing at once

/// Where a child's report goes (its pipe), and the prefix of a failure line ("drop verify ",
/// "<entry> FAIL "): `fail` writes them and ends the child.
static FAIL_FD: AtomicI32 = AtomicI32::new(-1);
static mut FAIL_PREFIX: [u8; 160] = [0; 160];
static FAIL_PREFIX_LEN: AtomicUsize = AtomicUsize::new(0);

fn set_fail(fd: i32, prefix: &str) {
    let b = prefix.as_bytes();
    let n = b.len().min(160);
    unsafe {
        #[allow(static_mut_refs)]
        for (d, s) in FAIL_PREFIX.iter_mut().zip(b.get(..n).unwrap_or(&[])) {
            *d = *s;
        }
    }
    FAIL_PREFIX_LEN.store(n, Relaxed);
    FAIL_FD.store(fd, Relaxed);
}

/// End the child with a failure line: the prefix, `parts`, a newline. Allocates nothing, so the
/// fault handler can call it. Without a report pipe (not in a child: can't happen, the hooks
/// that call it are only installed in one), to stderr.
fn fail(parts: &[&[u8]]) -> ! {
    let fd = FAIL_FD.load(Relaxed);
    let fd = if fd < 0 { 2 } else { fd };
    let n = FAIL_PREFIX_LEN.load(Relaxed);
    unsafe {
        #[allow(static_mut_refs)]
        let prefix = FAIL_PREFIX.get(..n).unwrap_or(&[]);
        for p in std::iter::once(prefix).chain(parts.iter().copied()) {
            crate::hookbench::write_all(fd, p);
        }
        crate::hookbench::write_all(fd, b"\n");
        libc::_exit(0)
    }
}

fn fail_msg(msg: &str) -> ! {
    fail(&[msg.as_bytes()])
}

/// `v` in lower-case hex, no leading zeros, into `buf`.
fn hex_into(buf: &mut [u8; 16], v: usize) -> &[u8] {
    let mut i = 16usize;
    let mut v = v;
    loop {
        i = i.wrapping_sub(1);
        if let Some(slot) = buf.get_mut(i) {
            *slot = b"0123456789abcdef".get(v & 15).copied().unwrap_or(b'?');
        }
        v >>= 4;
        if v == 0 || i == 0 {
            break;
        }
    }
    buf.get(i..).unwrap_or(&[])
}

/// Whether the fault in `uctx` was a write (x86-64's page-fault error code, bit 1).
fn fault_was_write(uctx: *mut libc::c_void) -> bool {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let uc = &*(uctx as *const libc::ucontext_t);
        uc.uc_mcontext
            .gregs
            .get(libc::REG_ERR as usize)
            .is_some_and(|e| e & 2 != 0)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = uctx;
        false
    }
}

extern "C" fn on_touch(_sig: i32, info: *mut libc::siginfo_t, uctx: *mut libc::c_void) {
    unsafe {
        let at = (*info).si_addr() as usize;
        let (lo, len) = guest_span();
        if at < lo || at.wrapping_sub(lo) >= len {
            // Not ours: die of it as without the handler.
            libc::signal(libc::SIGSEGV, libc::SIG_DFL);
            libc::signal(libc::SIGBUS, libc::SIG_DFL);
            return;
        }
        if T_STRICT.load(Relaxed) {
            let mut b = [0u8; 16];
            let what: &[u8] = if fault_was_write(uctx) {
                b"stray write to unrecorded page at "
            } else {
                b"unrecorded page at "
            };
            fail(&[what, hex_into(&mut b, at.wrapping_sub(T_BASE))]);
        }
        let page = at & !0xfff;
        let slot = T_MAP.wrapping_add(page.wrapping_sub(lo) >> 12);
        let seen = *slot != 0;
        if !seen && T_N >= TOUCH_MAX {
            fail(&[b"too many pages"]);
        }
        let in_builtin = T_IN_BUILTIN.load(Relaxed);
        if in_builtin && D_N >= TOUCH_MAX {
            fail(&[b"builtin touched too many pages"]);
        }
        libc::mprotect(
            page as *mut libc::c_void,
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
        );
        if !seen {
            std::ptr::copy_nonoverlapping(page as *const u8, T_BUF.wrapping_add(T_N << 12), 4096);
            #[allow(static_mut_refs)]
            if let Some(a) = T_ADDR.get_mut(T_N) {
                *a = page;
            }
            T_N = T_N.wrapping_add(1);
            *slot = 1;
        }
        if in_builtin {
            std::ptr::copy_nonoverlapping(page as *const u8, D_BUF.wrapping_add(D_N << 12), 4096);
            #[allow(static_mut_refs)]
            if let Some(a) = D_ADDR.get_mut(D_N) {
                *a = page;
            }
            D_N = D_N.wrapping_add(1);
        }
    }
}

/// Set up page tracking over the context's guest memory and install the fault handler.
fn track(ctx: &Context, buffers: bool) {
    unsafe {
        T_BASE = ctx.memory.as_ptr() as usize;
        T_LEN = ctx.memory.bytes.len();
        T_N = 0;
        D_N = 0;
        if buffers {
            let pages = guest_span().1 >> 12;
            T_BUF = Box::leak(vec![0u8; TOUCH_MAX * 4096].into_boxed_slice()).as_mut_ptr();
            D_BUF = Box::leak(vec![0u8; TOUCH_MAX * 4096].into_boxed_slice()).as_mut_ptr();
            T_MAP = Box::leak(vec![0u8; pages.max(1)].into_boxed_slice()).as_mut_ptr();
        }
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_touch as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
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

/// Open the host pages holding guest range [glo, glo + len) with `prot`.
fn open_guest(glo: u32, len: u32, prot: i32) {
    let (lo, span) = guest_span();
    let a = unsafe { T_BASE }.wrapping_add(glo as usize);
    let from = (a & !0xfff).max(lo);
    let to = (a.wrapping_add(len as usize).wrapping_add(0xfff) & !0xfff).min(lo.wrapping_add(span));
    if to > from {
        unsafe { libc::mprotect(from as *mut libc::c_void, to.wrapping_sub(from), prot) };
    }
}

/// Guest page range [glo, ghi) of host page `host`, and the guest bytes it holds from `buf`
/// (a copy of the whole host page).
fn guest_part(host: usize, buf: *const u8) -> Option<(u32, u32, &'static [u8])> {
    unsafe {
        let glo = host.max(T_BASE).wrapping_sub(T_BASE);
        let ghi = host
            .wrapping_add(4096)
            .min(T_BASE.wrapping_add(T_LEN))
            .wrapping_sub(T_BASE);
        if glo >= ghi {
            return None;
        }
        let from = glo.wrapping_add(T_BASE).wrapping_sub(host);
        let b = std::slice::from_raw_parts(buf.wrapping_add(from), ghi.wrapping_sub(glo));
        Some((glo as u32, ghi as u32, b))
    }
}

/// Touched page j: its guest range [glo, ghi) and its bytes before (from the buffer).
fn touched(j: usize) -> Option<(u32, u32, &'static [u8])> {
    unsafe {
        #[allow(static_mut_refs)]
        let host = *T_ADDR.get(j)?;
        guest_part(host, T_BUF.wrapping_add(j << 12))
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
    inside: bool,
}

static mut CALLS: Calls = Calls {
    rec: Vec::new(),
    next: 0,
    inside: false,
};

#[allow(static_mut_refs)]
fn calls() -> &'static mut Calls {
    // Safety: only the forked child (one thread) uses it.
    unsafe { &mut CALLS }
}

/// The builtins a capture child may run (see the module doc): no I/O on a file, socket or device,
/// no wait on another thread. Each only reads clocks, the thread's own state, or guest memory
/// (the heap and interlocked functions write guest memory, which the record has).
fn pure_builtins() -> &'static [ContFn] {
    &[
        crate::kernel32::GetTickCount_stdcall,
        crate::kernel32::QueryPerformanceCounter_stdcall,
        crate::kernel32::QueryPerformanceFrequency_stdcall,
        crate::kernel32::GetCurrentThreadId_stdcall,
        crate::kernel32::GetCurrentProcessId_stdcall,
        crate::kernel32::GetCurrentThread_stdcall,
        crate::kernel32::GetCurrentProcess_stdcall,
        crate::kernel32::GetLastError_stdcall,
        crate::kernel32::SetLastError_stdcall,
        crate::kernel32::TlsGetValue_stdcall,
        crate::kernel32::TlsSetValue_stdcall,
        crate::kernel32::InterlockedIncrement_stdcall,
        crate::kernel32::InterlockedDecrement_stdcall,
        crate::kernel32::InterlockedExchange_stdcall,
        crate::kernel32::InterlockedCompareExchange_stdcall,
        crate::kernel32::InterlockedExchangeAdd_stdcall,
        // Waits only on a section another thread holds, which the child (one thread) times
        // out on: a dropped sample, nothing shared touched.
        crate::kernel32::EnterCriticalSection_stdcall,
        crate::kernel32::LeaveCriticalSection_stdcall,
        crate::kernel32::GetProcessHeap_stdcall,
        crate::kernel32::HeapAlloc_stdcall,
        crate::kernel32::HeapFree_stdcall,
        crate::kernel32::HeapReAlloc_stdcall,
        crate::kernel32::HeapSize_stdcall,
    ]
}

/// Pure builtin registered by a split-out leaf crate (`winmm::timeGetTime_stdcall`).
static EXTRA_PURE: std::sync::OnceLock<ContFn> = std::sync::OnceLock::new();

/// Register a leaf-crate pure builtin (idempotent).
pub fn register_pure_builtin(func: ContFn) {
    let _ = EXTRA_PURE.set(func);
}

/// A builtin the tests' guest function calls, allowed as if it were in `pure_builtins`.
#[cfg(test)]
static TEST_PURE: AtomicUsize = AtomicUsize::new(0);

fn is_pure(func: ContFn) -> bool {
    #[cfg(test)]
    if TEST_PURE.load(Relaxed) == func as usize {
        return true;
    }
    if EXTRA_PURE
        .get()
        .is_some_and(|&f| f as usize == func as usize)
    {
        return true;
    }
    pure_builtins().iter().any(|&f| f as usize == func as usize)
}

/// Capture: run the builtin, recording what it did.
fn record_hook(ctx: &mut Context, from: u32, func: ContFn) -> bool {
    let c = calls();
    let builtin = builtin_addrs(ctx)
        .get(&(func as usize))
        .copied()
        .unwrap_or(0);
    if c.inside {
        // A builtin called from guest code a builtin called back: not replayable.
        fail_msg(&format!(
            "builtin {builtin:x} called from guest code a builtin called"
        ));
    }
    if !is_pure(func) {
        fail_msg(&format!("impure builtin {builtin:x} from {from:x}"));
    }
    let esp = ctx.cpu.regs.esp;
    let mut args = [0u32; 6];
    for (j, a) in args.iter_mut().enumerate() {
        *a = ctx
            .memory
            .read::<u32>(esp.wrapping_add((j as u32).wrapping_mul(4)));
    }
    c.inside = true;
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    ctx.cpu.regs.eip_context = from;
    // All guest memory closed: the pages the builtin touches are copied as they were before it
    // (and recorded as inputs if new), the rest reopen on the guest's next touch.
    unsafe { D_N = 0 };
    T_IN_BUILTIN.store(true, Relaxed);
    protect_all(libc::PROT_NONE);
    unsafe { *libc::__errno_location() = 0 };
    func(ctx);
    let err = unsafe { *libc::__errno_location() };
    T_IN_BUILTIN.store(false, Relaxed);
    c.inside = false;
    if err == libc::EFAULT {
        fail_msg(&format!(
            "builtin {builtin:x} from {from:x}: a syscall found guest memory closed (EFAULT)"
        ));
    }
    if ctx.redirect != 0 {
        fail_msg(&format!("builtin {builtin:x} redirected control"));
    }
    let mut writes = Vec::new();
    for j in 0..unsafe { D_N } {
        #[allow(static_mut_refs)]
        let Some(&host) = (unsafe { D_ADDR.get(j) }) else {
            continue;
        };
        let Some((lo, hi, before)) = guest_part(host, unsafe { D_BUF.wrapping_add(j << 12) })
        else {
            continue;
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

/// How many stack words of a recorded call to compare: as many as the builtin popped (stdcall),
/// at most the 6 recorded; none if it popped none (cdecl, see the module doc).
fn stack_args(r: &Call) -> usize {
    let popped = r.post.r[ESP].wrapping_sub(r.esp);
    if popped > 6 * 4 {
        return 6;
    }
    (popped >> 2) as usize
}

/// Replay: stand in for the builtin with the recorded call's effects. Anything but the recorded
/// call ends the run at once (`fail`): the real builtin never runs.
fn replay_hook(ctx: &mut Context, from: u32, func: ContFn) -> bool {
    let c = calls();
    let builtin = builtin_addrs(ctx)
        .get(&(func as usize))
        .copied()
        .unwrap_or(0);
    let esp = ctx.cpu.regs.esp;
    let Some(r) = c.rec.get(c.next) else {
        fail_msg(&format!(
            "extra builtin call {}: {builtin:x} from {from:x} esp {esp:x}",
            c.next
        ));
    };
    if r.from != from || r.builtin != builtin || r.esp != esp {
        fail_msg(&format!(
            "builtin call {}: {builtin:x} from {from:x} esp {esp:x}, recorded {:x} from {:x} esp {:x}",
            c.next, r.builtin, r.from, r.esp
        ));
    }
    for j in 0..stack_args(r) {
        let got = ctx
            .memory
            .read::<u32>(esp.wrapping_add((j as u32).wrapping_mul(4)));
        let want = r.args.get(j).copied().unwrap_or(0);
        if got != want {
            fail_msg(&format!(
                "builtin call {}: {builtin:x} from {from:x} stack argument {j} {got:x}, recorded {want:x}",
                c.next
            ));
        }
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
/// Per (function, return address): samples taken, samples dropped.
static SITES: std::sync::Mutex<Option<HashMap<(u32, u32), (u32, u32)>>> =
    std::sync::Mutex::new(None);
/// In a capture child: the sampled function, whose own entry isn't a nested call.
static SELF_SKIP: AtomicU32 = AtomicU32::new(0);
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
    for v in [
        "THESEUS_HOOKBENCH",
        "THESEUS_DIFFTEST",
        "THESEUS_HOOKCOUNT",
        "THESEUS_INTERP_DIFF",
    ] {
        if envvar::var_os(v).is_some() {
            log::warn!("THESEUS_REPLAY_CAPTURE is set: {v} is ignored (one entry hook)");
        }
    }
    install_cfg(cfg);
    true
}

/// Install capture with `cfg` (parsed from THESEUS_REPLAY_CAPTURE, or a test's).
fn install_cfg(cfg: CaptureCfg) {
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
        if SELF_SKIP
            .compare_exchange(addr, 0, Relaxed, Relaxed)
            .is_ok()
        {
            return None;
        }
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
    // Taken samples count against the site's quota, dropped ones against their own cap.
    let site_ok = SITES.lock().is_ok_and(|mut m| {
        let (ok, bad) = *m
            .get_or_insert_with(HashMap::new)
            .entry((addr, ret_addr))
            .or_insert((0, 0));
        ok < cfg.site && bad < cfg.site.saturating_mul(2)
    });
    if site_ok {
        s.next_frame.store(frame.wrapping_add(cfg.gap), Relaxed);
        let n = s.taken.load(Relaxed);
        let report = capture(ctx, cfg, addr, ret_addr, n, frame, calls);
        let ok = report.starts_with("ok");
        if ok {
            s.taken.fetch_add(1, Relaxed);
        }
        if let Ok(mut m) = SITES.lock() {
            if let Some(x) = m.as_mut().and_then(|m| m.get_mut(&(addr, ret_addr))) {
                if ok {
                    x.0 = x.0.wrapping_add(1);
                } else {
                    x.1 = x.1.wrapping_add(1);
                }
            }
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
        set_fail(fd, "drop ");
        let r = capture_child(ctx, cfg, addr, ret_addr, n, frame, calls, tsc);
        crate::hookbench::write_all(fd, r.as_bytes());
    });
    match out.map(|o| String::from_utf8_lossy(&o).to_string()) {
        Err(why) => format!("drop {why}"),
        Ok(s) if s.is_empty() => "drop crash or timeout".to_string(),
        Ok(s) => s,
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
    track(ctx, true);
    runtime::set_tsc_frozen(true);
    runtime::set_tsc_state(tsc);
    let _ = builtin_addrs(ctx);
    runtime::set_builtin_hook(Some(record_hook));
    // 1. The recording run.
    SELF_SKIP.store(addr, Relaxed);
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
    // 2. The verifying run: inputs back, builtins stubbed, only the recorded pages accessible
    // (a touch of any other ends the child: "drop verify unrecorded page ...").
    for ((a, _, _), p) in e.pages.iter().zip(&pre) {
        apply_runs(ctx.memory.bytes, &[(*a, p.clone())]);
    }
    protect_all(libc::PROT_NONE);
    for (a, l, _) in &e.pages {
        open_guest(*a, *l, libc::PROT_READ | libc::PROT_WRITE);
    }
    ctx.cpu = saved;
    set_state(ctx, &input);
    runtime::set_tsc_state(tsc);
    c.rec = e.calls.clone();
    c.next = 0;
    set_fail(FAIL_FD.load(Relaxed), "drop verify ");
    T_STRICT.store(true, Relaxed);
    runtime::set_builtin_hook(Some(replay_hook));
    let r2 = run(ctx, addr, ret_addr);
    runtime::set_builtin_hook(None);
    T_STRICT.store(false, Relaxed);
    protect_all(libc::PROT_READ | libc::PROT_WRITE);
    let Some(ret2) = r2 else {
        return "drop verify panic".into();
    };
    if c.next != e.calls.len() {
        return format!(
            "drop verify made {} of {} builtin calls",
            c.next,
            e.calls.len()
        );
    }
    let got = state_of(ctx);
    if let Some(why) = check(&e, &pre, ret2, &got, ctx.memory.bytes) {
        return format!("drop verify mismatch: {why}");
    }
    // 3. Write it: the pages, then the entry under the first free number (create_new).
    for ((_, l, h), p) in e.pages.iter().zip(&pre) {
        let f = page_file(&cfg.dir, *l, *h);
        if std::fs::metadata(&f).is_err() {
            let tmp = format!("{f}.{}", std::process::id());
            if std::fs::write(&tmp, p).is_err() || std::fs::rename(&tmp, &f).is_err() {
                return "drop page write failed".into();
            }
        }
    }
    use std::io::Write as _;
    for m in n..n.saturating_add(1 << 16) {
        let path = format!("{}/entries/{addr:08x}-{m}.txt", cfg.dir);
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        let mut f = match f {
            Ok(f) => f,
            Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return "drop entry write failed".into(),
        };
        e.n = m;
        if f.write_all(e.to_text().as_bytes()).is_err() {
            return "drop entry write failed".into();
        }
        return format!(
            "ok {m}: {} pages, {} builtin calls, {} bytes written",
            e.pages.len(),
            e.calls.len(),
            e.writes.iter().map(|(_, b)| b.len()).sum::<usize>()
        );
    }
    "drop no free entry number".into()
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
    let (mut reps, mut only, mut out, mut code) = (11u32, None, None, true);
    for kv in it {
        let (key, val) = kv.split_once('=').unwrap_or((kv, ""));
        match key {
            "reps" => reps = val.parse().unwrap_or(11).max(1),
            "fn" => only = u32::from_str_radix(val.trim_start_matches("0x"), 16).ok(),
            "out" => out = Some(val.to_string()),
            "code" => code = val != "0",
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
            let line = replay_child(ctx, fd, &dir, f, reps, code);
            crate::hookbench::write_all(fd, line.as_bytes());
        });
        let line = match res.map(|o| String::from_utf8_lossy(&o).to_string()) {
            Err(why) => format!("{name} FAIL {why}"),
            Ok(line) if line.is_empty() => format!("{name} FAIL crash or timeout"),
            Ok(line) => line,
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

/// The translation runs (never a lifted replacement), as in a capture child.
fn translation(_: &mut Context, _: u32) -> Option<u32> {
    None
}

/// One entry, in a forked child: "<name> ok <median cycles> <median instructions> <min cycles>
/// <reps> <builtin calls>" or "<name> FAIL <why>". `fd` is the report pipe (a failure inside a
/// run ends the child with its line there); `code`: the modules' code sections open read-only.
fn replay_child(
    ctx: &mut Context,
    fd: i32,
    dir: &str,
    file: &str,
    reps: u32,
    code: bool,
) -> String {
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
    set_fail(fd, &format!("{name} FAIL "));
    track(ctx, false);
    // A recorded page must be a whole host page here too (or the clipped first or last one of
    // the guest memory), or opening it would open guest bytes next to it.
    let base = ctx.memory.as_ptr() as usize;
    let glen = ctx.memory.bytes.len() as u64;
    for (a, l, _) in &e.pages {
        let h = base.wrapping_add(*a as usize);
        let end = h.wrapping_add(*l as usize);
        let one = *l > 0 && h & !0xfff == end.wrapping_sub(1) & !0xfff;
        let starts = h & 0xfff == 0 || *a == 0;
        let ends = end & 0xfff == 0 || (*a as u64).checked_add(*l as u64) == Some(glen);
        if !(one && starts && ends) {
            return format!(
                "{name} FAIL page {a:x} (+{l:x}) isn't a host page of this process's guest memory"
            );
        }
    }
    let cycles = crate::hookbench::Counter::new(0 /* CPU_CYCLES */);
    let instrs = crate::hookbench::Counter::new(1 /* INSTRUCTIONS */);
    runtime::set_tsc_frozen(true);
    runtime::set_entry_hook(translation);
    calls().rec = e.calls.clone();
    let saved = ctx.cpu.clone();
    // Only the recorded pages open (and the code, read-only): see the module doc.
    protect_all(libc::PROT_NONE);
    if code {
        for (lo, hi) in crate::interp::image_code() {
            open_guest(lo, hi.wrapping_sub(lo), libc::PROT_READ);
        }
    }
    for (a, l, _) in &e.pages {
        open_guest(*a, *l, libc::PROT_READ | libc::PROT_WRITE);
    }
    T_STRICT.store(true, Relaxed);
    runtime::set_builtin_hook(Some(replay_hook));
    let (mut cy, mut ins) = (Vec::new(), Vec::new());
    for rep in 0..reps {
        for ((a, _, _), p) in e.pages.iter().zip(&pre) {
            apply_runs(ctx.memory.bytes, &[(*a, p.clone())]);
        }
        ctx.cpu = saved.clone();
        set_state(ctx, &e.input);
        runtime::set_tsc_state(e.tsc);
        calls().next = 0;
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
        // Every run is checked (module doc), after the counters stop.
        let made = calls().next;
        if made != e.calls.len() {
            return format!(
                "{name} FAIL made {made} of {} builtin calls (run {rep})",
                e.calls.len()
            );
        }
        let got = state_of(ctx);
        if let Some(why) = check(&e, &pre, ret, &got, ctx.memory.bytes) {
            return format!("{name} FAIL mismatch (run {rep}): {why}");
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
#[path = "replay_e2e_tests.rs"]
mod e2e_tests;

#[cfg(test)]
#[path = "replay_state_tests.rs"]
mod tests_replay_state;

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
