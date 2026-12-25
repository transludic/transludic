use crate::{Context, Flags, segofs};

impl Context {
    #[inline]
    pub fn push32(&mut self, x: u32) {
        let esp = self.cpu.regs.esp.wrapping_sub(4);
        // The stack is low guest memory (memory.rs read_low): no fold.
        self.memory.write_low::<u32>(esp, x);
        self.cpu.regs.esp = esp;
    }

    /// A word push in 32-bit protected-mode code (`push ax`, `pushw ds`, `pushfw`): esp drops
    /// by 2 and the word goes at ss:esp, flat (Intel SDM PUSH: the stack-address size is the
    /// SS descriptor's B bit, 32 here); push16 is the real-mode ss:sp form (issue 903).
    #[inline]
    pub fn push16_flat(&mut self, x: u16) {
        let esp = self.cpu.regs.esp.wrapping_sub(2);
        self.memory.write_low::<u16>(esp, x);
        self.cpu.regs.esp = esp;
    }

    /// pop16 in 32-bit protected-mode code (see push16_flat).
    #[inline]
    pub fn pop16_flat(&mut self) -> u16 {
        let x = self.memory.read_low::<u16>(self.cpu.regs.esp);
        self.cpu.regs.esp = self.cpu.regs.esp.wrapping_add(2);
        x
    }

    /// Read a 16-bit word from real-mode `seg:off`, wrapping offset `0xFFFF -> 0x0000` within
    /// the segment (E8.4).
    #[inline]
    pub(crate) fn read_seg16(&self, seg: u16, off: u16) -> u16 {
        if off == 0xffff {
            let lo = self.memory.read::<u8>(segofs(seg, 0xffff));
            let hi = self.memory.read::<u8>(segofs(seg, 0x0000));
            u16::from_le_bytes([lo, hi])
        } else {
            self.memory.read::<u16>(segofs(seg, off))
        }
    }

    /// Write a 16-bit word to real-mode `seg:off`, wrapping offset `0xFFFF -> 0x0000` within
    /// the segment (E8.4).
    #[inline]
    pub(crate) fn write_seg16(&mut self, seg: u16, off: u16, x: u16) {
        if off == 0xffff {
            let b = x.to_le_bytes();
            self.memory.write::<u8>(segofs(seg, 0xffff), b[0]);
            self.memory.write::<u8>(segofs(seg, 0x0000), b[1]);
        } else {
            self.memory.write::<u16>(segofs(seg, off), x);
        }
    }

    #[inline]
    pub fn push16(&mut self, x: u16) {
        // A 16-bit stack: SP wraps within the segment, ESP's high half stays (Intel SDM PUSH,
        // StackAddrSize 16). Write memory before committing SP for fault atomicity (E8.1).
        let sp = self.cpu.regs.get_sp().wrapping_sub(2);
        self.write_seg16(self.cpu.regs.ss, sp, x);
        self.cpu.regs.set_sp(sp);
    }

    /// cpuid, describing a Pentium II-class CPU with FPU, TSC and MMX (no SSE, no
    /// 3DNow!, no CMOV), so programs take the paths this runtime implements.
    #[inline]
    pub fn cpuid(&mut self) {
        self.cpuid_from(false);
    }

    /// cpuid for 32-bit code translated with tc --sse: as `cpuid`, plus the instructions that
    /// adds (CX8, CMOV, FXSR, SSE, SSE2), as a Pentium 4-class part.
    #[inline]
    pub fn cpuid_sse2(&mut self) {
        self.cpuid_from(true);
    }

    #[inline]
    fn cpuid_from(&mut self, sse: bool) {
        let [eax, ebx, ecx, edx] = cpuid_leaf(sse, self.cpu.regs.eax);
        self.cpu.regs.eax = eax;
        self.cpu.regs.ebx = ebx;
        self.cpu.regs.ecx = ecx;
        self.cpu.regs.edx = edx;
    }

    /// cpuid for 64-bit code: the x86-64 baseline (FPU, TSC, CX8, CMOV, MMX, FXSR, SSE, SSE2)
    /// plus SSE3 (ECX bit 0) and long mode. Higher SSE levels and AVX stay off until translated
    /// (see x64/PLAN.md).
    #[cfg(feature = "x64")]
    #[inline]
    pub fn cpuid64(&mut self) {
        let (eax, ebx, ecx, edx): (u32, u32, u32, u32) = match self.cpu64.regs.rax as u32 {
            0 => (1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69),
            1 => (
                0x0006_06a0, // family 6
                0,
                1 << 0, // SSE3
                (1 << 0)
                    | (1 << 4)
                    | (1 << 8)
                    | (1 << 15)
                    | (1 << 23)
                    | (1 << 24)
                    | (1 << 25)
                    | (1 << 26),
            ),
            0x8000_0000 => (0x8000_0001, 0, 0, 0),
            0x8000_0001 => (0, 0, 1, 1 << 29), // LAHF in long mode; long mode
            _ => (0, 0, 0, 0),
        };
        self.cpu64.regs.rax = eax as u64;
        self.cpu64.regs.rbx = ebx as u64;
        self.cpu64.regs.rcx = ecx as u64;
        self.cpu64.regs.rdx = edx as u64;
    }

    #[cfg(feature = "x64")]
    #[inline]
    pub fn push64(&mut self, x: u64) {
        let rsp = self.cpu64.regs.rsp.wrapping_sub(8);
        self.memory.write::<u64>(rsp as u32, x);
        self.cpu64.regs.rsp = rsp;
    }

    #[cfg(feature = "x64")]
    #[inline]
    pub fn pop64(&mut self) -> u64 {
        let x = self.memory.read::<u64>(self.cpu64.regs.rsp as u32);
        self.cpu64.regs.rsp = self.cpu64.regs.rsp.wrapping_add(8);
        x
    }

    #[inline]
    pub fn pop32(&mut self) -> u32 {
        let x = self.memory.read_low::<u32>(self.cpu.regs.esp);
        self.cpu.regs.esp = self.cpu.regs.esp.wrapping_add(4);
        x
    }

    #[inline]
    pub fn pop16(&mut self) -> u16 {
        let sp = self.cpu.regs.get_sp();
        let x = self.read_seg16(self.cpu.regs.ss, sp);
        self.cpu.regs.set_sp(sp.wrapping_add(2));
        x
    }

    #[inline]
    pub fn pushad(&mut self) {
        let r = &self.cpu.regs;
        let dwords = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi];
        let esp = r.esp.wrapping_sub(32);
        for (k, v) in dwords.into_iter().enumerate() {
            self.memory
                .write_low::<u32>(esp.wrapping_add(28 - 4 * k as u32), v);
        }
        self.cpu.regs.esp = esp;
    }

    #[inline]
    pub fn popad(&mut self) {
        let esp = self.cpu.regs.esp;
        let d = |k: u32| self.memory.read_low::<u32>(esp.wrapping_add(4 * k));
        let dwords = [d(0), d(1), d(2), d(3), d(4), d(5), d(6), d(7)];
        let r = &mut self.cpu.regs;
        r.edi = dwords[0];
        r.esi = dwords[1];
        r.ebp = dwords[2];
        r.ebx = dwords[4];
        r.edx = dwords[5];
        r.ecx = dwords[6];
        r.eax = dwords[7];
        r.esp = esp.wrapping_add(32);
    }

    /// pusha with a 16-bit operand size (`pushaw`) in 32-bit code: ax, cx, dx, bx, the
    /// original sp, bp, si and di, as eight words below esp (all of esp addresses the stack).
    pub fn pushaw(&mut self) {
        let r = &self.cpu.regs;
        let words = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi].map(|v| v as u16);
        let esp = r.esp.wrapping_sub(16);
        for (k, w) in words.into_iter().enumerate() {
            self.memory
                .write::<u16>(esp.wrapping_add(14 - 2 * k as u32), w);
        }
        self.cpu.regs.esp = esp;
    }

    /// popa with a 16-bit operand size (`popaw`) in 32-bit code: the low words of di, si, bp,
    /// (sp's word is skipped), bx, dx, cx and ax; their upper halves stay.
    pub fn popaw(&mut self) {
        let esp = self.cpu.regs.esp;
        let w = |k: u32| self.memory.read::<u16>(esp.wrapping_add(2 * k));
        let words = [w(0), w(1), w(2), w(4), w(5), w(6), w(7)];
        let r = &mut self.cpu.regs;
        r.set_di(words[0]);
        r.set_si(words[1]);
        r.set_bp(words[2]);
        r.set_bx(words[3]);
        r.set_dx(words[4]);
        r.set_cx(words[5]);
        r.set_ax(words[6]);
        r.esp = esp.wrapping_add(16);
    }

    /// pusha in 16-bit (real-mode) code, on the stack at ss:sp.
    pub fn pusha16(&mut self) {
        let r = &self.cpu.regs;
        let words = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi].map(|v| v as u16);
        let ss = r.ss;
        let sp = r.get_sp().wrapping_sub(16);
        for (k, w) in words.into_iter().enumerate() {
            self.write_seg16(ss, sp.wrapping_add(14 - 2 * k as u16), w);
        }
        self.cpu.regs.set_sp(sp);
    }

    /// popa in 16-bit (real-mode) code.
    pub fn popa16(&mut self) {
        let ss = self.cpu.regs.ss;
        let sp = self.cpu.regs.get_sp();
        let w = |k: u16| self.read_seg16(ss, sp.wrapping_add(2 * k));
        let words = [w(0), w(1), w(2), w(3), w(4), w(5), w(6), w(7)];
        let r = &mut self.cpu.regs;
        r.set_di(words[0]);
        r.set_si(words[1]);
        r.set_bp(words[2]);
        r.set_bx(words[4]);
        r.set_dx(words[5]);
        r.set_cx(words[6]);
        r.set_ax(words[7]);
        r.set_sp(sp.wrapping_add(16));
    }

    /// `enter size, level` in 32-bit code (Intel SDM vol. 2A ENTER, operand and stack size
    /// 32): ebp pushed; for level L > 0 (mod 32), L - 1 enclosing frame pointers copied from
    /// [ebp - 4], [ebp - 8] .. and then the new frame's pushed; ebp = the frame, esp less `size`.
    #[inline]
    pub fn enter(&mut self, bytes: u16, nesting: u8) {
        let level = nesting % 32;
        let mut sp = self.cpu.regs.esp.wrapping_sub(4);
        self.memory.write_low::<u32>(sp, self.cpu.regs.ebp);
        let frame = sp;
        if level > 0 {
            // irops: the nesting levels.
            let mut bp = self.cpu.regs.ebp;
            for _ in 1..level {
                bp = bp.wrapping_sub(4);
                let v = self.memory.read::<u32>(bp);
                sp = sp.wrapping_sub(4);
                self.memory.write_low::<u32>(sp, v);
            }
            sp = sp.wrapping_sub(4);
            self.memory.write_low::<u32>(sp, frame);
        }
        self.cpu.regs.ebp = frame;
        self.cpu.regs.esp = sp.wrapping_sub(bytes as u32);
    }

    #[inline]
    pub fn leave(self: &mut Context) {
        let ebp = self.cpu.regs.ebp;
        let old_ebp = self.memory.read_low::<u32>(ebp);
        self.cpu.regs.esp = ebp.wrapping_add(4);
        self.cpu.regs.ebp = old_ebp;
    }

    /// `enter size, level` with a 16-bit operand size (`66 C8`) in 32-bit code (Intel SDM vol.
    /// 2A ENTER, OperandSize = 16, StackAddrSize = 32): BP pushed as a word on flat ESP,
    /// enclosing frame pointers copied as words from `[EBP - 2*k]`, BP updated keeping EBP's
    /// upper 16 bits, and ESP decremented by `bytes`.
    pub fn enter16_flat(&mut self, bytes: u16, nesting: u8) {
        let level = nesting % 32;
        let mut sp = self.cpu.regs.esp.wrapping_sub(2);
        self.memory.write_low::<u16>(sp, self.cpu.regs.get_bp());
        let frame = sp;
        if level > 0 {
            let mut bp = self.cpu.regs.ebp;
            for _ in 1..level {
                bp = bp.wrapping_sub(2);
                let v = self.memory.read::<u16>(bp);
                sp = sp.wrapping_sub(2);
                self.memory.write_low::<u16>(sp, v);
            }
            sp = sp.wrapping_sub(2);
            self.memory.write_low::<u16>(sp, frame as u16);
        }
        self.cpu.regs.set_bp(frame as u16);
        self.cpu.regs.esp = sp.wrapping_sub(bytes as u32);
    }

    /// `leave` with a 16-bit operand size (`66 C9`) in 32-bit code (Intel SDM vol. 2A LEAVE,
    /// OperandSize = 16, StackAddrSize = 32): ESP = EBP, then BP popped as a word keeping EBP's
    /// upper 16 bits.
    #[inline]
    pub fn leave16_flat(&mut self) {
        let ebp = self.cpu.regs.ebp;
        let bp = self.memory.read_low::<u16>(ebp);
        self.cpu.regs.esp = ebp.wrapping_add(2);
        self.cpu.regs.set_bp(bp);
    }

    /// `enter size, level` in 16-bit (real-mode) code: operand and stack size 16, so BP is
    /// pushed as a word on SS:SP, the frame pointer is SP's word and only SP and BP's low
    /// halves change (Intel SDM ENTER, the operand-size-16 path). Level L > 0 copies L - 1
    /// enclosing frame pointers from SS:BP down, then pushes the new frame's.
    pub fn enter16(&mut self, size: u16, level: u8) {
        let level = level % 32;
        let ss = self.cpu.regs.ss;
        let mut sp = self.cpu.regs.get_sp().wrapping_sub(2);
        let old_bp = self.cpu.regs.get_bp();
        self.write_seg16(ss, sp, old_bp);
        let frame = sp;
        if level > 0 {
            let mut bp = old_bp;
            for _ in 1..level {
                bp = bp.wrapping_sub(2);
                let v = self.read_seg16(ss, bp);
                sp = sp.wrapping_sub(2);
                self.write_seg16(ss, sp, v);
            }
            sp = sp.wrapping_sub(2);
            self.write_seg16(ss, sp, frame);
        }
        self.cpu.regs.set_bp(frame);
        self.cpu.regs.set_sp(sp.wrapping_sub(size));
    }

    /// `leave` in 16-bit (real-mode) code: SP = BP, then BP popped as a word from SS:SP
    /// (Intel SDM LEAVE, stack and operand size 16).
    #[inline]
    pub fn leave16(&mut self) {
        let bp = self.cpu.regs.get_bp();
        let old_bp = self.read_seg16(self.cpu.regs.ss, bp);
        self.cpu.regs.set_sp(bp.wrapping_add(2));
        self.cpu.regs.set_bp(old_bp);
    }

    #[inline]
    pub fn sete(self: &Context) -> u8 {
        self.cpu.flags.contains(Flags::ZF) as u8
    }

    #[inline]
    pub fn setne(self: &Context) -> u8 {
        !self.cpu.flags.contains(Flags::ZF) as u8
    }

    #[inline]
    pub fn setg(self: &Context) -> u8 {
        (!self.cpu.flags.contains(Flags::ZF)
            && self.cpu.flags.contains(Flags::SF) == self.cpu.flags.contains(Flags::OF))
            as u8
    }

    #[inline]
    pub fn setge(self: &Context) -> u8 {
        (self.cpu.flags.contains(Flags::SF) == self.cpu.flags.contains(Flags::OF)) as u8
    }

    #[inline]
    pub fn setl(self: &Context) -> u8 {
        (self.cpu.flags.contains(Flags::SF) != self.cpu.flags.contains(Flags::OF)) as u8
    }

    #[inline]
    pub fn setle(self: &Context) -> u8 {
        (self.cpu.flags.contains(Flags::ZF)
            || self.cpu.flags.contains(Flags::SF) != self.cpu.flags.contains(Flags::OF))
            as u8
    }

    #[inline]
    pub fn seta(self: &Context) -> u8 {
        (!self.cpu.flags.contains(Flags::CF) && !self.cpu.flags.contains(Flags::ZF)) as u8
    }

    #[inline]
    pub fn setae(self: &Context) -> u8 {
        !self.cpu.flags.contains(Flags::CF) as u8
    }

    #[inline]
    pub fn setb(self: &Context) -> u8 {
        self.cpu.flags.contains(Flags::CF) as u8
    }

    #[inline]
    pub fn setbe(self: &Context) -> u8 {
        (self.cpu.flags.contains(Flags::CF) || self.cpu.flags.contains(Flags::ZF)) as u8
    }

    #[inline]
    pub fn sti(&mut self) {
        // TODO: self.cpu.flags.insert(Flags::IF);
    }

    #[inline]
    pub fn cli(&mut self) {
        // TODO: self.cpu.flags.remove(Flags::IF);
    }

    #[inline]
    pub fn xlat(&mut self, segment: u16) {
        let addr16 = self.cpu.real_mode;
        let base = if addr16 {
            segofs(segment, 0)
        } else {
            crate::dos::seg_base_of(segment)
        };
        self.xlat_base(base, addr16);
    }

    /// `xlatb` with an explicit segment base (protected-mode `fs_base` / `seg-bases`, or
    /// real-mode `seg << 4`) and address-size flag (`addr16`: `[bx + al]` wraps at 16 bits).
    #[inline]
    pub fn xlat_base(&mut self, base: u32, addr16: bool) {
        let al = self.cpu.regs.get_al() as u32;
        let offset = if addr16 {
            (self.cpu.regs.get_bx() as u32).wrapping_add(al) & 0xffff
        } else {
            self.cpu.regs.ebx.wrapping_add(al)
        };
        let value = self.memory.read::<u8>(base.wrapping_add(offset));
        self.cpu.regs.set_al(value);
    }
}

/// push32 on a function-local copy of the registers (tc --functions).
#[inline(always)]
pub fn push32(regs: &mut crate::Regs, memory: &mut crate::Memory, x: u32) {
    let esp = regs.esp.wrapping_sub(4);
    memory.write_low::<u32>(esp, x);
    regs.esp = esp;
}

/// pop32 on a function-local copy of the registers (tc --functions).
#[inline(always)]
pub fn pop32(regs: &mut crate::Regs, memory: &crate::Memory) -> u32 {
    let x = memory.read_low::<u32>(regs.esp);
    regs.esp = regs.esp.wrapping_add(4);
    x
}

/// push64 on a function-local copy of the registers (tc --functions, 64-bit code).
#[inline(always)]
pub fn push64(regs: &mut crate::Regs64, memory: &mut crate::Memory, x: u64) {
    let rsp = regs.rsp.wrapping_sub(8);
    memory.write::<u64>(rsp as u32, x);
    regs.rsp = rsp;
}

/// pop64 on a function-local copy of the registers (tc --functions, 64-bit code).
#[inline(always)]
pub fn pop64(regs: &mut crate::Regs64, memory: &crate::Memory) -> u64 {
    let x = memory.read::<u64>(regs.rsp as u32);
    regs.rsp = regs.rsp.wrapping_add(8);
    x
}

#[cfg(test)]
mod tests {
    use crate::test_context as context;

    #[test]
    fn pushaw_popaw() {
        let mut ctx = context();
        let r = &mut ctx.cpu.regs;
        (r.eax, r.ecx, r.edx, r.ebx) = (0xaaaa_0001, 0xcccc_0002, 0xdddd_0003, 0xbbbb_0004);
        (r.esp, r.ebp, r.esi, r.edi) = (0x8000, 0xeeee_0006, 0x5555_0007, 0x7777_0008);
        ctx.pushaw();
        assert_eq!(ctx.cpu.regs.esp, 0x8000 - 16);
        let words: Vec<u16> = (0..8)
            .map(|k| ctx.memory.read::<u16>(0x7ff0 + 2 * k))
            .collect();
        // di at the lowest address, ax at the highest; sp as it was before the push.
        assert_eq!(words, [8, 7, 6, 0x8000, 4, 3, 2, 1]);
        // popaw restores the low words only, and skips sp's.
        let r = &mut ctx.cpu.regs;
        (r.eax, r.ecx, r.edx, r.ebx, r.ebp, r.esi, r.edi) = (!0, !0, !0, !0, !0, !0, !0);
        ctx.memory.write::<u16>(0x7ff0 + 6, 0x1234);
        ctx.popaw();
        let r = &ctx.cpu.regs;
        assert_eq!(
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
            [
                0xffff_0001,
                0xffff_0002,
                0xffff_0003,
                0xffff_0004,
                0x8000,
                0xffff_0006,
                0xffff_0007,
                0xffff_0008
            ]
        );
    }

    #[test]
    fn pusha16_popa16() {
        // Real mode: ss:sp.
        let mut ctx = context();
        let r = &mut ctx.cpu.regs;
        (r.ss, r.esp) = (0x100, 0x100);
        (r.eax, r.ecx, r.edx, r.ebx, r.ebp, r.esi, r.edi) = (1, 2, 3, 4, 6, 7, 8);
        ctx.pusha16();
        assert_eq!(ctx.cpu.regs.esp, 0xf0);
        assert_eq!(ctx.memory.read::<u16>(0x1000 + 0xf0), 8);
        assert_eq!(ctx.memory.read::<u16>(0x1000 + 0xf6), 0x100);
        assert_eq!(ctx.memory.read::<u16>(0x1000 + 0xfe), 1);
        ctx.cpu.regs.eax = 0;
        ctx.popa16();
        assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (1, 0x100));
    }
}

/// 32-bit cpuid's leaves (eax in; eax, ebx, ecx, edx out): `Context::cpuid` (`sse` false) and
/// `cpuid_sse2` (true); any other leaf is `CPUID_OTHER`. Also what the tc IR front end builds
/// cpuid from (theseus-jit front.rs), so the two can't drift apart.
pub const fn cpuid_leaves(sse: bool) -> &'static [(u32, [u32; 4])] {
    if sse {
        &[
            (0, [1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69]),
            (
                1,
                [
                    0x0f29, // family 15
                    0,
                    1 << 0, // SSE3 (matches absent() and tc --sse / jit / interp SSE3 support)
                    (1 << 0)
                        | (1 << 4)
                        | (1 << 8)
                        | (1 << 15)
                        | (1 << 23)
                        | (1 << 24)
                        | (1 << 25)
                        | (1 << 26),
                ],
            ),
        ]
    } else {
        &[
            // Highest leaf, and "GenuineIntel" in ebx:edx:ecx.
            (0, [1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69]),
            // Family 6 (a Pentium II-class part) with FPU, TSC and MMX: the code paths the
            // translator implements and that Deus Ex's profiles and benchmarks exercise.
            // SSE/KNI, 3DNow! and CMOV stay off, since those instructions aren't translated.
            (1, [0x633, 0, 0, (1 << 0) | (1 << 4) | (1 << 23)]),
        ]
    }
}

/// cpuid's result for a leaf `cpuid_leaves` doesn't list.
pub const CPUID_OTHER: [u32; 4] = [0; 4];

/// 32-bit cpuid's result for `leaf` (`cpuid_leaves`).
pub fn cpuid_leaf(sse: bool, leaf: u32) -> [u32; 4] {
    cpuid_leaves(sse)
        .iter()
        .find(|(l, _)| *l == leaf)
        .map_or(CPUID_OTHER, |(_, r)| *r)
}
