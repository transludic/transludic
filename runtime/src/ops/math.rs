use super::int::Int;
use crate::{FlagSet, Flags};

#[inline(always)]
fn sbb_impl<I: Int>(x: I, y: I, b: bool, flags: &mut impl FlagSet) -> I {
    let z = if b { y.wrapping_add(&I::one()) } else { y };
    let (result, borrow) = x.overflowing_sub(&z);
    flags.set(Flags::CF, borrow || (b && z == I::zero()));
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::SF, result.high_bit().is_one());
    // Overflow is true exactly when the high (sign) bits are like:
    //   x  y  result
    //   0  1  1  (pos + pos => negative)
    //   1  0  0  (neg - pos => positive)
    let of = ((x ^ y) & (x ^ result)).high_bit().is_one();
    flags.set(Flags::OF, of);
    flags.set(Flags::AF, ((x ^ y ^ result).low_byte() & 0x10) != 0);
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

#[inline(always)]
pub fn sbb<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    sbb_impl(x, y, flags.contains(Flags::CF), flags)
}

#[inline(always)]
pub fn sub<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    sbb_impl(x, y, false, flags)
}

#[inline(always)]
pub fn add<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    addc(x, y, I::zero(), flags)
}

#[inline(always)]
pub fn addc<I: Int>(x: I, y: I, z: I, flags: &mut impl FlagSet) -> I {
    let result = x.wrapping_add(&y.wrapping_add(&z));
    flags.set(Flags::CF, result < x || (result == x && !z.is_zero()));
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::SF, result.high_bit().is_one());
    // Overflow is true exactly when the high (sign) bits are like:
    //   x  y  result
    //   0  0  1
    //   1  1  0
    let of = ((x ^ !y) & (x ^ result)).high_bit().is_one();
    flags.set(Flags::OF, of);
    flags.set(Flags::AF, ((x ^ y ^ result).low_byte() & 0x10) != 0);
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

#[inline(always)]
pub fn and<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    let result = x & y;
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::SF, result.high_bit().is_one());
    flags.set(Flags::OF, false);
    flags.set(Flags::CF, false);
    flags.set(Flags::AF, false);
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

/// or: Logical Inclusive OR
#[inline(always)]
pub fn or<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    let result = x | y;
    flags.remove(Flags::OF | Flags::CF | Flags::AF);
    flags.set(Flags::SF, result.high_bit().is_one());
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

/// neg: Two's Complement Negation
#[inline(always)]
pub fn neg<I: Int>(x: I, flags: &mut impl FlagSet) -> I {
    let (result, _) = I::zero().overflowing_sub(&x);
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::SF, result.high_bit().is_one());
    flags.set(Flags::CF, !result.is_zero());
    // Only the most negative value overflows: it is the one input whose
    // negation is still negative.
    let of = x.high_bit().is_one() && result.high_bit().is_one();
    flags.set(Flags::OF, of);
    flags.set(Flags::AF, (x.low_byte() & 0x0f) != 0);
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

#[inline(always)]
pub fn dec<I: Int>(x: I, flags: &mut impl FlagSet) -> I {
    let old_cf = flags.contains(Flags::CF);
    let result = sub(x, I::one(), flags);
    flags.set(Flags::CF, old_cf);
    result
}

#[inline(always)]
pub fn inc<I: Int>(x: I, flags: &mut impl FlagSet) -> I {
    let old_cf = flags.contains(Flags::CF);
    let result = add(x, I::one(), flags);
    flags.set(Flags::CF, old_cf);
    result
}

/// xor: Logical Exclusive OR
#[inline(always)]
pub fn xor<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    let result = x ^ y;
    // The OF and CF flags are cleared; the SF, ZF, and PF flags are set according to the result. The state of the AF flag is undefined.
    flags.remove(Flags::OF);
    flags.remove(Flags::CF);
    flags.remove(Flags::AF);
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::SF, result.high_bit().is_one());
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

/// Shared impl of mul_rmXX.  The trick is to pass in a higher width int,
/// e.g. x as u32 for the 16-bit mul, so there is enough space in the result.
#[inline(always)]
pub fn mul<I: Int>(x: I, y: I, flags: &mut impl FlagSet) -> I {
    let res = x.mul(y);
    let tophalf = res.shr(I::bits() / 2);
    flags.set(Flags::OF, !tophalf.is_zero());
    flags.set(Flags::CF, !tophalf.is_zero());
    res
}

/// Shared impl of div_rmXX. The caller passes a doubled-width dividend and
/// a widened divisor and receives quotient and remainder separately.
#[inline]
pub fn div<I: Int>(x: I, y: I) -> (I, I) {
    (x / y, x % y)
}

/// One-argument imul, 64 bit inputs: the 128-bit product (rdx:rax).
#[inline(always)]
pub fn imul1_64(x: u64, y: u64, flags: &mut impl FlagSet) -> u128 {
    let res = (x as i64 as i128 * y as i64 as i128) as u128;
    let flag = res != (res as u64 as i64 as i128 as u128);
    flags.set(Flags::CF, flag);
    flags.set(Flags::OF, flag);
    res
}

/// Two or three-argument imul, 64 bit inputs.
#[inline(always)]
pub fn imul2_64(x: u64, y: u64, flags: &mut impl FlagSet) -> u64 {
    let (res, overflow) = (x as i64).overflowing_mul(y as i64);
    flags.set(Flags::CF, overflow);
    flags.set(Flags::OF, overflow);
    res as u64
}

/// One-argument imul, 32 bit inputs.
#[inline(always)]
pub fn imul1_32(x: u32, y: u32, flags: &mut impl FlagSet) -> u64 {
    let x = x as i32;
    let y = y as i32;
    let res = (x as i64 * y as i64) as u64;
    let flag = res != (res as u32 as i32 as i64 as u64);
    flags.set(Flags::CF, flag);
    flags.set(Flags::OF, flag);
    res
}

/// One-argument imul, 16 bit inputs.
#[inline(always)]
pub fn imul1_16(x: u16, y: u16, flags: &mut impl FlagSet) -> u32 {
    let x = x as i16;
    let y = y as i16;
    let res = (x as i32 * y as i32) as u32;
    let flag = res != (res as u16 as i16 as i32 as u32);
    flags.set(Flags::CF, flag);
    flags.set(Flags::OF, flag);
    res
}

/// One-argument imul, 8 bit inputs.
#[inline(always)]
pub fn imul1_8(x: u8, y: u8, flags: &mut impl FlagSet) -> u16 {
    let x = x as i8;
    let y = y as i8;
    let res = (x as i16 * y as i16) as u16;
    let flag = res != (res as u8 as i8 as i16 as u16);
    flags.set(Flags::CF, flag);
    flags.set(Flags::OF, flag);
    res
}

/// Two or three-argument imul, 32 bit inputs.
#[inline(always)]
pub fn imul2_32(x: u32, y: u32, flags: &mut impl FlagSet) -> u32 {
    let x = x as i32;
    let y = y as i32;
    let (res, overflow) = x.overflowing_mul(y);
    flags.set(Flags::CF, overflow);
    flags.set(Flags::OF, overflow);
    res as u32
}

/// Two or three-argument imul, 16 bit inputs.
#[inline(always)]
pub fn imul2_16(x: u16, y: u16, flags: &mut impl FlagSet) -> u16 {
    let x = x as i16;
    let y = y as i16;
    let (res, overflow) = x.overflowing_mul(y);
    flags.set(Flags::CF, overflow);
    flags.set(Flags::OF, overflow);
    res as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sbb8(x: u8, y: u8, carry: bool) -> (u8, Flags) {
        let mut flags = Flags::default();
        flags.set(Flags::CF, carry);
        let result = sbb(x, y, &mut flags);
        (result, flags)
    }

    fn neg8(x: u8) -> (u8, Flags) {
        let mut flags = Flags::default();
        let result = neg(x, &mut flags);
        (result, flags)
    }

    #[test]
    fn neg_flags() {
        let (result, flags) = neg8(0x00);
        assert_eq!(result, 0x00);
        assert_eq!(flags.to_string(), "PF ZF");

        let (result, flags) = neg8(0x01);
        assert_eq!(result, 0xff);
        assert_eq!(flags.to_string(), "CF PF AF SF");

        let (result, flags) = neg8(0xff);
        assert_eq!(result, 0x01);
        assert_eq!(flags.to_string(), "CF AF");

        let (result, flags) = neg8(0x80);
        assert_eq!(result, 0x80);
        assert_eq!(flags.to_string(), "CF SF OF");

        let (result, flags) = neg8(0x10);
        assert_eq!(result, 0xf0);
        assert_eq!(flags.to_string(), "CF PF SF");
    }

    #[test]
    fn sbb_edge_cases() {
        let (result, flags) = sbb8(0x00, 0x7f, true);
        assert_eq!(result, 0x80);
        assert_eq!(flags.to_string(), "CF AF SF");

        let (result, flags) = sbb8(0x80, 0x00, true);
        assert_eq!(result, 0x7f);
        assert_eq!(flags.to_string(), "AF OF");

        let (result, flags) = sbb8(0x00, 0xff, true);
        assert_eq!(result, 0x00);
        assert_eq!(flags.to_string(), "CF PF AF ZF");

        let (result, flags) = sbb8(0x01, 0x00, true);
        assert_eq!(result, 0x00);
        assert_eq!(flags.to_string(), "PF ZF");
    }

    #[test]
    fn af_exhaustive_u8() {
        for x in 0u8..=255 {
            // neg: AF iff low nibble != 0
            let mut f = Flags::AF;
            let _ = neg(x, &mut f);
            assert_eq!(f.contains(Flags::AF), (x & 0x0f) != 0, "neg {x:#x}");

            // inc: AF iff (x & 0xf) + 1 >= 16
            let mut f = Flags::empty();
            let _ = inc(x, &mut f);
            assert_eq!(f.contains(Flags::AF), (x & 0x0f) == 0x0f, "inc {x:#x}");

            // dec: AF iff (x & 0xf) == 0
            let mut f = Flags::empty();
            let _ = dec(x, &mut f);
            assert_eq!(f.contains(Flags::AF), (x & 0x0f) == 0x00, "dec {x:#x}");

            for y in 0u8..=255 {
                for c in [0u8, 1u8] {
                    // add / adc: AF iff (x & 0xf) + (y & 0xf) + c >= 16
                    let want_add = (x & 0x0f) + (y & 0x0f) + c >= 0x10;
                    let mut f = Flags::empty();
                    let _ = addc(x, y, c, &mut f);
                    assert_eq!(f.contains(Flags::AF), want_add, "addc({x:#x}, {y:#x}, {c})");
                    let mut lf = crate::LFlags::from_flags(Flags::AF);
                    let _ = addc(x, y, c, &mut lf);
                    assert_eq!(lf.af, want_add, "LFlags addc({x:#x}, {y:#x}, {c})");

                    // sub / sbb: AF iff (x & 0xf) < (y & 0xf) + c
                    let want_sub = (x & 0x0f) < (y & 0x0f) + c;
                    let mut f = Flags::empty();
                    f.set(Flags::CF, c != 0);
                    let _ = sbb(x, y, &mut f);
                    assert_eq!(f.contains(Flags::AF), want_sub, "sbb({x:#x}, {y:#x}, {c})");
                    let mut lf = crate::LFlags::from_flags(Flags::AF);
                    lf.cf = c != 0;
                    let _ = sbb(x, y, &mut lf);
                    assert_eq!(lf.af, want_sub, "LFlags sbb({x:#x}, {y:#x}, {c})");
                }
            }
        }
    }
}
