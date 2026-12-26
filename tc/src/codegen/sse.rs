//! SSE/SSE2/SSE3: the float math of 64-bit code (x86-64 uses SSE, not x87), and the 128-bit
//! moves and logic around it. XMM registers are u128s in `ctx.cpu64.xmm` (runtime sse.rs); scalar
//! ops work on the low lane and keep the rest, packed ops are runtime functions named after the
//! mnemonic. The integer forms shared with MMX are in mmx.rs.

use crate::codegen::{CodeGen, get_mem, set_mem};

fn is_xmm(instr: &iced_x86::Instruction, n: u32) -> bool {
    instr.op_kind(n) == iced_x86::OpKind::Register && instr.op_register(n).is_xmm()
}

fn xmm(reg: iced_x86::Register) -> String {
    format!(
        "ctx.cpu64.xmm[{}]",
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

    /// Operand `n` as a u128: a register, or memory of the instruction's size (16 bytes, or 8
    /// or 4 for the forms that read only the low lanes), zero-extended.
    fn sse_full(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        if is_xmm(instr, n) {
            return xmm(instr.op_register(n));
        }
        let size = instr.memory_size().size() * 8;
        let v = get_mem(format!("u{size}"), self.gen_addr(instr));
        if size == 128 {
            v
        } else {
            format!("({v} as u128)")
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
        let m = instr.mnemonic();
        // Without an XMM operand only these are SSE: movd/movq and the integer ops are then
        // MMX, movsd/cmpsd string instructions.
        let any_xmm = (0..instr.op_count()).any(|n| is_xmm(instr, n));
        if !any_xmm
            && !matches!(
                m,
                Ldmxcsr | Stmxcsr | Cvttss2si | Cvtss2si | Cvttsd2si | Cvtsd2si
            )
        {
            return false;
        }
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
            // 128-bit moves. The non-temporal stores (movntps/pd/dq) are plain stores: there's no
            // cache to bypass.
            Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Lddqu | Movntps | Movntpd
            | Movntdq => {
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
                // NaN payloads are Rust's, not x86's: see runtime sse.rs (`packed!`).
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
            // The approximations (rcpps/rsqrtps are below): runtime functions on the bits that
            // give Intel's results exactly, natively and in wasm alike.
            Rcpss | Rsqrtss => {
                let src = if is_xmm(instr, 1) {
                    format!("{} as u32", xmm(instr.op1_register()))
                } else {
                    get_mem("u32".into(), self.gen_addr(instr))
                };
                let name = super::instr_name(instr);
                let x = xmm(instr.op0_register());
                self.line(format!("{x} = set_lo32({x}, {name}({src}));"));
            }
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
            // Packed float arithmetic and conversions: runtime functions of (dest, src), or of
            // src alone, or with an immediate.
            Addps | Addpd | Subps | Subpd | Mulps | Mulpd | Divps | Divpd | Minps | Minpd
            | Maxps | Maxpd | Haddps | Haddpd | Hsubps | Hsubpd | Addsubps | Addsubpd => {
                let (a, b) = (self.sse_full(instr, 0), self.sse_full(instr, 1));
                let name = super::instr_name(instr);
                self.line(format!("{} = {name}({a}, {b});", xmm(instr.op0_register())));
            }
            Sqrtps | Sqrtpd | Rcpps | Rsqrtps | Cvtps2pd | Cvtpd2ps | Cvtdq2ps | Cvttps2dq
            | Cvtps2dq | Cvtdq2pd | Cvttpd2dq | Cvtpd2dq | Movsldup | Movshdup => {
                let v = self.sse_full(instr, 1);
                let name = super::instr_name(instr);
                self.line(format!("{} = {name}({v});", xmm(instr.op0_register())));
            }
            Shufps | Shufpd | Cmpps | Cmppd => {
                let (a, b) = (self.sse_full(instr, 0), self.sse_full(instr, 1));
                let name = super::instr_name(instr);
                let imm = instr.immediate8();
                self.line(format!(
                    "{} = {name}({a}, {b}, {imm:#x});",
                    xmm(instr.op0_register())
                ));
            }
            // The float unpacks are the integer ones on dword/qword lanes.
            Unpcklps | Unpckhps | Unpcklpd | Unpckhpd => {
                let (a, b) = (self.sse_full(instr, 0), self.sse_full(instr, 1));
                let name = match m {
                    Unpcklps => "punpckldq",
                    Unpckhps => "punpckhdq",
                    Unpcklpd => "punpcklqdq",
                    _ => "punpckhqdq",
                };
                self.line(format!("{} = {name}({a}, {b});", xmm(instr.op0_register())));
            }
            Movmskps | Movmskpd => {
                let size = super::op_size(instr, 0);
                let v = self.sse_full(instr, 1);
                let name = super::instr_name(instr);
                self.line(self.set_op(instr, 0, format!("{name}({v}) as u{size}")));
            }
            // Moves of one 64-bit half. To memory they store it; between registers and from
            // memory they replace the low or high half of the destination.
            Movhps | Movhpd | Movlps | Movlpd | Movhlps | Movlhps | Movddup => {
                const LO: &str = "0xffff_ffff_ffff_ffffu128";
                let high = matches!(m, Movhps | Movhpd);
                if !is_xmm(instr, 0) {
                    let x = xmm(instr.op1_register());
                    let v = if high {
                        format!("({x} >> 64) as u64")
                    } else {
                        format!("{x} as u64")
                    };
                    self.line(set_mem("u64".into(), self.gen_addr(instr), v));
                    return true;
                }
                let d = xmm(instr.op0_register());
                let s = self.sse_full(instr, 1);
                self.line(match m {
                    Movhps | Movhpd => format!("{d} = {d} & {LO} | ({s} as u64 as u128) << 64;"),
                    Movlps | Movlpd => format!("{d} = {d} & !{LO} | {s} as u64 as u128;"),
                    Movhlps => format!("{d} = {d} & !{LO} | {s} >> 64;"),
                    Movlhps => format!("{d} = {d} & {LO} | {s} << 64;"),
                    _ => format!("{d} = {{ let v = {s} as u64 as u128; v | v << 64 }};"),
                });
            }
            // MXCSR load/store (F7): persist in `ctx.cpu.mxcsr` (masked with MXCSR_MASK 0xffbf);
            // compiled conversions and arithmetic keep round-to-nearest.
            Stmxcsr => self.line(set_mem(
                "u32".into(),
                self.gen_addr(instr),
                "ctx.cpu.mxcsr".into(),
            )),
            Ldmxcsr => {
                let v = self.read_mem(instr, "u32");
                self.line(format!(
                    "{{ let v = {v}; ldmxcsr(v); ctx.cpu.mxcsr = v & 0xffbf; }}"
                ));
            }
            _ => return false,
        }
        true
    }
}
