//! The executed tests' cases, written out for wasm (deusex-web issue 2957). The tests of
//! tests_tcexec_fns.rs run a compiled function on the build host and compare its end with the
//! interpreter's. With TCEXEC_DUMP=<dir> each run `check_target` makes is also written there,
//! and tcexec_wasm.mjs (beside this crate's Cargo.toml) repeats it under node: the same
//! generic modules compiled for wasm32 with the generated crate's flags, from the same start,
//! against the interpreter's end recorded here.
//!
//! <dir>/<pid>-<n>-<test>/: `m<k>.ll` and `m<k>.o` (wasm32), the modules one load linked
//! together (the function's module and the test's stubs); `load.json`; `cases.jsonl`, a line
//! for each run (`Case`). <dir>/pages/<hash>: the 4 KiB pages of guest memory the cases start
//! from, each once. <dir>/skipped.tsv: the loads that have no wasm form (an x86-64 variant a
//! test loads itself; `check_target`'s are replaced by their generic modules, `instead`).
//! A load whose test doesn't go through `check_target` has no cases.jsonl, and the driver
//! counts it as not run.
//!
//! A run with loop barriers (`Fun::barrier`) is written with its request word, its loop heads
//! and what the interpreter's memory was each time it reached one (`Case::safepoints`): the
//! runner has the tests' safepoint, which writes guest memory, and the driver compares each
//! of the wasm run's safepoints with those.
//!
//! Without TCEXEC_DUMP nothing here does anything, nor in a sweep (TCX_BARRIER_SWEEP: its
//! safepoints change what a run does, and its runs needn't end as the interpreter's).

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use runtime::Context;

use crate::tests_tcexec_fns::{DATA, DATA_LEN, Fun, Loaded, Out, POKED, STACK, STACK_LO};

// `restore` is the runner's half.
#[allow(dead_code)]
#[path = "../tcexec-wasm/src/state.rs"]
mod state;

// The runner's `out` reads the same windows.
const _: () = assert!(
    state::DATA == DATA
        && state::DATA_LEN == DATA_LEN
        && state::STACK == STACK
        && state::STACK_LO == STACK_LO
        && state::POKED == POKED
);

const PAGE: usize = 4096;

fn root() -> Option<&'static Path> {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let sweep = std::env::var_os("TCX_BARRIER_SWEEP").is_some();
        std::env::var_os("TCEXEC_DUMP")
            .filter(|_| !sweep)
            .map(PathBuf::from)
    })
    .as_deref()
}

/// This thread's last load: its directory, and whether its modules are compiled for wasm32
/// yet (at its first case).
struct Load {
    dir: PathBuf,
    modules: usize,
    compiled: bool,
}

thread_local! {
    static LOAD: RefCell<Option<Load>> = const { RefCell::new(None) };
    /// What wasm32 compiles for the functions this thread's next load has the x86-64 variant of.
    static INSTEAD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// `check_target`'s next load is the x86-64 variant of its functions (its first module):
/// `generic` is what wasm32 compiles for them, and what the cases of that load run here.
pub(crate) fn instead(generic: String) {
    if root().is_some() {
        INSTEAD.set(Some(generic));
    }
}

fn quoted(s: &str) -> String {
    let mut q = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => q += "\\\"",
            '\\' => q += "\\\\",
            c if (c as u32) < 0x20 => q += &format!("\\u{:04x}", c as u32),
            c => q.push(c),
        }
    }
    q + "\""
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2 + 2);
    s.push('"');
    for b in bytes {
        s += &format!("{b:02x}");
    }
    s.push('"');
    s
}

fn append(path: &Path, line: &str) {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    f.and_then(|mut f| f.write_all(line.as_bytes()))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

/// The loaders' hook: the modules of one load (tests_tcexec_fns.rs `load_modules`).
pub(crate) fn loaded(name: &str, modules: &[&str], entries: &[u32]) {
    LOAD.set(None);
    let Some(root) = root() else { return };
    let instead = INSTEAD.take();
    let mut modules = modules.to_vec();
    if let (Some(generic), Some(first)) = (&instead, modules.first_mut()) {
        *first = generic.as_str();
    }
    if let Some(line) = modules
        .iter()
        .find_map(|ll| crate::tests_tcgeneric::x86_only(ll).into_iter().next())
    {
        let line = format!("{name}\tthe x86-64 variant: {}\n", line.trim());
        return append(&root.join("skipped.tsv"), &line);
    }
    static LOADS: AtomicUsize = AtomicUsize::new(0);
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let dir = root.join(format!(
        "{}-{}-{safe}",
        std::process::id(),
        LOADS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for (k, ll) in modules.iter().enumerate() {
        std::fs::write(dir.join(format!("m{k}.ll")), ll).unwrap();
    }
    let entries: Vec<String> = entries.iter().map(|e| format!("\"t_{e:x}\"")).collect();
    // The form that calls with the registers in host registers (llvm_body.rs).
    let bodies = modules.iter().any(|ll| ll.contains(" @tr_"));
    let json = format!(
        "{{\"name\": {}, \"modules\": {}, \"entries\": [{}], \"generic_of_native\": {}, \"bodies\": {bodies}}}\n",
        quoted(name),
        modules.len(),
        entries.join(", "),
        instead.is_some()
    );
    std::fs::write(dir.join("load.json"), json).unwrap();
    LOAD.set(Some(Load {
        dir,
        modules: modules.len(),
        compiled: false,
    }));
}

/// A page's name among <dir>/pages: 128 bits of its bytes.
fn page_name(page: &[u8]) -> String {
    let mut name = String::new();
    for seed in [0x51u8, 0xa7] {
        let mut h = DefaultHasher::new();
        h.write_u8(seed);
        h.write(page);
        name += &format!("{:016x}", h.finish());
    }
    name
}

/// The pages of `mem` that aren't all zeros, as JSON `[[index, "name"], ...]`, each written
/// to <root>/pages once.
fn pages(root: &Path, mem: &[u8]) -> String {
    static TMP: AtomicUsize = AtomicUsize::new(0);
    assert_eq!(mem.len() % PAGE, 0);
    let dir = root.join("pages");
    std::fs::create_dir_all(&dir).unwrap();
    let zero = [0u8; PAGE];
    let mut list = Vec::new();
    for (k, page) in mem.chunks(PAGE).enumerate() {
        if page == zero {
            continue;
        }
        let name = page_name(page);
        let path = dir.join(&name);
        if !path.exists() {
            // Whole or absent to every reader: a file of this process's own, then a rename.
            let tmp = dir.join(format!(
                ".tmp-{}-{}",
                std::process::id(),
                TMP.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&tmp, page).unwrap();
            std::fs::rename(&tmp, &path).unwrap();
        }
        list.push(format!("[{k}, \"{name}\"]"));
    }
    format!("[{}]", list.join(", "))
}

/// Whether the guest's allocation holds anything but zeros outside `mem` (the Context's
/// `bytes`, at its start: all a record holds). Natively the allocation covers every 32-bit
/// address, and some tests put inputs at the top of it, for pointers that wrap, or before a
/// guard page above `bytes`. A wasm guest is its `bytes` and what the build reserves after
/// them: such a run has nothing to read there, so the driver leaves it out and counts it.
/// Only the pages the kernel has in memory are read (mincore): reading 4 GiB for each run
/// would take hours. Asked once a run, after it: what a test's `prep` wrote is still there,
/// and it stays for the later runs of the load.
#[cfg(target_os = "linux")]
fn beyond(mem: (*const u8, usize)) -> bool {
    use std::ffi::{c_int, c_ulong, c_void};
    #[repr(C)]
    struct IoVec {
        base: *mut c_void,
        len: usize,
    }
    unsafe extern "C" {
        fn mincore(addr: *mut c_void, length: usize, vec: *mut u8) -> c_int;
        fn getpid() -> c_int;
        fn process_vm_readv(
            pid: c_int,
            local: *const IoVec,
            locals: c_ulong,
            remote: *const IoVec,
            remotes: c_ulong,
            flags: c_ulong,
        ) -> isize;
    }
    thread_local! {
        static RESIDENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    let (base, len) = mem;
    let (from, to) = (base as usize + len, base as usize + (1 << 32));
    // malloc's block needn't start on a page: the bytes up to the first whole page are read.
    let first = from.next_multiple_of(PAGE);
    let last = to / PAGE * PAGE;
    // `a..b`, inside one page of the allocation (Memory::leak_new: 4 GiB and a tail). Read by
    // the kernel into a copy: a page a test has taken access from (a guard page, which may
    // still be in memory) fails the call where a plain read would end the process, and has
    // nothing the guest could read.
    let zeros = |a: usize, b: usize| {
        let mut copy = [0u8; PAGE];
        let local = IoVec {
            base: copy.as_mut_ptr().cast(),
            len: b - a,
        };
        let remote = IoVec {
            base: a as *mut c_void,
            len: b - a,
        };
        // Safety: `local` is `copy`, `b - a` bytes at most a page; the kernel checks `remote`.
        let n = unsafe { process_vm_readv(getpid(), &local, 1, &remote, 1, 0) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            assert_eq!(e.raw_os_error(), Some(14), "process_vm_readv: {e}");
            return true;
        }
        assert_eq!(n as usize, b - a, "process_vm_readv: a short read");
        copy[..b - a].iter().all(|x| *x == 0)
    };
    if !zeros(from, first) || !zeros(last, to) {
        return true;
    }
    RESIDENT.with_borrow_mut(|v| {
        v.resize((last - first) / PAGE, 0);
        // Safety: a mapped range of whole pages, and a byte of `v` for each.
        let rc = unsafe { mincore(first as *mut c_void, last - first, v.as_mut_ptr()) };
        assert_eq!(rc, 0, "mincore: {}", std::io::Error::last_os_error());
        let mut at = 0;
        while let Some(k) = v[at..].iter().position(|x| x & 1 != 0) {
            let page = first + (at + k) * PAGE;
            if !zeros(page, page + PAGE) {
                return true;
            }
            at += k + 1;
        }
        false
    })
}
#[cfg(not(target_os = "linux"))]
fn beyond(_: (*const u8, usize)) -> bool {
    false
}

/// The divide-error handler of the test's thread (tests_tcexec.rs DivMode), as the runner's
/// `tcx_div` takes it: [mode, the address an unwind goes on at].
fn div() -> String {
    use crate::tests_tcexec::DivMode;
    match crate::tests_tcexec::div_mode() {
        DivMode::Default => "[0, 0]".to_string(),
        DivMode::Resume => "[1, 0]".to_string(),
        DivMode::Push => "[2, 0]".to_string(),
        DivMode::Unwind(to) => format!("[3, {to}]"),
        // The handler swaps the program's functions or runs a custom native hook.
        DivMode::Rebind | DivMode::Custom(_) => "null".to_string(),
    }
}

/// `Out` as the runner's `out` writes it (tcexec-wasm state.rs).
fn bytes(o: &Out) -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(&o.ret.to_le_bytes());
    for r in o.regs {
        w.extend_from_slice(&r.to_le_bytes());
    }
    for s in o.sregs {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w.extend_from_slice(&o.flags.to_le_bytes());
    w.extend_from_slice(&(o.fpu.0 as u32).to_le_bytes());
    for st in o.fpu.1 {
        w.extend_from_slice(&st.to_le_bytes());
    }
    w.extend_from_slice(&o.fpu.2.to_le_bytes());
    w.extend_from_slice(&o.fpu.3.to_le_bytes());
    for x in o.xmm {
        w.extend_from_slice(&x.to_le_bytes());
    }
    for m in o.mmx {
        w.extend_from_slice(&m.to_le_bytes());
    }
    w.extend_from_slice(&o.mem);
    w
}

/// A run of `check_target` being recorded (nothing, without TCEXEC_DUMP or for a load that
/// has no wasm form): `begin` before the compiled function runs, `end` or `trap` after the
/// interpreter's run of the same start.
pub(crate) struct Case(Option<(PathBuf, String, (*const u8, usize))>);

/// Before the compiled run: the case (`f`, run `k`, the function `t_<at>` entered at `e`),
/// the state it starts from (`first`: `start`'s), the stubs' values `m` has for it, and the
/// loop heads its safepoints are watched at (`heads`: none unless it is a `Fun::barrier` run).
pub(crate) fn begin(
    ctx: &Context,
    m: &Loaded,
    f: &Fun,
    k: usize,
    (at, e): (u32, u32),
    first: &Out,
    heads: &std::collections::BTreeSet<u32>,
    frames: bool,
) -> Case {
    let Some(root) = root() else {
        return Case(None);
    };
    let dir = LOAD.with_borrow_mut(|l| {
        let l = l.as_mut()?;
        if !l.compiled {
            for k in 0..l.modules {
                let ll = std::fs::read_to_string(l.dir.join(format!("m{k}.ll"))).unwrap();
                let obj = l.dir.join(format!("m{k}.o"));
                match crate::tests_tcgeneric::wasm_object(&ll, &obj) {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(e) => panic!("{}: {e}", f.name),
                }
            }
            l.compiled = true;
        }
        Some(l.dir.clone())
    });
    let Some(dir) = dir else {
        return Case(None);
    };
    // The runner's `out` is this file's `bytes` of the tests' `out`, or its ends mean nothing.
    assert_eq!(state::out(ctx, 0), bytes(first), "{}: state.rs out", f.name);
    let mem = (ctx.memory.bytes.as_ptr(), ctx.memory.bytes.len());
    let sites: Vec<String> = (f.site.iter())
        .flat_map(|(c, _)| c.iter().map(|(at, _)| at.to_string()))
        .collect();
    let opt = |v: Option<String>| v.unwrap_or("null".to_string());
    let (parallel, limit) = unsafe { (*m.parallel, *m.limit) };
    // The interpreter's (runtime fpu_pc.rs PC_FORCE), which the runner's runtime is set to.
    let pc_force = runtime::x87_pc_force();
    let requests = unsafe { *m.requests };
    let heads: Vec<String> = heads.iter().map(u32::to_string).collect();
    let (tsc_calls, tsc_last) = runtime::tsc_state();
    let head = format!(
        "{{\"f\": {}, \"k\": {k}, \"sym\": \"t_{at:x}\", \"e\": {e}, \"leaves\": {}, \"frames\": {frames}, \"sites\": [{}], \
         \"spin\": {}, \"count\": {}, \"parallel\": {parallel}, \"pc_force\": {pc_force}, \
         \"limit\": {limit}, \"tsc\": [{tsc_calls}, \"{tsc_last}\"], \"div\": {}, \"s0\": {}, \"pages\": {}, \"first\": {}, \
         \"requests\": {requests}, \"heads\": [{}]",
        quoted(&f.name),
        f.leaves,
        sites.join(", "),
        opt(f.spin.map(|(_, n)| n.to_string())),
        opt(f.count.map(|h| h.to_string())),
        div(),
        hex(&state::save(ctx)),
        pages(root, &ctx.memory.bytes[..]),
        hex(&bytes(first)),
        heads.join(", "),
    );
    Case(Some((dir, head, mem)))
}

impl Case {
    /// The compiled run left with `x` (runtime exit_kind.rs `pack`'s form); `c`: its end, after the interpreter
    /// carried on where the test has it do so, the interpreter having stepped `called`
    /// instructions for it (its callees); `i`: the interpreter's end from the same start, which
    /// a wasm run must reach too, in the flags of `mask`, any NaN for a NaN where the test takes
    /// one (`c.plain_fp`, in memory `stored`); `steps`: the instructions the interpreter
    /// stepped for `i`.
    pub(crate) fn end(
        self,
        x: u64,
        called: u64,
        (c, i): (&Out, &Out),
        mask: u32,
        cc_mask: u16,
        (stored, steps): (u8, u64),
    ) {
        let Some((dir, head, mem)) = self.0 else {
            return;
        };
        let (kind, pc) = runtime::exit_kind::unpack(x);
        let fp_slots: Vec<String> = i
            .fp_stores
            .iter()
            .filter(|&&(_, w)| stored & w != 0)
            .map(|&(off, w)| format!("[{off},{w}]"))
            .collect();
        let line = format!(
            "{head}, \"x\": [{kind}, {pc}], \"called\": {called}, \"c\": {}, \"i\": {}, \"mask\": {mask}, \"cc_mask\": {cc_mask}, \"nan\": [{}, {stored}], \"fp\": [{}], \"steps\": {steps}, \"beyond\": {}}}\n",
            hex(&bytes(c)),
            hex(&bytes(i)),
            c.plain_fp,
            fp_slots.join(","),
            beyond(mem),
        );
        append(&dir.join("cases.jsonl"), &line);
    }

    /// The compiled run panicked (a trap: `text`, and the failure the runtime reported), as
    /// the interpreter did; `c` and `i`: their states there.
    pub(crate) fn trap(
        self,
        (text, failure): &(String, Option<(&'static str, u32)>),
        c: &Out,
        i: &Out,
        mask: u32,
    ) {
        let Some((dir, head, mem)) = self.0 else {
            return;
        };
        let failure = match failure {
            Some((kind, at)) => format!("[{}, {at}]", quoted(kind)),
            None => "null".to_string(),
        };
        let fp_slots: Vec<String> = i
            .fp_stores
            .iter()
            .filter(|&&(_, w)| c.plain_fp & w != 0)
            .map(|&(off, w)| format!("[{off},{w}]"))
            .collect();
        let line = format!(
            "{head}, \"trap\": {}, \"failure\": {failure}, \"c\": {}, \"i\": {}, \"mask\": {mask}, \"nan\": [{}, {}], \"fp\": [{}], \"beyond\": {}}}\n",
            quoted(text),
            hex(&bytes(c)),
            hex(&bytes(i)),
            c.plain_fp,
            c.plain_fp,
            fp_slots.join(","),
            beyond(mem),
        );
        append(&dir.join("cases.jsonl"), &line);
    }

    /// A `Fun::barrier` run: `want`, the interpreter's memory windows and esp each time it
    /// reached a loop head (tests_tcexec_fns.rs `Watch`), which the compiled run's safepoints
    /// had in the same order. Written as [esp, the windows as the tests compare them there
    /// (state.rs `at_safepoint`)] for each.
    pub(crate) fn safepoints(&mut self, want: &[(Vec<u8>, u32)]) {
        let Some((_, head, _)) = &mut self.0 else {
            return;
        };
        let list: Vec<String> = want
            .iter()
            .map(|(mem, top)| format!("[{top}, \"{:016x}\"]", state::at_safepoint(mem, *top)))
            .collect();
        *head += &format!(", \"safe\": [{}]", list.join(", "));
    }
}

/// Bytes above the recorded memory are found wherever they are, and a page a test has taken
/// access from is passed over, not read (a plain read of it ends the process).
#[cfg(target_os = "linux")]
#[test]
fn beyond_finds_bytes_above_the_record_and_reads_no_guard_page() {
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    }
    let mut memory = runtime::Memory::leak_new(1 << 20);
    let mem = (memory.base_ptr().cast_const(), memory.bytes.len());
    assert!(!beyond(mem));
    // Inside the record: not beyond it.
    memory.write::<u8>(0xf_fff0, 7);
    assert!(!beyond(mem));
    for at in [0x10_0000u32, 0x20_0123, 0x7fff_f000, u32::MAX - 9, u32::MAX] {
        memory.write::<u8>(at, 7);
        assert!(beyond(mem), "{at:#x}");
        // The page stays in memory, all zeros again.
        memory.write::<u8>(at, 0);
        assert!(!beyond(mem), "{at:#x} cleared");
    }
    // A whole page above the record that holds a byte, then is a guard page.
    let page = (mem.0 as usize + 0x30_0000).next_multiple_of(PAGE);
    let at = (page - mem.0 as usize) as u32 + 5;
    memory.write::<u8>(at, 7);
    assert!(beyond(mem));
    assert_eq!(unsafe { mprotect(page as *mut c_void, PAGE, 0) }, 0);
    assert!(!beyond(mem));
    assert_eq!(unsafe { mprotect(page as *mut c_void, PAGE, 3) }, 0);
    assert!(beyond(mem));
}

/// What a safepoint is written as takes in every byte of the data window and the stack's from
/// the interpreter's esp up, and nothing below it (tests_tcexec_fns.rs `watch_apart`'s rule).
#[test]
fn a_safepoint_is_its_data_window_and_the_stack_from_esp_up() {
    let memory = runtime::Memory::leak_new(1 << 20);
    let mut ctx = Context::new(
        runtime::CPU::default(),
        0,
        0,
        memory,
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let top = STACK - 0x40;
    let plain = state::at_safepoint(&state::windows(&ctx), top);
    let mut with = |at: u32| {
        ctx.memory.write::<u8>(at, 7);
        let h = state::at_safepoint(&state::windows(&ctx), top);
        ctx.memory.write::<u8>(at, 0);
        h
    };
    for at in [DATA, DATA + 1, POKED, POKED + 3, top, top + 1, STACK + 3] {
        assert_ne!(with(at), plain, "{at:#x}");
    }
    // Below esp, and outside the windows.
    for at in [STACK_LO, top - 1, DATA - 1, DATA + DATA_LEN, STACK + 4] {
        assert_eq!(with(at), plain, "{at:#x}");
    }
    // The same bytes with esp lower: the bytes between count.
    ctx.memory.write::<u8>(top - 1, 7);
    let windows = state::windows(&ctx);
    assert_eq!(state::at_safepoint(&windows, top), plain);
    assert_ne!(state::at_safepoint(&windows, top - 1), plain);
    // A byte between STACK_LO and top-1, which only the lower esp takes in.
    ctx.memory.write::<u8>(top - 2, 7);
    let windows = state::windows(&ctx);
    assert_ne!(
        state::at_safepoint(&windows, top - 1),
        state::at_safepoint(&windows, STACK_LO)
    );
}
