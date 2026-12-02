//! SSE/SSE2: the float math of 64-bit code (x86-64 uses SSE, not x87), and the 128-bit moves
//! and logic around it. XMM registers are u128s in `ctx.cpu.xmm` (runtime sse.rs); scalar ops
//! work on the low lane and keep the rest. Packed arithmetic isn't translated yet.

use crate::codegen::{CodeGen, get_mem, set_mem};

fn is_xmm(instr: &iced_x86::Instruction, n: u32) -> bool {
    instr.op_kind(n) == iced_x86::OpKind::Register && instr.op_register(n).is_xmm()
}

fn xmm(reg: iced_x86::Register) -> String {
    format!(
        "ctx.cpu.xmm[{}]",
        reg as usize - iced_x86::Register::XMM0 as usize
    )
}

/// Scalar float type and its bit-pattern type for an `ss`/`sd` form.
fn scalar(double: bool) -> (&'static str, &'static str, &'static str) {
    if double {
        ("f64", "u64", "set_lo64")
    } else {
        ("f32", "u32", "set_lo32")
    }
}

impl<'a> CodeGen<'a> {
    /// Operand `n` as the scalar float `ty` (f32/f64): an XMM register's low lane, or memory.
    fn sse_scalar(&self, instr: &iced_x86::Instruction, n: u32, double: bool) -> String {
        let (ty, bits, _) = scalar(double);
        if is_xmm(instr, n) {
            format!("{ty}::from_bits({} as {bits})", xmm(instr.op_register(n)))
        } else {
            format!(
                "{ty}::from_bits({})",
                get_mem(bits.into(), self.gen_addr(instr))
            )
        }
    }

    /// Operand `n` as a u128 (register or 16-byte memory).
    fn sse_full(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        if is_xmm(instr, n) {
            xmm(instr.op_register(n))
        } else {
            get_mem("u128".into(), self.gen_addr(instr))
        }
    }

    /// Store the scalar `value` (of the `ss`/`sd` float type) into operand 0's low lane.
    fn sse_set_scalar(&self, instr: &iced_x86::Instruction, double: bool, value: &str) -> String {
        let (_, _, set) = scalar(double);
        let x = xmm(instr.op0_register());
        format!("{x} = {set}({x}, ({value}).to_bits());")
    }

    pub fn codegen_sse(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        let any_xmm = (0..instr.op_count()).any(|n| is_xmm(instr, n));
        if !any_xmm && !matches!(instr.mnemonic(), Ldmxcsr | Stmxcsr) {
            return false;
        }
        let m = instr.mnemonic();
        let double = matches!(
            m,
            Movsd
                | Addsd
                | Subsd
                | Mulsd
                | Divsd
                | Sqrtsd
                | Minsd
                | Maxsd
                | Cvtsi2sd
                | Cvttsd2si
                | Cvtsd2si
                | Cvtsd2ss
                | Ucomisd
                | Comisd
                | Cmpsd
        );
        match m {
            // Scalar moves: register to register merges the low lane, a load zeroes the rest.
            Movss | Movsd => {
                let (_, bits, set) = scalar(double);
                if !is_xmm(instr, 0) {
                    let v = format!("{} as {bits}", xmm(instr.op1_register()));
                    self.line(set_mem(bits.into(), self.gen_addr(instr), v));
                } else if is_xmm(instr, 1) {
                    let (d, s) = (xmm(instr.op0_register()), xmm(instr.op1_register()));
                    self.line(format!("{d} = {set}({d}, {s} as {bits});"));
                } else {
                    let v = get_mem(bits.into(), self.gen_addr(instr));
                    self.line(format!("{} = {v} as u128;", xmm(instr.op0_register())));
                }
            }
            // 128-bit moves.
            Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Lddqu => {
                if is_xmm(instr, 0) {
                    let v = self.sse_full(instr, 1);
                    self.line(format!("{} = {v};", xmm(instr.op0_register())));
                } else {
                    let v = xmm(instr.op1_register());
                    self.line(set_mem("u128".into(), self.gen_addr(instr), v));
                }
            }
            // movd/movq between XMM and general registers or memory (zero-extending into XMM).
            Movd | Movq => {
                let size = if m == Movd { 32 } else { 64 };
                if is_xmm(instr, 0) {
                    let v = if is_xmm(instr, 1) {
                        format!("{} as u{size}", xmm(instr.op1_register()))
                    } else {
                        self.get_op(instr, 1)
                    };
                    self.line(format!("{} = ({v}) as u128;", xmm(instr.op0_register())));
                } else {
                    let v = format!("{} as u{size}", xmm(instr.op1_register()));
                    self.line(self.set_op(instr, 0, v));
                }
            }
            Addss | Addsd | Subss | Subsd | Mulss | Mulsd | Divss | Divsd | Minss | Minsd
            | Maxss | Maxsd | Sqrtss | Sqrtsd => {
                let a = self.sse_scalar(instr, 0, double);
                let b = self.sse_scalar(instr, 1, double);
                let v = match m {
                    Addss | Addsd => format!("{a} + {b}"),
                    Subss | Subsd => format!("{a} - {b}"),
                    Mulss | Mulsd => format!("{a} * {b}"),
                    Divss | Divsd => format!("{a} / {b}"),
                    // SSE min/max return the second operand when unordered or both zero.
                    Minss | Minsd => {
                        format!("{{ let (a, b) = ({a}, {b}); if a < b {{ a }} else {{ b }} }}")
                    }
                    Maxss | Maxsd => {
                        format!("{{ let (a, b) = ({a}, {b}); if a > b {{ a }} else {{ b }} }}")
                    }
                    _ => format!("{b}.sqrt()"),
                };
                self.line(self.sse_set_scalar(instr, double, &v));
            }
            // Bitwise logic on all 128 bits (andn: !dest & src).
            Xorps | Xorpd | Pxor | Andps | Andpd | Pand | Orps | Orpd | Por | Andnps | Andnpd
            | Pandn => {
                let (a, b) = (self.sse_full(instr, 0), self.sse_full(instr, 1));
                let v = match m {
                    Xorps | Xorpd | Pxor => format!("{a} ^ {b}"),
                    Andps | Andpd | Pand => format!("{a} & {b}"),
                    Orps | Orpd | Por => format!("{a} | {b}"),
                    _ => format!("!{a} & {b}"),
                };
                self.line(format!("{} = {v};", xmm(instr.op0_register())));
            }
            Cvtsi2ss | Cvtsi2sd => {
                let (ty, ..) = scalar(double);
                let size = super::op_size(instr, 1);
                let v = format!("({} as i{size}) as {ty}", self.get_op(instr, 1));
                self.line(self.sse_set_scalar(instr, double, &v));
            }
            Cvttss2si | Cvttsd2si | Cvtss2si | Cvtsd2si => {
                let round = matches!(m, Cvtss2si | Cvtsd2si);
                let size = super::op_size(instr, 0);
                let v = self.sse_scalar(instr, 1, double);
                self.line(self.set_op(instr, 0, format!("cvt_i{size}({v} as f64, {round})")));
            }
            Cvtss2sd => {
                let v = self.sse_scalar(instr, 1, false);
                self.line(self.sse_set_scalar(instr, true, &format!("{v} as f64")));
            }
            Cvtsd2ss => {
                let v = self.sse_scalar(instr, 1, true);
                self.line(self.sse_set_scalar(instr, false, &format!("{v} as f32")));
            }
            Ucomiss | Ucomisd | Comiss | Comisd => {
                let a = self.sse_scalar(instr, 0, double);
                let b = self.sse_scalar(instr, 1, double);
                self.line(format!(
                    "ucomi({a} as f64, {b} as f64, &mut ctx.cpu.flags);"
                ));
            }
            // cmpss/cmpsd with a predicate: an all-ones or zero mask in the low lane.
            Cmpss | Cmpsd => {
                let (_, bits, set) = scalar(double);
                let a = self.sse_scalar(instr, 0, double);
                let b = self.sse_scalar(instr, 1, double);
                let x = xmm(instr.op0_register());
                self.line(format!(
                    "{x} = {set}({x}, if cmp_pred({a} as f64, {b} as f64, {:#x}) {{ {bits}::MAX }} else {{ 0 }});",
                    instr.immediate8()
                ));
            }
            // MXCSR: round-to-nearest with all exceptions masked is all we model.
            Stmxcsr => self.line(set_mem("u32".into(), self.gen_addr(instr), "0x1f80".into())),
            Ldmxcsr => {}
            _ => return false,
        }
        true
    }
}
