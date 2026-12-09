//! The plain-C functions msvcr71's importers (msvcp71 built from Wine's source, Civilization IV)
//! need beyond the rest of msvcrt: floating-point classes, _getpid, _beginthread, the C
//! locale's day and month names (_Getdays, _Getmonths, _Gettnames) and msvcr70/71's security
//! error handler (tools/wineprobe/msvcrt_batch7).

use runtime::Context;

use super::{EINVAL, call_cdecl, set_errno, state};
use crate::kernel32;

/// _fpclass's classes.
const FPCLASS_SNAN: i32 = 0x1;
const FPCLASS_QNAN: i32 = 0x2;
const FPCLASS_NINF: i32 = 0x4;
const FPCLASS_NN: i32 = 0x8;
const FPCLASS_ND: i32 = 0x10;
const FPCLASS_NZ: i32 = 0x20;
const FPCLASS_PZ: i32 = 0x40;
const FPCLASS_PD: i32 = 0x80;
const FPCLASS_PN: i32 = 0x100;
const FPCLASS_PINF: i32 = 0x200;

// Wine: dlls/msvcrt/math.c _fpclass (by the exponent and the mantissa's bits; a NaN is quiet
// when the mantissa's top bit is set).
#[win32_derive::dllexport(cdecl)]
pub fn _fpclass(_ctx: &mut Context, num: f64) -> i32 {
    let u = num.to_bits();
    let e = (u >> 52) & 0x7ff;
    let s = u >> 63 != 0;
    match e {
        0 if u << 1 != 0 => {
            if s {
                FPCLASS_ND
            } else {
                FPCLASS_PD
            }
        }
        0 => {
            if s {
                FPCLASS_NZ
            } else {
                FPCLASS_PZ
            }
        }
        0x7ff if u << 12 != 0 => {
            if (u >> 51) & 1 != 0 {
                FPCLASS_QNAN
            } else {
                FPCLASS_SNAN
            }
        }
        0x7ff => {
            if s {
                FPCLASS_NINF
            } else {
                FPCLASS_PINF
            }
        }
        _ => {
            if s {
                FPCLASS_NN
            } else {
                FPCLASS_PN
            }
        }
    }
}

// Wine: dlls/msvcrt/math.c _isnan ((bits & ~sign) > 0x7ff0000000000000).
#[win32_derive::dllexport(cdecl)]
pub fn _isnan(_ctx: &mut Context, num: f64) -> i32 {
    i32::from(num.to_bits() & !(1u64 << 63) > 0x7ff0_0000_0000_0000)
}

// Wine: dlls/msvcrt/process.c _getpid (GetCurrentProcessId).
#[win32_derive::dllexport(cdecl)]
pub fn _getpid(ctx: &mut Context) -> i32 {
    kernel32::GetCurrentProcessId(ctx) as i32
}

/// _beginthread: run the cdecl `start(arg)` on a new thread, which ends with _endthread when it
/// returns. Returns the thread's handle, or -1 with EINVAL for no routine. The thread's handle is
/// closed when it ends (the caller's copy may be stale by then), as Wine does.
// Wine: dlls/msvcrt/thread.c _beginthread (MSVCRT_CHECK_PMT(start_address): -1; the trampoline
// stores the handle in the thread data, calls the routine, then _endthread)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn _beginthread(ctx: &mut Context, start: u32, _stack_size: u32, arg: u32) -> u32 {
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
        call_cdecl(ctx, start, &[arg]);
        // _endthread, returning instead of ExitThread: the exit code is 0.
        close_beginthread_handle(ctx);
        ctx.cpu.regs.eax = 0;
    });
    drop(lock);
    handle.to_raw()
}

/// Close the calling thread's _beginthread handle, if it has one.
fn close_beginthread_handle(ctx: &mut Context) {
    let handle = state().beginthread_handles.remove(&ctx.thread_id);
    if let Some(h) = handle {
        kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
    }
}

/// _endthread: end the calling thread with exit code 0, closing the handle _beginthread gave it.
// Wine: dlls/msvcrt/thread.c _endthread (CloseHandle(tls->handle) unless INVALID_HANDLE_VALUE,
// then _endthreadex(0)).
#[win32_derive::dllexport(cdecl)]
pub fn _endthread(ctx: &mut Context) {
    close_beginthread_handle(ctx);
    super::_endthreadex(ctx, 0);
}

/// The C locale's __lc_time_data block.
fn time_data(ctx: &mut Context) -> u32 {
    super::locale::c_time_data(ctx)
}

/// The strings str[i] of the time data at `td`.
fn time_str(ctx: &Context, td: u32, i: u32) -> Vec<u8> {
    let p = ctx.memory.read::<u32>(td.wrapping_add(i.wrapping_mul(4)));
    ctx.memory.read_cstr(p).to_vec()
}

/// A malloc'ed copy of `s` with its terminator, or 0.
fn malloc_str(ctx: &mut Context, s: &[u8]) -> u32 {
    let out = super::malloc(ctx, (s.len() as u32).wrapping_add(1));
    if out != 0 {
        crate::guest::write_bytes(&mut ctx.memory, out, s);
        ctx.memory.write::<u8>(out.wrapping_add(s.len() as u32), 0);
    }
    out
}

/// ":Sun:Sunday:Mon:Monday:...", malloc'ed: `short` names at `short_at`, the long ones at
/// `long_at`, `n` of each.
fn names(ctx: &mut Context, short_at: u32, long_at: u32, n: u32) -> u32 {
    let td = time_data(ctx);
    let mut out = Vec::new();
    for i in 0..n {
        out.push(b':');
        out.extend(time_str(ctx, td, short_at.wrapping_add(i)));
        out.push(b':');
        out.extend(time_str(ctx, td, long_at.wrapping_add(i)));
    }
    malloc_str(ctx, &out)
}

// Wine: dlls/msvcrt/locale.c _Getdays (malloc'ed ":short:long" for each day).
#[win32_derive::dllexport(cdecl)]
pub fn _Getdays(ctx: &mut Context) -> u32 {
    names(ctx, 0, 7, 7)
}

// Wine: dlls/msvcrt/locale.c _Getmonths (malloc'ed ":short:long" for each month).
#[win32_derive::dllexport(cdecl)]
pub fn _Getmonths(ctx: &mut Context) -> u32 {
    names(ctx, 14, 26, 12)
}

/// _Gettnames: a malloc'ed copy of the locale's __lc_time_data whose str[] point at copies of
/// the strings after it (the wide pointers are copied as they are).
// Wine: dlls/msvcrt/locale.c _Gettnames (memcpy of the struct, then the 43 strings into data[]
// from sizeof(__lc_time_data)'s data offset; _MSVCR_VER < 110 copies no wide strings).
#[win32_derive::dllexport(cdecl)]
pub fn _Gettnames(ctx: &mut Context) -> u32 {
    let td = time_data(ctx);
    // msvcrt.dll's (and msvcr100's) struct has the wide pointers after the refcount; msvcr70-90's
    // ends at the refcount (msvcrt.h: wstr only for _MSVCR_VER == 0 || _MSVCR_VER >= 100).
    let ver = super::version::msvcr_ver();
    let size = if ver == 0 || ver >= 100 {
        super::locale::TIME_SIZE
    } else {
        43 * 4 + 12
    };
    let strs: Vec<Vec<u8>> = (0..43).map(|i| time_str(ctx, td, i)).collect();
    let total = strs
        .iter()
        .fold(0u32, |n, s| n.wrapping_add(s.len() as u32).wrapping_add(1));
    // sizeof(__lc_time_data) rounds data[1] up to the struct's alignment.
    let ret = super::malloc(ctx, size.wrapping_add(4).wrapping_add(total));
    if ret == 0 {
        return 0;
    }
    let head = crate::guest::bytes(&ctx.memory, td, size as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    crate::guest::write_bytes(&mut ctx.memory, ret, &head);
    let mut at = ret.wrapping_add(size);
    for (i, s) in strs.iter().enumerate() {
        crate::guest::write_bytes(&mut ctx.memory, at, s);
        ctx.memory.write::<u8>(at.wrapping_add(s.len() as u32), 0);
        ctx.memory
            .write::<u32>(ret.wrapping_add((i as u32).wrapping_mul(4)), at);
        at = at.wrapping_add(s.len() as u32).wrapping_add(1);
    }
    ret
}

/// _set_security_error_handler (msvcr70 and msvcr71 only): install the handler that
/// __security_error_handler calls, returning the previous one.
// Wine: dlls/msvcrt/except.c _set_security_error_handler (_MSVCR_VER 70..=71; pe-interp exports
// it only there: exported_in).
#[win32_derive::dllexport(cdecl)]
pub fn _set_security_error_handler(_ctx: &mut Context, handler: u32) -> u32 {
    std::mem::replace(&mut state().security_error_handler, handler)
}

/// __security_error_handler (msvcr70/71): /GS's buffer overrun report. Calls the installed
/// handler, then ends the process with _exit(3).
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
