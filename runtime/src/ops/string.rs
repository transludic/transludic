use super::math::sub;
use crate::{
    Context, Flags, Regs,
    memory::{MemRead, MemWrite},
    ops::int::Int,
    segofs,
};

#[derive(Debug)]
pub enum Rep {
    REP,
    REPNE,
    REPE,
}

/// A trait for the types of ints that we can run string operations for; concretely, u8/u16/u32.
/// We need Int for sub() (used in scas), MemRead/Write for reading/writing memory.
trait StringInt: Int + MemRead + MemWrite {
    fn from_eax(u: u32) -> Self;
    fn set_eax(&self, regs: &mut Regs);
    fn read_le(b: &[u8]) -> Self;
    fn write_le(&self, b: &mut [u8]);
}

impl StringInt for u8 {
    fn from_eax(u: u32) -> Self {
        u as u8
    }
    fn set_eax(&self, regs: &mut Regs) {
        // Note: cannot use `eax = Self as u8` because that clears high bits of eax.
        regs.set_al(*self);
    }
    fn read_le(b: &[u8]) -> Self {
        b[0]
    }
    fn write_le(&self, b: &mut [u8]) {
        b[0] = *self;
    }
}
impl StringInt for u16 {
    fn from_eax(u: u32) -> Self {
        u as u16
    }
    fn set_eax(&self, regs: &mut Regs) {
        // Note: cannot use `eax = Self as u16` because that clears high bits of eax.
        regs.set_ax(*self);
    }
    fn read_le(b: &[u8]) -> Self {
        u16::from_le_bytes([b[0], b[1]])
    }
    fn write_le(&self, b: &mut [u8]) {
        b[..2].copy_from_slice(&self.to_le_bytes());
    }
}
impl StringInt for u32 {
    fn from_eax(u: u32) -> Self {
        u
    }
    fn set_eax(&self, regs: &mut Regs) {
        regs.eax = *self;
    }
    fn read_le(b: &[u8]) -> Self {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
    fn write_le(&self, b: &mut [u8]) {
        b[..4].copy_from_slice(&self.to_le_bytes());
    }
}

/// How many whole `size`-byte elements starting at guest address `addr` (moving up if `!down`,
/// down if `down`) lie strictly within the host 4 KiB page containing `addr` (0 if the element
/// at `addr` straddles a host page boundary). `base_off` is `memory.bytes.as_ptr() as usize as u32`
/// so host `mprotect` boundaries are respected even when `memory.bytes` isn't 4 KiB-aligned.
/// `size` is 1, 2, 4 or 8 (`shift = size.trailing_zeros()`).
#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
fn elems_in_page(base_off: u32, addr: u32, size: u32, shift: u32, down: bool) -> u32 {
    const PAGE: u32 = 0x1000;
    let off = base_off.wrapping_add(crate::fold(addr)) & (PAGE - 1);
    if down {
        if off + size <= PAGE {
            (off >> shift) + 1
        } else {
            0
        }
    } else {
        (PAGE - off) >> shift
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
fn set_reg_volatile(slot: &mut u32, v: u32) {
    // Safety: `slot` is an exclusively borrowed, aligned `u32` inside `Regs`. Volatile
    // prevents LLVM from sinking per-page progress updates past the next page's copy/fill,
    // which may fault on a protected/guard page.
    unsafe { std::ptr::write_volatile(slot, v) };
}

#[cfg(all(feature = "x64", not(target_arch = "wasm32")))]
#[inline(always)]
fn set_reg64_volatile(slot: &mut u64, v: u64) {
    // Safety: as `set_reg_volatile`, for `Regs64`.
    unsafe { std::ptr::write_volatile(slot, v) };
}

impl Context {
    pub fn rep16(&mut self, rep: Rep, func: impl Fn(&mut Context)) {
        while self.cpu.regs.get_cx() != 0 {
            func(self);
            self.cpu.regs.set_cx(self.cpu.regs.get_cx().wrapping_sub(1));
            match rep {
                Rep::REPE if !self.cpu.flags.contains(Flags::ZF) => break,
                Rep::REPNE if self.cpu.flags.contains(Flags::ZF) => break,
                _ => {}
            }
        }
    }

    pub fn rep32(&mut self, rep: Rep, func: impl Fn(&mut Context)) {
        while self.cpu.regs.ecx != 0 {
            func(self);
            self.cpu.regs.ecx = self.cpu.regs.ecx.wrapping_sub(1);
            match rep {
                Rep::REPE if !self.cpu.flags.contains(Flags::ZF) => break,
                Rep::REPNE if self.cpu.flags.contains(Flags::ZF) => break,
                _ => {}
            }
        }
    }

    /// `rep movs` (element size 1, 2 or 4) in 32-bit code: one bulk copy when that is what the
    /// element loop would do (flat addressing, in bounds, past the null page, and no overlap
    /// the loop would replicate: memmove semantics hold when the destination starts at or
    /// below the source going up, at or above it going down). MSVC's memcpy/memmove are built
    /// on it, memmove's overlapping case on the downward form.
    pub fn rep_movs32(&mut self, size: u32, segment: u16) {
        if self.cpu.real_mode {
            match size {
                1 => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsb(segment)),
                2 => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsw(segment)),
                _ => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsd(segment)),
            }
            return;
        }
        self.rep_movs32_base(size, crate::dos::seg_base_of(segment));
    }

    /// `rep movs` in 32-bit code with an explicit source segment base (honoring `fs_base` as well
    /// as flat DOS `seg-bases`). Destination is always `ES`.
    ///
    /// The bulk path chunks at 4 KiB page boundaries in `DF` order and updates `esi`/`edi`/`ecx`
    /// after each completed chunk (or page-straddling element), so a mid-transfer fault on a
    /// protected/guard page leaves registers and completed pages in exact architectural state.
    pub fn rep_movs32_base(&mut self, size: u32, sb: u32) {
        let size = match size {
            1 => 1,
            2 => 2,
            _ => 4,
        };
        #[allow(unused_mut)]
        let mut remaining = self.cpu.regs.ecx;
        if remaining == 0 {
            return;
        }
        let db = self.es_base();
        let (gs, gd) = (
            self.cpu.regs.esi.wrapping_add(sb),
            self.cpu.regs.edi.wrapping_add(db),
        );
        // In u64: on wasm32, usize can't hold ecx * size or an end past 4 GiB.
        let n = remaining as u64 * size as u64;
        let down = self.cpu.flags.contains(Flags::DF);
        // The ranges' lowest addresses: with DF set esi and edi name the last element.
        let below = Self::below(down, n, size);
        let (ls, ld) = (gs.wrapping_sub(below), gd.wrapping_sub(below));
        // Offsets in `bytes` (guest-fold: folded, when each range folds whole).
        let (s, d) = (crate::fold(ls) as usize, crate::fold(ld) as usize);
        let len = self.memory.bytes.len() as u64;
        if !self.cpu.real_mode
            && n <= u32::MAX as u64
            && gs as u64 >= 0x1000 + below as u64
            && gd as u64 >= 0x1000 + below as u64
            && crate::folds_contiguous(ls, n as u32)
            && crate::folds_contiguous(ld, n as u32)
            && s as u64 + n <= len
            && d as u64 + n <= len
            && if down {
                d >= s || s as u64 >= d as u64 + n
            } else {
                d <= s || d as u64 >= s as u64 + n
            }
            && !crate::vga_planar::overlaps(ls, n)
            && !crate::vga_planar::overlaps(ld, n)
        {
            #[cfg(target_arch = "wasm32")]
            {
                let nb = n as usize;
                self.memory.bytes.copy_within(s..s + nb, d);
                let by = if down {
                    (n as u32).wrapping_neg()
                } else {
                    n as u32
                };
                self.cpu.regs.esi = gs.wrapping_add(by).wrapping_sub(sb);
                self.cpu.regs.edi = gd.wrapping_add(by).wrapping_sub(db);
                self.cpu.regs.ecx = 0;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let shift = size.trailing_zeros();
                let base_off = self.memory.bytes.as_ptr() as usize as u32;
                let mut cur_esi = self.cpu.regs.esi;
                let mut cur_edi = self.cpu.regs.edi;
                while remaining != 0 {
                    let cur_gs = cur_esi.wrapping_add(sb);
                    let cur_gd = cur_edi.wrapping_add(db);
                    let k = remaining
                        .min(elems_in_page(base_off, cur_gs, size, shift, down))
                        .min(elems_in_page(base_off, cur_gd, size, shift, down));
                    let (done, bytes) = if k == 0 {
                        let mut tmp = [0u8; 4];
                        let sz = size as usize;
                        let cs = crate::fold(cur_gs) as usize;
                        let cd = crate::fold(cur_gd) as usize;
                        tmp[..sz].copy_from_slice(&self.memory.bytes[cs..cs + sz]);
                        self.memory.bytes[cd..cd + sz].copy_from_slice(&tmp[..sz]);
                        (1u32, size)
                    } else {
                        let bytes = k << shift;
                        let (s_lo, d_lo) = if down {
                            (
                                cur_gs.wrapping_add(size).wrapping_sub(bytes),
                                cur_gd.wrapping_add(size).wrapping_sub(bytes),
                            )
                        } else {
                            (cur_gs, cur_gd)
                        };
                        let cs = crate::fold(s_lo) as usize;
                        let cd = crate::fold(d_lo) as usize;
                        self.memory.bytes.copy_within(cs..cs + bytes as usize, cd);
                        (k, bytes)
                    };
                    let by = if down { bytes.wrapping_neg() } else { bytes };
                    cur_esi = cur_esi.wrapping_add(by);
                    cur_edi = cur_edi.wrapping_add(by);
                    remaining -= done;
                    set_reg_volatile(&mut self.cpu.regs.esi, cur_esi);
                    set_reg_volatile(&mut self.cpu.regs.edi, cur_edi);
                    set_reg_volatile(&mut self.cpu.regs.ecx, remaining);
                }
            }
            if cfg!(feature = "seg-bases") {
                crate::dos::copied(ld, n as u32);
            }
            return;
        }
        match size {
            1 => self.rep32(Rep::REP, |ctx: &mut Context| {
                ctx.movs_base::<u8, false>(sb, db)
            }),
            2 => self.rep32(Rep::REP, |ctx: &mut Context| {
                ctx.movs_base::<u16, false>(sb, db)
            }),
            _ => self.rep32(Rep::REP, |ctx: &mut Context| {
                ctx.movs_base::<u32, false>(sb, db)
            }),
        }
    }

    /// How far below esi or edi a `rep` of `n` bytes in `size`-byte elements reaches: with DF
    /// set they name the last element, the highest; 0 going up (and for no elements, or more
    /// than the bulk paths take).
    fn below(down: bool, n: u64, size: u32) -> u32 {
        if down && n != 0 && n <= u32::MAX as u64 {
            n as u32 - size
        } else {
            0
        }
    }

    /// `rep stos` counterpart of `rep_movs32`.
    pub fn rep_stos32(&mut self, size: u32) {
        let size = match size {
            1 => 1,
            2 => 2,
            _ => 4,
        };
        #[allow(unused_mut)]
        let mut remaining = self.cpu.regs.ecx;
        if remaining == 0 {
            return;
        }
        let db = crate::dos::seg_base_of(self.cpu.regs.es);
        let gd = self.cpu.regs.edi.wrapping_add(db);
        let n = remaining as u64 * size as u64; // u64: see rep_movs32
        let down = self.cpu.flags.contains(Flags::DF);
        let below = Self::below(down, n, size);
        let ld = gd.wrapping_sub(below);
        let d = crate::fold(ld) as usize;
        if !self.cpu.real_mode
            && n <= u32::MAX as u64
            && gd as u64 >= 0x1000 + below as u64
            && crate::folds_contiguous(ld, n as u32)
            && d as u64 + n <= self.memory.bytes.len() as u64
            && !crate::vga_planar::overlaps(ld, n)
        {
            let v = self.cpu.regs.eax.to_le_bytes();
            #[cfg(target_arch = "wasm32")]
            {
                let dst = &mut self.memory.bytes[d..d + n as usize];
                match size {
                    1 => dst.fill(v[0]),
                    2 => dst
                        .chunks_exact_mut(2)
                        .for_each(|c| c.copy_from_slice(&v[..2])),
                    _ => dst.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&v)),
                }
                let by = if down {
                    (n as u32).wrapping_neg()
                } else {
                    n as u32
                };
                self.cpu.regs.edi = gd.wrapping_add(by).wrapping_sub(db);
                self.cpu.regs.ecx = 0;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let shift = size.trailing_zeros();
                let base_off = self.memory.bytes.as_ptr() as usize as u32;
                let mut cur_edi = self.cpu.regs.edi;
                while remaining != 0 {
                    let cur_gd = cur_edi.wrapping_add(db);
                    let k = remaining.min(elems_in_page(base_off, cur_gd, size, shift, down));
                    let (done, bytes) = if k == 0 {
                        let sz = size as usize;
                        let cd = crate::fold(cur_gd) as usize;
                        self.memory.bytes[cd..cd + sz].copy_from_slice(&v[..sz]);
                        (1u32, size)
                    } else {
                        let bytes = k << shift;
                        let d_lo = if down {
                            cur_gd.wrapping_add(size).wrapping_sub(bytes)
                        } else {
                            cur_gd
                        };
                        let cd = crate::fold(d_lo) as usize;
                        let dst = &mut self.memory.bytes[cd..cd + bytes as usize];
                        match size {
                            1 => dst.fill(v[0]),
                            2 => dst
                                .chunks_exact_mut(2)
                                .for_each(|c| c.copy_from_slice(&v[..2])),
                            _ => dst.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&v)),
                        }
                        (k, bytes)
                    };
                    let by = if down { bytes.wrapping_neg() } else { bytes };
                    cur_edi = cur_edi.wrapping_add(by);
                    remaining -= done;
                    set_reg_volatile(&mut self.cpu.regs.edi, cur_edi);
                    set_reg_volatile(&mut self.cpu.regs.ecx, remaining);
                }
            }
            return;
        }
        match size {
            1 => self.rep32(Rep::REP, Context::stosb),
            2 => self.rep32(Rep::REP, Context::stosw),
            _ => self.rep32(Rep::REP, Context::stosd),
        }
    }

    /// A string instruction's address of `offset` in segment `seg`. In protected mode, the
    /// selector's base: 0 except in a flat DOS program, whose extender hands out selectors for
    /// other memory (e.g. DPMI 0100h's conventional memory, which Watcom's movedata copies to
    /// with es and ds loaded).
    pub fn addr(&self, seg: u16, offset: u32) -> u32 {
        if self.cpu.real_mode {
            segofs(seg, offset as u16)
        } else {
            offset.wrapping_add(crate::dos::seg_base_of(seg))
        }
    }

    /// maskmovq, maskmovdqu (Intel SDM vol. 2B): the first `n` bytes of `v` whose byte in
    /// `mask` has its top bit set, stored at the linear address `at`; the other bytes of memory
    /// aren't touched.
    pub fn maskmov(&mut self, at: u32, v: u128, mask: u128, n: u32) {
        for k in 0..n {
            if mask >> (8 * k + 7) & 1 != 0 {
                self.memory
                    .write::<u8>(at.wrapping_add(k), (v >> (8 * k)) as u8);
            }
        }
    }

    #[inline]
    fn step_si<const ADDR16: bool>(&mut self, step: u32) {
        if ADDR16 {
            let si = self.cpu.regs.get_si();
            let next = if self.cpu.flags.contains(Flags::DF) {
                si.wrapping_sub(step as u16)
            } else {
                si.wrapping_add(step as u16)
            };
            self.cpu.regs.set_si(next);
        } else if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_sub(step);
        } else {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_add(step);
        }
    }

    #[inline]
    fn step_di<const ADDR16: bool>(&mut self, step: u32) {
        if ADDR16 {
            let di = self.cpu.regs.get_di();
            let next = if self.cpu.flags.contains(Flags::DF) {
                di.wrapping_sub(step as u16)
            } else {
                di.wrapping_add(step as u16)
            };
            self.cpu.regs.set_di(next);
        } else if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_sub(step);
        } else {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_add(step);
        }
    }

    #[inline]
    fn read_str<S: StringInt, const ADDR16: bool>(&self, base: u32, off: u32) -> S {
        let sz = std::mem::size_of::<S>();
        if ADDR16 && sz > 1 && (off as u16) as u32 + sz as u32 > 0x1_0000 {
            let mut b = [0u8; 4];
            let o = off as u16;
            for (k, slot) in b[..sz].iter_mut().enumerate() {
                *slot = self
                    .memory
                    .read::<u8>(base.wrapping_add(o.wrapping_add(k as u16) as u32));
            }
            S::read_le(&b[..sz])
        } else {
            self.memory.read::<S>(base.wrapping_add(off))
        }
    }

    #[inline]
    fn write_str<S: StringInt, const ADDR16: bool>(&mut self, base: u32, off: u32, val: S) {
        let sz = std::mem::size_of::<S>();
        if ADDR16 && sz > 1 && (off as u16) as u32 + sz as u32 > 0x1_0000 {
            let mut b = [0u8; 4];
            val.write_le(&mut b[..sz]);
            let o = off as u16;
            for (k, &byte) in b[..sz].iter().enumerate() {
                self.memory
                    .write::<u8>(base.wrapping_add(o.wrapping_add(k as u16) as u32), byte);
            }
        } else {
            self.memory.write::<S>(base.wrapping_add(off), val);
        }
    }

    fn lods_base<S: StringInt, const ADDR16: bool>(&mut self, src_base: u32) {
        let si = if ADDR16 {
            self.cpu.regs.get_si() as u32
        } else {
            self.cpu.regs.esi
        };
        self.read_str::<S, ADDR16>(src_base, si)
            .set_eax(&mut self.cpu.regs);
        self.step_si::<ADDR16>(std::mem::size_of::<S>() as u32);
    }

    pub fn lods32_base(&mut self, size: u32, src_base: u32) {
        match size {
            1 => self.lods_base::<u8, false>(src_base),
            2 => self.lods_base::<u16, false>(src_base),
            _ => self.lods_base::<u32, false>(src_base),
        }
    }

    pub fn lods16_base(&mut self, size: u32, src_base: u32) {
        match size {
            1 => self.lods_base::<u8, true>(src_base),
            2 => self.lods_base::<u16, true>(src_base),
            _ => self.lods_base::<u32, true>(src_base),
        }
    }

    fn lods<S: StringInt>(&mut self, segment: u16) {
        self.memory
            .read::<S>(self.addr(segment, self.cpu.regs.esi))
            .set_eax(&mut self.cpu.regs);
        let step = std::mem::size_of::<S>() as u32;
        if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_sub(step);
        } else {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_add(step);
        }
    }

    pub fn lodsb(&mut self, segment: u16) {
        self.lods::<u8>(segment)
    }
    pub fn lodsw(&mut self, segment: u16) {
        self.lods::<u16>(segment)
    }
    pub fn lodsd(&mut self, segment: u16) {
        self.lods::<u32>(segment)
    }

    fn stos_base<S: StringInt, const ADDR16: bool>(&mut self, dst_base: u32) {
        let di = if ADDR16 {
            self.cpu.regs.get_di() as u32
        } else {
            self.cpu.regs.edi
        };
        self.write_str::<S, ADDR16>(dst_base, di, S::from_eax(self.cpu.regs.eax));
        self.step_di::<ADDR16>(std::mem::size_of::<S>() as u32);
    }

    pub fn stos16_base(&mut self, size: u32, dst_base: u32) {
        match size {
            1 => self.stos_base::<u8, true>(dst_base),
            2 => self.stos_base::<u16, true>(dst_base),
            _ => self.stos_base::<u32, true>(dst_base),
        }
    }

    fn stos<S: StringInt>(&mut self) {
        // Note: no segment override allowed.
        self.memory.write::<S>(
            self.addr(self.cpu.regs.es, self.cpu.regs.edi),
            S::from_eax(self.cpu.regs.eax),
        );
        let step = std::mem::size_of::<S>() as u32;
        if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_sub(step);
        } else {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_add(step);
        }
    }

    pub fn stosb(&mut self) {
        self.stos::<u8>()
    }
    pub fn stosw(&mut self) {
        self.stos::<u16>()
    }
    pub fn stosd(&mut self) {
        self.stos::<u32>()
    }

    fn scas_base<S: StringInt, const ADDR16: bool>(&mut self, dst_base: u32) {
        let di = if ADDR16 {
            self.cpu.regs.get_di() as u32
        } else {
            self.cpu.regs.edi
        };
        let mem = self.read_str::<S, ADDR16>(dst_base, di);
        let _ = sub::<S>(S::from_eax(self.cpu.regs.eax), mem, &mut self.cpu.flags);
        self.step_di::<ADDR16>(std::mem::size_of::<S>() as u32);
    }

    pub fn scas16_base(&mut self, size: u32, dst_base: u32) {
        match size {
            1 => self.scas_base::<u8, true>(dst_base),
            2 => self.scas_base::<u16, true>(dst_base),
            _ => self.scas_base::<u32, true>(dst_base),
        }
    }

    fn scas<S: StringInt>(&mut self) {
        // Note: no segment override allowed.
        let mem = self
            .memory
            .read::<S>(self.addr(self.cpu.regs.es, self.cpu.regs.edi));
        let _ = sub::<S>(S::from_eax(self.cpu.regs.eax), mem, &mut self.cpu.flags);
        let step = std::mem::size_of::<S>() as u32;
        if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_sub(step);
        } else {
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_add(step);
        }
    }

    pub fn scasb(&mut self) {
        self.scas::<u8>()
    }
    pub fn scasw(&mut self) {
        self.scas::<u16>()
    }
    pub fn scasd(&mut self) {
        self.scas::<u32>()
    }

    #[inline]
    fn es_base(&self) -> u32 {
        if self.cpu.real_mode {
            segofs(self.cpu.regs.es, 0)
        } else {
            crate::dos::seg_base_of(self.cpu.regs.es)
        }
    }

    fn cmps_base<S: StringInt, const ADDR16: bool>(&mut self, src_base: u32, dst_base: u32) {
        let si = if ADDR16 {
            self.cpu.regs.get_si() as u32
        } else {
            self.cpu.regs.esi
        };
        let di = if ADDR16 {
            self.cpu.regs.get_di() as u32
        } else {
            self.cpu.regs.edi
        };
        let src = self.read_str::<S, ADDR16>(src_base, si);
        let dst = self.read_str::<S, ADDR16>(dst_base, di);
        let _ = sub::<S>(src, dst, &mut self.cpu.flags);
        let step = std::mem::size_of::<S>() as u32;
        self.step_si::<ADDR16>(step);
        self.step_di::<ADDR16>(step);
    }

    pub fn cmps32_base(&mut self, size: u32, src_base: u32) {
        let db = self.es_base();
        match size {
            1 => self.cmps_base::<u8, false>(src_base, db),
            2 => self.cmps_base::<u16, false>(src_base, db),
            _ => self.cmps_base::<u32, false>(src_base, db),
        }
    }

    pub fn cmps16_base(&mut self, size: u32, src_base: u32, dst_base: u32) {
        match size {
            1 => self.cmps_base::<u8, true>(src_base, dst_base),
            2 => self.cmps_base::<u16, true>(src_base, dst_base),
            _ => self.cmps_base::<u32, true>(src_base, dst_base),
        }
    }

    fn cmps<S: StringInt>(&mut self, segment: u16) {
        let src = self.memory.read::<S>(self.addr(segment, self.cpu.regs.esi));
        let dst = self
            .memory
            .read::<S>(self.addr(self.cpu.regs.es, self.cpu.regs.edi));
        let _ = sub::<S>(src, dst, &mut self.cpu.flags);
        let step = std::mem::size_of::<S>() as u32;
        if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_sub(step);
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_sub(step);
        } else {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_add(step);
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_add(step);
        }
    }

    pub fn cmpsb(&mut self, segment: u16) {
        self.cmps::<u8>(segment)
    }
    pub fn cmpsw(&mut self, segment: u16) {
        self.cmps::<u16>(segment)
    }
    pub fn cmpsd(&mut self, segment: u16) {
        self.cmps::<u32>(segment)
    }

    fn movs_base<S: StringInt, const ADDR16: bool>(&mut self, src_base: u32, dst_base: u32) {
        let si = if ADDR16 {
            self.cpu.regs.get_si() as u32
        } else {
            self.cpu.regs.esi
        };
        let di = if ADDR16 {
            self.cpu.regs.get_di() as u32
        } else {
            self.cpu.regs.edi
        };
        let val = self.read_str::<S, ADDR16>(src_base, si);
        self.write_str::<S, ADDR16>(dst_base, di, val);
        let step = std::mem::size_of::<S>() as u32;
        self.step_si::<ADDR16>(step);
        self.step_di::<ADDR16>(step);
    }

    pub fn movs32_base(&mut self, size: u32, src_base: u32) {
        let db = self.es_base();
        match size {
            1 => self.movs_base::<u8, false>(src_base, db),
            2 => self.movs_base::<u16, false>(src_base, db),
            _ => self.movs_base::<u32, false>(src_base, db),
        }
    }

    pub fn movs16_base(&mut self, size: u32, src_base: u32, dst_base: u32) {
        match size {
            1 => self.movs_base::<u8, true>(src_base, dst_base),
            2 => self.movs_base::<u16, true>(src_base, dst_base),
            _ => self.movs_base::<u32, true>(src_base, dst_base),
        }
    }

    fn movs<S: StringInt>(&mut self, segment: u16) {
        let src_addr = self.addr(segment, self.cpu.regs.esi);
        let val = self.memory.read::<S>(src_addr);
        let dst_addr = self.addr(self.cpu.regs.es, self.cpu.regs.edi);
        self.memory.write::<S>(dst_addr, val);
        let step = std::mem::size_of::<S>() as u32;
        if self.cpu.flags.contains(Flags::DF) {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_sub(step);
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_sub(step);
        } else {
            self.cpu.regs.esi = self.cpu.regs.esi.wrapping_add(step);
            self.cpu.regs.edi = self.cpu.regs.edi.wrapping_add(step);
        }
    }

    pub fn movsb(&mut self, segment: u16) {
        self.movs::<u8>(segment)
    }
    pub fn movsw(&mut self, segment: u16) {
        self.movs::<u16>(segment)
    }
    pub fn movsd(&mut self, segment: u16) {
        self.movs::<u32>(segment)
    }
}

/// String instructions in 64-bit code: rsi/rdi/rcx, element size 1, 2, 4 or 8, flat memory.
/// A 32-bit element written to a register zero-extends it (lodsd), as any 32-bit write does.
#[cfg(feature = "x64")]
impl Context {
    #[inline]
    fn step64(&self, size: u32) -> u64 {
        if self.cpu.flags.contains(Flags::DF) {
            (size as u64).wrapping_neg()
        } else {
            size as u64
        }
    }

    #[inline]
    fn read_n(&self, addr: u64, size: u32) -> u64 {
        let addr = addr as u32;
        match size {
            1 => self.memory.read::<u8>(addr) as u64,
            2 => self.memory.read::<u16>(addr) as u64,
            4 => self.memory.read::<u32>(addr) as u64,
            _ => self.memory.read::<u64>(addr),
        }
    }

    #[inline]
    fn write_n(&mut self, addr: u64, size: u32, v: u64) {
        let addr = addr as u32;
        match size {
            1 => self.memory.write::<u8>(addr, v as u8),
            2 => self.memory.write::<u16>(addr, v as u16),
            4 => self.memory.write::<u32>(addr, v as u32),
            _ => self.memory.write::<u64>(addr, v),
        }
    }

    pub fn movs64(&mut self, size: u32) {
        let v = self.read_n(self.cpu64.regs.rsi, size);
        self.write_n(self.cpu64.regs.rdi, size, v);
        let step = self.step64(size);
        self.cpu64.regs.rsi = self.cpu64.regs.rsi.wrapping_add(step);
        self.cpu64.regs.rdi = self.cpu64.regs.rdi.wrapping_add(step);
    }

    pub fn stos64(&mut self, size: u32) {
        self.write_n(self.cpu64.regs.rdi, size, self.cpu64.regs.rax);
        self.cpu64.regs.rdi = self.cpu64.regs.rdi.wrapping_add(self.step64(size));
    }

    pub fn lods64(&mut self, size: u32) {
        let v = self.read_n(self.cpu64.regs.rsi, size);
        let rax = self.cpu64.regs.rax;
        self.cpu64.regs.rax = match size {
            1 => rax & !0xff | v,
            2 => rax & !0xffff | v,
            _ => v,
        };
        self.cpu64.regs.rsi = self.cpu64.regs.rsi.wrapping_add(self.step64(size));
    }

    /// Flags of `x - y` at the element size.
    fn cmp_n(&mut self, x: u64, y: u64, size: u32) {
        let f = &mut self.cpu.flags;
        match size {
            1 => _ = sub::<u8>(x as u8, y as u8, f),
            2 => _ = sub::<u16>(x as u16, y as u16, f),
            4 => _ = sub::<u32>(x as u32, y as u32, f),
            _ => _ = sub::<u64>(x, y, f),
        }
    }

    pub fn scas64(&mut self, size: u32) {
        let mem = self.read_n(self.cpu64.regs.rdi, size);
        self.cmp_n(self.cpu64.regs.rax, mem, size);
        self.cpu64.regs.rdi = self.cpu64.regs.rdi.wrapping_add(self.step64(size));
    }

    pub fn cmps64(&mut self, size: u32) {
        let src = self.read_n(self.cpu64.regs.rsi, size);
        let dst = self.read_n(self.cpu64.regs.rdi, size);
        self.cmp_n(src, dst, size);
        let step = self.step64(size);
        self.cpu64.regs.rsi = self.cpu64.regs.rsi.wrapping_add(step);
        self.cpu64.regs.rdi = self.cpu64.regs.rdi.wrapping_add(step);
    }

    pub fn rep64(&mut self, rep: Rep, func: impl Fn(&mut Context)) {
        while self.cpu64.regs.rcx != 0 {
            func(self);
            self.cpu64.regs.rcx = self.cpu64.regs.rcx.wrapping_sub(1);
            match rep {
                Rep::REPE if !self.cpu.flags.contains(Flags::ZF) => break,
                Rep::REPNE if self.cpu.flags.contains(Flags::ZF) => break,
                _ => {}
            }
        }
    }

    /// `rep movs` in 64-bit code: page-chunked bulk copy when the element loop would do the same
    /// (see rep_movs32). MSVC's x64 memcpy and inlined copies use `rep movsb`.
    pub fn rep_movs64(&mut self, size: u32) {
        let size: u32 = match size {
            1 => 1,
            2 => 2,
            4 => 4,
            _ => 8,
        };
        #[allow(unused_mut)]
        let mut remaining = self.cpu64.regs.rcx;
        if remaining == 0 {
            return;
        }
        let (s, d) = (self.cpu64.regs.rsi, self.cpu64.regs.rdi);
        let n = remaining.saturating_mul(size as u64);
        let len = self.memory.bytes.len() as u64;
        if !self.cpu.flags.contains(Flags::DF)
            && s >= 0x1000
            && d >= 0x1000
            && s.saturating_add(n) <= len
            && d.saturating_add(n) <= len
            && (d <= s || d >= s + n)
        {
            #[cfg(target_arch = "wasm32")]
            {
                let (su, du, nu) = (s as usize, d as usize, n as usize);
                self.memory.bytes.copy_within(su..su + nu, du);
                self.cpu64.regs.rsi = s + n;
                self.cpu64.regs.rdi = d + n;
                self.cpu64.regs.rcx = 0;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let shift = size.trailing_zeros();
                let base_off = self.memory.bytes.as_ptr() as usize as u32;
                let mut cur_s = s;
                let mut cur_d = d;
                while remaining != 0 {
                    let k = remaining
                        .min(elems_in_page(base_off, cur_s as u32, size, shift, false) as u64)
                        .min(elems_in_page(base_off, cur_d as u32, size, shift, false) as u64);
                    let (done, bytes) = if k == 0 {
                        let mut tmp = [0u8; 8];
                        let sz = size as usize;
                        let (cs, cd) = (cur_s as usize, cur_d as usize);
                        tmp[..sz].copy_from_slice(&self.memory.bytes[cs..cs + sz]);
                        self.memory.bytes[cd..cd + sz].copy_from_slice(&tmp[..sz]);
                        (1u64, size as u64)
                    } else {
                        let bytes = k << shift;
                        let (cs, cd) = (cur_s as usize, cur_d as usize);
                        self.memory.bytes.copy_within(cs..cs + bytes as usize, cd);
                        (k, bytes)
                    };
                    cur_s += bytes;
                    cur_d += bytes;
                    remaining -= done;
                    set_reg64_volatile(&mut self.cpu64.regs.rsi, cur_s);
                    set_reg64_volatile(&mut self.cpu64.regs.rdi, cur_d);
                    set_reg64_volatile(&mut self.cpu64.regs.rcx, remaining);
                }
            }
            return;
        }
        self.rep64(Rep::REP, |ctx: &mut Context| ctx.movs64(size));
    }

    /// `rep stos` counterpart of `rep_movs64` (MSVC's inlined memset is `rep stosb`).
    pub fn rep_stos64(&mut self, size: u32) {
        let size: u32 = match size {
            1 => 1,
            2 => 2,
            4 => 4,
            _ => 8,
        };
        #[allow(unused_mut)]
        let mut remaining = self.cpu64.regs.rcx;
        if remaining == 0 {
            return;
        }
        let d = self.cpu64.regs.rdi;
        let n = remaining.saturating_mul(size as u64);
        if !self.cpu.flags.contains(Flags::DF)
            && d >= 0x1000
            && d.saturating_add(n) <= self.memory.bytes.len() as u64
        {
            let v = self.cpu64.regs.rax.to_le_bytes();
            #[cfg(target_arch = "wasm32")]
            {
                let dst = &mut self.memory.bytes[d as usize..d as usize + n as usize];
                let sz = size as usize;
                if sz == 1 {
                    dst.fill(v[0]);
                } else {
                    dst.chunks_exact_mut(sz)
                        .for_each(|c| c.copy_from_slice(&v[..sz]));
                }
                self.cpu64.regs.rdi = d + n;
                self.cpu64.regs.rcx = 0;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let shift = size.trailing_zeros();
                let base_off = self.memory.bytes.as_ptr() as usize as u32;
                let mut cur_d = d;
                while remaining != 0 {
                    let k = remaining
                        .min(elems_in_page(base_off, cur_d as u32, size, shift, false) as u64);
                    let (done, bytes) = if k == 0 {
                        let sz = size as usize;
                        let cd = cur_d as usize;
                        self.memory.bytes[cd..cd + sz].copy_from_slice(&v[..sz]);
                        (1u64, size as u64)
                    } else {
                        let bytes = k << shift;
                        let cd = cur_d as usize;
                        let dst = &mut self.memory.bytes[cd..cd + bytes as usize];
                        let sz = size as usize;
                        dst.chunks_exact_mut(sz)
                            .for_each(|c| c.copy_from_slice(&v[..sz]));
                        (k, bytes)
                    };
                    cur_d += bytes;
                    remaining -= done;
                    set_reg64_volatile(&mut self.cpu64.regs.rdi, cur_d);
                    set_reg64_volatile(&mut self.cpu64.regs.rcx, remaining);
                }
            }
            return;
        }
        self.rep64(Rep::REP, |ctx: &mut Context| ctx.stos64(size));
    }
}
