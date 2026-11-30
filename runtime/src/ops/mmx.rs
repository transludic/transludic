trait Unpack<T> {
    fn unpack(self) -> T;
}

impl Unpack<[u32; 2]> for u64 {
    #[inline]
    fn unpack(self) -> [u32; 2] {
        [(self >> 0) as u32, (self >> 32) as u32]
    }
}

impl Unpack<[i32; 2]> for u64 {
    #[inline]
    fn unpack(self) -> [i32; 2] {
        [(self >> 0) as i32, (self >> 32) as i32]
    }
}

impl Unpack<[u16; 4]> for u64 {
    #[inline]
    fn unpack(self) -> [u16; 4] {
        [
            (self >> 0) as u16,
            (self >> 16) as u16,
            (self >> 32) as u16,
            (self >> 48) as u16,
        ]
    }
}

impl Unpack<[i16; 4]> for u64 {
    #[inline]
    fn unpack(self) -> [i16; 4] {
        let x: [u16; 4] = self.unpack();
        [x[0] as i16, x[1] as i16, x[2] as i16, x[3] as i16]
    }
}

impl Unpack<[i8; 8]> for u64 {
    #[inline]
    fn unpack(self) -> [i8; 8] {
        let x: [u8; 8] = self.unpack();
        x.map(|b| b as i8)
    }
}

impl Unpack<[u8; 8]> for u64 {
    #[inline]
    fn unpack(self) -> [u8; 8] {
        self.to_le_bytes()
    }
}

impl Unpack<[u16; 2]> for u32 {
    #[inline]
    fn unpack(self) -> [u16; 2] {
        [(self >> 0) as u16, (self >> 16) as u16]
    }
}

impl Unpack<[u8; 4]> for u32 {
    #[inline]
    fn unpack(self) -> [u8; 4] {
        self.to_le_bytes()
    }
}

trait Pack {
    type Target;
    fn pack(self) -> Self::Target;
}

impl Pack for [u32; 2] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        (self[0] as u64) | ((self[1] as u64) << 32)
    }
}

impl Pack for [i16; 4] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        self.map(|b| b as u16).pack()
    }
}

impl Pack for [u16; 4] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        (self[0] as u64)
            | ((self[1] as u64) << 16)
            | ((self[2] as u64) << 32)
            | ((self[3] as u64) << 48)
    }
}

impl Pack for [u8; 8] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        u64::from_le_bytes(self)
    }
}

impl Pack for [i8; 8] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        self.map(|b| b as u8).pack()
    }
}

impl Pack for [u16; 2] {
    type Target = u32;
    #[inline]
    fn pack(self) -> u32 {
        (self[0] as u32) | ((self[1] as u32) << 16)
    }
}

impl Pack for [u8; 4] {
    type Target = u32;
    #[inline]
    fn pack(self) -> u32 {
        u32::from_le_bytes(self)
    }
}

#[inline]
pub fn paddsb(x: u64, y: u64) -> u64 {
    let x: [i8; 8] = x.unpack();
    let y: [i8; 8] = y.unpack();
    [
        x[0].saturating_add(y[0]),
        x[1].saturating_add(y[1]),
        x[2].saturating_add(y[2]),
        x[3].saturating_add(y[3]),
        x[4].saturating_add(y[4]),
        x[5].saturating_add(y[5]),
        x[6].saturating_add(y[6]),
        x[7].saturating_add(y[7]),
    ]
    .pack()
}

#[inline]
pub fn paddsw(x: u64, y: u64) -> u64 {
    let x: [i16; 4] = x.unpack();
    let y: [i16; 4] = y.unpack();
    [
        x[0].saturating_add(y[0]),
        x[1].saturating_add(y[1]),
        x[2].saturating_add(y[2]),
        x[3].saturating_add(y[3]),
    ]
    .pack()
}

#[inline]
pub fn paddusb(x: u64, y: u64) -> u64 {
    let x: [u8; 8] = x.unpack();
    let y: [u8; 8] = y.unpack();
    [
        x[0].saturating_add(y[0]),
        x[1].saturating_add(y[1]),
        x[2].saturating_add(y[2]),
        x[3].saturating_add(y[3]),
        x[4].saturating_add(y[4]),
        x[5].saturating_add(y[5]),
        x[6].saturating_add(y[6]),
        x[7].saturating_add(y[7]),
    ]
    .pack()
}

#[inline]
pub fn punpcklbw(x: u32, y: u32) -> u64 {
    let x: [u8; 4] = x.unpack();
    let y: [u8; 4] = y.unpack();
    [x[0], y[0], x[1], y[1], x[2], y[2], x[3], y[3]].pack()
}

#[inline]
pub fn pmullw(x: u64, y: u64) -> u64 {
    let x: [u16; 4] = x.unpack();
    let y: [u16; 4] = y.unpack();
    [
        x[0].wrapping_mul(y[0]),
        x[1].wrapping_mul(y[1]),
        x[2].wrapping_mul(y[2]),
        x[3].wrapping_mul(y[3]),
    ]
    .pack()
}

/// Signed 16x16 multiply, keeping the high 16 bits of each 32-bit product.
#[inline]
pub fn pmulhw(x: u64, y: u64) -> u64 {
    let x: [u16; 4] = x.unpack();
    let y: [u16; 4] = y.unpack();
    let hi = |a: u16, b: u16| (((a as i16 as i32) * (b as i16 as i32)) >> 16) as u16;
    [hi(x[0], y[0]), hi(x[1], y[1]), hi(x[2], y[2]), hi(x[3], y[3])].pack()
}

#[inline]
pub fn psrlw(x: u64, y: u64) -> u64 {
    if y > 15 {
        return 0;
    }
    let x: [u16; 4] = x.unpack();
    [x[0] >> y, x[1] >> y, x[2] >> y, x[3] >> y].pack()
}

#[inline]
pub fn packuswb(x: u64, y: u64) -> u64 {
    #[inline]
    fn saturate(x: i16) -> u8 {
        x.clamp(0, 0xFF) as u8
    }
    let x: [i16; 4] = x.unpack();
    let y: [i16; 4] = y.unpack();
    [
        saturate(x[0]),
        saturate(x[1]),
        saturate(x[2]),
        saturate(x[3]),
        saturate(y[0]),
        saturate(y[1]),
        saturate(y[2]),
        saturate(y[3]),
    ]
    .pack()
}

#[inline]
pub fn psubusb(x: u64, y: u64) -> u64 {
    let x: [u8; 8] = x.unpack();
    let y: [u8; 8] = y.unpack();
    [
        x[0].saturating_sub(y[0]),
        x[1].saturating_sub(y[1]),
        x[2].saturating_sub(y[2]),
        x[3].saturating_sub(y[3]),
        x[4].saturating_sub(y[4]),
        x[5].saturating_sub(y[5]),
        x[6].saturating_sub(y[6]),
        x[7].saturating_sub(y[7]),
    ]
    .pack()
}

#[inline]
pub fn psubw(x: u64, y: u64) -> u64 {
    let x: [u16; 4] = x.unpack();
    let y: [u16; 4] = y.unpack();
    [
        x[0].wrapping_sub(y[0]),
        x[1].wrapping_sub(y[1]),
        x[2].wrapping_sub(y[2]),
        x[3].wrapping_sub(y[3]),
    ]
    .pack()
}

#[inline]
pub fn psraw(x: u64, y: u64) -> u64 {
    if y > 15 {
        todo!();
    }
    let x: [i16; 4] = x.unpack();
    [x[0] >> y, x[1] >> y, x[2] >> y, x[3] >> y].pack()
}

// ---- Lane helpers for the rest of the MMX integer instruction set.

#[inline(always)]
fn b8(x: u64) -> [u8; 8] {
    x.to_le_bytes()
}
#[inline(always)]
fn from_b8(b: [u8; 8]) -> u64 {
    u64::from_le_bytes(b)
}
#[inline(always)]
fn w4(x: u64) -> [u16; 4] {
    [x as u16, (x >> 16) as u16, (x >> 32) as u16, (x >> 48) as u16]
}
#[inline(always)]
fn from_w4(w: [u16; 4]) -> u64 {
    w[0] as u64 | (w[1] as u64) << 16 | (w[2] as u64) << 32 | (w[3] as u64) << 48
}
#[inline(always)]
fn d2(x: u64) -> [u32; 2] {
    [x as u32, (x >> 32) as u32]
}
#[inline(always)]
fn from_d2(d: [u32; 2]) -> u64 {
    d[0] as u64 | (d[1] as u64) << 32
}
#[inline(always)]
fn zip8(x: [u8; 8], y: [u8; 8], f: impl Fn(u8, u8) -> u8) -> u64 {
    from_b8(std::array::from_fn(|i| f(x[i], y[i])))
}
#[inline(always)]
fn zip16(x: u64, y: u64, f: impl Fn(u16, u16) -> u16) -> u64 {
    let (a, b) = (w4(x), w4(y));
    from_w4(std::array::from_fn(|i| f(a[i], b[i])))
}
#[inline(always)]
fn zip32(x: u64, y: u64, f: impl Fn(u32, u32) -> u32) -> u64 {
    let (a, b) = (d2(x), d2(y));
    from_d2([f(a[0], b[0]), f(a[1], b[1])])
}

#[inline]
pub fn paddb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| a.wrapping_add(b))
}
#[inline]
pub fn paddw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| a.wrapping_add(b))
}
#[inline]
pub fn paddd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| a.wrapping_add(b))
}
#[inline]
pub fn paddusw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| a.saturating_add(b))
}
#[inline]
pub fn psubb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| a.wrapping_sub(b))
}
#[inline]
pub fn psubd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| a.wrapping_sub(b))
}
#[inline]
pub fn psubsb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| (a as i8).saturating_sub(b as i8) as u8)
}
#[inline]
pub fn psubsw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| (a as i16).saturating_sub(b as i16) as u16)
}
#[inline]
pub fn psubusw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| a.saturating_sub(b))
}

#[inline]
pub fn psllw(x: u64, n: u64) -> u64 {
    if n > 15 { 0 } else { zip16(x, 0, |a, _| a << n) }
}
#[inline]
pub fn pslld(x: u64, n: u64) -> u64 {
    if n > 31 { 0 } else { zip32(x, 0, |a, _| a << n) }
}
#[inline]
pub fn psllq(x: u64, n: u64) -> u64 {
    if n > 63 { 0 } else { x << n }
}
#[inline]
pub fn psrld(x: u64, n: u64) -> u64 {
    if n > 31 { 0 } else { zip32(x, 0, |a, _| a >> n) }
}
#[inline]
pub fn psrlq(x: u64, n: u64) -> u64 {
    if n > 63 { 0 } else { x >> n }
}
#[inline]
pub fn psrad(x: u64, n: u64) -> u64 {
    let n = n.min(31);
    zip32(x, 0, |a, _| ((a as i32) >> n) as u32)
}

/// Multiply signed words and add adjacent pairs into dwords.
#[inline]
pub fn pmaddwd(x: u64, y: u64) -> u64 {
    let (a, b) = (w4(x), w4(y));
    let p = |i: usize| (a[i] as i16 as i32).wrapping_mul(b[i] as i16 as i32);
    from_d2([p(0).wrapping_add(p(1)) as u32, p(2).wrapping_add(p(3)) as u32])
}

#[inline]
pub fn packsswb(x: u64, y: u64) -> u64 {
    let s = |v: u16| (v as i16).clamp(-128, 127) as i8 as u8;
    let (a, b) = (w4(x), w4(y));
    from_b8([s(a[0]), s(a[1]), s(a[2]), s(a[3]), s(b[0]), s(b[1]), s(b[2]), s(b[3])])
}
#[inline]
pub fn packssdw(x: u64, y: u64) -> u64 {
    let s = |v: u32| (v as i32).clamp(-32768, 32767) as i16 as u16;
    let (a, b) = (d2(x), d2(y));
    from_w4([s(a[0]), s(a[1]), s(b[0]), s(b[1])])
}

/// Interleave the low words of x and y (the memory form reads only 32 bits).
#[inline]
pub fn punpcklwd(x: u32, y: u32) -> u64 {
    from_w4([x as u16, y as u16, (x >> 16) as u16, (y >> 16) as u16])
}
#[inline]
pub fn punpckldq(x: u32, y: u32) -> u64 {
    x as u64 | (y as u64) << 32
}
#[inline]
pub fn punpckhbw(x: u64, y: u64) -> u64 {
    let (a, b) = (b8(x), b8(y));
    from_b8([a[4], b[4], a[5], b[5], a[6], b[6], a[7], b[7]])
}
#[inline]
pub fn punpckhwd(x: u64, y: u64) -> u64 {
    let (a, b) = (w4(x), w4(y));
    from_w4([a[2], b[2], a[3], b[3]])
}
#[inline]
pub fn punpckhdq(x: u64, y: u64) -> u64 {
    (x >> 32) | (y >> 32) << 32
}

#[inline]
pub fn pcmpeqb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| if a == b { 0xff } else { 0 })
}
#[inline]
pub fn pcmpeqw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| if a == b { 0xffff } else { 0 })
}
#[inline]
pub fn pcmpeqd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| if a == b { !0 } else { 0 })
}
#[inline]
pub fn pcmpgtb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| if (a as i8) > (b as i8) { 0xff } else { 0 })
}
#[inline]
pub fn pcmpgtw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| if (a as i16) > (b as i16) { 0xffff } else { 0 })
}
#[inline]
pub fn pcmpgtd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| if (a as i32) > (b as i32) { !0 } else { 0 })
}

#[cfg(test)]
mod more_tests {
    use super::*;
    #[test]
    fn mmx_lanes() {
        assert_eq!(paddw(0xffff_0001_7fff_0002, 0x0001_0001_0001_0003), 0x0000_0002_8000_0005);
        assert_eq!(psubsw(0x8000_0000_0000_7fff, 0x0001_0000_0000_ffff), 0x8000_0000_0000_7fff);
        assert_eq!(pmaddwd(0x0002_0003_0004_0005, 0x0010_0010_0001_0001), 0x50_0000_0009);
        assert_eq!(packssdw(0x0001_0000_ffff_8000, 0), 0x7fff_8000);
        assert_eq!(punpcklwd(0x2222_1111, 0x4444_3333), 0x4444_2222_3333_1111);
        assert_eq!(punpckhdq(0x1111_2222_3333_4444, 0x5555_6666_7777_8888), 0x5555_6666_1111_2222);
        assert_eq!(psrad(0x8000_0000_0000_0010, 4), 0xf800_0000_0000_0001);
        assert_eq!(pcmpgtw(0x0001_ffff_0000_0005, 0x0000_0000_0000_0005), 0xffff_0000_0000_0000);
    }
}
