//! Programs made of several translated modules: an exe plus the DLLs it loads, each translated
//! separately by tc --layout into its own crate (see runtime::ModuleData).
//!
//! All module images are placed in memory at start (their layout bases never overlap), and
//! all their translated code is reachable through one merged block/function table. Loading a
//! module (implicitly as an import, or through LoadLibrary) runs its DllMain once, after the
//! DllMains of the modules it imports.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::Mutex;

use runtime::{CPU, CodeMap, Cont, ContFn, Context, Mappings, Memory, ModuleData, Regs};

use crate::kernel32;

// The module table is in the core (modules.rs), where DLLs look modules up; these are its old
// paths.
#[cfg(any(test, feature = "test-util"))]
pub use crate::modules::set_modules_for_tests;
use crate::modules::{InitState, MODULES, Module, base_name, stem};

pub mod hooks;
pub use crate::modules::{bases, find_by_base, find_by_name, is_loaded, module_of};

/// GetModuleHandle of a translated module: its handle once it is loaded, after any load another
/// thread is running has finished (Wine: dlls/ntdll/loader.c LdrGetDllHandleEx takes the loader
/// lock). On the thread loading it (its DllMain, or one of its imports') it counts as loaded.
/// provenance: wine-informed dlls/ntdll/loader.c LdrGetDllHandleEx
pub fn loaded_handle(ctx: &Context, data: &'static ModuleData) -> Option<u32> {
    let _lock = LoaderLock::take(ctx.thread_id);
    is_loaded(data).then_some(data.base)
}

/// Why a translated module didn't load, as Wine's loader says it (dlls/ntdll/loader.c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// Its image, or one of its imports', couldn't be read (STATUS_DLL_NOT_FOUND).
    NotFound,
    /// Its DllMain, or one of its imports', returned FALSE (STATUS_DLL_INIT_FAILED).
    InitFailed,
}

impl LoadError {
    /// The NTSTATUS: what a process whose static imports failed ends with.
    pub fn status(self) -> u32 {
        match self {
            LoadError::NotFound => 0xc000_0135,
            LoadError::InitFailed => 0xc000_0142,
        }
    }

    /// The Win32 error LoadLibrary sets for it (Wine: dlls/ntdll/error.c maps the status:
    /// ERROR_MOD_NOT_FOUND, ERROR_DLL_INIT_FAILED).
    // provenance: wine-data dlls/ntdll/error.c (the two status-to-error entries)
    pub fn win32_error(self) -> u32 {
        match self {
            LoadError::NotFound => 126,
            LoadError::InitFailed => 1114,
        }
    }
}

/// LoadLibrary of a translated module: make sure it and its imports are initialized.
/// None if the program has no such module; otherwise its HMODULE, or why it didn't load.
pub fn load(ctx: &mut Context, name: &str) -> Option<Result<u32, LoadError>> {
    let data = find_by_name(name)?;
    Some(ensure_init(ctx, data, false).map(|()| data.base))
}

/// A module that didn't load: logged, and reported (natively a THESEUS_LOAD_FAILURE line, on
/// the web the page's console and telemetry). The load itself fails (the caller's error).
/// Once per module and reason: a program retrying a missing DLL every frame (WC2R) would
/// otherwise report it every frame.
fn report_failure(data: &'static ModuleData, why: &str) {
    static SEEN: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.iter().any(|(m, w)| *m == data.name && w == why) {
            log::debug!("{}: not loaded: {why} (again)", data.name);
            return;
        }
        seen.push((data.name, why.to_string()));
    }
    log::error!("{}: not loaded: {why}", data.name);
    host::report(
        "load_failure",
        &format!(
            "{{\"kind\":\"load-failure\",\"module\":{:?},\"why\":{:?}}}",
            data.name, why
        ),
    );
}

/// Where a module's image is read from when it isn't in the program's binary (runtime
/// split_image): on the web the page's file /theseus-split/<stem>.img (build-wasm.sh, listed
/// with the program's files, so it's kept for offline play); natively THESEUS_SPLIT_DIR/<stem>.img.
fn split_image_path(name: &str) -> String {
    let file = format!("{}.img", stem(name));
    if cfg!(target_family = "wasm") {
        return format!("/theseus-split/{file}");
    }
    let dir = host::env_var("THESEUS_SPLIT_DIR").unwrap_or_else(|| ".".to_string());
    format!("{dir}/{file}")
}

/// Place the image of a module whose init left it out (runtime split_image), once, before its
/// code runs: false (with the failure logged and reported) if it can't be read.
fn place_image(ctx: &mut Context, data: &'static ModuleData) -> bool {
    if !runtime::split_image_pending(data.base) {
        return true;
    }
    let path = split_image_path(data.name);
    let begin = host::host().time_ns();
    let placed = host::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            runtime::place_split_image(&mut ctx.memory, data.base, &bytes).map(|()| bytes.len())
        });
    match placed {
        Ok(len) => {
            log::info!(
                "{}: image placed from {path} ({len} bytes, {:.0} ms)",
                data.name,
                host::host().time_ns().saturating_sub(begin) as f64 / 1e6
            );
            // Its code sections, now that its headers are there (at startup they weren't:
            // register_modules skipped it).
            crate::interp::register_modules(&ctx.memory, &[data]);
            true
        }
        Err(err) => {
            report_failure(data, &format!("its image ({path}) can't be read: {err}"));
            false
        }
    }
}

/// The loader lock (Wine: dlls/ntdll/loader.c loader_section, a recursive critical section
/// LdrLoadDll holds through load_dll and process_attach): the thread holding it and how many
/// times. One for the whole process, not one per module: with per-module states, two threads
/// whose DllMains load each other's DLL waited for each other for good (issue 0725).
/// provenance: wine-informed dlls/ntdll/loader.c loader_section LdrLoadDll
static LOADER: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// Holding the loader lock; dropping it lets go once.
struct LoaderLock {
    _audit: crate::gil::lock_audit::Guard,
}

impl LoaderLock {
    /// Take the loader lock (again, on the thread holding it): DllMain runs guest code with the
    /// winapi lock let go, and another thread's load waits here until it has returned.
    fn take(me: u32) -> LoaderLock {
        let mut logged = false;
        crate::gil::wait_until(
            None,
            || {
                let mut l = LOADER.lock().unwrap_or_else(|e| e.into_inner());
                match *l {
                    None => *l = Some((me, 1)),
                    Some((t, n)) if t == me => *l = Some((t, n.saturating_add(1))),
                    Some((t, _)) => {
                        if !logged {
                            log::info!("loader lock: thread {me} waits for thread {t}");
                            logged = true;
                        }
                        return None;
                    }
                }
                Some(())
            },
            // Rechecked now and then too (a thread outside the turns doesn't signal).
            || Some(20),
        );
        LoaderLock {
            _audit: crate::gil::lock_audit::push_loader("program::LOADER"),
        }
    }
}

impl Drop for LoaderLock {
    fn drop(&mut self) {
        let mut l = LOADER.lock().unwrap_or_else(|e| e.into_inner());
        *l = match *l {
            Some((t, n)) if n > 1 => Some((t, n.saturating_sub(1))),
            _ => None,
        };
        drop(l);
        crate::gil::signal();
    }
}

/// Load `data` and what it imports: their images (map_closure), then their DllMains, imports
/// first (attach), under the loader lock. `at_start`: it loads with the process (an import of
/// the exe, or of one of those), where Windows passes DllMain a non-null lpvReserved; null for
/// LoadLibrary and what that brings in. Storm (StarCraft) tells the two apart: loaded
/// dynamically, it sets up a different MPQ crypt table, and then finds no file in any archive.
///
/// Another thread's load waits until this one's DllMains have returned (threads/dllrace); the
/// thread loading may load more (a DllMain loading a DLL, imports that cycle): the lock is
/// recursive, and a module being attached on it counts as there.
///
/// When the load fails, the modules it attached are detached again, last first (Wine: LdrLoadDll
/// on a failed process_attach, LdrUnloadDll: DLL_PROCESS_DETACH for what the load brought in).
/// provenance: wine-informed dlls/ntdll/loader.c LdrLoadDll LdrUnloadDll
fn ensure_init(
    ctx: &mut Context,
    data: &'static ModuleData,
    at_start: bool,
) -> Result<(), LoadError> {
    ensure_init_unwinding(ctx, data, at_start, true)
}

/// ensure_init; `unwind`: on a failure, detach what the load attached (not at startup, where
/// the process ends without DLL_PROCESS_DETACH: Wine loader_init terminates it).
fn ensure_init_unwinding(
    ctx: &mut Context,
    data: &'static ModuleData,
    at_start: bool,
    unwind: bool,
) -> Result<(), LoadError> {
    let _lock = LoaderLock::take(ctx.thread_id);
    let mut attached = Vec::new();
    let r = attach(ctx, data, at_start, &mut attached);
    if r.is_err() && unwind {
        for &(m, reserved) in attached.iter().rev() {
            if m.is_dll && m.entry != 0 {
                log::info!(
                    "{}: DllMain(PROCESS_DETACH): the load it was part of failed",
                    m.name
                );
                ctx.call_guest(Cont(Context::enter_func, m.entry), &[m.base, 0, reserved]);
            }
            set_state(m, InitState::NotLoaded);
        }
    }
    r
}

/// Set a module's state (a module the list lacks: nothing).
fn set_state(data: &'static ModuleData, state: InitState) {
    let mut mods = MODULES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)) {
        m.state = state;
    }
}

/// ensure_init's work, under the loader lock: `attached` gets each module whose DllMain this
/// load ran (with its lpvReserved).
fn attach(
    ctx: &mut Context,
    data: &'static ModuleData,
    at_start: bool,
    attached: &mut Vec<(&'static ModuleData, u32)>,
) -> Result<(), LoadError> {
    let me = ctx.thread_id;
    {
        // A poisoned lock: a panic elsewhere held it; the list itself is still whole.
        let mods = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = mods.iter().find(|m| std::ptr::eq(m.data, data)) else {
            return Ok(());
        };
        if m.state != InitState::NotLoaded {
            return Ok(());
        }
    }
    // First the images of it and everything it imports, then the DllMains: Windows maps a
    // DLL's whole import closure before any of them is attached (Wine: dlls/ntdll/loader.c
    // load_dll/import_dll build the closure, then process_attach walks it). An image that
    // can't be read fails the load before any DllMain ran (STATUS_DLL_NOT_FOUND).
    // provenance: wine-informed dlls/ntdll/loader.c import_dll process_attach
    map_closure(ctx, data)?;
    {
        let mut mods = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)) else {
            return Ok(());
        };
        if m.state != InitState::NotLoaded {
            return Ok(());
        }
        m.state = InitState::Initializing(me);
    }
    // Not loaded after all: a later LoadLibrary tries again.
    let fail = |e: LoadError| {
        set_state(data, InitState::NotLoaded);
        Err(e)
    };
    // Its imports attach first, in order; one that fails fails this load too (Wine:
    // process_attach, walk_node_dependencies), with no DllMain of this one run.
    // provenance: wine-informed dlls/ntdll/loader.c process_attach walk_node_dependencies
    for dep in data.imports {
        if let Some(d) = find_by_name(dep) {
            if let Err(e) = attach(ctx, d, at_start, attached) {
                report_failure(data, &format!("its import {dep} didn't load ({e:?})"));
                return fail(e);
            }
        }
    }
    // On the web its code may be a wasm module of its own: loaded now, in this thread (others
    // load it when they first call into it: split_code). THESEUS_SPLIT_EAGER=0 leaves that to
    // split_code here too (to test it).
    if let Some(i) = host::code_module_index(&stem(data.name)) {
        if host::env_var("THESEUS_SPLIT_EAGER").as_deref() != Some("0") {
            host::load_code_module(i);
        }
    }
    if data.is_dll && data.entry != 0 {
        log::info!("{}: DllMain(PROCESS_ATTACH)", data.name);
        // No lock is held here: DllMain runs guest code that calls back into the API.
        // Any non-null value will do for lpvReserved (Windows passes a CONTEXT pointer).
        let reserved = if at_start { 1 } else { 0 };
        let ok = ctx.call_guest(
            Cont(Context::enter_func, data.entry),
            &[data.base, 1, reserved],
        );
        if ok == 0 {
            // The load fails, and the DLL gets DLL_PROCESS_DETACH (Wine: process_attach,
            // MODULE_InitDLL: STATUS_DLL_INIT_FAILED).
            // provenance: wine-informed dlls/ntdll/loader.c process_attach MODULE_InitDLL
            log::info!(
                "{}: DllMain(PROCESS_DETACH) after a failed attach",
                data.name
            );
            ctx.call_guest(
                Cont(Context::enter_func, data.entry),
                &[data.base, 0, reserved],
            );
            report_failure(data, "DllMain(PROCESS_ATTACH) returned FALSE");
            return fail(LoadError::InitFailed);
        }
    }
    set_state(data, InitState::Ready);
    attached.push((data, if at_start { 1 } else { 0 }));
    Ok(())
}

/// The exe's imports, before it runs: the images of their whole closure first, then their
/// DllMains in order, as Windows loads a process's static imports (Wine: dlls/ntdll/loader.c
/// loader_init: fixup_imports maps them all, then process_attach). Its caller ends the process
/// on a failure (loader_init: NtTerminateProcess with the status).
/// provenance: wine-informed dlls/ntdll/loader.c loader_init fixup_imports process_attach
fn load_exe_imports(ctx: &mut Context, exe: &'static ModuleData) -> Result<(), LoadError> {
    let _lock = LoaderLock::take(ctx.thread_id);
    let deps: Vec<&'static ModuleData> = exe
        .imports
        .iter()
        .filter_map(|dep| {
            let d = find_by_name(dep);
            if d.is_none() {
                log::warn!(
                    "{}: imported module {dep} is not part of the program",
                    exe.name
                );
            }
            d
        })
        .collect();
    for &d in &deps {
        map_closure(ctx, d)?;
    }
    for &d in &deps {
        ensure_init_unwinding(ctx, d, true, false)?;
    }
    Ok(())
}

/// Place the images of `data` and of what it imports, transitively, that the program's binary
/// left out (place_image; a placed image stays placed). Modules already loaded, or being
/// loaded, have theirs.
fn map_closure(ctx: &mut Context, data: &'static ModuleData) -> Result<(), LoadError> {
    let mut seen: Vec<&'static ModuleData> = Vec::new();
    let mut todo = vec![data];
    while let Some(d) = todo.pop() {
        if seen.iter().any(|s| std::ptr::eq(*s, d)) {
            continue;
        }
        seen.push(d);
        if !place_image(ctx, d) {
            if !std::ptr::eq(d, data) {
                report_failure(data, &format!("its import {} can't be mapped", d.name));
            }
            return Err(LoadError::NotFound);
        }
        for dep in d.imports {
            match find_by_name(dep) {
                Some(i) => todo.push(i),
                None => log::warn!(
                    "{}: imported module {dep} is not part of the program",
                    d.name
                ),
            }
        }
    }
    Ok(())
}

/// The modules whose translated code is split out of the program's (host::code_module_index):
/// their address ranges and split indexes.
static SPLIT: std::sync::OnceLock<Vec<(u32, u32, usize)>> = std::sync::OnceLock::new();

/// runtime's code hook (set_code_hook): a thread is about to enter code at `addr` in a split
/// module's range, which it may not have loaded yet.
fn split_code(addr: u32) {
    let Some(&(_, _, i)) = SPLIT
        .get()
        .and_then(|s| s.iter().find(|&&(lo, hi, _)| (lo..hi).contains(&addr)))
    else {
        return;
    };
    host::load_code_module(i);
}

/// The name a module's split code goes by (web/wasm_split.py), if it can have any: only DLLs
/// are split out, so an exe has none. The Deus Ex demo's DeusEx.exe and DeusEx.dll have the
/// same stem: the exe's range was registered as the DLL's split module.
fn split_stem(name: &str) -> Option<String> {
    (!base_name(name).ends_with(".exe")).then(|| stem(name))
}

/// Register the split modules' ranges with the runtime (none natively).
fn hook_split_code(all: &[&'static ModuleData]) {
    let split: Vec<(u32, u32, usize)> = all
        .iter()
        .filter_map(|m| {
            host::code_module_index(&split_stem(m.name)?).map(|i| (m.base, m.base + m.size, i))
        })
        .collect();
    let (Some(lo), Some(hi)) = (
        split.iter().map(|s| s.0).min(),
        split.iter().map(|s| s.1).max(),
    ) else {
        return;
    };
    let _ = SPLIT.set(split);
    runtime::set_code_hook(lo, hi, split_code);
}

/// GetProcAddress on a translated module; `name` is an export name or "ordinalN".
pub fn get_proc_address(base: u32, name: &str) -> Option<u32> {
    let data = find_by_base(base)?;
    if let Some(n) = name
        .strip_prefix("ordinal")
        .and_then(|n| n.parse::<u32>().ok())
    {
        return data.ordinals.iter().find(|(o, _)| *o == n).map(|(_, a)| *a);
    }
    data.exports
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, a)| *a)
}

/// How many translated calls may nest as host calls (see Context::depth): THESEUS_MAX_DEPTH,
/// else on the web what a worker's stack holds of the program's largest frame (`web_depth_limit`;
/// the modules' inits have noted their frames by now), else (natively) effectively none.
pub fn max_call_depth() -> u32 {
    if let Some(n) = host::env_var("THESEUS_MAX_DEPTH").and_then(|v| v.parse().ok()) {
        return n;
    }
    if cfg!(target_family = "wasm") {
        web_depth_limit(runtime::interrupt::frame())
    } else {
        u32::MAX
    }
}

/// What a Safari worker's stack holds of wasm locals, less the third kept for what runs under
/// and on top of the program's nested calls (the worker's own frames, the trampoline, winapi
/// and the calls it makes into the page).
///
/// Measured, Safari 27 on an M2 (2026-12-23, issue 3001): a function that calls itself nests
/// 1343 deep with no locals, 275 with 64, 169 with 128, 94 with 256, 55 with 441, 24 with 1024:
/// every declared local, whatever its type and whether it is live, has a 16-byte slot of its
/// own in the first tier's frame, about 24,500 slots in all. It is the smallest stack measured
/// (Safari's main thread: 12 times that; Chrome's worker: 2.6 times, live values only once
/// optimized).
const WEB_SLOTS: u32 = 16_000;
/// What a level of nesting costs on the web besides the callee's own locals and parameters:
/// the forwarder it is called through and the engine's own data per frame (about 18 slots
/// each, from the same measurement), with room for a refused call's wrapper.
const WEB_GLUE: u32 = 60;
/// The frame a web program is taken to have at least: its functions left in Rust mode are
/// measured only in the finished module (web/wasm_frames.py, which knows this number too).
pub(crate) const WEB_FRAME_MIN: u32 = 128;
/// The bound of a web program none of whose modules measured its frames (Rust mode): the
/// fixed one it has always had.
const WEB_UNMEASURED: u32 = 200;

/// The web's bound on nested translated calls for a program whose largest translated function
/// has `frame` locals and parameters (runtime::interrupt::frame; 0 when no module measured
/// any). Every direct call compares the depth with the bound and nothing else, so the frames
/// it allows must fit the stack; a refused call returns to the trampoline, which goes on from
/// there on an empty stack (Context::depth). Over 19 programs a bound of 30 cost at most 0.1%
/// more instructions, and 20 cost one of them 2.6%.
pub(crate) fn web_depth_limit(frame: u32) -> u32 {
    if frame == 0 {
        return WEB_UNMEASURED;
    }
    // (Never under 2: 0 is the interrupt request, and at 1 no call at all would nest.)
    let level = frame.max(WEB_FRAME_MIN).saturating_add(WEB_GLUE);
    WEB_SLOTS.checked_div(level).unwrap_or(2).max(2)
}

/// Run a program: map every module, initialize the exe's imports,
/// then run the exe's entry point.
/// `builtins`: the program's system imports by address; `register` hands over the exports of the
/// builtin DLLs and sets what the program is (both generated by tc --emit-builtins).
pub fn run(
    exe: &'static ModuleData,
    dlls: &[&'static ModuleData],
    builtins: CodeMap<ContFn>,
    register: fn(),
) {
    host::init();
    runtime::set_tsc_source(|| host::host().time_ns());
    runtime::set_divide_error_hook(kernel32::seh_divide_error);
    runtime::set_illegal_instruction_hook(kernel32::seh_illegal_instruction);
    runtime::set_trap64_hook(kernel32::seh64_trap);
    hooks::install_all();
    crate::trace::init(&host::trace_spec());
    // THESEUS_LIFT=0: lifted replacements of hooked functions off, the translations run (A/B of
    // one build, natively or on the web).
    if host::env_var("THESEUS_LIFT").as_deref() == Some("0") {
        runtime::set_lift_enabled(false);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        // THESEUS_REPLAY_CAPTURE's entry hook, else hookbench's (replay.rs, hookbench.rs).
        #[cfg(target_os = "linux")]
        if !crate::replay::install() {
            crate::hookbench::install();
        }
        #[cfg(target_os = "linux")]
        crate::ucdiff::install_snap();
        // THESEUS_IRCOUNT=<path>: executed guest instructions by how they ran, written there
        // at exit (runtime ircount.rs; a TC_IR_COUNT build counts compiled code).
        if let Ok(path) = envvar::var("THESEUS_IRCOUNT") {
            runtime::ircount::init(&path);
        }
        // THESEUS_EXIT_AFTER=<seconds>: exit normally after that long (atexit handlers run, e.g.
        // the one writing a PGO profile, which a timeout's signal would skip).
        if let Some(secs) = envvar::var("THESEUS_EXIT_AFTER")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
        {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs_f64(secs));
                log::info!("THESEUS_EXIT_AFTER: exiting");
                std::process::exit(0);
            });
        }
        // THESEUS_EXIT_AFTER_FRAMES=<n>: exit normally once n frames have been presented (dump_frame
        // checks it), e.g. pe_smoke's Halo gate instead of running to its time cap.
        if let Some(n) = crate::user32::script::parse_exit_after_frames(
            envvar::var("THESEUS_EXIT_AFTER_FRAMES").ok().as_deref(),
        ) {
            crate::user32::script::EXIT_AFTER_FRAMES.store(n, std::sync::atomic::Ordering::Relaxed);
        }
        // THESEUS_STALL_SECS=<n>: when frames stop for n seconds, log each guest thread's last
        // winapi call (stall.rs, issue 2186).
        if let Some(secs) =
            crate::stall::parse_secs(envvar::var("THESEUS_STALL_SECS").ok().as_deref())
        {
            crate::stall::start(secs);
        }
    }

    // The guest memory: 1 GB, or what the program was built with (runtime GUEST_SIZE), or with
    // guest-dynamic what the page's initial memory leaves (runtime init_guest_size).
    crate::init_guest_size();
    let memory_size = runtime::guest_size();
    let mut memory = Memory::leak_new(memory_size);
    #[cfg(target_os = "linux")]
    crate::crash::guard_guest(&memory);
    crate::bot::set_memory(memory.as_ptr(), memory.bytes.len());
    host::note_guest_memory(memory.as_ptr(), memory.bytes.len());
    kernel32::init_state(exe.base, exe.resources.clone());

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    mappings.set_limit(memory_size);
    let all: Vec<&'static ModuleData> = std::iter::once(exe).chain(dlls.iter().copied()).collect();
    for m in &all {
        (m.init)(&mut regs, &mut memory, &mut mappings);
    }
    // Record module lock notes once every module's init has run; MODE must not have been
    // locked in yet (deferred until gil::install).
    crate::gil::note_translated_modules(all.len());
    // Failure reports and (coverage builds) coverage readout, now that every module registered.
    crate::crash::install();
    // The test bots (THESEUS_BOT): connect, and wait for the first step.
    crate::bot::init();

    // The code tables are the ones tc wrote. The builtins at reserved addresses
    // (return_from_x86, SEH and C++ EH handlers...) are reserved.rs's, as for load_bits.
    let blocks = CodeMap::join([builtins, crate::reserved::BLOCKS]);
    let funcs = CodeMap::join(all.iter().map(|m| m.funcs));

    *MODULES.lock().unwrap() = all
        .iter()
        .map(|&data| Module {
            data,
            state: InitState::NotLoaded,
        })
        .collect();

    register();
    hook_split_code(&all);
    let mut lock = kernel32::lock();
    *kernel32::mappings() = mappings;
    let mut ctx = Context::new(
        CPU::default(),
        lock.objects.add(kernel32::first_thread_object(1)).to_raw(),
        1,
        memory,
        blocks,
        funcs,
    );
    crate::crash::set_context(&ctx);
    // Register the first thread's per-thread attention word and termination hooks.
    // SAFETY: `ctx` stays pinned on this stack frame until `run` returns.
    let _attn = unsafe { runtime::interrupt::register_attention(ctx.thread_id, &ctx.attention) };
    runtime::interrupt::set_terminate_hook(|ctx| kernel32::is_terminated(ctx.thread_id));
    runtime::interrupt::set_on_terminated(|_| kernel32::stop_if_terminated());
    crate::stuck::start();
    runtime::interrupt::set_spin_hook(|| {
        crate::trace::note_spin();
        crate::gil::spin();
    });
    assert!(
        crate::gil::mode_unselected(),
        "gil::mode() was selected before gil::install()"
    );
    crate::gil::install();
    runtime::interrupt::set_max_depth(max_call_depth());
    // The page reports how much of the guest memory the program uses (telemetry).
    host::host().guest_top(&runtime::GUEST_TOP);
    if host::env_var("THESEUS_THUNKS").as_deref() == Some("0") {
        runtime::set_follow_thunks(false);
    }
    // Code the translation doesn't have runs in the interpreter (runtime feature interp): the
    // modules' code sections, executable allocations, and its configuration (interp.rs;
    // THESEUS_INTERP_HEAP=1 for code generated into heap memory, as StarCraft's Storm does).
    crate::interp::configure();
    #[cfg(not(target_family = "wasm"))]
    {
        #[cfg(target_os = "linux")]
        let ucdiff_active = crate::ucdiff::active();
        #[cfg(not(target_os = "linux"))]
        let ucdiff_active = false;
        if max_call_depth() < u32::MAX
            && !ucdiff_active
            && ctx.funcs.has_ir_bodies()
            && runtime::interp_api::interp_enabled()
        {
            log::info!(
                "THESEUS_MAX_DEPTH={}: routing native execution through checked interpreter path \
                 (build with TCIR_CHECKED_DEPTH=1 to run checked compiled code)",
                max_call_depth()
            );
            runtime::interp_api::set_force(vec![], vec![(0, u32::MAX)], None);
        }
    }
    // (A module whose image isn't placed yet registers when it is: program::place_image.)
    let placed: Vec<&'static ModuleData> = all
        .iter()
        .copied()
        .filter(|m| !runtime::split_image_pending(m.base))
        .collect();
    crate::interp::register_modules(&ctx.memory, &placed);
    // Storm's SCode programs in Rust (storm.rs), if the program has the known storm.dll.
    crate::storm::install(&ctx);
    // The StarCraft demo's view, moved by touch drags (starcraft.rs), if the exe is that one.
    crate::starcraft::install(&ctx);
    ctx.cpu.regs = regs;
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = X64.load(std::sync::atomic::Ordering::Relaxed);
    }
    lock.init_process(&mut ctx);
    drop(lock);
    kernel32::set_startup_dir();
    // A child's console, copied from its parent's (kernel32/console_inherit.rs).
    kernel32::seed_inherited_console(&mut ctx);
    #[cfg(feature = "x64")]
    crate::data_imports::bind(&mut ctx);
    {
        let bases: Vec<u32> = all.iter().map(|m| m.base).collect();
        kernel32::init_static_tls(&mut ctx, &bases);
        kernel32::run_tls_callbacks(&mut ctx, 1); // DLL_PROCESS_ATTACH
    }
    // THESEUS_UCDIFF: the per-function differential test instead of the program (ucdiff.rs).
    #[cfg(target_os = "linux")]
    if crate::ucdiff::active() {
        crate::ucdiff::run(&mut ctx);
    }
    // THESEUS_REPLAY: run a hot-path replay corpus instead of the program (replay.rs).
    #[cfg(target_os = "linux")]
    if crate::replay::active() {
        crate::replay::run_corpus(&mut ctx);
    }

    // The exe's own imports load before it runs, as the Windows loader would do; one that
    // doesn't ends the process with its status (load_exe_imports).
    if let Err(e) = load_exe_imports(&mut ctx, exe) {
        log::error!(
            "{}: its imports failed to load ({e:?}); the process ends",
            exe.name
        );
        crate::crash::report_exit(e.status());
        std::process::exit(e.status() as i32);
    }
    {
        let mut mods = MODULES.lock().unwrap();
        mods.iter_mut()
            .find(|m| std::ptr::eq(m.data, exe))
            .unwrap()
            .state = InitState::Ready;
    }
    let entry = Cont(Context::enter_func, exe.entry);
    #[cfg(not(target_family = "wasm"))]
    {
        if let Err(err) = host::stack::run_on_protected_stack(|| {
            let _stack_bounds = host::stack::active_stack_bounds()
                .map(|(lo, hi)| runtime::push_host_stack_bounds(lo, hi));
            ctx.call_guest(entry, &[]);
        }) {
            log::warn!(
                "protected host stack unavailable ({err}); routing through bounded interpreter"
            );
            runtime::interrupt::set_max_depth(runtime::interrupt::max_depth().min(200));
            runtime::interp_api::set_force(vec![], vec![(0, u32::MAX)], None);
            ctx.call_guest(entry, &[]);
        }
    }
    #[cfg(target_family = "wasm")]
    ctx.call_guest(entry, &[]);
}

/// The program's modules are 64-bit code (tc --emit-builtins puts the call in `register`;
/// such programs build winapi with the x64 feature).
#[cfg(feature = "x64")]
static X64: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "x64")]
pub fn set_x64() {
    X64.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
#[path = "program_tests_depth.rs"]
mod tests_depth;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::normalize;

    /// Only DLLs have split code: an exe whose stem is a split DLL's (DeusEx.exe beside
    /// DeusEx.dll) isn't registered as that DLL.
    #[test]
    fn split_stem_is_dlls_only() {
        assert_eq!(split_stem("DeusEx.exe"), None);
        assert_eq!(split_stem("C:\\Game\\System\\DEUSEX.EXE"), None);
        assert_eq!(split_stem("DeusEx.dll").as_deref(), Some("deusex"));
        assert_eq!(split_stem("System/Engine.dll").as_deref(), Some("engine"));
    }

    /// A DLL whose image isn't in the binary (runtime split_image): absent until it's loaded,
    /// placed by LoadLibrary from its file before anything else; without the file LoadLibrary
    /// fails and the module stays unloaded (and a later LoadLibrary tries again).
    #[test]
    fn split_image_placed_at_load() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::split_image_placed_at_load"),
            || {
                static SECTIONS: [(u32, u32); 2] = [(0xa000, 4), (0xb000, 2)];
                static DLL: ModuleData = ModuleData {
                    name: "Soft.dll",
                    path: "C:\\Soft.dll",
                    base: 0xa000,
                    size: 0x2000,
                    entry: 0,
                    is_dll: true,
                    exports: &[],
                    ordinals: &[],
                    imports: &[],
                    resources: 0..0,
                    funcs: runtime::CodeMap::EMPTY,
                    init: |_, _, _| runtime::split_image(0xa000, &SECTIONS),
                };
                let dir =
                    std::env::temp_dir().join(format!("theseus-split-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                unsafe { std::env::set_var("THESEUS_SPLIT_DIR", &dir) };
                let mut ctx = crate::test_util::context();
                let mut regs = runtime::Regs::default();
                let mut mappings = runtime::Mappings::default();
                (DLL.init)(&mut regs, &mut ctx.memory, &mut mappings);
                *MODULES.lock().unwrap() = vec![Module {
                    data: &DLL,
                    state: InitState::NotLoaded,
                }];
                assert!(runtime::split_image_pending(0xa000));
                assert_eq!(ctx.memory.read::<u32>(0xa000), 0);
                // No file: not loaded.
                assert_eq!(load(&mut ctx, "soft.dll"), Some(Err(LoadError::NotFound)));
                assert!(!is_loaded(&DLL));
                // A file of the wrong length: not loaded, nothing written.
                std::fs::write(dir.join("soft.img"), [1, 2, 3]).unwrap();
                assert_eq!(load(&mut ctx, "soft.dll"), Some(Err(LoadError::NotFound)));
                assert_eq!(ctx.memory.read::<u32>(0xa000), 0);
                // The image: placed, the module loaded.
                std::fs::write(dir.join("soft.img"), [1, 2, 3, 4, 5, 6]).unwrap();
                assert_eq!(load(&mut ctx, "soft.dll"), Some(Ok(0xa000)));
                assert!(is_loaded(&DLL));
                assert_eq!(ctx.memory.read::<u32>(0xa000), 0x0403_0201);
                assert_eq!(ctx.memory.read::<u16>(0xb000), 0x0605);
                assert!(!runtime::split_image_pending(0xa000));
                // Loaded again: not placed again (its .data may have changed since).
                ctx.memory.write::<u32>(0xa000, 7);
                assert_eq!(load(&mut ctx, "soft.dll"), Some(Ok(0xa000)));
                assert_eq!(ctx.memory.read::<u32>(0xa000), 7);
                let _ = std::fs::remove_dir_all(&dir);
            },
        );
    }

    #[test]
    fn failed_import_fails_the_load() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::failed_import_fails_the_load"),
            || {
                // Main.dll imports Dep.dll; Dep's image is split out, Main's too.
                static DEP_SECTIONS: [(u32, u32); 1] = [(0xc000, 4)];
                static MAIN_SECTIONS: [(u32, u32); 1] = [(0xa000, 2)];
                static DEP: ModuleData = ModuleData {
                    name: "Dep.dll",
                    path: "C:\\Dep.dll",
                    base: 0xc000,
                    size: 0x1000,
                    entry: 0,
                    is_dll: true,
                    exports: &[],
                    ordinals: &[],
                    imports: &[],
                    resources: 0..0,
                    funcs: runtime::CodeMap::EMPTY,
                    init: |_, _, _| runtime::split_image(0xc000, &DEP_SECTIONS),
                };
                static MAIN: ModuleData = ModuleData {
                    name: "Main.dll",
                    path: "C:\\Main.dll",
                    base: 0xa000,
                    size: 0x1000,
                    entry: 0,
                    is_dll: true,
                    exports: &[],
                    ordinals: &[],
                    imports: &["dep.dll"],
                    resources: 0..0,
                    funcs: runtime::CodeMap::EMPTY,
                    init: |_, _, _| runtime::split_image(0xa000, &MAIN_SECTIONS),
                };
                let dir =
                    std::env::temp_dir().join(format!("theseus-split-dep-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                unsafe { std::env::set_var("THESEUS_SPLIT_DIR", &dir) };
                let mut ctx = crate::test_util::context();
                let mut regs = runtime::Regs::default();
                let mut mappings = runtime::Mappings::default();
                (DEP.init)(&mut regs, &mut ctx.memory, &mut mappings);
                (MAIN.init)(&mut regs, &mut ctx.memory, &mut mappings);
                *MODULES.lock().unwrap() = vec![
                    Module {
                        data: &MAIN,
                        state: InitState::NotLoaded,
                    },
                    Module {
                        data: &DEP,
                        state: InitState::NotLoaded,
                    },
                ];
                // Main's own image missing: its import isn't touched (the image comes first).
                std::fs::write(dir.join("dep.img"), [1, 2, 3, 4]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), Some(Err(LoadError::NotFound)));
                assert!(!is_loaded(&MAIN));
                assert!(!is_loaded(&DEP));
                assert!(runtime::split_image_pending(0xc000));
                // Main's image there, Dep's missing: Main doesn't load either (it isn't left
                // Ready on top of an import that isn't there).
                std::fs::remove_file(dir.join("dep.img")).unwrap();
                std::fs::write(dir.join("main.img"), [5, 6]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), Some(Err(LoadError::NotFound)));
                assert!(!is_loaded(&MAIN));
                assert!(!is_loaded(&DEP));
                assert_eq!(ctx.memory.read::<u16>(0xa000), 0x0605);
                // Both there: both load; Main's image isn't placed twice.
                std::fs::write(dir.join("dep.img"), [1, 2, 3, 4]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), Some(Ok(0xa000)));
                assert!(is_loaded(&MAIN));
                assert!(is_loaded(&DEP));
                assert_eq!(ctx.memory.read::<u32>(0xc000), 0x0403_0201);
                let _ = std::fs::remove_dir_all(&dir);
            },
        );
    }

    /// A module of the tests below: at `base`, importing `imports`, its DllMain test_util's
    /// CALLBACK_3 (or none), its image split out (`split`: one 4-byte section at its base).
    macro_rules! test_module {
        ($name:literal, $base:literal, $imports:expr, $entry:expr, $split:expr) => {{
            static SECTIONS: [(u32, u32); 1] = [($base, 4)];
            static DATA: ModuleData = ModuleData {
                name: $name,
                path: $name,
                base: $base,
                size: 0x1000,
                entry: $entry,
                is_dll: true,
                exports: &[],
                ordinals: &[],
                imports: $imports,
                resources: 0..0,
                funcs: runtime::CodeMap::EMPTY,
                init: |_, _, _| {
                    if $split {
                        runtime::split_image($base, &SECTIONS)
                    }
                },
            };
            &DATA
        }};
    }

    /// The DllMain calls the tests' modules got: (module base, reason).
    fn record_dllmains(
        ctx: &mut Context,
        mods: &[&'static ModuleData],
        result: impl Fn(u32, u32) -> u32 + 'static,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<(u32, u32)>>> {
        let mut regs = runtime::Regs::default();
        let mut mappings = runtime::Mappings::default();
        for m in mods {
            (m.init)(&mut regs, &mut ctx.memory, &mut mappings);
        }
        *MODULES.lock().unwrap() = mods
            .iter()
            .map(|&data| Module {
                data,
                state: InitState::NotLoaded,
            })
            .collect();
        let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let c = calls.clone();
        crate::test_util::ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| {
                c.borrow_mut().push((args[0], args[1]));
                ctx.cpu.regs.eax = result(args[0], args[1]);
            }))
        });
        calls
    }

    #[test]
    fn closure_mapped_before_any_dllmain() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::closure_mapped_before_any_dllmain"),
            || {
                use crate::test_util::CALLBACK_3;
                // Main imports First and Second; Second's image is missing: First's DllMain
                // must not run (Windows maps the whole closure before attaching any of it).
                let first = test_module!("First.dll", 0xa000, &[], CALLBACK_3, false);
                let second = test_module!("Second.dll", 0xb000, &[], CALLBACK_3, true);
                let main = test_module!(
                    "Main.dll",
                    0xc000,
                    &["first.dll", "second.dll"],
                    CALLBACK_3,
                    false
                );
                let dir =
                    std::env::temp_dir().join(format!("theseus-split-map-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                unsafe { std::env::set_var("THESEUS_SPLIT_DIR", &dir) };
                let mut ctx = crate::test_util::context();
                let calls = record_dllmains(&mut ctx, &[main, first, second], |_, _| 1);
                assert_eq!(load(&mut ctx, "main.dll"), Some(Err(LoadError::NotFound)));
                assert_eq!(*calls.borrow(), vec![]);
                assert!(!is_loaded(first) && !is_loaded(second) && !is_loaded(main));
                // With Second's image: imports attach in order, then Main.
                std::fs::write(dir.join("second.img"), [1, 2, 3, 4]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), Some(Ok(0xc000)));
                assert_eq!(*calls.borrow(), vec![(0xa000, 1), (0xb000, 1), (0xc000, 1)]);
                let _ = std::fs::remove_dir_all(&dir);
            },
        );
    }

    #[test]
    fn dllmain_false_fails_the_load() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::dllmain_false_fails_the_load"),
            || {
                use crate::test_util::CALLBACK_3;
                // Dep's DllMain says FALSE: Dep gets DLL_PROCESS_DETACH, and neither Dep nor
                // Main (whose DllMain never runs) is loaded: ERROR_DLL_INIT_FAILED.
                let dep = test_module!("Dep.dll", 0xa000, &[], CALLBACK_3, false);
                let main = test_module!("Main.dll", 0xc000, &["dep.dll"], CALLBACK_3, false);
                let mut ctx = crate::test_util::context();
                let ok = std::rc::Rc::new(std::cell::Cell::new(false));
                let o = ok.clone();
                let calls = record_dllmains(&mut ctx, &[main, dep], move |base, reason| {
                    u32::from(base != 0xa000 || reason != 1 || o.get())
                });
                assert_eq!(load(&mut ctx, "main.dll"), Some(Err(LoadError::InitFailed)));
                assert_eq!(LoadError::InitFailed.win32_error(), 1114);
                assert_eq!(*calls.borrow(), vec![(0xa000, 1), (0xa000, 0)]);
                assert!(!is_loaded(dep) && !is_loaded(main));
                // A later LoadLibrary tries again.
                ok.set(true);
                calls.borrow_mut().clear();
                assert_eq!(load(&mut ctx, "main.dll"), Some(Ok(0xc000)));
                assert_eq!(*calls.borrow(), vec![(0xa000, 1), (0xc000, 1)]);
                assert!(is_loaded(dep) && is_loaded(main));
            },
        );
    }

    #[test]
    fn failed_load_detaches_what_it_attached() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::failed_load_detaches_what_it_attached"),
            || {
                use crate::test_util::CALLBACK_3;
                // Main imports First and Second; Second's DllMain says FALSE: First, attached
                // by this load, is detached again (LdrUnloadDll), and nothing stays loaded.
                let first = test_module!("First.dll", 0xa000, &[], CALLBACK_3, false);
                let second = test_module!("Second.dll", 0xb000, &[], CALLBACK_3, false);
                let main = test_module!(
                    "Main.dll",
                    0xc000,
                    &["first.dll", "second.dll"],
                    CALLBACK_3,
                    false
                );
                let mut ctx = crate::test_util::context();
                let calls = record_dllmains(&mut ctx, &[main, first, second], |base, reason| {
                    u32::from(base != 0xb000 || reason != 1)
                });
                assert_eq!(load(&mut ctx, "main.dll"), Some(Err(LoadError::InitFailed)));
                assert_eq!(
                    *calls.borrow(),
                    vec![(0xa000, 1), (0xb000, 1), (0xb000, 0), (0xa000, 0)]
                );
                assert!(!is_loaded(first) && !is_loaded(second) && !is_loaded(main));
            },
        );
    }

    #[test]
    fn exe_imports_mapped_before_any_dllmain() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::exe_imports_mapped_before_any_dllmain"),
            || {
                use crate::test_util::CALLBACK_3;
                // The exe imports First, then Second, whose image is missing: First's DllMain
                // doesn't run (loader_init maps every import's closure first).
                let first = test_module!("First.dll", 0xa000, &[], CALLBACK_3, false);
                let second = test_module!("Second.dll", 0xb000, &[], CALLBACK_3, true);
                let exe = test_module!("Game.exe", 0xc000, &["first.dll", "second.dll"], 0, false);
                let dir =
                    std::env::temp_dir().join(format!("theseus-split-exe-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                unsafe { std::env::set_var("THESEUS_SPLIT_DIR", &dir) };
                let mut ctx = crate::test_util::context();
                let calls = record_dllmains(&mut ctx, &[exe, first, second], |_, _| 1);
                assert_eq!(load_exe_imports(&mut ctx, exe), Err(LoadError::NotFound));
                assert_eq!(*calls.borrow(), vec![]);
                std::fs::write(dir.join("second.img"), [1, 2, 3, 4]).unwrap();
                assert_eq!(load_exe_imports(&mut ctx, exe), Ok(()));
                // At startup: lpvReserved non-null.
                assert_eq!(*calls.borrow(), vec![(0xa000, 1), (0xb000, 1)]);
                let _ = std::fs::remove_dir_all(&dir);
            },
        );
    }

    #[test]
    fn dllmain_reserved_and_startup_failure() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::dllmain_reserved_and_startup_failure"),
            || {
                use crate::test_util::CALLBACK_3;
                // lpvReserved: non-null for the exe's imports, null for LoadLibrary. A failed
                // startup import detaches nothing (the process ends), and a failed LoadLibrary
                // also unloads an attached import that has no entry point.
                let noentry = test_module!("NoEntry.dll", 0x9000, &[], 0, false);
                let first = test_module!("First.dll", 0xa000, &[], CALLBACK_3, false);
                let second = test_module!("Second.dll", 0xb000, &[], CALLBACK_3, false);
                let exe = test_module!("Game.exe", 0xc000, &["first.dll", "second.dll"], 0, false);
                let late = test_module!(
                    "Late.dll",
                    0xd000,
                    &["noentry.dll", "second.dll"],
                    CALLBACK_3,
                    false
                );
                let mut ctx = crate::test_util::context();
                let mut regs = runtime::Regs::default();
                let mut mappings = runtime::Mappings::default();
                for m in [noentry, first, second, exe, late] {
                    (m.init)(&mut regs, &mut ctx.memory, &mut mappings);
                }
                *MODULES.lock().unwrap() = [noentry, first, second, exe, late]
                    .iter()
                    .map(|&data| Module {
                        data,
                        state: InitState::NotLoaded,
                    })
                    .collect();
                let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
                let fail_second = std::rc::Rc::new(std::cell::Cell::new(true));
                let (c, f) = (calls.clone(), fail_second.clone());
                crate::test_util::ON_CALLBACK.with(|cb| {
                    *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, args| {
                        c.borrow_mut().push((args[0], args[1], args[2]));
                        ctx.cpu.regs.eax =
                            u32::from(!(args[0] == 0xb000 && args[1] == 1 && f.get()));
                    }))
                });
                // Startup, Second fails: First attached with a non-null lpvReserved, then
                // Second's own attach and detach, and no detach of First.
                assert_eq!(load_exe_imports(&mut ctx, exe), Err(LoadError::InitFailed));
                assert_eq!(
                    *calls.borrow(),
                    vec![(0xa000, 1, 1), (0xb000, 1, 1), (0xb000, 0, 1)]
                );
                assert!(is_loaded(first));
                // LoadLibrary(Late): NoEntry attaches (no DllMain), Second fails: NoEntry is
                // unloaded again; lpvReserved null.
                calls.borrow_mut().clear();
                assert_eq!(load(&mut ctx, "late.dll"), Some(Err(LoadError::InitFailed)));
                assert_eq!(*calls.borrow(), vec![(0xb000, 1, 0), (0xb000, 0, 0)]);
                assert!(!is_loaded(noentry) && !is_loaded(late));
                fail_second.set(false);
                calls.borrow_mut().clear();
                assert_eq!(load(&mut ctx, "late.dll"), Some(Ok(0xd000)));
                assert_eq!(*calls.borrow(), vec![(0xb000, 1, 0), (0xd000, 1, 0)]);
            },
        );
    }

    #[test]
    fn module_handle_waits_for_another_threads_load() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::module_handle_waits_for_another_threads_load"
            ),
            || {
                use crate::test_util::CALLBACK_3;
                // Thread 1 is in A's DllMain; thread 2's GetModuleHandle(A) waits until it has
                // returned (LdrGetDllHandleEx takes the loader lock), not "loaded" before.
                let a = test_module!("A.dll", 0xa000, &[], CALLBACK_3, false);
                *MODULES.lock().unwrap() = vec![Module {
                    data: a,
                    state: InitState::NotLoaded,
                }];
                static DONE: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                let (entered, in_dllmain) = std::sync::mpsc::channel();
                let loader = std::thread::spawn(move || {
                    let mut ctx = crate::test_util::context();
                    ctx.thread_id = 1;
                    crate::test_util::ON_CALLBACK.with(|cb| {
                        *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
                            let _ = entered.send(());
                            // Time for a GetModuleHandle that doesn't wait to come back before
                            // DllMain returns (and fail below); one that waits passes however
                            // long this is.
                            std::thread::sleep(std::time::Duration::from_millis(300));
                            DONE.store(true, std::sync::atomic::Ordering::SeqCst);
                            ctx.cpu.regs.eax = 1;
                        }))
                    });
                    load(&mut ctx, "a.dll")
                });
                // Thread 1 is in DllMain once it says so, not after a fixed sleep: on a loaded
                // machine (buildq: nice 10, CPUWeight=1) it may not have started in 100 ms
                // (issue 2569). The 60 s bound is only a hang guard for a load that never calls
                // DllMain.
                in_dllmain
                    .recv_timeout(std::time::Duration::from_secs(60))
                    .expect("thread 1 never reached A's DllMain");
                let mut ctx = crate::test_util::context();
                ctx.thread_id = 2;
                assert_eq!(loaded_handle(&ctx, a), Some(0xa000));
                assert!(
                    DONE.load(std::sync::atomic::Ordering::SeqCst),
                    "returned during DllMain"
                );
                assert_eq!(loader.join().unwrap(), Some(Ok(0xa000)));
            },
        );
    }

    #[test]
    fn crossed_loads_on_two_threads_finish() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::crossed_loads_on_two_threads_finish"),
            || {
                use crate::test_util::CALLBACK_3;
                // A's DllMain loads B, B's loads A; one thread loads A while another loads B.
                // With a lock per module each waited for the other's DllMain for good (issue
                // 0725); with the loader lock, one load waits for the other to finish.
                let a = test_module!("A.dll", 0xa000, &[], CALLBACK_3, false);
                let b = test_module!("B.dll", 0xb000, &[], CALLBACK_3, false);
                *MODULES.lock().unwrap() = [a, b]
                    .iter()
                    .map(|&data| Module {
                        data,
                        state: InitState::NotLoaded,
                    })
                    .collect();
                let (tx, rx) = std::sync::mpsc::channel();
                for (id, name) in [(1u32, "a.dll"), (2, "b.dll")] {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let mut ctx = crate::test_util::context();
                        ctx.thread_id = id;
                        crate::test_util::ON_CALLBACK.with(|cb| {
                            *cb.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, args| {
                                // TRUE, also for a DllMain run inside this one (test_util
                                // runs no callback while one runs: eax is what it returns).
                                ctx.cpu.regs.eax = 1;
                                if args[1] == 1 {
                                    // Both threads inside a DllMain before either loads more.
                                    std::thread::sleep(std::time::Duration::from_millis(200));
                                    let other = if args[0] == 0xa000 { "b.dll" } else { "a.dll" };
                                    assert!(matches!(load(ctx, other), Some(Ok(_))));
                                }
                                ctx.cpu.regs.eax = 1;
                            }))
                        });
                        let r = load(&mut ctx, name);
                        let _ = tx.send((id, r));
                    });
                }
                let mut done = Vec::new();
                for _ in 0..2 {
                    let r = rx
                        .recv_timeout(std::time::Duration::from_secs(20))
                        .expect("crossed loads deadlocked");
                    done.push(r);
                }
                done.sort_by_key(|r| r.0);
                assert_eq!(done, vec![(1, Some(Ok(0xa000))), (2, Some(Ok(0xb000)))]);
                assert!(is_loaded(a) && is_loaded(b));
            },
        );
    }

    #[test]
    fn names() {
        assert_eq!(normalize("C:\\System\\DeusEx.dll"), "deusex.dll");
        assert_eq!(normalize("DeusEx"), "deusex.dll");
        assert_eq!(normalize("DEUSEX."), "deusex");
        assert_eq!(normalize("C:\\System\\DeusEx.exe"), "deusex.exe");
        assert_eq!(normalize("standard.snp"), "standard.snp");
        assert_eq!(stem("C:\\System\\Core.dll"), "core");
        assert_eq!(stem("C:\\StarCraft\\battle.snp"), "battle.snp");
        assert_eq!(stem("M00.DLL"), "m00");
    }

    /// H446 + H447: `host::stack::run_on_protected_stack` exposes the switched stack's bounds,
    /// `runtime::push_host_stack_bounds` registers them for `host_stack_floor`, and recursing past
    /// 1 MiB of host stack on the switched stack refuses nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn h446_switched_protected_stack_passes_1mib_with_zero_refusals() {
        let before = runtime::host_stack_floor_refusals();
        let ran = host::stack::run_on_protected_stack(|| {
            let bounds = host::stack::active_stack_bounds();
            let _guard = bounds.map(|(lo, hi)| runtime::push_host_stack_bounds(lo, hi));
            let memory = runtime::Memory::leak_new(1 << 20);
            let mut ctx = Context::new(
                runtime::CPU::default(),
                0,
                0,
                memory,
                runtime::CodeMap::EMPTY,
                runtime::CodeMap::EMPTY,
            );
            // Arm `host_stack_floor` from the switched stack via a real trampoline entry.
            const REC_FN: u32 = 0x1000;
            fn rec_entry(ctx: &mut Context, _pc: u32) -> u32 {
                #[inline(never)]
                fn deep(ctx: &mut Context, n: u32) -> u32 {
                    let mut pad = [0u8; 4096];
                    std::hint::black_box(&mut pad);
                    if ctx.host_stack_floor == 0
                        || (runtime::host_sp() as u64) < ctx.host_stack_floor
                    {
                        return 0xdead;
                    }
                    if n == 0 {
                        return 0x1234;
                    }
                    deep(ctx, n - 1)
                }
                // 320 * 4096 B > 1.25 MiB of host stack (> 512 KiB fallback!).
                ctx.cpu.regs.eax = deep(ctx, 320);
                ctx.pop32()
            }
            static FUNCS: &[(u32, runtime::FuncFn)] = &[(REC_FN, rec_entry)];
            ctx.funcs = runtime::CodeMap::made(FUNCS);
            ctx.cpu.regs.esp = 0x80000;
            ctx.call_guest(runtime::Cont(Context::enter_func, REC_FN), &[]);
            assert_eq!(
                ctx.cpu.regs.eax, 0x1234,
                "H446: >1 MiB recursion on switched protected stack must not hit host_stack_floor"
            );
            bounds.is_some()
        })
        .expect("run_on_protected_stack");
        assert!(ran || host::stack::is_protected());
        assert_eq!(
            runtime::host_stack_floor_refusals(),
            before,
            "H446/H447: >1 MiB recursion on switched protected stack must produce 0 floor refusals"
        );
    }
}
