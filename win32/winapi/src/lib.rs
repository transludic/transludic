#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// `#[win32_derive::dllexport]` and `#[derive(ABIEnum)]` expand to absolute paths
// (`::winapi::trace::Trace`, `::winapi::FromABIParam`...), so that crates outside winapi can
// use them (a game layer providing a DLL's functions); this makes the paths resolve here too.
extern crate self as winapi;

pub mod advapi32;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod bot;
/// The test bots run natively on x86-64 Linux only (bot.rs).
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub mod bot {
    #[inline]
    pub fn on() -> bool {
        false
    }
    /// Deterministic turns (bot.rs `deterministic_init`) need gil.rs's parked turns: Linux
    /// x86-64 only. Elsewhere the switch has no effect at all (gil::mode doesn't apply it
    /// either), which this says.
    pub fn init() {
        if crate::gil::deterministic_asked() {
            log::warn!(
                "THESEUS_DETERMINISTIC=1 ignored: deterministic turns are Linux x86-64 only; threads keep THESEUS_THREADS's mode, in host order"
            );
        }
    }
    pub fn wants_frame() -> bool {
        false
    }
    pub fn draws_skipped() -> bool {
        false
    }
    pub fn frame(_: u32, _: u32, _: Option<&[u8]>) {}
    pub fn tick() {}
    pub fn event(_: String) {}
    pub fn note_stub(_: &'static str) {}
    pub fn note_call(_: u32, _: &'static &'static str, _: u32) {}
    pub fn note_return(_: u32) {}
    pub fn note_exit(_: u32, _: u32) {}
    pub fn set_memory(_: *const u8, _: usize) {}
    pub fn failure(_: &str, _: &str) {}
}
pub mod bitmap_format;
#[cfg(feature = "x64")]
mod checked64;
#[cfg(feature = "x64")]
pub use checked64::{STATES64, State64};
pub mod com;
pub mod cpu_info;
pub mod crash;
pub mod d3d6;
pub mod d3d8;
pub mod d3d9;
pub mod d3d9_validator;
pub mod d3dim;
mod data_imports;
pub mod ddraw;
pub mod dinput;
pub mod dinput7;
pub mod dinput8;
mod dllexport;
pub mod dplayx;
pub mod dsdmo;
pub mod dsound;
pub mod dsound8;
pub mod dsound_propset;
pub mod dxdiagn;
pub mod faked;
pub mod fxhash;
pub mod gdi32;
pub mod gil;
pub mod gl;
pub mod glu32;
pub mod guest;
mod handle;
// pub for the split-out DLL crates (win32/winapi_misc: oleaut32, rpcrt4, imagehlp).
pub mod heap;
#[cfg(target_os = "linux")]
pub mod hookbench;
pub mod hooks;
pub mod host_texture;
pub mod idle;
pub mod iids;
pub mod imm32;
mod interp;
pub mod kernel32;
// The thread's last error, below every DLL (kernel32 re-exports it).
pub mod last_error;
// pub for the split-out DLL crates (win32/winapi_d3dx9).
pub mod locked_state;
pub mod memstat;
// The program's translated modules (program.rs loads them; kernel32 and others look them up).
pub mod modules;
pub mod msimg32;
pub mod msvcrt;
pub mod ntdll;
pub mod ole32;
/// The compound file format (structured storage's container), from [MS-CFB].
pub mod ole32_cfb;
pub mod ole32_clip;
mod ole32_inproc;
#[cfg(test)]
mod ole32_inproc_tests;
pub mod ole32_stg;
pub mod opengl32;
pub mod opengl32_core;
pub mod opengl32_ext;
#[cfg(all(test, unix))]
mod own_process_status_tests;
pub mod pace;
mod point;
pub mod program;
pub mod psapi;
mod ptr;
mod rect;
#[cfg(test)]
mod refused_call_tests;
pub mod region;
#[cfg(target_os = "linux")]
pub mod replay;
mod resample;
pub(crate) mod reserved;
pub mod sdl2;
pub mod shell32;
pub mod shelllink;
pub(crate) mod stall;
#[cfg(test)]
mod stall_tests;
pub mod starcraft;
pub mod storm;
pub(crate) mod stuck;
#[cfg(all(test, feature = "x64"))]
mod tests_byval_x64;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod tfork;
pub mod trace;
#[cfg(target_os = "linux")]
pub mod ucdiff;
pub mod user32;
pub mod wbemprox;
pub mod webgpu;
pub mod wing32;
pub mod winmm;
pub mod ws2_32;
pub use ws2_32::choice::launcher_asks_for_network;
pub mod wsock32;

/// Import-table DLL names that another winapi module serves: (the DLL's stem, lowercase, as
/// an import names it; the winapi module). tc binds such imports to the module
/// (tc/src/layout.rs winapi_dll), and the deusex-web tools read this list for coverage
/// (tools/catalog/ingest.py winapi_facts, tools/api_coverage.py WINAPI_ALIAS). A version
/// alias is listed when Wine builds the two DLLs to behave alike for every export the module
/// has; exports the module lacks stay missing under either name (an importer's gap is then
/// reported against the module, e.g. d3dx9_27!D3DXCreateMesh for d3dx9_29).
///
/// - sdl264: SDL2's 64-bit Windows build is SDL264.dll.
/// - d3dx9_29, d3dx9_30, d3dx9_31, d3dx9_34, d3dx9_35, d3dx9_41 -> d3dx9_27. Wine builds every
///   d3dx9_NN from dlls/d3dx9_36 with -DD3DX_SDK_VERSION=NN. The code that reads it (wine-12.0-rc1) is:
///   effect.c:4298/4601 (>= 26: DeleteParameterBlock), effect.c:4442/4605 and
///   include/d3dx9effect.h:291/295 (>= 27: SetRawValue), include/d3dx9effect.h:200-206
///   (IID_ID3DXEffect: <= 25, == 26, else), effect.c:6701 and shader.c:457 (<= 36:
///   D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY when compiling HLSL), shader.c:197-199 and
///   shader.c:460 (== 42, == 43, < 42: which compiler), include/d3dx9shader.h:119 (< 43:
///   IID_ID3DXConstantTable) and main.c:31 D3DXCheckVersion (the DLL's own version; winapi
///   has no D3DXCheckVersion, so no alias answers it wrongly). Every one of those gives 29,
///   30, 31, 34 and 35 the same result as 27, as do the thresholds vkd3d applies to the version
///   shader.c:465 passes its HLSL compiler (vkd3d_utils_main.c: > 43, >= 37, <= 39, < 42);
///   d3dx9_27/sdk_version_tests.rs checks the table. 41 differs only where HLSL is compiled:
///   no D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY (> 36), and vkd3d's >= 37 and <= 39
///   rules. winapi compiles no HLSL yet, so nothing
///   reads that today; when D3DXCompileShader (or effect source compilation) lands, it needs
///   the importing DLL's version to pick the flag (tropico4demo imports D3DXCompileShader from
///   d3dx9_41). Wine's spec files give the exports these DLLs share with d3dx9_27.spec the
///   same signatures; the later ones only add exports (D3DXPreprocessShader*,
///   D3DXGetShaderConstantTableEx, D3DXSHMultiply*, ...).
/// - d3dx9_26 -> d3dx9_27 too, though not alike in everything: its IID_ID3DXEffect differs
///   (d3dx9effect.h:202) and its ID3DXEffect vtable lacks SetRawValue, 27's last method. Every
///   other row gives 26 what it gives 27, so the module serves it and picks 26's effect
///   interface itself, from the program's import directories (d3dx9_27/sdk.rs). No builtin is
///   added: other programs' numbering is unchanged.
pub const DLL_ALIASES: &[(&str, &str)] = &[
    ("sdl264", "sdl2"),
    ("d3dx9_26", "d3dx9_27"),
    ("d3dx9_29", "d3dx9_27"),
    ("d3dx9_30", "d3dx9_27"),
    ("d3dx9_31", "d3dx9_27"),
    // Crysis (d3dx9_34, shipped in its DirectX cab) and the UT3 demo (d3dx9_35): Microsoft's
    // copies are not translated, winapi's is far smaller (deusex-web plans/BUNDLED_MS_DLLS.md,
    // bucket 2; issue 0951).
    ("d3dx9_34", "d3dx9_27"),
    ("d3dx9_35", "d3dx9_27"),
    ("d3dx9_41", "d3dx9_27"),
];

/// The winapi module serving an import-table DLL stem (DLL_ALIASES, else the stem itself).
pub fn winapi_dll(stem: &str) -> &str {
    DLL_ALIASES
        .iter()
        .find(|(from, _)| *from == stem)
        .map_or(stem, |(_, to)| *to)
}

// DYNAMIC_EXPORTS and dynamic_exports(), the functions a program may resolve at run time, are
// win32/winapi_facade's: the list names the split-out crates' interfaces (d3dx9_27's) between the
// core's, and tc numbers builtins in its order (deusex-web traces/winsplit/DESIGN.md).

// Out-of-tree builtin modules (doc/extern-builtins.md): `ext::<dll>` and EXTERN_EXPORTS, from
// the glue build.rs generates for this checkout's setting (empty without one).
include!(concat!(env!("OUT_DIR"), "/extern_builtins.rs"));

/// After every builtin (the dllexport wrapper's end): THESEUS_UCSNAP's sampling of real states
/// for the differential test (ucdiff.rs); one relaxed load when off. Also where a thread that
/// another one terminated stops (one more load when none was).
#[inline(always)]
pub fn ucsnap(ctx: &mut runtime::Context, return_addr: u32) {
    last_error::flush_last_error(ctx);
    // A thread another one terminated (TerminateThread) runs none of its code again.
    kernel32::stop_if_terminated();
    #[cfg(target_os = "linux")]
    if ucdiff::SNAP_ON.load(std::sync::atomic::Ordering::Relaxed) {
        ucdiff::snap(ctx, return_addr);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (ctx, return_addr);
}

/// Whether an extern module provides `dll`'s `func`; then it is the builtin, ahead of winapi's
/// own (`winapi::ext::<dll>::<func>`).
pub fn is_extern_export(dll: &str, func: &str) -> bool {
    EXTERN_EXPORTS
        .iter()
        .any(|(d, funcs)| *d == dll && funcs.contains(&func))
}

// Every builtin with what its body is (`EXPORT_KINDS`), from build.rs.
include!(concat!(env!("OUT_DIR"), "/export_kinds.rs"));
// Every builtin with its entry (`BUILTIN_TABLE`), from build.rs: only for hosts that load
// programs at run time (win32/pe-interp), so a translated program doesn't link all of them.
// Unit tests have it too: the wtrace replay (wtrace_replay.rs) calls builtins by name.
#[cfg(any(test, feature = "builtin-table"))]
include!(concat!(env!("OUT_DIR"), "/builtin_table.rs"));

/// Builtins (`BUILTIN_TABLE` names) that write no guest memory but the return slot their call
/// pushes, and run no guest code: the JIT skips its check of the calling region's code after
/// one (theseus_jit::set_no_write), unless the thread let others run meanwhile
/// (runtime::yields). `no_guest_write_builtins` checks each.
pub const NO_GUEST_WRITE: &[&str] = &["winmm::timeGetTime", "kernel32::GetTickCount"];

/// Builtins (`BUILTIN_TABLE` names) only 64-bit Windows exports: in 32-bit Windows they are
/// macros for Get/SetWindowLong and Get/SetClassLong. A 32-bit program must not find them by
/// GetProcAddress: the setters take 8 bytes of value, so its stack would be off after the call.
pub const WIN64_ONLY: &[&str] = &[
    "user32::GetWindowLongPtrA",
    "user32::GetWindowLongPtrW",
    "user32::SetWindowLongPtrA",
    "user32::SetWindowLongPtrW",
    "user32::GetClassLongPtrA",
    "user32::GetClassLongPtrW",
    "user32::SetClassLongPtrA",
    "user32::SetClassLongPtrW",
];

#[cfg(test)]
mod no_guest_write_tests;

/// What a builtin's body is (`EXPORT_KINDS`; the `<func>_STUB` constant `#[dllexport]` emits
/// beside each function, see win32-derive's `stub_kind`).
pub mod stub_kind {
    /// Implemented.
    pub const NONE: u8 = 0;
    /// The whole body is `todo!`, `unimplemented!` or `panic!`.
    pub const TODO: u8 = 1;
    /// The whole body is `unimplemented_call!` (fails with ERROR_CALL_NOT_IMPLEMENTED).
    pub const FAILS: u8 = 2;
    /// Marked `#[dllexport(stub)]`: logs and returns success without doing the work.
    pub const EXPLICIT: u8 = 3;
    /// `todo!` or `unimplemented!` on some path of an otherwise implemented body.
    pub const PARTIAL_TODO: u8 = 4;
    /// `stub!` (log and return a value) on some path of an otherwise implemented body.
    pub const PARTIAL_STUB: u8 = 5;
    /// `panic!` on some path of an otherwise implemented body.
    pub const PARTIAL_PANIC: u8 = 6;
    /// The body ignores all of its arguments (`this` included) and returns a constant, without a
    /// stub macro: accepts the call and does nothing (DirectSound 3D's methods before they were
    /// implemented). Logging, `if tracing() { .. }` blocks and forwarding branches
    /// (`if gl::active() { ..; return; }`, counted only when the call falls through) are set
    /// aside first (win32-derive ignores_args). A heuristic: counted (faked.rs).
    pub const IGNORES: u8 = 7;
    /// IGNORES returning a failure code (E_NOTIMPL...): the program sees the refusal.
    pub const IGNORES_FAILS: u8 = 8;

    /// A short name for reports.
    pub fn name(kind: u8) -> &'static str {
        match kind {
            NONE => "implemented",
            TODO => "todo",
            FAILS => "fails",
            EXPLICIT => "stub",
            PARTIAL_TODO => "partial-todo",
            PARTIAL_STUB => "partial-stub",
            PARTIAL_PANIC => "partial-panic",
            IGNORES => "ignores",
            IGNORES_FAILS => "ignores-fails",
            _ => "?",
        }
    }

    /// A function that isn't implemented at all (the whole body is a stub): what tc
    /// --strict-stubs treats as missing. A function with a stub on one path only isn't.
    pub fn is_whole_stub(kind: u8) -> bool {
        matches!(kind, TODO | FAILS | EXPLICIT)
    }
}

#[cfg(test)]
mod bad_input_tests;
// Also for win32/winapi_facade's replay of d3dx9_33 (feature test-util).
#[cfg(any(test, feature = "test-util"))]
pub mod wtrace_replay;
#[cfg(test)]
mod export_kinds_tests {
    /// Every `#[win32_derive::dllexport]` function is in EXPORT_KINDS (and so in BUILTIN_TABLE
    /// and GetProcAddress's view). Issue 171: a comment between the attribute and `pub fn` hid
    /// glFogfv and IDirectInputDevice::Acquire from build.rs's scan. This scan is a different
    /// one: line by line, the first line after the attribute that isn't another attribute, a
    /// comment or blank names the function.
    #[test]
    fn every_dllexport_is_listed() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![src.clone()];
        let mut missing = vec![];
        let mut seen = 0;
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap();
                let top = rel
                    .iter()
                    .next()
                    .unwrap()
                    .to_string_lossy()
                    .replace(".rs", "");
                let text = std::fs::read_to_string(&p).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                for (i, l) in lines.iter().enumerate() {
                    if !l.trim_start().starts_with("#[win32_derive::dllexport") {
                        continue;
                    }
                    let Some(def) = lines[i + 1..]
                        .iter()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty() && !l.starts_with("#[") && !l.starts_with("//"))
                    else {
                        continue;
                    };
                    let Some(name) = def
                        .split("fn ")
                        .nth(1)
                        .and_then(|r| r.split(|c: char| c == '(' || c == '<').next())
                    else {
                        continue;
                    };
                    seen += 1;
                    let listed = super::EXPORT_KINDS.iter().any(|(k, _)| {
                        k.starts_with(&format!("{top}::")) && k.ends_with(&format!("::{name}"))
                    });
                    if !listed {
                        missing.push(format!("{}:{} {name}", rel.display(), i + 1));
                    }
                }
            }
        }
        assert!(seen > 500, "scanned only {seen} builtins");
        assert!(
            missing.is_empty(),
            "builtins missing from EXPORT_KINDS: {missing:#?}"
        );
    }
}

/// The stub kind of a builtin ("dll::func", or "dll::Interface::Method"), if winapi has it.
pub fn export_kind(key: &str) -> Option<u8> {
    EXPORT_KINDS
        .binary_search_by(|(k, _)| (*k).cmp(key))
        .ok()
        .map(|i| EXPORT_KINDS[i].1)
}

/// The builtins whose whole body is a stub (`stub_kind::is_whole_stub`), with their kind.
pub fn stub_exports() -> impl Iterator<Item = (&'static str, u8)> {
    EXPORT_KINDS
        .iter()
        .copied()
        .filter(|(_, k)| stub_kind::is_whole_stub(*k))
}

pub use data_imports::{DATA_EXPORTS, is_data_export};
#[cfg(feature = "x64")]
pub use dllexport::win64_home;
pub use dllexport::{
    ABIReturn, FromABIParam, Iptr, Uptr, point_arg, point_xy, whole_size, win64_arg,
};
#[cfg(feature = "x64")]
pub use dllexport::{size32, size32_or_nothing};
pub use handle::{HANDLE, Handles};
// The type of the public `kernel32::State::process_heap` (com::new_object allocates from it).
pub use heap::Heap;
pub use point::POINT;
pub use ptr::Ptr;
pub use rect::RECT;

/// Keeps its contents when winapi is built with the x64 feature, and drops them otherwise.
/// `#[dllexport]` wraps each function's Win64 wrapper in it, so whether the wrapper exists is
/// decided by winapi's feature in every crate the attribute is used in (a `#[cfg(feature)]` in
/// the expansion would be evaluated in the using crate, which would need an `x64` feature of
/// its own, kept in step with winapi's).
#[cfg(feature = "x64")]
#[doc(hidden)]
#[macro_export]
macro_rules! __win64 {
    ($($item:tt)*) => { $($item)* };
}
#[cfg(not(feature = "x64"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __win64 {
    ($($item:tt)*) => {};
}

/// A builtin that does nothing because Wine does nothing there either (a conformant no-op, not
/// a gap): `crate::wine_noop!("dlls/ddraw/ddraw.c ddraw7_Compact")`, the Wine source file and
/// function it matches. win32-derive refuses it without one, and its silent-stub check
/// (IGNORES) doesn't count the body. Never for a body that does less than Wine: that's
/// faked!.
#[macro_export]
macro_rules! wine_noop {
    ($cite:literal) => {};
}

macro_rules! stub {
    ($arg:expr) => {{
        log::warn!("stub: using {:?}", $arg);
        {
            static SITE: $crate::faked::Site = $crate::faked::Site::new(
                "stub",
                module_path!(),
                concat!("stub ", file!(), ": ", stringify!($arg)),
            );
            $crate::faked::hit(&SITE);
        }
        $arg
    }};
}
/// A function winapi doesn't implement: report the call (the first few times, then at powers
/// of two), set ERROR_CALL_NOT_IMPLEMENTED and return `ret`, the function's failure value.
// Exported (at the crate root) for the split-out DLL crates (win32/winapi_misc).
#[macro_export]
macro_rules! unimplemented_call {
    ($name:expr, $ret:expr $(, $arg:expr)*) => {{
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 4 || n.is_power_of_two() {
            let args: &[u32] = &[$($arg),*];
            log::warn!(
                "unimplemented: {}({}) fails with {:#x} (call {})",
                $name,
                args.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", "),
                $ret,
                n + 1
            );
        }
        {
            static SITE: $crate::faked::Site =
                $crate::faked::Site::new("unimplemented", module_path!(), $name);
            $crate::faked::hit(&SITE);
        }
        $crate::last_error::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
        $ret
    }};
}
use runtime::{CPU, Context, EXEData, Mappings, Memory, Regs};
pub(crate) use stub;

/// 64-bit code's stack pointer (the low half: guest memory is below 4 GB). Only for
/// `ctx.cpu.long_mode()`, which is never true without the x64 feature.
#[inline(always)]
pub(crate) fn rsp(ctx: &Context) -> u32 {
    #[cfg(feature = "x64")]
    return ctx.cpu64.regs.rsp as u32;
    #[cfg(not(feature = "x64"))]
    {
        let _ = ctx;
        unreachable!()
    }
}

pub fn load(exe: &EXEData) -> Context {
    load_bits(exe, false)
}

/// `load` for a 64-bit (x86-64) program: 64-bit registers, stack and TEB (see x64/PLAN.md).
#[cfg(feature = "x64")]
pub fn load_x64(exe: &EXEData) -> Context {
    load_bits(exe, true)
}

/// With runtime's guest-dynamic, size the guest from the page's THESEUS_WASM_INITIAL (the wasm
/// memory's initial size, web/host.ts) before the guest memory is made. Otherwise nothing.
pub(crate) fn init_guest_size() {
    if runtime::GUEST_DYNAMIC {
        runtime::init_guest_size(
            host::env_var("THESEUS_WASM_INITIAL").and_then(|v| v.parse().ok()),
        );
    }
}

fn load_bits(exe: &EXEData, long_mode: bool) -> Context {
    host::init();
    runtime::set_tsc_source(|| host::host().time_ns());
    runtime::set_divide_error_hook(kernel32::seh_divide_error);
    runtime::set_illegal_instruction_hook(kernel32::seh_illegal_instruction);
    runtime::set_trap64_hook(kernel32::seh64_trap);
    program::hooks::install_all();
    crate::trace::init(&host::trace_spec());

    // Room for the program's image, its heaps and the flat pool games of this
    // era carve out for themselves.
    init_guest_size();
    let memory_size = (256 << 20).min(runtime::guest_size());
    let mut memory = Memory::leak_new(memory_size);

    kernel32::init_state(exe.image_base, exe.resources.clone());

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    mappings.set_limit(memory_size);
    (exe.init)(&mut regs, &mut memory, &mut mappings);
    cpu_info::init(&memory, exe.image_base); // the machine the program sees
    // The single-image loader has exactly one translated module. Its init registers lock
    // semantics before any kernel32 lock or diagnostic can choose a mode.
    crate::gil::note_translated_modules(1);
    crash::install();

    let mut lock = kernel32::lock();
    // The mappings the program declared have to reach the state, or every
    // later allocation hands out addresses the program is already using.
    *kernel32::mappings() = mappings;
    let mut ctx = Context::new(
        CPU::default(),
        lock.objects.add(kernel32::first_thread_object(1)).to_raw(),
        1,
        memory,
        // With the reserved builtins (reserved.rs), as program::run's.
        runtime::CodeMap::join([exe.blocks, reserved::BLOCKS]),
        exe.funcs,
    );
    runtime::interrupt::set_max_depth(crate::program::max_call_depth());
    interp::configure();
    interp::register_exe(&ctx.memory, exe.image_base);
    ctx.cpu.regs = regs;
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    lock.init_process(&mut ctx);
    drop(lock);
    // A child's console, copied from its parent's, as program::run's (kernel32/console_inherit.rs).
    kernel32::seed_inherited_console(&mut ctx);
    #[cfg(feature = "x64")]
    data_imports::bind(&mut ctx);
    ctx
}

pub fn start(ctx: &mut Context, exe: &EXEData) {
    assert!(!ctx.cpu.real_mode);
    crash::set_context(ctx);
    // Register the first thread's per-thread attention word and termination hooks, matching
    // `program::run`.
    // SAFETY: `ctx` stays pinned for the duration of `start`.
    let _attn = unsafe { runtime::interrupt::register_attention(ctx.thread_id, &ctx.attention) };
    runtime::interrupt::set_terminate_hook(|ctx| kernel32::is_terminated(ctx.thread_id));
    runtime::interrupt::set_on_terminated(|_| kernel32::stop_if_terminated());
    stuck::start();
    runtime::interrupt::set_spin_hook(|| {
        crate::trace::note_spin();
        crate::gil::spin();
    });
    assert!(
        crate::gil::mode_unselected(),
        "gil::mode() was selected before gil::install()"
    );
    crate::gil::install();
    kernel32::init_static_tls(ctx, &[exe.image_base]);
    kernel32::run_tls_callbacks(ctx, 1); // DLL_PROCESS_ATTACH
    #[cfg(not(target_family = "wasm"))]
    {
        if let Err(err) = host::stack::run_on_protected_stack(|| {
            let _stack_bounds = host::stack::active_stack_bounds()
                .map(|(lo, hi)| runtime::push_host_stack_bounds(lo, hi));
            ctx.call_guest(exe.entry_point, &[]);
        }) {
            log::warn!(
                "protected host stack unavailable ({err}); routing through bounded interpreter"
            );
            runtime::interrupt::set_max_depth(runtime::interrupt::max_depth().min(200));
            runtime::interp_api::set_force(vec![], vec![(0, u32::MAX)], None);
            ctx.call_guest(exe.entry_point, &[]);
        }
    }
    #[cfg(target_family = "wasm")]
    ctx.call_guest(exe.entry_point, &[]);
    // TODO: per Windows, we need to join any spawned threads here.
}

/// `run` for a 64-bit program (its main.rs calls this instead of `run`).
#[cfg(feature = "x64")]
pub fn run_x64(exe: &EXEData) {
    let mut ctx = load_x64(exe);
    start(&mut ctx, exe);
}

pub fn run(exe: &EXEData) {
    let mut ctx = load(exe);
    start(&mut ctx, exe);
}

/// The recorded runs of ticket 3625 (Wine 12, 32- and 64-bit: the probes doom30.c, undec.c and
/// more.c),
/// for the tests of winapi and of the split-out crates.
#[cfg(any(test, feature = "test-util"))]
pub mod recorded3625 {
    pub const DOOM: &str = include_str!("user32/testdata/doom30.wine.txt");
    pub const DOOM64: &str = include_str!("user32/testdata/doom30.w64.wine.txt");
    pub const UNDEC: &str = include_str!("user32/testdata/undec.wine.txt");
    pub const UNDEC64: &str = include_str!("user32/testdata/undec.w64.wine.txt");
    pub const MORE: &str = include_str!("user32/testdata/more.wine.txt");
    pub const MORE64: &str = include_str!("user32/testdata/more.w64.wine.txt");

    /// What follows "`label`: " on the `nth` line (from 0) that starts with it.
    #[track_caller]
    pub fn nth(text: &'static str, label: &str, nth: usize) -> &'static str {
        let found = text
            .lines()
            .filter_map(|l| l.strip_prefix(label)?.strip_prefix(": "))
            .nth(nth);
        match found {
            Some(rest) => rest,
            None => panic!("no row {label:?} number {nth}"),
        }
    }

    /// What follows "`label`: " on the first line that starts with it.
    #[track_caller]
    pub fn row(text: &'static str, label: &str) -> &'static str {
        nth(text, label, 0)
    }

    /// The picture under the row `label`: its 14 lines of 24 pixels.
    #[track_caller]
    pub fn picture(text: &'static str, label: &str) -> Vec<&'static str> {
        let mut lines = text.lines();
        let found = lines.any(|l| {
            l.strip_prefix(label)
                .is_some_and(|rest| rest.starts_with(": "))
        });
        assert!(found, "no row {label:?}");
        let rows: Vec<&'static str> = lines.take(14).map(str::trim).collect();
        assert!(
            rows.len() == 14 && rows.iter().all(|r| r.len() == 24),
            "no picture under {label:?}"
        );
        rows
    }
}

/// Unit tests that call builtins' wrappers: a thread context over a small guest memory, whose
/// only code is a return address (`RET`) for the wrappers to jump to.
// Also for the split-out crates' tests (feature test-util: deusex-web traces/winsplit/DESIGN.md).
#[cfg(any(test, feature = "test-util"))]
pub mod test_util {
    use runtime::{CPU, Cont, ContFn, Context, Memory};

    pub const RET: u32 = 0x1000;
    /// The initial stack pointer: the stack grows down from here.
    pub const STACK: u32 = 0x8000;

    /// RET's code. A call from the host (call_guest's cpu loop) ends when esp is back where it
    /// started; reached instead, RET means the stack didn't get back there (a test callback
    /// popped the wrong number of arguments), and nothing here ever moves esp again. It used to
    /// continue at itself, so the loop spun a core until something killed it (issue 2144: six
    /// own-process children, 6 h): fail the test with the stack's state instead.
    fn ret(ctx: &mut Context) -> Cont {
        panic!(
            "test_util RET reached at esp {:#x}: the guest stack is off (a test callback \
             popping the wrong number of arguments?), so the call from the host would never \
             return",
            ctx.cpu.regs.esp
        )
    }

    /// Guest callbacks for tests: each runs the thread's ON_CALLBACK with its address and the
    /// first five stack slots above the return address, then returns as its convention does.
    /// The set is complete, so branches never add to it (issue 0761: the callbacks each branch
    /// added here conflicted four times in one night): CALLBACK_0 ..= CALLBACK_8 are stdcall
    /// callbacks of that many arguments (they pop them), CALLBACK_C is a cdecl one (it pops only
    /// its return address), and CALLBACK_A and CALLBACK_B are two distinct stdcall callbacks of
    /// five arguments (as LPTIMECALLBACK), for tests that tell two callbacks apart. Their
    /// addresses come from callback_addr, below.
    pub const CALLBACK_A: u32 = 0x1100;
    pub const CALLBACK_B: u32 = 0x1200;
    pub const CALLBACK_C: u32 = 0x1400;
    pub const CALLBACK_0: u32 = callback_addr(0);
    pub const CALLBACK_1: u32 = callback_addr(1);
    pub const CALLBACK_2: u32 = callback_addr(2);
    pub const CALLBACK_3: u32 = callback_addr(3);
    pub const CALLBACK_4: u32 = callback_addr(4);
    pub const CALLBACK_5: u32 = callback_addr(5);
    pub const CALLBACK_6: u32 = callback_addr(6);
    pub const CALLBACK_7: u32 = callback_addr(7);
    pub const CALLBACK_8: u32 = callback_addr(8);
    /// The address of the stdcall callback of `n` arguments. 4, 1 and 3 keep the addresses they
    /// had before the set was made complete (0x1300, 0x1500, 0x1600); the rest are 0x2000 + n
    /// pages of 0x100.
    pub const fn callback_addr(n: u32) -> u32 {
        match n {
            4 => 0x1300,
            1 => 0x1500,
            3 => 0x1600,
            _ => 0x2000 + n * 0x100,
        }
    }
    /// A callback of 64-bit code (Win64: rcx, rdx, r8, r9): it leaves its four register
    /// arguments, 8 bytes each, at SEEN_64 (also for a thread without ON_CALLBACK), returns 1,
    /// and runs ON_CALLBACK (address CALLBACK_64, no stack slots), which may set rax instead.
    #[cfg(feature = "x64")]
    pub const CALLBACK_64: u32 = 0x1700;
    #[cfg(feature = "x64")]
    pub const SEEN_64: u32 = 0x3800;
    /// While set, a thread in the routine at CALLBACK_64 stays there (asleep, so others run).
    #[cfg(feature = "x64")]
    pub static HOLD_64: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    #[cfg(feature = "x64")]
    fn callback_64(ctx: &mut Context) -> Cont {
        let r = &ctx.cpu64.regs;
        let args = [r.rcx, r.rdx, r.r8, r.r9];
        for (k, v) in (0u32..).zip(args) {
            ctx.memory.write::<u64>(SEEN_64 + 8 * k, v);
        }
        while HOLD_64.load(std::sync::atomic::Ordering::SeqCst) {
            crate::kernel32::SleepEx(ctx, 1, false);
        }
        ctx.cpu64.regs.rax = 1;
        let mut f = ON_CALLBACK.with(|c| c.borrow_mut().take());
        if let Some(f) = f.as_mut() {
            f(ctx, CALLBACK_64, [0; 5]);
        }
        ON_CALLBACK.with(|c| *c.borrow_mut() = f);
        ctx.cpu64.regs.rsp += 8; // the return address (to the host)
        Cont(ret, 0)
    }
    pub type OnCallback = Box<dyn FnMut(&mut Context, u32, [u32; 5])>;
    thread_local! {
        pub static ON_CALLBACK: std::cell::RefCell<Option<OnCallback>> =
            const { std::cell::RefCell::new(None) };
    }
    fn callback_n(ctx: &mut Context, addr: u32, nargs: u32) -> Cont {
        let esp = ctx.cpu.regs.esp;
        let args = std::array::from_fn(|i| ctx.memory.read::<u32>(esp + 4 + 4 * i as u32));
        let mut f = ON_CALLBACK.with(|c| c.borrow_mut().take());
        if let Some(f) = f.as_mut() {
            f(ctx, addr, args);
        }
        ON_CALLBACK.with(|c| *c.borrow_mut() = f);
        ctx.cpu.regs.esp += 4 + 4 * nargs; // the return address (to the host) and the arguments
        Cont(ret, 0)
    }
    /// The callback at ADDR, popping NARGS arguments.
    fn callback_at<const ADDR: u32, const NARGS: u32>(ctx: &mut Context) -> Cont {
        callback_n(ctx, ADDR, NARGS)
    }
    fn return_from_x86(ctx: &mut Context) -> Cont {
        ctx.return_from_x86()
    }
    /// In address order, as the code map's binary-search fallback needs (issue 0767).
    static BLOCKS: &[(u32, ContFn)] = &[
        (RET, ret),
        (CALLBACK_A, callback_at::<CALLBACK_A, 5>),
        (CALLBACK_B, callback_at::<CALLBACK_B, 5>),
        (CALLBACK_4, callback_at::<CALLBACK_4, 4>),
        (CALLBACK_C, callback_at::<CALLBACK_C, 0>),
        (CALLBACK_1, callback_at::<CALLBACK_1, 1>),
        (CALLBACK_3, callback_at::<CALLBACK_3, 3>),
        #[cfg(feature = "x64")]
        (CALLBACK_64, callback_64),
        (CALLBACK_0, callback_at::<CALLBACK_0, 0>),
        (CALLBACK_2, callback_at::<CALLBACK_2, 2>),
        (CALLBACK_5, callback_at::<CALLBACK_5, 5>),
        (CALLBACK_6, callback_at::<CALLBACK_6, 6>),
        (CALLBACK_7, callback_at::<CALLBACK_7, 7>),
        (CALLBACK_8, callback_at::<CALLBACK_8, 8>),
        // Where host::call_guest's calls return to (as a program's code map has it): function
        // mode's enter_func looks the return address up.
        (runtime::RETURN_FROM_X86_ADDR32, return_from_x86),
    ];

    #[test]
    fn callbacks_are_distinct_and_pop_their_arguments() {
        let addrs: Vec<u32> = BLOCKS.iter().map(|b| b.0).collect();
        // Strictly increasing: in address order (issue 0767) and no two at one address.
        assert!(
            addrs.windows(2).all(|w| w[0] < w[1]),
            "BLOCKS not in strictly increasing address order: {addrs:x?}"
        );
        for n in 0..=8u32 {
            let mut ctx = context();
            push_call(&mut ctx, &[1, 2, 3, 4, 5, 6, 7, 8][..n as usize]);
            let before = ctx.cpu.regs.esp;
            let (_, f) = BLOCKS.iter().find(|b| b.0 == callback_addr(n)).unwrap();
            f(&mut ctx);
            assert_eq!(ctx.cpu.regs.esp, before + 4 + 4 * n, "CALLBACK_{n}");
        }
        let mut ctx = context();
        push_call(&mut ctx, &[1, 2]);
        let before = ctx.cpu.regs.esp;
        let (_, f) = BLOCKS.iter().find(|b| b.0 == CALLBACK_C).unwrap();
        f(&mut ctx);
        assert_eq!(
            ctx.cpu.regs.esp,
            before + 4,
            "CALLBACK_C pops only its return address"
        );
    }

    pub fn context() -> Context {
        context_with(0x10000)
    }

    /// `context()` with `size` bytes of guest memory: past 0x10000, an address isn't taken for
    /// an atom or a resource id (MAKEINTATOM) by the functions that take either. (The same as
    /// main's context_with; both names are in use.)
    pub fn context_of(size: usize) -> Context {
        context_with(size)
    }

    /// context() over `size` bytes of guest memory (tests whose builtins allocate more, such as
    /// the wtrace replay's DirectDraw and Direct3D objects).
    pub fn context_with(size: usize) -> Context {
        // Builtins may reach the host (winmm's timers read its clock): headless, with SDL's
        // dummy drivers, so a test never opens a window or audio device on the desktop.
        static HEADLESS: std::sync::Once = std::sync::Once::new();
        HEADLESS.call_once(|| unsafe {
            envvar::set_var("THESEUS_HEADLESS", "1");
            std::env::set_var("SDL_VIDEODRIVER", "dummy");
            std::env::set_var("SDL_AUDIODRIVER", "dummy");
        });
        crate::trace::init("");
        let mut mem = Memory::leak_new(size);
        mem.null_page = false;
        let mut ctx = Context::new(
            CPU::default(),
            0,
            1,
            mem,
            runtime::CodeMap::made(BLOCKS),
            runtime::CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = STACK;
        ctx
    }

    /// A call from 64-bit code through a builtin's Win64 wrapper (`<name>_win64`), as translated
    /// code makes it: the first four arguments in rcx, rdx, r8, r9, the others in 8-byte slots
    /// above the 32 bytes of shadow space, the return address (RET) at [rsp]; rax is returned.
    /// The context is a 64-bit program's from here on (long_mode).
    #[cfg(feature = "x64")]
    pub fn call_win64(ctx: &mut Context, wrapper: fn(&mut Context) -> Cont, args: &[u64]) -> u64 {
        ctx.cpu.long_mode = true;
        let slots = args.len().max(4) as u32;
        // rsp is 16-byte aligned at a call, so 8 off a multiple of 16 at the callee's entry.
        let sp = ((STACK - 8 * slots) & !15) - 8;
        ctx.memory.write::<u64>(sp, RET as u64);
        for k in 0..slots {
            let value = args.get(k as usize).copied().unwrap_or(0);
            match k {
                0 => ctx.cpu64.regs.rcx = value,
                1 => ctx.cpu64.regs.rdx = value,
                2 => ctx.cpu64.regs.r8 = value,
                3 => ctx.cpu64.regs.r9 = value,
                _ => ctx.memory.write::<u64>(sp + 8 + 8 * k, value),
            }
        }
        ctx.cpu64.regs.rsp = sp as u64;
        // (The Cont back to RET isn't run: RET is for a stack that went wrong.)
        wrapper(ctx);
        assert_eq!(
            ctx.cpu64.regs.rsp,
            sp as u64 + 8,
            "a Win64 wrapper pops its return address only"
        );
        ctx.cpu64.regs.rax
    }

    /// This thread's CPU time (user and system). A test's bound on how long a computation of
    /// its own takes goes on this, not the wall clock: a loaded machine (buildq: nice 10,
    /// CPUWeight=1) that deschedules the thread, or quiet.sh freezing the slice, adds wall time
    /// but no CPU time (issue 2569).
    #[cfg(unix)]
    pub fn thread_cpu_time() -> std::time::Duration {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid timespec to fill; every unix has CLOCK_THREAD_CPUTIME_ID.
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    }

    /// Run `f` in a test process of its own, this test (`test`: its path, as
    /// `concat!(module_path!(), "::name")` gives it) alone in it: for tests of global state
    /// (user32's window and input, d3d9's device, dsound's buffers) or of code that reaches the
    /// host, which belongs to the first thread that used it (SDL is single-threaded), where the
    /// other tests' threads would interfere. Headless, as context().
    pub fn in_own_process(test: &str, f: impl FnOnce()) {
        in_own_process_output(test, f);
    }

    /// in_own_process, returning the child's output (stdout then stderr; empty in the child).
    pub fn in_own_process_output(test: &str, f: impl FnOnce()) -> String {
        let Some((out, elapsed)) = own_process_timed(test, None, f) else {
            return String::new();
        };
        let result = own_process_result(test, &out, elapsed);
        assert!(
            result.is_ok(),
            "{}",
            result.as_ref().err().map_or("", String::as_str)
        );
        result.unwrap_or_default()
    }

    /// As in_own_process, with settings in place before the child's first clock or
    /// configuration read. Leave the parent's environment and other tests alone.
    #[cfg(test)]
    pub(crate) fn in_own_process_with_env(test: &str, vars: &[(&str, &str)], f: impl FnOnce()) {
        if own_process_child(test, f) {
            return;
        }
        let mut cmd = own_process_command(test, None);
        for &(key, value) in vars {
            for other in envvar::other_names(key) {
                cmd.env_remove(other);
            }
            cmd.env(key, value);
        }
        let start = std::time::Instant::now();
        let out = cmd.output().unwrap();
        own_process_result(test, &out, start.elapsed()).unwrap_or_else(|e| panic!("{e}"));
    }

    /// own_process, with how long the child took (None in the child).
    pub(crate) fn own_process_timed(
        test: &str,
        timeout: Option<u64>,
        f: impl FnOnce(),
    ) -> Option<(std::process::Output, std::time::Duration)> {
        let start = std::time::Instant::now();
        let out = own_process(test, timeout, f)?;
        Some((out, start.elapsed()))
    }

    /// A finished own-process child's output (stdout then stderr) if it passed, else the
    /// failure message: how the child ended and when, then its output (issue 2311: 35 children
    /// went silent with no panic or watchdog line, and the bare assert hid whether a signal
    /// ended them).
    pub(crate) fn own_process_result(
        test: &str,
        out: &std::process::Output,
        elapsed: std::time::Duration,
    ) -> Result<String, String> {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let passed = text.contains("1 passed");
        if out.status.success() && passed {
            return Ok(text);
        }
        Err(format!(
            "{test}, in its own process: {} after {:.1} s\n{text}",
            own_process_ending(&out.status, passed),
            elapsed.as_secs_f64()
        ))
    }

    /// How an own-process child ended, for a failure message: its exit code, or the signal
    /// that ended it (by name for the ones the watchdog, the kernel's limits and the OOM killer
    /// send), and whether it dumped core.
    pub(crate) fn own_process_ending(status: &std::process::ExitStatus, passed: bool) -> String {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(sig) = status.signal() {
                let name = match sig {
                    libc::SIGKILL => "SIGKILL",
                    libc::SIGABRT => "SIGABRT",
                    libc::SIGALRM => "SIGALRM",
                    libc::SIGXCPU => "SIGXCPU",
                    libc::SIGSEGV => "SIGSEGV",
                    libc::SIGBUS => "SIGBUS",
                    libc::SIGILL => "SIGILL",
                    libc::SIGFPE => "SIGFPE",
                    libc::SIGTERM => "SIGTERM",
                    libc::SIGPIPE => "SIGPIPE",
                    libc::SIGTRAP => "SIGTRAP",
                    _ => "?",
                };
                let core = if status.core_dumped() {
                    ", core dumped"
                } else {
                    ""
                };
                return format!("killed by signal {sig} ({name}{core})");
            }
        }
        match status.code() {
            Some(0) if !passed => "exited 0 without \"1 passed\"".to_string(),
            Some(code) => format!("exited with code {code}"),
            None => format!("ended with status {status}"),
        }
    }

    const OWN_PROCESS_VAR: &str = "THESEUS_OWN_PROCESS_TEST";

    /// Whether this is an own-process test child (in_own_process): kernel32::init_state's
    /// guard (issue 2678) refuses to reset process-wide state anywhere else.
    pub(crate) fn is_own_process_child() -> bool {
        envvar::var(OWN_PROCESS_VAR).is_ok()
    }
    const OWN_PROCESS_TIMEOUT_VAR: &str = "THESEUS_OWN_PROCESS_TIMEOUT";
    /// How long past the watchdog thread's limit the kernel's timers end a child.
    const OWN_PROCESS_GRACE: u64 = 5;

    /// The parent's pid, for the child to tell whether it's still there.
    const OWN_PROCESS_PARENT_VAR: &str = "THESEUS_OWN_PROCESS_PARENT";

    /// In the child (THESEUS_OWN_PROCESS_TEST names `test`): bound it, run `f`, None. In the
    /// parent: run `test` in a child, with THESEUS_OWN_PROCESS_TIMEOUT `timeout` if given (else
    /// the caller's), and return how it went.
    fn own_process(
        test: &str,
        timeout: Option<u64>,
        f: impl FnOnce(),
    ) -> Option<std::process::Output> {
        if own_process_child(test, f) {
            return None;
        }
        Some(own_process_command(test, timeout).output().unwrap())
    }

    /// If this process is `test`'s own-process child: bound it, run `f`, true.
    fn own_process_child(test: &str, f: impl FnOnce()) -> bool {
        let test = test.strip_prefix("winapi::").unwrap_or(test);
        if envvar::var(OWN_PROCESS_VAR).as_deref() != Ok(test) {
            return false;
        }
        #[cfg(target_os = "linux")]
        die_with_parent();
        // A bounded wait: a child that hangs (a guest callback popping the wrong number of
        // arguments loops forever) ends itself and fails the test instead of holding a build
        // slot.
        // THESEUS_OWN_PROCESS_TIMEOUT: the limit in seconds (300; 0 for none), for a loaded
        // host.
        let secs = envvar::var(OWN_PROCESS_TIMEOUT_VAR)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(300);
        if secs != 0 {
            own_process_watchdog(secs);
        }
        f();
        true
    }

    /// The command that runs `test` as an own-process child.
    fn own_process_command(test: &str, timeout: Option<u64>) -> std::process::Command {
        let test = test.strip_prefix("winapi::").unwrap_or(test);
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        // The child reads UTSUSHI_X before THESEUS_X (envvar): an exported UTSUSHI_X mustn't
        // shadow what's set here.
        let timeout = timeout.map(|t| t.to_string());
        let parent = std::process::id().to_string();
        let vars = [
            (OWN_PROCESS_VAR, Some(test)),
            ("THESEUS_HEADLESS", Some("1")),
            (OWN_PROCESS_PARENT_VAR, Some(parent.as_str())),
            (OWN_PROCESS_TIMEOUT_VAR, timeout.as_deref()),
        ];
        for (k, v) in vars {
            let Some(v) = v else { continue };
            for other in envvar::other_names(k) {
                cmd.env_remove(other);
            }
            cmd.env(k, v);
        }
        // (--include-ignored: the parent may be an ignored test that was asked for.)
        cmd.args([
            test,
            "--exact",
            "--include-ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy");
        cmd
    }

    /// In an own-process child: SIGKILL when the parent's thread that spawned this process ends
    /// (issue 2144: six children spun on for 6 h after their cargo test was gone). That thread
    /// waits for the child in output(), so it can't end first by itself. Set here, not in a
    /// pre_exec: that forces fork() over posix_spawn, and a test process's leaked guest
    /// memories make fork fail with ENOMEM. A parent gone before the prctl sends no signal,
    /// so that case ends here.
    #[cfg(target_os = "linux")]
    fn die_with_parent() {
        // SAFETY: plain syscalls on this process.
        unsafe {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                own_process_note(
                    "in_own_process: PR_SET_PDEATHSIG failed; the child may outlive its parent",
                );
            }
            let parent = envvar::var(OWN_PROCESS_PARENT_VAR)
                .ok()
                .and_then(|p| p.parse::<i32>().ok());
            if parent.is_some_and(|p| p != libc::getppid()) {
                let _ = std::io::Write::write_all(
                    &mut std::io::stderr(),
                    b"in_own_process: the parent is gone; exiting\n",
                );
                libc::_exit(1);
            }
        }
    }

    /// A line on stderr that can't panic (stderr may be a pipe nobody reads: issue 2144).
    fn own_process_note(msg: &str) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{msg}");
    }

    /// End this own-process child `secs` seconds from now, whatever the test does meanwhile.
    /// A thread says why and aborts; issue 2144: its eprintln! panicked on the broken pipe its
    /// parent left (SIGPIPE is ignored, so the write failed with EPIPE), the thread ended and
    /// abort never ran, so the children spun on for 6 h. Its write now can't end it, and the
    /// kernel ends the process even if the thread never gets there (stuck on a lock the test
    /// holds, say): SIGALRM, at its default action (terminate), OWN_PROCESS_GRACE seconds
    /// later, and a CPU-time limit (SIGXCPU, then SIGKILL) for a spin that outlives both.
    fn own_process_watchdog(secs: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "in_own_process: test still running after {secs} s, aborting"
            );
            std::process::abort();
        });
        #[cfg(unix)]
        {
            let alarm = secs.saturating_add(OWN_PROCESS_GRACE);
            // RLIMIT_CPU counts the CPU time of all the process's threads together: four cores
            // busy for the whole limit, then the grace, so a busy test isn't cut short.
            let cpu = secs.saturating_mul(4).saturating_add(OWN_PROCESS_GRACE);
            // SAFETY: plain syscalls on this process; getrlimit writes one rlimit.
            unsafe {
                libc::signal(libc::SIGALRM, libc::SIG_DFL);
                libc::alarm(u32::try_from(alarm).unwrap_or(u32::MAX));
                // An unprivileged process can't raise its hard limit: stay within it.
                let mut cur = libc::rlimit {
                    rlim_cur: libc::RLIM_INFINITY,
                    rlim_max: libc::RLIM_INFINITY,
                };
                if libc::getrlimit(libc::RLIMIT_CPU, &mut cur) != 0 {
                    own_process_note("in_own_process: getrlimit(RLIMIT_CPU) failed");
                }
                let hard_cap = cur.rlim_max;
                let soft = (cpu as libc::rlim_t).min(hard_cap);
                let hard = (cpu.saturating_add(OWN_PROCESS_GRACE) as libc::rlim_t).min(hard_cap);
                let lim = libc::rlimit {
                    rlim_cur: soft,
                    rlim_max: hard,
                };
                if libc::setrlimit(libc::RLIMIT_CPU, &lim) != 0 {
                    own_process_note(
                        "in_own_process: setrlimit(RLIMIT_CPU) failed: no CPU-time limit",
                    );
                }
            }
        }
    }

    /// The kernel timer ends a hung own-process child whose watchdog thread can't (issue 2144):
    /// the test holds stderr's lock, so the thread's message never gets written and its abort
    /// never runs; SIGALRM ends the child within the limit and its grace.
    #[cfg(unix)]
    #[test]
    fn own_process_hang_ends_by_alarm() {
        use std::os::unix::process::ExitStatusExt;
        let start = std::time::Instant::now();
        let Some(out) = own_process(
            concat!(module_path!(), "::own_process_hang_ends_by_alarm"),
            Some(1),
            || {
                let _held = std::io::stderr().lock();
                loop {
                    std::hint::spin_loop();
                }
            },
        ) else {
            return;
        };
        assert_eq!(out.status.signal(), Some(libc::SIGALRM), "{out:?}");
        // Loose: gates run at the idle weight, and quiet.sh may freeze them; the signal is the proof.
        assert!(start.elapsed() < std::time::Duration::from_secs(120));
    }

    /// Issue 2144's case: the child's stderr has no reader (its parent gone), so the watchdog's
    /// message fails with EPIPE; the thread still aborts, at the limit.
    #[cfg(unix)]
    #[test]
    fn own_process_hang_with_broken_stderr_aborts() {
        use std::os::unix::process::ExitStatusExt;
        let start = std::time::Instant::now();
        let Some(out) = own_process(
            concat!(
                module_path!(),
                "::own_process_hang_with_broken_stderr_aborts"
            ),
            Some(1),
            || {
                let mut fds = [0; 2];
                // SAFETY: a pipe whose read end is closed, onto fd 2.
                unsafe {
                    assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
                    libc::close(fds[0]);
                    libc::dup2(fds[1], 2);
                    // Only the thread may end this one: no kernel timer.
                    libc::alarm(0);
                }
                loop {
                    std::hint::spin_loop();
                }
            },
        ) else {
            return;
        };
        assert_eq!(out.status.signal(), Some(libc::SIGABRT), "{out:?}");
        // A hang guard only (issue 2569): the signal is the proof; loose, as gates run at the
        // idle weight and quiet.sh may freeze them.
        assert!(start.elapsed() < std::time::Duration::from_secs(120));
    }

    /// A callback that pops the wrong number of arguments fails the test at RET (issue 2144's
    /// spin): exit 101 with RET's message, not a hang (which the 30 s limit would end by a
    /// signal).
    #[cfg(unix)]
    #[test]
    fn own_process_unbalanced_callback_fails_at_ret() {
        let Some(out) = own_process(
            concat!(
                module_path!(),
                "::own_process_unbalanced_callback_fails_at_ret"
            ),
            Some(30),
            || {
                let mut ctx = context();
                let f = ctx.try_indirect32(CALLBACK_0).unwrap();
                // CALLBACK_0 pops no arguments: given one, esp stays 4 short of the caller's.
                ctx.call_guest(f, &[7]);
            },
        ) else {
            return;
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(101), "{out:?}");
        assert!(text.contains("RET reached"), "{text}");
    }

    /// The CPU-time limit ends a spin that neither the watchdog thread (stderr's lock held) nor
    /// the alarm (cancelled) can: SIGXCPU.
    #[cfg(unix)]
    #[test]
    fn own_process_spin_ends_by_cpu_limit() {
        use std::os::unix::process::ExitStatusExt;
        let Some(out) = own_process(
            concat!(module_path!(), "::own_process_spin_ends_by_cpu_limit"),
            Some(1),
            || {
                let _held = std::io::stderr().lock();
                // SAFETY: cancels this process's alarm.
                unsafe { libc::alarm(0) };
                // Bounded by CPU time (not wall time, which an idle-weight run stretches): well
                // past the limit (1 s x 4 + grace, hard + grace), the body returns, and a child
                // that gets that far without SIGXCPU exits 0 and fails the test, not hangs.
                let cpu_secs = || {
                    let mut t = libc::timespec {
                        tv_sec: 0,
                        tv_nsec: 0,
                    };
                    // SAFETY: fills one timespec.
                    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
                    t.tv_sec
                };
                while cpu_secs() < 60 {
                    std::hint::spin_loop();
                }
            },
        ) else {
            return;
        };
        assert_eq!(out.status.signal(), Some(libc::SIGXCPU), "{out:?}");
    }

    /// A child whose parent is already gone (its pid isn't THESEUS_OWN_PROCESS_PARENT) exits
    /// before the test body: no PDEATHSIG would ever come.
    #[cfg(target_os = "linux")]
    #[test]
    fn own_process_child_exits_when_its_parent_is_gone() {
        let test = concat!(
            module_path!(),
            "::own_process_child_exits_when_its_parent_is_gone"
        );
        if own_process_child(test, || println!("BODY RAN")) {
            return;
        }
        // Not our pid: as a child reparented to init or a subreaper sees it.
        let out = own_process_command(test, None)
            .env(OWN_PROCESS_PARENT_VAR, (std::process::id() + 1).to_string())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains("the parent is gone"), "{text}");
        assert!(!text.contains("BODY RAN"), "{text}");
    }

    /// An own-process child is killed when the thread that spawned it goes (issue 2144:
    /// own-process children outlived their cargo test by 6 h).
    #[cfg(target_os = "linux")]
    #[test]
    fn own_process_child_dies_with_its_parent() {
        use std::io::BufRead;
        use std::os::unix::process::ExitStatusExt;
        let test = concat!(module_path!(), "::own_process_child_dies_with_its_parent");
        if own_process_child(test, || {
            println!("\nPDEATHSIG armed");
            std::thread::sleep(std::time::Duration::from_secs(120));
        }) {
            return;
        }
        let start = std::time::Instant::now();
        // The spawning thread waits until the child has armed its signal, then ends.
        let mut child = std::thread::spawn(move || {
            let mut child = own_process_command(test, None)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let out = std::io::BufReader::new(child.stdout.take().unwrap());
            for line in out.lines() {
                // libtest's "test ... " has no newline yet: the mark starts its own line.
                if line.unwrap() == "PDEATHSIG armed" {
                    break;
                }
            }
            child
        })
        .join()
        .unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");
        // A hang guard only (issue 2569): the signal is the proof; loose, as gates run at the
        // idle weight and quiet.sh may freeze them.
        assert!(start.elapsed() < std::time::Duration::from_secs(100));
    }

    /// How long a test's threads wait for each other before it has failed.
    #[cfg(test)]
    pub(crate) const THREADS_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

    /// A thread of the program: it has its turn, or in parallel mode runs without the global lock.
    #[cfg(test)]
    pub(crate) fn guest_thread(
        body: impl FnOnce() + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let ticket = crate::gil::thread_created();
        std::thread::spawn(move || {
            if crate::gil::parallel() {
                body();
                crate::gil::thread_failed(ticket);
            } else {
                crate::gil::thread_body(ticket, body);
            }
        })
    }

    /// Ends the process if it isn't dropped in time: the threads of a deadlock never come back.
    #[cfg(test)]
    pub(crate) struct Watchdog(std::sync::Arc<std::sync::atomic::AtomicBool>);

    #[cfg(test)]
    impl Watchdog {
        pub(crate) fn new(what: &'static str) -> Self {
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let watched = done.clone();
            std::thread::spawn(move || {
                let end = std::time::Instant::now() + THREADS_LIMIT;
                while !watched.load(std::sync::atomic::Ordering::SeqCst) {
                    if std::time::Instant::now() > end {
                        eprintln!("{what}: not done after {THREADS_LIMIT:?}, a deadlock");
                        std::process::exit(101);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
            Watchdog(done)
        }
    }

    #[cfg(test)]
    impl Drop for Watchdog {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Push a stdcall/cdecl call's arguments (in order) and the return address, as a caller
    /// would before jumping to the builtin.
    pub fn push_call(ctx: &mut Context, args: &[u32]) {
        for &a in args.iter().rev() {
            ctx.cpu.regs.esp -= 4;
            ctx.memory.write::<u32>(ctx.cpu.regs.esp, a);
        }
        ctx.cpu.regs.esp -= 4;
        ctx.memory.write::<u32>(ctx.cpu.regs.esp, RET);
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use runtime::Cont;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn start_registers_attention_and_protected_stack() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::start_registers_attention_and_protected_stack"
            ),
            start_registers_attention_and_protected_stack_body,
        );
    }

    fn start_registers_attention_and_protected_stack_body() {
        static RAN: AtomicBool = AtomicBool::new(false);
        fn entry(ctx: &mut Context) -> Cont {
            RAN.store(true, Ordering::Relaxed);
            // `start` must have registered this thread's attention word so timer signals land.
            assert!(
                runtime::interrupt::signal_thread(ctx.thread_id, runtime::interrupt::ATTN_TIMER,),
                "start() must register the main thread's attention word"
            );
            assert_ne!(
                ctx.attention.swap(0, Ordering::AcqRel) & runtime::interrupt::ATTN_TIMER,
                0
            );
            #[cfg(target_os = "linux")]
            {
                assert!(
                    host::stack::is_protected(),
                    "start() must run the entry point on a protected host stack on Linux"
                );
                // H446 / H474: `start()` must have pushed the switched stack's bounds via
                // `runtime::push_host_stack_bounds` before entering the trampoline so that
                // `host_stack_floor` budgets the 256 MiB protected stack (not the 512 KiB
                // fallback): recursing >1.25 MiB must never trip `ctx.host_stack_low()`.
                assert_ne!(
                    ctx.host_stack_floor, 0,
                    "start() trampoline must arm host_stack_floor on the protected stack"
                );
                let refusals_before = runtime::host_stack_floor_refusals();
                #[inline(never)]
                fn deep(ctx: &mut Context, n: u32) -> bool {
                    let mut pad = [0u8; 4096];
                    std::hint::black_box(&mut pad);
                    if ctx.host_stack_low() {
                        return false;
                    }
                    if n == 0 {
                        return true;
                    }
                    deep(ctx, n - 1)
                }
                assert!(
                    deep(ctx, 320),
                    "H446/H474: >1 MiB recursion on start()'s protected stack must not trip host_stack_low()"
                );
                assert_eq!(
                    runtime::host_stack_floor_refusals(),
                    refusals_before,
                    "H446/H474: >1 MiB recursion on start()'s protected stack must produce 0 floor refusals"
                );
            }
            let ret = ctx.pop32();
            ctx.indirect32(ret)
        }

        kernel32::init_state(0, 0..0);
        crate::gil::note_translated_modules(1);
        let mut ctx = crate::test_util::context();
        ctx.blocks = runtime::CodeMap::made(&[(
            runtime::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as runtime::ContFn,
        )]);
        let exe = EXEData {
            image_base: 0,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: Cont(entry, 0),
        };
        start(&mut ctx, &exe);
        assert!(RAN.load(Ordering::Relaxed));
        // Registration guard must have dropped when `start` returned.
        assert!(!runtime::interrupt::signal_thread(
            ctx.thread_id,
            runtime::interrupt::ATTN_TIMER
        ));
    }
}
