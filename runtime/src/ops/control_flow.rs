use crate::{Cont, ContFn, Context, Flags, RETURN_FROM_X86_ADDR32};

/// A hook on every 32-bit builtin call (`call_builtin`, which direct calls, call_builtin_at and
/// dispatch to a builtin all reach): called with the call's `from` and builtin before the builtin
/// runs (nothing pushed yet). Returning true means the hook did the call itself, or stood in for
/// it: the stack and registers are as the builtin would leave them.
pub type BuiltinHook = fn(&mut Context, u32, ContFn) -> bool;

static BUILTIN_HOOK: std::sync::atomic::AtomicPtr<()> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Set (or with None clear) the builtin hook. One relaxed load per builtin call while unset.
pub fn set_builtin_hook(hook: Option<BuiltinHook>) {
    let p = hook.map_or(std::ptr::null_mut(), |h| h as *mut ());
    BUILTIN_HOOK.store(p, std::sync::atomic::Ordering::Relaxed);
}

impl Context {
    pub fn call32(&mut self, ret: u32, addr: Cont) -> Cont {
        self.push32(ret);
        addr
    }

    pub fn call16(&mut self, ret: u16, addr: Cont) -> Cont {
        self.push16(ret);
        addr
    }

    pub fn callf16(&mut self, ret: u16, seg: u16, addr: Cont) -> Cont {
        let ss = self.cpu.regs.ss;
        let cs = self.cpu.regs.cs;
        let sp1 = self.cpu.regs.get_sp().wrapping_sub(2);
        let sp2 = sp1.wrapping_sub(2);
        self.write_seg16(ss, sp1, cs);
        self.write_seg16(ss, sp2, ret);
        self.cpu.regs.set_sp(sp2);
        self.cpu.regs.cs = seg;
        addr
    }

    /// Call a ContFn (builtin implementation) synchronously, without returning a continuation.
    /// Call the builtin at a program-wide builtin address (tc --layout module crates call
    /// builtins this way, so they don't depend on winapi).
    pub fn call_builtin_at(&mut self, from: u32, addr: u32) {
        let Some(func) = self.find_block(addr) else {
            panic!("no builtin at {addr:#x} (called from {from:#x})");
        };
        self.call_builtin(from, func);
    }

    pub fn call_builtin(&mut self, from: u32, func: ContFn) {
        // Whatever it wrote, once it returns (code_epoch).
        let _epoch = crate::code_epoch::BumpOnDrop(crate::code_epoch::Site::Builtin);
        // A replay corpus's capture or replay (winapi replay.rs) records or stubs the call.
        let hook = BUILTIN_HOOK.load(std::sync::atomic::Ordering::Relaxed);
        if !hook.is_null() {
            // Safety: only set_builtin_hook stores here, from a BuiltinHook.
            let hook: BuiltinHook = unsafe { std::mem::transmute(hook) };
            if hook(self, from, func) {
                return;
            }
        }
        // Because ContFn is stdcall it expects to pop a return address off the stack.
        // Ensure it is valid, though we ignore it.
        self.push32(RETURN_FROM_X86_ADDR32);
        self.cpu.regs.eip_context = from;
        func(self); // pops the above return address
    }

    /// `call_builtin` for 64-bit code: the builtin's Win64 wrapper pops an 8-byte return
    /// address and takes its arguments from registers and the stack above it.
    #[cfg(feature = "x64")]
    pub fn call_builtin64(&mut self, from: u32, func: ContFn) {
        let _epoch = crate::code_epoch::BumpOnDrop(crate::code_epoch::Site::Builtin);
        self.push64(RETURN_FROM_X86_ADDR32 as u64);
        self.cpu.regs.eip_context = from;
        // Builtins keep scratch data below esp (32-bit code's stack pointer), which nothing else
        // sets in 64-bit code: without this it is the stack's top, inside the program's frames.
        let esp = std::mem::replace(&mut self.cpu.regs.esp, self.cpu64.regs.rsp as u32);
        func(self); // pops the above return address
        self.cpu.regs.esp = esp;
    }

    /// `call_builtin_at` for 64-bit code.
    #[cfg(feature = "x64")]
    pub fn call_builtin_at64(&mut self, from: u32, addr: u32) {
        let Some(func) = self.blocks.find(addr) else {
            panic!("no builtin at {addr:#x} (called from {from:#x})");
        };
        self.call_builtin64(from, func);
    }

    pub fn je(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::ZF) {
            return x;
        }
        from
    }

    pub fn jne(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::ZF) {
            return x;
        }
        from
    }

    pub fn jb(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::CF) {
            return x;
        }
        from
    }

    pub fn jp(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::PF) {
            return x;
        }
        from
    }

    pub fn jnp(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::PF) {
            return x;
        }
        from
    }

    pub fn jo(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::OF) {
            return x;
        }
        from
    }

    pub fn jno(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::OF) {
            return x;
        }
        from
    }

    pub fn js(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::SF) {
            return x;
        }
        from
    }

    pub fn jns(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::SF) {
            return x;
        }
        from
    }

    pub fn ja(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::CF) && !self.cpu.flags.contains(Flags::ZF) {
            return x;
        }
        from
    }

    pub fn jae(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::CF) {
            return x;
        }
        from
    }

    pub fn jl(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::SF) != self.cpu.flags.contains(Flags::OF) {
            return x;
        }
        from
    }

    pub fn jge(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::SF) == self.cpu.flags.contains(Flags::OF) {
            return x;
        }
        from
    }

    pub fn jcxz(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.regs.get_cx() == 0 {
            return x;
        }
        from
    }

    pub fn jecxz(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.regs.ecx == 0 {
            return x;
        }
        from
    }

    pub fn jg(&mut self, from: Cont, x: Cont) -> Cont {
        if !self.cpu.flags.contains(Flags::ZF)
            && self.cpu.flags.contains(Flags::SF) == self.cpu.flags.contains(Flags::OF)
        {
            return x;
        }
        from
    }

    pub fn jle(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::ZF)
            || self.cpu.flags.contains(Flags::SF) != self.cpu.flags.contains(Flags::OF)
        {
            return x;
        }
        from
    }

    pub fn jbe(&mut self, from: Cont, x: Cont) -> Cont {
        if self.cpu.flags.contains(Flags::CF) || self.cpu.flags.contains(Flags::ZF) {
            return x;
        }
        from
    }

    pub fn ret32(&mut self, n: u16) -> Cont {
        let esp = self.cpu.regs.esp;
        let ret = self.memory.read_low::<u32>(esp);
        self.cpu.regs.esp = esp.wrapping_add(4).wrapping_add(n as u32);
        self.indirect32(ret)
    }

    pub fn ret16(&mut self, n: u16) -> Cont {
        let sp = self.cpu.regs.get_sp();
        let ret = self.read_seg16(self.cpu.regs.ss, sp);
        self.cpu.regs.set_sp(sp.wrapping_add(2).wrapping_add(n));
        self.indirect16((self.cpu.regs.cs, ret).into())
    }

    pub fn iret16(&mut self) -> Cont {
        let ss = self.cpu.regs.ss;
        let sp = self.cpu.regs.get_sp();
        let ip = self.read_seg16(ss, sp);
        let cs = self.read_seg16(ss, sp.wrapping_add(2));
        let flags = self.read_seg16(ss, sp.wrapping_add(4));
        self.cpu.regs.set_sp(sp.wrapping_add(6));
        self.cpu.regs.set_cs(cs);
        // IRET restores IF with the rest of the flags (Intel SDM IRET); a real-mode DOS
        // program's IF is crate::dos's, which hardware interrupt delivery reads (issue 497).
        crate::dos::set_if(flags & 0x200 != 0);
        self.cpu.flags = Flags::from_bits_retain(flags as u32);
        self.indirect16((cs, ip).into())
    }

    pub fn retf16(&mut self, n: u16) -> Cont {
        let ss = self.cpu.regs.ss;
        let sp = self.cpu.regs.get_sp();
        let ip = self.read_seg16(ss, sp);
        let cs = self.read_seg16(ss, sp.wrapping_add(2));
        self.cpu.regs.set_sp(sp.wrapping_add(4).wrapping_add(n));
        self.jmpf16(cs, ip)
    }

    pub fn jmpf16(&mut self, seg: u16, ofs: u16) -> Cont {
        self.cpu.regs.set_cs(seg);
        self.indirect16((seg, ofs).into())
    }

    pub fn loop16(&mut self, from: Cont, x: Cont) -> Cont {
        let cx = self.cpu.regs.get_cx().wrapping_sub(1);
        self.cpu.regs.set_cx(cx);
        if cx != 0 { x } else { from }
    }

    pub fn loop32(&mut self, from: Cont, x: Cont) -> Cont {
        self.cpu.regs.ecx = self.cpu.regs.ecx.wrapping_sub(1);
        if self.cpu.regs.ecx != 0 { x } else { from }
    }

    pub fn loope16(&mut self, from: Cont, x: Cont) -> Cont {
        let cx = self.cpu.regs.get_cx().wrapping_sub(1);
        self.cpu.regs.set_cx(cx);
        if cx != 0 && self.cpu.flags.contains(Flags::ZF) {
            x
        } else {
            from
        }
    }

    pub fn loope32(&mut self, from: Cont, x: Cont) -> Cont {
        self.cpu.regs.ecx = self.cpu.regs.ecx.wrapping_sub(1);
        if self.cpu.regs.ecx != 0 && self.cpu.flags.contains(Flags::ZF) {
            x
        } else {
            from
        }
    }

    pub fn loopne16(&mut self, from: Cont, x: Cont) -> Cont {
        let cx = self.cpu.regs.get_cx().wrapping_sub(1);
        self.cpu.regs.set_cx(cx);
        if cx != 0 && !self.cpu.flags.contains(Flags::ZF) {
            x
        } else {
            from
        }
    }

    pub fn loopne32(&mut self, from: Cont, x: Cont) -> Cont {
        self.cpu.regs.ecx = self.cpu.regs.ecx.wrapping_sub(1);
        if self.cpu.regs.ecx != 0 && !self.cpu.flags.contains(Flags::ZF) {
            x
        } else {
            from
        }
    }
}
