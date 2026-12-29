//! Hook slots: what the core's diagnostics and scheduling (bot, crash, idle, pace, memstat, ucdiff,
//! stall, gil, com) ask of the DLLs above them (kernel32, heap, winmm, user32, dsound, d3d9). The
//! program fills every slot once, before anything runs (program::hooks::install_all), so these
//! modules name no DLL module and can sit below the DLLs in a crate of their own (deusex-web
//! traces/crate-split-map.md, step C2). A slot is a plain fn pointer: one struct, so a slot the
//! program doesn't fill doesn't compile.

use std::ops::Range;
use std::sync::OnceLock;

use runtime::{Context, Mappings, Memory};

use crate::gil::lock_audit::RankedMutexGuard;

/// One heap's numbers, for memstat: heap::Heap's stats (size, free, top), segments (range, free
/// bytes), big blocks' ranges and (count, bytes), with its address and description.
pub struct HeapStat {
    pub addr: u32,
    pub desc: String,
    pub stats: (u32, u32, u32),
    pub segments: Vec<(Range<u32>, u32)>,
    pub big_ranges: Vec<Range<u32>>,
    pub big_blocks: (usize, u32),
}

/// A thread object's state, for bot's `threads`.
pub struct ThreadObject {
    pub id: u32,
    pub exit_code: Option<u32>,
    pub suspend: u32,
}

/// The slots. Each says whose function fills it.
pub struct Hooks {
    /// kernel32: this thread holds a critical section.
    pub in_critical_section: fn() -> bool,
    /// kernel32: this thread's suspend count is above 0 (None: not a known thread).
    pub own_suspended: fn() -> Option<bool>,
    /// kernel32: this thread is suspended (and waits here until resumed).
    pub self_suspended: fn() -> bool,
    /// kernel32: a thread another one terminated stops here.
    pub stop_if_terminated: fn(),
    /// kernel32: ExitProcess.
    pub exit_process: fn(&mut Context, u32) -> u32,
    /// kernel32: the process's guest mappings.
    pub mappings: fn() -> RankedMutexGuard<Mappings>,
    /// kernel32: the address registered for a function with register_export, if any.
    pub lookup_export: fn(&str, &str) -> Option<u32>,
    /// kernel32: allocate from the process heap.
    pub process_heap_alloc: fn(&mut Memory<'_>, u32) -> u32,
    /// kernel32: each thread object's id, exit code and suspend count.
    pub thread_objects: fn() -> Vec<ThreadObject>,
    /// kernel32 and heap: the process heap, then the other heaps, by address.
    pub heaps: fn() -> Vec<HeapStat>,
    /// heap: the pool of freed big blocks (bytes, ranges).
    pub heap_pool_stats: fn() -> (u32, usize),
    /// user32: the last messages, as JSON.
    pub recent_messages_json: fn() -> String,
    /// user32: the pixel a scripted wait looks for.
    pub script_pixel_wanted: fn() -> Option<(u32, u32)>,
    /// user32: queue scripted input.
    pub script_push: fn(&str),
    /// user32: frames presented so far.
    pub frames: fn() -> u64,
    /// user32: the calling thread's queue (wake bits, changed bits), GetQueueStatus's two halves.
    pub queue_bits: fn(&Context) -> (u32, u32),
    /// d3d9: memstat's lines.
    pub d3d9_memstat: fn() -> Vec<String>,
}

/// GetQueueStatus/MsgWaitForMultipleObjects' "any input" mask, for testing queue_bits' wake bits
/// here without naming user32 (program/hooks.rs checks it equals user32's).
// Wine: include/winuser.h QS_ALLINPUT (QS_ALLEVENTS | QS_SENDMESSAGE, with QS_TOUCH and QS_POINTER).
pub(crate) const QS_ALLINPUT: u32 = 0x1cff;

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Fill the slots (program::hooks::install_all). Once: a second call keeps the first set.
pub fn install(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

/// The slots. A test (this crate's, or one built with test-util) gets the program's set without a
/// program start. Otherwise a use before install_all is a startup bug: say so and stop.
fn get() -> &'static Hooks {
    #[cfg(any(test, feature = "test-util"))]
    {
        HOOKS.get_or_init(crate::program::hooks::all)
    }
    #[cfg(not(any(test, feature = "test-util")))]
    {
        match HOOKS.get() {
            Some(h) => h,
            None => {
                // Not log::error!: the logger is installed by host::init, right before install_all
                // at both call sites, so a use this early always predates it and the line would
                // vanish (issue 2441). Straight to stderr, as own_process_watchdog does (lib.rs).
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr(),
                    "hooks: used before program::hooks::install_all (startup-order bug), aborting"
                );
                std::process::abort()
            }
        }
    }
}

pub fn in_critical_section() -> bool {
    (get().in_critical_section)()
}

pub fn own_thread_suspended() -> Option<bool> {
    (get().own_suspended)()
}

pub fn self_suspended() -> bool {
    (get().self_suspended)()
}

pub fn stop_if_terminated() {
    (get().stop_if_terminated)()
}

pub fn exit_process(ctx: &mut Context, code: u32) -> u32 {
    (get().exit_process)(ctx, code)
}

pub fn mappings() -> RankedMutexGuard<Mappings> {
    (get().mappings)()
}

pub fn lookup_export(dll: &str, func: &str) -> Option<u32> {
    (get().lookup_export)(dll, func)
}

pub fn process_heap_alloc(mem: &mut Memory<'_>, size: u32) -> u32 {
    (get().process_heap_alloc)(mem, size)
}

pub fn thread_objects() -> Vec<ThreadObject> {
    (get().thread_objects)()
}

pub fn heaps() -> Vec<HeapStat> {
    (get().heaps)()
}

pub fn heap_pool_stats() -> (u32, usize) {
    (get().heap_pool_stats)()
}

pub fn recent_messages_json() -> String {
    (get().recent_messages_json)()
}

pub fn script_pixel_wanted() -> Option<(u32, u32)> {
    (get().script_pixel_wanted)()
}

pub fn script_push(text: &str) {
    (get().script_push)(text)
}

pub fn frames() -> u64 {
    (get().frames)()
}

pub fn queue_bits(ctx: &Context) -> (u32, u32) {
    (get().queue_bits)(ctx)
}

pub fn d3d9_memstat() -> Vec<String> {
    (get().d3d9_memstat)()
}

/// Playback audio device constants shared between `dxdiagn` (core) and `dsound` (leaf crate).
pub const AUDIO_PLAYBACK_DEVICE: [u8; 16] = [
    0x1d, 0x6a, 0x31, 0x40, 0x5b, 0x60, 0x11, 0xd6, 0x87, 0xc6, 0x00, 0x80, 0xad, 0x00, 0x02, 0xfe,
];
pub const AUDIO_DEVICE_NAME: &str = "Speakers";
pub const AUDIO_DEVICE_MODULE: &str = "{0.0.0.00000000}.{40316a1d-605b-d611-87c6-0080ad0002fe}";

/// Leaf-crate DirectSound hooks registered by `winapi_dsound` (at startup via `winapi_facade`,
/// and on first `dsound` use). When unset (no DirectSound buffer exists), pumping is a no-op,
/// `dsound_next_mix_in` returns `None`, and `dsound_bot_report` returns an empty buffer list.
struct DsoundHooks {
    pump: fn(&mut Context),
    wait_pump: fn(&mut Context),
    next_mix_in: fn() -> Option<u32>,
    bot_report: fn() -> String,
}

static DSOUND_HOOKS: OnceLock<DsoundHooks> = OnceLock::new();

/// Install DirectSound's pump, wait_pump, next_mix_in, and bot_report callbacks. Idempotent.
pub fn install_dsound(
    pump: fn(&mut Context),
    wait_pump: fn(&mut Context),
    next_mix_in: fn() -> Option<u32>,
    bot_report: fn() -> String,
) {
    let _ = DSOUND_HOOKS.set(DsoundHooks {
        pump,
        wait_pump,
        next_mix_in,
        bot_report,
    });
}

pub fn dsound_pump(ctx: &mut Context) {
    if let Some(h) = DSOUND_HOOKS.get() {
        (h.pump)(ctx);
    }
}

pub fn dsound_wait_pump(ctx: &mut Context) {
    if let Some(h) = DSOUND_HOOKS.get() {
        (h.wait_pump)(ctx);
    }
}

pub fn dsound_next_mix_in() -> Option<u32> {
    DSOUND_HOOKS.get().and_then(|h| (h.next_mix_in)())
}

pub fn dsound_bot_report() -> String {
    match DSOUND_HOOKS.get() {
        Some(h) => (h.bot_report)(),
        None => format!(
            "{{\"vms\":{},\"released_dropped\":0,\"buffers\":[]}}",
            host::vclock::elapsed_ns()
                .checked_div(1_000_000)
                .unwrap_or(0),
        ),
    }
}

/// Leaf-crate DirectInput hooks registered by `dinput` (at startup via `winapi_facade`, and on
/// first `dinput` use). When unset (no DirectInput device acquired), `dinput_notify` is a no-op
/// and `dinput_event_mapped` returns `true` (matching `dinput`'s unacquired `*_EVENTS_OPEN`
/// default).
static DINPUT_NOTIFY: OnceLock<fn(bool)> = OnceLock::new();
static DINPUT_EVENT_MAPPED: OnceLock<fn(bool, u32) -> bool> = OnceLock::new();

/// Install DirectInput's `notify` and `event_mapped` callbacks. Idempotent.
pub fn install_dinput(notify: fn(bool), event_mapped: fn(bool, u32) -> bool) {
    let _ = DINPUT_NOTIFY.set(notify);
    let _ = DINPUT_EVENT_MAPPED.set(event_mapped);
}

/// Notify DirectInput that keyboard (`keyboard == true`) or mouse (`keyboard == false`) state
/// changed in `user32`.
pub fn dinput_notify(keyboard: bool) {
    if let Some(f) = DINPUT_NOTIFY.get() {
        f(keyboard);
    }
}

/// Whether buffered event `default_ofs` is mapped by at least one acquired DirectInput device
/// (or no device of that kind is acquired).
pub fn dinput_event_mapped(keyboard: bool, default_ofs: u32) -> bool {
    DINPUT_EVENT_MAPPED
        .get()
        .is_none_or(|f| f(keyboard, default_ofs))
}

/// Leaf-crate Windows Multimedia hooks registered by `winapi_winmm` (at startup via
/// `winapi_facade`, and on first `winmm` use). When unset (no `winmm` timer exists), queries
/// return empty-state defaults (`in_timer = false`, `next_timer_in = None`,
/// `take_timer_counts = (0, 0)`, `run_timers = true`, `has_audio_timers = false`) and
/// notifications are no-ops.
struct WinmmHooks {
    in_timer: fn() -> bool,
    next_timer_in: fn(u32) -> Option<i32>,
    take_timer_counts: fn() -> (u32, u32),
    run_timers: fn(&mut Context) -> bool,
    has_audio_timers: fn() -> bool,
    mark_audio_timer: fn(),
    run_audio_timers: fn(&mut Context),
    thread_exiting: fn(u32),
}

static WINMM_HOOKS: OnceLock<WinmmHooks> = OnceLock::new();

/// Install `winmm`'s timer, audio-timer, and thread-teardown callbacks. Idempotent.
#[allow(clippy::too_many_arguments)]
pub fn install_winmm(
    in_timer: fn() -> bool,
    next_timer_in: fn(u32) -> Option<i32>,
    take_timer_counts: fn() -> (u32, u32),
    run_timers: fn(&mut Context) -> bool,
    has_audio_timers: fn() -> bool,
    mark_audio_timer: fn(),
    run_audio_timers: fn(&mut Context),
    thread_exiting: fn(u32),
) {
    let _ = WINMM_HOOKS.set(WinmmHooks {
        in_timer,
        next_timer_in,
        take_timer_counts,
        run_timers,
        has_audio_timers,
        mark_audio_timer,
        run_audio_timers,
        thread_exiting,
    });
}

pub fn in_timer() -> bool {
    WINMM_HOOKS.get().is_some_and(|h| (h.in_timer)())
}

pub fn next_timer_in(now: u32) -> Option<i32> {
    WINMM_HOOKS.get().and_then(|h| (h.next_timer_in)(now))
}

pub fn take_timer_counts() -> (u32, u32) {
    WINMM_HOOKS
        .get()
        .map_or((0, 0), |h| (h.take_timer_counts)())
}

pub fn run_timers(ctx: &mut Context) -> bool {
    WINMM_HOOKS.get().is_none_or(|h| (h.run_timers)(ctx))
}

pub fn has_audio_timers() -> bool {
    WINMM_HOOKS.get().is_some_and(|h| (h.has_audio_timers)())
}

pub fn mark_audio_timer() {
    if let Some(h) = WINMM_HOOKS.get() {
        (h.mark_audio_timer)();
    }
}

pub fn run_audio_timers(ctx: &mut Context) {
    if let Some(h) = WINMM_HOOKS.get() {
        (h.run_audio_timers)(ctx);
    }
}

pub fn winmm_thread_exiting(thread_id: u32) {
    if let Some(h) = WINMM_HOOKS.get() {
        (h.thread_exiting)(thread_id);
    }
}

/// Reserved guest addresses owned by `winapi_msvcrt` (`cxx_eh.rs`, `rtti.rs`), kept in core so
/// `reserved::BLOCKS` remains a `const` table without naming `msvcrt`.
pub const CXX_AFTER_CATCH: u32 = 0xfafa_0003;
pub const CXX_CATCH_NESTED_HANDLER: u32 = 0xfafa_0004;
pub const TYPE_INFO_VECTOR_DTOR: u32 = 0xfafa_0005;

/// Leaf-crate C runtime hooks registered by `winapi_msvcrt` (at startup via `winapi_facade`,
/// and on first `msvcrt` use).
struct MsvcrtHooks {
    data_export: fn(&mut Context, &str) -> Option<u32>,
    format_va: fn(&mut Context, &[u16], u32, bool) -> Result<Vec<u16>, ()>,
    cxx_after_catch: runtime::ContFn,
    cxx_catch_nested_handler: runtime::ContFn,
    type_info_vector_dtor: runtime::ContFn,
}

static MSVCRT_HOOKS: OnceLock<MsvcrtHooks> = OnceLock::new();

/// Install `msvcrt`'s data-export, printf format, and C++ EH/RTTI reserved-block callbacks.
/// Idempotent.
pub fn install_msvcrt(
    data_export: fn(&mut Context, &str) -> Option<u32>,
    format_va: fn(&mut Context, &[u16], u32, bool) -> Result<Vec<u16>, ()>,
    cxx_after_catch: runtime::ContFn,
    cxx_catch_nested_handler: runtime::ContFn,
    type_info_vector_dtor: runtime::ContFn,
) {
    if MSVCRT_HOOKS.get().is_none() {
        let _ = MSVCRT_HOOKS.set(MsvcrtHooks {
            data_export,
            format_va,
            cxx_after_catch,
            cxx_catch_nested_handler,
            type_info_vector_dtor,
        });
    }
}

pub fn msvcrt_data_export(ctx: &mut Context, name: &str) -> Option<u32> {
    MSVCRT_HOOKS.get().and_then(|h| (h.data_export)(ctx, name))
}

pub fn msvcrt_format_va(
    ctx: &mut Context,
    fmt: &[u16],
    va_addr: u32,
    wide_api: bool,
) -> Result<Vec<u16>, ()> {
    match MSVCRT_HOOKS.get() {
        Some(h) => (h.format_va)(ctx, fmt, va_addr, wide_api),
        None => Err(()),
    }
}

fn msvcrt_hook_missing(what: &str) -> ! {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "hooks: msvcrt `{what}` called before winapi_msvcrt::register_hooks, aborting"
    );
    std::process::abort()
}

pub(crate) fn msvcrt_cxx_after_catch(ctx: &mut Context) -> runtime::Cont {
    match MSVCRT_HOOKS.get() {
        Some(h) => (h.cxx_after_catch)(ctx),
        None => msvcrt_hook_missing("cxx_after_catch"),
    }
}

pub(crate) fn msvcrt_cxx_catch_nested_handler(ctx: &mut Context) -> runtime::Cont {
    match MSVCRT_HOOKS.get() {
        Some(h) => (h.cxx_catch_nested_handler)(ctx),
        None => msvcrt_hook_missing("cxx_catch_nested_handler"),
    }
}

pub(crate) fn msvcrt_type_info_vector_dtor(ctx: &mut Context) -> runtime::Cont {
    match MSVCRT_HOOKS.get() {
        Some(h) => (h.type_info_vector_dtor)(ctx),
        None => msvcrt_hook_missing("type_info_vector_dtor"),
    }
}

/// Leaf-crate game-shim installer registered by `winapi_compat` (`storm`, `starcraft`).
static GAME_SHIMS_INSTALL: OnceLock<fn(&Context)> = OnceLock::new();

/// Install the `winapi_compat` game-shim initializer. Idempotent.
pub fn install_game_shims(f: fn(&Context)) {
    let _ = GAME_SHIMS_INSTALL.set(f);
}

pub(crate) fn run_game_shims(ctx: &Context) {
    if let Some(f) = GAME_SHIMS_INSTALL.get() {
        f(ctx);
    }
}

/// Core bridge for `winapi_compat::wing32`: serialize a `Bitmap` into a `DIBSECTION`.
pub fn gdi32_bitmap_object(
    bmp: &crate::bitmap_format::Bitmap,
    count: u32,
    out: u32,
) -> (u32, Vec<u8>) {
    crate::gdi32::bitmap_object(bmp, count, out)
}

/// Core bridge for `winapi_compat::storm`: capture a scripted snapshot if armed.
pub fn user32_take_snap(mem: &[u8]) {
    crate::user32::script::take_snap(mem);
}
