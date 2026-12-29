//! difftime, _difftime32 and _difftime64 (Crysis imports difftime from msvcrt.dll), written
//! from the C standard, Microsoft's documentation and Microsoft's own msvcrt.dll 6.00 and msvcr71
//! 7.10 (plain difftime): the difference time1 - time0 in seconds, as a double.
// provenance-default: clean (written from the C standard, FreeBSD's tzcode and Microsoft's docs, not Wine's msvcrt)

use super::{EINVAL, set_errno};
use runtime::Context;

/// `time1 - time0` as a double, after Microsoft's documented parameter check: "If either of the
/// parameters is zero or negative, the invalid parameter handler is invoked ... If execution is
/// allowed to continue, these functions return 0 and set errno to EINVAL." That page documents
/// the msvcr80+ CRTs (_difftime32/_difftime64); the CRT's checks don't call an installed handler
/// here (see _set_invalid_parameter_handler, which logs that with faked!), they set errno and
/// return. No native msvcr80+ was measured, so whether zero is rejected there (or only
/// negatives) is unverified. Plain 32-bit difftime on msvcrt.dll and msvcr70/71 doesn't check
/// at all: see difftime.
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

/// difftime: in a 32-bit program, Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 compute
/// `(double)(int32)(time1 - time0)` with no parameter check and no errno: an integer sub, then
/// fild (source=native-ms: msvcrt.dll 6.00.8797.0 difftime at 0x78026d23, msvcr71.dll
/// 7.10.3052.4 at 0x7c37157f, both `mov eax,[t1]; sub eax,[t0]; fild dword`; probes
/// msvcrt_difftime.native.txt and .msvcr71.native.txt). So difftime(t, 0) is t and
/// difftime(INT_MAX, INT_MIN) wraps to -1.0. Only msvcrt.dll and msvcr70/71 export plain
/// difftime (msvcr70 assumed to match 7.10; not measured). In a 64-bit program it is
/// _difftime64 (issue 0917: x64 programs' time_t is 64 bits); no native 64-bit msvcrt.dll was
/// measured, so that path keeps the documented check. The Win64 wrapper hands over only the
/// low halves of the argument slots, so the 64-bit path reads the whole homed slots (rsp + 8,
/// rsp + 16; see winapi::win64_home).
// Wine: dlls/msvcrt/msvcrt.spec difftime (-arch=win32 _difftime32, -arch=win64 _difftime64)
#[win32_derive::dllexport(cdecl)]
pub fn difftime(ctx: &mut Context, time1: i32, time0: i32) -> f64 {
    if ctx.cpu.long_mode() {
        let sp = crate::rsp(ctx);
        let t1 = ctx.memory.read::<i64>(sp.wrapping_add(8));
        let t0 = ctx.memory.read::<i64>(sp.wrapping_add(16));
        diff(ctx, t1, t0)
    } else if super::version::msvcr_ver() < 80 {
        f64::from(time1.wrapping_sub(time0))
    } else {
        _difftime32(ctx, time1, time0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msvcrt::errno_value;
    use crate::test_util::in_own_process;

    /// Expected values: C11 7.27.2.2 (time1 - time0 in seconds) and Microsoft's docs for the
    /// msvcr80+ functions (zero or negative: 0 and errno EINVAL).
    #[test]
    fn difftime32_64_check_their_parameters() {
        in_own_process(
            concat!(module_path!(), "::difftime32_64_check_their_parameters"),
            || {
                let mut ctx = crate::msvcrt::tests::ctx();
                set_errno(&mut ctx, 0);
                assert_eq!(_difftime32(&mut ctx, 100, 40), 60.0);
                assert_eq!(_difftime32(&mut ctx, 40, 100), -60.0);
                assert_eq!(
                    errno_value(&mut ctx),
                    0,
                    "valid arguments leave errno alone"
                );
                for (t1, t0) in [(0, 0), (100, 0), (0, 100), (-1, 100), (100, -1)] {
                    set_errno(&mut ctx, 0);
                    assert_eq!(
                        _difftime32(&mut ctx, t1, t0),
                        0.0,
                        "_difftime32({t1}, {t0})"
                    );
                    assert_eq!(
                        errno_value(&mut ctx),
                        EINVAL,
                        "_difftime32({t1}, {t0}) errno"
                    );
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

    /// source=native-ms: plain 32-bit difftime as Microsoft's msvcrt.dll 6.00.8797.0 and
    /// msvcr71.dll 7.10.3052.4 return it (deusex-web's tools/wineprobe/msvcrt_difftime.c, run
    /// with each native DLL): `(double)(int32)(time1 - time0)`, no check, errno untouched.
    #[test]
    fn difftime_matches_native_ms() {
        const MS600: &str = include_str!("probes/msvcrt_difftime.native.txt");
        const MS71: &str = include_str!("probes/msvcrt_difftime.msvcr71.native.txt");
        in_own_process(
            concat!(module_path!(), "::difftime_matches_native_ms"),
            || {
                for (ver, probe) in [(0, MS600), (71, MS71)] {
                    crate::msvcrt::version::set_msvcr_ver(ver);
                    let mut ctx = crate::msvcrt::tests::ctx();
                    let mut rows = 0;
                    for line in probe.lines().filter(|l| l.starts_with("difftime(")) {
                        let (call, rest) = line.split_once('=').unwrap();
                        let (want, errno) = rest.split_once(" errno=").unwrap();
                        let (t1, t0) = call["difftime(".len()..call.len() - 1]
                            .split_once(',')
                            .unwrap();
                        let (t1, t0): (i32, i32) = (t1.parse().unwrap(), t0.parse().unwrap());
                        set_errno(&mut ctx, 0);
                        let got = difftime(&mut ctx, t1, t0);
                        assert_eq!(got, want.parse::<f64>().unwrap(), "{ver}: {line}");
                        assert_eq!(
                            errno_value(&mut ctx),
                            errno.parse::<i32>().unwrap(),
                            "{ver}: {line} errno"
                        );
                        rows += 1;
                    }
                    assert_eq!(rows, 11, "{ver}: probe rows");
                    // The reviewed cases, spelled out.
                    assert_eq!(difftime(&mut ctx, 1_700_000_000, 0), 1_700_000_000.0);
                    assert_eq!(difftime(&mut ctx, i32::MAX, i32::MIN), -1.0);
                }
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
