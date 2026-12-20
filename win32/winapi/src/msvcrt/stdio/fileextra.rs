//! The last exports Wine's msvcrt file.c conformance test looks up: _getmaxstdio/_setmaxstdio,
//! _get_fmode/_set_fmode and fopen_s/_wfopen_s.
//!
//! Expected behaviour: tools/wineprobe/msvcrt_file_misc in deusex-web (copies in ../probes).
//! Microsoft's msvcrt.dll 6.00 and msvcr71.dll 7.10, run natively, have _getmaxstdio and
//! _setmaxstdio but not the other four (later msvcrt.dll builds and msvcr80 added them), so for
//! those Wine 12's run is the reference.

use super::*;
use std::sync::atomic::{AtomicI32, Ordering};

/// _getmaxstdio's value: 512 at start (Microsoft's 6.00 and 7.10 and Wine:
/// "_getmaxstdio initial=512").
static MAX_STDIO: AtomicI32 = AtomicI32::new(512);

/// _getmaxstdio: how many streams the program may have open at once (_setmaxstdio's last value).
// Wine: dlls/msvcrt/file.c _getmaxstdio.
#[win32_derive::dllexport(cdecl)]
pub fn _getmaxstdio(_ctx: &mut Context) -> i32 {
    MAX_STDIO.load(Ordering::Relaxed)
}

/// _setmaxstdio: a new stream limit in 20..=2048, returned; -1 for anything else, the limit and
/// errno unchanged (Microsoft's 6.00 and 7.10 and Wine agree: "_setmaxstdio(2049)=-1 errno=0",
/// "_setmaxstdio(19)=-1"). Streams here are allocated as needed, so the limit is only reported.
// Wine: dlls/msvcrt/file.c _setmaxstdio (MSVCRT__IOB_ENTRIES..MSVCRT_MAX_FILES).
#[win32_derive::dllexport(cdecl)]
pub fn _setmaxstdio(_ctx: &mut Context, newmax: i32) -> i32 {
    if !(20..=2048).contains(&newmax) {
        return -1;
    }
    MAX_STDIO.store(newmax, Ordering::Relaxed);
    newmax
}

/// _get_fmode: *pmode = _fmode, 0; EINVAL (returned and in errno) for a NULL pointer.
// Wine: dlls/msvcrt/data.c _get_fmode (MSVCRT_CHECK_PMT(mode)); Wine 12: "_get_fmode=0
// mode=0x4000 errno=0".
#[win32_derive::dllexport(cdecl)]
pub fn _get_fmode(ctx: &mut Context, pmode: u32) -> i32 {
    if pmode == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    let mode =
        crate::msvcrt::data_export(ctx, "_fmode").map_or(O_TEXT, |a| ctx.memory.read::<i32>(a));
    ctx.memory.write::<i32>(pmode, mode);
    0
}

/// _set_fmode: _fmode = _O_TEXT or _O_BINARY, 0; anything else (0 included) is EINVAL,
/// returned and in errno, _fmode unchanged (Wine 12: "_set_fmode(0x1234)=22 errno=22
/// mode=0x8000", "_set_fmode(0)=22").
// Wine: dlls/msvcrt/data.c _set_fmode (MSVCRT_CHECK_PMT on the two modes).
#[win32_derive::dllexport(cdecl)]
pub fn _set_fmode(ctx: &mut Context, mode: i32) -> i32 {
    if mode != O_TEXT && mode != O_BINARY {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    if let Some(a) = crate::msvcrt::data_export(ctx, "_fmode") {
        ctx.memory.write::<i32>(a, mode);
    }
    0
}

/// fopen_s/_wfopen_s's work: *pfile = the stream, 0; on failure *pfile = NULL and errno's value
/// returned (Wine 12: "fopen_s(missing)=2 errno=2 file=NULL", "fopen_s(bad mode)=22"). A NULL
/// pfile, name or mode is EINVAL with *pfile untouched.
fn fopen_s_with(ctx: &mut Context, pfile: u32, name: Option<String>, mode: Option<String>) -> i32 {
    let (Some(name), Some(mode)) = (name, mode) else {
        set_errno(ctx, EINVAL);
        return EINVAL;
    };
    if pfile == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    let file = match open(ctx, &name, &mode) {
        Some((fd, stream)) => {
            let file = new_file(ctx);
            file_from(ctx, file, fd, stream)
        }
        None => 0,
    };
    crate::msvcrt::write_ptr(ctx, pfile, file);
    if file == 0 {
        let at = crate::msvcrt::_errno(ctx);
        return ctx.memory.read::<i32>(at);
    }
    0
}

/// fopen_s: fopen with the stream through `pfile` and an error code returned.
// Wine: dlls/msvcrt/file.c fopen_s (MSVCRT_CHECK_PMT on the three pointers, then fopen;
// *pfile = its result, errno returned when NULL).
#[win32_derive::dllexport(cdecl)]
pub fn fopen_s(ctx: &mut Context, pfile: u32, name: u32, mode: u32) -> i32 {
    let name = (name != 0).then(|| ctx.memory.read_str(name));
    let mode = (mode != 0).then(|| ctx.memory.read_str(mode));
    fopen_s_with(ctx, pfile, name, mode)
}

/// _wfopen_s: fopen_s with UTF-16 name and mode.
// Wine: dlls/msvcrt/file.c _wfopen_s (as fopen_s, through _wfopen).
#[win32_derive::dllexport(cdecl)]
pub fn _wfopen_s(ctx: &mut Context, pfile: u32, name: u32, mode: u32) -> i32 {
    let name = (name != 0).then(|| read_wide(ctx, name));
    let mode = (mode != 0).then(|| read_wide(ctx, mode));
    fopen_s_with(ctx, pfile, name, mode)
}
