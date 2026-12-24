//! MMX, and the SSE2 integer forms of the same instructions on XMM registers: the runtime's
//! ops are generic over the register (`M64` for MMX, u128 for XMM).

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
        r if r.is_xmm() => format!("ctx.cpu64.xmm[{}]", r as usize - XMM0 as usize),
        _ => unreachable!(),
    }
}

/// An SSE2 form (XMM operands, 128-bit memory) rather than MMX.
fn is_wide(instr: &iced_x86::Instruction) -> bool {
    (0..instr.op_count())
        .any(|n| instr.op_kind(n) == iced_x86::OpKind::Register && instr.op_register(n).is_xmm())
}

impl<'a> CodeGen<'a> {
    /// Operand n as a register value: an MMX register or 64 bits of memory (the runtime's
    /// `M64`), or for the SSE2 forms an XMM register or memory as a u128.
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
                format!("m64({})", codegen::get_mem("u64".into(), addr))
            }
            k => codegen::unsupported(format_args!("MMX/SSE operand kind {k:?} in {instr}")),
        }
    }

    /// Operand n of punpckl*, whose MMX memory form reads only 32 bits.
    fn mmx_get_low(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Memory if !is_wide(instr) => format!("m64_from_u32({})", self.get_op(instr, n)),
            _ => self.mmx_get(instr, n),
        }
    }

    /// A shift count operand, as a u64 (an immediate stays a literal, so range checks fold;
    /// an XMM count is its low 64 bits).
    fn mmx_count(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        match instr.op_kind(n) {
            iced_x86::OpKind::Immediate8 => format!("{:#x}u64", instr.immediate8()),
            _ if is_wide(instr) => format!("({}) as u64", self.mmx_get(instr, n)),
            _ => format!("m64_to_u64({})", self.mmx_get(instr, n)),
        }
    }

    fn mmx_set(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => format!("{} = {};", mmx_reg(instr.op_register(n)), expr),
            Memory => {
                let addr = self.gen_addr(instr);
                if is_wide(instr) {
                    codegen::set_mem("u128".into(), addr, expr)
                } else {
                    codegen::set_mem("u64".into(), addr, format!("m64_to_u64({expr})"))
                }
            }
            _ => unreachable!(),
        }
    }

    pub fn codegen_mmx(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        // The SSE2 forms keep their registers in ctx.cpu64, which only the runtime's x64
        // feature has: without tc --sse they stay untranslated, as the rest of SSE does.
        if is_wide(instr) && !super::sse() {
            return false;
        }
        match instr.mnemonic() {
            // movd moves 32 bits: zero-extended into an MMX register, or its low half out.
            // (The XMM forms of movd/movq are sse.rs's.)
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
            // movntq, the non-temporal store, is a plain one: there's no cache to bypass.
            Movq | Movntq => self.line(self.mmx_set(instr, 0, self.mmx_get(instr, 1))),
            // movdq2q mm, xmm (SSE2): the XMM register's low 64 bits.
            Movdq2q => self.line(format!(
                "{} = m64(ctx.cpu64.xmm[{}] as u64);",
                mmx_reg(instr.op0_register()),
                instr.op1_register() as usize - iced_x86::Register::XMM0 as usize
            )),

            // movq2dq xmm, mm (SSE2): the high 64 bits cleared.
            Movq2dq => self.line(format!(
                "ctx.cpu64.xmm[{}] = m64_to_u64({}) as u128;",
                instr.op0_register() as usize - iced_x86::Register::XMM0 as usize,
                mmx_reg(instr.op1_register())
            )),
            // maskmovq, maskmovdqu [edi]: the bytes the mask selects (runtime ops/string.rs).
            Maskmovq | Maskmovdqu => {
                let reg = |n: u32| {
                    let r = instr.op_register(n);
                    if instr.mnemonic() == Maskmovq {
                        format!("m64_to_u64({}) as u128", mmx_reg(r))
                    } else {
                        format!(
                            "ctx.cpu64.xmm[{}]",
                            r as usize - iced_x86::Register::XMM0 as usize
                        )
                    }
                };
                // The implicit operand's address, as a mod r/m operand [edi]'s in the same
                // segment: fs's base, a flat DOS program's selectors, 16-bit addressing.
                let mut m = iced_x86::Instruction::default();
                m.set_code(iced_x86::Code::Movq_mmm64_mm);
                m.set_op0_kind(iced_x86::OpKind::Memory);
                m.set_op1_register(iced_x86::Register::MM0);
                m.set_memory_base(match instr.op0_kind() {
                    iced_x86::OpKind::MemorySegDI => iced_x86::Register::DI,
                    iced_x86::OpKind::MemorySegRDI => iced_x86::Register::RDI,
                    _ => iced_x86::Register::EDI,
                });
                m.set_segment_prefix(instr.segment_prefix());
                self.line(format!(
                    "ctx.maskmov({}, {}, {}, {});",
                    self.gen_addr(&m),
                    reg(1),
                    reg(2),
                    if instr.mnemonic() == Maskmovq { 8 } else { 16 }
                ));
            }

            // The SSE1 conversions between two singles and an MMX register's two dwords
            // (runtime sse.rs). The XMM side is the low 64 bits; memory is always 64 bits.
            // Only with tc --sse, like the rest of SSE: the XMM registers live in
            // Context::cpu64, which only the x64 runtime has (Galaxy in Deus Ex and UT has these
            // on paths its cpuid check never takes, and must keep the 32-bit runtime).
            Cvttps2pi | Cvtps2pi if codegen::sse() => {
                let round = instr.mnemonic() == Cvtps2pi;
                let src = if instr.op_kind(1) == iced_x86::OpKind::Register {
                    format!("{} as u64", mmx_reg(instr.op_register(1)))
                } else {
                    codegen::get_mem("u64".into(), self.gen_addr(instr))
                };
                let dst = mmx_reg(instr.op_register(0));
                self.line(format!("{dst} = m64(cvtps2pi({src}, {round}));"));
            }
            Cvtpi2ps if codegen::sse() => {
                let src = if instr.op_kind(1) == iced_x86::OpKind::Register {
                    format!("m64_to_u64({})", mmx_reg(instr.op_register(1)))
                } else {
                    codegen::get_mem("u64".into(), self.gen_addr(instr))
                };
                let dst = mmx_reg(instr.op_register(0));
                self.line(format!("{dst} = cvtpi2ps({dst}, {src});"));
            }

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
            | Punpckhdq | Pcmpeqb | Pcmpeqw | Pcmpeqd | Pcmpgtb | Pcmpgtw | Pcmpgtd | Paddq
            | Psubq | Pmuludq | Pmulhuw | Pminub | Pmaxub | Pminsw | Pmaxsw | Pavgb | Pavgw
            | Psadbw | Punpcklqdq | Punpckhqdq => {
                let func = instr_name(instr);
                let expr = format!(
                    "{func}({}, {})",
                    self.mmx_get(instr, 0),
                    self.mmx_get(instr, 1)
                );
                self.line(self.mmx_set(instr, 0, expr));
            }

            // The low unpacks only read 4 bytes of memory (MMX), or 16 (SSE2).
            Punpcklbw | Punpcklwd | Punpckldq => {
                let func = instr_name(instr);
                let expr = format!(
                    "{func}({}, {})",
                    self.mmx_get(instr, 0),
                    self.mmx_get_low(instr, 1)
                );
                self.line(self.mmx_set(instr, 0, expr));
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

            // femms (0f 0e, AMD 3DNow!): emms, but for leaving the registers' contents undefined.
            // Our cpuid reports no 3DNow! (runtime ops/misc.rs cpuid), so only code that doesn't
            // ask reaches a femms; a CPU without 3DNow! raises #UD there (deusex-web issue 3026).
            Emms | Femms => {
                self.line("// no-op");
            }

            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::is_wide;

    fn decode(bytes: &[u8]) -> iced_x86::Instruction {
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode()
    }

    /// The SSE2 integer forms (an XMM operand) are the ones codegen_mmx leaves untranslated
    /// without tc --sse; the MMX forms aren't.
    #[test]
    fn sse2_integer_forms_are_wide() {
        assert!(is_wide(&decode(&[0x66, 0x0f, 0xef, 0xc1]))); // pxor xmm0, xmm1
        assert!(is_wide(&decode(&[0x66, 0x0f, 0x70, 0xc1, 0x1b]))); // pshufd xmm0, xmm1, 1bh
        assert!(is_wide(&decode(&[0xf3, 0x0f, 0x7e, 0x00]))); // movq xmm0, [eax]
        assert!(is_wide(&decode(&[0x66, 0x0f, 0xd6, 0x00]))); // movq [eax], xmm0
        assert!(is_wide(&decode(&[0x66, 0x0f, 0x62, 0x00]))); // punpckldq xmm0, [eax]
        assert!(!is_wide(&decode(&[0x0f, 0xef, 0xc1]))); // pxor mm0, mm1
        assert!(!is_wide(&decode(&[0x0f, 0x6f, 0x00]))); // movq mm0, [eax]
        assert!(!is_wide(&decode(&[0x0f, 0x62, 0x00]))); // punpckldq mm0, [eax]
    }

    fn statement(bytes: &[u8]) -> String {
        super::super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
        let (state, i) = super::super::tests_tcdos::instrs32(bytes);
        let mut cg = super::super::CodeGen::new(&state, false, false, false);
        cg.gen_instr(&i[0]).unwrap();
        // The statement alone: gen_instr heads it with a `// address disassembly` line.
        let code: Vec<&str> = cg
            .buf
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        code.join("\n")
    }

    /// maskmovq, maskmovdqu, movdq2q and movq2dq: the statements the runtime's native tests run
    /// (runtime interp/tests_maskmov.rs), word for word, so those tests cover this codegen.
    #[test]
    fn maskmov_statements() {
        let tested = include_str!("../../../runtime/src/interp/tests_maskmov.rs");
        let edi = "ctx.maskmov(ctx.cpu.regs.edi, ";
        let fs = "ctx.maskmov(ctx.cpu.regs.fs_base.wrapping_add(ctx.cpu.regs.edi), ";
        let forms: [(&[u8], &str); 8] = [
            (&[0x0f, 0xf7, 0xca], edi),                         // maskmovq mm1, mm2
            (&[0x3e, 0x0f, 0xf7, 0xca], edi),                   // ds:
            (&[0x64, 0x0f, 0xf7, 0xca], fs),                    // fs:
            (&[0x66, 0x0f, 0xf7, 0xca], edi),                   // maskmovdqu xmm1, xmm2
            (&[0x3e, 0x66, 0x0f, 0xf7, 0xca], edi),             // ds:
            (&[0x64, 0x66, 0x0f, 0xf7, 0xca], fs),              // fs:
            (&[0xf2, 0x0f, 0xd6, 0xca], "ctx.cpu.mmx.mm1 = "),  // movdq2q mm1, xmm2
            (&[0xf3, 0x0f, 0xd6, 0xca], "ctx.cpu64.xmm[1] = "), // movq2dq xmm1, mm2
        ];
        for (bytes, start) in forms {
            let s = statement(bytes);
            assert!(s.starts_with(start), "{bytes:02x?}: {s}");
            let lines: Vec<&str> = tested.lines().map(str::trim).collect();
            assert!(
                lines.contains(&s.as_str()),
                "{bytes:02x?}: not in the native tests: {s}"
            );
        }
    }
}
