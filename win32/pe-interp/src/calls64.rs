//! What runs a 64-bit program's code (`install_engine`), and its calls of our functions, which
//! are the same for each engine (deusex-web plans/NATIVE64.md): which function an address is, and
//! what is known of it for 64-bit programs (winapi's STATES64):
//! - known to be wrong, or never looked at: a THESEUS_UNCHECKED64 line at its first call;
//! - right by reading only: one THESEUS_READ64 line at the end of the run, naming all it called;
//! - right by a test: nothing.
//!
//! And a THESEUS_WIDE_ARG line for an argument whose upper half a 32-bit value doesn't have. If
//! that is an address in memory mapped by Vulkan, the run ends (deusex-web issue 3571): our
//! functions take 32 bits of it and would go on with other memory of the program's.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use runtime::Context;
use winapi::State64;

/// What is known of one builtin.
struct Call {
    name: &'static str,
    /// The arguments of which it takes 32 bits only (winapi's BUILTIN_CUT64).
    cut: u32,
    state: Option<State64>,
    /// Bit 7: called. Bits 0-3: the registers' arguments a line was printed for.
    said: AtomicU8,
}

/// Functions that need to stop a thread in the program's code, to walk its frames or read its
/// registers, or to protect pages (`refuse` lets the harmless calls of VirtualAlloc and VirtualProtect pass).
const REFUSED: &[&str] = &[
    "kernel32::GetThreadContext",
    "kernel32::RtlAddFunctionTable",
    "kernel32::RtlCaptureContext",
    "kernel32::RtlLookupFunctionEntry",
    "kernel32::RtlUnwind",
    "kernel32::RtlVirtualUnwind",
    "kernel32::SuspendThread",
    "kernel32::TerminateThread",
    "kernel32::VirtualAllocEx",
    "ntdll::NtAllocateVirtualMemory",
];

const CALLED: u8 = 0x80;

static CALLS: OnceLock<Vec<Call>> = OnceLock::new();

fn calls() -> &'static [Call] {
    CALLS.get_or_init(|| {
        // At the end of the run, whichever way it exits.
        #[cfg(unix)]
        // Safety: a function without arguments, which the process keeps.
        unsafe {
            libc::atexit(say_read);
        }
        winapi::BUILTIN_TABLE
            .iter()
            .zip(winapi::BUILTIN_CUT64)
            .map(|(&(name, _), &cut)| Call {
                name,
                cut,
                state: state(name),
                said: AtomicU8::new(0),
            })
            .collect()
    })
}

fn state(name: &str) -> Option<State64> {
    // One macro makes them all, from vk.xml (win32/vulkan_1); no list of 700 names.
    if name.starts_with("vulkan-1::") {
        return Some(State64::Read);
    }
    let i = winapi::STATES64.binary_search_by(|(n, _)| (*n).cmp(name));
    i.ok().map(|i| winapi::STATES64[i].1)
}

/// The functions called that are right by reading only. (A crash says it too, before it ends the
/// process without atexit's functions.)
#[cfg(unix)]
pub extern "C" fn say_read() {
    let Some(calls) = CALLS.get() else { return };
    let names: Vec<&str> = calls
        .iter()
        .filter(|c| c.state == Some(State64::Read) && c.said.load(Ordering::Relaxed) & CALLED != 0)
        .map(|c| c.name)
        .collect();
    if !names.is_empty() {
        eprintln!(
            r#"THESEUS_READ64 {{"count":{},"apis":"{}"}}"#,
            names.len(),
            names.join(" ")
        );
    }
}

/// The builtin's name at an address the loader gave it (main.rs `builtin_at`), or the missing
/// import's.
pub fn name_at(at: u32) -> String {
    if let Some(call) = call_at(at) {
        return call.name.to_string();
    }
    match crate::stub_index(at) {
        Some(k) => format!("missing import {}", crate::stub_entry(k).0),
        None => format!("{at:#x}"),
    }
}

fn call_at(at: u32) -> Option<&'static Call> {
    calls().get(crate::builtin_index(at)?)
}

thread_local! {
    /// The builtin this thread's program called last, for reports.
    static LAST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The one that runs now, the innermost when one called back. 0: none, or no thread of the
    /// program's.
    static RUNNING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Sets RUNNING back, however the builtin is left.
struct Running(u32);

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(self.0);
    }
}

/// The name of the builtin that runs on this thread, for a signal handler: it allocates nothing and
/// waits for no lock, so a missing import has no name here.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub fn running() -> Option<&'static str> {
    let at = RUNNING.get();
    if at == 0 {
        return None;
    }
    let call = CALLS.get().zip(crate::builtin_index(at));
    let call = call.and_then(|(calls, i)| calls.get(i));
    Some(call.map_or("a missing import", |c| c.name))
}

/// The builtin this thread's program called last (a signal handler asks too).
pub fn last() -> u32 {
    LAST.get()
}

/// Install the engine for the program's code, before winapi::program::run: the processor itself
/// where that is possible (direct.rs), unless THESEUS_ENGINE64=interp asks for the interpreter
/// (runtime interp64.rs), which is the only one elsewhere. `ours`: the addresses that are our
/// functions'.
pub fn install_engine(ours: Vec<u32>) -> Result<(), String> {
    #[cfg(unix)]
    end_run_on_panic();
    const DEFAULT: &str = match cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        true => "direct",
        false => "interp",
    };
    let asked = envvar::var("THESEUS_ENGINE64").ok();
    match asked.as_deref().unwrap_or(DEFAULT) {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        "direct" => {
            crate::direct::install(ours);
            return Ok(());
        }
        "interp" => {}
        other => return Err(format!("THESEUS_ENGINE64={other}: there is no such engine")),
    }
    let _ = ours;
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    crate::direct::guard_interpreted();
    match runtime::interp_api::install_interp64(builtin) {
        true => Ok(()),
        false => Err("another engine for 64-bit code is installed".into()),
    }
}

/// A panic on another thread of the program than the first ends the run: a refused call, the
/// interpreter's `end`. Unwinding would end that thread alone, and the others would go on or wait
/// for it. (The first thread's panic ends the run in main.) On macOS too, for the interpreter.
#[cfg(unix)]
fn end_run_on_panic() {
    static REPORTING: AtomicBool = AtomicBool::new(false);
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Two threads at once: the second waits, or its exit would cut the first one's report. Not
        // for ever: it may hold a lock that the report needs.
        for _ in 0..200 {
            if !REPORTING.swap(true, Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        report(info);
        if winapi::crash::thread_id().is_some_and(|id| id != 1) {
            say_read();
            // As after a crash (direct.rs): another thread may be anywhere, so no exit functions.
            // Safety: ends the process.
            unsafe { libc::_exit(101) };
        }
        REPORTING.store(false, Ordering::Release);
    }));
}

/// Whether the upper half of an argument is what the convention's callers produce for a 32-bit
/// value: 0, or its sign. (Anything is allowed there; a value that is neither may be a 64-bit
/// one that our function cuts.)
fn plain_upper_half(v: u64) -> bool {
    let hi = (v >> 32) as u32;
    hi == 0 || (hi == u32::MAX && (v as u32) >> 31 == 1)
}

/// The program called (or jumped to) the builtin at `at`, with its arguments in `ctx.cpu64`:
/// run it and return the address the program goes on at. (A builtin that one of ours calls, such
/// as ExitThread as a thread's start, doesn't come through here and isn't reported.)
pub fn builtin(ctx: &mut Context, at: u32) -> u32 {
    LAST.set(at);
    let _running = Running(RUNNING.replace(at));
    refuse(ctx, at);
    if let Some(i) = crate::builtin_index(at)
        && let Some(call) = calls().get(i)
    {
        if winapi::BUILTIN_TABLE64[i].is_none() {
            panic!("{} has no entry for 64-bit programs", call.name);
        }
        note(ctx, call);
    }
    ctx.builtin_caught64(at)
}

/// Stop at a call that can't give the right answer here.
fn refuse(ctx: &Context, at: u32) {
    static INDEXES: OnceLock<(Vec<u32>, [Option<u32>; 2])> = OnceLock::new();
    let (refused, [alloc, protect]) = INDEXES.get_or_init(|| {
        let at = |name: &str| {
            let i = winapi::BUILTIN_TABLE.iter().position(|(n, _)| *n == name)?;
            Some(crate::builtin_at(i))
        };
        (
            REFUSED.iter().filter_map(|n| at(n)).collect(),
            ["kernel32::VirtualAlloc", "kernel32::VirtualProtect"].map(at),
        )
    });
    if refused.contains(&at) {
        panic!("{} isn't possible in a 64-bit program yet", name_at(at));
    }
    // PAGE_NOACCESS and PAGE_GUARD: protections are only recorded, the program wouldn't fault.
    // (A reserved page isn't there at all; MEM_COMMIT is 0x1000.)
    let r = &ctx.cpu64.regs;
    let page = match Some(at) {
        a if a == *protect => r.r8 as u32,
        a if a == *alloc && r.r8 & 0x1000 != 0 => r.r9 as u32,
        _ => return,
    };
    if page & 0xff == 1 || page & 0x100 != 0 {
        panic!("page protection {page:#x}: the pages stay readable and writable");
    }
}

fn note(ctx: &Context, call: &Call) {
    let said = call.said.load(Ordering::Relaxed);
    let mut new = 0;
    if said & CALLED == 0 {
        new |= CALLED;
    }
    let r = &ctx.cpu64.regs;
    let args = [r.rcx, r.rdx, r.r8, r.r9];
    // Which of printf's arguments there are only printf knows, so a register may hold a value left
    // over from the program's own work: a line, and the run goes on.
    let known = call.cut != u32::MAX;
    let mut left = if known { call.cut } else { 0b1111 };
    while left != 0 {
        let i = left.trailing_zeros();
        left &= left - 1;
        let v = match args.get(i as usize) {
            Some(&v) => v,
            // Behind the return address, in 8-byte slots. (No THESEUS_WIDE_ARG for these: above
            // a 32-bit value is whatever was there.)
            None => ctx
                .memory
                .read::<u64>((r.rsp as u32).wrapping_add(8 + 8 * i)),
        };
        if plain_upper_half(v) {
            continue;
        }
        if winapi::vulkan_1::mapped_by_driver(v) {
            let what = format!(
                "pe-interp: {}: argument {} is memory mapped by Vulkan ({v:#x}), which our functions can't reach yet (issue 3571)",
                call.name,
                i + 1
            );
            if known {
                eprintln!("{what}");
                std::process::exit(2);
            }
            let bit = 1 << i;
            if call.said.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
                eprintln!("{what}, unless it takes fewer");
            }
        } else if known && i < 4 {
            new |= 1 << i;
        }
    }
    new &= !said;
    if new == 0 {
        return;
    }
    // Two threads calling it first: one of them says so.
    let new = new & !call.said.fetch_or(new, Ordering::Relaxed);
    if new & CALLED != 0 {
        let known = match call.state {
            Some(State64::Right | State64::Read) => None,
            Some(State64::Wrong) => Some("known wrong"),
            None => Some("unknown"),
        };
        if let Some(known) = known {
            eprintln!(
                r#"THESEUS_UNCHECKED64 {{"api":"{}","state":"{known}"}}"#,
                call.name
            );
        }
    }
    for (i, &v) in args.iter().enumerate() {
        if new & (1 << i) != 0 {
            eprintln!(
                r#"THESEUS_WIDE_ARG {{"api":"{}","arg":{},"value":"{v:#x}"}}"#,
                call.name,
                i + 1
            );
        }
    }
}

/// The entry of a builtin written by hand for 32-bit programs only.
pub fn no_entry(_ctx: &mut Context) -> runtime::Cont {
    // `builtin` stops the program's own calls by name. This is for one of ours (call_x64), whose
    // address isn't known here: the function that the program called last is what called back.
    panic!(
        "{} called back a function of ours that has no entry for 64-bit programs",
        name_at(last())
    );
}

#[cfg(test)]
#[path = "tests_review_calls64.rs"]
mod tests_review;

#[cfg(test)]
#[path = "tests_review2_calls64.rs"]
mod tests_review2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upper_halves() {
        assert!(plain_upper_half(0));
        assert!(plain_upper_half(0xffff_ffff));
        assert!(plain_upper_half(u64::MAX));
        assert!(plain_upper_half(0xffff_ffff_8000_0000));
        assert!(!plain_upper_half(0xffff_ffff_7fff_ffff));
        assert!(!plain_upper_half(0x1_0000_0000));
        assert!(!plain_upper_half(0x0000_7fff_1234_5678));
    }

    /// A name that no builtin has would refuse nothing.
    #[test]
    fn refused_names_are_builtins() {
        for name in REFUSED {
            let found = winapi::BUILTIN_TABLE.iter().any(|(n, _)| n == name);
            assert!(found, "{name}");
        }
    }

    /// Vulkan's functions take whole pointers: no line about their arguments, and no 32-bit
    /// entry in their place.
    #[test]
    fn vulkan_rows() {
        let rows: Vec<usize> = (0..winapi::BUILTIN_TABLE.len())
            .filter(|&i| winapi::BUILTIN_TABLE[i].0.starts_with("vulkan-1::"))
            .collect();
        assert!(rows.len() > 600, "{}", rows.len());
        for i in rows {
            let call = &calls()[i];
            assert_eq!(
                (call.cut, call.state),
                (0, Some(State64::Read)),
                "{}",
                call.name
            );
            assert!(winapi::BUILTIN_TABLE64[i].is_some());
        }
        // What vulkan-1.dll exports, and what only vkGetInstanceProcAddr finds.
        let has = |n: &str| winapi::BUILTIN_TABLE.iter().any(|(b, _)| *b == n);
        assert!(
            has("vulkan-1::vkQueuePresentKHR") && has("vulkan-1::lookup::vkCmdDrawMeshTasksEXT")
        );
    }

    /// Microsoft's signatures: which arguments are pointers, handles or 32-bit values, and which
    /// are LONG_PTR, SIZE_T or 64-bit integers that the function has whole.
    #[test]
    fn what_functions_cut() {
        let cut = |n: &str| {
            let call = calls().iter().find(|c| c.name == n);
            call.unwrap_or_else(|| panic!("{n}")).cut
        };
        for name in ["memcpy", "memmove", "memset"] {
            let cut = cut(&format!("msvcrt::{name}"));
            assert_eq!(cut & 0b1, 1, "{name}: {cut:b}");
            assert_eq!(cut >> 3, 0, "{name}: {cut:b}");
        }
        assert_eq!(cut("msvcrt::memcpy") & 0b10, 0b10);
        assert_eq!(cut("user32::SetWindowLongPtrW"), 0b011);
        // Five and eight arguments: those on the stack too.
        assert_eq!(cut("kernel32::WriteFile"), 0b1_1111);
        assert_eq!(cut("kernel32::WideCharToMultiByte"), 0b1111_1111);
        assert_eq!(cut("kernel32::GetTickCount"), 0);
        // Its size, marked `#[size_t]`, arrives whole; the heap and the flags don't.
        assert_eq!(cut("kernel32::HeapAlloc"), 0b011);
        assert_eq!(cut("kernel32::RaiseException"), 0b1111);
        for name in [
            "msvcrt::printf",
            "msvcrt::sscanf",
            "user32::wsprintfA",
            "user32::wsprintfW",
        ] {
            assert_eq!(cut(name), u32::MAX, "{name}");
        }
    }

    /// Every name on the list is a builtin, and the list is sorted (it is searched).
    #[test]
    fn listed_names_are_builtins() {
        assert!(winapi::STATES64.is_sorted_by(|a, b| a.0 < b.0));
        let missing: Vec<&str> = winapi::STATES64
            .iter()
            .map(|(n, _)| *n)
            .filter(|n| !winapi::BUILTIN_TABLE.iter().any(|(b, _)| b == n))
            .collect();
        assert_eq!(missing, [""; 0]);
    }
}
