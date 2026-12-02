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
}

impl StringInt for u8 {
    fn from_eax(u: u32) -> Self {
        u as u8
    }
    fn set_eax(&self, regs: &mut Regs) {
        // Note: cannot use `eax = Self as u8` because that clears high bits of eax.
        regs.set_al(*self);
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
}
impl StringInt for u32 {
    fn from_eax(u: u32) -> Self {
        u as u32
    }
    fn set_eax(&self, regs: &mut Regs) {
        regs.eax = *self;
    }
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
    /// element loop would do (flat addressing, forward direction, in bounds, past the null
    /// page, and no overlap the loop would replicate: memmove semantics hold when the
    /// destination starts at or below the source). MSVC's memcpy/memmove are built on it.
    pub fn rep_movs32(&mut self, size: u32, segment: u16) {
        let (s, d) = (self.cpu.regs.esi as usize, self.cpu.regs.edi as usize);
        // In u64: on wasm32, usize can't hold ecx * size or an end past 4 GiB.
        let n = self.cpu.regs.ecx as u64 * size as u64;
        let len = self.memory.bytes.len() as u64;
        if !self.cpu.real_mode
            && !self.cpu.flags.contains(Flags::DF)
            && s >= 0x1000
            && d >= 0x1000
            && s as u64 + n <= len
            && d as u64 + n <= len
            && (d <= s || d as u64 >= s as u64 + n)
        {
            let n = n as usize;
            self.note_copy(d as u32, n as u32, s as u32);
            self.memory.bytes.copy_within(s..s + n, d);
            self.cpu.regs.esi = (s + n) as u32;
            self.cpu.regs.edi = (d + n) as u32;
            self.cpu.regs.ecx = 0;
            return;
        }
        match size {
            1 => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsb(segment)),
            2 => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsw(segment)),
            _ => self.rep32(Rep::REP, |ctx: &mut Context| ctx.movsd(segment)),
        }
    }

    /// `rep stos` counterpart of `rep_movs32`.
    pub fn rep_stos32(&mut self, size: u32) {
        let d = self.cpu.regs.edi as usize;
        let n = self.cpu.regs.ecx as u64 * size as u64; // u64: see rep_movs32
        if !self.cpu.real_mode
            && !self.cpu.flags.contains(Flags::DF)
            && d >= 0x1000
            && d as u64 + n <= self.memory.bytes.len() as u64
        {
            let n = n as usize;
            let v = self.cpu.regs.eax.to_le_bytes();
            let dst = &mut self.memory.bytes[d..d + n];
            match size {
                1 => dst.fill(v[0]),
                2 => dst
                    .chunks_exact_mut(2)
                    .for_each(|c| c.copy_from_slice(&v[..2])),
                _ => dst.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&v)),
            }
            self.cpu.regs.edi = (d + n) as u32;
            self.cpu.regs.ecx = 0;
            return;
        }
        match size {
            1 => self.rep32(Rep::REP, Context::stosb),
            2 => self.rep32(Rep::REP, Context::stosw),
            _ => self.rep32(Rep::REP, Context::stosd),
        }
    }

    pub fn addr(&self, seg: u16, offset: u32) -> u32 {
        if self.cpu.real_mode {
            segofs(seg, offset as u16)
        } else {
            offset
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
