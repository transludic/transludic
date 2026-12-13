use crate::codegen::{CodeGen, get_reg, instr_name, long_mode, op_size, set_reg};

/// The accumulator and its high half (al/ah, ax/dx, eax/edx, rax/rdx) for one-operand
/// mul/imul/div/idiv of `size` bits.
fn acc_pair(size: usize) -> (iced_x86::Register, iced_x86::Register) {
    use iced_x86::Register::*;
    match size {
        8 => (AL, AH),
        16 => (AX, DX),
        32 => (EAX, EDX),
        64 => (RAX, RDX),
        _ => unreachable!(),
    }
}

impl<'a> CodeGen<'a> {
    /// 64-bit code: one-operand mul, imul (`imul` is the runtime's imul1_N), div and idiv
    /// on the accumulator pair, through the register helpers (so 32-bit halves zero-extend).
    /// 32-bit code keeps the forms below, written against eax/edx directly.
    fn codegen_muldiv64(&mut self, instr: &iced_x86::Instruction) {
        use iced_x86::Mnemonic::*;
        let size = op_size(instr, 0);
        let size2 = size * 2;
        let (lo, hi) = acc_pair(size);
        let src = self.get_op(instr, 0);
        let set_pair = |me: &mut Self, v: &str| {
            if size == 8 {
                me.line(set_reg(iced_x86::Register::AX, format!("{v} as u16")));
            } else {
                me.line(set_reg(hi, format!("({v} >> {size}) as u{size}")));
                me.line(set_reg(lo, format!("{v} as u{size}")));
            }
        };
        let dividend = if size == 8 {
            format!("{} as u16", get_reg(iced_x86::Register::AX))
        } else {
            format!(
                "(({} as u{size2}) << {size} | {} as u{size2})",
                get_reg(hi),
                get_reg(lo)
            )
        };
        match instr.mnemonic() {
            Mul => {
                self.line(format!(
                    "let res = mul({} as u{size2}, {src} as u{size2}, &mut ctx.cpu.flags);",
                    get_reg(lo)
                ));
                set_pair(self, "res");
            }
            Imul => {
                self.line(format!(
                    "let res = imul1_{size}({}, {src}, &mut ctx.cpu.flags);",
                    get_reg(lo)
                ));
                set_pair(self, "res");
            }
            Div => {
                self.line(format!(
                    "let (quot, rem) = div({dividend}, {src} as u{size2});"
                ));
                self.line(set_reg(lo, format!("quot as u{size}")));
                self.line(set_reg(hi, format!("rem as u{size}")));
            }
            Idiv => {
                self.line(format!("let x = {dividend} as i{size2};"));
                self.line(format!("let y = {src} as i{size} as i{size2};"));
                self.line(set_reg(lo, format!("(x / y) as i{size} as u{size}")));
                self.line(set_reg(hi, format!("(x % y) as i{size} as u{size}")));
            }
            _ => unreachable!(),
        }
    }
}

/// The placeholder `codegen_divide` leaves for a divide error's slow path, which depends on the
/// mode the instruction is emitted in: `@DE <ip> <next> <truncating fn>@`. It holds no `ctx` so
/// that function mode's `localize` doesn't put the whole instruction behind a register sync.
const DE_MARK: &str = "@DE ";

/// Replace each divide-error placeholder in `text` with `exit(ip, next, truncating fn)`.
pub(super) fn expand_divide_errors(text: &str, exit: impl Fn(u32, u32, &str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(DE_MARK) {
        out.push_str(&rest[..at]);
        let body = &rest[at + DE_MARK.len()..];
        let end = body.find('@').expect("divide-error placeholder is closed");
        let mut parts = body[..end].split(' ');
        let mut num = || {
            let p = parts.next().expect("divide-error placeholder fields");
            u32::from_str_radix(p.trim_start_matches("0x"), 16).expect("divide-error address")
        };
        let (ip, next) = (num(), num());
        let trunc = parts.next().expect("divide-error truncating fn");
        out.push_str(&exit(ip, next, trunc));
        rest = &body[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Block (dispatcher) mode's divide-error path: registers live in ctx; resuming anywhere but
/// the next instruction leaves the block.
pub(super) fn block_divide_error(ip: u32, next: u32, trunc: &str) -> String {
    format!(
        "match ctx.divide_error({ip:#x}, {next:#x}, y == 0) {{ None => {trunc}(x, y), \
         Some(to) if to == {next:#x} => break 'de, Some(to) => return ctx.indirect32(to) }}"
    )
}

impl<'a> CodeGen<'a> {
    /// div/idiv r/m (16- and 32-bit code): the quotient and remainder, or a divide error (#DE:
    /// Intel SDM vol. 2A DIV/IDIV, a zero divisor or a quotient too large for its register)
    /// delivered to the program through Context::divide_error before any register changes.
    /// Its handler resumes after the instruction (the code carries on, with the registers it
    /// left: `break 'de` skips the stores) or elsewhere (the code exits there); with no handler
    /// an overflowing quotient is truncated, as before (issue 1528).
    fn codegen_divide(&mut self, instr: &iced_x86::Instruction) {
        assert_eq!(instr.op_count(), 1);
        let size = op_size(instr, 0);
        let signed = instr.mnemonic() == iced_x86::Mnemonic::Idiv;
        let x = match size {
            8 => "ctx.cpu.regs.get_ax()".to_string(),
            16 => "ctx.cpu.regs.get_dx_ax()".to_string(),
            32 => "ctx.cpu.regs.get_edx_eax()".to_string(),
            _ => unreachable!(),
        };
        let (x, y, f) = if signed {
            (
                format!("{x} as i{}", size * 2),
                format!("{} as i{size}", self.get_op(instr, 0)),
                format!("idiv{size}"),
            )
        } else {
            (
                x,
                format!("{} as u{size}", self.get_op(instr, 0)),
                format!("div{size}"),
            )
        };
        let (ip, next) = (instr.ip32(), instr.next_ip32());
        self.line("'de: {");
        self.line(format!("let x = {x};"));
        self.line(format!("let y = {y};"));
        self.line(format!(
            "let (q, m) = match {f}(x, y) {{ Some(v) => v, None => {{ {DE_MARK}{ip:#x} {next:#x} {f}_truncated@ }} }};"
        ));
        match size {
            8 => {
                self.line("ctx.cpu.regs.set_al(q as u8);");
                self.line("ctx.cpu.regs.set_ah(m as u8);");
            }
            16 => {
                self.line("ctx.cpu.regs.set_ax(q as u16);");
                self.line("ctx.cpu.regs.set_dx(m as u16);");
            }
            _ => {
                self.line("ctx.cpu.regs.eax = q as u32;");
                self.line("ctx.cpu.regs.edx = m as u32;");
            }
        }
        self.line("}");
    }

    pub fn codegen_math(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        if long_mode()
            && (matches!(instr.mnemonic(), Mul | Div | Idiv)
                || instr.mnemonic() == Imul && instr.op_count() == 1)
        {
            self.codegen_muldiv64(instr);
            return true;
        }
        match instr.mnemonic() {
            // Binary operations.
            And | Or | Add | Sub | Sbb | Xor | Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr => {
                assert_eq!(instr.op_count(), 2);
                // sal is another encoding of shl.
                let func = if instr.mnemonic() == Sal {
                    "shl".into()
                } else {
                    instr_name(instr)
                };
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                self.line(self.set_op(
                    instr,
                    0,
                    format!("{func}({op0}, {op1}, &mut ctx.cpu.flags)"),
                ));
            }

            Adc => {
                assert_eq!(instr.op_count(), 2);
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                self.line("let carry = ctx.cpu.flags.contains(Flags::CF) as u32;");
                self.line(self.set_op(
                    instr,
                    0,
                    format!("addc({op0}, {op1}, carry as _, &mut ctx.cpu.flags)"),
                ));
            }

            Shld | Shrd => {
                assert_eq!(instr.op_count(), 3);
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                let op2 = self.get_op(instr, 2);
                self.line(self.set_op(
                    instr,
                    0,
                    format!(
                        "{op}({op0}, {op1}, {op2}, &mut ctx.cpu.flags)",
                        op = instr_name(instr)
                    ),
                ));
            }

            Mul => {
                assert_eq!(instr.op_count(), 1);
                let size = op_size(instr, 0);
                let size2 = size * 2;
                self.line(format!("let res = mul(ctx.cpu.regs.eax as u{size} as u{size2}, {} as u{size2}, &mut ctx.cpu.flags);", self.get_op(instr, 0)));
                match size {
                    8 => self.line(format!("ctx.cpu.regs.set_ax(res);")),
                    16 => self.line(format!("ctx.cpu.regs.set_dx_ax(res);")),
                    32 => self.line(format!("ctx.cpu.regs.set_edx_eax(res);")),
                    _ => unreachable!(),
                }
            }

            Div | Idiv => self.codegen_divide(instr),

            Imul => {
                let size = op_size(instr, 0);
                if instr.op_count() == 1 {
                    // one-op imul has different in/out reg and overflow behavior from others
                    let x = format!("{} as u{size}", get_reg(iced_x86::Register::EAX));
                    let y = self.get_op(instr, 0);
                    let res = format!("imul1_{size}({x}, {y}, &mut ctx.cpu.flags)");
                    match size {
                        8 => self.line(format!("ctx.cpu.regs.set_ax({res});")),
                        16 => self.line(format!("ctx.cpu.regs.set_dx_ax({res});")),
                        32 => self.line(format!("ctx.cpu.regs.set_edx_eax({res});")),
                        _ => unreachable!(),
                    }
                } else {
                    let (x, y) = match instr.op_count() {
                        2 => {
                            assert_eq!(op_size(instr, 0), op_size(instr, 1));
                            (self.get_op(instr, 0), self.get_op(instr, 1))
                        }
                        3 => {
                            assert_eq!(op_size(instr, 0), op_size(instr, 1));
                            assert_eq!(op_size(instr, 1), op_size(instr, 2));
                            (self.get_op(instr, 1), self.get_op(instr, 2))
                        }
                        _ => unreachable!(),
                    };
                    self.line(self.set_op(
                        instr,
                        0,
                        format!("imul2_{size}({x}, {y}, &mut ctx.cpu.flags)"),
                    ));
                }
            }

            Neg => self.line(self.set_op(
                instr,
                0,
                format!("neg({}, &mut ctx.cpu.flags)", self.get_op(instr, 0)),
            )),

            Dec => self.line(self.set_op(
                instr,
                0,
                format!("dec({}, &mut ctx.cpu.flags)", self.get_op(instr, 0)),
            )),
            Inc => self.line(self.set_op(
                instr,
                0,
                format!("inc({}, &mut ctx.cpu.flags)", self.get_op(instr, 0)),
            )),

            _ => return false,
        }
        true
    }
}
