//! Process start and exit, signals, floating-point control, environment, locale.

use runtime::Context;

use super::{
    EINVAL, block, call_cdecl, environ_array, galloc, gstr, ptr_size, read_ptr, state, write_ptr,
};
use crate::kernel32;

/// argc and argv (a guest char*[]) from the command line, split as Microsoft documents for
/// the C runtime ("Parsing C command-line arguments"): blanks outside quotes separate
/// arguments; quotes group and aren't kept; 2n backslashes before a quote are n backslashes
/// (and the quote groups), 2n+1 are n and a literal quote; other backslashes are literal;
/// inside quotes a doubled quote is a literal quote.
pub(super) fn args(ctx: &mut Context) -> (u32, u32) {
    {
        let st = state();
        if let (Some(&argc), Some(&argv)) = (st.blocks.get("argc"), st.blocks.get("argv")) {
            return (argc, argv);
        }
    }
    let cmd = {
        let addr = kernel32::lock().command_line.command_line_8;
        ctx.memory.read_cstr(addr).to_vec()
    };
    let mut list: Vec<Vec<u8>> = Vec::new();
    let mut arg: Option<Vec<u8>> = None; // the argument being built, if one has started
    let mut quoted = false;
    let mut rest = cmd.as_slice();
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        match c {
            b' ' | b'\t' if !quoted => {
                if let Some(a) = arg.take() {
                    list.push(a);
                }
            }
            b'\\' => {
                let run = 1 + rest.iter().take_while(|&&b| b == b'\\').count();
                rest = &rest[run - 1..];
                let a = arg.get_or_insert_with(Vec::new);
                if rest.first() == Some(&b'"') {
                    a.extend(std::iter::repeat_n(b'\\', run / 2));
                    if run % 2 == 1 {
                        a.push(b'"');
                        rest = &rest[1..];
                    }
                } else {
                    a.extend(std::iter::repeat_n(b'\\', run));
                }
            }
            b'"' => {
                let a = arg.get_or_insert_with(Vec::new);
                if quoted && rest.first() == Some(&b'"') {
                    a.push(b'"');
                    rest = &rest[1..];
                } else {
                    quoted = !quoted;
                }
            }
            _ => arg.get_or_insert_with(Vec::new).push(c),
        }
    }
    list.extend(arg);
    let ps = ptr_size(ctx);
    let arr = galloc(ctx, ps * (list.len() as u32 + 1));
    for (k, a) in list.iter().enumerate() {
        let s = gstr(ctx, a);
        write_ptr(ctx, arr + ps * k as u32, s);
    }
    let mut st = state();
    st.blocks.insert("argv", arr);
    st.blocks.insert("argc", list.len() as u32);
    (list.len() as u32, arr)
}

/// MinGW's and MSVC's startup code: argc, argv and the environment for main().
#[win32_derive::dllexport(cdecl)]
pub fn __getmainargs(
    ctx: &mut Context,
    argc: u32,
    argv: u32,
    envp: u32,
    _expand_wildcards: i32,
    _startupinfo: u32,
) -> i32 {
    let (n, arr) = args(ctx);
    ctx.memory.write::<u32>(argc, n);
    write_ptr(ctx, argv, arr);
    let env = super::data_export(ctx, "__initenv").unwrap();
    let env = read_ptr(ctx, env);
    write_ptr(ctx, envp, env);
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
#[win32_derive::dllexport(cdecl)]
pub fn _controlfp(ctx: &mut Context, new: u32, mask: u32) -> u32 {
    let mut st = state();
    if st.control_word == 0 {
        st.control_word = if ctx.cpu.long_mode() {
            0x8001f
        } else {
            0x9001f
        };
    }
    st.control_word = (st.control_word & !mask) | (new & mask);
    st.control_word
}

#[win32_derive::dllexport(cdecl)]
pub fn __lconv_init(_ctx: &mut Context) -> i32 {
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
        kernel32::EnterCriticalSection(ctx, cs);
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

/// A pure virtual function was called: runtime error R6025.
// Wine: dlls/msvcrt/exit.c _purecall: the handler _set_purecall_handler installed (msvcr71 and
// later; msvcrt.dll has none), then _amsg_exit(25).
#[win32_derive::dllexport(cdecl)]
pub fn _purecall(ctx: &mut Context) {
    _amsg_exit(ctx, 25);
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

/// Run the handler of `sig` (reset to the default first, as msvcrt does), or the default
/// action: _exit(3).
// Wine: dlls/msvcrt/except.c raise: an unknown signal is -1; SIG_DFL is _exit(3); otherwise the
// handler is reset to SIG_DFL (SIGFPE included) and called, SIGFPE's with _FPE_EXPLICITGEN.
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
            if sig == SIGFPE {
                call_cdecl(ctx, f, &[sig as u32, 0x8d]); // _FPE_EXPLICITGEN
            } else {
                call_cdecl(ctx, f, &[sig as u32]);
            }
        }
    }
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn getenv(ctx: &mut Context, name: u32) -> u32 {
    let name = ctx.memory.read_cstr(name).to_vec();
    let env = environ_array(ctx);
    let ps = ptr_size(ctx);
    let mut i = 0;
    loop {
        let var = read_ptr(ctx, env + ps * i);
        if var == 0 {
            return kernel32_getenv(ctx, &name);
        }
        let s = ctx.memory.read_cstr(var);
        if s.len() > name.len()
            && s[name.len()] == b'='
            && s[..name.len()].eq_ignore_ascii_case(&name)
        {
            return var + name.len() as u32 + 1;
        }
        i += 1;
    }
}

/// A variable of kernel32's environment that _putenv didn't set (THESEUS_ENV_<name>, or one
/// the program set with SetEnvironmentVariable): the C runtime starts from the process
/// environment, which kernel32 can't list, so getenv looks there by name. Its guest copy is
/// kept while the value stays the same.
fn kernel32_getenv(ctx: &mut Context, name: &[u8]) -> u32 {
    let Some(value) = crate::kernel32::env_get(&String::from_utf8_lossy(name)) else {
        return 0;
    };
    let key = name.to_ascii_uppercase();
    if !value.is_ascii() {
        // Wine converts the process's wide environment to _environ through the ANSI code page
        // (and _wgetenv reads it wide); the value is kept here as its UTF-8 bytes, so getenv's
        // bytes and _wgetenv's characters (through cp1252) differ for non-ASCII text.
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "getenv/_wgetenv: a non-ASCII process variable is UTF-8 bytes, not the ANSI code page"
        );
    }
    let value = value.into_bytes();
    if let Some((v, addr)) = state().kernel32_env.get(&key) {
        if *v == value {
            return *addr;
        }
    }
    let addr = gstr(ctx, &value);
    state().kernel32_env.insert(key, (value, addr));
    addr
}

/// "NAME=value" sets a variable, "NAME=" removes it, in the C runtime's environment and in
/// the process's (kernel32's, as msvcrt's _putenv calls SetEnvironmentVariable).
#[win32_derive::dllexport(cdecl)]
pub fn _putenv(ctx: &mut Context, string: u32) -> i32 {
    let s = ctx.memory.read_cstr(string).to_vec();
    let Some(eq) = s.iter().position(|&c| c == b'=') else {
        return -1;
    };
    if eq == 0 {
        return -1;
    }
    let mut st = state();
    st.env
        .retain(|v| !(v.len() > eq && v[eq] == b'=' && v[..eq].eq_ignore_ascii_case(&s[..eq])));
    let name = String::from_utf8_lossy(&s[..eq]).into_owned();
    let value = (eq + 1 < s.len()).then(|| String::from_utf8_lossy(&s[eq + 1..]).into_owned());
    if value.is_some() {
        st.env.push(s);
    }
    st.blocks.remove("environ");
    drop(st);
    crate::kernel32::env_set(&name, value);
    environ_array(ctx);
    0
}

/// Only the "C" locale exists.
#[win32_derive::dllexport(cdecl)]
pub fn setlocale(ctx: &mut Context, _category: i32, locale: u32) -> u32 {
    if locale != 0 {
        let name = ctx.memory.read_str(locale);
        if !(name == "C" || name.is_empty()) {
            log::warn!("setlocale({name:?}): only the C locale is available");
            return 0;
        }
    }
    super::static_str(ctx, "C")
}

/// struct lconv of the C locale: ten strings, then eight chars, 0xff (unset) as msvcrt has them.
#[win32_derive::dllexport(cdecl)]
pub fn localeconv(ctx: &mut Context) -> u32 {
    let ps = ptr_size(ctx);
    let dot = super::static_str(ctx, ".");
    let empty = super::static_str(ctx, "");
    block(ctx, "lconv", 10 * ps + 8, |ctx, a| {
        for i in 0..10 {
            write_ptr(ctx, a + ps * i, if i == 0 { dot } else { empty });
        }
        ctx.memory[a + 10 * ps..][..8].fill(0xff);
    })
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

#[cfg(test)]
mod tests {
    use super::{_putenv, getenv};
    use crate::test_util::context;

    fn cstr(ctx: &runtime::Context, addr: u32) -> Option<String> {
        (addr != 0).then(|| String::from_utf8_lossy(ctx.memory.read_cstr(addr)).into_owned())
    }

    /// getenv sees kernel32's environment (THESEUS_ENV_<name>, SetEnvironmentVariable) as well
    /// as _putenv's, and _putenv sets and removes variables in kernel32's too.
    #[test]
    fn getenv_and_putenv_share_kernel32_env() {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        let s = |ctx: &mut runtime::Context, at: u32, text: &str| {
            ctx.memory[at..][..text.len()].copy_from_slice(text.as_bytes());
            ctx.memory.write::<u8>(at + text.len() as u32, 0);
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

/// _wgetenv: getenv's value as UTF-16, in a guest copy kept while the value stays the same.
// Wine: dlls/msvcrt/environ.c _wgetenv (NULL name: EINVAL and NULL; otherwise the value in
// _wenviron, or NULL).
#[win32_derive::dllexport(cdecl)]
pub fn _wgetenv(ctx: &mut Context, name: u32) -> u32 {
    if name == 0 {
        super::set_errno(ctx, EINVAL);
        return 0;
    }
    // Wine reads _wenviron, built from the process's wide environment and kept in step with
    // _environ through MultiByteToWideChar(CP_ACP) on _putenv. Here the environment is kept
    // narrow, so values convert through the ANSI code page (1252, GetACP's): the same for any
    // value _putenv set; a process variable with characters outside 1252 would differ. An
    // unmappable name character becomes '?'.
    let wname: Vec<u8> = ctx
        .memory
        .read_wstr(name)
        .into_vec()
        .into_iter()
        .map(|c| kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
        .collect();
    let narrow = gstr(ctx, &wname);
    let value = getenv(ctx, narrow);
    kernel32::lock().process_heap.free(&mut ctx.memory, narrow);
    if value == 0 {
        return 0;
    }
    let text: Vec<u16> = ctx
        .memory
        .read_cstr(value)
        .iter()
        .map(|&b| kernel32::cp1252_to_unicode(b))
        .collect();
    let key = wname.to_ascii_uppercase();
    if let Some((v, addr)) = state().wide_env.get(&key) {
        if *v == text {
            return *addr;
        }
    }
    let bytes = u32::try_from(text.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_mul(2);
    let addr = galloc(ctx, bytes);
    for (i, &c) in text.iter().enumerate() {
        ctx.memory
            .write::<u16>(addr.wrapping_add((i as u32).wrapping_mul(2)), c);
    }
    state().wide_env.insert(key, (text, addr));
    addr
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
    arg: u32,
    flags: u32,
    id: u32,
) -> u32 {
    if start == 0 {
        super::set_errno(ctx, EINVAL);
        return 0;
    }
    kernel32::CreateThread(
        ctx,
        crate::Ptr::new(security),
        stack_size,
        crate::Ptr::new(start),
        crate::Ptr::new(arg),
        flags,
        crate::Ptr::new(id),
    )
    .to_raw()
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
