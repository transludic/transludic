//! What runs a 64-bit program's code (`install_engine`), and its calls of our functions, which
//! are the same for each engine (deusex-web plans/NATIVE64.md): which function an address is, and
//! what is known of it for 64-bit programs (winapi's STATES64):
//! - known to be wrong, or never looked at: a THESEUS_UNCHECKED64 line at its first call;
//! - right by reading only: one THESEUS_READ64 line at the end of the run, naming all it called;
//! - right by a test: nothing.
//!
//! And a THESEUS_WIDE_ARG line for an argument whose upper half a 32-bit value doesn't have.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use runtime::Context;
use winapi::State64;

/// What is known of one builtin.
struct Call {
    name: &'static str,
    /// Integer argument registers it reads (0 when its argument count isn't known: cdecl but for
    /// `cdecl_regs`; an 8-byte argument counts as two).
    regs: u8,
    state: Option<State64>,
    /// Bit 7: called. Bits 0-3: the arguments a line was printed for.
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
        // (u16::MAX: written by hand, not known.)
        let known = winapi::EXPORT_POPS.iter().filter(|(_, n)| *n != u16::MAX);
        let pops: HashMap<&str, u16> = known.copied().collect();
        // At the end of the run, whichever way it exits.
        #[cfg(unix)]
        // Safety: a function without arguments, which the process keeps.
        unsafe {
            libc::atexit(say_read);
        }
        winapi::BUILTIN_TABLE
            .iter()
            .map(|&(name, _)| Call {
                name,
                regs: cdecl_regs(name)
                    .unwrap_or((pops.get(name).copied().unwrap_or(0) / 4).min(4) as u8),
                state: state(name),
                said: AtomicU8::new(0),
            })
            .collect()
    })
}

/// The C functions that copy memory, which a program calls with whatever pointers it has.
fn cdecl_regs(name: &str) -> Option<u8> {
    let func = name.split_once("::")?.1;
    matches!(func, "memcpy" | "memmove" | "memset").then_some(3)
}

fn state(name: &str) -> Option<State64> {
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
    for (i, &v) in args.iter().take(call.regs as usize).enumerate() {
        if !plain_upper_half(v) {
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

    /// Their arguments are looked at although the table of argument sizes has no cdecl function.
    #[test]
    fn copying_functions_have_their_argument_count() {
        for name in ["msvcrt::memcpy", "msvcrt::memmove", "msvcrt::memset"] {
            let call = calls().iter().find(|c| c.name == name);
            assert_eq!(call.map(|c| c.regs), Some(3), "{name}");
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
