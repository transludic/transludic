//! What a flat DOS program's IR-compiled code calls (theseus-jit's Op::Dos, front_dos.rs): one C
//! entry, whose `id` says what to do. Rust mode's generated code calls the same functions
//! (runtime::dos, runtime::interrupt), so both modes deliver software interrupts, port I/O and
//! the interrupt flag the same way.

/// `int a`; b is the next instruction's address.
pub const INT: u32 = 0;
/// At a loop's head with an interrupt requested: serve it (runtime::interrupt).
pub const SERVE: u32 = 1;
/// `in` from port a, b bits wide: the value read.
pub const IN: u32 = 2;
/// `out` of b to port a.
pub const OUT8: u32 = 3;
pub const OUT16: u32 = 4;
pub const OUT32: u32 = 5;
/// ins and outs, with a rep prefix the whole instruction: a's bits are STR_*, the segment
/// register of outs's source (Context::get_sreg's number) from STR_SEG up.
pub const STR_IO: u32 = 6;
/// cli at address a, and sti.
pub const CLI: u32 = 7;
pub const STI: u32 = 8;
/// The interrupt flag as its eflags bit (0x200), for pushf and pushfd.
pub const IF_BIT: u32 = 9;
/// popf and popfd at address b: the interrupt flag is a's bit 9.
pub const SET_IF: u32 = 10;
/// lar and lsl for selector a (dos::accessible_descriptor): for LAR, b != 0 applies LSL's
/// stricter system-descriptor type list; returns the rights (never 0 when valid) or 0 when
/// invalid/inaccessible; for LSL, returns the limit or 0 when invalid/inaccessible.
pub const LAR: u32 = 11;
pub const LSL: u32 = 12;
/// From here up, by `STOPS`' index: the system instruction at address a, in function b, which
/// no program can run here. Doesn't return.
pub const STOP: u32 = 0x100;

/// The system instructions a flat DOS program stops at, each with what a ring 3 program under
/// a DPMI host gets there. The compiled code reports and stops: no interpreter has an arm for
/// them either.
pub const STOPS: &[(&str, &str)] = &[
    // Intel SDM vol. 2A MOV (Move to/from Control Registers), vol. 2A MOV (Debug Registers):
    // #GP(0) if the current privilege level is not 0. Our DPMI host's selectors are ring 3's
    // (dos dpmi.rs), as a DPMI host with protection gives its clients, so this faults there.
    ("mov to or from a control, debug or test register", FAULTS),
    // The same #GP(0) (Intel SDM vol. 2A CLTS, HLT, INVD, INVLPG, LGDT/LIDT, LLDT, LMSW, LTR,
    // vol. 2B WBINVD).
    ("clts", FAULTS),
    ("invd", FAULTS),
    ("wbinvd", FAULTS),
    ("invlpg", FAULTS),
    ("lgdt", FAULTS),
    ("lidt", FAULTS),
    ("lldt", FAULTS),
    ("lmsw", FAULTS),
    ("ltr", FAULTS),
    // These don't fault at ring 3 (Intel SDM vol. 2B SGDT, SIDT, SLDT, STR, without
    // CR4.UMIP, newer than any DOS program): they store the host's tables, which don't exist
    // here.
    ("sgdt", TABLES),
    ("sidt", TABLES),
    ("sldt", TABLES),
    ("str", TABLES),
];
const FAULTS: &str = "a general protection fault outside ring 0";
const TABLES: &str = "it stores the address of a system table that doesn't exist here";

pub const STR_OUT: u32 = 1;
pub const STR_WORD: u32 = 2;
pub const STR_REP: u32 = 4;
/// 16-bit addressing (a 67h prefix): si or di, and cx.
pub const STR_ADDR16: u32 = 8;
/// Doublewords (insd, outsd).
pub const STR_DWORD: u32 = 16;
pub const STR_SEG: u32 = 8;

#[cfg(not(feature = "null_page_check"))]
mod entry {
    use super::*;
    use crate::{Context, Flags, Rep, dos, interrupt};

    /// # Safety
    /// `st` is the CPU pointer the calling compiled function was given (tcir::ctx_of), with the
    /// state `id` reads or changes stored in it: all of it for INT, SERVE and STR_IO, whose
    /// handlers may do anything.
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_dos(st: *mut u8, id: u32, a: u32, b: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        // `tcir_dos` has no `catch_callback_jump` catcher (and `deliver_pending` / hardware
        // interrupt handlers cannot be unwound through), so suspend any outer
        // `callback_unwind_depth` across the DOS call.
        #[cfg(not(target_family = "wasm"))]
        struct SuspendCallbackUnwind(*mut u32, u32);
        #[cfg(not(target_family = "wasm"))]
        impl Drop for SuspendCallbackUnwind {
            #[inline(always)]
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        #[cfg(not(target_family = "wasm"))]
        let _suspend = {
            let prev = ctx.callback_unwind_depth;
            ctx.callback_unwind_depth = 0;
            SuspendCallbackUnwind(&raw mut ctx.callback_unwind_depth, prev)
        };
        match id {
            INT => dos::int(ctx, a as u8, b),
            SERVE => interrupt::serve(ctx),
            IN => return dos::port_in(ctx, a as u16, b as usize),
            OUT8 => dos::port_out(ctx, a as u16, 8, b),
            OUT16 => dos::port_out(ctx, a as u16, 16, b),
            OUT32 => dos::port_out(ctx, a as u16, 32, b),
            STR_IO if a & STR_REP == 0 => string_io(ctx, a),
            STR_IO if a & STR_ADDR16 != 0 => ctx.rep16(Rep::REP, |ctx| string_io(ctx, a)),
            STR_IO => ctx.rep32(Rep::REP, |ctx| string_io(ctx, a)),
            CLI => dos::set_if_at(false, a),
            STI => dos::set_if(true),
            IF_BIT => return dos::if_bit(),
            SET_IF => dos::set_if_at(a & 0x200 != 0, b),
            LAR => return dos::accessible_descriptor(a as u16, b != 0).map_or(0, |d| d.rights),
            LSL => return dos::accessible_descriptor(a as u16, true).map_or(0, |d| d.limit),
            _ if id >= STOP => stop(id - STOP, a, b),
            _ => unreachable!("tcir_dos: unknown operation {id}"),
        }
        0
    }

    /// A system instruction (`STOPS`): the log and the failure report name it, its address and
    /// its function.
    #[cold]
    fn stop(which: u32, at: u32, func: u32) -> ! {
        let (name, why) = STOPS
            .get(which as usize)
            .copied()
            .unwrap_or(("a system instruction", ""));
        let what = format!("dos: {name} at {at:#x} in function {func:#x}: {why}");
        log::error!("{what}");
        crate::note_failure("dos-system-instruction", at);
        panic!("{what}");
    }

    /// One element of ins or outs (Intel SDM vol. 2A INS, vol. 2B OUTS): between dx's port and
    /// es:edi or seg:esi, then the register on by its size, down with DF set.
    fn string_io(ctx: &mut Context, how: u32) {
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
            let at = ctx.addr(ctx.get_sreg((how >> STR_SEG) as u8), off);
            let v = match n {
                4 => ctx.memory.read::<u32>(at),
                2 => ctx.memory.read::<u16>(at) as u32,
                _ => ctx.memory.read::<u8>(at) as u32,
            };
            dos::port_out(ctx, port, 8 * n as usize, v);
        } else {
            let v = dos::port_in(ctx, port, 8 * n as usize);
            let at = ctx.addr(ctx.cpu.regs.es, off);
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
    }

    /// Cold-path VGA planar (Mode X) 1-, 2-, and 4-byte reads and writes for flat-DOS IR
    /// modules translated with `--vga-planar` (issue #2852). Dispatches byte-by-byte through
    /// `vga_planar::{read_bytes, write_bytes}`, matching `Memory::{read, write}`.
    ///
    /// # Safety
    /// `st` is the CPU pointer the calling compiled function was given (`tcir::ctx_of`).
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_1(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        let [b] = crate::vga_planar::read_bytes::<1>(addr, 1, ctx.memory.bytes);
        b as u32
    }

    /// # Safety
    /// As for `tcir_vga_read_1`.
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_2(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        let b = crate::vga_planar::read_bytes::<2>(addr, 2, ctx.memory.bytes);
        u16::from_le_bytes(b) as u32
    }

    /// # Safety
    /// As for `tcir_vga_read_1`.
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_read_4(st: *mut u8, addr: u32) -> u32 {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        let b = crate::vga_planar::read_bytes::<4>(addr, 4, ctx.memory.bytes);
        u32::from_le_bytes(b)
    }

    /// # Safety
    /// As for `tcir_vga_read_1`.
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_1(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &[val as u8], ctx.memory.bytes);
    }

    /// # Safety
    /// As for `tcir_vga_read_1`.
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_2(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &(val as u16).to_le_bytes(), ctx.memory.bytes);
    }

    /// # Safety
    /// As for `tcir_vga_read_1`.
    #[cold]
    #[unsafe(no_mangle)]
    pub unsafe extern "C-unwind" fn tcir_vga_write_4(st: *mut u8, addr: u32, val: u32) {
        let ctx = unsafe { crate::tcir::ctx_of(st) };
        crate::vga_planar::write_bytes(addr, &val.to_le_bytes(), ctx.memory.bytes);
    }
}
#[cfg(not(feature = "null_page_check"))]
pub use entry::{
    tcir_dos, tcir_vga_read_1, tcir_vga_read_2, tcir_vga_read_4, tcir_vga_write_1,
    tcir_vga_write_2, tcir_vga_write_4,
};
