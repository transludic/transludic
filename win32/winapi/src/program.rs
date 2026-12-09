//! Programs made of several translated modules: an exe plus the DLLs it loads, each translated
//! separately by tc --layout into its own crate (see runtime::ModuleData).
//!
//! All module images are placed in memory at start (their layout bases never overlap), and
//! all their translated code is reachable through one merged block/function table. Loading a
//! module (implicitly as an import, or through LoadLibrary) runs its DllMain once, after the
//! DllMains of the modules it imports.

use std::sync::Mutex;

use runtime::{CPU, Cont, ContFn, Context, FuncFn, Mappings, Memory, ModuleData, Regs};

use crate::kernel32;

#[derive(Clone, Copy, PartialEq, Debug)]
enum InitState {
    NotLoaded,
    /// Its DllMain (or an import's) is running, on this thread.
    Initializing(u32),
    Ready,
}

struct Module {
    data: &'static ModuleData,
    state: InitState,
}

static MODULES: Mutex<Vec<Module>> = Mutex::new(Vec::new());

/// A module's file name as Windows matches it: lowercased, without the path, ".dll" when it has
/// no extension (a trailing dot means none). The extension counts: the Deus Ex demo has both
/// DeusEx.exe and DeusEx.dll, and LoadLibrary("DeusEx") is the DLL.
fn normalize(name: &str) -> String {
    let name = base_name(name);
    if let Some(stem) = name.strip_suffix('.') {
        stem.to_string()
    } else if name.contains('.') {
        name
    } else {
        format!("{name}.dll")
    }
}

/// Lowercased, without the path.
fn base_name(name: &str) -> String {
    name.rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase()
}

/// The name without a .dll or .exe extension: what tc's module stems (ModuleData::imports) and
/// split code modules (web/wasm_split.py) go by.
fn stem(name: &str) -> String {
    let name = base_name(name);
    match name.rsplit_once('.') {
        Some((stem, "dll" | "exe")) => stem.to_string(),
        _ => name,
    }
}

/// The translated module with this file name, if the program has one; else a DLL with this stem
/// (a name with a dot of its own, as tc's stems may have).
pub fn find_by_name(name: &str) -> Option<&'static ModuleData> {
    let want = normalize(name);
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .map(|m| m.data)
        .find(|d| normalize(d.name) == want)
        .or_else(|| {
            let want = stem(name);
            mods.iter()
                .map(|m| m.data)
                .find(|d| d.is_dll && stem(d.name) == want)
        })
}

/// Every translated module's image base (the exe and its DLLs; empty for a single-exe program).
pub fn bases() -> Vec<u32> {
    MODULES
        .lock()
        .map(|mods| mods.iter().map(|m| m.data.base).collect())
        .unwrap_or_default()
}

/// The translated module whose image starts at `base` (an HMODULE).
pub fn find_by_base(base: u32) -> Option<&'static ModuleData> {
    let mods = MODULES.lock().unwrap();
    mods.iter().map(|m| m.data).find(|d| d.base == base)
}

/// The translated module whose image holds `addr`.
pub fn module_of(addr: u32) -> Option<&'static ModuleData> {
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .map(|m| m.data)
        .find(|d| addr.wrapping_sub(d.base) < d.size)
}

/// Whether this module's DllMain has run (GetModuleHandle only finds loaded modules).
pub fn is_loaded(data: &'static ModuleData) -> bool {
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .any(|m| std::ptr::eq(m.data, data) && m.state != InitState::NotLoaded)
}

/// LoadLibrary of a translated module: make sure it and its imports are initialized.
/// Returns its HMODULE, or None if the program has no such module, or it couldn't be loaded
/// (its image couldn't be read: place_image), which LoadLibrary answers as a DLL not found.
pub fn load(ctx: &mut Context, name: &str) -> Option<u32> {
    let data = find_by_name(name)?;
    ensure_init(ctx, data, false).then_some(data.base)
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
            log::error!("{}: can't load its image ({path}): {err}", data.name);
            runtime::note_failure("split-image", data.base);
            false
        }
    }
}

/// Run `data`'s DllMain(PROCESS_ATTACH) once, after its imports'. `at_start`: it loads with the
/// process (an import of the exe, or of one of those), where Windows passes DllMain a non-null
/// lpvReserved; null for LoadLibrary and what that brings in. Storm (StarCraft) tells the two
/// apart: loaded dynamically, it sets up a different MPQ crypt table, and then finds no file in
/// any archive.
///
/// Another thread loading the module meanwhile waits until its DllMain has returned: Windows
/// runs DllMain under the loader lock, which LoadLibrary takes too (Wine: dlls/ntdll/loader.c,
/// LdrLoadDll holds loader_section through load_dll and process_attach). DllMain runs guest code
/// with the winapi lock let go, so without the wait the second LoadLibrary returned a module that
/// wasn't initialized yet (threads/dllrace). The thread running DllMain itself passes, as the
/// loader lock is recursive (a DllMain loading a DLL, or imports that cycle).
fn ensure_init(ctx: &mut Context, data: &'static ModuleData, at_start: bool) -> bool {
    let me = ctx.thread_id;
    let state = || {
        let mods = MODULES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        mods.iter()
            .find(|m| std::ptr::eq(m.data, data))
            .map(|m| m.state)
            .unwrap_or(InitState::Ready)
    };
    if let InitState::Initializing(t) = state()
        && t != me
    {
        log::info!("{}: waiting for thread {t}'s DllMain", data.name);
        crate::gil::wait_until(
            None,
            || match state() {
                InitState::Initializing(_) => None,
                _ => Some(()),
            },
            || None,
        );
    }
    {
        // A poisoned lock: a panic elsewhere held it; the list itself is still whole.
        let mut mods = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)) else {
            return true;
        };
        if m.state != InitState::NotLoaded {
            return true;
        }
        m.state = InitState::Initializing(me);
    }
    // Not loaded after all: a later LoadLibrary tries again; a waiting thread looks again.
    let fail = || {
        let mut mods = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)) {
            m.state = InitState::NotLoaded;
        }
        drop(mods);
        crate::gil::signal();
        false
    };
    // Its image first, if the program's binary left it out, then its imports: Windows maps a
    // DLL and what it imports before any of their DllMains run. Without the image the module
    // isn't loaded, as Windows fails a DLL whose file can't be read (Wine: dlls/ntdll/loader.c
    // load_dll, STATUS_DLL_NOT_FOUND); nor without one of its imports (Wine: fixup_imports,
    // STATUS_DLL_NOT_FOUND), rather than run on top of an import that isn't there.
    // provenance: wine-informed dlls/ntdll/loader.c load_dll fixup_imports
    if !place_image(ctx, data) {
        return fail();
    }
    for dep in data.imports {
        match find_by_name(dep) {
            Some(d) => {
                if !ensure_init(ctx, d, at_start) {
                    log::error!("{}: its import {dep} didn't load; not loaded", data.name);
                    runtime::note_failure("import", data.base);
                    return fail();
                }
            }
            None => log::warn!(
                "{}: imported module {dep} is not part of the program",
                data.name
            ),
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
            log::warn!("{}: DllMain returned FALSE", data.name);
        }
    }
    {
        let mut mods = MODULES.lock().unwrap();
        if let Some(m) = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)) {
            m.state = InitState::Ready;
        }
    }
    // A thread waiting in ensure_init for this DllMain looks again.
    crate::gil::signal();
    true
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
/// else a bound that fits a browser worker's stack, else (natively) effectively none.
pub fn max_call_depth() -> u32 {
    if let Some(n) = host::env_var("THESEUS_MAX_DEPTH").and_then(|v| v.parse().ok()) {
        return n;
    }
    if cfg!(target_family = "wasm") {
        200
    } else {
        u32::MAX
    }
}

/// Run a program: map every module, merge their code tables, initialize the exe's imports,
/// then run the exe's entry point.
/// `builtins`: the program's system imports by address, and `register` registers winapi's
/// dynamic exports at their addresses (both generated by tc --emit-builtins).
pub fn run(
    exe: &'static ModuleData,
    dlls: &[&'static ModuleData],
    builtins: &'static [(u32, ContFn)],
    register: fn(),
) {
    host::init();
    runtime::set_tsc_source(|| host::host().time_ns());
    crate::trace::init(&host::trace_spec());
    // THESEUS_LIFT=0: lifted replacements of hooked functions off, the translations run (A/B of
    // one build, natively or on the web).
    if host::env_var("THESEUS_LIFT").as_deref() == Some("0") {
        runtime::set_lift_enabled(false);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        #[cfg(target_os = "linux")]
        crate::hookbench::install();
        #[cfg(target_os = "linux")]
        crate::ucdiff::install_snap();
        // THESEUS_EXIT_AFTER=<seconds>: exit normally after that long (atexit handlers run, e.g.
        // the one writing a PGO profile, which a timeout's signal would skip).
        if let Some(secs) = std::env::var("THESEUS_EXIT_AFTER")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
        {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs_f64(secs));
                log::info!("THESEUS_EXIT_AFTER: exiting");
                std::process::exit(0);
            });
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
    // Failure reports and (coverage builds) coverage readout, now that every module registered.
    crate::crash::install();
    // The test bots (THESEUS_BOT): connect, and wait for the first step.
    crate::bot::init();

    // One table of builtins and one of translated code for the whole program.
    let mut blocks: Vec<(u32, ContFn)> =
        all.iter().flat_map(|m| m.blocks.iter().copied()).collect();
    blocks.extend_from_slice(builtins);
    blocks.push((runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86));
    blocks.push((kernel32::SEH_AFTER_HANDLER, kernel32::seh_after_handler));
    blocks.push((kernel32::SEH_NESTED_HANDLER, kernel32::seh_nested_handler));
    blocks.sort_by_key(|(a, _)| *a);
    blocks.dedup_by_key(|(a, _)| *a);
    let mut funcs: Vec<(u32, FuncFn)> = all.iter().flat_map(|m| m.funcs.iter().copied()).collect();
    funcs.sort_by_key(|(a, _)| *a);
    funcs.dedup_by_key(|(a, _)| *a);
    let blocks: &'static [(u32, ContFn)] = Box::leak(blocks.into_boxed_slice());
    let funcs: &'static [(u32, FuncFn)] = Box::leak(funcs.into_boxed_slice());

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
        lock.objects
            .add(kernel32::Object::thread(1, false))
            .to_raw(),
        1,
        memory,
        blocks,
        funcs,
    );
    crate::crash::set_context(&ctx);
    crate::stuck::start();
    runtime::interrupt::set_spin_hook(|| {
        crate::trace::note_spin();
        crate::gil::yield_now();
    });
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

    // The exe's own imports load before it runs, as the Windows loader would do; one that
    // doesn't ends the process (Wine: dlls/ntdll/loader.c LdrInitializeThunk, "Importing dlls
    // for %s failed": NtTerminateProcess with STATUS_DLL_NOT_FOUND).
    // provenance: wine-informed dlls/ntdll/loader.c LdrInitializeThunk
    for dep in exe.imports {
        match find_by_name(dep) {
            Some(d) => {
                if !ensure_init(&mut ctx, d, true) {
                    const STATUS_DLL_NOT_FOUND: u32 = 0xc000_0135;
                    log::error!("{}: importing {dep} failed; the process ends", exe.name);
                    runtime::note_failure("import", exe.base);
                    crate::crash::report_exit(STATUS_DLL_NOT_FOUND);
                    std::process::exit(STATUS_DLL_NOT_FOUND as i32);
                }
            }
            None => log::warn!(
                "{}: imported module {dep} is not part of the program",
                exe.name
            ),
        }
    }
    {
        let mut mods = MODULES.lock().unwrap();
        mods.iter_mut()
            .find(|m| std::ptr::eq(m.data, exe))
            .unwrap()
            .state = InitState::Ready;
    }
    ctx.call_guest(Cont(Context::enter_func, exe.entry), &[]);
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
mod tests {
    use super::*;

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
                    blocks: &[],
                    funcs: &[],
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
                assert_eq!(load(&mut ctx, "soft.dll"), None);
                assert!(!is_loaded(&DLL));
                // A file of the wrong length: not loaded, nothing written.
                std::fs::write(dir.join("soft.img"), [1, 2, 3]).unwrap();
                assert_eq!(load(&mut ctx, "soft.dll"), None);
                assert_eq!(ctx.memory.read::<u32>(0xa000), 0);
                // The image: placed, the module loaded.
                std::fs::write(dir.join("soft.img"), [1, 2, 3, 4, 5, 6]).unwrap();
                assert_eq!(load(&mut ctx, "soft.dll"), Some(0xa000));
                assert!(is_loaded(&DLL));
                assert_eq!(ctx.memory.read::<u32>(0xa000), 0x0403_0201);
                assert_eq!(ctx.memory.read::<u16>(0xb000), 0x0605);
                assert!(!runtime::split_image_pending(0xa000));
                // Loaded again: not placed again (its .data may have changed since).
                ctx.memory.write::<u32>(0xa000, 7);
                assert_eq!(load(&mut ctx, "soft.dll"), Some(0xa000));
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
                    blocks: &[],
                    funcs: &[],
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
                    blocks: &[],
                    funcs: &[],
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
                assert_eq!(load(&mut ctx, "main.dll"), None);
                assert!(!is_loaded(&MAIN));
                assert!(!is_loaded(&DEP));
                assert!(runtime::split_image_pending(0xc000));
                // Main's image there, Dep's missing: Main doesn't load either (it isn't left
                // Ready on top of an import that isn't there).
                std::fs::remove_file(dir.join("dep.img")).unwrap();
                std::fs::write(dir.join("main.img"), [5, 6]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), None);
                assert!(!is_loaded(&MAIN));
                assert!(!is_loaded(&DEP));
                assert_eq!(ctx.memory.read::<u16>(0xa000), 0x0605);
                // Both there: both load; Main's image isn't placed twice.
                std::fs::write(dir.join("dep.img"), [1, 2, 3, 4]).unwrap();
                assert_eq!(load(&mut ctx, "main.dll"), Some(0xa000));
                assert!(is_loaded(&MAIN));
                assert!(is_loaded(&DEP));
                assert_eq!(ctx.memory.read::<u32>(0xc000), 0x0403_0201);
                let _ = std::fs::remove_dir_all(&dir);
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
}
