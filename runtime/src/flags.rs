bitflags::bitflags! {
    #[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
    pub struct Flags: u32 {
        /// carry
        const CF = 1 << 0;
        /// parity
        const PF = 1 << 2;
        /// zero
        const ZF = 1 << 6;
        /// sign
        const SF = 1 << 7;
        /// direction
        const DF = 1 << 10;
        /// overflow
        const OF = 1 << 11;
        /// cpuid
        const ID = 1 << 21;

        // any flag may be set by operations like SAHF
        const ALL = !0;
    }
}

impl Flags {
    pub fn to_string(&self) -> String {
        self.iter_names()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The flag operations the x86 ops need, so they can work on either the packed `Flags` kept in
/// the CPU state or `LFlags`, the unpacked per-flag locals of function-mode code.
pub trait FlagSet {
    fn set(&mut self, f: Flags, v: bool);
    fn contains(&self, f: Flags) -> bool;
    #[inline(always)]
    fn insert(&mut self, f: Flags) {
        self.set(f, true)
    }
    #[inline(always)]
    fn remove(&mut self, f: Flags) {
        self.set(f, false)
    }
}

impl FlagSet for Flags {
    #[inline(always)]
    fn set(&mut self, f: Flags, v: bool) {
        Flags::set(self, f, v)
    }
    #[inline(always)]
    fn contains(&self, f: Flags) -> bool {
        Flags::contains(self, f)
    }
}

const TRACKED: u32 = Flags::CF.bits()
    | Flags::PF.bits()
    | Flags::ZF.bits()
    | Flags::SF.bits()
    | Flags::DF.bits()
    | Flags::OF.bits();

/// Flags as one bool per flag, for function-mode locals: a flag nothing reads is a dead local,
/// which LLVM deletes along with the computation feeding it. (With a packed u32 it has to
/// prove that through every bit operation and loop phi, and often doesn't.)
#[derive(Debug, Default, Clone, Copy)]
pub struct LFlags {
    pub cf: bool,
    pub pf: bool,
    pub zf: bool,
    pub sf: bool,
    pub df: bool,
    pub of: bool,
    /// All other bits (ID, IF, ...), as in `Flags`.
    pub rest: u32,
}

impl LFlags {
    #[inline(always)]
    pub fn from_flags(f: Flags) -> Self {
        let b = f.bits();
        LFlags {
            cf: b & Flags::CF.bits() != 0,
            pf: b & Flags::PF.bits() != 0,
            zf: b & Flags::ZF.bits() != 0,
            sf: b & Flags::SF.bits() != 0,
            df: b & Flags::DF.bits() != 0,
            of: b & Flags::OF.bits() != 0,
            rest: b & !TRACKED,
        }
    }
    #[inline(always)]
    pub fn from_bits_retain(b: u32) -> Self {
        Self::from_flags(Flags::from_bits_retain(b))
    }
    #[inline(always)]
    pub fn bits(&self) -> u32 {
        (self.rest & !TRACKED)
            | (self.cf as u32) * Flags::CF.bits()
            | (self.pf as u32) * Flags::PF.bits()
            | (self.zf as u32) * Flags::ZF.bits()
            | (self.sf as u32) * Flags::SF.bits()
            | (self.df as u32) * Flags::DF.bits()
            | (self.of as u32) * Flags::OF.bits()
    }
    #[inline(always)]
    pub fn to_flags(self) -> Flags {
        Flags::from_bits_retain(self.bits())
    }
    /// Write the five arithmetic flags (`CF`, `PF`, `ZF`, `SF`, `OF`) into `dst`, preserving
    /// `DF` and untracked bits (such as `ID`/`IF`). Used by flat-DOS functions that never write
    /// `DF` so caller `DF` survives without carrying it through every function's locals.
    #[inline(always)]
    pub fn spill_arith(self, dst: &mut Flags) {
        const ARITH: u32 = Flags::CF.bits()
            | Flags::PF.bits()
            | Flags::ZF.bits()
            | Flags::SF.bits()
            | Flags::OF.bits();
        let kept = dst.bits() & !ARITH;
        let arith = (self.cf as u32) * Flags::CF.bits()
            | (self.pf as u32) * Flags::PF.bits()
            | (self.zf as u32) * Flags::ZF.bits()
            | (self.sf as u32) * Flags::SF.bits()
            | (self.of as u32) * Flags::OF.bits();
        *dst = Flags::from_bits_retain(kept | arith);
    }
}

impl FlagSet for LFlags {
    #[inline(always)]
    fn set(&mut self, f: Flags, v: bool) {
        let b = f.bits();
        if b & Flags::CF.bits() != 0 {
            self.cf = v;
        }
        if b & Flags::PF.bits() != 0 {
            self.pf = v;
        }
        if b & Flags::ZF.bits() != 0 {
            self.zf = v;
        }
        if b & Flags::SF.bits() != 0 {
            self.sf = v;
        }
        if b & Flags::DF.bits() != 0 {
            self.df = v;
        }
        if b & Flags::OF.bits() != 0 {
            self.of = v;
        }
        let other = b & !TRACKED;
        if other != 0 {
            if v {
                self.rest |= other
            } else {
                self.rest &= !other
            }
        }
    }
    #[inline(always)]
    fn contains(&self, f: Flags) -> bool {
        let b = f.bits();
        (b & Flags::CF.bits() == 0 || self.cf)
            && (b & Flags::PF.bits() == 0 || self.pf)
            && (b & Flags::ZF.bits() == 0 || self.zf)
            && (b & Flags::SF.bits() == 0 || self.sf)
            && (b & Flags::DF.bits() == 0 || self.df)
            && (b & Flags::OF.bits() == 0 || self.of)
            && (self.rest & b & !TRACKED) == (b & !TRACKED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_arith_preserves_df_and_untracked_bits() {
        let mut dst = Flags::DF | Flags::ID | Flags::CF | Flags::ZF;
        let mut lf = LFlags::default();
        lf.sf = true;
        lf.of = true;
        lf.df = false;
        lf.spill_arith(&mut dst);
        assert!(dst.contains(Flags::DF), "DF must be preserved");
        assert!(dst.contains(Flags::ID), "untracked bits must be preserved");
        assert!(dst.contains(Flags::SF) && dst.contains(Flags::OF));
        assert!(!dst.contains(Flags::CF) && !dst.contains(Flags::ZF));
    }
}
