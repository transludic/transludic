//! Runtime glue for 16-bit real-mode DOS IR-compiled functions (Phase 5E, issues #2852, #3095,
//! #3157).
//!
//! Unlike 32-bit Win32/flat-DOS IR functions, real-mode IR functions:
//! - preserve all guest flags including `DF` across every entry, call, return, and trampoline
//!   bounce (never clearing `DF` or arithmetic flags on entry);
//! - transfer inter-function control (`call`, `callf`, `ret`, `retf`, `iret`, external `jmp`,
//!   `jmpf`, hooked `int`) by updating guest `CS` and the 16-bit `SS:SP` stack and returning the
//!   next linear address `segofs(CS, IP)` to the trampoline;
//! - route divide faults (`div`, `idiv`, `aam 0`) to the guest's `INT 0` IVT handler (#3157);
//! - route SMC byte-check failures (`EXIT_GUARD`) to `interp::real::run_real_miss` so rewritten
//!   16-bit instructions execute in the real-mode interpreter and hand back at a compiled block
//!   head (#3095);
//! - route VGA planar (`0xA0000..0xB0000`) accesses to `vga_planar::{read_bytes, write_bytes}`
//!   when Mode X is active (`tcir_vga_planar_active != 0`).

use std::sync::OnceLock;

use crate::{Context, Flags, segofs};

/// Platform hooks for real-mode IR execution (installed by the `dos` crate in `dos::start`).
pub struct RealHooks {
    /// Software `int n` with the next instruction's 16-bit IP; returns the next linear address
    /// (`segofs(cs, ip)`, or `RETURN_FROM_X86_ADDR16.abs()` on exit) with `ctx.cpu.regs.cs`
    /// updated.
    pub int: fn(&mut Context, u8, u16) -> u32,
    /// `in` of 8, 16, or 32 bits from `port`.
    pub port_in: fn(&mut Context, u16, usize) -> u32,
    /// `out` of 8, 16, or 32 bits to `port`.
    pub port_out: fn(&mut Context, u16, usize, u32),
    /// Divide error `#DE` at `(cs, faulting_ip)` with `next_ip` and `is_zero`; returns
    /// `Some(target_linear)` if delivered to `INT 0`, or `None` to truncate unhandled overflow.
    pub divide_error: fn(&mut Context, u16, u16, bool) -> Option<u32>,
    /// SMC byte-check miss at `(cs, ip)`: runs `run_real_miss` until a compiled head and returns
    /// the resumed linear address with `ctx.cpu.regs.cs` updated.
    pub smc_miss: fn(&mut Context, u16, u16) -> u32,
    /// `hlt` with IF set at `next_ip`: returns true if an interrupt woke it.
    pub hlt: fn(&mut Context, u16) -> bool,
}

static HOOKS: OnceLock<RealHooks> = OnceLock::new();

/// Install the platform's real-mode IR hooks (once per process; later calls are ignored).
pub fn set_hooks(hooks: RealHooks) {
    let _ = HOOKS.set(hooks);
}

#[inline(always)]
fn cpu_ptr(ctx: &mut Context) -> *mut u8 {
    unsafe { (ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) }
}

/// Push flags (with runtime::dos IF), CS, and `ret_ip` onto the 16-bit stack, clear IF and TF,
/// set `CS = seg`, and return `segofs(seg, ofs)`.
pub fn push_ivt_frame(ctx: &mut Context, seg: u16, ofs: u16, ret_ip: u16) -> u32 {
    let flags = (ctx.cpu.flags.bits() & !0x200) | crate::dos::if_bit();
    ctx.push16(flags as u16);
    crate::dos::set_if(false);
    ctx.cpu.flags = Flags::from_bits_retain(ctx.cpu.flags.bits() & !0x100);
    ctx.push16(ctx.cpu.regs.cs);
    ctx.push16(ret_ip);
    ctx.cpu.regs.set_cs(seg);
    segofs(seg, ofs)
}

/// Default `int n` when no `dos` hooks are installed (standalone unit tests): dispatch directly
/// through the IVT in guest memory.
fn default_int(ctx: &mut Context, n: u8, next_ip: u16) -> u32 {
    let v = (n as u32) * 4;
    let ofs = ctx.memory.read::<u16>(v);
    let seg = ctx.memory.read::<u16>(v + 2);
    if (seg, ofs) == (0, 0) || (seg, ofs) == (0xf000, 0xfe00 + n as u16) {
        return segofs(ctx.cpu.regs.cs, next_ip);
    }
    push_ivt_frame(ctx, seg, ofs, next_ip)
}

/// Default `#DE` (`INT 0`) when no `dos` hooks are installed: if IVT[0] points to a handler
/// (neither `0000:0000` nor BIOS `F000:FE00`), deliver `INT 0` with the faulting IP; otherwise
/// fall back to `default_divide_error`.
fn default_real_divide_error(
    ctx: &mut Context,
    faulting_ip: u16,
    next_ip: u16,
    zero: bool,
) -> Option<u32> {
    let ofs = ctx.memory.read::<u16>(0);
    let seg = ctx.memory.read::<u16>(2);
    if (seg, ofs) != (0, 0) && (seg, ofs) != (0xf000, 0xfe00) {
        return Some(push_ivt_frame(ctx, seg, ofs, faulting_ip));
    }
    let cs = ctx.cpu.regs.cs;
    crate::fault::default_divide_error(ctx, segofs(cs, faulting_ip), segofs(cs, next_ip), zero)
}

/// Default `RealHost` for standalone real-mode SMC misses (no `dos` crate): IVT-only interrupts.
struct DefaultRealHost;

impl crate::interp_api::RealHost for DefaultRealHost {
    fn int(&mut self, _: &mut Context, _: u8) -> bool {
        false
    }
}

/// Default SMC miss handback when no `dos` hooks are installed: run `run_real_miss` until a
/// compiled block or function head is reached.
pub fn default_smc_miss(ctx: &mut Context, cs: u16, ip: u16) -> u32 {
    let if_on = crate::dos::interrupts_enabled();
    let mut f = ctx.cpu.flags.bits() & !0x200;
    if if_on {
        f |= 0x200;
    }
    ctx.cpu.flags = Flags::from_bits_retain(f);
    let mut host = DefaultRealHost;
    let (new_cs, new_ip) = crate::interp_api::run_real_miss(
        ctx,
        cs,
        ip,
        &|c, c_cs, c_ip| {
            let a = segofs(c_cs, c_ip);
            c.find_func(a).is_some() || c.find_block(a).is_some()
        },
        &mut host,
        10_000_000,
    )
    .unwrap_or_else(|e| panic!("real-mode SMC miss failed at {cs:04x}:{ip:04x}: {e}"));
    crate::dos::set_if(ctx.cpu.flags.bits() & 0x200 != 0);
    ctx.cpu.regs.set_cs(new_cs);
    segofs(new_cs, new_ip)
}

/// Route an SMC byte-check miss or uncompiled real-mode linear target to `run_real_miss`
/// using the current `CS` (falling back to normalized `seg:ofs` if `linear_pc` lies outside
/// `CS`'s 64 KB window).
#[cold]
#[inline(never)]
pub fn miss_linear(ctx: &mut Context, linear_pc: u32) -> u32 {
    crate::ircount::guard();
    let cs = ctx.cpu.regs.cs;
    let base = (cs as u32) << 4;
    let (use_cs, ip) = if linear_pc >= base && linear_pc - base < 0x1_0000 {
        (cs, (linear_pc - base) as u16)
    } else {
        ((linear_pc >> 4) as u16, (linear_pc & 0xf) as u16)
    };
    match HOOKS.get() {
        Some(h) => (h.smc_miss)(ctx, use_cs, ip),
        None => default_smc_miss(ctx, use_cs, ip),
    }
}

#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
mod entry {
    use super::*;
    use crate::Rep;
    use crate::exit_kind::{
        EXIT_ENTRY, EXIT_GUARD, EXIT_JUMP, EXIT_KEPT, EXIT_NEXT, EXIT_RET, EXIT_UNWIND,
    };
    use crate::tcir::TFn;

    /// Enter a compiled real-mode IR function `t` (owning `func`) at linear address `entry`.
    /// Preserves ALL guest flags including `DF`. Returns the next linear address `segofs(CS, IP)`.
    #[inline(always)]
    pub fn enter(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
        let mem = ctx.memory.base_ptr();
        let st = cpu_ptr(ctx);
        let r = unsafe { t(st, mem, entry) };
        let (kind, pc) = crate::exit_kind::unpack(r);
        match kind {
            EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_KEPT | EXIT_UNWIND => pc,
            EXIT_GUARD => miss_linear(ctx, pc),
            EXIT_ENTRY => {
                crate::note_failure("function-entry", pc);
                panic!("tcir_real: function {func:#x} has no entry at {pc:#x} (exit kind {kind})")
            }
            _ => panic!("tcir_real: function {func:#x}: unexpected exit kind {kind} at {pc:#x}"),
        }
    }

    /// Software `int n` from real-mode IR; returns the next linear address `segofs(CS, IP)`.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_int(st: *mut u8, n: u32, next_ip: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        match HOOKS.get() {
            Some(h) => (h.int)(ctx, n as u8, next_ip as u16),
            None => default_int(ctx, n as u8, next_ip as u16),
        }
    }

    /// Real-mode divide fault (`div`, `idiv`, `aam 0`): delivers `INT 0` with `at_ip` (the
    /// faulting instruction's 16-bit IP) and unchanged registers if hooked, otherwise delegates to
    /// `default_divide_error` (truncating quotient/remainder on unhandled overflow). Returns the
    /// linear address to resume at (`segofs(cs, next_ip)` if continuing in place, or the `INT 0`
    /// handler's linear address).
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_divide_error(
        st: *mut u8,
        at_ip: u32,
        next_ip: u32,
        y: u32,
        op: u32,
    ) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        let handled = match HOOKS.get() {
            Some(h) => (h.divide_error)(ctx, at_ip as u16, next_ip as u16, y == 0),
            None => default_real_divide_error(ctx, at_ip as u16, next_ip as u16, y == 0),
        };
        match handled {
            Some(to) => to,
            None => {
                let size = op & 0xff;
                if size != 0 {
                    let r = &ctx.cpu.regs;
                    let x = (r.get_ax(), r.get_dx_ax(), r.get_edx_eax());
                    let (q, m) = crate::fault::divide_truncated(size, op & 0x100 != 0, x, y);
                    crate::fault::set_quotient(&mut ctx.cpu.regs, size, q, m);
                }
                segofs(ctx.cpu.regs.cs, next_ip as u16)
            }
        }
    }

    /// `in` from `port` of `bits` (8, 16, or 32) width.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_in(st: *mut u8, port: u32, bits: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        if let Some(h) = HOOKS.get() {
            (h.port_in)(ctx, port as u16, bits as usize)
        } else if crate::dos::installed() {
            crate::dos::port_in(ctx, port as u16, bits as usize)
        } else {
            match bits {
                8 => 0xff,
                16 => 0xffff,
                _ => 0xffff_ffff,
            }
        }
    }

    /// `out` of `val` (`bits`: 8, 16, or 32) to `port`.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_out(st: *mut u8, port: u32, bits: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        if let Some(h) = HOOKS.get() {
            (h.port_out)(ctx, port as u16, bits as usize, val);
        } else if crate::dos::installed() {
            crate::dos::port_out(ctx, port as u16, bits as usize, val);
        }
    }

    /// `ins`/`outs` (optional `rep`) in real mode; `how` uses `tcir_dos::STR_*` flags.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_str_io(st: *mut u8, how: u32) {
        use crate::tcir_dos::{STR_ADDR16, STR_DWORD, STR_OUT, STR_REP, STR_SEG, STR_WORD};
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        let one = |ctx: &mut Context| {
            let short = how & STR_ADDR16 != 0;
            let n: u32 = if how & STR_DWORD != 0 {
                4
            } else if how & STR_WORD != 0 {
                2
            } else {
                1
            };
            let port = ctx.cpu.regs.edx as u16;
            let out = how & STR_OUT != 0;
            let full = if out {
                ctx.cpu.regs.esi
            } else {
                ctx.cpu.regs.edi
            };
            let off = if short { full & 0xffff } else { full };
            if out {
                let at = segofs(ctx.get_sreg((how >> STR_SEG) as u8), off as u16);
                let v = match n {
                    4 => ctx.memory.read::<u32>(at),
                    2 => ctx.memory.read::<u16>(at) as u32,
                    _ => ctx.memory.read::<u8>(at) as u32,
                };
                unsafe { tcir_real_out(cpu_ptr(ctx), port as u32, 8 * n, v) };
            } else {
                let v = unsafe { tcir_real_in(cpu_ptr(ctx), port as u32, 8 * n) };
                let at = segofs(ctx.cpu.regs.es, off as u16);
                match n {
                    4 => ctx.memory.write::<u32>(at, v),
                    2 => ctx.memory.write::<u16>(at, v as u16),
                    _ => ctx.memory.write::<u8>(at, v as u8),
                }
            }
            let next = if ctx.cpu.flags.contains(Flags::DF) {
                full.wrapping_sub(n)
            } else {
                full.wrapping_add(n)
            };
            let next = if short {
                full & 0xffff_0000 | next & 0xffff
            } else {
                next
            };
            if out {
                ctx.cpu.regs.esi = next;
            } else {
                ctx.cpu.regs.edi = next;
            }
        };
        if how & STR_REP == 0 {
            one(ctx);
        } else if how & STR_ADDR16 != 0 {
            ctx.rep16(Rep::REP, one);
        } else {
            ctx.rep32(Rep::REP, one);
        }
    }

    /// `hlt` in real mode: waits for the next interrupt when IF is set.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_hlt(st: *mut u8, next_ip: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        if crate::dos::interrupts_enabled()
            && HOOKS.get().is_some_and(|h| (h.hlt)(ctx, next_ip as u16))
        {
            return;
        }
        let at = segofs(ctx.cpu.regs.cs, next_ip as u16);
        crate::note_failure("real-hlt", at);
        panic!(
            "real mode: hlt at {:04x}:{:04x} with interrupts disabled or no halt handler",
            ctx.cpu.regs.cs, next_ip as u16
        );
    }

    /// Loop-head pending interrupt check in real mode.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_real_serve(st: *mut u8) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::interrupt::serve(ctx);
    }

    /// Cold-path VGA planar reads/writes for `0xA0000..0xB0000` when Mode X is active.
    ///
    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_1(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::read_bytes::<1>(addr, 1, &ctx.memory.bytes)[0] as u32
    }

    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_2(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        u16::from_le_bytes(crate::vga_planar::read_bytes::<2>(
            addr,
            2,
            &ctx.memory.bytes,
        )) as u32
    }

    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_4(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        u32::from_le_bytes(crate::vga_planar::read_bytes::<4>(
            addr,
            4,
            &ctx.memory.bytes,
        ))
    }

    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_1(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &[val as u8], &mut ctx.memory.bytes);
    }

    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_2(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &(val as u16).to_le_bytes(), &mut ctx.memory.bytes);
    }

    /// # Safety
    /// `st` must be the CPU pointer passed to the compiled function.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_4(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &val.to_le_bytes(), &mut ctx.memory.bytes);
    }
}

#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
pub use entry::{
    enter, tcir_real_divide_error, tcir_real_hlt, tcir_real_in, tcir_real_int, tcir_real_out,
    tcir_real_serve, tcir_real_str_io, tcir_vga_read_1, tcir_vga_read_2, tcir_vga_read_4,
    tcir_vga_write_1, tcir_vga_write_2, tcir_vga_write_4,
};
