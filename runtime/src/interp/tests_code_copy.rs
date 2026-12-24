//! `rep movs` that runs element by element over copied code (issue 2939). A routine is copied
//! into a buffer and called there, then overwritten by a copy that can't be done in bulk: the next
//! call runs the new bytes, not the first routine's translation. Expected values: the bytes MOVS
//! leaves (Intel SDM vol. 2B, MOVS/MOVSB/MOVSW/MOVSD/MOVSQ: with DF set ESI and EDI go down by
//! the element's size after each element) and what they decode to.

use super::tests::{context, run_code, serial};
use crate::Context;
use crate::flags::Flags;

const DATA: u32 = 0x30000;
/// `mov edx, 9; ret`, the program's function at 0x20100 (tests.rs's TAIL2).
const NINE: (u32, u32) = (0x20100, 6);
/// `mov edx, 5; ret`, padded with nops.
const FIVE: [u8; 8] = [0xba, 5, 0, 0, 0, 0xc3, 0x90, 0x90];

/// NINE copied to `buf` with a forward `rep movsb` and called there, then `overwrite`: edx after
/// one more call into `buf`, from 0x77.
fn call_after(buf: u32, overwrite: impl FnOnce(&mut Context)) -> u32 {
    // mov eax, buf; call eax; ret
    let mut code = vec![0xb8];
    code.extend_from_slice(&buf.to_le_bytes());
    code.extend_from_slice(&[0xff, 0xd0, 0xc3]);
    let mut ctx = context(&code);
    ctx.memory[DATA..][..FIVE.len()].copy_from_slice(&FIVE);
    let r = &mut ctx.cpu.regs;
    (r.esi, r.edi, r.ecx) = (NINE.0, buf, NINE.1);
    ctx.rep_movs32(1, 0);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.edx, 9, "{buf:#x}: the copy itself");
    overwrite(&mut ctx);
    ctx.cpu.flags.remove(Flags::DF);
    ctx.cpu.regs.edx = 0x77;
    run_code(&mut ctx);
    ctx.cpu.regs.edx
}

#[test]
fn backward_copy_over_copied_code() {
    let _serial = serial();
    for (buf, size, bytes) in [(0x41000u32, 1, 6), (0x41100, 2, 6), (0x41200, 4, 8)] {
        let edx = call_after(buf, |ctx| {
            ctx.cpu.flags.insert(Flags::DF);
            let r = &mut ctx.cpu.regs;
            r.esi = DATA + bytes - size;
            r.edi = buf + bytes - size;
            r.ecx = bytes / size;
            ctx.rep_movs32(size, 0);
            assert_eq!(ctx.memory[buf..][..6], FIVE[..6], "element size {size}");
        });
        assert_eq!(edx, 5, "element size {size}");
    }
}

/// The LZ idiom: each byte copied is the one just written, so the whole buffer takes the byte
/// before it (0xc3, `ret`): edx is left alone.
#[test]
fn smearing_copy_over_copied_code() {
    let _serial = serial();
    let buf = 0x41300;
    let edx = call_after(buf, |ctx| {
        ctx.memory.write::<u8>(buf - 1, 0xc3);
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.ecx) = (buf - 1, buf, 6);
        ctx.rep_movs32(1, 0);
        assert_eq!(ctx.memory[buf..][..6], [0xc3; 6]);
    });
    assert_eq!(edx, 0x77);
}

#[cfg(feature = "x64")]
#[test]
fn backward_copy_over_copied_code_in_64_bit_code() {
    let _serial = serial();
    for (buf, size, bytes) in [(0x41400u32, 1, 6), (0x41500, 8, 8)] {
        let edx = call_after(buf, |ctx| {
            ctx.cpu.flags.insert(Flags::DF);
            let r = &mut ctx.cpu64.regs;
            r.rsi = u64::from(DATA + bytes - size);
            r.rdi = u64::from(buf + bytes - size);
            r.rcx = u64::from(bytes / size);
            ctx.rep_movs64(size);
            assert_eq!(ctx.memory[buf..][..6], FIVE[..6], "element size {size}");
        });
        assert_eq!(edx, 5, "element size {size}");
    }
}
