pub trait Int:
    num_traits::PrimInt + num_traits::ops::overflowing::OverflowingSub + num_traits::WrappingAdd
{
    fn bits() -> usize;
    fn low_byte(&self) -> u8;

    #[inline]
    fn high_bit(&self) -> Self {
        *self >> (Self::bits() - 1)
    }
}

impl Int for u128 {
    #[inline]
    fn bits() -> usize {
        128
    }
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u64 {
    #[inline]
    fn bits() -> usize {
        64
    }
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u32 {
    #[inline]
    fn bits() -> usize {
        32
    }
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u16 {
    #[inline]
    fn bits() -> usize {
        16
    }
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u8 {
    #[inline]
    fn bits() -> usize {
        8
    }
    #[inline]
    fn low_byte(&self) -> u8 {
        *self
    }
}
