use crate::{Context, Flags, segofs};

impl Context {
    #[inline]
    pub fn push32(&mut self, x: u32) {
        self.cpu.regs.esp -= 4;
        // The stack is low guest memory (memory.rs read_low): no fold.
        self.memory.write_low::<u32>(self.cpu.regs.esp, x);
    }

    #[inline]
    pub fn push16(&mut self, x: u16) {
        self.cpu.regs.esp -= 2;
        self.memory
            .write::<u16>(segofs(self.cpu.regs.ss, self.cpu.regs.get_sp()), x);
    }

    /// cpuid, describing a Pentium II-class CPU with FPU, TSC and MMX (no SSE, no
    /// 3DNow!, no CMOV), so programs take the paths this runtime implements.
    #[inline]
    pub fn cpuid(&mut self) {
        let (eax, ebx, ecx, edx) = match self.cpu.regs.eax {
            // Highest leaf, and "GenuineIntel" in ebx:edx:ecx.
            0 => (1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69),
            // Family 6 (a Pentium II-class part) with FPU, TSC and MMX: the code paths the
            // translator implements and that Deus Ex's profiles and benchmarks exercise.
            // SSE/KNI, 3DNow! and CMOV stay off, since those instructions aren't translated.
            1 => (0x633, 0, 0, (1 << 0) | (1 << 4) | (1 << 23)),
            _ => (0, 0, 0, 0),
        };
        self.cpu.regs.eax = eax;
        self.cpu.regs.ebx = ebx;
        self.cpu.regs.ecx = ecx;
        self.cpu.regs.edx = edx;
    }

    /// cpuid for 32-bit code translated with tc --sse: as `cpuid`, plus the instructions that
    /// adds (CX8, CMOV, FXSR, SSE, SSE2), as a Pentium 4-class part.
    #[inline]
    pub fn cpuid_sse2(&mut self) {
        let (eax, ebx, ecx, edx) = match self.cpu.regs.eax {
            0 => (1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69),
            1 => (
                0x0f29, // family 15
                0,
                0,
                (1 << 0)
                    | (1 << 4)
                    | (1 << 8)
                    | (1 << 15)
                    | (1 << 23)
                    | (1 << 24)
                    | (1 << 25)
                    | (1 << 26),
            ),
            _ => (0, 0, 0, 0),
        };
        self.cpu.regs.eax = eax;
        self.cpu.regs.ebx = ebx;
        self.cpu.regs.ecx = ecx;
        self.cpu.regs.edx = edx;
    }

    /// cpuid for 64-bit code: the x86-64 baseline (FPU, TSC, CX8, CMOV, MMX, FXSR, SSE, SSE2)
    /// and long mode. Higher SSE levels and AVX stay off until translated (see x64/PLAN.md).
    #[cfg(feature = "x64")]
    #[inline]
    pub fn cpuid64(&mut self) {
        let (eax, ebx, ecx, edx): (u32, u32, u32, u32) = match self.cpu64.regs.rax as u32 {
            0 => (1, 0x756e_6547, 0x6c65_746e, 0x4965_6e69),
            1 => (
                0x0006_06a0, // family 6
                0,
                0,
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
        self.cpu64.regs.rsp = self.cpu64.regs.rsp.wrapping_sub(8);
        self.memory.write::<u64>(self.cpu64.regs.rsp as u32, x);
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
        self.cpu.regs.esp += 4;
        x
    }

    #[inline]
    pub fn pop16(&mut self) -> u16 {
        let x = self
            .memory
            .read::<u16>(segofs(self.cpu.regs.ss, self.cpu.regs.get_sp()));
        self.cpu.regs.esp += 2;
        x
    }

    #[inline]
    pub fn pushad(&mut self) {
        let esp = self.cpu.regs.esp;
        self.push32(self.cpu.regs.eax);
        self.push32(self.cpu.regs.ecx);
        self.push32(self.cpu.regs.edx);
        self.push32(self.cpu.regs.ebx);
        self.push32(esp);
        self.push32(self.cpu.regs.ebp);
        self.push32(self.cpu.regs.esi);
        self.push32(self.cpu.regs.edi);
    }

    #[inline]
    pub fn popad(&mut self) {
        self.cpu.regs.edi = self.pop32();
        self.cpu.regs.esi = self.pop32();
        self.cpu.regs.ebp = self.pop32();
        self.pop32();
        self.cpu.regs.ebx = self.pop32();
        self.cpu.regs.edx = self.pop32();
        self.cpu.regs.ecx = self.pop32();
        self.cpu.regs.eax = self.pop32();
    }

    #[inline]
    pub fn enter(&mut self, bytes: u16, nesting: u8) {
        assert_eq!(nesting, 0);
        self.push32(self.cpu.regs.ebp);
        self.cpu.regs.ebp = self.cpu.regs.esp;
        self.cpu.regs.esp -= bytes as u32;
    }

    #[inline]
    pub fn leave(self: &mut Context) {
        self.cpu.regs.esp = self.cpu.regs.ebp;
        self.cpu.regs.ebp = self.pop32();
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
        let offset = if self.cpu.real_mode {
            self.cpu.regs.get_bx() as u32
        } else {
            self.cpu.regs.ebx
        };
        let offset = offset.wrapping_add(self.cpu.regs.get_al() as u32);
        let value = self.memory.read::<u8>(self.addr(segment, offset));
        self.cpu.regs.set_al(value);
    }
}

/// push32 on a function-local copy of the registers (tc --functions).
#[inline(always)]
pub fn push32(regs: &mut crate::Regs, memory: &mut crate::Memory, x: u32) {
    regs.esp = regs.esp.wrapping_sub(4);
    memory.write_low::<u32>(regs.esp, x);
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
    regs.rsp = regs.rsp.wrapping_sub(8);
    memory.write::<u64>(regs.rsp as u32, x);
}

/// pop64 on a function-local copy of the registers (tc --functions, 64-bit code).
#[inline(always)]
pub fn pop64(regs: &mut crate::Regs64, memory: &crate::Memory) -> u64 {
    let x = memory.read::<u64>(regs.rsp as u32);
    regs.rsp = regs.rsp.wrapping_add(8);
    x
}
