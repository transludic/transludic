//! DPMI (int 31h), as DOS/4GW provides it: memory blocks, conventional memory, descriptors,
//! interrupt vectors and real-mode interrupt simulation.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use runtime::Context;

use super::{SEL_CODE, SEL_DATA, SEL_ENV, SEL_PSP, bios, int21, set_cf, state, todo_once};

/// Default descriptor access bytes (present, ring 3, S=1): writable data (0xF2) and readable
/// non-conforming code (0xFA), plus high flags nibble (4 KB granularity, 32-bit: 0xC0) and
/// 20-bit raw limit (FFFFFh: 4 GB with G=1).
const ACCESS_DATA: u8 = 0xf2;
const ACCESS_CODE: u8 = 0xfa;
const FLAGS_HIGH: u8 = 0xc0;
const LIMIT_RAW_MAX: u32 = 0x000f_ffff;

/// What lsl, lar, verr and verw answer for `sel` (runtime::dos::descriptor): the descriptor
/// int 31h 000Bh gives, by the Intel SDM's definitions (vol. 2A LAR, LSL): the limit in bytes,
/// with page granularity the raw limit << 12 | FFFh; the rights, the second dword & 00F0FF00h
/// (the limit's bits, 16 to 19, are undefined there: 0 here).
pub fn descriptor(sel: u16) -> Option<runtime::dos::Descriptor> {
    let (access, flags, limit_raw) = state().selectors.desc(sel)?;
    let limit = if flags & 0x80 != 0 {
        (limit_raw << 12) | 0xfff
    } else {
        limit_raw
    };
    Some(runtime::dos::Descriptor {
        limit,
        rights: (flags as u32 & 0xf0) << 16 | (access as u32) << 8,
    })
}

/// LDT selectors handed out by DPMI (0000h, 0002h, 000Ah, 0100h) and int 21h 48h, from 0x200 up
/// to the runtime's 8192 descriptors; freed ones are reused. DOS/4GW's fixed selectors (PSP,
/// environment, flat code and data, ISR stack, BIOS data) are never handed out or freed.
pub struct Selectors {
    /// Descriptors in use, by index (selector >> 3).
    used: Vec<bool>,
    /// Table indicator (TI, bit 2 of selector): true for LDT, false for GDT (SEL_BIOS_DATA).
    ti: Vec<bool>,
    /// Access-rights byte (byte 5 of each descriptor), by index.
    access: Vec<u8>,
    /// High flags nibble (byte 6 & 0xF0: G, D/B, L, AVL), by index.
    flags: Vec<u8>,
    /// 20-bit raw segment limit (bits 19..0 across bytes 0..1 and byte 6 low nibble), by index.
    limit_raw: Vec<u32>,
    /// 0002h's selectors by real-mode segment: the same segment always gets the same one, and
    /// they are never freed (as the DPMI spec says).
    by_segment: std::collections::HashMap<u16, u16>,
}

impl Selectors {
    const COUNT: usize = 8192;
    const FIRST: usize = 0x200 >> 3;
    const FIXED: [u16; 6] = [
        SEL_PSP,
        SEL_ENV,
        SEL_CODE,
        SEL_DATA,
        super::SEL_ISR_STACK,
        super::SEL_BIOS_DATA,
    ];

    pub fn new() -> Self {
        let mut used = vec![false; Self::COUNT];
        let mut ti = vec![true; Self::COUNT];
        let mut access = vec![ACCESS_DATA; Self::COUNT];
        let flags = vec![FLAGS_HIGH; Self::COUNT];
        let limit_raw = vec![LIMIT_RAW_MAX; Self::COUNT];
        for sel in Self::FIXED {
            let i = (sel >> 3) as usize;
            if let Some(u) = used.get_mut(i) {
                *u = true;
            }
            if let Some(t) = ti.get_mut(i) {
                *t = sel & 4 != 0;
            }
        }
        if let Some(a) = access.get_mut((SEL_CODE >> 3) as usize) {
            *a = ACCESS_CODE;
        }
        Selectors {
            used,
            ti,
            access,
            flags,
            limit_raw,
            by_segment: Default::default(),
        }
    }

    fn sel(index: usize) -> u16 {
        (index as u16) << 3 | 7 // LDT, ring 3
    }

    /// Table slot for `sel`, matching both index and GDT/LDT (TI, bit 2), rejecting null (0..3).
    fn slot(&self, sel: u16) -> Option<usize> {
        if sel & 0xfffc == 0 {
            return None;
        }
        let i = (sel >> 3) as usize;
        if self.used.get(i).copied() == Some(true) && self.ti.get(i).copied() == Some(sel & 4 != 0)
        {
            Some(i)
        } else {
            None
        }
    }

    /// Whether `sel` has a descriptor: a fixed one, or one handed out.
    pub fn has(&self, sel: u16) -> bool {
        self.slot(sel).is_some()
    }

    /// `(access, flags_high, limit_raw)` of `sel` if allocated.
    pub fn desc(&self, sel: u16) -> Option<(u8, u8, u32)> {
        let i = self.slot(sel)?;
        Some((
            *self.access.get(i)?,
            *self.flags.get(i)?,
            *self.limit_raw.get(i)?,
        ))
    }

    /// Update the access byte and high flags nibble of an allocated selector (DPMI 0009h),
    /// keeping its 20-bit raw limit.
    pub fn set_rights(&mut self, sel: u16, access: u8, flags: u8) {
        let Some(i) = self.slot(sel) else {
            return;
        };
        if let Some(a) = self.access.get_mut(i) {
            *a = access;
        }
        if let Some(f) = self.flags.get_mut(i) {
            *f = flags & 0xf0;
        }
    }

    /// Update the 20-bit raw limit and granularity bit (G, bit 7 of byte 6) of an allocated
    /// selector (DPMI 0008h): limits above 1 MB use 4 KB page granularity, others byte
    /// granularity.
    pub fn set_limit(&mut self, sel: u16, limit: u32) {
        let Some(i) = self.slot(sel) else {
            return;
        };
        let (raw, gran) = if limit > LIMIT_RAW_MAX {
            (limit >> 12, 0x80u8)
        } else {
            (limit, 0u8)
        };
        if let Some(l) = self.limit_raw.get_mut(i) {
            *l = raw;
        }
        if let Some(f) = self.flags.get_mut(i) {
            *f = (*f & 0x70) | gran;
        }
    }

    /// Replace access byte, high flags nibble, and 20-bit raw limit of an allocated selector
    /// (DPMI 000Ch, 000Ah).
    pub fn set_desc(&mut self, sel: u16, access: u8, flags: u8, limit_raw: u32) {
        let Some(i) = self.slot(sel) else {
            return;
        };
        if let Some(a) = self.access.get_mut(i) {
            *a = access;
        }
        if let Some(f) = self.flags.get_mut(i) {
            *f = flags & 0xf0;
        }
        if let Some(l) = self.limit_raw.get_mut(i) {
            *l = limit_raw & LIMIT_RAW_MAX;
        }
    }

    /// `n` consecutive selectors (the lowest free run): the first, or None if none are left.
    pub fn alloc(&mut self, n: u16) -> Option<u16> {
        let n = n.max(1) as usize;
        let mut run = 0usize;
        for i in Self::FIRST..Self::COUNT {
            if self.used.get(i).copied().unwrap_or(true) {
                run = 0;
                continue;
            }
            run = run.saturating_add(1);
            if run == n {
                let first = i.saturating_add(1).saturating_sub(n);
                if let Some(s) = self.used.get_mut(first..=i) {
                    s.fill(true);
                }
                if let Some(s) = self.ti.get_mut(first..=i) {
                    s.fill(true);
                }
                if let Some(s) = self.access.get_mut(first..=i) {
                    s.fill(ACCESS_DATA);
                }
                if let Some(s) = self.flags.get_mut(first..=i) {
                    s.fill(FLAGS_HIGH);
                }
                if let Some(s) = self.limit_raw.get_mut(first..=i) {
                    s.fill(LIMIT_RAW_MAX);
                }
                return Some(Self::sel(first));
            }
        }
        None
    }

    /// Free a selector: false if it isn't one we handed out. 0002h's stay (true).
    pub fn free(&mut self, sel: u16) -> bool {
        let Some(i) = self.slot(sel) else {
            return false;
        };
        if i < Self::FIRST {
            return false;
        }
        if !self.by_segment.values().any(|&s| s >> 3 == sel >> 3)
            && let Some(u) = self.used.get_mut(i)
        {
            *u = false;
        }
        true
    }

    /// 0002h: the selector for real-mode segment `seg` (and whether it is new).
    pub fn for_segment(&mut self, seg: u16) -> Option<(u16, bool)> {
        if let Some(&sel) = self.by_segment.get(&seg) {
            return Some((sel, false));
        }
        let sel = self.alloc(1)?;
        self.by_segment.insert(seg, sel);
        Some((sel, true))
    }
}

/// A first-fit allocator over an address range, in units of `align` bytes.
pub struct Arena {
    /// Where blocks may start: `base`, or above the program's break once that grew into the
    /// range (`set_floor`).
    start: u32,
    /// The range's own start.
    base: u32,
    end: u32,
    align: u32,
    /// Free bytes kept before each block.
    guard: u32,
    /// Allocated blocks (address, size, guard included), sorted by address.
    used: Vec<(u32, u32)>,
}

impl Arena {
    pub fn new(start: u32, end: u32, align: u32, guard: u32) -> Self {
        Arena {
            start,
            base: start,
            end,
            align,
            guard,
            used: Vec::new(),
        }
    }

    /// A block's size in the arena for `size` bytes: rounded up to the alignment, plus the
    /// guard. None if that doesn't fit in 32 bits.
    fn block_size(&self, size: u32) -> Option<u32> {
        size.max(1)
            .checked_next_multiple_of(self.align)?
            .checked_add(self.guard)
    }

    /// The gaps between blocks: (address, size).
    fn gaps(&self) -> Vec<(u32, u32)> {
        let mut gaps = Vec::new();
        let mut at = self.start;
        for &(a, s) in &self.used {
            if a > at {
                gaps.push((at, a - at));
            }
            at = a + s;
        }
        if self.end > at {
            gaps.push((at, self.end - at));
        }
        gaps
    }

    pub fn alloc(&mut self, size: u32) -> Option<u32> {
        let size = self.block_size(size)?;
        let (addr, _) = self.gaps().into_iter().find(|&(_, s)| s >= size)?;
        let i = self.used.partition_point(|&(a, _)| a < addr);
        self.used.insert(i, (addr, size));
        Some(addr + self.guard)
    }

    pub fn free(&mut self, addr: u32) -> bool {
        let addr = addr.wrapping_sub(self.guard);
        match self.used.iter().position(|&(a, _)| a == addr) {
            Some(i) => {
                self.used.remove(i);
                true
            }
            None => false,
        }
    }

    /// Remove every live block in this arena from the interpreter's plausible code ranges.
    #[cfg(test)]
    pub(crate) fn clear_code_ranges(&self) {
        for &(addr, size) in &self.used {
            let start = addr + self.guard;
            let end = addr.saturating_add(size);
            runtime::interp_api::remove_code_range(start, end);
        }
    }

    pub fn size_of(&self, addr: u32) -> Option<u32> {
        let addr = addr.wrapping_sub(self.guard);
        self.used
            .iter()
            .find(|&&(a, _)| a == addr)
            .map(|&(_, s)| s - self.guard)
    }

    /// The largest size the block at `addr` can have without moving (bytes), if it is a block.
    pub fn max_in_place(&self, addr: u32) -> Option<u32> {
        let addr = addr.wrapping_sub(self.guard);
        let i = self.used.iter().position(|&(a, _)| a == addr)?;
        let limit = self.used.get(i + 1).map_or(self.end, |&(a, _)| a);
        Some((limit - addr - self.guard) / self.align * self.align)
    }

    /// Resize the block at `addr` without moving it; false (and nothing changed) if it isn't a
    /// block or the space after it is too small.
    pub fn resize_in_place(&mut self, addr: u32, size: u32) -> bool {
        let addr = addr.wrapping_sub(self.guard);
        let Some(size) = self.block_size(size) else {
            return false;
        };
        let Some(i) = self.used.iter().position(|&(a, _)| a == addr) else {
            return false;
        };
        let limit = self.used.get(i + 1).map_or(self.end, |&(a, _)| a);
        if size > limit - addr {
            return false;
        }
        self.used[i].1 = size;
        true
    }

    /// Resize in place if the space after the block allows, else move it: the new address.
    pub fn resize(&mut self, addr: u32, size: u32) -> Option<u32> {
        let user = addr;
        let addr = addr.wrapping_sub(self.guard);
        let size = self.block_size(size)?;
        let i = self.used.iter().position(|&(a, _)| a == addr)?;
        let limit = self.used.get(i + 1).map_or(self.end, |&(a, _)| a);
        if size <= limit - addr {
            self.used[i].1 = size;
            return Some(user);
        }
        let old = self.used.remove(i);
        match self.alloc(size - self.guard) {
            Some(a) => Some(a),
            None => {
                self.used.insert(i, old);
                None
            }
        }
    }

    pub fn largest_free(&self) -> u32 {
        self.gaps().iter().map(|&(_, s)| s).max().unwrap_or(0)
    }

    /// The largest block `alloc` can hand out now (bytes, a multiple of the alignment): the
    /// largest gap less the guard kept before each block.
    pub fn largest_alloc(&self) -> u32 {
        self.largest_free().saturating_sub(self.guard) / self.align * self.align
    }

    pub fn total_free(&self) -> u32 {
        self.gaps().iter().map(|&(_, s)| s).sum()
    }

    pub fn total(&self) -> u32 {
        self.end.saturating_sub(self.base)
    }

    pub fn base(&self) -> u32 {
        self.base
    }

    pub fn end(&self) -> u32 {
        self.end
    }

    /// The highest address memory growing up from below the range (the program's break) may
    /// reach: the first block, or the end.
    pub fn ceiling(&self) -> u32 {
        self.used.first().map_or(self.end, |&(a, _)| a)
    }

    /// Where blocks begin: the program's break, once it is in the range.
    pub fn floor(&self) -> u32 {
        self.start
    }

    /// Keep blocks at or above `addr` (clamped to the range): the program's break is `addr`.
    /// False, and nothing changed, if a block is below it.
    pub fn set_floor(&mut self, addr: u32) -> bool {
        if addr > self.ceiling() {
            return false;
        }
        self.start = addr.max(self.base).min(self.end);
        true
    }
}

fn bx_cx(ctx: &Context) -> u32 {
    ((ctx.cpu.regs.get_bx() as u32) << 16) | ctx.cpu.regs.get_cx() as u32
}

fn set_bx_cx(ctx: &mut Context, v: u32) {
    ctx.cpu.regs.set_bx((v >> 16) as u16);
    ctx.cpu.regs.set_cx(v as u16);
}

fn set_si_di(ctx: &mut Context, v: u32) {
    ctx.cpu.regs.set_si((v >> 16) as u16);
    ctx.cpu.regs.set_di(v as u16);
}

fn si_di(ctx: &Context) -> u32 {
    ((ctx.cpu.regs.get_si() as u32) << 16) | ctx.cpu.regs.get_di() as u32
}

/// DPMI error: CF set, the error code in ax.
fn fail(ctx: &mut Context, code: u16) {
    ctx.cpu.regs.set_ax(code);
    set_cf(ctx, true);
}

/// The 50-byte real-mode call structure (DPMI 0300h-0302h).
pub struct RmRegs {
    pub edi: u32,
    pub esi: u32,
    pub ebp: u32,
    pub ebx: u32,
    pub edx: u32,
    pub ecx: u32,
    pub eax: u32,
    pub flags: u16,
    pub es: u16,
    pub ds: u16,
    pub fs: u16,
    pub gs: u16,
    pub ip: u16,
    pub cs: u16,
    pub sp: u16,
    pub ss: u16,
}

impl RmRegs {
    fn read(ctx: &Context, at: u32) -> Self {
        let m = &ctx.memory;
        RmRegs {
            edi: m.read(at),
            esi: m.read(at + 4),
            ebp: m.read(at + 8),
            ebx: m.read(at + 16),
            edx: m.read(at + 20),
            ecx: m.read(at + 24),
            eax: m.read(at + 28),
            flags: m.read(at + 32),
            es: m.read(at + 34),
            ds: m.read(at + 36),
            fs: m.read(at + 38),
            gs: m.read(at + 40),
            ip: m.read(at + 42),
            cs: m.read(at + 44),
            sp: m.read(at + 46),
            ss: m.read(at + 48),
        }
    }

    fn write(&self, ctx: &mut Context, at: u32) {
        let m = &mut ctx.memory;
        m.write(at, self.edi);
        m.write(at + 4, self.esi);
        m.write(at + 8, self.ebp);
        m.write(at + 16, self.ebx);
        m.write(at + 20, self.edx);
        m.write(at + 24, self.ecx);
        m.write(at + 28, self.eax);
        m.write(at + 32, self.flags);
        m.write(at + 34, self.es);
        m.write(at + 36, self.ds);
        m.write(at.wrapping_add(38), self.fs);
        m.write(at.wrapping_add(40), self.gs);
    }
}

/// Simulate a real-mode interrupt (0300h): run the same services the protected-mode
/// interrupt runs, with the structure's registers. Real-mode pointers (seg:ofs) become linear
/// addresses through the segment registers, which the services read as `real` addresses.
/// A vector the program pointed at real-mode code of its own (Miles AIL 3 points int 66h at
/// the .DIG/.MDI driver it loaded into DOS memory, issue 1522) runs that code (run_rm_code).
fn simulate_rm_int(ctx: &mut Context, n: u8, at: u32) {
    let rm = RmRegs::read(ctx, at);
    crate::services::note_int(n, rm.eax as u16);
    let v = (n as u32).wrapping_mul(4);
    let vector = (
        ctx.memory.read::<u16>(v.wrapping_add(2)),
        ctx.memory.read::<u16>(v),
    );
    if program_vector(n, vector) {
        run_rm_code(ctx, at, vector, Frame::Int);
        return;
    }
    let saved = (ctx.cpu.regs, ctx.cpu.flags);
    let r = &mut ctx.cpu.regs;
    r.eax = rm.eax;
    r.ebx = rm.ebx;
    r.ecx = rm.ecx;
    r.edx = rm.edx;
    r.esi = rm.esi;
    r.edi = rm.edi;
    r.ebp = rm.ebp;
    ctx.cpu.flags = runtime::Flags::from_bits_retain(rm.flags as u32);
    // ES as the service leaves it (int 21h 35h, 2Fh return far pointers in it).
    let sim_es = rm_service(ctx, n, rm.ds, rm.es);
    let out = RmRegs {
        eax: ctx.cpu.regs.eax,
        ebx: ctx.cpu.regs.ebx,
        ecx: ctx.cpu.regs.ecx,
        edx: ctx.cpu.regs.edx,
        esi: ctx.cpu.regs.esi,
        edi: ctx.cpu.regs.edi,
        ebp: ctx.cpu.regs.ebp,
        flags: ctx.cpu.flags.bits() as u16,
        es: sim_es,
        ..rm
    };
    (ctx.cpu.regs, ctx.cpu.flags) = saved;
    out.write(ctx, at);
}

/// The host's real-mode service for interrupt `n` on the registers in `ctx.cpu` (general
/// registers and flags), with real-mode DS and ES `ds`, `es`: the BIOS and DOS services the
/// protected-mode interrupts run. Returns ES as the service leaves it.
fn rm_service(ctx: &mut Context, n: u8, ds: u16, es: u16) -> u16 {
    let real = bios::Real {
        es: (es as u32).wrapping_mul(16),
        ds: (ds as u32).wrapping_mul(16),
    };
    let mut sim_es = es;
    match n {
        0x10 => bios::int10_real(ctx, Some(&real)),
        0x33 => bios::int33(ctx),
        0x21 => {
            let mut segs = int21::SimSegs { ds, es };
            int21::int21_sim(ctx, &mut segs);
            sim_es = segs.es;
        }
        0x16 => bios::int16(ctx),
        0x1a => bios::int1a(ctx),
        0x2f => bios::int2f(ctx),
        0x15 => bios::int15(ctx),
        // Equipment list (RBIL INT 11): the BIOS data area's word.
        0x11 => {
            let w = ctx.memory.read::<u16>(0x410);
            ctx.cpu.regs.set_ax(w);
        }
        0x12 => ctx.cpu.regs.set_ax(640),
        // The BIOS's timer tick: the count at 0040:006Ch, then its user hook, 1Ch (the
        // program's handler, protected- or real-mode; else an iret).
        0x08 => {
            super::bios_tick(&mut ctx.memory);
            super::user_tick(ctx, true);
        }
        // The user timer tick itself (RBIL INT 1C): the program's handler, as the timer calls it.
        0x1c => super::user_tick(ctx, true),
        _ => {
            todo_once(format!(
                "DPMI 0300h: real-mode int {n:02x}h ax={:04x}",
                ctx.cpu.regs.get_ax()
            ));
            ctx.cpu.flags.insert(runtime::Flags::CF);
        }
    }
    sim_es
}

/// How DPMI entered real-mode code: 0300h (an interrupt: flags, CS, IP pushed), 0301h (a far
/// call: CS, IP) or 0302h (a far call with an iret frame: flags, CS, IP), DPMI 0.9.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Int,
    Far,
    Iret,
}

/// Where real-mode code entered through DPMI 0300h-0302h returns to: never executed, the
/// interpreter stops when CS:IP gets there (F000:FFF0h is the reset vector's address, which
/// nothing returns to).
const RM_STOP: (u16, u16) = (0xf000, 0xfff0);
/// The host's real-mode stack for 0300h-0302h called with SS:SP 0 (DPMI 0.9: "the DPMI host
/// will provide a real mode stack"; at least 30 words): F000:E000h-E800h, free BIOS-area memory.
const RM_STACK: (u16, u16) = (0xf000, 0xe800);
/// The most instructions one real-mode call may run before it is reported as hung.
const RM_BUDGET: u64 = 50_000_000;
/// How many real-mode runs are in progress (a hardware interrupt reflected while one runs).
static RM_DEPTH: AtomicU32 = AtomicU32::new(0);
/// The RM_DEPTH whose real-mode code's registers (SS:SP a real-mode stack) are in the context
/// while a host service runs for it in protected mode (rm_host_service); 0 for none.
static RM_REGS_AT: AtomicU32 = AtomicU32::new(0);

/// The context now holds protected-mode registers (an interrupt handler's, swapped in by
/// deliver_pending): no real-mode stack in it until `pm_regs_end` puts the mark back.
pub(super) fn pm_regs_begin() -> u32 {
    RM_REGS_AT.swap(0, Ordering::Relaxed)
}

pub(super) fn pm_regs_end(prev: u32) {
    RM_REGS_AT.store(prev, Ordering::Relaxed);
}

/// Tests: a real-mode run `depth` deep, whose registers are in the context at `regs_at`.
#[cfg(test)]
pub(super) fn set_rm_depth(depth: u32, regs_at: u32) {
    RM_DEPTH.store(depth, Ordering::Relaxed);
    RM_REGS_AT.store(regs_at, Ordering::Relaxed);
}

/// Whether the program's real-mode code is running in the interpreter (DPMI 0300h-0302h, a
/// reflected hardware interrupt).
pub(super) fn in_real_code() -> bool {
    RM_DEPTH.load(Ordering::Relaxed) != 0
}

/// The protected-mode SS:ESP the outermost real-mode run was entered from: where a 0303h
/// callback that real-mode code calls runs its procedure (below the caller's frame).
static PM_STACK: AtomicU64 = AtomicU64::new(0);

/// run_real, counted in RM_DEPTH. `pm_stack`: the protected-mode SS:ESP it was entered from.
fn run_real_counted(
    ctx: &mut Context,
    target: (u16, u16),
    pm_stack: (u16, u32),
) -> Result<u64, String> {
    if RM_DEPTH.fetch_add(1, Ordering::Relaxed) == 0 {
        PM_STACK.store(
            u64::from(pm_stack.0) << 32 | u64::from(pm_stack.1),
            Ordering::Relaxed,
        );
    }
    let r = runtime::interp_api::run_real(
        ctx,
        target.0,
        target.1,
        RM_STOP,
        &mut DosRealHost,
        RM_BUDGET,
    );
    RM_DEPTH.fetch_sub(1, Ordering::Relaxed);
    r
}

/// Whether real-mode vector `n`, at `cs_ip`, is real-mode code of the program's own: not the
/// BIOS's iret (setup_bios), not one of the 0303h callbacks (protected-mode procedures), not
/// null (no code there).
fn program_vector(n: u8, cs_ip: (u16, u16)) -> bool {
    cs_ip != super::bios_vector(n)
        && cs_ip != (0, 0)
        && !(0..CALLBACKS).any(|i| callback_address(i) == cs_ip)
}

/// The host's service for real-mode `int n` (the flat layer's, addressing real-mode memory
/// through `real`), whatever handler the IVT holds.
fn rm_host_service(ctx: &mut Context, n: u8) {
    crate::services::note_int(n, ctx.cpu.regs.get_ax());
    let prev = RM_REGS_AT.swap(RM_DEPTH.load(Ordering::Relaxed), Ordering::Relaxed);
    ctx.cpu.real_mode = false;
    let (ds, es) = (ctx.cpu.regs.ds, ctx.cpu.regs.es);
    ctx.cpu.regs.es = rm_service(ctx, n, ds, es);
    ctx.cpu.real_mode = true;
    RM_REGS_AT.store(prev, Ordering::Relaxed);
}

/// The services real-mode code reaches through `int n`: the host's own (a vector still at the
/// BIOS's address) or the handler in the IVT.
struct DosRealHost;

impl runtime::interp_api::RealHost for DosRealHost {
    /// Hardware interrupts (the PIT, the Sound Blaster's) reach real-mode code while it runs,
    /// as on the CPU (DPMI 0.9 "Interrupts": a hardware interrupt in real mode goes to the
    /// protected-mode handler if one is installed, else the real-mode one; deliver_pending
    /// does both and keeps the code's IF), and the host's audio and input are serviced
    /// meanwhile (issues 1711, 1717: a long 0300h-0302h run starved the sound). The interrupted code's
    /// registers and flags come back as an iret leaves them.
    fn poll(&mut self, ctx: &mut Context, _ip: u16) {
        let saved = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode);
        super::deliver_pending(ctx);
        (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode) = saved;
    }

    /// `sti; hlt` (issue 1718): wait for the next interrupt (idle.rs halt), delivered as `poll`
    /// delivers them.
    fn halt(&mut self, ctx: &mut Context, _ip: u16) -> bool {
        let saved = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode);
        super::idle::halt(ctx);
        (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode) = saved;
        true
    }

    fn int(&mut self, ctx: &mut Context, n: u8) -> bool {
        // Vector 0 is #DE, not a BIOS/DOS service; let real.rs dispatch a program handler or
        // report an unhandled divide error if IVT[0] is still the BIOS stub.
        if n == 0 {
            return false;
        }
        let v = (n as u32).wrapping_mul(4);
        let vector = (
            ctx.memory.read::<u16>(v.wrapping_add(2)),
            ctx.memory.read::<u16>(v),
        );
        if program_vector(n, vector) {
            return false;
        }
        rm_host_service(ctx, n);
        true
    }

    /// The host's real-mode addresses, reached by a far call or jump rather than `int`: a
    /// BIOS vector stub (a program's handler chaining to the vector it found, `pushf; call far`)
    /// runs the service and returns as an iret would, keeping the service's result flags; a
    /// 0303h callback address runs the callback (DPMI 0.9 0303h: the procedure gets the
    /// real-mode registers in the callback's structure and sets the CS:IP and SS:SP to go on
    /// at); an unallocated one is an error.
    fn host_code(
        &mut self,
        ctx: &mut Context,
        cs: u16,
        ip: u16,
    ) -> Option<Result<(u16, u16), String>> {
        if cs != 0xf000 {
            return None;
        }
        ctx.cpu.fpu.to_plain();
        if let Some(n) = (0..=255u8).find(|&n| super::bios_vector(n) == (cs, ip)) {
            const IF_TF: u32 = 0x300;
            // The hardware interrupts' BIOS handlers (but the timer's) have nothing to do here.
            let hw = matches!(n, 0x09..=0x0f | 0x70..=0x77);
            // The service itself, whatever the IVT holds now: the program's hook there is what
            // chained here (issue 1719). The BIOS's 1Ch is an iret (RBIL INT 1C): the user tick
            // already ran the hook that chains to it.
            if !hw && n != 0x1c {
                rm_host_service(ctx, n);
            }
            let ret_ip = ctx.pop16();
            let ret_cs = ctx.pop16();
            let popped = u32::from(ctx.pop16());
            let f = if hw {
                popped
            } else {
                ctx.cpu.flags.bits() & !IF_TF | popped & IF_TF
            };
            ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
            return Some(Ok((ret_cs, ret_ip)));
        }
        let i = (0..CALLBACKS).find(|&i| callback_address(i) == (cs, ip))?;
        let Some(Some((_, _, regs_sel, regs_ofs))) = state().callbacks.get(i).copied() else {
            return Some(Err(format!(
                "real mode: far call/jump to {cs:04x}:{ip:04x}, callback {i}, which isn't allocated"
            )));
        };
        let at = runtime::dos::seg_base_of(regs_sel).wrapping_add(regs_ofs);
        if (at as usize).saturating_add(0x32) > ctx.memory.bytes.len() {
            return Some(Err(format!(
                "real mode: callback {i}'s call structure at {at:#x} is past the end of memory"
            )));
        }
        let r = ctx.cpu.regs;
        let rm = RmRegs {
            edi: r.edi,
            esi: r.esi,
            ebp: r.ebp,
            ebx: r.ebx,
            edx: r.edx,
            ecx: r.ecx,
            eax: r.eax,
            flags: ctx.cpu.flags.bits() as u16,
            es: r.es,
            ds: r.ds,
            fs: r.fs,
            gs: r.gs,
            ip,
            cs,
            sp: r.esp as u16,
            ss: r.ss,
        };
        rm.write(ctx, at);
        // write() is 0300h's output (the general registers, flags, ES, DS); the procedure gets
        // the whole structure (DPMI 0.9 0303h), FS, GS, CS:IP and SS:SP too.
        let m = &mut ctx.memory;
        m.write::<u16>(at.wrapping_add(38), rm.fs);
        m.write::<u16>(at.wrapping_add(40), rm.gs);
        m.write::<u16>(at.wrapping_add(42), rm.ip);
        m.write::<u16>(at.wrapping_add(44), rm.cs);
        m.write::<u16>(at.wrapping_add(46), rm.sp);
        m.write::<u16>(at.wrapping_add(48), rm.ss);
        // The procedure runs in protected mode: flat selectors, on the stack the real-mode run
        // was entered from, below the caller's frame.
        let rm_segs = ctx.cpu.regs;
        let pm = PM_STACK.load(Ordering::Relaxed);
        let r = &mut ctx.cpu.regs;
        (r.cs, r.ds, r.es, r.fs, r.gs) = (SEL_CODE, SEL_DATA, SEL_DATA, SEL_DATA, SEL_DATA);
        (r.ss, r.esp) = ((pm >> 32) as u16, (pm as u32).wrapping_sub(0x100));
        ctx.cpu.real_mode = false;
        let ran = run_callback_with(ctx, (cs, ip), at, false);
        ctx.cpu.real_mode = true;
        ctx.cpu.regs = rm_segs;
        if !ran {
            return Some(Err(format!(
                "real mode: callback {i} at {cs:04x}:{ip:04x} didn't run"
            )));
        }
        let back = RmRegs::read(ctx, at);
        let r = &mut ctx.cpu.regs;
        (r.edi, r.esi, r.ebp, r.ebx, r.edx, r.ecx, r.eax) = (
            back.edi, back.esi, back.ebp, back.ebx, back.edx, back.ecx, back.eax,
        );
        (r.es, r.ds, r.fs, r.gs, r.ss) = (back.es, back.ds, back.fs, back.gs, back.ss);
        r.esp = u32::from(back.sp);
        let f = ctx.cpu.flags.bits() & !0xffff | u32::from(back.flags);
        ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
        Some(Ok((back.cs, back.ip)))
    }
}

/// A hardware interrupt no protected-mode handler took: reflected to real mode (DPMI 0.9,
/// "Interrupts": the host passes it down to the real-mode vector), where the program's own
/// handler runs if it installed one in the IVT (a real-mode sound driver's IRQ handler). False
/// if the vector is still the BIOS's.
pub(super) fn reflect_irq(ctx: &mut Context, vector: u8) -> bool {
    let v = (vector as u32).wrapping_mul(4);
    let target = (
        ctx.memory.read::<u16>(v.wrapping_add(2)),
        ctx.memory.read::<u16>(v),
    );
    if !program_vector(vector, target) {
        return false;
    }
    // Protected-mode code inside a real-mode run (a 0303h callback's procedure, an interrupt
    // handler's registers): its SS:ESP is no real-mode stack, and the host's is the outer run's
    // (issue 1722). Not run, logged. A host service for real-mode code (int 08h's tick calling
    // 1Ch) still has that code's real-mode stack.
    let depth = RM_DEPTH.load(Ordering::Relaxed);
    if !ctx.cpu.real_mode && depth != 0 && RM_REGS_AT.load(Ordering::Relaxed) != depth {
        todo_once(format!(
            "irq vector {vector:02x}h: real-mode handler at {:04x}:{:04x} not run from protected-mode code inside a real-mode run",
            target.0, target.1
        ));
        return false;
    }
    let saved = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode);
    // Inside real-mode code already (a service it called delivered the interrupt): its stack
    // goes on; otherwise the host's.
    if RM_DEPTH.load(Ordering::Relaxed) == 0 {
        let r = &mut ctx.cpu.regs;
        (r.ss, r.esp) = (RM_STACK.0, RM_STACK.1 as u32);
    }
    ctx.push16(saved.1.bits() as u16);
    ctx.push16(RM_STOP.0);
    ctx.push16(RM_STOP.1);
    let f = ctx.cpu.flags.bits() & !0x300;
    ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
    super::stats::count(super::stats::Stat::RmIrq);
    let result = run_real_counted(ctx, target, (saved.0.ss, saved.0.esp));
    (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode) = saved;
    if let Err(e) = result {
        todo_once(format!(
            "irq vector {vector:02x}h: real-mode handler at {:04x}:{:04x}: {e}",
            target.0, target.1
        ));
    }
    true
}

/// Run the program's own real-mode code at `target` (DPMI 0300h-0302h) in the interpreter
/// (runtime interp/real.rs), with the registers of the call structure at `at`, and write the
/// registers it returns with back into the structure. CX words of the caller's stack are
/// copied to the real-mode stack (DPMI 0.9). Code that can't run (not interpreted, hung) is
/// logged and fails the call with CF set.
fn run_rm_code(ctx: &mut Context, at: u32, target: (u16, u16), frame: Frame) {
    let rm = RmRegs::read(ctx, at);
    let saved = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode);
    let words = saved.0.get_cx() as u32;
    let pm_stack = saved.0.esp.wrapping_add(ctx.seg_base(2));
    let r = &mut ctx.cpu.regs;
    r.eax = rm.eax;
    r.ebx = rm.ebx;
    r.ecx = rm.ecx;
    r.edx = rm.edx;
    r.esi = rm.esi;
    r.edi = rm.edi;
    r.ebp = rm.ebp;
    r.es = rm.es;
    r.ds = rm.ds;
    r.fs = rm.fs;
    r.gs = rm.gs;
    (r.ss, r.esp) = if (rm.ss, rm.sp) == (0, 0) {
        (RM_STACK.0, RM_STACK.1 as u32)
    } else {
        (rm.ss, rm.sp as u32)
    };
    ctx.cpu.flags = runtime::Flags::from_bits_retain(rm.flags as u32);
    for k in (0..words.min(0x100)).rev() {
        let w = ctx
            .memory
            .read::<u16>(pm_stack.wrapping_add(k.wrapping_mul(2)));
        ctx.push16(w);
    }
    if frame != Frame::Far {
        ctx.push16(rm.flags);
    }
    ctx.push16(RM_STOP.0);
    ctx.push16(RM_STOP.1);
    if frame == Frame::Int {
        // An interrupt handler starts with IF and TF clear (Intel SDM INT n).
        let f = ctx.cpu.flags.bits() & !0x300;
        ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
    }
    super::stats::count(super::stats::Stat::RmCall);
    let result = run_real_counted(ctx, target, (saved.0.ss, saved.0.esp));
    let g = ctx.cpu.regs;
    let out = RmRegs {
        eax: g.eax,
        ebx: g.ebx,
        ecx: g.ecx,
        edx: g.edx,
        esi: g.esi,
        edi: g.edi,
        ebp: g.ebp,
        flags: ctx.cpu.flags.bits() as u16,
        es: g.es,
        ds: g.ds,
        fs: g.fs,
        gs: g.gs,
        ..rm
    };
    (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.real_mode) = saved;
    match result {
        Ok(_) => {
            super::info_once(format!(
                "DPMI real-mode code at {:04x}:{:04x} runs (interpreted)",
                target.0, target.1
            ));
            out.write(ctx, at);
            set_cf(ctx, false);
        }
        Err(e) => {
            todo_once(format!(
                "DPMI real-mode code at {:04x}:{:04x}: {e}",
                target.0, target.1
            ));
            fail(ctx, 0x8001);
        }
    }
}

/// The selectors `note_code16` reported.
static CODE16_SEEN: std::sync::Mutex<std::collections::BTreeSet<u16>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// A program made `sel` a 16-bit code segment: reported once per selector. Descriptors keep only
/// their base here, so code run through it would be taken for flat 32-bit code (deusex-web issue
/// 3073). `access` is a descriptor's byte 5, `flags` its byte 6: S and the type's code bit (bits
/// 4 and 3), and D (bit 6; Intel SDM vol. 3A 3.4.5, "Segment Descriptors").
#[cold]
fn note_code16(sel: u16, base: u32, access: u8, flags: u8) {
    if access & 0x18 != 0x18 || flags & 0x40 != 0 {
        return;
    }
    let mut seen = CODE16_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.insert(sel) {
        todo_once(format!(
            "DPMI: selector {sel:#x} (base {base:#x}) set to 16-bit code: 16-bit \
             protected-mode code isn't supported"
        ));
    }
}

/// Whether `note_code16` reported `sel`.
#[cfg(test)]
pub(super) fn code16_noted(sel: u16) -> bool {
    let seen = CODE16_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.contains(&sel)
}

pub fn int31(ctx: &mut Context) {
    let ax = ctx.cpu.regs.get_ax();
    set_cf(ctx, false);
    match ax {
        // Allocate LDT descriptors: cx of them, consecutive.
        0x0000 => {
            let n = ctx.cpu.regs.get_cx().max(1);
            let sel = state().selectors.alloc(n);
            match sel {
                Some(sel) => {
                    for i in 0..n as u32 {
                        runtime::dos::set_seg_base((sel as u32 + i * 8) as u16, 0);
                    }
                    ctx.cpu.regs.set_ax(sel);
                }
                None => fail(ctx, 0x8011),
            }
        }
        // Free a descriptor.
        0x0001 => {
            let sel = ctx.cpu.regs.get_bx();
            if !state().selectors.free(sel) {
                fail(ctx, 0x8022);
            }
        }
        // Segment to descriptor: a selector for real-mode segment bx.
        0x0002 => {
            let seg = ctx.cpu.regs.get_bx();
            let sel = state().selectors.for_segment(seg);
            match sel {
                Some((sel, _)) => {
                    runtime::dos::set_seg_base(sel, seg as u32 * 16);
                    ctx.cpu.regs.set_ax(sel);
                }
                None => fail(ctx, 0x8011),
            }
        }
        // Selector increment.
        0x0003 => ctx.cpu.regs.set_ax(8),
        // Get segment base.
        0x0006 => {
            let base = runtime::dos::seg_base_of(ctx.cpu.regs.get_bx());
            ctx.cpu.regs.set_cx((base >> 16) as u16);
            ctx.cpu.regs.set_dx(base as u16);
        }
        // Set segment base.
        0x0007 => {
            let base = ((ctx.cpu.regs.get_cx() as u32) << 16) | ctx.cpu.regs.get_dx() as u32;
            runtime::dos::set_seg_base(ctx.cpu.regs.get_bx(), base);
        }
        // Set segment limit (CX:DX = 32-bit limit; > 1 MB uses 4 KB page granularity).
        0x0008 => {
            let sel = ctx.cpu.regs.get_bx();
            let limit = ((ctx.cpu.regs.get_cx() as u32) << 16) | ctx.cpu.regs.get_dx() as u32;
            state().selectors.set_limit(sel, limit);
        }
        // Set access rights (CL the access byte, CH the byte with D in bit 6).
        0x0009 => {
            let sel = ctx.cpu.regs.get_bx();
            let [access, flags] = ctx.cpu.regs.get_cx().to_le_bytes();
            state().selectors.set_rights(sel, access, flags);
            note_code16(sel, runtime::dos::seg_base_of(sel), access, flags);
        }
        // Create an alias descriptor (same base and limit, writable data access).
        0x000a => {
            let src = ctx.cpu.regs.get_bx();
            let base = runtime::dos::seg_base_of(src);
            let mut st = state();
            let src_desc = st.selectors.desc(src);
            let sel = st.selectors.alloc(1);
            match sel {
                Some(sel) => {
                    if let Some((_, flags, limit_raw)) = src_desc {
                        st.selectors.set_desc(sel, ACCESS_DATA, flags, limit_raw);
                    }
                    drop(st);
                    runtime::dos::set_seg_base(sel, base);
                    ctx.cpu.regs.set_ax(sel);
                }
                None => {
                    drop(st);
                    fail(ctx, 0x8011);
                }
            }
        }
        // Get descriptor: an 8-byte descriptor at es:edi.
        0x000b => {
            let sel = ctx.cpu.regs.get_bx();
            let (access, flags, limit_raw) =
                state()
                    .selectors
                    .desc(sel)
                    .unwrap_or((ACCESS_DATA, FLAGS_HIGH, LIMIT_RAW_MAX));
            let base = runtime::dos::seg_base_of(sel);
            let at = ctx.cpu.regs.edi.wrapping_add(ctx.seg_base(0));
            let m = &mut ctx.memory;
            m.write::<u16>(at, limit_raw as u16);
            m.write::<u16>(at.wrapping_add(2), base as u16);
            m.write::<u8>(at.wrapping_add(4), (base >> 16) as u8);
            m.write::<u8>(at.wrapping_add(5), access);
            m.write::<u8>(
                at.wrapping_add(6),
                (flags & 0xf0) | ((limit_raw >> 16) as u8 & 0x0f),
            );
            m.write::<u8>(at.wrapping_add(7), (base >> 24) as u8);
        }
        // Set descriptor from es:edi.
        0x000c => {
            let at = ctx.cpu.regs.edi.wrapping_add(ctx.seg_base(0));
            // The program's pointer: the descriptor may run past 4 GB, where addresses wrap.
            let m = &ctx.memory;
            let limit_lo = m.read::<u16>(at) as u32;
            let base = m.read::<u16>(at.wrapping_add(2)) as u32
                | (m.read::<u8>(at.wrapping_add(4)) as u32) << 16
                | (m.read::<u8>(at.wrapping_add(7)) as u32) << 24;
            let access = m.read::<u8>(at.wrapping_add(5));
            let flags_byte = m.read::<u8>(at.wrapping_add(6));
            let limit_raw = limit_lo | (((flags_byte & 0x0f) as u32) << 16);
            let sel = ctx.cpu.regs.get_bx();
            runtime::dos::set_seg_base(sel, base);
            state()
                .selectors
                .set_desc(sel, access, flags_byte, limit_raw);
            note_code16(sel, base, access, flags_byte);
        }
        // Allocate conventional memory: bx paragraphs -> ax segment, dx selector.
        0x0100 => {
            let paras = ctx.cpu.regs.get_bx() as u32;
            let mut st = state();
            match st.dos_mem.alloc(paras * 16) {
                Some(addr) => {
                    let Some(sel) = st.selectors.alloc(1) else {
                        st.dos_mem.free(addr);
                        drop(st);
                        fail(ctx, 0x8011);
                        return;
                    };
                    runtime::dos::set_seg_base(sel, addr);
                    st.dos_block_sels.insert(addr, sel);
                    ctx.cpu.regs.set_ax((addr >> 4) as u16);
                    ctx.cpu.regs.set_dx(sel);
                    log::info!("dpmi: dos memory {paras:#x} paragraphs at {addr:#x}");
                }
                None => {
                    let largest = st.dos_mem.largest_alloc() / 16;
                    ctx.cpu.regs.set_bx(largest.min(0xffff) as u16);
                    drop(st);
                    fail(ctx, 8);
                }
            }
        }
        // Free conventional memory (selector dx).
        0x0101 => {
            let sel = ctx.cpu.regs.get_dx();
            let base = runtime::dos::seg_base_of(sel);
            let mut st = state();
            if st.dos_mem.free(base) {
                st.dos_block_sels.remove(&base);
                st.selectors.free(sel);
            } else {
                drop(st);
                fail(ctx, 9);
            }
        }
        // Resize conventional memory (selector dx to bx paragraphs).
        0x0102 => {
            let base = runtime::dos::seg_base_of(ctx.cpu.regs.get_dx());
            let size = ctx.cpu.regs.get_bx() as u32 * 16;
            let mut st = state();
            // Conventional memory blocks never move (the segment is the program's); a resize
            // that doesn't fit fails with nothing changed, bx = the most it can have.
            if !st.dos_mem.resize_in_place(base, size) {
                let max = st.dos_mem.max_in_place(base);
                drop(st);
                match max {
                    Some(max) => {
                        ctx.cpu.regs.set_bx((max / 16).min(0xffff) as u16);
                        fail(ctx, 8);
                    }
                    None => fail(ctx, 9),
                }
            }
        }
        // Get real-mode interrupt vector bl -> cx:dx.
        0x0200 => {
            let n = ctx.cpu.regs.get_bl() as u32;
            let ofs = ctx.memory.read::<u16>(n * 4);
            let seg = ctx.memory.read::<u16>(n * 4 + 2);
            ctx.cpu.regs.set_cx(seg);
            ctx.cpu.regs.set_dx(ofs);
        }
        // Set real-mode interrupt vector bl to cx:dx (recorded; real-mode code never runs).
        0x0201 => {
            let n = ctx.cpu.regs.get_bl() as u32;
            let (seg, ofs) = (ctx.cpu.regs.get_cx(), ctx.cpu.regs.get_dx());
            ctx.memory.write::<u16>(n * 4, ofs);
            ctx.memory.write::<u16>(n * 4 + 2, seg);
        }
        // Get (0202h) or set (0203h) processor exception handler bl: cx:edx (DPMI 0.9; BL
        // 00h-1Fh, else error 8021h). Programs save the old handler to restore it: 0202h gives
        // back what 0203h set, the host's default before. Only divide errors (00h) are raised
        // (exc.rs, issue 1528): other handlers are kept, never called.
        0x0202 | 0x0203 => {
            let n = ctx.cpu.regs.get_bl() as usize;
            let slot = state().exc_handlers.get(n).copied();
            if let Some(slot) = slot
                && ax == 0x0202
            {
                let (sel, ofs) = slot.unwrap_or((SEL_CODE, super::DEFAULT_EXCEPTION));
                ctx.cpu.regs.set_cx(sel);
                ctx.cpu.regs.edx = ofs;
            } else if slot.is_some() {
                let (sel, ofs) = (ctx.cpu.regs.get_cx(), ctx.cpu.regs.edx);
                if n == 0 {
                    log::info!(
                        "dpmi: 0203h exception 00h (divide error) handler -> {sel:04x}:{ofs:08x}"
                    );
                } else {
                    log::warn!(
                        "dpmi: 0203h exception {n:02x}h handler -> {sel:04x}:{ofs:08x} stored, never called (only divide errors are raised; issue 1528)"
                    );
                }
                // The default 0202h gave, set back: the host's again.
                let handler = (ofs != super::DEFAULT_EXCEPTION).then_some((sel, ofs));
                if let Some(h) = state().exc_handlers.get_mut(n) {
                    *h = handler;
                }
            } else {
                fail(ctx, 0x8021);
            }
        }
        // Get protected-mode interrupt vector bl -> cx:edx.
        0x0204 => {
            let n = ctx.cpu.regs.get_bl() as usize;
            let (sel, ofs) = state().pm_vectors[n];
            ctx.cpu.regs.set_cx(sel);
            ctx.cpu.regs.edx = ofs;
        }
        // Set protected-mode interrupt vector bl to cx:edx.
        0x0205 => {
            let n = ctx.cpu.regs.get_bl() as usize;
            let (sel, ofs) = (ctx.cpu.regs.get_cx(), ctx.cpu.regs.edx);
            log::info!("dpmi: vector {n:02x}h -> {sel:04x}:{ofs:08x}");
            state().pm_vectors[n] = (sel, ofs);
        }
        // Simulate real-mode interrupt bl, registers at es:edi.
        0x0300 => {
            let n = ctx.cpu.regs.get_bl();
            let at = ctx.cpu.regs.edi.wrapping_add(ctx.seg_base(0));
            simulate_rm_int(ctx, n, at);
        }
        // Call a real-mode procedure with a far return (0301h) or iret (0302h) frame: CS:IP
        // and the registers in the call structure at ES:EDI, the results back in it
        // (DPMI 0.9). See real_mode_call for which procedures exist.
        0x0301 | 0x0302 => {
            let at = ctx.cpu.regs.edi.wrapping_add(ctx.seg_base(0));
            real_mode_call(ctx, at, ctx.cpu.regs.get_ax() == 0x0302);
        }
        // Allocate a real-mode callback (DPMI 0.9 0303h): ds:esi the protected-mode procedure,
        // es:edi its real-mode call structure -> cx:dx the real-mode address that calls it;
        // CF set if none is left (the spec has hosts give at least 16). Only real-mode code
        // can call one, and none runs here (the BIOS and DOS services are ours): the
        // addresses are handed out and freed, never entered (logged per procedure).
        0x0303 => {
            super::info_once(format!(
                "DPMI 0303h: real-mode callback to {:04x}:{:08x} allocated (0301h/0302h calls reach it)",
                ctx.get_sreg(3),
                ctx.cpu.regs.esi
            ));
            let entry = (
                ctx.get_sreg(3),
                ctx.cpu.regs.esi,
                ctx.get_sreg(0),
                ctx.cpu.regs.edi,
            );
            let mut st = state();
            match st.callbacks.iter().position(|c| c.is_none()) {
                Some(i) => {
                    st.callbacks[i] = Some(entry);
                    drop(st);
                    let (seg, ofs) = callback_address(i);
                    ctx.cpu.regs.set_cx(seg);
                    ctx.cpu.regs.set_dx(ofs);
                }
                None => {
                    drop(st);
                    fail(ctx, 0x8015);
                }
            }
        }
        // Free a real-mode callback (cx:dx): CF set if it isn't one.
        0x0304 => {
            let (seg, ofs) = (ctx.cpu.regs.get_cx(), ctx.cpu.regs.get_dx());
            let i = (0..CALLBACKS).find(|&i| callback_address(i) == (seg, ofs));
            let mut st = state();
            match i {
                Some(i) if st.callbacks[i].is_some() => st.callbacks[i] = None,
                _ => {
                    drop(st);
                    fail(ctx, 0x8024);
                }
            }
        }
        // Version 0.9, 32-bit, processor 486, PIC bases 08h and 70h.
        0x0400 => {
            ctx.cpu.regs.set_ax(0x005a);
            ctx.cpu.regs.set_bx(0x0003);
            ctx.cpu.regs.set_cl(4);
            ctx.cpu.regs.set_dx(0x0870);
        }
        // Free memory information: 48 bytes at es:edi.
        0x0500 => {
            let at = ctx.cpu.regs.edi.wrapping_add(ctx.seg_base(0));
            let st = state();
            let largest = st.heap.largest_alloc();
            let free_pages = st.heap.total_free() / 4096;
            let total_pages = st.heap.total() / 4096;
            drop(st);
            log::debug!(
                "dpmi: free memory info: largest {largest:#x}, {free_pages:#x} of {total_pages:#x} pages free"
            );
            let m = &mut ctx.memory;
            for i in 0..12 {
                m.write::<u32>(at + i * 4, 0xffff_ffff);
            }
            m.write::<u32>(at, largest);
            m.write::<u32>(at + 4, largest / 4096);
            m.write::<u32>(at + 8, largest / 4096);
            m.write::<u32>(at + 0xc, total_pages);
            m.write::<u32>(at + 0x10, free_pages);
            m.write::<u32>(at + 0x14, free_pages);
            m.write::<u32>(at + 0x18, total_pages);
            m.write::<u32>(at + 0x1c, free_pages);
            m.write::<u32>(at + 0x20, 0);
        }
        // Allocate a memory block: bx:cx bytes -> bx:cx address, si:di handle.
        0x0501 => {
            let size = bx_cx(ctx);
            let alloc = {
                let mut st = state();
                st.heap
                    .alloc(size)
                    .map(|addr| (addr, st.heap.size_of(addr).unwrap_or(size)))
            };
            match alloc {
                Some((addr, alloc_size)) => {
                    log::info!("dpmi: alloc {size:#x} at {addr:#x}");
                    clear(ctx, addr, size);
                    runtime::note_guest_top(addr + size);
                    // DPMI programs load dynamically loaded drivers/overlays into 0501h blocks
                    // (e.g. HMI/SOS drivers, issue #3136); allow the interpreter to execute there.
                    runtime::interp_api::add_code_range(
                        addr,
                        addr.saturating_add(alloc_size),
                        false,
                    );
                    set_bx_cx(ctx, addr);
                    set_si_di(ctx, addr);
                }
                None => {
                    log::warn!("dpmi: alloc {size:#x} failed");
                    fail(ctx, 0x8013)
                }
            }
        }
        // Free a memory block (handle si:di).
        0x0502 => {
            let handle = si_di(ctx);
            let freed = {
                let mut st = state();
                let old = st.heap.size_of(handle);
                st.heap.free(handle).then(|| old.unwrap_or(0))
            };
            if let Some(old) = freed {
                log::debug!("dpmi: free {handle:#x}");
                if old > 0 {
                    runtime::interp_api::remove_code_range(handle, handle.saturating_add(old));
                    invalidate_dispatch_caches(ctx);
                }
            } else {
                log::warn!("dpmi: free {handle:#x} refused: not a block");
                fail(ctx, 0x8023);
            }
        }
        // Resize a memory block (handle si:di) to bx:cx bytes.
        0x0503 => {
            let (handle, size) = (si_di(ctx), bx_cx(ctx));
            let resized = {
                let mut st = state();
                let old = st.heap.size_of(handle);
                let new = st.heap.resize(handle, size);
                let new_size = new.and_then(|addr| st.heap.size_of(addr));
                (old, new, new_size)
            };
            log::debug!(
                "dpmi: resize {handle:#x} ({:#x?}) to {size:#x}: {:#x?}",
                resized.0,
                resized.1
            );
            match resized {
                (Some(old), Some(addr), Some(new_size)) => {
                    if addr != handle {
                        ctx.memory.bytes.copy_within(
                            handle as usize..(handle + old.min(size)) as usize,
                            addr as usize,
                        );
                        runtime::interp_api::remove_code_range(handle, handle.saturating_add(old));
                        runtime::interp_api::add_code_range(
                            addr,
                            addr.saturating_add(new_size),
                            false,
                        );
                        invalidate_dispatch_caches(ctx);
                    } else if new_size > old {
                        runtime::interp_api::add_code_range(
                            addr.saturating_add(old),
                            addr.saturating_add(new_size),
                            false,
                        );
                    } else if new_size < old {
                        runtime::interp_api::remove_code_range(
                            addr.saturating_add(new_size),
                            addr.saturating_add(old),
                        );
                        invalidate_dispatch_caches(ctx);
                    }
                    if size > old {
                        clear(ctx, addr + old, size - old);
                    }
                    runtime::note_guest_top(addr + size);
                    set_bx_cx(ctx, addr);
                    set_si_di(ctx, addr);
                }
                _ => fail(ctx, 0x8013),
            }
        }
        // Lock/unlock memory: nothing pages.
        0x0600 | 0x0601 | 0x0602 | 0x0603 => {}
        // Page size.
        0x0604 => {
            ctx.cpu.regs.set_bx(0);
            ctx.cpu.regs.set_cx(4096);
        }
        // Map a physical address (bx:cx, size si:di): the VGA and BIOS areas are themselves, the
        // VBE framebuffer is at LFB_BASE.
        0x0800 => {
            let phys = bx_cx(ctx);
            let lfb = super::vga::LFB_PHYS..super::vga::LFB_PHYS + super::vga::VRAM;
            if phys < 0x10_0000 {
                set_bx_cx(ctx, phys);
            } else if lfb.contains(&phys) {
                // The VBE framebuffer (int 10h 4F01h's PhysBasePtr).
                set_bx_cx(ctx, phys - lfb.start + super::vga::LFB_BASE);
            } else {
                // Any other physical address (DPMI 0.9: the host maps whatever is asked, for
                // memory-mapped devices): nothing is there on this machine, which reads as an
                // empty bus, all 1 bits. Each range maps once, to guest memory filled with FFh
                // (writes stay there: a difference from an empty bus, logged).
                let size = si_di(ctx).max(1);
                match map_absent(ctx, phys, size) {
                    Some(lin) => set_bx_cx(ctx, lin),
                    None => fail(ctx, 0x8012),
                }
            }
        }
        0x0801 => {}
        // Virtual interrupt state: disable, enable, get (al = the old/current state).
        0x0900 | 0x0901 | 0x0902 => {
            let was = runtime::dos::interrupts_enabled();
            match ax {
                0x0900 => runtime::dos::set_if(false),
                0x0901 => runtime::dos::set_if(true),
                _ => {}
            }
            ctx.cpu.regs.set_al(was as u8);
        }
        // Vendor API ("RATIONAL DOS/4G"): none.
        0x0a00 => fail(ctx, 0x8001),
        // Coprocessor status: a 387 is present and enabled.
        0x0e00 => ctx.cpu.regs.set_ax(0x0045),
        0x0e01 => {}
        _ => {
            todo_once(format!("DPMI {ax:04x}h"));
            fail(ctx, 0x8001);
        }
    }
}

/// 0800h for a physical range with no device: its linear address (the same one again for a
/// range mapped before), or None if the heap has no room.
fn map_absent(ctx: &mut Context, phys: u32, size: u32) -> Option<u32> {
    let mut st = state();
    if let Some(&(p, s, lin)) = st
        .phys_maps
        .iter()
        .find(|&&(p, s, _)| phys >= p && phys as u64 + size as u64 <= p as u64 + s as u64)
    {
        let _ = s;
        return Some(lin + (phys - p));
    }
    let lin = st.heap.alloc(size)?;
    st.phys_maps.push((phys, size, lin));
    drop(st);
    super::info_once(format!(
        "DPMI 0800h: physical {phys:#x} (+{size:#x}) has no device: mapped to {lin:#x}, reading FFh"
    ));
    ctx.memory.bytes[lin as usize..(lin + size) as usize].fill(0xff);
    runtime::note_guest_top(lin + size);
    Some(lin)
}

/// DPMI 0301h/0302h: call the real-mode procedure at the call structure's CS:IP. No real-mode
/// code runs on this machine; the real-mode procedures that exist are the ones it provides:
/// - a BIOS/DOS vector's entry (F000:FE00h + n, where the IVT points; also reached by
///   chaining to an old real-mode handler): its service, as 0300h simulates int n;
/// - the BIOS's dummy iret (F000:FF53h): returns at once;
/// - the VBE window function (int 10h 4F01h's WinFuncPtr): a bank switch, as int 10h 4F05h;
/// - a real-mode callback (0303h): its protected-mode procedure.
/// A procedure of the program's own (real-mode code it copied into conventional memory) can't
/// run: refused, CF set (logged).
fn real_mode_call(ctx: &mut Context, at: u32, iret: bool) {
    let rm = RmRegs::read(ctx, at);
    let (vseg, vofs) = super::bios_vector(0);
    if rm.cs == vseg && (vofs..=vofs + 0xff).contains(&rm.ip) {
        simulate_rm_int(ctx, (rm.ip - vofs) as u8, at);
        return;
    }
    if (rm.cs, rm.ip) == (0xf000, 0xff53) {
        return;
    }
    if (rm.cs, rm.ip) == bios::VBE_WINDOW_FN {
        // The window function takes 4F05h's registers (BH 0 set, 1 get; BL window; DX
        // position) without AX.
        ctx.memory
            .write::<u32>(at + 28, (rm.eax & 0xffff_0000) | 0x4f05);
        simulate_rm_int(ctx, 0x10, at);
        let mut out = RmRegs::read(ctx, at);
        out.eax = rm.eax;
        out.write(ctx, at);
        return;
    }
    if run_callback_with(ctx, (rm.cs, rm.ip), at, false) {
        return;
    }
    // The program's own real-mode procedure: interpreted.
    let frame = if iret { Frame::Iret } else { Frame::Far };
    run_rm_code(ctx, at, (rm.cs, rm.ip), frame);
}

/// A real-mode interrupt handler at `cs_ip` (int 1Ch's) that is one of the program's 0303h
/// callbacks: run its procedure as the BIOS's call would, with a call structure of the
/// BIOS's registers (zero) and the interrupted real-mode stack (the BIOS's at 0030:0100h).
/// False if `cs_ip` isn't a callback. `hw`: as a hardware interrupt (call_handler).
pub(super) fn run_callback(ctx: &mut Context, cs_ip: (u16, u16), hw: bool) -> bool {
    let Some(i) = (0..CALLBACKS).find(|&i| callback_address(i) == cs_ip) else {
        return false;
    };
    let Some(Some((_, _, regs_sel, regs_ofs))) = state().callbacks.get(i).copied() else {
        return false;
    };
    let at = runtime::dos::seg_base_of(regs_sel).wrapping_add(regs_ofs);
    if (at as usize).saturating_add(0x32) > ctx.memory.bytes.len() {
        return false;
    }
    if let Some(b) = ctx
        .memory
        .bytes
        .get_mut(at as usize..(at as usize).saturating_add(0x32))
    {
        b.fill(0);
    }
    // The interrupt's frame, as the BIOS's int 08h would leave it for the handler: a return to
    // the BIOS's iret (F000:FF53h) with IF set, on a scratch real-mode stack below the BIOS
    // stubs (F000:FE00h down, unused ROM space). DPMI 0.9 0303h: the callback simulates the
    // iret by popping IP, CS and FLAGS from that stack into the structure.
    const RET: (u16, u16) = (0xf000, 0xff53);
    let (ss, sp) = (0xf000u16, 0xfdfau16); // F000:FE00h less the 6-byte frame
    let frame = (u32::from(ss) << 4).wrapping_add(u32::from(sp));
    let m = &mut ctx.memory;
    m.write::<u16>(frame, RET.1);
    m.write::<u16>(frame.wrapping_add(2), RET.0);
    m.write::<u16>(frame.wrapping_add(4), 0x0202);
    m.write::<u16>(at.wrapping_add(32), 0x0202); // flags: IF
    m.write::<u16>(at.wrapping_add(42), cs_ip.1);
    m.write::<u16>(at.wrapping_add(44), cs_ip.0);
    m.write::<u16>(at.wrapping_add(46), sp);
    m.write::<u16>(at.wrapping_add(48), ss);
    let ran = run_callback_with(ctx, cs_ip, at, hw);
    let back = (
        ctx.memory.read::<u16>(at.wrapping_add(44)),
        ctx.memory.read::<u16>(at.wrapping_add(42)),
    );
    if ran && back != RET {
        super::info_once(format!(
            "int 1Ch callback {:04x}:{:04x} returned to {:04x}:{:04x}, not the BIOS's iret: the chain there isn't run",
            cs_ip.0, cs_ip.1, back.0, back.1
        ));
    }
    ran
}

/// Copy the 50-byte call structure at `from` to `to` (both checked in memory by the caller;
/// one that isn't is left alone).
fn copy_struct(bytes: &mut [u8], from: u32, to: u32) {
    let (f, t) = (from as usize, to as usize);
    let Some(src) = bytes.get(f..f.saturating_add(0x32)).map(<[u8]>::to_vec) else {
        return;
    };
    if let Some(dst) = bytes.get_mut(t..t.saturating_add(0x32)) {
        for (d, s) in dst.iter_mut().zip(src) {
            *d = s;
        }
    }
}

/// real_mode_call's callback case: the callback at `cs_ip` with the call structure at `at`.
fn run_callback_with(ctx: &mut Context, cs_ip: (u16, u16), at: u32, hw: bool) -> bool {
    // The procedure's registers are protected-mode ones, whatever service called it.
    let prev = RM_REGS_AT.swap(0, Ordering::Relaxed);
    let ran = run_callback_inner(ctx, cs_ip, at, hw);
    RM_REGS_AT.store(prev, Ordering::Relaxed);
    ran
}

fn run_callback_inner(ctx: &mut Context, cs_ip: (u16, u16), at: u32, hw: bool) -> bool {
    let rm = RmRegs::read(ctx, at);
    if let Some(i) = (0..CALLBACKS).find(|&i| callback_address(i) == cs_ip) {
        let entry = state().callbacks.get(i).copied().flatten();
        if let Some((sel, ofs, regs_sel, regs_ofs)) = entry {
            // DPMI 0.9 (0303h) enters the procedure with "DS:(E)SI = selector:offset of real mode
            // SS:SP, ES:(E)DI = selector:offset of real mode call structure"; it returns with
            // iret, the results in the structure. Translated flat-DOS code takes DS (and SS, CS)
            // as base 0 (tc codegen gen_addr: only es/fs/gs bases are applied), so a selector
            // for SS with ESI = SP would have it read [esi] at linear SP (issue 540). It gets
            // DS = the flat data selector and ESI = the linear SS:SP instead, the same address
            // either way it is read; and ES:EDI as given when the structure's selector is flat
            // (spec and linear agree), else the flat selector and EDI linear. Both differ from
            // the spec only in the selector:offset split: logged.
            let regs = runtime::dos::seg_base_of(regs_sel).wrapping_add(regs_ofs);
            // Either call structure past the end of memory: a program error, refused (logged)
            // rather than a panic.
            let len = ctx.memory.bytes.len();
            if [at, regs]
                .iter()
                .any(|&a| (a as usize).saturating_add(0x32) > len)
            {
                log::warn!(
                    "DPMI 0301h/0302h callback {i}: call structure at {at:#x} or {regs:#x} past the end of memory"
                );
                fail(ctx, 0x8021);
                return true;
            }
            copy_struct(&mut ctx.memory.bytes, at, regs);
            super::info_once(
                "differs: DPMI 0303h callback: DS:ESI is the flat selector and the linear real-mode SS:SP (DPMI 0.9: a selector for SS and SP), for translated code's base-0 DS"
                    .into(),
            );
            let (es, edi) = if runtime::dos::seg_base_of(regs_sel) == 0 {
                (regs_sel, regs_ofs)
            } else {
                super::info_once(
                    "differs: DPMI 0303h callback: ES:EDI is the flat selector and the structure's linear address (its selector isn't flat)"
                        .into(),
                );
                (SEL_DATA, regs)
            };
            let saved = (ctx.cpu.regs, ctx.cpu.flags);
            ctx.cpu.regs.edi = edi;
            ctx.cpu.regs.esi = u32::from(rm.ss)
                .wrapping_mul(16)
                .wrapping_add(u32::from(rm.sp));
            let _ = sel;
            super::call_handler_with(ctx, ofs, hw, (SEL_DATA, es));
            (ctx.cpu.regs, ctx.cpu.flags) = saved;
            copy_struct(&mut ctx.memory.bytes, regs, at);
            return true;
        }
    }
    false
}

/// Real-mode callbacks (0303h): how many, and where each is (F000:FF00h up, below the BIOS
/// iret at F000:FF53h).
pub const CALLBACKS: usize = 16;

pub fn callback_address(i: usize) -> (u16, u16) {
    (0xf000, 0xff00 + i as u16 * 4)
}

fn clear(ctx: &mut Context, addr: u32, size: u32) {
    ctx.memory.bytes[addr as usize..(addr + size) as usize].fill(0);
}

fn invalidate_dispatch_caches(ctx: &mut Context) {
    ctx.clear_func_cache();
    *ctx.cache.borrow_mut() = Default::default();
}

/// int 21h 48h-4Ah under DOS/4GW: allocate memory in paragraphs; the "segment" is a selector
/// whose base is the block.
pub fn dos_alloc(ctx: &mut Context, paras: u32) -> Option<u16> {
    let size = paras.checked_mul(16)?;
    let (addr, alloc_size) = {
        let mut st = state();
        let addr = st.heap.alloc(size)?;
        let alloc_size = st.heap.size_of(addr).unwrap_or(size);
        (addr, alloc_size)
    };
    clear(ctx, addr, size);
    runtime::note_guest_top(addr + size);
    let mut st = state();
    let Some(sel) = st.selectors.alloc(1) else {
        st.heap.free(addr);
        return None;
    };
    drop(st);
    runtime::dos::set_seg_base(sel, addr);
    runtime::interp_api::add_code_range(addr, addr.saturating_add(alloc_size), false);
    Some(sel)
}

/// int 21h 4Ah on a block from 48h: resize it in place to `paras` paragraphs. Err(Some(max
/// paragraphs)) if it doesn't fit, Err(None) if the selector isn't a block.
pub fn dos_resize(ctx: &mut Context, sel: u16, paras: u32) -> Result<(), Option<u32>> {
    let base = runtime::dos::seg_base_of(sel);
    let mut st = state();
    let old = st.heap.size_of(base).ok_or(None)?;
    let max = st.heap.max_in_place(base).ok_or(None)?;
    match paras.checked_mul(16) {
        Some(size) if st.heap.resize_in_place(base, size) => {
            let new_size = st.heap.size_of(base).unwrap_or(size);
            drop(st);
            if new_size > old {
                runtime::interp_api::add_code_range(
                    base.saturating_add(old),
                    base.saturating_add(new_size),
                    false,
                );
            } else if new_size < old {
                runtime::interp_api::remove_code_range(
                    base.saturating_add(new_size),
                    base.saturating_add(old),
                );
                invalidate_dispatch_caches(ctx);
            }
            runtime::note_guest_top(base + size);
            Ok(())
        }
        _ => Err(Some(max / 16)),
    }
}

pub fn dos_free(ctx: &mut Context, sel: u16) -> bool {
    let base = runtime::dos::seg_base_of(sel);
    let mut st = state();
    let old = st.heap.size_of(base);
    let ok = st.heap.free(base);
    if ok {
        st.selectors.free(sel);
    }
    drop(st);
    if ok && let Some(old) = old {
        runtime::interp_api::remove_code_range(base, base.saturating_add(old));
        invalidate_dispatch_caches(ctx);
    }
    ok
}

pub fn flat_selectors() -> (u16, u16) {
    (SEL_CODE, SEL_DATA)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_huge_requests_fail() {
        let mut a = Arena::new(0x80_0000, 0x380_0000, 0x1000, 0);
        assert_eq!(a.alloc(u32::MAX), None);
        assert_eq!(a.alloc(u32::MAX - 0xffe), None);
        let mut g = Arena::new(0x10000, 0x9f000, 16, 0x1000);
        assert_eq!(g.alloc(u32::MAX - 0x10), None);
        assert_eq!(g.alloc(u32::MAX - 0x1000), None);
        let b = g.alloc(0x100).unwrap();
        assert_eq!(g.resize(b, u32::MAX), None);
        assert_eq!(g.size_of(b), Some(0x100));
        // Ordinary requests still work.
        assert_eq!(a.alloc(1), Some(0x80_0000));
        assert_eq!(a.alloc(0x1001), Some(0x80_1000));
        assert_eq!(a.alloc(0), Some(0x80_3000));
    }

    #[test]
    fn largest_alloc_fits() {
        let mut g = Arena::new(0x10000, 0x9f000, 16, 0x1000);
        // An empty arena: the whole range less one guard.
        assert_eq!(g.largest_free(), 0x8f000);
        assert_eq!(g.largest_alloc(), 0x8e000);
        let n = g.largest_alloc();
        assert!(g.alloc(n + 1).is_none());
        let b = g.alloc(n).unwrap();
        assert_eq!(g.largest_alloc(), 0);
        g.free(b);
        // A gap smaller than the guard: nothing, not an underflow.
        let mut t = Arena::new(0, 0x800, 16, 0x1000);
        assert_eq!(t.largest_alloc(), 0);
        assert!(t.alloc(1).is_none());
        // Every reported size can be allocated, for gaps between blocks too.
        let x = g.alloc(0x3000).unwrap();
        let _y = g.alloc(0x100).unwrap();
        g.free(x);
        let n = g.largest_alloc();
        assert!(g.alloc(n).is_some());
    }

    #[test]
    fn resize_in_place_has_no_side_effects() {
        let mut g = Arena::new(0x10000, 0x20000, 16, 0x1000);
        let a = g.alloc(0x100).unwrap();
        let b = g.alloc(0x100).unwrap();
        let before = g.used.clone();
        // Too big to grow in place (b follows): fails, a stays where it was.
        assert!(!g.resize_in_place(a, 0x2000));
        assert_eq!(g.used, before);
        assert_eq!(g.size_of(a), Some(0x100));
        // The old resize would have moved it.
        assert!(!g.resize_in_place(0x12345, 0x10));
        // Up to the next block's guard fits; shrinking too.
        let max = g.max_in_place(a).unwrap();
        assert_eq!(max, b - 0x1000 - a);
        assert!(g.resize_in_place(a, max));
        assert!(!g.resize_in_place(a, max + 1));
        assert!(g.resize_in_place(a, 0x10));
        assert_eq!(g.size_of(a), Some(0x10));
        assert!(!g.resize_in_place(a, u32::MAX));
        // The last block grows to the end.
        assert_eq!(g.max_in_place(b), Some(0x20000 - b));
    }

    #[test]
    fn selectors_reused() {
        let mut s = Selectors::new();
        // The first ones are as the old bump counter gave them.
        assert_eq!(s.alloc(1), Some(0x207));
        assert_eq!(s.alloc(1), Some(0x20f));
        assert_eq!(s.alloc(3), Some(0x217));
        assert_eq!(s.alloc(1), Some(0x22f));
        // Freed ones come back, lowest first; double frees and unknown selectors fail.
        assert!(s.free(0x20f));
        assert!(!s.free(0x20f));
        assert!(!s.free(0x3f7));
        assert_eq!(s.alloc(1), Some(0x20f));
        // A run needs n free in a row: the gap of 1 at 0x207 is skipped.
        assert!(s.free(0x207));
        assert_eq!(s.alloc(2), Some(0x237));
        assert_eq!(s.alloc(1), Some(0x207));
    }

    #[test]
    fn selectors_fixed_never_handed_out() {
        let mut s = Selectors::new();
        for sel in Selectors::FIXED {
            assert!(!s.free(sel));
        }
        let mut seen = Vec::new();
        while let Some(sel) = s.alloc(1) {
            seen.push(sel >> 3);
        }
        assert_eq!(seen.len(), 8192 - 64);
        for sel in Selectors::FIXED {
            assert!(!seen.contains(&(sel >> 3)));
        }
        // Exhausted: none left, even for 0002h, and a large run fails without overflowing.
        assert_eq!(s.alloc(1), None);
        assert_eq!(s.for_segment(0xa000), None);
        assert!(s.free(0x1ff7));
        assert_eq!(s.alloc(0xffff), None);
        assert_eq!(s.alloc(1), Some(0x1ff7));
    }

    #[test]
    fn selectors_per_segment() {
        let mut s = Selectors::new();
        let (a, new) = s.for_segment(0xa000).unwrap();
        assert!(new);
        assert_eq!(s.for_segment(0xa000), Some((a, false)));
        let (b, _) = s.for_segment(0xb800).unwrap();
        assert_ne!(a, b);
        // Freeing a 0002h selector leaves it (and the cache) as it was.
        assert!(s.free(a));
        assert_ne!(s.alloc(1), Some(a));
        assert_eq!(s.for_segment(0xa000), Some((a, false)));
    }
}
