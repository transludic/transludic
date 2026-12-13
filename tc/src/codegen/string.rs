use crate::codegen::{CodeGen, get_reg, instr_name, long_mode};

impl<'a> CodeGen<'a> {
    /// 64-bit code's string instructions: rsi/rdi/rcx, through the runtime's *64 ops with
    /// the element size.
    fn codegen_string64(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        let op = match instr.mnemonic() {
            Movsb | Movsw | Movsd | Movsq => "movs",
            Stosb | Stosw | Stosd | Stosq => "stos",
            Lodsb | Lodsw | Lodsd | Lodsq => "lods",
            Scasb | Scasw | Scasd | Scasq => "scas",
            Cmpsb | Cmpsw | Cmpsd | Cmpsq => "cmps",
            _ => return false,
        };
        let size = instr.memory_size().size();
        let rep = instr.has_rep_prefix() || instr.has_repne_prefix();
        let cond = matches!(op, "scas" | "cmps");
        if !rep {
            self.line(format!("ctx.{op}64({size});"));
        } else if !cond && matches!(op, "movs" | "stos") {
            // Note: repe/repne behaves the same as rep for these instructions.
            self.line(format!("ctx.rep_{op}64({size});"));
        } else {
            let rep = match (cond, instr.has_repe_prefix()) {
                (false, _) => "REP",
                (true, true) => "REPE",
                (true, false) => "REPNE",
            };
            self.line(format!(
                "ctx.rep64(Rep::{rep}, |ctx: &mut Context| ctx.{op}64({size}));"
            ));
        }
        true
    }

    pub fn codegen_string(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        // SSE2's movsd/cmpsd share mnemonics with the string instructions: an XMM operand in
        // any position (`movsd qword [mem], xmm0` has it second) is SSE's.
        if has_xmm_operand(instr) {
            return false;
        }
        if long_mode() {
            return self.codegen_string64(instr);
        }
        match instr.mnemonic() {
            Movsb | Movsw | Movsd => {
                let name = instr_name(instr);
                // Note: repe/repne behaves the same as rep for these instructions,
                if (instr.has_rep_prefix() || instr.has_repne_prefix())
                    && self.module.bitness() == 32
                {
                    let size = instr.memory_size().size();
                    self.line(format!(
                        "ctx.rep_movs32({size}, {});",
                        get_reg(instr.memory_segment())
                    ));
                } else if instr.has_rep_prefix() || instr.has_repne_prefix() {
                    let bitness = self.module.bitness();
                    self.line(format!("let seg = {};", get_reg(instr.memory_segment())));
                    self.line(format!(
                        "ctx.rep{bitness}(Rep::REP, |ctx: &mut Context| ctx.{name}(seg));"
                    ));
                } else {
                    self.line(format!(
                        "ctx.{name}({seg});",
                        seg = get_reg(instr.memory_segment())
                    ));
                }
            }

            Stosb | Stosw | Stosd => {
                let name = instr_name(instr);
                // Note: repe/repne behaves the same as rep for these instructions,
                if (instr.has_rep_prefix() || instr.has_repne_prefix())
                    && self.module.bitness() == 32
                {
                    self.line(format!("ctx.rep_stos32({});", instr.memory_size().size()));
                } else if instr.has_rep_prefix() || instr.has_repne_prefix() {
                    let bitness = self.module.bitness();
                    self.line(format!("ctx.rep{bitness}(Rep::REP, Context::{name});"));
                } else {
                    self.line(format!("ctx.{name}();"));
                }
            }

            Lodsb | Lodsw | Lodsd => {
                let name = instr_name(instr);
                if instr.has_rep_prefix() || instr.has_repne_prefix() {
                    let bitness = self.module.bitness();
                    self.line(format!("let seg = {};", get_reg(instr.memory_segment())));
                    self.line(format!(
                        "ctx.rep{bitness}(Rep::REP, |ctx: &mut Context| ctx.{name}(seg));"
                    ));
                } else {
                    self.line(format!(
                        "ctx.{name}({seg});",
                        seg = get_reg(instr.memory_segment()),
                    ));
                }
            }

            // Careful: cmps/scas use repe, not rep
            Cmpsb | Cmpsw | Cmpsd => {
                let name = instr_name(instr);
                if instr.has_repe_prefix() || instr.has_repne_prefix() {
                    let bitness = self.module.bitness();
                    let rep = if instr.has_repe_prefix() {
                        "REPE"
                    } else {
                        "REPNE"
                    };
                    self.line(format!("let seg = {};", get_reg(instr.memory_segment())));
                    self.line(format!(
                        "ctx.rep{bitness}(Rep::{rep}, |ctx: &mut Context| ctx.{name}(seg));"
                    ));
                } else {
                    self.line(format!(
                        "ctx.{name}({seg});",
                        seg = get_reg(instr.memory_segment()),
                    ));
                };
            }

            // Careful: cmps/scas use repe, not rep
            Scasb | Scasw | Scasd => {
                let name = instr_name(instr);
                if instr.has_repe_prefix() || instr.has_repne_prefix() {
                    let bitness = self.module.bitness();
                    let rep = if instr.has_repe_prefix() {
                        "REPE"
                    } else {
                        "REPNE"
                    };
                    self.line(format!(
                        "ctx.rep{bitness}(Rep::{rep}, |ctx: &mut Context| ctx.{name}());"
                    ));
                } else {
                    self.line(format!("ctx.{name}();",));
                };
            }

            // OUTS/INS in a DOS program (Sam & Max uploads its palette with `rep outsb` to
            // 3C9h): Intel SDM OUTS/OUTSB/OUTSW: the byte or word at ds:esi (segment
            // overridable) goes to port dx, then esi steps by the size (back when DF is set);
            // INS/INSB/INSW: port dx's input to es:edi (no override), edi steps. A rep prefix
            // (repne acts as rep here, as for movs/stos) repeats ecx times. The dword forms
            // stay gaps: the DOS layer has no 32-bit port access.
            Outsb | Outsw | Insb | Insw if self.module.is_dos() || self.module.is_flat_dos() => {
                // The address size (a 67h prefix flips it) picks si/di and cx or esi/edi and ecx
                // (Intel SDM OUTS/INS, REP), not the code's bitness.
                let addr16 = (0..instr.op_count()).any(|n| {
                    matches!(
                        instr.op_kind(n),
                        iced_x86::OpKind::MemorySegSI | iced_x86::OpKind::MemoryESDI
                    )
                });
                let bitness = if addr16 { 16 } else { 32 };
                let word = matches!(instr.mnemonic(), Outsw | Insw);
                // A flat program's ports go through runtime::dos (its hooks reach the DOS
                // layer); a real-mode program's through the dos crate, as `in`/`out` do.
                let flat = self.module.is_flat_dos();
                let (ty, n) = if word { ("u16", 2) } else { ("u8", 1) };
                let (reg, get, set) = match (instr.mnemonic(), bitness) {
                    (Outsb | Outsw, 16) => ("si", "get_si()", "set_si"),
                    (Outsb | Outsw, _) => ("esi", "esi", ""),
                    (_, 16) => ("di", "get_di()", "set_di"),
                    _ => ("edi", "edi", ""),
                };
                let step = |op: &str| {
                    if set.is_empty() {
                        format!("ctx.cpu.regs.{reg} = ctx.cpu.regs.{reg}.{op}({n});")
                    } else {
                        format!("ctx.cpu.regs.{set}(ctx.cpu.regs.{get}.{op}({n}));")
                    }
                };
                let advance = format!(
                    "if ctx.cpu.flags.contains(Flags::DF) {{ {} }} else {{ {} }}",
                    step("wrapping_sub"),
                    step("wrapping_add")
                );
                let body = if matches!(instr.mnemonic(), Outsb | Outsw) {
                    let f = if flat {
                        format!("runtime::dos::port_out(ctx, port, {}, v as u32)", n * 8)
                    } else if word {
                        "::dos::out16(ctx, port, v)".to_string()
                    } else {
                        "::dos::out(ctx, port, v)".to_string()
                    };
                    format!(
                        "let a = ctx.addr(seg, ctx.cpu.regs.{get} as u32); \
                         let v = ctx.memory.read::<{ty}>(a); let port = ctx.cpu.regs.get_dx(); \
                         {f}; {advance}"
                    )
                } else {
                    let f = if flat {
                        format!("runtime::dos::port_in(ctx, port, {}) as {ty}", n * 8)
                    } else if word {
                        "::dos::in16(ctx, port)".to_string()
                    } else {
                        "::dos::in_(ctx, port)".to_string()
                    };
                    format!(
                        "let port = ctx.cpu.regs.get_dx(); let v = {f}; \
                         let a = ctx.addr(seg, ctx.cpu.regs.{get} as u32); \
                         ctx.memory.write::<{ty}>(a, v); {advance}"
                    )
                };
                let sreg = if matches!(instr.mnemonic(), Outsb | Outsw) {
                    instr.memory_segment()
                } else {
                    iced_x86::Register::ES
                };
                // A flat DOS program reads its selectors through get_sreg; decided by the
                // module, not the codegen-wide flag get_reg reads.
                let seg = match super::sreg_index(sreg) {
                    Some(n) if self.module.is_flat_dos() => format!("ctx.get_sreg({n})"),
                    _ => get_reg(sreg),
                };
                self.line(format!("let seg = {seg};"));
                if instr.has_rep_prefix() || instr.has_repne_prefix() {
                    self.line(format!(
                        "ctx.rep{bitness}(Rep::REP, |ctx: &mut Context| {{ {body} }});"
                    ));
                } else {
                    self.line(format!("{{ {body} }}"));
                }
            }

            _ => return false,
        }
        true
    }
}

/// Whether any operand is an XMM register.
fn has_xmm_operand(instr: &iced_x86::Instruction) -> bool {
    (0..instr.op_count())
        .any(|n| instr.op_kind(n) == iced_x86::OpKind::Register && instr.op_register(n).is_xmm())
}

#[cfg(test)]
mod tests {
    use super::has_xmm_operand;

    fn decode(bytes: &[u8]) -> iced_x86::Instruction {
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode()
    }

    /// SSE2's movsd/cmpsd, whichever operand is the XMM register, aren't string instructions.
    #[test]
    fn sse2_movsd_is_not_a_string_op() {
        assert!(has_xmm_operand(&decode(&[0xf2, 0x0f, 0x11, 0x00]))); // movsd [eax], xmm0
        assert!(has_xmm_operand(&decode(&[0xf2, 0x0f, 0x10, 0x00]))); // movsd xmm0, [eax]
        assert!(has_xmm_operand(&decode(&[0xf2, 0x0f, 0xc2, 0xc1, 0x01]))); // cmpltsd xmm0, xmm1
        assert!(!has_xmm_operand(&decode(&[0xa5]))); // movsd (string)
        assert!(!has_xmm_operand(&decode(&[0xf3, 0xa5]))); // rep movsd
        assert!(!has_xmm_operand(&decode(&[0xa7]))); // cmpsd (string)
    }
}
