//! DIV and IDIV with their divide error (#DE), for translated code (tc math.rs) and the
//! interpreter (interp_isa.rs). Intel SDM vol. 2A, DIV and IDIV: "#DE: If the source operand
//! (divisor) is 0. If the quotient is too large for the designated register." The check comes
//! first: a faulting division writes no register.
//!
//! `divN`/`idivN` take the double-width dividend (AX, DX:AX or EDX:EAX) and the divisor and
//! return (quotient, remainder), or None for a divide error. The `_truncated` forms are what the
//! translation computed before divide errors were delivered (the quotient's low bits, the
//! remainder of the full division): kept for a quotient overflow no program handles.

macro_rules! unsigned {
    ($name:ident, $trunc:ident, $wide:ty, $narrow:ty) => {
        #[inline(always)]
        pub fn $name(x: $wide, y: $narrow) -> Option<($narrow, $narrow)> {
            let y = y as $wide;
            // The quotient fits in the narrow type iff the dividend's high half is below the
            // divisor (which also excludes y == 0).
            if (x >> <$narrow>::BITS) >= y {
                return None;
            }
            Some(((x / y) as $narrow, (x % y) as $narrow))
        }

        #[cold]
        pub fn $trunc(x: $wide, y: $narrow) -> ($narrow, $narrow) {
            let y = y as $wide;
            ((x / y) as $narrow, (x % y) as $narrow)
        }
    };
}

macro_rules! signed {
    ($name:ident, $trunc:ident, $wide:ty, $narrow:ty) => {
        #[inline(always)]
        pub fn $name(x: $wide, y: $narrow) -> Option<($narrow, $narrow)> {
            if y == 0 {
                return None;
            }
            let y = y as $wide;
            // wrapping: MIN / -1 of the wide type overflows it too (and is out of range).
            let q = x.wrapping_div(y);
            if q < <$narrow>::MIN as $wide || q > <$narrow>::MAX as $wide {
                return None;
            }
            Some((q as $narrow, x.wrapping_rem(y) as $narrow))
        }

        #[cold]
        pub fn $trunc(x: $wide, y: $narrow) -> ($narrow, $narrow) {
            let y = y as $wide;
            (x.wrapping_div(y) as $narrow, x.wrapping_rem(y) as $narrow)
        }
    };
}

unsigned!(div8, div8_truncated, u16, u8);
unsigned!(div16, div16_truncated, u32, u16);
unsigned!(div32, div32_truncated, u64, u32);
signed!(idiv8, idiv8_truncated, i16, i8);
signed!(idiv16, idiv16_truncated, i32, i16);
signed!(idiv32, idiv32_truncated, i64, i32);

#[cfg(test)]
mod tests {
    use super::*;

    /// Intel SDM vol. 2A DIV: "#DE If the source operand (divisor) is 0. If the quotient is
    /// too large for the designated register" (AL/AX/EAX: at most FFh/FFFFh/FFFFFFFFh).
    #[test]
    fn div_faults_on_zero_and_quotient_overflow() {
        assert_eq!(div8(0x1234, 0), None);
        assert_eq!(div16(0x1234, 0), None);
        assert_eq!(div32(0x1234, 0), None);
        assert_eq!(
            div8(0x00ff, 1),
            Some((0xff, 0)),
            "the largest quotient fits"
        );
        assert_eq!(div8(0x0100, 1), None, "100h doesn't fit AL");
        assert_eq!(div8(0xfeff, 0xff), Some((0xff, 0xfe)));
        assert_eq!(div8(0xff00, 0xff), None, "quotient 100h");
        assert_eq!(div8(0xffff, 0xff), None, "quotient 101h");
        assert_eq!(div16(0x0001_0000, 1), None);
        assert_eq!(div16(0xfffe_ffff, 0xffff), Some((0xffff, 0xfffe)));
        assert_eq!(div32(0xffff_ffff, 1), Some((0xffff_ffff, 0)));
        assert_eq!(div32(0x1_0000_0000, 1), None);
        assert_eq!(div32(0x1_0000_0000, 2), Some((0x8000_0000, 0)));
        assert_eq!(div32(100, 7), Some((14, 2)));
    }

    /// Intel SDM vol. 2A IDIV: quotient ranges -128..+127, -32768..+32767 and
    /// -2^31..2^31-1, else #DE; the remainder has the dividend's sign (truncation toward 0).
    #[test]
    fn idiv_faults_on_zero_and_quotient_out_of_range() {
        assert_eq!(idiv8(5, 0), None);
        assert_eq!(idiv16(5, 0), None);
        assert_eq!(idiv32(5, 0), None);
        assert_eq!(idiv8(127, 1), Some((127, 0)));
        assert_eq!(idiv8(128, 1), None);
        assert_eq!(idiv8(-128, 1), Some((-128, 0)));
        assert_eq!(idiv8(-129, 1), None);
        assert_eq!(idiv8(-128, -1), None, "+128 doesn't fit");
        assert_eq!(idiv16(i16::MIN as i32, -1), None);
        assert_eq!(idiv32(i32::MIN as i64, -1), None);
        assert_eq!(
            idiv32(i64::MIN, -1),
            None,
            "overflows the dividend's width too"
        );
        assert_eq!(idiv32(i32::MAX as i64, 1), Some((i32::MAX, 0)));
        assert_eq!(idiv32(-7, 2), Some((-3, -1)));
        assert_eq!(idiv32(7, -2), Some((-3, 1)));
    }

    /// The truncating forms keep the translation's old results for overflowing quotients.
    #[test]
    fn truncated_forms_keep_the_low_bits() {
        assert_eq!(div32_truncated(0x1_0000_0005, 1), (5, 0));
        assert_eq!(div8_truncated(0x0100, 1), (0, 0));
        assert_eq!(idiv32_truncated(i64::MIN, -1), (0, 0));
        assert_eq!(idiv16_truncated(0x10000, 1), (0, 0));
    }
}
