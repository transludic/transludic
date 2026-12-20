// SPDX-License-Identifier: LGPL-2.1-or-later
// Adapted from Wine's dlls/msvcrt (Copyright the Wine project authors); see the provenance markers.
//! Ports of Wine's msvcrt for msvcr71's importers (msvcp71 built from Wine's source,
//! Civilization IV): floating-point classes (_fpclass, _isnan) and the C locale's day and month
//! names (_Getdays, _Getmonths, _Gettnames) (tools/wineprobe/msvcrt_batch7). The Theseus-written
//! ones (_getpid, _beginthread, the security error handler) are in startup.rs.

// provenance: wine-port dlls/msvcrt/math.c _fpclass _isnan, locale.c _Getdays _Getmonths _Gettnames (LGPL-2.1-or-later)

use runtime::Context;

/// _fpclass's classes.
pub(super) const FPCLASS_SNAN: i32 = 0x1;
pub(super) const FPCLASS_QNAN: i32 = 0x2;
const FPCLASS_NINF: i32 = 0x4;
const FPCLASS_NN: i32 = 0x8;
const FPCLASS_ND: i32 = 0x10;
const FPCLASS_NZ: i32 = 0x20;
const FPCLASS_PZ: i32 = 0x40;
const FPCLASS_PD: i32 = 0x80;
const FPCLASS_PN: i32 = 0x100;
const FPCLASS_PINF: i32 = 0x200;

/// _fpclass as Wine's: the export (super::ms::_fpclass) adjusts it for Microsoft's runtimes.
// Wine: dlls/msvcrt/math.c _fpclass (by the exponent and the mantissa's bits; a NaN is quiet
// when the mantissa's top bit is set).
pub(super) fn fpclass_wine(num: f64) -> i32 {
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

// Wine: dlls/msvcrt/math.c _finite ((bits & ~sign) < 0x7ff << 52: not an infinity or a NaN).
// Microsoft's d3dx9_27 imports it from the system msvcrt (deusex-web plans/BUNDLED_MS_DLLS.md).
#[win32_derive::dllexport(cdecl)]
pub fn _finite(_ctx: &mut Context, num: f64) -> i32 {
    i32::from(num.to_bits() & !(1u64 << 63) < 0x7ffu64 << 52)
}

// Wine: dlls/msvcrt/math.c _isnan ((bits & ~sign) > 0x7ff0000000000000).
#[win32_derive::dllexport(cdecl)]
pub fn _isnan(_ctx: &mut Context, num: f64) -> i32 {
    i32::from(num.to_bits() & !(1u64 << 63) > 0x7ff0_0000_0000_0000)
}

/// The current locale's __lc_time_data block.
fn time_data(ctx: &mut Context) -> u32 {
    super::locale::time_data(ctx)
}

/// The strings str[i] of the time data at `td`.
fn time_str(ctx: &Context, td: u32, i: u32) -> Vec<u8> {
    let ps = super::ptr_size(ctx);
    let p = ctx
        .memory
        .read::<u32>(td.wrapping_add(super::locale::td::str(ps, i)));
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
    let ps = super::ptr_size(ctx);
    let size = if ver == 0 || ver >= 100 {
        super::locale::td::size(ps)
    } else {
        super::locale::td::refcount(ps).wrapping_add(4)
    };
    let strs: Vec<Vec<u8>> = (0..43).map(|i| time_str(ctx, td, i)).collect();
    let total = strs
        .iter()
        .fold(0u32, |n, s| n.wrapping_add(s.len() as u32).wrapping_add(1));
    // sizeof(__lc_time_data) rounds data[1] up to the struct's alignment.
    let ret = super::malloc(ctx, size.wrapping_add(ps).wrapping_add(total));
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
        super::write_ptr(
            ctx,
            ret.wrapping_add(super::locale::td::str(ps, i as u32)),
            at,
        );
        at = at.wrapping_add(s.len() as u32).wrapping_add(1);
    }
    ret
}
