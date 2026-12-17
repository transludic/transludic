//! difftime, _difftime32 and _difftime64 (Crysis imports difftime from msvcrt.dll), written
//! from the C standard and Microsoft's documentation: the difference time1 - time0 in seconds,
//! as a double.
// provenance-default: clean (written from the C standard, FreeBSD's tzcode and Microsoft's docs, not Wine's msvcrt)

use super::{EINVAL, set_errno};
use runtime::Context;

/// `time1 - time0` as a double, after Microsoft's parameter check: "If either of the parameters
/// is zero or negative, the invalid parameter handler is invoked ... If execution is allowed to
/// continue, these functions return 0 and set errno to EINVAL." The CRT's checks don't call an
/// installed handler here (see _set_invalid_parameter_handler, which logs that with faked!);
/// they set errno and return, as msvcrt.dll's do.
// Microsoft: learn.microsoft.com c-runtime-library/reference/difftime-difftime32-difftime64
// FreeBSD: lib/libc/stdtime/difftime.c (time_t within double's exact range: convert, then
// subtract; Microsoft's time_t ends in the year 3000, far below 2^53 seconds)
fn diff(ctx: &mut Context, time1: i64, time0: i64) -> f64 {
    if time1 <= 0 || time0 <= 0 {
        set_errno(ctx, EINVAL);
        return 0.0;
    }
    time1 as f64 - time0 as f64
}

/// _difftime32: two 32-bit time_t arguments.
// Wine: dlls/msvcrt/msvcrt.spec _difftime32(long long)
#[win32_derive::dllexport(cdecl)]
pub fn _difftime32(ctx: &mut Context, time1: i32, time0: i32) -> f64 {
    diff(ctx, i64::from(time1), i64::from(time0))
}

/// _difftime64: two 64-bit time_t arguments.
// Wine: dlls/msvcrt/msvcrt.spec _difftime64(int64 int64)
#[win32_derive::dllexport(cdecl)]
pub fn _difftime64(ctx: &mut Context, time1: u64, time0: u64) -> f64 {
    diff(ctx, time1 as i64, time0 as i64)
}

/// difftime: _difftime32 in a 32-bit program, _difftime64 in a 64-bit one (issue 0917: x64
/// programs' time_t is 64 bits). The Win64 wrapper hands over only the low halves of the
/// argument slots, so the 64-bit path reads the whole homed slots (rsp + 8, rsp + 16; see
/// winapi::win64_home).
// Wine: dlls/msvcrt/msvcrt.spec difftime (-arch=win32 _difftime32, -arch=win64 _difftime64)
#[win32_derive::dllexport(cdecl)]
pub fn difftime(ctx: &mut Context, time1: i32, time0: i32) -> f64 {
    if ctx.cpu.long_mode() {
        let sp = crate::rsp(ctx);
        let t1 = ctx.memory.read::<i64>(sp.wrapping_add(8));
        let t0 = ctx.memory.read::<i64>(sp.wrapping_add(16));
        diff(ctx, t1, t0)
    } else {
        _difftime32(ctx, time1, time0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msvcrt::errno_value;
    use crate::test_util::in_own_process;

    /// Expected values: C11 7.27.2.2 (time1 - time0 in seconds) and Microsoft's docs (zero or
    /// negative: 0 and errno EINVAL).
    #[test]
    fn difftime_checks_its_parameters() {
        in_own_process(
            concat!(module_path!(), "::difftime_checks_its_parameters"),
            || {
                let mut ctx = crate::msvcrt::tests::ctx();
                for f in [difftime, _difftime32] {
                    set_errno(&mut ctx, 0);
                    assert_eq!(f(&mut ctx, 100, 40), 60.0);
                    assert_eq!(f(&mut ctx, 40, 100), -60.0);
                    assert_eq!(
                        errno_value(&mut ctx),
                        0,
                        "valid arguments leave errno alone"
                    );
                    for (t1, t0) in [(0, 0), (100, 0), (0, 100), (-1, 100), (100, -1)] {
                        set_errno(&mut ctx, 0);
                        assert_eq!(f(&mut ctx, t1, t0), 0.0, "difftime({t1}, {t0})");
                        assert_eq!(errno_value(&mut ctx), EINVAL, "difftime({t1}, {t0}) errno");
                    }
                }
                // _difftime64 keeps the high halves.
                const T: u64 = 0x1_0000_0000;
                assert_eq!(_difftime64(&mut ctx, T + 100, T), 100.0);
                assert_eq!(_difftime64(&mut ctx, T, 1), 4_294_967_295.0);
                set_errno(&mut ctx, 0);
                assert_eq!(
                    _difftime64(&mut ctx, T, u64::MAX),
                    0.0,
                    "-1 as a 64-bit time_t"
                );
                assert_eq!(errno_value(&mut ctx), EINVAL);
            },
        );
    }

    /// Which runtimes export which name. Wine: msvcrt.spec has difftime, _difftime32 and
    /// _difftime64; msvcr70.spec and msvcr71.spec difftime alone; msvcr80.spec, msvcr90.spec and
    /// later only _difftime32 and _difftime64.
    #[test]
    fn difftime_exports_per_runtime() {
        use crate::msvcrt::exported_in;
        for (ver, plain, sized) in [(0, true, true), (70, true, false), (71, true, false)] {
            assert_eq!(exported_in("difftime", ver), plain, "difftime in {ver}");
            assert_eq!(
                exported_in("_difftime32", ver),
                sized,
                "_difftime32 in {ver}"
            );
            assert_eq!(
                exported_in("_difftime64", ver),
                sized,
                "_difftime64 in {ver}"
            );
        }
        for ver in [80, 90, 100] {
            assert!(!exported_in("difftime", ver), "difftime in {ver}");
            assert!(exported_in("_difftime32", ver), "_difftime32 in {ver}");
            assert!(exported_in("_difftime64", ver), "_difftime64 in {ver}");
        }
    }

    /// A 64-bit program's difftime is _difftime64: whole 8-byte argument slots.
    #[cfg(feature = "x64")]
    #[test]
    fn difftime_x64_is_difftime64() {
        in_own_process(
            concat!(module_path!(), "::difftime_x64_is_difftime64"),
            || {
                use crate::msvcrt::tests::A;
                const T: i64 = 0x1_0000_0000;
                let mut ctx = crate::msvcrt::tests::ctx();
                ctx.cpu.long_mode = true;
                ctx.cpu64.regs.rsp = u64::from(A);
                ctx.memory.write::<i64>(A + 8, T + 100);
                ctx.memory.write::<i64>(A + 16, T);
                // The wrapper passes the slots' low halves: 100 and 0.
                assert_eq!(difftime(&mut ctx, 100, 0), 100.0);
                ctx.memory.write::<i64>(A + 16, -1);
                set_errno(&mut ctx, 0);
                assert_eq!(difftime(&mut ctx, 100, -1), 0.0);
                assert_eq!(errno_value(&mut ctx), EINVAL);
            },
        );
    }
}
