// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// exception_filter is adapted from Wine (dlls/msvcrt/except.c msvcrt_exception_filter,
// LGPL-2.1-or-later); the rest is Apache-2.0.
//! Process start and exit, signals, floating-point control, environment, locale.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use super::{
    EINVAL, block, call_cdecl, galloc, gstr, ptr_size, read_ptr, set_errno, state, write_ptr,
};
use crate::Uptr;
use crate::kernel32;

/// argc and argv (a guest char*[]) from the command line, split as Microsoft documents for
/// the C runtime ("Parsing C command-line arguments"): blanks outside quotes separate
/// arguments; quotes group and aren't kept; 2n backslashes before a quote are n backslashes
/// (and the quote groups), 2n+1 are n and a literal quote; other backslashes are literal;
/// inside quotes a doubled quote is a literal quote.
/// Parse the command line into `(bytes, was_quoted)` entries per Microsoft's C runtime rules.
fn parse_cmdline(cmd: &[u8]) -> Vec<(Vec<u8>, bool)> {
    let mut list: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut arg: Option<(Vec<u8>, bool)> = None;
    let mut quoted = false;
    let mut rest = cmd;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        match c {
            b' ' | b'\t' if !quoted => {
                if let Some(a) = arg.take() {
                    list.push(a);
                }
            }
            b'\\' => {
                let extra = rest.iter().take_while(|&&b| b == b'\\').count();
                let run = 1usize.saturating_add(extra);
                rest = rest.get(extra..).unwrap_or(&[]);
                let (a, _) = arg.get_or_insert_with(|| (Vec::new(), false));
                if rest.first() == Some(&b'"') {
                    a.extend(std::iter::repeat_n(b'\\', run >> 1));
                    if run & 1 == 1 {
                        a.push(b'"');
                        rest = rest.get(1..).unwrap_or(&[]);
                    }
                } else {
                    a.extend(std::iter::repeat_n(b'\\', run));
                }
            }
            b'"' => {
                let (a, had_quote) = arg.get_or_insert_with(|| (Vec::new(), false));
                *had_quote = true;
                if quoted && rest.first() == Some(&b'"') {
                    a.push(b'"');
                    rest = rest.get(1..).unwrap_or(&[]);
                } else {
                    quoted = !quoted;
                }
            }
            _ => arg.get_or_insert_with(|| (Vec::new(), false)).0.push(c),
        }
    }
    list.extend(arg);
    list
}

/// Expand unquoted wildcard arguments (after argv[0]) against the guest filesystem when
/// `doWildCard` is requested in __getmainargs/__wgetmainargs.
// C / MSDN: Expanding Wildcard Arguments
// Wine: dlls/msvcrt/data.c expand_argument
fn expand_wildcard_arg(arg: &[u8]) -> Option<Vec<Vec<u8>>> {
    if !arg.iter().any(|&b| b == b'*' || b == b'?') {
        return None;
    }
    let split = arg
        .iter()
        .rposition(|&b| b == b'\\' || b == b'/')
        .map_or(0, |i| i.saturating_add(1));
    let prefix = arg.get(..split).unwrap_or(&[]);
    // Wildcards in directory components are not expanded (data.c:162 `%s*\*`).
    if prefix.iter().any(|&b| b == b'*' || b == b'?') {
        return None;
    }
    let pattern: String = arg
        .iter()
        .map(|&b| char::from_u32(u32::from(kernel32::cp1252_to_unicode(b))).unwrap_or('?'))
        .collect();
    let matches: Vec<Vec<u8>> = kernel32::find_entries(&pattern)
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| {
            let mut out = Vec::with_capacity(prefix.len().saturating_add(e.name.len()));
            out.extend_from_slice(prefix);
            out.extend(e.name.chars().map(|c| {
                u16::try_from(c as u32)
                    .ok()
                    .and_then(kernel32::unicode_to_cp1252)
                    .unwrap_or(b'?')
            }));
            out
        })
        .collect();
    (!matches.is_empty()).then_some(matches)
}

fn build_args(ctx: &mut Context, expand_wildcards: bool) -> (u32, u32) {
    let cmd = {
        let addr = kernel32::lock().command_line.command_line_8;
        ctx.memory.read_cstr(addr).to_vec()
    };
    let parsed = parse_cmdline(&cmd);
    let mut list: Vec<Vec<u8>> = Vec::with_capacity(parsed.len());
    for (idx, (a, had_quote)) in parsed.into_iter().enumerate() {
        if expand_wildcards
            && idx > 0
            && !had_quote
            && let Some(expanded) = expand_wildcard_arg(&a)
        {
            list.extend(expanded);
        } else {
            list.push(a);
        }
    }
    let ps = ptr_size(ctx);
    let arr = galloc(
        ctx,
        ps.saturating_mul((list.len() as u32).saturating_add(1)),
    );
    for (k, a) in list.iter().enumerate() {
        let s = gstr(ctx, a);
        write_ptr(ctx, arr.wrapping_add(ps.saturating_mul(k as u32)), s);
    }
    let count = list.len() as u32;
    let (argc_var, argv_var) = {
        let mut st = state();
        st.blocks.insert("argv", arr);
        st.blocks.insert("argc", count);
        (
            st.blocks.get("__argc").copied(),
            st.blocks.get("__argv").copied(),
        )
    };
    if let Some(a) = argc_var {
        ctx.memory.write::<u32>(a, count);
    }
    if let Some(a) = argv_var {
        write_ptr(ctx, a, arr);
    }
    (count, arr)
}

pub(super) fn args(ctx: &mut Context) -> (u32, u32) {
    {
        let st = state();
        if let (Some(&argc), Some(&argv)) = (st.blocks.get("argc"), st.blocks.get("argv")) {
            return (argc, argv);
        }
    }
    build_args(ctx, false)
}

/// MinGW's and MSVC's startup code: argc, argv and the environment for main().
// provenance: wine-informed dlls/msvcrt/data.c __getmainargs
#[win32_derive::dllexport(cdecl)]
pub fn __getmainargs(
    ctx: &mut Context,
    argc: u32,
    argv: u32,
    envp: u32,
    expand_wildcards: i32,
    _startupinfo: u32,
) -> i32 {
    let (n, arr) = build_args(ctx, expand_wildcards != 0);
    ctx.memory.write::<u32>(argc, n);
    write_ptr(ctx, argv, arr);
    // Wine: dlls/msvcrt/data.c __getmainargs: *envp = _environ (as it is now, not __initenv).
    let env = super::environ::environ_now(ctx);
    write_ptr(ctx, envp, env);
    0
}

/// __wgetmainargs: __getmainargs's wide form. The arguments are the narrow ones widened
/// through the ANSI code page (the command line is kept narrow here); the environment is
/// _wenviron, made now if need be.
// provenance: wine-informed dlls/msvcrt/data.c __wgetmainargs
// Wine: dlls/msvcrt/data.c __wgetmainargs (*wargv = __wargv from the wide command line;
// env_init(TRUE, FALSE); *wenvp = _wenviron).
#[win32_derive::dllexport(cdecl)]
pub fn __wgetmainargs(
    ctx: &mut Context,
    argc: u32,
    wargv: u32,
    wenvp: u32,
    expand_wildcards: i32,
    _startupinfo: u32,
) -> i32 {
    let (n, arr) = build_args(ctx, expand_wildcards != 0);
    ctx.memory.write::<u32>(argc, n);
    let ps = ptr_size(ctx);
    let wide = galloc(ctx, ps.saturating_mul(n.saturating_add(1)));
    for i in 0..n {
        let a = read_ptr(ctx, arr.wrapping_add(ps.saturating_mul(i)));
        let units: Vec<u16> = ctx
            .memory
            .read_cstr(a)
            .iter()
            .map(|&b| kernel32::cp1252_to_unicode(b))
            .chain(std::iter::once(0))
            .collect();
        let w = galloc(
            ctx,
            u32::try_from(units.len()).unwrap_or(0).saturating_mul(2),
        );
        for (k, &u) in units.iter().enumerate() {
            ctx.memory
                .write::<u16>(w.wrapping_add((k as u32).wrapping_mul(2)), u);
        }
        write_ptr(ctx, wide.wrapping_add(ps.saturating_mul(i)), w);
    }
    state().blocks.insert("__wargv", wide);
    write_ptr(ctx, wargv, wide);
    let env = super::environ::wenviron_now(ctx);
    write_ptr(ctx, wenvp, env);
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn __set_app_type(_ctx: &mut Context, _at: i32) {}

#[win32_derive::dllexport(cdecl)]
pub fn __setusermatherr(_ctx: &mut Context, handler: u32) {
    state().matherr = handler;
}

/// The initial control word, as msvcrt reports it: every exception masked (_EM_DENORMAL too),
/// round to nearest, and for 32-bit code the x87's 53-bit precision (_PC_53).
// Wine: dlls/msvcrt/math.c _controlfp (_control87(new, mask & ~_EM_DENORMAL): _controlfp never
// changes _EM_DENORMAL). A word of 0 is a value like any other (issue 0919): Microsoft's msvcrt
// 6.00 and msvcr71 7.10 give _controlfp(0, ~0) = 0x80000 and 0x80000 after it
// (tools/wineprobe/msvcrt_retro_minor).
//
// Only the bits the FPU has are kept (issue 1317). In 32-bit code Microsoft's msvcrt 6.00 and
// msvcr71 7.10 return the word asked for, undefined bits included, but keep only the x87's:
// _MCW_EM, _MCW_IC, _MCW_RC and _MCW_PC, with _PC_24 for the invalid 0x30000, and no _MCW_DN
// (_controlfp(~0, ~0) = 0xffffffff, then 0xe031f: tools/wineprobe/msvcrt_iob_controlfp). Wine
// returns the kept word and its msvcrt.dll keeps _MCW_DN too; Microsoft's behaviour is followed.
// In 64-bit code (no Microsoft runtime to probe), Wine's _setfp_sse: only _MCW_EM, _MCW_RC and
// _MCW_DN change, and the kept word is returned (_controlfp(_PC_24, _MCW_PC) = 0x8001f).
#[win32_derive::dllexport(cdecl)]
pub fn _controlfp(ctx: &mut Context, new: u32, mask: u32) -> u32 {
    const EM_DENORMAL: u32 = 0x80000;
    const MCW_EM: u32 = 0x8001f;
    const MCW_IC: u32 = 0x40000;
    const MCW_RC: u32 = 0x300;
    const MCW_PC: u32 = 0x30000;
    const PC_24: u32 = 0x20000;
    const MCW_DN: u32 = 0x300_0000;
    let long_mode = ctx.cpu.long_mode();
    let mut st = state();
    let word = st
        .control_word
        .unwrap_or(if long_mode { 0x8001f } else { 0x9001f });
    let mut mask = mask & !EM_DENORMAL;
    if long_mode {
        mask &= MCW_EM | MCW_RC | MCW_DN;
    }
    let asked = (word & !mask) | (new & mask);
    let kept = if long_mode {
        asked
    } else {
        let pc = match asked & MCW_PC {
            MCW_PC => PC_24,
            pc => pc,
        };
        (asked & (MCW_EM | MCW_IC | MCW_RC)) | pc
    };
    st.control_word = Some(kept);
    if !long_mode && mask & MCW_RC != 0 {
        ctx.cpu.fpu.control = (ctx.cpu.fpu.control & !0xc00) | ((kept & MCW_RC) << 2) as u16;
    }
    asked
}

// Wine: dlls/msvcrt/math.c _clearfp (the x87 status word's exception flags, plus SSE's, before
// clearing them). The runtime keeps no FP exception flags (fnstsw and stmxcsr read them as 0,
// runtime/src/fpu.rs), so there are none to report or clear. Microsoft's d3dx9_27 imports it.
#[win32_derive::dllexport(cdecl)]
pub fn _clearfp(_ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        kind: "ignores",
        "msvcrt",
        "_clearfp: 0 (the emulated FPU keeps no exception flags)"
    );
    0
}

/// The CRT's internal locks (stdio streams, the heap, the environment, exit...): mtdll.h's
/// _TOTAL_LOCKS = _STREAM_LOCKS (28) + _IOB_ENTRIES (20).
const TOTAL_LOCKS: i32 = 48;
/// A CRITICAL_SECTION's size in the table (24 bytes in 32-bit code, 40 in 64-bit: room for
/// either).
const LOCK_STRIDE: u32 = 40;
/// The table's size in bytes.
const TABLE_SIZE: u32 = TOTAL_LOCKS as u32 * LOCK_STRIDE;

/// The CRITICAL_SECTION of CRT lock `locknum`, or None for a number past the table (Wine
/// indexes its table unchecked; a stray number there is memory corruption, here a log line).
/// The whole table is made and initialized at the first use of any lock (Wine makes each entry
/// at its first use, under _LOCKTAB_LOCK; here the first use runs inside one builtin call, so
/// no other thread can race it).
fn crt_lock(ctx: &mut Context, locknum: i32) -> Option<u32> {
    if !(0..TOTAL_LOCKS).contains(&locknum) {
        log::warn!("msvcrt: _lock/_unlock of lock {locknum}, past the table: ignored");
        return None;
    }
    // (locknum is in 0..48 and the table in guest memory: none of this arithmetic can wrap;
    // wrapping ops say so without a panic path.)
    let table = block(ctx, "crt locks", TABLE_SIZE, |ctx, table| {
        for n in 0..TOTAL_LOCKS as u32 {
            kernel32::InitializeCriticalSection(
                ctx,
                table.wrapping_add(n.wrapping_mul(LOCK_STRIDE)),
            );
        }
    });
    Some(table.wrapping_add((locknum as u32).wrapping_mul(LOCK_STRIDE)))
}

/// Enter one of the CRT's locks (a critical section per lock number, entered recursively by
/// its owner).
// Wine: dlls/msvcrt/lock.c _lock (a table of _TOTAL_LOCKS CRITICAL_SECTIONs, created on first
// use, EnterCriticalSection).
#[win32_derive::dllexport(cdecl)]
pub fn _lock(ctx: &mut Context, locknum: i32) {
    if let Some(cs) = crt_lock(ctx, locknum) {
        kernel32::enter_critical_section(ctx, cs);
    }
}

// Wine: dlls/msvcrt/lock.c _unlock (LeaveCriticalSection, no check that it's held).
#[win32_derive::dllexport(cdecl)]
pub fn _unlock(ctx: &mut Context, locknum: i32) {
    if let Some(cs) = crt_lock(ctx, locknum) {
        kernel32::LeaveCriticalSection(ctx, cs);
    }
}

/// Call each non-null function pointer in [start, end) (C and C++ initializers).
#[win32_derive::dllexport(cdecl)]
pub fn _initterm(ctx: &mut Context, start: u32, end: u32) {
    let ps = ptr_size(ctx);
    let mut p = start;
    while p < end {
        let f = read_ptr(ctx, p);
        if f != 0 {
            call_cdecl(ctx, f, &[]);
        }
        p += ps;
    }
}

/// _initterm for functions returning an error code: stops at the first nonzero.
#[win32_derive::dllexport(cdecl)]
pub fn _initterm_e(ctx: &mut Context, start: u32, end: u32) -> i32 {
    let ps = ptr_size(ctx);
    let mut p = start;
    while p < end {
        let f = read_ptr(ctx, p);
        if f != 0 {
            let r = call_cdecl(ctx, f, &[]);
            if r != 0 {
                return r;
            }
        }
        p += ps;
    }
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn _onexit(_ctx: &mut Context, func: u32) -> u32 {
    if func != 0 {
        state().onexit.push(func);
    }
    func
}

#[win32_derive::dllexport(cdecl)]
pub fn atexit(ctx: &mut Context, func: u32) -> i32 {
    // Wine: dlls/msvcrt/exit.c atexit: _onexit(func) == func ? 0 : -1. _onexit(NULL) registers
    // nothing and returns NULL, so atexit(NULL) is 0.
    if _onexit(ctx, func) == func { 0 } else { -1 }
}

/// A DLL's private atexit table (its CRT startup's __onexit): append `func` to the table between
/// *start and *end, reallocating it, and return func; NULL for a bad table.
// Wine: dlls/msvcrt/exit.c __dllonexit: start, *start, end and *end must be non-NULL; the table
// grows by one entry through realloc and *start/*end are updated.
#[win32_derive::dllexport(cdecl)]
pub fn __dllonexit(ctx: &mut Context, func: u32, start: u32, end: u32) -> u32 {
    if start == 0 || end == 0 {
        return 0;
    }
    let (first, last) = (read_ptr(ctx, start), read_ptr(ctx, end));
    if first == 0 || last == 0 {
        return 0;
    }
    let ps = ptr_size(ctx);
    let Some(len) = last
        .checked_sub(first)
        .and_then(|bytes| bytes.checked_div(ps))
        .and_then(|n| n.checked_add(1))
    else {
        return 0;
    };
    let Some(size) = len.checked_mul(ps) else {
        return 0;
    };
    let table = super::heap::realloc(ctx, first, size);
    if table == 0 {
        return 0;
    }
    let new_end = table.wrapping_add(size);
    write_ptr(ctx, start, table);
    write_ptr(ctx, end, new_end);
    write_ptr(ctx, new_end.wrapping_sub(ps), func);
    func
}

/// Run the atexit/_onexit functions, last registered first.
fn run_onexit(ctx: &mut Context) {
    loop {
        let Some(f) = state().onexit.pop() else { break };
        call_cdecl(ctx, f, &[]);
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _cexit(ctx: &mut Context) {
    run_onexit(ctx);
    super::stdio::flush_all(ctx);
}

#[win32_derive::dllexport(cdecl)]
pub fn _c_exit(_ctx: &mut Context) {}

/// Runs the atexit/_onexit functions and flushes the streams, then ends the process through
/// ExitProcess, which reports the exit (crash::report_exit: on the web a clean exit, not a
/// trap).
#[win32_derive::dllexport(cdecl)]
pub fn exit(ctx: &mut Context, status: i32) {
    _cexit(ctx);
    crate::kernel32::ExitProcess(ctx, status as u32);
}

/// Ends the process without running the atexit functions, through ExitProcess as `exit`.
#[win32_derive::dllexport(cdecl)]
pub fn _exit(ctx: &mut Context, status: i32) {
    crate::kernel32::ExitProcess(ctx, status as u32);
}

/// abort: raise(SIGABRT), then _exit(3). msvcrt.dll prints nothing; msvcr71/msvcr80/msvcr90
/// and msvcr120 print "abnormal program termination" first.
// Wine: dlls/msvcrt/exit.c abort (_WRITE_ABORT_MSG only when 0 < _MSVCR_VER < 100 or 120, to the
// console here: no message box for console programs).
#[win32_derive::dllexport(cdecl)]
pub fn abort(ctx: &mut Context) {
    let ver = super::version::msvcr_ver();
    if (ver > 0 && ver < 100) || ver == 120 {
        // Wine shows a "Runtime error!" message box instead for a GUI program
        // (__set_app_type 2) when the error mode is the default or _OUT_TO_MSGBOX.
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "abort: message written to the console, never a message box"
        );
        host::host().console_write(b"\nabnormal program termination\n");
    }
    raise(ctx, SIGABRT);
    _exit(ctx, 3);
}

// provenance: wine-informed dlls/msvcrt/exit.c _assert/_wassert (borderline: see plans/PROVENANCE_INVENTORY.md)
/// assert() failed: the message, then abort.
// Wine: dlls/msvcrt/exit.c _assert/_wassert: "Assertion failed: %s, file %s, line %d" on stderr,
// then abort() (exit code 3). (A GUI program gets a message box first on Windows and Wine;
// here the message goes to the console either way.)
#[win32_derive::dllexport(cdecl)]
pub fn _assert(ctx: &mut Context, str: u32, file: u32, line: u32) {
    let text = |p: u32| {
        if p == 0 {
            String::new()
        } else {
            ctx.memory.read_str(p)
        }
    };
    let msg = format!(
        "Assertion failed: {}, file {}, line {line}\n\n",
        text(str),
        text(file)
    );
    log::error!("{}", msg.trim_end());
    host::host().console_write(msg.as_bytes());
    abort(ctx);
}

/// Fatal runtime error (R6xxx): msvcrt reports it and exits with 255.
#[win32_derive::dllexport(cdecl)]
pub fn _amsg_exit(ctx: &mut Context, errnum: i32) {
    let msg = format!("runtime error R60{errnum:02}\n");
    log::error!("{}", msg.trim_end());
    host::host().console_write(msg.as_bytes());
    // Wine: dlls/msvcrt/exit.c _amsg_exit ends with _aexit_rtn(255), _exit: ExitProcess (which
    // reports the exit, as `exit` does).
    crate::kernel32::ExitProcess(ctx, 255);
}

/// _purecall: a call through a pure virtual function's slot. Calls the handler
/// _set_purecall_handler installed, if any, then ends the process with _amsg_exit(25)
/// ("runtime error R6025", exit code 255).
// provenance: wine-informed dlls/msvcrt/exit.c _purecall
// Wine: dlls/msvcrt/exit.c _purecall (purecall_handler() if set, then _amsg_exit(25))
// (tools/wineprobe/msvcrt_purecall).
#[win32_derive::dllexport(cdecl)]
pub fn _purecall(ctx: &mut Context) {
    let handler = state().purecall_handler;
    if handler != 0 {
        call_cdecl(ctx, handler, &[]);
    }
    _amsg_exit(ctx, 25);
}

/// _set_purecall_handler (msvcr71 and later): install _purecall's handler, returning the
/// previous one.
// provenance: wine-informed dlls/msvcrt/exit.c _set_purecall_handler
// Wine: dlls/msvcrt/exit.c _set_purecall_handler (_MSVCR_VER >= 71; pe-interp exports it only
// there: exported_in) (tools/wineprobe/msvcrt_purecall).
#[win32_derive::dllexport(cdecl)]
pub fn _set_purecall_handler(_ctx: &mut Context, handler: u32) -> u32 {
    std::mem::replace(&mut state().purecall_handler, handler)
}

/// _get_purecall_handler (msvcr80 and later).
// provenance: wine-informed dlls/msvcrt/exit.c _get_purecall_handler
// Wine: dlls/msvcrt/exit.c _get_purecall_handler (_MSVCR_VER >= 80).
#[win32_derive::dllexport(cdecl)]
pub fn _get_purecall_handler(_ctx: &mut Context) -> u32 {
    state().purecall_handler
}

/// x64 SEH language handler of `__try` scopes (named by .xdata unwind info). It is only reached
/// through exception dispatch, which winapi doesn't do for 64-bit code yet: continue the search.
#[win32_derive::dllexport(cdecl, stub)]
pub fn __C_specific_handler(
    _ctx: &mut Context,
    _record: u32,
    _frame: u32,
    _context: u32,
    _dispatch: u32,
) -> i32 {
    log::warn!("__C_specific_handler: x64 exception dispatch is not implemented");
    1 // ExceptionContinueSearch
}

const SIGINT: i32 = 2;
const SIGILL: i32 = 4;
const SIGFPE: i32 = 8;
const SIGSEGV: i32 = 11;
const SIGTERM: i32 = 15;
const SIGBREAK: i32 = 21;
const SIGABRT: i32 = 22;
const SIG_DFL: u32 = 0;
const SIG_IGN: u32 = 1;
const SIG_ERR: u32 = 0xffff_ffff;

fn valid_signal(sig: i32) -> bool {
    matches!(
        sig,
        SIGINT | SIGILL | SIGFPE | SIGSEGV | SIGTERM | SIGBREAK | SIGABRT
    )
}

/// signal: install `handler` for `sig`, returning the previous one; SIG_ERR (errno untouched)
/// for a signal msvcrt doesn't handle or for SIG_ERR as the handler.
// Wine: dlls/msvcrt/except.c signal (SIGABRT, SIGFPE, SIGILL, SIGSEGV, SIGINT, SIGTERM,
// SIGBREAK; anything else is SIG_ERR without errno, tools/wineprobe/msvcrt_batch4).
#[win32_derive::dllexport(cdecl)]
pub fn signal(_ctx: &mut Context, sig: i32, handler: u32) -> u32 {
    if handler == SIG_ERR || !valid_signal(sig) {
        return SIG_ERR;
    }
    state().signals.insert(sig, handler).unwrap_or(SIG_DFL)
}

/// The C runtime's exception filter (Wine: dlls/msvcrt/except.c msvcrt_exception_filter): an
/// access violation, a floating-point exception or an illegal instruction goes to the
/// program's SIGSEGV, SIGFPE or SIGILL handler, if it set one (reset to SIG_DFL first; SIGFPE's
/// gets the _FPE_ code too), with *__pxcptinfoptrs() pointing at `ptrs` for the handler's
/// duration (restored afterward), and execution continues (EXCEPTION_CONTINUE_EXECUTION, -1);
/// SIG_IGN continues without a call; otherwise EXCEPTION_CONTINUE_SEARCH (0).
// provenance: wine-port dlls/msvcrt/except.c msvcrt_exception_filter (LGPL-2.1-or-later)
pub(super) fn exception_filter(ctx: &mut Context, ptrs: u32) -> i32 {
    const CONTINUE_SEARCH: i32 = 0;
    const CONTINUE_EXECUTION: i32 = -1;
    if ptrs == 0 {
        return CONTINUE_SEARCH;
    }
    let record = ctx.memory.read::<u32>(ptrs);
    if record == 0 {
        return CONTINUE_SEARCH;
    }
    let code = ctx.memory.read::<u32>(record);
    let (sig, fpe) = match code {
        0xc000_0005 => (SIGSEGV, None),      // EXCEPTION_ACCESS_VIOLATION
        0xc000_008d => (SIGFPE, Some(0x82)), // FLT_DENORMAL_OPERAND: _FPE_DENORMAL
        0xc000_008e => (SIGFPE, Some(0x83)), // FLT_DIVIDE_BY_ZERO: _FPE_ZERODIVIDE
        0xc000_008f => (SIGFPE, Some(0x86)), // FLT_INEXACT_RESULT: _FPE_INEXACT
        0xc000_0090 => (SIGFPE, Some(0x81)), // FLT_INVALID_OPERATION: _FPE_INVALID
        0xc000_0091 => (SIGFPE, Some(0x84)), // FLT_OVERFLOW: _FPE_OVERFLOW
        0xc000_0092 => (SIGFPE, Some(0x8a)), // FLT_STACK_CHECK: _FPE_STACKOVERFLOW
        0xc000_0093 => (SIGFPE, Some(0x85)), // FLT_UNDERFLOW: _FPE_UNDERFLOW
        0xc000_001d | 0xc000_0096 => (SIGILL, None), // ILLEGAL/PRIV_INSTRUCTION
        _ => return CONTINUE_SEARCH,
    };
    let handler = state().signals.get(&sig).copied().unwrap_or(SIG_DFL);
    match handler {
        SIG_DFL => CONTINUE_SEARCH,
        SIG_IGN => CONTINUE_EXECUTION,
        f => {
            state().signals.insert(sig, SIG_DFL);
            let slot = super::tls(ctx).wrapping_add(super::Tls::XCPTINFO);
            let prev = read_ptr(ctx, slot);
            write_ptr(ctx, slot, ptrs);
            match fpe {
                Some(fpe) => call_cdecl(ctx, f, &[sig as u32, fpe]),
                None => call_cdecl(ctx, f, &[sig as u32]),
            };
            write_ptr(ctx, slot, prev);
            CONTINUE_EXECUTION
        }
    }
}

/// Run the handler of `sig` (reset to the default first, as msvcrt does), or the default
/// action: _exit(3).
// Wine: dlls/msvcrt/except.c raise: an unknown signal is -1; SIG_DFL is _exit(3); otherwise the
// handler is reset to SIG_DFL (SIGFPE included) and called, SIGFPE's with _FPE_EXPLICITGEN.
/// __pxcptinfoptrs: returns pointer to the thread's current EXCEPTION_POINTERS* slot.
// C / MSDN: __pxcptinfoptrs (msvcrt tests signal.c:29-74)
#[win32_derive::dllexport(cdecl)]
pub fn __pxcptinfoptrs(ctx: &mut Context) -> u32 {
    super::tls(ctx).wrapping_add(super::Tls::XCPTINFO)
}

// Wine: dlls/msvcrt/except.c raise
#[win32_derive::dllexport(cdecl)]
pub fn raise(ctx: &mut Context, sig: i32) -> i32 {
    if !valid_signal(sig) {
        return -1;
    }
    let handler = state().signals.get(&sig).copied().unwrap_or(SIG_DFL);
    match handler {
        SIG_IGN => {}
        SIG_DFL => _exit(ctx, 3),
        f => {
            state().signals.insert(sig, SIG_DFL);
            // Exception-related signals (SIGFPE, SIGILL, SIGSEGV) temporarily clear
            // *__pxcptinfoptrs() to NULL while running an explicit raise() handler and
            // restore it afterward (msvcrt tests signal.c:34, 65).
            let clear_xcpt = matches!(sig, SIGFPE | SIGILL | SIGSEGV);
            let slot = super::tls(ctx).wrapping_add(super::Tls::XCPTINFO);
            let saved = if clear_xcpt {
                let prev = read_ptr(ctx, slot);
                write_ptr(ctx, slot, 0);
                Some(prev)
            } else {
                None
            };
            if sig == SIGFPE {
                call_cdecl(ctx, f, &[sig as u32, 0x8c]); // _FPE_EXPLICITGEN (issue 0916)
            } else {
                call_cdecl(ctx, f, &[sig as u32]);
            }
            if let Some(prev) = saved {
                write_ptr(ctx, slot, prev);
            }
        }
    }
    0
}

/// setlocale: the C locale and the named locales kernel32 carries (en-US, de-DE: "English",
/// "German_Germany.1252", "", per-category and "LC_COLLATE=...;..." forms); locale.rs keeps the
/// current one and locale_wine.rs matches the names.
// provenance: wine-informed dlls/msvcrt/locale.c setlocale
// Wine: dlls/msvcrt/locale.c setlocale (tools/wineprobe/locale_named: "English" is
// "English_United States.1252", "" the user's default (en-US here), "Klingon" NULL).
#[win32_derive::dllexport(cdecl)]
pub fn setlocale(ctx: &mut Context, category: i32, locale: u32) -> u32 {
    let name = (locale != 0).then(|| ctx.memory.read_cstr(locale).to_vec());
    super::locale::set_locale(ctx, category, name.as_deref())
}

/// msvcrt's rand: a per-thread linear congruential generator, seeded with 1.
#[win32_derive::dllexport(cdecl)]
pub fn rand(ctx: &mut Context) -> i32 {
    let mut st = state();
    let seed = st.rand.entry(ctx.thread_id).or_insert(1);
    *seed = seed.wrapping_mul(214013).wrapping_add(2531011);
    ((*seed >> 16) & 0x7fff) as i32
}

#[win32_derive::dllexport(cdecl)]
pub fn srand(ctx: &mut Context, seed: u32) {
    state().rand.insert(ctx.thread_id, seed);
}

// provenance: wine-informed dlls/msvcrt/process.c _getpid
// Wine: dlls/msvcrt/process.c _getpid (GetCurrentProcessId).
#[win32_derive::dllexport(cdecl)]
pub fn _getpid(ctx: &mut Context) -> i32 {
    kernel32::GetCurrentProcessId(ctx) as i32
}

/// _beginthread: run the cdecl `start(arg)` on a new thread, which ends with _endthread when it
/// returns. Returns the thread's handle, or -1 with EINVAL for no routine. The thread's handle is
/// closed when it ends (the caller's copy may be stale by then), as Wine does.
// provenance: wine-informed dlls/msvcrt/thread.c _beginthread
// Wine: dlls/msvcrt/thread.c _beginthread (MSVCRT_CHECK_PMT(start_address): -1; the trampoline
// stores the handle in the thread data, calls the routine, then _endthread)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn _beginthread(ctx: &mut Context, start: u32, _stack_size: u32, arg: Uptr) -> u32 {
    if start == 0 {
        set_errno(ctx, EINVAL);
        return u32::MAX;
    }
    let mut lock = kernel32::lock();
    let name = format!("thread {}@{:x}", lock.next_thread_id, start);
    let (handle, _) = lock.create_thread(ctx, name, false, move |ctx| {
        kernel32::run_tls_callbacks(ctx, 2); // DLL_THREAD_ATTACH
        state()
            .beginthread_handles
            .insert(ctx.thread_id, ctx.thread_handle);
        // (arglist is a void *: all 8 bytes to 64-bit code.)
        if ctx.cpu.long_mode() {
            let f = ctx.indirect32(start);
            kernel32::call_with_values(ctx, f, &[arg.0]);
        } else {
            call_cdecl(ctx, start, &[arg.low()]);
        }
        // _endthread, returning instead of ExitThread: the exit code is 0.
        close_beginthread_handle(ctx);
        ctx.cpu.regs.eax = 0;
        // (A 64-bit thread's exit code is read from rax.)
        #[cfg(feature = "x64")]
        {
            ctx.cpu64.regs.rax = 0;
        }
    });
    drop(lock);
    // Wine: a failed CreateThread is -1 with msvcrt_set_errno (issue 1078).
    if handle.is_null() {
        super::set_oserr(ctx, kernel32::last_error());
        return u32::MAX;
    }
    handle.to_raw()
}

/// Close the calling thread's _beginthread handle, if it has one.
pub(super) fn close_beginthread_handle(ctx: &mut Context) {
    let handle = state().beginthread_handles.remove(&ctx.thread_id);
    if let Some(h) = handle {
        kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
    }
}

/// _endthread: end the calling thread with exit code 0, closing the handle _beginthread gave it.
// provenance: wine-informed dlls/msvcrt/thread.c _endthread
// Wine: dlls/msvcrt/thread.c _endthread (CloseHandle(tls->handle) unless INVALID_HANDLE_VALUE,
// then _endthreadex(0)).
#[win32_derive::dllexport(cdecl)]
pub fn _endthread(ctx: &mut Context) {
    close_beginthread_handle(ctx);
    super::_endthreadex(ctx, 0);
}

/// _set_security_error_handler (msvcr70 and msvcr71 only): install the handler that
/// __security_error_handler calls, returning the previous one.
// provenance: wine-informed dlls/msvcrt/except.c _set_security_error_handler
// Wine: dlls/msvcrt/except.c _set_security_error_handler (_MSVCR_VER 70..=71; pe-interp exports
// it only there: exported_in).
#[win32_derive::dllexport(cdecl)]
pub fn _set_security_error_handler(_ctx: &mut Context, handler: u32) -> u32 {
    std::mem::replace(&mut state().security_error_handler, handler)
}

/// __security_error_handler (msvcr70/71): /GS's buffer overrun report. Calls the installed
/// handler, then ends the process with _exit(3).
// provenance: wine-informed dlls/msvcrt/except.c __security_error_handler
// Wine: dlls/msvcrt/except.c __security_error_handler (the handler if set, else a FIXME; then
// _exit(3)). Microsoft's msvcr71 shows a "Buffer overrun detected!" message box when there is
// no handler: not shown here (faked, as Wine).
#[win32_derive::dllexport(cdecl)]
pub fn __security_error_handler(ctx: &mut Context, code: i32, data: u32) {
    let handler = state().security_error_handler;
    if handler != 0 {
        call_cdecl(ctx, handler, &[code as u32, data]);
    } else {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "__security_error_handler: no 'Buffer overrun detected!' message box (Wine: FIXME)"
        );
    }
    super::_exit(ctx, 3);
}

#[cfg(test)]
mod tests {
    use crate::msvcrt::{_putenv, getenv};
    use crate::test_util::context;

    fn cstr(ctx: &runtime::Context, addr: u32) -> Option<String> {
        (addr != 0).then(|| String::from_utf8_lossy(ctx.memory.read_cstr(addr)).into_owned())
    }

    /// getenv sees kernel32's environment (THESEUS_ENV_<name>, SetEnvironmentVariable) as well
    /// as _putenv's, and _putenv sets and removes variables in kernel32's too.
    #[test]
    fn getenv_and_putenv_share_kernel32_env() {
        // kernel32's state and process heap are process-wide: alone in a process (issue 2677).
        crate::test_util::in_own_process(
            concat!(module_path!(), "::getenv_and_putenv_share_kernel32_env"),
            getenv_and_putenv_body,
        );
    }

    fn getenv_and_putenv_body() {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        let s = |ctx: &mut runtime::Context, at: u32, text: &str| {
            // The string's bytes, then its NUL, at at.. (no casts of the length).
            for (a, b) in (at..).zip(text.bytes().chain([0])) {
                ctx.memory.write::<u8>(a, b);
            }
            at
        };

        // Set in kernel32 only (as SetEnvironmentVariableA does); the name is case-insensitive.
        crate::kernel32::env_set("REVIEW3_K32", Some("from kernel32".into()));
        let name = s(&mut ctx, 0x5000, "review3_k32");
        let v = getenv(&mut ctx, name);
        assert_eq!(cstr(&ctx, v).as_deref(), Some("from kernel32"));
        assert_eq!(getenv(&mut ctx, name), v); // the same copy while unchanged

        // _putenv reaches kernel32, and getenv finds it through the C runtime's environment.
        let put = s(&mut ctx, 0x5100, "REVIEW3_PUT=xyz");
        assert_eq!(_putenv(&mut ctx, put), 0);
        assert_eq!(
            crate::kernel32::env_get("REVIEW3_PUT").as_deref(),
            Some("xyz")
        );
        let name = s(&mut ctx, 0x5200, "REVIEW3_PUT");
        let v = getenv(&mut ctx, name);
        assert_eq!(cstr(&ctx, v).as_deref(), Some("xyz"));

        // Removing it removes it from both.
        let del = s(&mut ctx, 0x5300, "REVIEW3_PUT=");
        assert_eq!(_putenv(&mut ctx, del), 0);
        assert_eq!(crate::kernel32::env_get("REVIEW3_PUT"), None);
        assert_eq!(getenv(&mut ctx, name), 0);

        let name = s(&mut ctx, 0x5400, "REVIEW3_UNSET");
        assert_eq!(getenv(&mut ctx, name), 0);
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    /// _lock enters lock n's critical section (recursively for its owner), _unlock leaves it;
    /// a number past the table is ignored.
    #[test]
    fn crt_locks_are_critical_sections() {
        // kernel32's and msvcrt's state are process-wide: alone in a process.
        crate::test_util::in_own_process(
            concat!(module_path!(), "::crt_locks_are_critical_sections"),
            crt_locks_body,
        );
    }

    fn crt_locks_body() {
        let mut ctx = crate::test_util::context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        _lock(&mut ctx, 9); // _HEAP_LOCK
        _lock(&mut ctx, 9);
        let cs = crt_lock(&mut ctx, 9).unwrap();
        assert_eq!(ctx.memory.read::<u32>(cs + 12), ctx.thread_id, "owner");
        assert_eq!(ctx.memory.read::<u32>(cs + 8), 2, "recursion");
        _unlock(&mut ctx, 9);
        _unlock(&mut ctx, 9);
        assert_eq!(ctx.memory.read::<u32>(cs + 12), 0, "left");
        _lock(&mut ctx, TOTAL_LOCKS);
        _unlock(&mut ctx, -1);
    }
}

/// system: system(NULL) is 1 (a command interpreter is named), as Wine's; running a command
/// fails (-1, ENOENT) since no process can be started here.
// Wine: dlls/msvcrt/process.c system/_wsystem: NULL gives 1 whenever msvcrt_get_comspec()
// returns a name (%COMSPEC%, else "cmd", unchecked); a command runs as "comspec /c cmd" through
// msvcrt_spawn, which gives -1 with msvcrt_set_errno(GetLastError()) when CreateProcess fails.
#[win32_derive::dllexport(cdecl)]
pub fn system(ctx: &mut Context, cmd: u32) -> i32 {
    if cmd == 0 {
        return 1;
    }
    crate::faked::faked!(
        kind: "differs",
        "msvcrt",
        "system: commands aren't run (no process creation): -1 with ENOENT"
    );
    super::set_errno(ctx, super::ENOENT);
    -1
}

/// _spawnvp: run a program found on PATH with an argument vector. No process can be started
/// here (kernel32's CreateProcess runs none), so every call fails as a missing program does:
/// -1 with ENOENT (Microsoft's msvcrt 6.00 and msvcr71 7.10, natively: "_spawnvp(missing)=-1
/// errno=2", also for mode 99; tools/wineprobe/msvcrt_file_misc. Wine checks the mode first:
/// EINVAL for 99).
// Wine: dlls/msvcrt/process.c _spawnvp (_spawnvpe with no environment: msvcrt_search_executable,
// then msvcrt_spawn's CreateProcess).
#[win32_derive::dllexport(cdecl)]
pub fn _spawnvp(ctx: &mut Context, _mode: i32, name: u32, _argv: u32) -> i32 {
    let name = if name == 0 {
        String::new()
    } else {
        ctx.memory.read_str(name)
    };
    log::warn!("_spawnvp({name:?}): no other programs");
    crate::faked::faked!(
        kind: "differs",
        "msvcrt",
        "_spawnvp: no process creation: -1 with ENOENT, as for a missing program"
    );
    super::set_errno(ctx, super::ENOENT);
    -1
}

/// _beginthreadex: CreateThread with the program's start routine (already __stdcall
/// unsigned (void *), so it needs no trampoline here); 0 and EINVAL for no routine.
// Wine: dlls/msvcrt/thread.c _beginthreadex (MSVCRT_CHECK_PMT(start_address), then CreateThread
// via a trampoline that calls _endthreadex with the routine's result; a failed CreateThread
// gives 0 with msvcrt_set_errno).
#[win32_derive::dllexport(cdecl)]
pub fn _beginthreadex(
    ctx: &mut Context,
    security: u32,
    stack_size: u32,
    start: u32,
    arg: Uptr,
    flags: u32,
    id: u32,
) -> u32 {
    if start == 0 {
        super::set_errno(ctx, EINVAL);
        return 0;
    }
    let h = kernel32::CreateThread(
        ctx,
        crate::Ptr::new(security),
        stack_size,
        crate::Ptr::new(start),
        arg,
        flags,
        crate::Ptr::new(id),
    );
    if h.is_null() {
        super::set_oserr(ctx, kernel32::last_error());
    }
    h.to_raw()
}

/// _endthreadex: end the calling thread with `code`.
// Wine: dlls/msvcrt/thread.c _endthreadex (frees the thread data, then ExitThread(retval)).
#[win32_derive::dllexport(cdecl)]
pub fn _endthreadex(ctx: &mut Context, code: u32) {
    kernel32::ExitThread(ctx, code);
}

/// _chkesp: debug builds call it after each call to check the stack pointer (ZF set when it
/// matched). msvcrt only reports a mismatch, then continues; here no check is made. It must
/// keep eax (the checked call's result), so it returns it.
// Wine: dlls/msvcrt/misc.c _chkesp (asm: returns if ZF; otherwise chkesp_fail logs ERR and
// DebugBreak()s, then returns with eax, ecx and edx kept).
#[win32_derive::dllexport(cdecl)]
pub fn _chkesp(ctx: &mut Context) -> u32 {
    crate::faked::faked!("msvcrt", "_chkesp: stack pointer check not made");
    ctx.cpu.regs.eax
}
