//! MMX, and the SSE2 integer forms of the same instructions on XMM registers: the runtime's
//! ops are generic over the register width (u64 or u128).

use crate::codegen::{self, CodeGen, instr_name};

fn is_mmx_reg(reg: iced_x86::Register) -> bool {
    use iced_x86::Register::*;
    matches!(reg, MM0 | MM1 | MM2 | MM3 | MM4 | MM5 | MM6 | MM7)
}

fn mmx_reg(reg: iced_x86::Register) -> String {
    use iced_x86::Register::*;
    match reg {
        MM0 => "ctx.cpu.mmx.mm0".into(),
        MM1 => "ctx.cpu.mmx.mm1".into(),
        MM2 => "ctx.cpu.mmx.mm2".into(),
        MM3 => "ctx.cpu.mmx.mm3".into(),
        MM4 => "ctx.cpu.mmx.mm4".into(),
        MM5 => "ctx.cpu.mmx.mm5".into(),
        MM6 => "ctx.cpu.mmx.mm6".into(),
        MM7 => "ctx.cpu.mmx.mm7".into(),
        r if r.is_xmm() => format!("ctx.cpu.xmm[{}]", r as usize - XMM0 as usize),
        _ => unreachable!(),
    }
}

/// An SSE2 form (XMM operands, 128-bit memory) rather than MMX.
fn is_wide(instr: &iced_x86::Instruction) -> bool {
    (0..instr.op_count())
        .any(|n| instr.op_kind(n) == iced_x86::OpKind::Register && instr.op_register(n).is_xmm())
}

impl<'a> CodeGen<'a> {
    fn mmx_get(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => mmx_reg(instr.op_register(n)),
            Memory => {
                let addr = self.gen_addr(instr);
                if is_wide(instr) {
                    // m128, or the 64/32/16-bit memory of some forms, as a u128.
                    let size = instr.memory_size().size() * 8;
                    let v = codegen::get_mem(format!("u{size}"), addr);
                    return if size == 128 {
                        v
                    } else {
                        format!("({v} as u128)")
                    };
                }
                let size = codegen::mem_size(instr);
                codegen::get_mem(format!("u{size}"), addr)
            }
            Immediate8 => format!("{:#x}u64", instr.immediate8()),
            k => todo!("{k:?}"),
        }
    }

    fn mmx_get_32(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        if matches!(instr.op_kind(n), Register) {
            let reg = instr.op_register(n);
            if is_mmx_reg(reg) {
                return format!("{} as u32", mmx_reg(instr.op_register(n)));
            }
        }
        self.get_op(instr, n)
    }

    fn mmx_set(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => format!("{} = {};", mmx_reg(instr.op_register(n)), expr),
            Memory => {
                let addr = self.gen_addr(instr);
                let typ = if is_wide(instr) { "u128" } else { "u64" };
                codegen::set_mem(typ.into(), addr, expr)
            }
            _ => unreachable!(),
        }
    }

    fn mmx_set_32(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        if matches!(instr.op_kind(n), Register) {
            let reg = instr.op_register(n);
            if is_mmx_reg(reg) {
                return format!("{} = {} as u64;", mmx_reg(reg), expr);
            }
        }
        self.set_op(instr, n, expr)
    }

    pub fn codegen_mmx(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            Movd => self.line(self.mmx_set_32(instr, 0, self.mmx_get_32(instr, 1))),
            Movq => self.line(self.mmx_set(instr, 0, self.mmx_get(instr, 1))),

            Pxor | Pand | Por | Pandn => {
                let (a, b) = (self.mmx_get(instr, 0), self.mmx_get(instr, 1));
                let expr = match instr.mnemonic() {
                    Pxor => format!("{a} ^ {b}"),
                    Pand => format!("{a} & {b}"),
                    Por => format!("{a} | {b}"),
                    _ => format!("!{a} & {b}"),
                };
                self.line(self.mmx_set(instr, 0, expr));
            }

            // Binary operations, all implemented with same name as mnemonic.
            Paddsb | Paddsw | Paddusb | Pmullw | Pmulhw | Packuswb | Psubusb | Psubw | Paddb
            | Paddw | Paddd | Paddusw | Psubb | Psubd | Psubsb | Psubsw | Psubusw | Pmaddwd
            | Packsswb | Packssdw | Punpckhbw | Punpckhwd | Punpckhdq | Pcmpeqb | Pcmpeqw
            | Pcmpeqd | Pcmpgtb | Pcmpgtw | Pcmpgtd | Paddq | Psubq | Pmuludq | Pmulhuw
            | Pminub | Pmaxub | Pminsw | Pmaxsw | Pavgb | Pavgw | Psadbw | Punpcklqdq
            | Punpckhqdq => {
                let func = instr_name(instr);
                self.line(self.mmx_set(
                    instr,
                    0,
                    format!(
                        "{func}({}, {})",
                        self.mmx_get(instr, 0),
                        self.mmx_get(instr, 1)
                    ),
                ));
            }

            // Shifts by a count: the count is 64 bits (the low half of an XMM source).
            Psrlw | Psraw | Psllw | Pslld | Psllq | Psrld | Psrlq | Psrad => {
                let func = instr_name(instr);
                let mut count = self.mmx_get(instr, 1);
                if is_wide(instr) && instr.op_kind(1) != iced_x86::OpKind::Immediate8 {
                    count = format!("({count}) as u64");
                }
                self.line(self.mmx_set(
                    instr,
                    0,
                    format!("{func}({}, {count})", self.mmx_get(instr, 0)),
                ));
            }

            // The low unpacks only read 4 bytes of memory (MMX), or 16 (SSE2).
            Punpcklbw | Punpcklwd | Punpckldq => {
                let func = instr_name(instr);
                let (a, b) = if is_wide(instr) {
                    (self.mmx_get(instr, 0), self.mmx_get(instr, 1))
                } else {
                    (self.mmx_get_32(instr, 0), self.mmx_get_32(instr, 1))
                };
                self.line(self.mmx_set(instr, 0, format!("{func}({a}, {b})")));
            }

            // Shuffles and byte shifts with an immediate.
            Pshufd | Pshuflw | Pshufhw | Pshufw => {
                let func = instr_name(instr);
                let src = self.mmx_get(instr, 1);
                let imm = instr.immediate8();
                self.line(self.mmx_set(instr, 0, format!("{func}({src}, {imm:#x})")));
            }
            Psrldq | Pslldq => {
                let func = instr_name(instr);
                let (x, imm) = (self.mmx_get(instr, 0), instr.immediate8());
                self.line(self.mmx_set(instr, 0, format!("{func}({x}, {imm:#x})")));
            }
            Pinsrw => {
                let (x, imm) = (self.mmx_get(instr, 0), instr.immediate8());
                let v = self.get_op(instr, 1);
                self.line(self.mmx_set(instr, 0, format!("pinsrw({x}, ({v}) as u32, {imm:#x})")));
            }
            // To a general register.
            Pextrw | Pmovmskb => {
                let func = instr_name(instr);
                let size = codegen::op_size(instr, 0);
                let src = self.mmx_get(instr, 1);
                let args = if instr.mnemonic() == Pextrw {
                    format!("{src}, {:#x}", instr.immediate8())
                } else {
                    src
                };
                self.line(self.set_op(instr, 0, format!("{func}({args}) as u{size}")));
            }

            Emms => {
                self.line("// no-op");
            }

            _ => return false,
        }
        true
    }
}
