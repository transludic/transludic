//! Process start and exit, signals, floating-point control, environment, locale.

use runtime::Context;

use super::{
    EINVAL, block, call_cdecl, environ_array, galloc, gstr, ptr_size, read_ptr, state, write_ptr,
};
use crate::kernel32;

/// argc and argv (a guest char*[]) from the command line, parsed once by msvcrt's rules
/// (Wine's cmdline_to_argv): blanks separate arguments, quotes group, backslashes escape
/// quotes only.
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
    let (mut arg, mut in_quotes, mut bcount) = (Vec::new(), false, 0);
    let mut i = 0;
    while i < cmd.len() {
        let c = cmd[i];
        if (c == b' ' || c == b'\t') && !in_quotes {
            while i < cmd.len() && (cmd[i] == b' ' || cmd[i] == b'\t') {
                i += 1;
            }
            if i == cmd.len() {
                break;
            }
            list.push(std::mem::take(&mut arg));
            bcount = 0;
            continue;
        }
        if c == b'\\' {
            arg.push(c);
            bcount += 1;
        } else if c == b'"' {
            if bcount % 2 == 0 {
                arg.truncate(arg.len() - bcount / 2);
                if in_quotes && cmd.get(i + 1) == Some(&b'"') {
                    arg.push(b'"');
                    i += 1;
                } else {
                    in_quotes = !in_quotes;
                }
            } else {
                arg.truncate(arg.len() - bcount / 2 - 1);
                arg.push(b'"');
            }
            bcount = 0;
        } else {
            arg.push(c);
            bcount = 0;
        }
        i += 1;
    }
    list.push(arg);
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

/// The initial control word, as Wine reports it: every exception masked (_EM_DENORMAL too),
/// round to nearest, and for 32-bit code the x87's 53-bit precision (_PC_53).
#[win32_derive::dllexport(cdecl)]
pub fn _controlfp(ctx: &mut Context, new: u32, mask: u32) -> u32 {
    let mut st = state();
    if st.control_word == 0 {
        st.control_word = if ctx.cpu.long_mode { 0x8001f } else { 0x9001f };
    }
    st.control_word = (st.control_word & !mask) | (new & mask);
    st.control_word
}

#[win32_derive::dllexport(cdecl)]
pub fn __lconv_init(_ctx: &mut Context) -> i32 {
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn _lock(_ctx: &mut Context, _locknum: i32) {}

#[win32_derive::dllexport(cdecl)]
pub fn _unlock(_ctx: &mut Context, _locknum: i32) {}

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
pub fn atexit(_ctx: &mut Context, func: u32) -> i32 {
    state().onexit.push(func);
    0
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

#[win32_derive::dllexport(cdecl)]
pub fn exit(ctx: &mut Context, status: i32) {
    _cexit(ctx);
    std::process::exit(status);
}

#[win32_derive::dllexport(cdecl)]
pub fn _exit(_ctx: &mut Context, status: i32) {
    std::process::exit(status);
}

/// msvcrt prints the message and exits with code 3.
#[win32_derive::dllexport(cdecl)]
pub fn abort(ctx: &mut Context) {
    raise(ctx, SIGABRT);
    host::host().console_write(b"\nabnormal program termination\n");
    std::process::exit(3);
}

/// Fatal runtime error (R6xxx): msvcrt reports it and exits with 255.
#[win32_derive::dllexport(cdecl)]
pub fn _amsg_exit(_ctx: &mut Context, errnum: i32) {
    let msg = format!("runtime error R60{errnum:02}\n");
    host::host().console_write(msg.as_bytes());
    std::process::exit(255);
}

/// x64 SEH language handler of `__try` scopes (named by .xdata unwind info). It is only reached
/// through exception dispatch, which winapi doesn't do for 64-bit code yet: continue the search.
#[win32_derive::dllexport(cdecl)]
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

#[win32_derive::dllexport(cdecl)]
pub fn signal(ctx: &mut Context, sig: i32, handler: u32) -> u32 {
    if !valid_signal(sig) {
        super::set_errno(ctx, EINVAL);
        return SIG_ERR;
    }
    state().signals.insert(sig, handler).unwrap_or(SIG_DFL)
}

/// Run the handler of `sig` (reset to the default first, as msvcrt does), or the default
/// action: terminate with exit code 3.
#[win32_derive::dllexport(cdecl)]
pub fn raise(ctx: &mut Context, sig: i32) -> i32 {
    if !valid_signal(sig) {
        return -1;
    }
    let handler = state().signals.get(&sig).copied().unwrap_or(SIG_DFL);
    match handler {
        SIG_IGN => {}
        SIG_DFL => {
            if sig != SIGABRT {
                std::process::exit(3);
            }
        }
        f => {
            if sig != SIGFPE {
                state().signals.insert(sig, SIG_DFL);
            }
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
            return 0;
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

/// "NAME=value" sets a variable, "NAME=" removes it.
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
    if eq + 1 < s.len() {
        st.env.push(s);
    }
    st.blocks.remove("environ");
    drop(st);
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

/// struct lconv of the C locale: ten strings, then eight chars, 0xff (unset) as Wine has them.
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

/// msvcrt's qsort (Wine's port, which makes the same comparisons as native): quicksort with a
/// median of three, small ranges by selection.
#[win32_derive::dllexport(cdecl)]
pub fn qsort(ctx: &mut Context, base: u32, nmemb: u32, size: u32, compar: u32) {
    if nmemb < 2 || size == 0 {
        return;
    }
    let x = |i: u32| base + size * i;
    let cmp = |ctx: &mut Context, a: u32, b: u32| call_cdecl(ctx, compar, &[a, b]);
    let swap = |ctx: &mut Context, a: u32, b: u32| {
        if a != b {
            for k in 0..size {
                let (ca, cb) = (ctx.memory[a + k], ctx.memory[b + k]);
                ctx.memory[a + k] = cb;
                ctx.memory[b + k] = ca;
            }
        }
    };
    let mut stack: Vec<(u32, u32)> = vec![(0, nmemb - 1)];
    while let Some((beg, end)) = stack.pop() {
        if end - beg < 8 {
            // small_sort: move the maximum of [beg, e) to its end, shrinking.
            for e in (2..=end - beg + 1).rev() {
                let mut max = x(beg);
                let mut p = max;
                for i in 1..e {
                    p = x(beg + i);
                    if cmp(ctx, p, max) > 0 {
                        max = p;
                    }
                }
                swap(ctx, p, max);
            }
            continue;
        }
        let (mut lo, mut hi) = (beg, end);
        let mut med = lo + (hi - lo + 1) / 2;
        if cmp(ctx, x(lo), x(med)) > 0 {
            swap(ctx, x(lo), x(med));
        }
        if cmp(ctx, x(lo), x(hi)) > 0 {
            swap(ctx, x(lo), x(hi));
        }
        if cmp(ctx, x(med), x(hi)) > 0 {
            swap(ctx, x(med), x(hi));
        }
        lo += 1;
        hi -= 1;
        loop {
            while lo <= hi {
                if lo != med && cmp(ctx, x(lo), x(med)) > 0 {
                    break;
                }
                lo += 1;
            }
            while med != hi {
                if cmp(ctx, x(hi), x(med)) <= 0 {
                    break;
                }
                hi -= 1;
            }
            if hi < lo {
                break;
            }
            swap(ctx, x(lo), x(hi));
            if hi == med {
                med = lo;
            }
            lo += 1;
            hi -= 1;
        }
        while hi > beg {
            if hi != med && cmp(ctx, x(hi), x(med)) != 0 {
                break;
            }
            hi -= 1;
        }
        // Push the larger part first: the smaller one is sorted next.
        if hi - beg >= end - lo {
            stack.push((beg, hi));
            stack.push((lo, end));
        } else {
            stack.push((lo, end));
            stack.push((beg, hi));
        }
    }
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
