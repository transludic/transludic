bitflags::bitflags! {
    #[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
    pub struct Flags: u32 {
        /// carry
        const CF = 1 << 0;
        /// parity
        const PF = 1 << 2;
        /// auxiliary carry
        const AF = 1 << 4;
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
    /// EFLAGS bit 1 is architecturally always 1 (Intel SDM Vol. 1 §3.4.3).
    pub const FIXED_1: u32 = 1 << 1;
    /// Bits cleared in a PUSHF/PUSHFD image: reserved bits (3, 5, 15, 22..31) plus
    /// RF (16) and VM (17) (Intel SDM Vol. 2B PUSHF/PUSHFD).
    pub const PUSH_CLEAR: u32 = 0xFFC3_8028;
    /// Bits writable by POPFD in ring-3 protected mode (CPL > IOPL):
    /// CF(0), PF(2), AF(4), ZF(6), SF(7), TF(8), DF(10), OF(11), NT(14), AC(18), ID(21).
    pub const POPFD_USER: u32 = 0x0024_4DD5;
    /// Low 16-bit subset of `POPFD_USER`, writable by 16-bit POPF in ring-3 protected mode.
    pub const POPF_USER: u32 = 0x0000_4DD5;
    /// Bits preserved across POPFD in ring-3 protected mode: IF(9), IOPL(12..13), VM(17),
    /// VIF(19), VIP(20). Reserved bits and RF(16) are cleared; bit 1 is forced to 1.
    pub const POPFD_KEEP: u32 = 0x001A_3200;
    /// Bits preserved across 16-bit POPF in ring-3 protected mode: non-reserved upper bits
    /// (16..21) plus low privileged bits IF(9) and IOPL(12..13).
    pub const POPF_KEEP: u32 = 0x003F_3200;
    /// Interrupt enable flag (bit 9), writable in DOS and real-address mode.
    pub const IF_BIT: u32 = 1 << 9;
    /// IOPL field (bits 12..13), writable in real-address mode.
    pub const IOPL_MASK: u32 = 3 << 12;

    /// Format a 32-bit EFLAGS word as pushed by PUSHF/PUSHFD: bit 1 forced to 1, reserved
    /// bits and VM/RF cleared.
    #[inline(always)]
    pub const fn pushed_image(bits: u32) -> u32 {
        (bits | Self::FIXED_1) & !Self::PUSH_CLEAR
    }

    /// Apply a 16-bit POPF of `v` onto `old` in protected mode (or flat DOS when `dos` is
    /// true, allowing IF to be modified).
    #[inline(always)]
    pub const fn popped_16(old: u32, v: u16, dos: bool) -> u32 {
        let if_bit = if dos { Self::IF_BIT } else { 0 };
        let keep = Self::POPF_KEEP & !if_bit;
        let user = Self::POPF_USER | if_bit;
        (old & keep) | ((v as u32) & user) | Self::FIXED_1
    }

    /// Apply a 32-bit POPFD of `v` onto `old` in protected mode (or flat DOS when `dos` is
    /// true, allowing IF to be modified).
    #[inline(always)]
    pub const fn popped_32(old: u32, v: u32, dos: bool) -> u32 {
        let if_bit = if dos { Self::IF_BIT } else { 0 };
        let keep = Self::POPFD_KEEP & !if_bit;
        let user = Self::POPFD_USER | if_bit;
        (old & keep) | (v & user) | Self::FIXED_1
    }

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
    | Flags::AF.bits()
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
    pub af: bool,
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
            af: b & Flags::AF.bits() != 0,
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
            | (self.af as u32) * Flags::AF.bits()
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
        if b & Flags::AF.bits() != 0 {
            self.af = v;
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
            && (b & Flags::AF.bits() == 0 || self.af)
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

    #[test]
    fn eflags_push_pop_masks() {
        // Fresh 0 flags -> bit 1 is forced to 1 on push.
        assert_eq!(Flags::pushed_image(0), Flags::FIXED_1);
        // Reserved bits (3, 5, 15, 22..31) plus RF(16) and VM(17) are cleared on push.
        assert_eq!(Flags::pushed_image(u32::MAX), 0x003C_7FD7);
        assert_eq!(Flags::pushed_image(0x0003_0000), Flags::FIXED_1);

        // Ring-3 POPFD (dos = false): writes user bits only, preserves IF/IOPL/VM/VIF/VIP,
        // clears RF and reserved bits, forces bit 1 = 1.
        let prev = Flags::IF_BIT | (3 << 12) | (1 << 17) | (1 << 19) | (1 << 20);
        assert_eq!(Flags::popped_32(prev, 0, false), prev | Flags::FIXED_1);
        assert_eq!(
            Flags::popped_32(0, u32::MAX, false),
            Flags::POPFD_USER | Flags::FIXED_1
        );
        // RF(16) cannot be set by POPFD, and reserved bits are cleared.
        assert_eq!(Flags::popped_32(0, 0xFFC1_8028, false), Flags::FIXED_1);

        // Ring-3 POPF (16-bit, dos = false): preserves high non-reserved bits (e.g. ID, AC)
        // plus IF/IOPL, writes low user bits, forces bit 1 = 1.
        let hi_id = Flags::ID.bits() | (1 << 18);
        assert_eq!(
            Flags::popped_16(hi_id | Flags::IF_BIT, 0, false),
            hi_id | Flags::IF_BIT | Flags::FIXED_1
        );
        assert_eq!(
            Flags::popped_16(hi_id, u16::MAX, false),
            hi_id | Flags::POPF_USER | Flags::FIXED_1
        );

        // Flat DOS (dos = true): IF is writable while IOPL/VM/VIF/VIP stay preserved.
        assert_eq!(
            Flags::popped_32(Flags::IF_BIT | (3 << 12), 0, true),
            (3 << 12) | Flags::FIXED_1
        );
        assert_eq!(
            Flags::popped_32(0, Flags::IF_BIT, true),
            Flags::IF_BIT | Flags::FIXED_1
        );
        assert_eq!(
            Flags::popped_16(Flags::ID.bits() | Flags::IF_BIT, 0, true),
            Flags::ID.bits() | Flags::FIXED_1
        );
        assert_eq!(
            Flags::popped_16(Flags::ID.bits(), Flags::IF_BIT as u16, true),
            Flags::ID.bits() | Flags::IF_BIT | Flags::FIXED_1
        );
    }
}
