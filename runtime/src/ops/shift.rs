use super::int::Int;
use crate::{FlagSet, Flags};

/// The bits of a shift or rotate count the hardware uses: 5, or 6 for 64-bit operands.
#[inline(always)]
fn count_mask<I: Int>() -> u8 {
    if I::bits() == 64 { 63 } else { 31 }
}

#[inline(always)]
pub fn shl<I: Int + num_traits::WrappingShl>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    let bits = I::bits() as u8;
    let y = y & count_mask::<I>();
    if y == 0 {
        return x;
    }

    // Carry is the highest bit that will be shifted out.
    let cf = if y <= bits {
        (x >> (bits - y) as usize & I::one()).is_one()
    } else {
        false
    };
    let val = if y < bits { x << y as usize } else { I::zero() };

    flags.set(Flags::CF, cf);
    let msb = val.high_bit().is_one();
    flags.set(Flags::SF, msb);
    // Note: OF only defined for 1-bit rotates.
    // "For left shifts, the OF flag is set to 0 if the mostsignificant bit of the result is the
    // same as the CF flag (that is, the top two bits of the original operand were the same) [...]"
    flags.set(
        Flags::OF,
        x.shr(I::bits() - 1).is_one() ^ (x.shr(I::bits() - 2) & I::one()).is_one(),
    );
    flags.set(Flags::ZF, val.is_zero());
    flags.set(Flags::PF, val.low_byte().count_ones() % 2 == 0);

    val
}

#[inline(always)]
pub fn shld(x: u32, y: u32, count: u8, flags: &mut impl FlagSet) -> u32 {
    let count = count % 32;
    if count == 0 {
        return x;
    }
    // "CF flag is filled with the last bit shifted out of the destination operand"
    flags.set(Flags::CF, ((x >> (32 - count)) & 1) != 0);
    if count == 1 {
        // "OF flag is set if a sign change occurred"
        flags.set(Flags::OF, (x >> 31) != ((x >> 30) & 1));
    }
    let result = (x << count) | (y >> (32 - count));
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    flags.set(Flags::SF, (result >> 31) != 0);
    flags.set(Flags::ZF, result == 0);
    result
}

#[inline(always)]
pub fn shrd(x: u32, y: u32, count: u8, flags: &mut impl FlagSet) -> u32 {
    let count = count % 32;
    if count == 0 {
        return x;
    }
    flags.set(Flags::CF, ((x >> (count - 1)) & 1) != 0);
    let result = (x >> count) | (y << (32 - count));
    if count == 1 {
        // For a 1-bit shrd, OF is set if the sign bit changed.
        flags.set(Flags::OF, ((x >> 31) & 1) != ((result >> 31) & 1));
    }
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    flags.set(Flags::SF, (result >> 31) != 0);
    flags.set(Flags::ZF, result == 0);
    result
}

/// 16-bit `SHLD r/m16, r16, imm8/CL` (Intel SDM vol. 2B SHLD).
///
/// The count is masked to 5 bits (`count & 31`). When 0, neither value nor flags change.
/// For `1 <= count <= 16`, shifts `x` left by `count` filling from the top bits of `y`, setting
/// `CF` to the last bit shifted out of `x`, `SF`/`ZF`/`PF` from the 16-bit result, and `OF` (for
/// `count == 1`) if the sign bit changed. For `17 <= count <= 31` (undefined in the SDM), matches
/// real Intel hardware, which rotates the 32-bit `(x << 16) | y` left by `count` (high 16 bits
/// as the result, bit 0 as `CF`).
#[inline(always)]
pub fn shld16(x: u16, y: u16, count: u8, flags: &mut impl FlagSet) -> u16 {
    let count = count & 31;
    if count == 0 {
        return x;
    }
    let wide = ((x as u32) << 16) | (y as u32);
    let rot = wide.rotate_left(count as u32);
    let result = (rot >> 16) as u16;
    flags.set(Flags::CF, (rot & 1) != 0);
    if count == 1 {
        flags.set(Flags::OF, ((x ^ result) & 0x8000) != 0);
    }
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    flags.set(Flags::SF, (result >> 15) != 0);
    flags.set(Flags::ZF, result == 0);
    result
}

/// 16-bit `SHRD r/m16, r16, imm8/CL` (Intel SDM vol. 2B SHRD).
///
/// The count is masked to 5 bits (`count & 31`). When 0, neither value nor flags change.
/// For `1 <= count <= 16`, shifts `x` right by `count` filling from the low bits of `y`, setting
/// `CF` to the last bit shifted out of `x`, `SF`/`ZF`/`PF` from the 16-bit result, and `OF` (for
/// `count == 1`) if the sign bit changed. For `17 <= count <= 31` (undefined in the SDM), matches
/// real Intel hardware, which rotates the 32-bit `(y << 16) | x` right by `count` (low 16 bits
/// as the result, bit 31 as `CF`).
#[inline(always)]
pub fn shrd16(x: u16, y: u16, count: u8, flags: &mut impl FlagSet) -> u16 {
    let count = count & 31;
    if count == 0 {
        return x;
    }
    let wide = ((y as u32) << 16) | (x as u32);
    let rot = wide.rotate_right(count as u32);
    let result = rot as u16;
    flags.set(Flags::CF, (rot >> 31) != 0);
    if count == 1 {
        flags.set(Flags::OF, ((x ^ result) & 0x8000) != 0);
    }
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    flags.set(Flags::SF, (result >> 15) != 0);
    flags.set(Flags::ZF, result == 0);
    result
}

#[inline(always)]
pub fn shr<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    let y = y & count_mask::<I>();
    if y == 0 {
        return x; // Don't affect flags.
    }

    // An 8- or 16-bit operand takes counts up to 31 (Intel SDM SAL/SAR/SHL/SHR: the count is
    // masked to 5 bits, not to the width): at the width or past it every bit is shifted out.
    // CF is the last bit out: bit width-1 at a count of the width; past it the SDM leaves CF
    // undefined, and 0 (a zero shifted out) is what an 8086-style shifter gives (issue 904).
    if y as usize >= I::bits() {
        flags.set(Flags::CF, y as usize == I::bits() && x.high_bit().is_one());
        flags.set(Flags::SF, false);
        flags.set(Flags::ZF, true);
        flags.set(Flags::OF, x.high_bit().is_one());
        flags.set(Flags::PF, true);
        return I::zero();
    }
    let val = x >> y as usize;
    flags.set(Flags::CF, ((x >> (y - 1) as usize) & I::one()).is_one());
    flags.set(Flags::SF, false); // ?
    flags.set(Flags::ZF, val.is_zero());

    // Note: OF state undefined for shifts > 1 bit.
    flags.set(Flags::OF, x.high_bit().is_one());
    flags.set(Flags::PF, val.low_byte().count_ones() % 2 == 0);
    val
}

#[inline(always)]
pub fn sar<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    let y = y & count_mask::<I>();
    if y == 0 {
        return x;
    }

    // Counts at or past an 8- or 16-bit width (see shr): the result is the sign everywhere,
    // and so is the last bit shifted out (issue 904).
    let n = (y as usize).min(I::bits() - 1);
    let cf = if (y as usize) < I::bits() {
        x.shr(y as usize - 1).bitand(I::one()).is_one()
    } else {
        x.high_bit().is_one()
    };
    flags.set(Flags::CF, cf);
    // Note: OF only defined for 1-bit rotates.
    flags.set(Flags::OF, false);
    // There's a random "u32" type in the num-traits signed_shr signature, so cast here.
    let result = x.signed_shr(n as u32);

    flags.set(Flags::SF, result.high_bit().is_one());
    flags.set(Flags::ZF, result.is_zero());
    flags.set(Flags::PF, result.low_byte().count_ones() % 2 == 0);
    result
}

#[inline(always)]
pub fn rol<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    let y = y & count_mask::<I>();
    if y == 0 {
        return x;
    }
    let result = x.rotate_left(y as u32);
    let carry = (result & I::one()).is_one();
    flags.set(Flags::CF, carry);
    // Note: OF only defined for 1-bit rotates.
    flags.set(Flags::OF, carry ^ (result.high_bit()).is_one());
    result
}

#[inline(always)]
pub fn ror<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    let y = y & count_mask::<I>();
    if y == 0 {
        return x;
    }
    let result = x.rotate_right(y as u32);
    flags.set(Flags::CF, result.high_bit().is_one());
    // Note: OF only defined for 1-bit rotates.
    flags.set(
        Flags::OF,
        result.high_bit().is_one() ^ ((result >> (I::bits() - 2)) & I::one()).is_one(),
    );
    result
}

#[inline(always)]
pub fn rcl<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    assert!(I::bits() < 64);
    let y = y % 32;
    let count = y as usize % (I::bits() + 1);
    if count == 0 {
        return x;
    }

    let width = I::bits() + 1;
    let mask = (1u64 << width) - 1;
    let x = (x.to_u64().unwrap() << 1) | u64::from(flags.contains(Flags::CF));
    let x = ((x << count) | (x >> (width - count))) & mask;
    let result = I::from(x >> 1).unwrap();

    flags.set(Flags::CF, (x & 1) != 0);
    // Note: OF only defined for 1-bit rotates.
    flags.set(
        Flags::OF,
        flags.contains(Flags::CF) ^ result.high_bit().is_one(),
    );
    result
}

#[inline(always)]
pub fn rcr<I: Int>(x: I, y: u8, flags: &mut impl FlagSet) -> I {
    assert!(I::bits() < 64);
    let y = y % 32;
    let count = y as usize % (I::bits() + 1);
    if count == 0 {
        return x;
    }

    let bits = I::bits();
    let width = bits + 1;
    let mask = (1u64 << width) - 1;
    let result_mask = (1u64 << bits) - 1;
    let x = x.to_u64().unwrap() | (u64::from(flags.contains(Flags::CF)) << bits);
    let x = ((x >> count) | (x << (width - count))) & mask;
    let result = I::from(x & result_mask).unwrap();

    flags.set(Flags::CF, ((x >> bits) & 1) != 0);
    // Note: OF only defined for 1-bit rotates.
    flags.set(
        Flags::OF,
        result.high_bit().is_one() ^ ((result >> (bits - 2)) & I::one()).is_one(),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrd() {
        let mut flags = Flags::default();
        assert_eq!(super::shrd(0x8000_0001, 0, 1, &mut flags), 0x4000_0000);
        assert_eq!("CF PF OF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(
            super::shrd(0x1234_5678, 0xfedc_ba98, 4, &mut flags),
            0x8123_4567
        );
        assert_eq!("CF SF", flags.to_string());
    }

    #[test]
    fn shld16_shrd16() {
        // Count 0 and 32 leave value and flags unchanged.
        let mut flags = Flags::CF | Flags::ZF | Flags::OF;
        assert_eq!(super::shld16(0x1234, 0xabcd, 0, &mut flags), 0x1234);
        assert_eq!(flags, Flags::CF | Flags::ZF | Flags::OF);
        assert_eq!(super::shld16(0x1234, 0xabcd, 32, &mut flags), 0x1234);
        assert_eq!(flags, Flags::CF | Flags::ZF | Flags::OF);
        assert_eq!(super::shrd16(0x1234, 0xabcd, 0, &mut flags), 0x1234);
        assert_eq!(flags, Flags::CF | Flags::ZF | Flags::OF);
        assert_eq!(super::shrd16(0x1234, 0xabcd, 32, &mut flags), 0x1234);
        assert_eq!(flags, Flags::CF | Flags::ZF | Flags::OF);

        // 1-bit sign change sets OF.
        let mut flags = Flags::default();
        assert_eq!(super::shld16(0x4000, 0x8000, 1, &mut flags), 0x8001);
        assert_eq!("SF OF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::shrd16(0x0001, 0x0001, 1, &mut flags), 0x8000);
        assert_eq!("CF PF SF OF", flags.to_string());

        // 4-bit shift.
        let mut flags = Flags::default();
        assert_eq!(super::shld16(0x1234, 0xabcd, 4, &mut flags), 0x234a);
        assert_eq!("CF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::shrd16(0x1234, 0xabcd, 4, &mut flags), 0xd123);
        assert_eq!("SF", flags.to_string());

        // Count == 16 copies src; CF is last bit shifted out of dst.
        let mut flags = Flags::default();
        assert_eq!(super::shld16(0x1235, 0x0000, 16, &mut flags), 0x0000);
        assert_eq!("CF PF ZF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::shrd16(0x8234, 0xabcd, 16, &mut flags), 0xabcd);
        assert_eq!("CF SF", flags.to_string());

        // Count > 16 matches Intel hardware rotation of (dst:src) / (src:dst).
        let mut flags = Flags::default();
        assert_eq!(super::shld16(0x1234, 0xabcd, 20, &mut flags), 0xbcd1);
        assert_eq!("PF SF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::shrd16(0x1234, 0xabcd, 20, &mut flags), 0x4abc);
        assert_eq!("CF", flags.to_string());
    }

    #[test]
    fn rcl() {
        let mut flags = Flags::CF;
        assert_eq!(super::rcl(0b1000_0000u8, 1, &mut flags), 0b0000_0001);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::rcl(0b1010_0001u8, 3, &mut flags), 0b0000_1010);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::rcl(0x1234_5678u32, 32, &mut flags), 0x1234_5678);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::rcl(0x1234u16, 17, &mut flags), 0x1234);
        assert_eq!("CF OF", flags.to_string());
    }

    #[test]
    fn ror() {
        let mut flags = Flags::default();
        assert_eq!(super::ror(0b0000_0001u8, 1, &mut flags), 0b1000_0000);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::ror(0b0000_0010u8, 1, &mut flags), 0b0000_0001);
        assert_eq!("", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::ror(0x1234_5678u32, 4, &mut flags), 0x8123_4567);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::ror(0x1234_5678u32, 32, &mut flags), 0x1234_5678);
        assert_eq!("CF OF", flags.to_string());
    }

    #[test]
    fn rcr() {
        let mut flags = Flags::CF;
        assert_eq!(super::rcr(0b0000_0001u8, 1, &mut flags), 0b1000_0000);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::default();
        assert_eq!(super::rcr(0b1000_0101u8, 3, &mut flags), 0b0101_0000);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::rcr(0x1234_5678u32, 32, &mut flags), 0x1234_5678);
        assert_eq!("CF OF", flags.to_string());

        let mut flags = Flags::CF | Flags::OF;
        assert_eq!(super::rcr(0x1234u16, 17, &mut flags), 0x1234);
        assert_eq!("CF OF", flags.to_string());
    }
}
