#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Regs {
    pub eax: u32,
    pub ecx: u32,
    pub edx: u32,
    pub ebx: u32,

    pub esi: u32,
    pub edi: u32,
    pub esp: u32,
    pub ebp: u32,

    /// Segment registers, only used in 16-bit mode.
    pub cs: u16,
    pub ds: u16,
    pub es: u16,
    pub fs: u16,
    pub gs: u16,
    pub ss: u16,

    /// The flat address for fs-relative accesses, only used in 32-bit mode.
    pub fs_base: u32,
    /// eip, only occasionally set by tracing
    pub eip_context: u32,
}

/// Register spills and reloads: volatile natively (see above), plain on wasm, where LLVM
/// then drops the ones that change nothing (a register stored back as it was loaded).
#[inline(always)]
unsafe fn vol_write(dst: &mut u32, v: u32) {
    #[cfg(target_arch = "wasm32")]
    {
        *dst = v;
    }
    #[cfg(not(target_arch = "wasm32"))]
    unsafe {
        std::ptr::write_volatile(dst, v)
    }
}

#[inline(always)]
unsafe fn vol_read(src: &u32) -> u32 {
    #[cfg(target_arch = "wasm32")]
    return *src;
    #[cfg(not(target_arch = "wasm32"))]
    unsafe {
        std::ptr::read_volatile(src)
    }
}

impl Regs {
    #[inline]
    pub const fn default() -> Regs {
        Regs {
            eax: 0,
            ecx: 0,
            edx: 0,
            ebx: 0,

            esi: 0,
            edi: 0,
            esp: 0,
            ebp: 0,

            cs: 0,
            ds: 0,
            es: 0,
            fs: 0,
            gs: 0,
            ss: 0,

            fs_base: 0, // set when initializing process
            eip_context: 0,
        }
    }

    #[inline]
    pub fn get_ax(&self) -> u16 {
        self.eax as u16
    }
    #[inline]
    pub fn get_cx(&self) -> u16 {
        self.ecx as u16
    }
    #[inline]
    pub fn get_dx(&self) -> u16 {
        self.edx as u16
    }
    #[inline]
    pub fn get_bx(&self) -> u16 {
        self.ebx as u16
    }
    #[inline]
    pub fn get_si(&self) -> u16 {
        self.esi as u16
    }
    #[inline]
    pub fn get_di(&self) -> u16 {
        self.edi as u16
    }
    #[inline]
    pub fn get_sp(&self) -> u16 {
        self.esp as u16
    }
    #[inline]
    pub fn get_bp(&self) -> u16 {
        self.ebp as u16
    }

    #[inline]
    pub fn set_ax(&mut self, val: u16) {
        self.eax = (self.eax & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_cx(&mut self, val: u16) {
        self.ecx = (self.ecx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_dx(&mut self, val: u16) {
        self.edx = (self.edx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_bx(&mut self, val: u16) {
        self.ebx = (self.ebx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_si(&mut self, val: u16) {
        self.esi = (self.esi & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_di(&mut self, val: u16) {
        self.edi = (self.edi & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_sp(&mut self, val: u16) {
        self.esp = (self.esp & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_bp(&mut self, val: u16) {
        self.ebp = (self.ebp & 0xFFFF_0000) | (val as u32);
    }

    #[inline]
    pub fn get_cs(&self) -> u16 {
        self.cs
    }
    #[inline]
    pub fn get_ds(&self) -> u16 {
        self.ds
    }
    #[inline]
    pub fn get_es(&self) -> u16 {
        self.es
    }
    #[inline]
    pub fn get_fs(&self) -> u16 {
        self.fs
    }
    #[inline]
    pub fn get_gs(&self) -> u16 {
        self.gs
    }
    #[inline]
    pub fn get_ss(&self) -> u16 {
        self.ss
    }

    #[inline]
    pub fn set_cs(&mut self, val: u16) {
        self.cs = val;
    }
    #[inline]
    pub fn set_ds(&mut self, val: u16) {
        self.ds = val;
    }
    #[inline]
    pub fn set_es(&mut self, val: u16) {
        self.es = val;
    }
    #[inline]
    pub fn set_fs(&mut self, val: u16) {
        self.fs = val;
    }
    #[inline]
    pub fn set_gs(&mut self, val: u16) {
        self.gs = val;
    }
    #[inline]
    pub fn set_ss(&mut self, val: u16) {
        self.ss = val;
    }

    #[inline]
    pub fn get_al(&self) -> u8 {
        self.eax as u8
    }
    #[inline]
    pub fn get_cl(&self) -> u8 {
        self.ecx as u8
    }
    #[inline]
    pub fn get_dl(&self) -> u8 {
        self.edx as u8
    }
    #[inline]
    pub fn get_bl(&self) -> u8 {
        self.ebx as u8
    }

    #[inline]
    pub fn set_al(&mut self, val: u8) {
        self.eax = (self.eax & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_cl(&mut self, val: u8) {
        self.ecx = (self.ecx & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_dl(&mut self, val: u8) {
        self.edx = (self.edx & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_bl(&mut self, val: u8) {
        self.ebx = (self.ebx & 0xFFFF_FF00) | (val as u32)
    }

    #[inline]
    pub fn get_ah(&self) -> u8 {
        (self.eax >> 8) as u8
    }
    #[inline]
    pub fn get_ch(&self) -> u8 {
        (self.ecx >> 8) as u8
    }
    #[inline]
    pub fn get_dh(&self) -> u8 {
        (self.edx >> 8) as u8
    }
    #[inline]
    pub fn get_bh(&self) -> u8 {
        (self.ebx >> 8) as u8
    }

    #[inline]
    pub fn set_ah(&mut self, val: u8) {
        self.eax = (self.eax & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_ch(&mut self, val: u8) {
        self.ecx = (self.ecx & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_dh(&mut self, val: u8) {
        self.edx = (self.edx & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_bh(&mut self, val: u8) {
        self.ebx = (self.ebx & 0xFFFF_00FF) | ((val as u32) << 8)
    }

    #[inline]
    pub fn get_edx_eax(&self) -> u64 {
        ((self.edx as u64) << 32) | self.eax as u64
    }

    #[inline]
    pub fn set_edx_eax(&mut self, val: u64) {
        self.edx = (val >> 32) as u32;
        self.eax = val as u32;
    }

    /// DX:AX, the 16-bit div/idiv dividend: EAX's and EDX's upper halves take no part (Intel
    /// SDM vol. 2A DIV/IDIV; issue 1737).
    #[inline]
    pub fn get_dx_ax(&self) -> u32 {
        ((self.edx & 0xffff) << 16) | (self.eax & 0xffff)
    }

    #[inline]
    pub fn set_dx_ax(&mut self, val: u32) {
        self.set_dx((val >> 16) as u16);
        self.set_ax(val as u16);
    }

    #[inline]
    pub fn dump(&self) {
        println!(
            "eax={:08x} ecx={:08x} edx={:08x} ebx={:08x}\nesi={:08x} edi={:08x} esp={:08x} ebp={:08x}",
            self.eax, self.ecx, self.edx, self.ebx, self.esi, self.edi, self.esp, self.ebp
        );
    }

    #[inline]
    pub fn dump_segments(&self) {
        println!(
            "cs={:04x} ds={:04x} es={:04x} fs={:04x} gs={:04x} ss={:04x}",
            self.cs, self.ds, self.es, self.fs, self.gs, self.ss
        );
    }
}

/// Moving the general registers between function-mode locals and the CPU state.
///
/// These use one 4-byte access per register on both sides. A plain struct copy lets LLVM use
/// 16-byte vector loads to read back registers the callee just stored one at a time, which
/// defeats store-to-load forwarding and stalls on every call return. Volatile keeps the
/// accesses as written.
impl Regs {
    /// Function entry: a local copy of the whole register file.
    #[inline(always)]
    pub fn entry(src: &Regs) -> Regs {
        let mut r = Regs::entry_segments(src);
        r.reload(src);
        r
    }

    #[inline(always)]
    fn entry_segments(src: &Regs) -> Regs {
        let mut r = Regs::default();
        // Rarely used, so plain loads: the unused ones disappear.
        r.cs = src.cs;
        r.ds = src.ds;
        r.es = src.es;
        r.fs = src.fs;
        r.gs = src.gs;
        r.ss = src.ss;
        r.fs_base = src.fs_base;
        r
    }

    /// Write the general registers back to the CPU state (before a call or exit).
    #[inline(always)]
    pub fn spill(&self, dst: &mut Regs) {
        unsafe {
            vol_write(&mut dst.eax, self.eax);
            vol_write(&mut dst.ecx, self.ecx);
            vol_write(&mut dst.edx, self.edx);
            vol_write(&mut dst.ebx, self.ebx);
            vol_write(&mut dst.esi, self.esi);
            vol_write(&mut dst.edi, self.edi);
            vol_write(&mut dst.esp, self.esp);
            vol_write(&mut dst.ebp, self.ebp);
        }
    }

    /// Read the general registers back from the CPU state (after a call).
    #[inline(always)]
    pub fn reload(&mut self, src: &Regs) {
        unsafe {
            self.eax = vol_read(&src.eax);
            self.ecx = vol_read(&src.ecx);
            self.edx = vol_read(&src.edx);
            self.ebx = vol_read(&src.ebx);
            self.esi = vol_read(&src.esi);
            self.edi = vol_read(&src.edi);
            self.esp = vol_read(&src.esp);
            self.ebp = vol_read(&src.ebp);
        }
    }

    /// `entry` loading only the registers in mask `M` (bits in x86 encoding order: eax ecx edx
    /// ebx esp ebp esi edi); the others stay 0 and the code never reads them (tc regmask.rs).
    #[inline(always)]
    pub fn entry_m<const M: u8>(src: &Regs) -> Regs {
        let mut r = Regs::entry_segments(src);
        r.reload_m::<M>(src);
        r
    }

    /// `spill` of the registers in mask `M` only.
    #[inline(always)]
    pub fn spill_m<const M: u8>(&self, dst: &mut Regs) {
        unsafe {
            if M & 1 != 0 {
                vol_write(&mut dst.eax, self.eax)
            }
            if M & 2 != 0 {
                vol_write(&mut dst.ecx, self.ecx)
            }
            if M & 4 != 0 {
                vol_write(&mut dst.edx, self.edx)
            }
            if M & 8 != 0 {
                vol_write(&mut dst.ebx, self.ebx)
            }
            if M & 16 != 0 {
                vol_write(&mut dst.esp, self.esp)
            }
            if M & 32 != 0 {
                vol_write(&mut dst.ebp, self.ebp)
            }
            if M & 64 != 0 {
                vol_write(&mut dst.esi, self.esi)
            }
            if M & 128 != 0 {
                vol_write(&mut dst.edi, self.edi)
            }
        }
    }

    /// `reload` of the registers in mask `M` only.
    #[inline(always)]
    pub fn reload_m<const M: u8>(&mut self, src: &Regs) {
        unsafe {
            if M & 1 != 0 {
                self.eax = vol_read(&src.eax)
            }
            if M & 2 != 0 {
                self.ecx = vol_read(&src.ecx)
            }
            if M & 4 != 0 {
                self.edx = vol_read(&src.edx)
            }
            if M & 8 != 0 {
                self.ebx = vol_read(&src.ebx)
            }
            if M & 16 != 0 {
                self.esp = vol_read(&src.esp)
            }
            if M & 32 != 0 {
                self.ebp = vol_read(&src.ebp)
            }
            if M & 64 != 0 {
                self.esi = vol_read(&src.esi)
            }
            if M & 128 != 0 {
                self.edi = vol_read(&src.edi)
            }
        }
    }

    /// `spill` for code that trusts the calling convention: only the registers a call may
    /// read or change (eax/ecx/edx and esp); callee-saved ones stay in the caller's locals.
    #[inline(always)]
    pub fn spill_volatile(&self, dst: &mut Regs) {
        unsafe {
            vol_write(&mut dst.eax, self.eax);
            vol_write(&mut dst.ecx, self.ecx);
            vol_write(&mut dst.edx, self.edx);
            vol_write(&mut dst.esp, self.esp);
        }
    }

    /// `reload` counterpart of `spill_volatile`.
    #[inline(always)]
    pub fn reload_volatile(&mut self, src: &Regs) {
        unsafe {
            self.eax = vol_read(&src.eax);
            self.ecx = vol_read(&src.ecx);
            self.edx = vol_read(&src.edx);
            self.esp = vol_read(&src.esp);
        }
    }
}

#[inline(always)]
unsafe fn vol_write64(dst: &mut u64, v: u64) {
    #[cfg(target_arch = "wasm32")]
    {
        *dst = v;
    }
    #[cfg(not(target_arch = "wasm32"))]
    unsafe {
        std::ptr::write_volatile(dst, v)
    }
}

#[inline(always)]
unsafe fn vol_read64(src: &u64) -> u64 {
    #[cfg(target_arch = "wasm32")]
    return *src;
    #[cfg(not(target_arch = "wasm32"))]
    unsafe {
        std::ptr::read_volatile(src)
    }
}

/// 64-bit code's general registers (x86-64), in encoding order, and gs_base. 32-bit code
/// uses `Regs` instead; the two sets are separate (see x64/PLAN.md). They live in
/// `Context::cpu64`, after everything 32-bit code touches, so 32-bit code sees main's layout.
#[derive(Default, Clone)]
pub struct Regs64 {
    pub rax: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rbx: u64,
    pub rsp: u64,
    pub rbp: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    /// The flat address for gs-relative accesses (the TEB).
    pub gs_base: u64,
}

/// The 64-bit counterparts of `entry`/`spill`/`reload`: the 16 general registers of x86-64
/// code (and gs_base, read once at entry like the segments).
impl Regs64 {
    #[inline(always)]
    pub fn entry64(src: &Regs64) -> Regs64 {
        let mut r = Regs64::default();
        r.gs_base = src.gs_base;
        r.reload64(src);
        r
    }

    #[inline(always)]
    pub fn spill64(&self, dst: &mut Regs64) {
        unsafe {
            vol_write64(&mut dst.rax, self.rax);
            vol_write64(&mut dst.rcx, self.rcx);
            vol_write64(&mut dst.rdx, self.rdx);
            vol_write64(&mut dst.rbx, self.rbx);
            vol_write64(&mut dst.rsp, self.rsp);
            vol_write64(&mut dst.rbp, self.rbp);
            vol_write64(&mut dst.rsi, self.rsi);
            vol_write64(&mut dst.rdi, self.rdi);
            vol_write64(&mut dst.r8, self.r8);
            vol_write64(&mut dst.r9, self.r9);
            vol_write64(&mut dst.r10, self.r10);
            vol_write64(&mut dst.r11, self.r11);
            vol_write64(&mut dst.r12, self.r12);
            vol_write64(&mut dst.r13, self.r13);
            vol_write64(&mut dst.r14, self.r14);
            vol_write64(&mut dst.r15, self.r15);
        }
    }

    #[inline(always)]
    pub fn reload64(&mut self, src: &Regs64) {
        unsafe {
            self.rax = vol_read64(&src.rax);
            self.rcx = vol_read64(&src.rcx);
            self.rdx = vol_read64(&src.rdx);
            self.rbx = vol_read64(&src.rbx);
            self.rsp = vol_read64(&src.rsp);
            self.rbp = vol_read64(&src.rbp);
            self.rsi = vol_read64(&src.rsi);
            self.rdi = vol_read64(&src.rdi);
            self.r8 = vol_read64(&src.r8);
            self.r9 = vol_read64(&src.r9);
            self.r10 = vol_read64(&src.r10);
            self.r11 = vol_read64(&src.r11);
            self.r12 = vol_read64(&src.r12);
            self.r13 = vol_read64(&src.r13);
            self.r14 = vol_read64(&src.r14);
            self.r15 = vol_read64(&src.r15);
        }
    }

    #[inline]
    pub fn dump64(&self) {
        println!(
            "rax={:016x} rcx={:016x} rdx={:016x} rbx={:016x}\nrsp={:016x} rbp={:016x} rsi={:016x} rdi={:016x}\nr8={:016x} r9={:016x} r10={:016x} r11={:016x}\nr12={:016x} r13={:016x} r14={:016x} r15={:016x}",
            self.rax,
            self.rcx,
            self.rdx,
            self.rbx,
            self.rsp,
            self.rbp,
            self.rsi,
            self.rdi,
            self.r8,
            self.r9,
            self.r10,
            self.r11,
            self.r12,
            self.r13,
            self.r14,
            self.r15
        );
    }
}

#[cfg(test)]
mod tests {
    use super::Regs;

    /// `mov ax, m16; mov al, m8` with eax known zero above ax (`xor eax, eax` first, as in
    /// StarCraft's 0x41ba20): LLVM 21's X86FixupBWInsts pass rewrote the byte load into al as
    /// `movzx eax, byte ptr [..]`, losing ah, unless .cargo/config.toml turns it off
    /// (-fixup-byte-word-insts=false). The pattern needs optimization: run with --release.
    #[test]
    fn byte_load_into_al_keeps_ah() {
        #[inline(never)]
        fn f(r: &mut Regs, mem: &[u8]) {
            r.eax = 0;
            let p = mem.as_ptr();
            // SAFETY: both reads are within `mem` (its index 0x107 at most).
            r.set_ax(unsafe { std::ptr::read_unaligned(p as *const u16) });
            r.set_al(unsafe { std::ptr::read_unaligned(p.add(r.eax as usize + 2)) });
        }
        let mut mem = vec![0u8; 0x200];
        mem[0] = 5;
        mem[1] = 1;
        mem[0x107] = 9;
        let mut r = Regs::default();
        r.eax = 7;
        f(&mut r, std::hint::black_box(&mem));
        assert_eq!(r.eax, 0x109);
    }
}
