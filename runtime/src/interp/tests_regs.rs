//! reg_get/reg_set on every general register form (8, 16 and 32 bits) and the segment
//! registers: an 8- or 16-bit write keeps the rest of its 32-bit register (Intel SDM vol. 1
//! 3.4.1 "General-Purpose Registers", Figure 3-5: AL is bits 0-7 of EAX, AH bits 8-15, AX
//! bits 0-15).

use super::isa::{reg_get, reg_set};
use iced_x86::Register::{self, *};

const R32: [Register; 8] = [EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI];
const R16: [Register; 8] = [AX, CX, DX, BX, SP, BP, SI, DI];
const R8L: [Register; 4] = [AL, CL, DL, BL];
const R8H: [Register; 4] = [AH, CH, DH, BH];

fn fill(ctx: &mut crate::Context) {
    for (k, &r) in R32.iter().enumerate() {
        reg_set(ctx, r, 0x1122_3344 + 0x0101_0101 * k as u32);
    }
}

#[test]
fn general_registers() {
    let mut ctx = crate::test_context();
    fill(&mut ctx);
    let g = ctx.cpu.regs.clone();
    let fields = [g.eax, g.ecx, g.edx, g.ebx, g.esp, g.ebp, g.esi, g.edi];
    for (k, &v) in fields.iter().enumerate() {
        assert_eq!(v, 0x1122_3344 + 0x0101_0101 * k as u32, "{:?}", R32[k]);
        assert_eq!(reg_get(&ctx, R32[k]), v);
        assert_eq!(reg_get(&ctx, R16[k]), v & 0xffff);
        if k < 4 {
            assert_eq!(reg_get(&ctx, R8L[k]), v & 0xff);
            assert_eq!(reg_get(&ctx, R8H[k]), (v >> 8) & 0xff);
        }
    }
    for k in 0..8 {
        fill(&mut ctx);
        let v = reg_get(&ctx, R32[k]);
        reg_set(&mut ctx, R16[k], 0xabcd_9876);
        assert_eq!(reg_get(&ctx, R32[k]), v & 0xffff_0000 | 0x9876);
        if k < 4 {
            fill(&mut ctx);
            reg_set(&mut ctx, R8L[k], 0x1ff);
            assert_eq!(reg_get(&ctx, R32[k]), v & 0xffff_ff00 | 0xff);
            fill(&mut ctx);
            reg_set(&mut ctx, R8H[k], 0x1a5);
            assert_eq!(reg_get(&ctx, R32[k]), v & 0xffff_00ff | 0xa500);
        }
        // The other registers are untouched.
        for j in (0..8).filter(|&j| j != k) {
            assert_eq!(reg_get(&ctx, R32[j]), 0x1122_3344 + 0x0101_0101 * j as u32);
        }
    }
}

#[test]
fn segment_registers() {
    let mut ctx = crate::test_context();
    for (k, &r) in [ES, CS, SS, DS, FS, GS].iter().enumerate() {
        reg_set(&mut ctx, r, 0x1_0010 + k as u32);
        assert_eq!(reg_get(&ctx, r), 0x0010 + k as u32);
    }
}
