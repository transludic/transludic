use crate::codegen::{CodeGen, mem_size, op_size};

thread_local! {
    /// The end of the last `ffree st(0)` translated: a `fincstp` right there is part of the pop.
    static FFREE_ST0_END: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

fn reg_to_index(register: iced_x86::Register) -> usize {
    use iced_x86::Register::*;
    match register {
        ST0 => 0,
        ST1 => 1,
        ST2 => 2,
        ST3 => 3,
        ST4 => 4,
        ST5 => 5,
        ST6 => 6,
        ST7 => 7,
        r => super::unsupported(format_args!("x87 register operand {r:?}")),
    }
}

impl<'a> CodeGen<'a> {
    fn fpu_get_mem(&self, instr: &iced_x86::Instruction) -> String {
        if instr.memory_size() == iced_x86::MemorySize::Float80 {
            return format!(
                "f80_to_f64(ctx.memory.read::<[u8; 10]>({}))",
                self.gen_addr(instr)
            );
        }
        let size = mem_size(instr);
        if size != 64 {
            format!("{} as f64", self.read_mem(instr, &format!("f{size}")))
        } else {
            self.read_mem(instr, "f64")
        }
    }

    fn fpu_set_mem(&self, instr: &iced_x86::Instruction, expr: String) -> String {
        // TODO: is this only needed by fst?
        let size = mem_size(instr);
        self.write_mem(instr, &format!("f{size}"), expr)
    }

    // In function mode with a statically known stack depth d (see func.rs), st(i) is the
    // local f{d-1-i}; otherwise these go through the dynamic FPU state in ctx.

    pub fn fpu_get_reg(&self, index: usize) -> String {
        match self.fpu_depth.get() {
            Some(d) if index < d => format!("f{}", d - 1 - index),
            Some(_) => "fpu_stack_underflow()".into(),
            None => format!("ctx.cpu.fpu.get({index})"),
        }
    }

    fn fpu_set_reg(&self, index: usize, expr: String) -> String {
        match self.fpu_depth.get() {
            Some(d) if index < d => format!("f{} = {expr};", d - 1 - index),
            Some(_) => format!("let _ = {expr}; fpu_stack_underflow();"),
            None => format!("ctx.cpu.fpu.set({index}, {expr});"),
        }
    }

    pub fn fpu_push(&self, expr: String) -> String {
        match self.fpu_depth.get() {
            Some(d) if d < 8 => {
                self.fpu_depth.set(Some(d + 1));
                format!("f{d} = {expr};")
            }
            Some(_) => format!("let _ = {expr}; fpu_stack_overflow();"),
            None => format!("ctx.cpu.fpu.push({expr});"),
        }
    }

    pub fn fpu_pop(&self) -> String {
        match self.fpu_depth.get() {
            Some(d) if d > 0 => {
                self.fpu_depth.set(Some(d - 1));
                String::new()
            }
            Some(_) => "fpu_stack_underflow();".into(),
            None => "ctx.cpu.fpu.pop();".into(),
        }
    }

    fn fpu_get_op(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Memory => self.fpu_get_mem(instr),
            Register => self.fpu_get_reg(reg_to_index(instr.op_register(n))),
            k => super::unsupported(format_args!("x87 source operand kind {k:?} in {instr}")),
        }
    }

    fn fpu_set_op(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Memory if instr.memory_size() == iced_x86::MemorySize::Float80 => format!(
                "ctx.memory.write::<[u8; 10]>({}, f64_to_f80({expr}));",
                self.gen_addr(instr)
            ),
            Memory => {
                let size = mem_size(instr);
                // A single rounds by RC (runtime fpu_pc.rs, issue 2463).
                let expr = if size != 64 {
                    format!("x87_to_f32(ctx.cpu.fpu.control, {expr})")
                } else {
                    expr
                };
                self.fpu_set_mem(instr, expr)
            }
            Register => self.fpu_set_reg(reg_to_index(instr.op_register(n)), expr),
            k => super::unsupported(format_args!(
                "x87 destination operand kind {k:?} in {instr}"
            )),
        }
    }

    pub fn codegen_fpu(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            Fld => {
                let expr = self.fpu_get_op(instr, 0);
                let push = self.fpu_push(expr);
                self.line(push);
            }
            Fild => {
                let push = self.fpu_push(format!(
                    "{} as i{size} as f64",
                    self.get_op(instr, 0),
                    size = op_size(instr, 0)
                ));
                self.line(push);
            }
            Fldz => {
                let push = self.fpu_push("0.0".into());
                self.line(push);
            }
            Fld1 => {
                let push = self.fpu_push("1.0".into());
                self.line(push);
            }

            Fst | Fstp => {
                self.line(self.fpu_set_op(instr, 0, self.fpu_get_reg(0)));
                if instr.mnemonic() == Fstp {
                    {
                        let pop = self.fpu_pop();
                        self.line(pop);
                    }
                }
            }

            Fist | Fistp => {
                let size = op_size(instr, 0);
                self.line(self.set_op(
                    instr,
                    0,
                    format!("ctx.cpu.fpu.to_i{size}({}) as u{size}", self.fpu_get_reg(0)),
                ));
                if instr.mnemonic() == Fistp {
                    {
                        let pop = self.fpu_pop();
                        self.line(pop);
                    }
                }
            }

            // SSE3's fisttp: store truncated (whatever the rounding mode) and pop; out of range
            // (or NaN) stores the integer indefinite, as fist does. With tc --sse (or 64-bit
            // code) only, like the rest of SSE3.
            Fisttp if super::sse() => {
                let size = op_size(instr, 0);
                let lim = format!("{:?}", 2f64.powi(size as i32 - 1));
                self.line(self.set_op(
                    instr,
                    0,
                    format!(
                        "{{ let t = ({}).trunc(); if t >= -{lim} && t < {lim} {{ t as i{size} }} else {{ i{size}::MIN }} }} as u{size}",
                        self.fpu_get_reg(0)
                    ),
                ));
                let pop = self.fpu_pop();
                self.line(pop);
            }

            // Binary ops
            Fadd | Faddp | Fsub | Fsubp | Fsubr | Fsubrp | Fmul | Fmulp | Fdivp | Fdivrp
            | Fdivr | Fdiv => {
                assert!(matches!(instr.op_count(), 1 | 2));

                let (arg0, arg1) = if instr.op_count() == 1 {
                    (self.fpu_get_reg(0), self.fpu_get_op(instr, 0))
                } else {
                    (self.fpu_get_op(instr, 0), self.fpu_get_op(instr, 1))
                };

                let (arg0, arg1) = if matches!(instr.mnemonic(), Fsubr | Fsubrp | Fdivr | Fdivrp) {
                    (arg1, arg0)
                } else {
                    (arg0, arg1)
                };

                let op = match instr.mnemonic() {
                    Fadd | Faddp => "add",
                    Fsub | Fsubp | Fsubr | Fsubrp => "sub",
                    Fmul | Fmulp => "mul",
                    Fdiv | Fdivp | Fdivr | Fdivrp => "div",
                    _ => unreachable!(),
                };

                // NaN payloads are Rust's, not the x87's: see runtime sse.rs (`packed!`). The
                // control word's PC and RC: runtime fpu_pc.rs (issue 2463).
                let expr = format!("x87_{op}(ctx.cpu.fpu.control, {arg0}, {arg1})");

                if instr.op_count() == 1 {
                    self.line(self.fpu_set_reg(0, expr));
                } else {
                    self.line(self.fpu_set_op(instr, 0, expr));
                }

                if matches!(
                    instr.mnemonic(),
                    Faddp | Fsubp | Fsubrp | Fmulp | Fdivp | Fdivrp
                ) {
                    {
                        let pop = self.fpu_pop();
                        self.line(pop);
                    }
                }
            }

            Fimul | Fiadd | Fisub | Fisubr | Fidiv | Fidivr => {
                let size = op_size(instr, 0);
                let int = format!("({} as i{size} as f64)", self.get_op(instr, 0));
                let st0 = self.fpu_get_reg(0);
                let (op, a, b) = match instr.mnemonic() {
                    Fimul => ("mul", &st0, &int),
                    Fiadd => ("add", &st0, &int),
                    Fisub => ("sub", &st0, &int),
                    Fisubr => ("sub", &int, &st0),
                    Fidiv => ("div", &st0, &int),
                    _ => ("div", &int, &st0),
                };
                let expr = format!("x87_{op}(ctx.cpu.fpu.control, {a}, {b})");
                self.line(self.fpu_set_reg(0, expr));
            }

            Fprem | Fprem1 => {
                let nearest = instr.mnemonic() == Fprem1;
                self.line(format!(
                    "let (r, cc) = FPU::remainder({}, {}, {nearest}); ctx.cpu.fpu.cc = cc;",
                    self.fpu_get_reg(0),
                    self.fpu_get_reg(1)
                ));
                self.line(self.fpu_set_reg(0, "r".into()));
            }

            Fabs => {
                self.line(self.fpu_set_reg(0, format!("{}.abs()", self.fpu_get_reg(0))));
            }
            Frndint => {
                self.line(
                    self.fpu_set_reg(0, format!("ctx.cpu.fpu.round({})", self.fpu_get_reg(0))),
                );
            }
            Fscale => {
                // st0 * 2^trunc(st1)
                self.line(self.fpu_set_reg(
                    0,
                    format!(
                        "{} * 2f64.powf({}.trunc())",
                        self.fpu_get_reg(0),
                        self.fpu_get_reg(1)
                    ),
                ));
            }
            F2xm1 => {
                self.line(self.fpu_set_reg(0, format!("{}.exp2() - 1.0", self.fpu_get_reg(0))));
            }
            Fyl2x | Fyl2xp1 => {
                // st1 = st1 * log2(st0) (fyl2xp1: log2(st0 + 1), precise near 0), then pop
                let expr = if instr.mnemonic() == Fyl2x {
                    format!("{} * {}.log2()", self.fpu_get_reg(1), self.fpu_get_reg(0))
                } else {
                    format!(
                        "{} * ({}.ln_1p() * std::f64::consts::LOG2_E)",
                        self.fpu_get_reg(1),
                        self.fpu_get_reg(0)
                    )
                };
                self.line(self.fpu_set_reg(1, expr));
                {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
            }
            Fptan => {
                self.line(self.fpu_set_reg(0, format!("{}.tan()", self.fpu_get_reg(0))));
                let push = self.fpu_push("1.0".into());
                self.line(push);
            }
            Fldpi | Fldl2e | Fldln2 | Fldl2t | Fldlg2 => {
                let c = match instr.mnemonic() {
                    Fldpi => "std::f64::consts::PI",
                    Fldl2e => "std::f64::consts::LOG2_E",
                    Fldln2 => "std::f64::consts::LN_2",
                    Fldl2t => "std::f64::consts::LOG2_10",
                    _ => "std::f64::consts::LOG10_2",
                };
                let push = self.fpu_push(c.into());
                self.line(push);
            }

            Fchs => {
                self.line(self.fpu_set_reg(0, format!("-{}", self.fpu_get_reg(0))));
            }

            Fsin => {
                self.line(self.fpu_set_reg(0, format!("{}.sin()", self.fpu_get_reg(0))));
            }
            Fcos => {
                self.line(self.fpu_set_reg(0, format!("{}.cos()", self.fpu_get_reg(0))));
            }
            // ST(0) becomes its sine, and its cosine is pushed on top.
            Fsincos => {
                self.line(format!("let sincos_x: f64 = {};", self.fpu_get_reg(0)));
                self.line(self.fpu_set_reg(0, "sincos_x.sin()".into()));
                let push = self.fpu_push("sincos_x.cos()".into());
                self.line(push);
            }
            Fsqrt => {
                self.line(self.fpu_set_reg(
                    0,
                    format!("x87_sqrt(ctx.cpu.fpu.control, {})", self.fpu_get_reg(0)),
                ));
            }

            Fxch => {
                assert_eq!(instr.op_count(), 2);
                self.line(format!("let t = {};", self.fpu_get_op(instr, 0)));
                self.line(self.fpu_set_op(instr, 0, self.fpu_get_op(instr, 1)));
                self.line(self.fpu_set_op(instr, 1, "t".into()));
            }

            // P6 FCMOVcc: ST(0) = ST(i) if the condition (on the integer flags, as set by
            // fcomi or cmp) holds; no stack effect.
            Fcmovb | Fcmovnb | Fcmove | Fcmovne | Fcmovbe | Fcmovnbe | Fcmovu | Fcmovnu => {
                let f = |n: &str| format!("ctx.cpu.flags.contains(Flags::{n})");
                let cond = match instr.mnemonic() {
                    Fcmovb => f("CF"),
                    Fcmovnb => format!("!{}", f("CF")),
                    Fcmove => f("ZF"),
                    Fcmovne => format!("!{}", f("ZF")),
                    Fcmovbe => format!("({} || {})", f("CF"), f("ZF")),
                    Fcmovnbe => format!("!({} || {})", f("CF"), f("ZF")),
                    Fcmovu => f("PF"),
                    _ => format!("!{}", f("PF")),
                };
                let set = self.fpu_set_op(instr, 0, self.fpu_get_op(instr, 1));
                self.line(format!("if {cond} {{ {set} }}"));
            }

            // FUCOM* only differ from FCOM* in raising invalid-operation on QNaN operands,
            // and FPU exceptions are not modelled.
            Fcom | Fcomp | Fucom | Fucomp => {
                let (arg0, arg1) = match instr.op_count() {
                    1 => (self.fpu_get_reg(0), self.fpu_get_op(instr, 0)),
                    2 => (self.fpu_get_op(instr, 0), self.fpu_get_op(instr, 1)),
                    _ => unreachable!(),
                };
                self.line(format!(
                    "ctx.cpu.fpu.cc = FPU::compared({}.partial_cmp(&({})));",
                    arg0, arg1
                ));
                if matches!(instr.mnemonic(), Fcomp | Fucomp) {
                    {
                        let pop = self.fpu_pop();
                        self.line(pop);
                    }
                }
            }

            // P6 FCOMI/FUCOMI(P): the compare goes to ZF PF CF (OF SF AF cleared), as ucomiss.
            Fcomi | Fcomip | Fucomi | Fucomip => {
                let (a, b) = (self.fpu_get_op(instr, 0), self.fpu_get_op(instr, 1));
                self.line(format!("ucomi({a}, {b}, &mut ctx.cpu.flags);"));
                if matches!(instr.mnemonic(), Fcomip | Fucomip) {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
            }

            Ficom | Ficomp => {
                self.line(format!(
                    "ctx.cpu.fpu.cc = FPU::compared({}.partial_cmp(&({} as i{size} as f64)));",
                    self.fpu_get_reg(0),
                    self.get_op(instr, 0),
                    size = op_size(instr, 0)
                ));
                if instr.mnemonic() == Ficomp {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
            }

            Ftst => {
                self.line(format!(
                    "ctx.cpu.fpu.cc = FPU::compared({}.partial_cmp(&0.0));",
                    self.fpu_get_reg(0)
                ));
            }

            // fxam: st(0)'s class as an 80-bit register holds it (runtime fpu.rs examine), or
            // empty (examine_empty: C3|C0, C1 the stale register's sign). A statically mapped
            // stack is empty at depth 0 (fpu_get_reg's underflow), physical register 0 the
            // stale one there as in examine_st0.
            Fxam => match self.fpu_depth.get() {
                Some(0) => self.line("ctx.cpu.fpu.cc = FPU::examine_empty(ctx.cpu.fpu.st[0]);"),
                Some(_) => self.line(format!(
                    "ctx.cpu.fpu.cc = FPU::examine({});",
                    self.fpu_get_reg(0)
                )),
                None => self.line("ctx.cpu.fpu.cc = ctx.cpu.fpu.examine_st0();"),
            },

            Fcompp | Fucompp => {
                self.line(format!(
                    "ctx.cpu.fpu.cc = FPU::compared({}.partial_cmp(&({})));",
                    self.fpu_get_reg(0),
                    self.fpu_get_reg(1)
                ));
                {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
                {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
            }

            Fnstsw => {
                assert_eq!(instr.op_count(), 1);
                // With the stack mapped to locals, ctx's stack top is the function's entry one:
                // TOP (bits 11-13) is that less the static depth here, as the status word reads
                // it on the real x87 (the condition codes are the local fcc).
                let status = match self.fpu_depth.get() {
                    Some(d) => format!(
                        "(ctx.cpu.fpu.cc | (((ctx.cpu.fpu.st_top as u16).wrapping_sub({d}) & 7) << 11))"
                    ),
                    None => "ctx.cpu.fpu.status()".into(),
                };
                self.line(self.set_op(instr, 0, status));
            }

            // We don't model FPU exceptions, so clearing them is a no-op.
            Fnclex => {}
            // Tags aren't modelled, and the stack is linear rather than a ring of 8. `ffree st(0)`
            // tags ST0 empty and leaves TOP; code that then never reads that slot (reading it
            // would fault) sees the same as a pop, except for TOP in the status word, which we
            // don't report. Build's slopevlin ends with it: not popping left a value per call
            // until the stack filled and pushes were dropped. `ffree st(0); fincstp` (the usual
            // pop idiom) is the same one pop, so that fincstp does nothing more.
            // `ffree st(i)` for i > 0 is a no-op here, which is wrong for a program that later
            // relies on that slot being empty (pushing until it wraps onto it, or checking the
            // tag word): such a port needs real tags and a ring of 8 in runtime/src/fpu.rs.
            // The depth analysis (func.rs FpuDepth) counts these the same way.
            Ffree if instr.op0_register() == iced_x86::Register::ST0 => {
                FFREE_ST0_END.with(|e| e.set(Some(instr.next_ip32())));
                let pop = self.fpu_pop();
                self.line(pop);
            }
            Fincstp if FFREE_ST0_END.with(|e| e.get()) == Some(instr.ip32()) => {}
            Ffree | Fnop => {}

            Fninit => {
                // Also empties the stack, which is how a program recovers from
                // leaving values on it.
                // The status word is cleared too, condition codes included (Intel SDM
                // FNINIT; issue 908).
                self.line("ctx.cpu.fpu.set_control(0x037f);");
                self.line("ctx.cpu.fpu.cc = 0;");
                self.line("ctx.cpu.fpu.st_top = 8;");
                if self.fpu_depth.get().is_some() {
                    self.fpu_depth.set(Some(0));
                }
            }

            // The environment and state images (runtime fpu.rs), on the x87 state in ctx. In a
            // function with a static stack plan, the mapped values and the condition codes (a
            // local there) go to ctx for the call and come back after; fnsave leaves the stack
            // empty, and a restore must bring back the depth the plan has there (func.rs), which
            // is checked. The 16-bit operand size forms (66 prefix) store the 14/94-byte formats.
            // fxsave/fxrstor's REX.W forms differ only in FIP/FDP's width, which are stored as 0.
            Fnstenv | Fstenv | Fldenv | Fnsave | Fsave | Frstor | Fxsave | Fxsave64 | Fxrstor
            | Fxrstor64 => {
                let (name, wide) = match instr.mnemonic() {
                    Fnstenv | Fstenv => ("fnstenv", true),
                    Fldenv => ("fldenv", true),
                    Fnsave | Fsave => ("fnsave", true),
                    Frstor => ("frstor", true),
                    Fxsave | Fxsave64 => ("fxsave", false),
                    _ => ("fxrstor", false),
                };
                let args = if wide {
                    let wide = matches!(instr.memory_size().size(), 28 | 108);
                    format!("{}, {wide}", self.gen_addr(instr))
                } else {
                    self.gen_addr(instr)
                };
                let depth = self.fpu_depth.get();
                // (Spelled so that function mode's renaming of ctx.cpu.fpu.cc to the local fcc
                // leaves these alone.)
                if let Some(d) = depth {
                    self.line("{ let fpu = &mut ctx.cpu.fpu; fpu.cc = fcc; }");
                    self.line(Self::fpu_to_ctx(d));
                }
                self.line(format!("ctx.{name}({args});"));
                if let Some(d) = depth {
                    self.line("fcc = { let fpu = &ctx.cpu.fpu; fpu.cc };");
                    if name == "fnsave" {
                        self.fpu_depth.set(Some(0));
                    } else {
                        if matches!(name, "fldenv" | "frstor" | "fxrstor") {
                            self.line(format!(
                                "if ctx.cpu.fpu.st_top != {} {{ fpu_image_depth(); }}",
                                8 - d
                            ));
                        }
                        self.line(Self::fpu_from_ctx(d));
                    }
                }
            }

            Fnstcw => {
                assert_eq!(instr.op_count(), 1);
                self.line(self.set_op(instr, 0, "ctx.cpu.fpu.control".into()));
            }

            Fldcw => {
                assert_eq!(instr.op_count(), 1);
                self.line(format!(
                    "{{ let cw = {}; ctx.cpu.fpu.set_control(cw); }}",
                    self.get_op(instr, 0)
                ));
            }

            Fpatan => {
                self.line(format!("let t = {};", self.fpu_get_reg(0)));
                {
                    let pop = self.fpu_pop();
                    self.line(pop);
                }
                self.line(self.fpu_set_reg(0, format!("{}.atan2(t)", self.fpu_get_reg(0))));
            }
            _ => return false,
        }
        true
    }
}
