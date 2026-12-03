use crate::codegen::{self, CodeGen, instr_name};

fn is_mmx_reg(reg: iced_x86::Register) -> bool {
    use iced_x86::Register::*;
    matches!(reg, MM0 | MM1 | MM2 | MM3 | MM4 | MM5 | MM6 | MM7)
}

fn is_mmx_operand(instr: &iced_x86::Instruction, n: u32) -> bool {
    instr.op_kind(n) == iced_x86::OpKind::Register && is_mmx_reg(instr.op_register(n))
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
        _ => unreachable!(),
    }
}

impl<'a> CodeGen<'a> {
    /// Operand n as a register value (the runtime's `M64`): an MMX register or 64 bits of memory.
    fn mmx_get(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => mmx_reg(instr.op_register(n)),
            Memory => {
                let addr = self.gen_addr(instr);
                format!("m64({})", codegen::get_mem("u64".into(), addr))
            }
            k => todo!("{k:?}"),
        }
    }

    /// Operand n of punpckl*, whose memory form reads only 32 bits.
    fn mmx_get_low(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Memory => format!("m64_from_u32({})", self.get_op(instr, n)),
            _ => self.mmx_get(instr, n),
        }
    }

    /// A shift count operand, as a u64 (an immediate stays a literal, so range checks fold).
    fn mmx_count(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        match instr.op_kind(n) {
            iced_x86::OpKind::Immediate8 => format!("{:#x}u64", instr.immediate8()),
            _ => format!("m64_to_u64({})", self.mmx_get(instr, n)),
        }
    }

    fn mmx_set(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => format!("{} = {};", mmx_reg(instr.op_register(n)), expr),
            Memory => {
                let addr = self.gen_addr(instr);
                codegen::set_mem("u64".into(), addr, format!("m64_to_u64({expr})"))
            }
            _ => unreachable!(),
        }
    }

    pub fn codegen_mmx(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            // movd moves 32 bits: zero-extended into an MMX register, or its low half out.
            Movd => {
                let line = if is_mmx_operand(instr, 0) {
                    let src = self.get_op(instr, 1);
                    format!("{} = m64_from_u32({src});", mmx_reg(instr.op_register(0)))
                } else {
                    let src = mmx_reg(instr.op_register(1));
                    self.set_op(instr, 0, format!("m64_to_u32({src})"))
                };
                self.line(line);
            }
            Movq => self.line(self.mmx_set(instr, 0, self.mmx_get(instr, 1))),

            // Shifts by an immediate or a register/memory count.
            Psllw | Pslld | Psllq | Psrlw | Psrld | Psrlq | Psraw | Psrad => {
                let func = instr_name(instr);
                let expr = format!(
                    "{func}({}, {})",
                    self.mmx_get(instr, 0),
                    self.mmx_count(instr, 1)
                );
                self.line(self.mmx_set(instr, 0, expr));
            }

            // Binary operations, all implemented with same name as mnemonic.
            Pxor | Pand | Por | Pandn | Paddsb | Paddsw | Paddusb | Pmullw | Pmulhw | Packuswb
            | Psubusb | Psubw | Paddb | Paddw | Paddd | Paddusw | Psubb | Psubd | Psubsb
            | Psubsw | Psubusw | Pmaddwd | Packsswb | Packssdw | Punpckhbw | Punpckhwd
            | Punpckhdq | Pcmpeqb | Pcmpeqw | Pcmpeqd | Pcmpgtb | Pcmpgtw | Pcmpgtd => {
                let func = instr_name(instr);
                let expr = format!(
                    "{func}({}, {})",
                    self.mmx_get(instr, 0),
                    self.mmx_get(instr, 1)
                );
                self.line(self.mmx_set(instr, 0, expr));
            }

            // The low unpacks only read 4 bytes of memory.
            Punpcklbw | Punpcklwd | Punpckldq => {
                let func = instr_name(instr);
                let expr = format!(
                    "{func}({}, {})",
                    self.mmx_get(instr, 0),
                    self.mmx_get_low(instr, 1)
                );
                self.line(self.mmx_set(instr, 0, expr));
            }

            Emms => {
                self.line("// no-op");
            }

            _ => return false,
        }
        true
    }
}
