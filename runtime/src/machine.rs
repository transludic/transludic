use std::cell::RefCell;

use crate::{Cont, ContFn, Flags, FuncFn, Memory, Regs, SegOfs, fpu::FPU, mmx::MMX, segofs};

#[derive(Default, Clone)]
pub struct CPU {
    pub regs: Regs,
    pub flags: Flags,
    pub fpu: FPU,
    pub mmx: MMX,
    pub real_mode: bool,
    /// Running 64-bit (x86-64) code: registers are rax..r15, stack slots 8 bytes, builtins
    /// take the Win64 convention.
    pub long_mode: bool,
    /// SSE registers xmm0-15 (64-bit code; see sse.rs).
    pub xmm: [u128; 16],
}

impl CPU {
    pub fn dump(&self) {
        if self.long_mode {
            self.regs.dump64();
            return;
        }
        self.regs.dump();
        if self.real_mode {
            self.regs.dump_segments();
        }
        // self.flags.dump();
        // self.fpu.dump();
        // self.mmx.dump();
    }
}

/// Cache of recently taken indirect jumps.
/// Often when these are hot it's because they're in some sort of loop, so
/// even a simple cache is effective.  One program I tested in retrowin32
/// had cache hits on 99.7% of lookups.
pub struct BlockCache {
    /// Simple hash table based on low bits of address.
    slots: [Option<(u32, Cont)>; BlockCache::SIZE],
}

impl BlockCache {
    const SIZE: usize = 64;

    fn slot(addr: u32) -> usize {
        addr as usize & (Self::SIZE - 1)
    }

    fn get(&self, addr: u32) -> Option<Cont> {
        match self.slots[Self::slot(addr)] {
            Some((cached, cont)) if cached == addr => Some(cont),
            _ => None,
        }
    }

    fn insert(&mut self, addr: u32, cont: Cont) {
        self.slots[Self::slot(addr)] = Some((addr, cont));
    }
}

impl Default for BlockCache {
    fn default() -> Self {
        BlockCache {
            slots: std::array::from_fn(|_| Default::default()),
        }
    }
}

pub struct Context {
    pub cpu: CPU,
    pub thread_handle: u32,
    pub thread_id: u32,
    // TODO: we currently use a single leaked static memory to allow it to be shared between threads.
    pub memory: Memory<'static>,
    pub blocks: &'static [(u32, ContFn)],
    /// Function mode: block address -> containing translated function (see EXEData::funcs).
    pub funcs: &'static [(u32, FuncFn)],
    pub cache: RefCell<BlockCache>,
    /// Small direct-mapped cache for `dispatch`.
    pub func_cache: [(u32, Option<Target>); FUNC_CACHE],
    pub recent: [ContFn; 4],
    /// The pc of the Cont the trampoline is about to run (see `Cont`).
    pub cont_pc: u32,
    /// Set by a builtin that transfers control somewhere other than its return address
    /// (exception dispatch, longjmp); translated code checks it after every builtin call.
    pub redirect: u32,
    /// Set while a non-local transfer (a return to an unexpected address, or a builtin
    /// redirect) propagates up through translated frames, so that only the innermost frame
    /// writes its registers back (see tc --abi-trust). Cleared by the trampoline.
    pub unwinding: bool,
    /// Translated calls currently nested as host calls. A call made at `interrupt::max_depth()`
    /// returns its target to the trampoline instead (see tc's call codegen), unwinding the host
    /// stack: every frame's state is in ctx and guest memory, and the trampoline resumes callers
    /// at their return addresses. This bounds host stack use in deep guest recursion (a browser
    /// worker has about half a megabyte of stack), and serves interrupts (see interrupt.rs).
    pub depth: u32,
}

/// Entries in the direct-mapped cache of function entry points (Context::dispatch). A miss is
/// a binary search over every function, and a game's indirect-call working set is in the
/// thousands.
pub const FUNC_CACHE: usize = 4096;

/// A cached dispatch target: a translated function, or a builtin reached through a pointer
/// (e.g. GL entry points a driver got from GetProcAddress, called for every vertex).
#[derive(Clone, Copy)]
pub enum Target {
    Func(FuncFn),
    Builtin(ContFn),
}

/// Cache slot of an address. Function entries are mostly 16-byte aligned, but builtins are
/// numbered consecutively and return addresses fall anywhere: mix all the bits (Fibonacci
/// hashing), or neighbours share a slot and evict each other on every call.
#[inline(always)]
fn func_slot(addr: u32) -> usize {
    (addr.wrapping_mul(0x9E37_79B1) >> (32 - FUNC_CACHE.trailing_zeros())) as usize
}

impl Context {
    /// Given an address (jump target), look up the Cont registered for it.
    pub fn indirect16(&self, addr: SegOfs) -> Cont {
        self.indirect(addr.abs(), || format!("{addr}"))
    }

    /// Given an address (jump target), look up the Cont registered for it.
    pub fn indirect32(&self, addr: u32) -> Cont {
        self.indirect(addr, || format!("{addr:x}"))
    }

    /// Given an address (jump target), look up the Cont registered for it.
    fn indirect(&self, addr: u32, addr_str: impl FnOnce() -> String) -> Cont {
        if addr == 0 {
            self.dump();
            panic!("jmp to null ptr");
        }
        let mut cache = self.cache.borrow_mut();
        if let Some(cont) = cache.get(addr) {
            return cont;
        }
        // TODO: this would be faster as a perfect hash if we really cared.
        let cont = if let Ok(index) = self.blocks.binary_search_by_key(&addr, |(addr, _)| *addr) {
            Cont(self.blocks[index].1, 0)
        } else if self
            .funcs
            .binary_search_by_key(&addr, |(addr, _)| *addr)
            .is_ok()
            || self.copied_code(addr).is_some()
        {
            Cont(Context::enter_func, addr)
        } else {
            self.dump();
            crate::log_missing_addr(addr);
            panic!(
                "jmp to unknown addr {}; \
                re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)",
                addr_str()
            );
        };
        cache.insert(addr, cont);
        cont
    }

    /// Function mode: find the translated function containing block `addr`.
    #[inline]
    pub fn lookup_func(&mut self, addr: u32) -> Option<FuncFn> {
        let slot = func_slot(addr);
        if let (a, Some(Target::Func(f))) = self.func_cache[slot] {
            if a == addr {
                return Some(f);
            }
        }
        let index = self
            .funcs
            .binary_search_by_key(&addr, |(addr, _)| *addr)
            .ok()?;
        let f = self.funcs[index].1;
        self.func_cache[slot] = (addr, Some(Target::Func(f)));
        Some(f)
    }

    /// Function mode: transfer control to `pc` as `jmp` would, with the return address the
    /// guest expects already on the stack. Returns where execution continues once that code
    /// returns. Also used for indirect calls, after pushing the return address.
    #[inline(always)]
    pub fn dispatch(&mut self, pc: u32) -> u32 {
        // Fast path, inlined at every call site: a hit in the direct-mapped cache.
        let slot = func_slot(pc);
        match self.func_cache[slot] {
            (cached, Some(Target::Func(f))) if cached == pc => f(self, pc),
            (cached, Some(Target::Builtin(b))) if cached == pc => self.run_builtin(b),
            _ => self.dispatch_slow(pc),
        }
    }

    #[cold]
    #[inline(never)]
    fn dispatch_slow(&mut self, pc: u32) -> u32 {
        if let Some(f) = self.lookup_func(pc) {
            return f(self, pc);
        }
        if let Ok(index) = self.blocks.binary_search_by_key(&pc, |(addr, _)| *addr) {
            let b = self.blocks[index].1;
            self.func_cache[func_slot(pc)] = (pc, Some(Target::Builtin(b)));
            return self.run_builtin(b);
        }
        // Not cached: the cache would call the function with the copy's address.
        if let Some(src) = self.copied_code(pc) {
            if let Some(f) = self.lookup_func(src) {
                return f(self, src);
            }
        }
        self.dump();
        crate::log_missing_addr(pc);
        panic!(
            "jmp to unknown addr {pc:x}; \
            re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)"
        );
    }

    /// A builtin (stdcall ContFn) reached by dispatch. It pops a return address and its
    /// arguments; run it against a marker return address and hand back the real one.
    #[inline(never)]
    fn run_builtin(&mut self, b: ContFn) -> u32 {
        if self.cpu.long_mode {
            let ret = self.pop64() as u32;
            self.call_builtin64(ret, b);
            if self.redirect != 0 {
                self.unwinding = true;
                return std::mem::take(&mut self.redirect);
            }
            return ret;
        }
        let ret = self.pop32();
        self.call_builtin(ret, b);
        if self.redirect != 0 {
            self.unwinding = true;
            return std::mem::take(&mut self.redirect);
        }
        ret
    }

    /// Fresh per-thread state for the function-mode fields.
    pub fn new_func_cache() -> [(u32, Option<Target>); FUNC_CACHE] {
        [(0, None); FUNC_CACHE]
    }

    pub fn proc_addr(&mut self, func: ContFn) -> u32 {
        self.blocks
            .iter()
            .find(|&(_, f)| std::ptr::fn_addr_eq(*f, func))
            .unwrap()
            .0
    }
}

impl Context {
    pub fn dump_stack32(&self) {
        let esp = self.cpu.regs.esp;
        println!("stack:");
        for i in 0..8 {
            let addr = esp + i * 4;
            if addr + 4 > self.memory.bytes.len() as u32 {
                break;
            }
            println!("{addr:08x} {:08x}", self.memory.read::<u32>(addr));
        }
    }

    pub fn dump_memory16(&self, seg: u16, ofs: u16, count: u16) {
        for i in 0..count {
            let Some(ofs) = ofs.checked_add(i * 2) else {
                break;
            };
            let addr = segofs(seg, ofs);
            if addr + 2 > self.memory.bytes.len() as u32 {
                break;
            }
            println!("{seg:04x}:{ofs:04x} {:04x}", self.memory.read::<u16>(addr));
        }
    }

    pub fn dump_stack16(&self) {
        let seg = self.cpu.regs.get_ss();
        let sp = self.cpu.regs.get_sp();
        println!("stack:");
        self.dump_memory16(seg, sp, 8);
    }

    pub fn dump(&self) {
        self.cpu.dump();
        if self.cpu.real_mode {
            self.dump_stack16();
        } else {
            self.dump_stack32();
        }
    }

    pub fn dump_dosbox(&self, ip: u16) {
        // 0813:0000FF30  xchg si,ax
        // EAX:0000000C EBX:00000001 ECX:00000005 EDX:00000D0B
        // ESI:0000F060 EDI:0000011F EBP:00000100 ESP:0000FFF4
        // DS:0813 ES:0813 FS:0000 GS:0000 SS:0813 CF:1 ZF:0 SF:0 OF:0 IF:1
        println!("{cs:04X}:{ip:08X}", cs = self.cpu.regs.cs);
        println!(
            "EAX:{:08X} EBX:{:08X} ECX:{:08X} EDX:{:08X}",
            self.cpu.regs.eax, self.cpu.regs.ebx, self.cpu.regs.ecx, self.cpu.regs.edx
        );
        println!(
            "ESI:{:08X} EDI:{:08X} EBP:{:08X} ESP:{:08X}",
            self.cpu.regs.esi, self.cpu.regs.edi, self.cpu.regs.ebp, self.cpu.regs.esp
        );
        println!(
            "DS:{:04X} ES:{:04X} FS:{:04X} GS:{:04X} SS:{:04X}",
            self.cpu.regs.ds,
            self.cpu.regs.es,
            self.cpu.regs.fs,
            self.cpu.regs.gs,
            self.cpu.regs.ss
        );
    }

    pub fn dump_memory(&self, addr: u32) {
        let len = 256;
        let stride = 16u32;
        let mut addr = addr;
        for _ in 0..(len / stride) {
            let mem = &self.memory[addr..];
            let mem = &mem[..(stride as usize).min(mem.len())];
            print!("{addr:x}");
            for (i, b) in mem.iter().enumerate() {
                print!(" {b:02x}");
                if i == 8 {
                    print!(" ");
                }
            }
            println!();
            addr += stride;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_ctx(ctx: &Context) {
    ctx.dump();
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_mem32(ctx: &Context, ofs: u32) {
    ctx.dump_memory(ofs);
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_mem16(ctx: &Context, seg: u16, ofs: u16) {
    ctx.dump_memory(SegOfs::new(seg, ofs).abs());
}
