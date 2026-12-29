//! _finite (imported by Microsoft's d3dx9_27 from the system msvcrt). Expected values from
//! Microsoft's documentation of _finite ("nonzero if its argument x is not infinite, that is, if
//! -INF < x < +INF; 0 if the argument is infinite or a NAN") and Wine's dlls/msvcrt/math.c
//! _finite, which agree: zeros, denormals and the largest finite values are finite.

use super::*;
use crate::test_util::context;

#[test]
fn finite_is_neither_infinity_nor_nan() {
    let mut ctx = context();
    for x in [
        0.0,
        -0.0,
        1.0,
        -1.5,
        f64::MIN_POSITIVE,
        4.9e-324,
        f64::MAX,
        f64::MIN,
    ] {
        assert_ne!(_finite(&mut ctx, x), 0, "{x:e}");
    }
    for x in [
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        -f64::NAN,
        f64::from_bits(0x7ff0_0000_0000_0001),
    ] {
        assert_eq!(_finite(&mut ctx, x), 0, "{:#x}", x.to_bits());
    }
}
