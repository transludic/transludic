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
    Initializing,
    Ready,
}

struct Module {
    data: &'static ModuleData,
    state: InitState,
}

static MODULES: Mutex<Vec<Module>> = Mutex::new(Vec::new());

fn normalize(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name).to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((stem, "dll" | "exe")) => stem.to_string(),
        _ => name,
    }
}

/// The translated module with this file name, if the program has one.
pub fn find_by_name(name: &str) -> Option<&'static ModuleData> {
    let want = normalize(name);
    let mods = MODULES.lock().unwrap();
    mods.iter().map(|m| m.data).find(|d| normalize(d.name) == want)
}

/// The translated module whose image starts at `base` (an HMODULE).
pub fn find_by_base(base: u32) -> Option<&'static ModuleData> {
    let mods = MODULES.lock().unwrap();
    mods.iter().map(|m| m.data).find(|d| d.base == base)
}

/// Whether this module's DllMain has run (GetModuleHandle only finds loaded modules).
pub fn is_loaded(data: &'static ModuleData) -> bool {
    let mods = MODULES.lock().unwrap();
    mods.iter().any(|m| std::ptr::eq(m.data, data) && m.state != InitState::NotLoaded)
}

/// LoadLibrary of a translated module: make sure it and its imports are initialized.
/// Returns its HMODULE, or None if the program has no such module.
pub fn load(ctx: &mut Context, name: &str) -> Option<u32> {
    let data = find_by_name(name)?;
    ensure_init(ctx, data);
    Some(data.base)
}

fn ensure_init(ctx: &mut Context, data: &'static ModuleData) {
    {
        let mut mods = MODULES.lock().unwrap();
        let m = mods.iter_mut().find(|m| std::ptr::eq(m.data, data)).unwrap();
        if m.state != InitState::NotLoaded {
            return;
        }
        m.state = InitState::Initializing;
    }
    for dep in data.imports {
        match find_by_name(dep) {
            Some(d) => ensure_init(ctx, d),
            None => log::warn!("{}: imported module {dep} is not part of the program", data.name),
        }
    }
    if data.is_dll && data.entry != 0 {
        log::info!("{}: DllMain(PROCESS_ATTACH)", data.name);
        // No lock is held here: DllMain runs guest code that calls back into the API.
        ctx.call32_x86(Cont(Context::enter_func, data.entry), vec![data.base, 1, 0]);
        if ctx.cpu.regs.eax == 0 {
            log::warn!("{}: DllMain returned FALSE", data.name);
        }
    }
    let mut mods = MODULES.lock().unwrap();
    mods.iter_mut().find(|m| std::ptr::eq(m.data, data)).unwrap().state = InitState::Ready;
}

/// GetProcAddress on a translated module; `name` is an export name or "ordinalN".
pub fn get_proc_address(base: u32, name: &str) -> Option<u32> {
    let data = find_by_base(base)?;
    if let Some(n) = name.strip_prefix("ordinal").and_then(|n| n.parse::<u32>().ok()) {
        return data.ordinals.iter().find(|(o, _)| *o == n).map(|(_, a)| *a);
    }
    data.exports.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
}

/// Run a program: map every module, merge their code tables, initialize the exe's imports,
/// then run the exe's entry point.
pub fn run(exe: &'static ModuleData, dlls: &[&'static ModuleData]) {
    host::init();
    runtime::set_tsc_source(|| host::host().time_ns());
    crate::trace::init(&host::trace_spec());

    let memory_size = 512 << 20;
    let mut memory = Memory::leak_new(memory_size);
    kernel32::init_state(exe.base, exe.resources.clone());

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    let all: Vec<&'static ModuleData> = std::iter::once(exe).chain(dlls.iter().copied()).collect();
    for m in &all {
        (m.init)(&mut regs, &mut memory, &mut mappings);
    }

    // One table of builtins and one of translated code for the whole program.
    let mut blocks: Vec<(u32, ContFn)> = all.iter().flat_map(|m| m.blocks.iter().copied()).collect();
    blocks.push((runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86));
    blocks.sort_by_key(|(a, _)| *a);
    blocks.dedup_by_key(|(a, _)| *a);
    let mut funcs: Vec<(u32, FuncFn)> = all.iter().flat_map(|m| m.funcs.iter().copied()).collect();
    funcs.sort_by_key(|(a, _)| *a);
    funcs.dedup_by_key(|(a, _)| *a);
    let blocks: &'static [(u32, ContFn)] = Box::leak(blocks.into_boxed_slice());
    let funcs: &'static [(u32, FuncFn)] = Box::leak(funcs.into_boxed_slice());

    *MODULES.lock().unwrap() =
        all.iter().map(|&data| Module { data, state: InitState::NotLoaded }).collect();

    let mut lock = kernel32::lock();
    lock.mappings = mappings;
    let mut ctx = Context {
        cpu: CPU::default(),
        thread_handle: lock.objects.add(kernel32::Object::Thread).to_raw(),
        thread_id: 1,
        memory,
        blocks,
        funcs,
        cache: Default::default(),
        func_cache: Context::new_func_cache(),
        recent: [Context::return_from_x86; 4],
        cont_pc: 0,
        redirect: 0,
        unwinding: false,
    };
    ctx.cpu.regs = regs;
    lock.init_process(&mut ctx);
    drop(lock);

    // The exe's own imports load before it runs, as the Windows loader would do.
    for dep in exe.imports {
        match find_by_name(dep) {
            Some(d) => ensure_init(&mut ctx, d),
            None => log::warn!("{}: imported module {dep} is not part of the program", exe.name),
        }
    }
    {
        let mut mods = MODULES.lock().unwrap();
        mods.iter_mut().find(|m| std::ptr::eq(m.data, exe)).unwrap().state = InitState::Ready;
    }
    ctx.call32_x86(Cont(Context::enter_func, exe.entry), vec![]);
}
