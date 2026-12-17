//! difftime (Crysis imports it from msvcrt.dll), written from the C standard: the difference
//! time1 - time0 in seconds, as a double.
// provenance-default: clean (written from the C standard and FreeBSD's tzcode, not Wine's msvcrt)

use runtime::Context;

/// difftime: `time1 - time0` as a double. On win32, msvcrt.dll's difftime is _difftime32 (32-bit
/// time_t arguments), so both convert to double exactly and the subtraction can't overflow.
// FreeBSD: lib/libc/stdtime/difftime.c (time_t narrower than double: convert, then subtract)
// Wine: dlls/msvcrt/msvcrt.spec difftime (win32: _difftime32, two 32-bit time_t arguments)
#[win32_derive::dllexport(cdecl)]
pub fn difftime(_ctx: &mut Context, time1: i32, time0: i32) -> f64 {
    f64::from(time1) - f64::from(time0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C11 7.27.2.2: difftime returns time1 - time0 in seconds; exact at the 32-bit extremes.
    #[test]
    fn difftime_is_time1_minus_time0() {
        let mut ctx = crate::test_util::context();
        assert_eq!(difftime(&mut ctx, 100, 40), 60.0);
        assert_eq!(difftime(&mut ctx, 40, 100), -60.0);
        assert_eq!(difftime(&mut ctx, 0, 0), 0.0);
        assert_eq!(
            difftime(&mut ctx, i32::MAX, i32::MIN),
            4_294_967_295.0,
            "no 32-bit overflow"
        );
        assert_eq!(difftime(&mut ctx, i32::MIN, i32::MAX), -4_294_967_295.0);
    }
}
