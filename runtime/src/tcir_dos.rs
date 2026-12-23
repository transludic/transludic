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

pub const STR_OUT: u32 = 1;
pub const STR_WORD: u32 = 2;
pub const STR_REP: u32 = 4;
/// 16-bit addressing (a 67h prefix): si or di, and cx.
pub const STR_ADDR16: u32 = 8;
pub const STR_SEG: u32 = 8;

#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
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
            _ => unreachable!("tcir_dos: unknown operation {id}"),
        }
        0
    }

    /// One element of ins or outs (Intel SDM vol. 2A INS, vol. 2B OUTS): between dx's port and
    /// es:edi or seg:esi, then the register on by its size, down with DF set.
    fn string_io(ctx: &mut Context, how: u32) {
        let short = how & STR_ADDR16 != 0;
        let n: u32 = if how & STR_WORD != 0 { 2 } else { 1 };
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
            let v = if n == 2 {
                ctx.memory.read::<u16>(at) as u32
            } else {
                ctx.memory.read::<u8>(at) as u32
            };
            dos::port_out(ctx, port, 8 * n as usize, v);
        } else {
            let v = dos::port_in(ctx, port, 8 * n as usize);
            let at = ctx.addr(ctx.cpu.regs.es, off);
            if n == 2 {
                ctx.memory.write::<u16>(at, v as u16);
            } else {
                ctx.memory.write::<u8>(at, v as u8);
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
}
#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
pub use entry::tcir_dos;
