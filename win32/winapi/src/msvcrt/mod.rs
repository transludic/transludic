//! The C runtime, msvcrt.dll, as builtins (see x64/PLAN.md, "C runtime"). Its functions take
//! and return guest pointers, so everything a program can see lives in guest memory: FILE
//! structures, errno, the environment, struct tm, jmp_buf contents, heap blocks. Host-side state
//! (`State`) only holds what msvcrt keeps private: file descriptors, handler tables, and where
//! its guest blocks are. Behaviour follows Microsoft's documentation and, where it says
//! nothing, what Windows does in Wine's msvcrt conformance tests (and Wine's msvcrt). No Wine
//! code is used; printf, scanf and qsort are ports of FreeBSD's libc, exp/log/pow of Arm's
//! optimized-routines (see each file).
//!
//! The same Rust serves 32-bit and 64-bit programs: pointers are guest addresses (below 4 GB),
//! read and written at the program's pointer size (`ptr_size`); variadic functions read their
//! arguments through `Args`.

#[cfg(test)]
mod batch2_tests;
#[cfg(test)]
mod batch3_tests;
#[cfg(test)]
mod batch4_tests;
#[cfg(test)]
mod batch5_tests;
#[cfg(test)]
mod batch6_tests;
#[cfg(test)]
mod batch7_tests;
#[cfg(test)]
mod batch8_tests;
#[cfg(test)]
mod batch9_tests;
mod cxx;
mod cxx_eh;
#[cfg(test)]
mod cxx_eh_tests;
#[cfg(test)]
mod d3dx_imports_tests;
mod difftime;
#[cfg(test)]
mod dir_exports_tests;
mod ecvt;
mod environ;
#[cfg(test)]
mod environ_tests;
mod error_mode;
#[cfg(test)]
mod error_mode_tests;
#[cfg(test)]
mod fd_review_tests;
#[cfg(test)]
mod file_exports_tests;
#[cfg(test)]
mod file_misc_tests;
#[cfg(test)]
mod finite_tests;
#[cfg(test)]
mod getdrives_tests;
mod heap;
#[cfg(test)]
mod iob_controlfp_tests;
mod locale;
mod locale_cp1252;
#[cfg(test)]
mod locale_named_tests;
#[cfg(test)]
mod locale_tests;
mod locale_wine;
mod math;
mod mbcp;
#[cfg(test)]
mod mbctype_tests;
mod mblen;
#[cfg(test)]
mod misc_mutant_tests;
mod ms;
#[cfg(test)]
mod ms_tests;
mod msvcr71;
mod musl;
mod musl_data;
mod path;
#[cfg(test)]
mod pipe_fd_tests;
pub(crate) mod printf;
mod qsort;
#[cfg(test)]
mod retro_minor_tests;
mod rtti;
mod scanf;
mod setjmp;
#[cfg(test)]
mod setjmp_interp_tests;
mod startup;
#[cfg(test)]
mod startup_mutant_tests;
#[cfg(all(test, feature = "x64"))]
mod stat_x64_tests;
mod stdio;
#[cfg(test)]
mod stdio_ms_tests;
#[cfg(test)]
mod stdio_mutant_tests;
mod strftime;
mod strftime_ms;
mod string;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_aligned;
#[cfg(test)]
mod tests_crt_edges;
#[cfg(test)]
mod tests_crt_misc;
#[cfg(test)]
mod tests_path_mbcs;
#[cfg(test)]
mod tests_printf_ecvt;
#[cfg(all(test, feature = "x64"))]
mod tests_printf_ll_x64;
#[cfg(test)]
mod tests_string_bounds;
#[cfg(all(test, feature = "x64"))]
mod tests_w64_sizes;
#[cfg(test)]
mod tests_w64_sizes_r2;
#[cfg(test)]
mod tests_wcsnlen;
#[cfg(test)]
mod tests_wildcard_ansi;
#[cfg(test)]
mod tests_wildcard_args;
#[cfg(test)]
mod tests_xcptinfoptrs_filter;
mod time;
#[cfg(test)]
mod time_tests;
#[cfg(all(test, feature = "x64"))]
mod time_x64_tests;
mod tz;
mod undname;
pub use undname::undname;
#[cfg(test)]
mod undname_tests;
pub mod version;
mod wide;

pub use cxx::*;
pub use cxx_eh::*;
pub use difftime::*;
pub use ecvt::*;
pub use environ::*;
pub use error_mode::*;
pub use heap::*;
pub use locale::*;
pub use math::*;
pub use mbcp::*;
pub use mblen::*;
pub use ms::*;
pub use msvcr71::*;
pub use path::*;
pub use printf::*;
pub use qsort::*;
pub use rtti::*;
pub use scanf::*;
pub use setjmp::*;
pub use startup::*;
pub use stdio::*;
pub use strftime_ms::*;
pub use string::*;
pub use time::*;
pub use tz::*;
pub use wide::*;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use runtime::{Cont, Context, RETURN_FROM_X86_ADDR32};

use crate::kernel32;

/// msvcrt's variables (data exports): their import slots hold the variable's address (see
/// crate::data_imports).
pub const DATA_EXPORTS: &[&str] = &[
    // msvcrt's classes' vtables (rtti.rs).
    // provenance-begin: wine-data/fact dlls/msvcrt/msvcrt.spec (export names)
    "??_7exception@@6B@",
    "??_7bad_typeid@@6B@",
    "??_7bad_cast@@6B@",
    "??_7__non_rtti_object@@6B@",
    // provenance-end
    "_acmdln",
    "_wcmdln",
    "__initenv",
    "_environ",
    "__winitenv",
    "_wenviron",
    "_daylight",
    "_timezone",
    "_dstbias",
    "_tzname",
    "__argc",
    "__argv",
    "_fmode",
    "_commode",
    "_sys_nerr",
    "_sys_errlist",
    "_iob",
    "__pioinfo",
    "_adjust_fdiv",
    "__mb_cur_max",
    "_pctype",
    "_mbctype",
    "_osver",
    "_winmajor",
    "_winminor",
    "_winver",
];

/// Host-side C runtime state, for the whole process.
#[derive(Default)]
struct State {
    /// Guest storage of data exports and other blocks allocated once, by name.
    blocks: HashMap<&'static str, u32>,
    /// Per-thread guest block (see `Tls`), by thread id.
    threads: HashMap<u32, u32>,
    /// Per-thread rand() and strtok() state, by thread id.
    rand: HashMap<u32, u32>,
    strtok: HashMap<u32, u32>,
    /// atexit/_onexit functions, in registration order.
    onexit: Vec<u32>,
    /// The program's math error handler (__setusermatherr), 0 if none.
    matherr: u32,
    signals: HashMap<i32, u32>,
    /// getenv's guest copies of kernel32's variables (not set through _putenv), by uppercase
    /// name: (value, address of the value).
    kernel32_env: HashMap<Vec<u8>, (Vec<u8>, u32)>,
    /// _wgetenv's guest copies (UTF-16) of values, by uppercase name: (value, address).
    wide_env: HashMap<Vec<u8>, (Vec<u16>, u32)>,
    /// The new handler (_set_new_handler) and new mode (_set_new_mode).
    new_handler: u32,
    new_mode: i32,
    /// _set_invalid_parameter_handler's handler.
    invalid_parameter_handler: u32,
    /// _set_security_error_handler's handler (msvcr70/71).
    security_error_handler: u32,
    /// The handles of threads _beginthread started, by thread id, for _endthread to close.
    beginthread_handles: HashMap<u32, u32>,
    /// _set_purecall_handler's handler.
    purecall_handler: u32,
    /// The time zone names the last _tzset set (as _tzname holds them unless the program wrote
    /// there); None until the first _tzset, which the time functions run once (tz::tz_init).
    /// strftime's %Z in Microsoft's runtimes reads them (strftime_ms; issues 0736, 0774).
    ms_tzname: Option<[Vec<u8>; 2]>,
    /// Whether the time functions have run their one _tzset (tz::tz_init).
    tz_init_done: bool,
    /// The _findfirst handles _findclose has closed (a second _findclose of one is 0).
    closed_finds: std::collections::HashSet<u32>,
    /// _controlfp's control word; None until the first call sets the default.
    control_word: Option<u32>,
    /// File descriptors (lowio): index = fd.
    fds: Vec<Option<stdio::Fd>>,
    /// FILE structures in use beyond the _iob array (fopen'ed after its 20 are taken).
    extra_files: Vec<u32>,
    /// ungetc's pushed-back bytes, by FILE address, the next one to read last.
    pushback: HashMap<u32, Vec<u8>>,
    /// _setmbcp's multibyte code page: 0 for a single-byte one (mbcp.rs).
    mbcp: u32,
    /// The code page _mbctype describes (mbcp.rs): the one _setmbcp was given, 0 for ANSI.
    mbctype_cp: u32,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

/// The C runtime's host state. Never held while guest code runs (callbacks): the guest may
/// call back into msvcrt.
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap()
}

/// Bytes in a guest pointer.
fn ptr_size(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 8 } else { 4 }
}

fn read_ptr(ctx: &Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn write_ptr(ctx: &mut Context, addr: u32, value: u32) {
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(addr, value as u64);
    } else {
        ctx.memory.write::<u32>(addr, value);
    }
}

/// Zeroed guest memory from the process heap (for blocks that live as long as the process).
fn galloc(ctx: &mut Context, size: u32) -> u32 {
    let addr = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(1));
    ctx.memory[addr..][..size as usize].fill(0);
    addr
}

/// A NUL-terminated copy of `bytes` in guest memory.
fn gstr(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let addr = galloc(ctx, bytes.len() as u32 + 1);
    ctx.memory[addr..][..bytes.len()].copy_from_slice(bytes);
    addr
}

/// A guest block allocated once, the first time it is asked for, and set up by `init`.
fn block(
    ctx: &mut Context,
    name: &'static str,
    size: u32,
    init: impl FnOnce(&mut Context, u32),
) -> u32 {
    if let Some(&addr) = state().blocks.get(name) {
        return addr;
    }
    let addr = galloc(ctx, size);
    init(ctx, addr);
    state().blocks.insert(name, addr);
    addr
}

/// A constant guest string (setlocale's result, math function names), allocated once.
fn static_str(ctx: &mut Context, s: &'static str) -> u32 {
    block(ctx, s, s.len() as u32 + 1, |ctx, addr| {
        ctx.memory[addr..][..s.len()].copy_from_slice(s.as_bytes())
    })
}

/// The calling thread's guest block: errno and the buffers msvcrt returns pointers into.
struct Tls;
impl Tls {
    const ERRNO: u32 = 0;
    const DOSERRNO: u32 = 4;
    /// struct tm (36 bytes) for gmtime/localtime.
    const TM: u32 = 8;
    /// asctime/ctime's 26 characters.
    const ASCTIME: u32 = 48;
    /// strerror's message.
    const STRERROR: u32 = 80;
    /// _wasctime/_wctime's 26 wide characters.
    const WASCTIME: u32 = 192;
    /// fgetc's byte, past _wasctime's 52 bytes (issue 0910: it was at 240, inside them).
    const SCRATCH: u32 = 244;
    /// _ecvt/_fcvt digit buffer (349 digits + NUL).
    const CVT: u32 = 248;
    /// __pxcptinfoptrs() pointer slot (8 bytes for 32/64-bit).
    const XCPTINFO: u32 = 608;
    const SIZE: u32 = 616;
}

fn tls(ctx: &mut Context) -> u32 {
    let id = ctx.thread_id;
    if let Some(&addr) = state().threads.get(&id) {
        return addr;
    }
    let addr = galloc(ctx, Tls::SIZE);
    state().threads.insert(id, addr);
    addr
}

fn set_errno(ctx: &mut Context, err: i32) {
    let at = tls(ctx) + Tls::ERRNO;
    ctx.memory.write::<i32>(at, err);
}

fn errno_value(ctx: &mut Context) -> i32 {
    let at = tls(ctx).wrapping_add(Tls::ERRNO);
    ctx.memory.read::<i32>(at)
}

const ENOENT: i32 = 2;
const EBADF: i32 = 9;
const EACCES: i32 = 13;
const EEXIST: i32 = 17;
const ENOMEM: i32 = 12;
const EINVAL: i32 = 22;
const EDOM: i32 = 33;
const ERANGE: i32 = 34;
const ENOTEMPTY: i32 = 41;
const EILSEQ: i32 = 42;

/// errno for a host I/O error.
fn io_errno(err: &std::io::Error) -> i32 {
    use std::io::ErrorKind::*;
    match err.kind() {
        NotFound => ENOENT,
        PermissionDenied => EACCES,
        AlreadyExists => EEXIST,
        DirectoryNotEmpty => ENOTEMPTY,
        _ => EINVAL,
    }
}

/// Call a cdecl function of the program (qsort's comparator, atexit functions, handlers) and
/// return its int result. 32-bit cdecl callees leave their arguments on the stack, which
/// `call_guest` (stdcall) doesn't expect.
fn call_cdecl(ctx: &mut Context, f: u32, args: &[u32]) -> i32 {
    let cont: Cont = ctx.indirect32(f);
    if ctx.cpu.long_mode() {
        return ctx.call_guest(cont, args) as i32;
    }
    let esp = ctx.cpu.regs.esp;
    for &arg in args.iter().rev() {
        ctx.push32(arg);
    }
    // The callee's `ret` pops only the marker return address.
    let after = ctx.cpu.regs.esp;
    ctx.push32(RETURN_FROM_X86_ADDR32);
    ctx.cpu_loop(cont, after);
    ctx.cpu.regs.esp = esp;
    ctx.cpu.regs.eax as i32
}

/// The storage of a data export, allocated and initialized the first time a module imports
/// it. None if msvcrt has no such variable.
pub fn data_export(ctx: &mut Context, name: &str) -> Option<u32> {
    let ps = ptr_size(ctx);
    if let Some(vt) = rtti::vtable_export(ctx, name) {
        return Some(vt);
    }
    Some(match name {
        "_acmdln" => {
            let cmd = kernel32::lock().command_line.command_line_8;
            block(ctx, "_acmdln", ps, |ctx, a| write_ptr(ctx, a, cmd))
        }
        "_wcmdln" => {
            let cmd = kernel32::lock().command_line.command_line_16;
            block(ctx, "_wcmdln", ps, |ctx, a| write_ptr(ctx, a, cmd))
        }
        "__initenv" => environ::initenv_var(ctx),
        "_environ" => environ::environ_var(ctx),
        "__winitenv" => environ::winitenv_var(ctx),
        "_wenviron" => environ::wenviron_var(ctx),
        "_daylight" => tz::daylight_var(ctx),
        "_timezone" => tz::timezone_var(ctx),
        "_dstbias" => tz::dstbias_var(ctx),
        "_tzname" => tz::tzname_var(ctx),
        "__argc" => {
            let (argc, _) = startup::args(ctx);
            block(ctx, "__argc", 4, |ctx, a| ctx.memory.write::<u32>(a, argc))
        }
        "__argv" => {
            let (_, argv) = startup::args(ctx);
            block(ctx, "__argv", ps, |ctx, a| write_ptr(ctx, a, argv))
        }
        // "The default setting of _fmode is _O_TEXT" (Microsoft's documentation).
        "_fmode" => block(ctx, "_fmode", 4, |ctx, a| {
            ctx.memory.write::<u32>(a, 0x4000)
        }),
        "_commode" => block(ctx, "_commode", 4, |_, _| {}),
        "_adjust_fdiv" => block(ctx, "_adjust_fdiv", 4, |_, _| {}),
        "__mb_cur_max" => block(ctx, "__mb_cur_max", 4, |ctx, a| {
            ctx.memory.write::<u32>(a, 1)
        }),
        "_sys_nerr" => block(ctx, "_sys_nerr", 4, |ctx, a| {
            ctx.memory.write::<u32>(a, string::SYS_NERR)
        }),
        // Wine: dlls/msvcrt/errno.c MSVCRT__sys_errlist: the array itself (char *[]) of the
        // messages 0.._sys_nerr.
        "_sys_errlist" => string::errlist_block(ctx),
        "_iob" => stdio::iob(ctx),
        // Wine: dlls/msvcrt/file.c MSVCRT___pioinfo (see stdio::pioinfo_var).
        "__pioinfo" => stdio::pioinfo_var(ctx),
        // The C locale's character class table, indexed -1 (EOF)..255.
        // Wine: dlls/msvcrt/locale.c MSVCRT__pctype (the C locale's pctype: ctype.c MSVCRT__ctype + 1).
        "_pctype" => {
            let table = string::pctype_table(ctx);
            block(ctx, "_pctype", ps, |ctx, a| write_ptr(ctx, a, table))
        }
        // Wine: dlls/msvcrt/data.c msvcrt_init_args: from GetVersionExW, _winver =
        // major << 8 | minor, _winmajor, _winminor, _osver = the build number.
        "_osver" | "_winmajor" | "_winminor" | "_winver" => {
            let key = match name {
                "_osver" => "_osver",
                "_winmajor" => "_winmajor",
                "_winminor" => "_winminor",
                _ => "_winver",
            };
            block(ctx, key, 4, |ctx, a| {
                let (major, minor, build) = os_version(ctx);
                let value = match key {
                    "_osver" => build,
                    "_winmajor" => major,
                    "_winminor" => minor,
                    _ => (major << 8) | minor,
                };
                ctx.memory.write::<u32>(a, value)
            })
        }
        // The multibyte character classes, indexed -1 (EOF)..255 (mbcp.rs).
        "_mbctype" => mbcp::mbctype_var(ctx),
        _ => return None,
    })
}

/// (major, minor, build) as kernel32's GetVersionExA reports them.
fn os_version(ctx: &mut Context) -> (u32, u32, u32) {
    let info = galloc(ctx, 148);
    ctx.memory.write::<u32>(info, 148);
    kernel32::GetVersionExA(ctx, crate::Ptr::new(info));
    let at = |ctx: &Context, o: u32| ctx.memory.read::<u32>(info.wrapping_add(o));
    let version = (at(ctx, 4), at(ctx, 8), at(ctx, 12));
    kernel32::lock().process_heap.free(&mut ctx.memory, info);
    version
}

#[win32_derive::dllexport(cdecl)]
pub fn __p__fmode(ctx: &mut Context) -> u32 {
    data_export(ctx, "_fmode").unwrap()
}

// Wine: dlls/msvcrt/data.c __p___argc: &__argc.
#[win32_derive::dllexport(cdecl)]
pub fn __p___argc(ctx: &mut Context) -> u32 {
    data_export(ctx, "__argc").unwrap_or(0)
}

// Wine: dlls/msvcrt/data.c __p___argv: &__argv.
#[win32_derive::dllexport(cdecl)]
pub fn __p___argv(ctx: &mut Context) -> u32 {
    data_export(ctx, "__argv").unwrap_or(0)
}

#[win32_derive::dllexport(cdecl)]
pub fn __p__commode(ctx: &mut Context) -> u32 {
    data_export(ctx, "_commode").unwrap()
}

#[win32_derive::dllexport(cdecl)]
pub fn _errno(ctx: &mut Context) -> u32 {
    tls(ctx) + Tls::ERRNO
}

#[win32_derive::dllexport(cdecl)]
pub fn __doserrno(ctx: &mut Context) -> u32 {
    tls(ctx) + Tls::DOSERRNO
}

/// int _XcptFilter(NTSTATUS ex, EXCEPTION_POINTERS *ptrs): the C runtime's filter for the
/// signal handlers (Wine: dlls/msvcrt/except.c _XcptFilter -> msvcrt_exception_filter).
// provenance: wine-informed dlls/msvcrt/except.c _XcptFilter
#[win32_derive::dllexport(cdecl)]
pub fn _XcptFilter(ctx: &mut Context, _ex: u32, ptrs: u32) -> i32 {
    startup::exception_filter(ctx, ptrs)
}

/// _ftol: convert st(0) to a 64-bit integer in edx:eax, truncating, and pop it. Its argument
/// is on the x87 stack (tc --functions inlines it at call sites; this serves the rest).
#[win32_derive::dllexport(cdecl)]
pub fn _ftol(ctx: &mut Context) -> u32 {
    let t = ctx.cpu.fpu.get(0).trunc();
    ctx.cpu.fpu.pop();
    let v: i64 = if t >= -9.223372036854776e18 && t < 9.223372036854776e18 {
        t as i64
    } else {
        i64::MIN
    };
    ctx.cpu.regs.edx = (v >> 32) as u32;
    v as u32
}
