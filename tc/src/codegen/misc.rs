use crate::codegen::{CodeGen, get_mem, get_reg, instr_name, long_mode, op_size, set_reg};

/// The condition a cmovcc tests, on ctx.cpu.flags.
fn cmov_cond(m: iced_x86::Mnemonic) -> Option<String> {
    use iced_x86::Mnemonic::*;
    let f = |n: &str| format!("ctx.cpu.flags.contains(Flags::{n})");
    Some(match m {
        Cmove => f("ZF"),
        Cmovne => format!("!{}", f("ZF")),
        Cmovb => f("CF"),
        Cmovae => format!("!{}", f("CF")),
        Cmova => format!("(!{} && !{})", f("CF"), f("ZF")),
        Cmovbe => format!("({} || {})", f("CF"), f("ZF")),
        Cmovs => f("SF"),
        Cmovns => format!("!{}", f("SF")),
        Cmovl => format!("({} != {})", f("SF"), f("OF")),
        Cmovge => format!("({} == {})", f("SF"), f("OF")),
        Cmovg => format!("(!{} && {} == {})", f("ZF"), f("SF"), f("OF")),
        Cmovle => format!("({} || {} != {})", f("ZF"), f("SF"), f("OF")),
        Cmovo => f("OF"),
        Cmovno => format!("!{}", f("OF")),
        Cmovp => f("PF"),
        Cmovnp => format!("!{}", f("PF")),
        _ => return None,
    })
}

impl<'a> CodeGen<'a> {
    /// The runtime's word push: ss:sp in real-mode code, esp flat in 32-bit code (issue 903).
    fn push16(&self) -> &'static str {
        if self.module.segment_addressed() {
            "push16"
        } else {
            "push16_flat"
        }
    }

    /// The word pop matching push16.
    fn pop16(&self) -> &'static str {
        if self.module.segment_addressed() {
            "pop16"
        } else {
            "pop16_flat"
        }
    }

    pub fn codegen_misc(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            // In 32-bit code, push/pop of a segment register moves 4 bytes; under a 66 prefix
            // (pushw ds), 2, as the word forms below (issue 882).
            Push if self.module.bitness() == 32
                && instr.op_kind(0) == iced_x86::OpKind::Register
                && instr.op_register(0).is_segment_register()
                && instr.stack_pointer_increment() == -4 =>
            {
                self.line(format!("ctx.push32({} as u32);", self.get_op(instr, 0)));
            }
            Pop if self.module.bitness() == 32
                && instr.op_kind(0) == iced_x86::OpKind::Register
                && instr.op_register(0).is_segment_register()
                && instr.stack_pointer_increment() == 4 =>
            {
                self.line("let x = ctx.pop32();");
                self.line(self.set_op(instr, 0, "x as u16".into()))
            }
            Push => {
                let func = match op_size(instr, 0) {
                    16 => self.push16(),
                    32 => "push32",
                    64 => "push64",
                    _ => return false,
                };
                self.line(format!("ctx.{func}({});", self.get_op(instr, 0)));
            }
            Pop => {
                let func = match op_size(instr, 0) {
                    16 => self.pop16(),
                    32 => "pop32",
                    64 => "pop64",
                    _ => return false,
                };
                self.line(format!("let x = ctx.{func}();"));
                self.line(self.set_op(instr, 0, "x".into()))
            }
            // smsw: the machine status word (CR0's low 16 bits), which CPU detection reads to see
            // protected mode (PE). We report what Windows user mode sees: PE, MP (wait honours
            // TS), ET (387 protocol), NE (native FPU errors), with EM and TS clear (an FPU
            // present, its state loaded): 0x0033, the value Linux's UMIP emulation also returns.
            // A 32-bit register gets all of CR0, with paging (PG) and write protection (WP)
            // as Windows sets them: 0x80010033. A 16-bit register keeps its upper half.
            // DOS programs run in real mode: PE clear (0x0032), and so no paging (PG, WP) in
            // all of CR0 either.
            Smsw => {
                let size = op_size(instr, 0);
                let real_mode = matches!(self.module, crate::Module::DOS(_));
                let v: u32 = match (real_mode, size == 16) {
                    (true, _) => 0x0032,
                    (false, true) => 0x0033,
                    (false, false) => 0x8001_0033,
                };
                self.line(self.set_op(instr, 0, format!("{v:#x}u{size}")));
            }
            // SSE2's non-temporal store from a general register: a plain one.
            Movnti => self.line(self.set_op(instr, 0, self.get_op(instr, 1))),
            Pushad => self.line("ctx.pushad();"),
            Popad => self.line("ctx.popad();"),
            // pusha/popa of 16-bit registers: in 32-bit code (pushaw/popaw, an operand-size
            // prefix) the stack is still esp; in 16-bit code it is ss:sp.
            Pusha if self.module.bitness() == 16 => self.line("ctx.pusha16();"),
            Popa if self.module.bitness() == 16 => self.line("ctx.popa16();"),
            Pusha => self.line("ctx.pushaw();"),
            Popa => self.line("ctx.popaw();"),
            Mov => {
                // mov r32, sreg zero-extends; mov sreg, r32 takes the low 16 bits.
                let is_sreg = |n: u32| {
                    instr.op_kind(n) == iced_x86::OpKind::Register
                        && instr.op_register(n).is_segment_register()
                };
                let src = self.get_op(instr, 1);
                let src = if is_sreg(0) || is_sreg(1) {
                    format!("({src} as u{})", op_size(instr, 0))
                } else {
                    src
                };
                self.line(self.set_op(instr, 0, src));
            }

            // Conditions are emitted inline (not as ctx methods) so function mode applies them
            // to its local flags.
            Sete | Setne | Setg | Setge | Setl | Setle | Seta | Setae | Setb | Setbe | Sets
            | Setns | Seto | Setno | Setp | Setnp => {
                let f = |n: &str| format!("ctx.cpu.flags.contains(Flags::{n})");
                let cond = match instr.mnemonic() {
                    Sete => f("ZF"),
                    Setne => format!("!{}", f("ZF")),
                    Setb => f("CF"),
                    Setae => format!("!{}", f("CF")),
                    Seta => format!("(!{} && !{})", f("CF"), f("ZF")),
                    Setbe => format!("({} || {})", f("CF"), f("ZF")),
                    Sets => f("SF"),
                    Setns => format!("!{}", f("SF")),
                    Setl => format!("({} != {})", f("SF"), f("OF")),
                    Setge => format!("({} == {})", f("SF"), f("OF")),
                    Setg => format!("(!{} && {} == {})", f("ZF"), f("SF"), f("OF")),
                    Setle => format!("({} || {} != {})", f("ZF"), f("SF"), f("OF")),
                    Seto => f("OF"),
                    Setno => format!("!{}", f("OF")),
                    Setp => f("PF"),
                    _ => format!("!{}", f("PF")),
                };
                self.line(self.set_op(instr, 0, format!("({cond}) as u8")))
            }

            Rdtsc => {
                use iced_x86::Register::{EAX, EDX};
                self.line("let tsc = rdtsc();");
                self.line(set_reg(EAX, "tsc as u32".into()));
                self.line(set_reg(EDX, "(tsc >> 32) as u32".into()));
            }

            // cmovcc: a 32-bit destination is written (zero-extended in 64-bit code) whether
            // or not the condition holds.
            m if cmov_cond(m).is_some() => {
                let cond = cmov_cond(m).unwrap();
                let (op0, op1) = (self.get_op(instr, 0), self.get_op(instr, 1));
                self.line(format!("let v = if {cond} {{ {op1} }} else {{ {op0} }};"));
                self.line(self.set_op(instr, 0, "v".into()));
            }

            // xadd: dest gets the sum, src the old dest.
            Xadd => {
                let (op0, op1) = (self.get_op(instr, 0), self.get_op(instr, 1));
                self.line(format!("let (old, other) = ({op0}, {op1});"));
                self.line(format!("let sum = add(old, other, &mut ctx.cpu.flags);"));
                let mut sets = [
                    self.set_op(instr, 1, "old".into()),
                    self.set_op(instr, 0, "sum".into()),
                ];
                // Memory first: the source register may be in its address, which the processor
                // forms once. A register last: xadd eax, eax leaves the sum (SDM vol. 2D XADD).
                if instr.op0_kind() == iced_x86::OpKind::Memory {
                    sets.reverse();
                }
                for s in sets {
                    self.line(s);
                }
            }

            // cmpxchg: compare the accumulator with dest; equal: dest = src, else acc = dest.
            // (Not atomic: guest threads share memory without it; see x64/PLAN.md.)
            Cmpxchg => {
                use iced_x86::Register::*;
                let acc = match op_size(instr, 0) {
                    8 => AL,
                    16 => AX,
                    32 => EAX,
                    _ => RAX,
                };
                let (op0, op1) = (self.get_op(instr, 0), self.get_op(instr, 1));
                self.line(format!("let (d, s) = ({op0}, {op1});"));
                self.line(format!("sub({}, d, &mut ctx.cpu.flags);", get_reg(acc)));
                self.line(format!(
                    "if ctx.cpu.flags.contains(Flags::ZF) {{ {} }} else {{ {} }}",
                    self.set_op(instr, 0, "s".into()),
                    set_reg(acc, "d".into())
                ));
            }

            // mfence orders stores before later loads, which x86's TSO doesn't by itself (Dekker:
            // each thread stores its flag, fences, reads the other's): a seq_cst fence when guest
            // threads run in parallel (TC_ATOMICS); nothing for one thread at a time.
            Mfence if self.atomics_on() => {
                self.line("std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);")
            }
            // Hints and the other fences: nothing to do (x86 orders loads and stores already).
            Pause | Lfence | Mfence | Sfence | Prefetchnta | Prefetcht0 | Prefetcht1
            | Prefetcht2 | Prefetchw | Endbr64 => {}

            // cmpxchg8b m64: EDX:EAX against m64; equal: ZF, m64 = ECX:EBX; else EDX:EAX = m64.
            // (With a lock prefix, gen_locked's 64-bit CAS instead.) Only with TC_ATOMICS:
            // without it the interpreter runs cmpxchg8b, as before parallel threads.
            Cmpxchg8b if !long_mode() && self.atomics_on() => {
                use iced_x86::Register::*;
                let addr = self.gen_addr(instr);
                self.line(format!(
                    "let __a: u32 = {addr}; let __m = ctx.memory.read::<u64>(__a); \
                     let __e = (({} as u64) << 32) | {} as u64;",
                    get_reg(EDX),
                    get_reg(EAX)
                ));
                self.line(format!(
                    "if __m == __e {{ ctx.memory.write::<u64>(__a, (({} as u64) << 32) | {} as u64); }} \
                     else {{ {} {} }} ctx.cpu.flags.set(Flags::ZF, __m == __e);",
                    get_reg(ECX),
                    get_reg(EBX),
                    set_reg(EAX, "__m as u32".into()),
                    set_reg(EDX, "(__m >> 32) as u32".into())
                ));
            }

            Cmp => {
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                self.line(format!("sub({op0}, {op1}, &mut ctx.cpu.flags);"));
            }
            Test => {
                self.line(format!(
                    "and({}, {}, &mut ctx.cpu.flags);",
                    self.get_op(instr, 0),
                    self.get_op(instr, 1)
                ));
            }

            Lea => {
                // lea ignores the segment (Intel SDM LEA), in every mode.
                let addr = self.gen_effective_addr(instr);
                // 64-bit code computes the address in u64; a smaller destination takes its
                // low bits.
                let addr = if long_mode() {
                    format!("(({addr}) as u{})", op_size(instr, 0))
                } else {
                    addr
                };
                self.line(self.set_op(instr, 0, addr));
            }

            Movzx => {
                self.line(self.set_op(instr, 0, format!("{} as _", self.get_op(instr, 1))));
            }
            Movsx | Movsxd => {
                let read = format!(
                    "{read} as i{src} as i{dst} as u{dst}",
                    read = self.get_op(instr, 1),
                    src = op_size(instr, 1),
                    dst = op_size(instr, 0)
                );
                self.line(self.set_op(instr, 0, read));
            }

            Leave if long_mode() => {
                self.line("ctx.cpu64.regs.rsp = ctx.cpu64.regs.rbp;");
                self.line("let x = ctx.pop64();");
                self.line("ctx.cpu64.regs.rbp = x;");
            }
            // Real-mode code: BP as a word on SS:SP (Intel SDM ENTER/LEAVE, operand size 16;
            // issue 1527). The 32-bit forms (66h prefix) there have no runtime op yet.
            Leave if self.module.segment_addressed() => {
                if instr.code() != iced_x86::Code::Leavew {
                    return false;
                }
                self.line("ctx.leave16();")
            }
            Enter if self.module.segment_addressed() => {
                if instr.code() != iced_x86::Code::Enterw_imm16_imm8 {
                    return false;
                }
                let level = instr.immediate8_2nd();
                self.line(format!(
                    "ctx.enter16({}, {level:#x});",
                    self.get_op(instr, 0)
                ));
            }
            Leave => self.line("ctx.leave();"),
            Enter => {
                assert!(instr.op1_kind() == iced_x86::OpKind::Immediate8_2nd);
                let op1 = instr.immediate8_2nd();
                self.line(format!("ctx.enter({}, {:#x});", self.get_op(instr, 0), op1));
            }

            Xchg => {
                self.line(format!("let t = {};", self.get_op(instr, 0)));
                self.line(self.set_op(instr, 0, self.get_op(instr, 1)));
                self.line(self.set_op(instr, 1, "t".into()));
            }
            Nop => {}
            // x87 exception sync; our FPU never raises.
            Wait => {}

            Not => self.line(self.set_op(instr, 0, format!("!{}", self.get_op(instr, 0)))),

            Int => {
                assert!(instr.op0_kind() == iced_x86::OpKind::Immediate8);
                // A misidentified code pointer can land us on an `int` in
                // non-DOS code, where there's nothing to call.
                // A patched vector (DOS's `mov cs:[intn+1], al`) is read at run time (1766).
                let patched = self.patched_imm(instr, "u8");
                if self.module.is_dos() {
                    self.line(match patched {
                        Some(v) => format!(
                            "{{ let vector = {v}; ::dos::int(ctx, {:#x}, vector) }}",
                            instr.next_ip32()
                        ),
                        None => format!(
                            "::dos::int(ctx, {:#x}, {:#x})",
                            instr.next_ip32(),
                            instr.immediate8()
                        ),
                    });
                } else if self.module.is_flat_dos() {
                    // A software interrupt into the emulated DOS extender; execution continues
                    // with the next instruction.
                    self.line(match patched {
                        Some(v) => format!(
                            "{{ let vector = {v}; runtime::dos::int(ctx, vector, {:#x}); }}",
                            instr.next_ip32()
                        ),
                        None => format!(
                            "runtime::dos::int(ctx, {:#x}, {:#x});",
                            instr.immediate8(),
                            instr.next_ip32()
                        ),
                    });
                } else {
                    super::unsupported(format_args!("software interrupt in Windows code"));
                }
            }
            Int3 | Xgetbv | Div => super::unsupported(format_args!("not translated")),

            Cpuid if long_mode() => self.line("ctx.cpuid64();"),
            Cpuid if super::sse() => self.line("ctx.cpuid_sse2();"),
            Cpuid => self.line("ctx.cpuid();"),

            // Test a bit (CF) and set, clear or flip it.
            Bts | Btr | Btc => {
                let new = match instr.mnemonic() {
                    Bts => "v | (1 << bit)",
                    Btr => "v & !(1 << bit)",
                    _ => "v ^ (1 << bit)",
                };
                if instr.op0_kind() == iced_x86::OpKind::Memory
                    && instr.op1_kind() == iced_x86::OpKind::Register
                {
                    if self.module.segment_addressed() {
                        super::unsupported(format_args!("bit-string addressing in segmented code"));
                    }
                    // Bit-string addressing, as for Bt.
                    let off = bit_offset(instr.op1_register());
                    let addr = self.gen_addr(instr);
                    self.line(format!("let off = {off};"));
                    self.line(format!(
                        "let at = ({addr}).wrapping_add(((off >> 5) * 4) as u32);"
                    ));
                    self.line("let (v, bit) = (ctx.memory.read::<u32>(at), (off & 31) as u32);");
                    self.line("ctx.cpu.flags.set(Flags::CF, (v >> bit) & 1 != 0);");
                    self.line(format!("ctx.memory.write::<u32>(at, {new});"));
                    return true;
                }
                let size = op_size(instr, 0);
                let w = size.max(32);
                self.line(format!(
                    "let bit = ({} as u32) % {size};",
                    self.get_op(instr, 1)
                ));
                self.line(format!("let v = {} as u{w};", self.get_op(instr, 0)));
                self.line("ctx.cpu.flags.set(Flags::CF, (v >> bit) & 1 != 0);");
                self.line(self.set_op(instr, 0, format!("(({new}) as u{size})")));
            }

            // Bit scans: ZF set and the destination unchanged when the source is 0.
            Bsf | Bsr => {
                let size = op_size(instr, 0);
                let w = size.max(32);
                self.line(format!("let v = {} as u{w};", self.get_op(instr, 1)));
                self.line("ctx.cpu.flags.set(Flags::ZF, v == 0);");
                let index = if instr.mnemonic() == Bsf {
                    "v.trailing_zeros()".to_string()
                } else {
                    format!("{} - v.leading_zeros()", w - 1)
                };
                self.line(format!(
                    "if v != 0 {{ {} }}",
                    self.set_op(instr, 0, format!("({index} as u{size})"))
                ));
            }

            // tzcnt (BMI1): the count of trailing zeros, the operand's width when it is 0; CF
            // set for a 0 source, ZF for a 0 result. Compilers emit it without checking for
            // BMI1, since CPUs without it run the encoding as bsf (the same for a nonzero source).
            Tzcnt => {
                let size = op_size(instr, 0);
                self.line(format!("let v = {} as u{size};", self.get_op(instr, 1)));
                self.line("let n = v.trailing_zeros();");
                self.line("ctx.cpu.flags.set(Flags::CF, v == 0);");
                self.line("ctx.cpu.flags.set(Flags::ZF, n == 0);");
                self.line(self.set_op(instr, 0, format!("(n as u{size})")));
            }

            Bt => {
                // With a memory operand and a register index the hardware can
                // address bits outside the operand; only handle the in-range forms.
                if instr.op0_kind() == iced_x86::OpKind::Memory
                    && instr.op1_kind() == iced_x86::OpKind::Register
                    && !self.module.segment_addressed()
                {
                    // Bit-string addressing: the signed bit offset selects a dword relative to
                    // the operand's address.
                    let off = bit_offset(instr.op1_register());
                    let addr = self.gen_addr(instr);
                    self.line(format!("let off = {off};"));
                    self.line(format!(
                        "let dw = ctx.memory.read::<u32>(({addr}).wrapping_add(((off >> 5) * 4) as u32));"
                    ));
                    self.line("ctx.cpu.flags.set(Flags::CF, (dw >> (off & 31)) & 1 != 0);");
                    return true;
                }
                if instr.op0_kind() == iced_x86::OpKind::Memory
                    && instr.op1_kind() == iced_x86::OpKind::Register
                {
                    super::unsupported(format_args!("bit-string addressing in segmented code"));
                }
                let size = op_size(instr, 0);
                self.line(format!(
                    "let bit = ({} as u32) % {size};",
                    self.get_op(instr, 1)
                ));
                self.line(format!(
                    "ctx.cpu.flags.set(Flags::CF, ({} >> bit) & 1 != 0);",
                    self.get_op(instr, 0)
                ));
            }

            Lahf => {
                // AH = SF ZF 0 AF 0 PF 1 CF.
                let f = |n: &str| format!("ctx.cpu.flags.contains(Flags::{n})");
                self.line(set_reg(
                    iced_x86::Register::AH,
                    format!(
                        "(({} as u8) << 7) | (({} as u8) << 6) | (({} as u8) << 4) | (({} as u8) << 2) | 2 | ({} as u8)",
                        f("SF"),
                        f("ZF"),
                        f("AF"),
                        f("PF"),
                        f("CF")
                    ),
                ));
            }

            // A DOS program's interrupt flag lives in runtime::dos (IF), since function-mode
            // code doesn't carry the flags across calls: cli/sti set it, pushf(d)/popf(d) save and
            // restore it (Watcom's DisableInterrupts/RestoreInterrupts). Hardware interrupts
            // (dos::flat::deliver_pending) wait while it is clear. Real-mode (MZ/COM) programs
            // too, whose IRQs go to their own IVT handlers: their `cli ... sti` sections must
            // not be pre-empted by them (issue 497; Intel SDM CLI/STI/PUSHF/POPF: IF is bit 9).
            Cli if self.module.is_flat_dos() || self.module.is_dos() => self.line(format!(
                "runtime::dos::set_if_at(false, {:#x});",
                instr.ip32()
            )),
            Sti if self.module.is_flat_dos() || self.module.is_dos() => {
                self.line("runtime::dos::set_if(true);")
            }
            // pushf/popf with a 16-bit operand: flat DOS too (issue 893).
            Pushf if self.module.is_flat_dos() || self.module.is_dos() => self.line(format!(
                "ctx.{}(Flags::pushed_image((ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit()) as u16);",
                self.push16()
            )),
            Popf if self.module.is_flat_dos() || self.module.is_dos() => {
                self.line(format!("let popped_flags = ctx.{}();", self.pop16()));
                self.line(format!(
                    "runtime::dos::set_if_at(popped_flags & 0x200 != 0, {:#x});",
                    instr.ip32()
                ));
                self.line("ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_16(ctx.cpu.flags.bits(), popped_flags, true));");
            }
            Pushfd if self.module.is_flat_dos() || self.module.is_dos() => self.line(
                "ctx.push32(Flags::pushed_image((ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit()));",
            ),
            Popfd if self.module.is_flat_dos() || self.module.is_dos() => {
                self.line("let popped_flags = ctx.pop32();");
                self.line(format!(
                    "runtime::dos::set_if_at(popped_flags & 0x200 != 0, {:#x});",
                    instr.ip32()
                ));
                self.line("ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_32(ctx.cpu.flags.bits(), popped_flags, true));");
            }
            Pushf => self.line(format!(
                "ctx.{}(Flags::pushed_image(ctx.cpu.flags.bits()) as u16);",
                self.push16()
            )),
            Pushfd => self.line("ctx.push32(Flags::pushed_image(ctx.cpu.flags.bits()));"),
            Pushfq => self.line("ctx.push64(Flags::pushed_image(ctx.cpu.flags.bits()) as u64);"),
            Popfq => {
                self.line("let popped_flags = ctx.pop64() as u32;");
                self.line("ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_32(ctx.cpu.flags.bits(), popped_flags, false));");
            }
            Popf => {
                self.line(format!("let popped_flags = ctx.{}();", self.pop16()));
                self.line("ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_16(ctx.cpu.flags.bits(), popped_flags, false));");
            }
            Popfd => {
                self.line("let popped_flags = ctx.pop32();");
                self.line("ctx.cpu.flags = Flags::from_bits_retain(Flags::popped_32(ctx.cpu.flags.bits(), popped_flags, false));");
            }

            // CBW/CWDE/CDQE: sign extend to next larger ax
            Cbw => self.line(set_reg(
                iced_x86::Register::AX,
                format!("{} as i8 as i16 as u16", get_reg(iced_x86::Register::AL)),
            )),
            Cwde => self.line(set_reg(
                iced_x86::Register::EAX,
                format!("{} as i16 as i32 as u32", get_reg(iced_x86::Register::AX)),
            )),
            Bswap => {
                let size = op_size(instr, 0);
                let v = format!("({} as u{size}).swap_bytes()", self.get_op(instr, 0));
                self.line(self.set_op(instr, 0, v));
            }
            Cdqe => self.line(set_reg(
                iced_x86::Register::RAX,
                format!("{} as i32 as i64 as u64", get_reg(iced_x86::Register::EAX)),
            )),

            // CWD/CDQ/CQO: sign extend to dx:ax (64-bit code: through the register helpers,
            // so edx zero-extends).
            Cwd | Cdq | Cqo if long_mode() => {
                use iced_x86::Register::*;
                let (lo, hi, bits) = match instr.mnemonic() {
                    Cwd => (AX, DX, 16),
                    Cdq => (EAX, EDX, 32),
                    _ => (RAX, RDX, 64),
                };
                self.line(set_reg(
                    hi,
                    format!("(({} as i{bits}) >> {}) as u{bits}", get_reg(lo), bits - 1),
                ));
            }
            Cwd => self.line("ctx.cpu.regs.set_dx_ax(ctx.cpu.regs.get_ax() as i16 as i32 as u32);"),
            Cdq => self.line("ctx.cpu.regs.set_edx_eax(ctx.cpu.regs.eax as i32 as i64 as u64);"),

            // Emitted inline rather than as ctx helpers, so function mode can apply them to
            // its local flags.
            Stc => self.line("ctx.cpu.flags.set(Flags::CF, true);"),
            Clc => self.line("ctx.cpu.flags.set(Flags::CF, false);"),
            Cmc => self.line(
                "let cf = ctx.cpu.flags.contains(Flags::CF); ctx.cpu.flags.set(Flags::CF, !cf);",
            ),
            Std => self.line("ctx.cpu.flags.set(Flags::DF, true);"),
            Cld => self.line("ctx.cpu.flags.set(Flags::DF, false);"),
            Sahf => {
                // Only SF ZF AF PF CF come from AH.
                self.line(format!(
                    "let ah = {} as u32;",
                    get_reg(iced_x86::Register::AH)
                ));
                self.line("ctx.cpu.flags.set(Flags::SF, ah & 0x80 != 0);");
                self.line("ctx.cpu.flags.set(Flags::ZF, ah & 0x40 != 0);");
                self.line("ctx.cpu.flags.set(Flags::AF, ah & 0x10 != 0);");
                self.line("ctx.cpu.flags.set(Flags::PF, ah & 0x04 != 0);");
                self.line("ctx.cpu.flags.set(Flags::CF, ah & 0x01 != 0);");
            }

            Cli | Sti => {
                self.line(format!("ctx.{}();", instr_name(instr)));
            }

            // Port I/O in a flat DOS program: the emulated hardware (runtime::dos).
            In if self.module.is_flat_dos() => {
                let port = if instr.op1_kind() == iced_x86::OpKind::Immediate8 {
                    self.imm8_port(instr)
                } else {
                    self.get_op(instr, 1)
                };
                let size = op_size(instr, 0);
                self.line(format!(
                    "let input = runtime::dos::port_in(ctx, {port} as u16, {size});"
                ));
                self.line(self.set_op(instr, 0, format!("input as u{size}")));
            }
            Out if self.module.is_flat_dos() => {
                let port = if instr.op0_kind() == iced_x86::OpKind::Immediate8 {
                    self.imm8_port(instr)
                } else {
                    self.get_op(instr, 0)
                };
                let size = op_size(instr, 1);
                self.line(format!(
                    "runtime::dos::port_out(ctx, {port} as u16, {size}, {} as u32);",
                    self.get_op(instr, 1)
                ));
            }
            // Port I/O in Windows code: Windows 95 virtualized some ports for applications
            // (runtime::port_in); writes are ignored.
            In if !self.module.is_dos() => {
                self.line(format!(
                    "let input = runtime::port_in({} as u16);",
                    self.get_op(instr, 1)
                ));
                self.line(self.set_op(instr, 0, format!("input as u{}", op_size(instr, 0))));
            }
            Out if !self.module.is_dos() => {}
            // Port I/O in a real-mode program: dos::in_/out for bytes, dos::in16/out16 for words
            // (the dos crate by its absolute path: `use runtime::*` brings in runtime::dos; issue 1520)
            // (`in ax,dx`, `out dx,ax`: two byte accesses, port then port + 1).
            In => {
                assert_eq!(instr.op_count(), 2);
                let f = if op_size(instr, 0) == 16 {
                    "in16"
                } else {
                    "in_"
                };
                self.line(format!(
                    "let input = ::dos::{f}(ctx, {} as u16);",
                    self.get_op(instr, 1)
                ));
                self.line(self.set_op(instr, 0, "input".into()));
            }
            Out => {
                assert_eq!(instr.op_count(), 2);
                let port = if instr.op0_kind() == iced_x86::OpKind::Immediate8 {
                    // The Imm8 form can only reference the first 256 ports, but otherwise it's the same call.
                    self.imm8_port(instr)
                } else {
                    self.get_op(instr, 0)
                };
                let f = if op_size(instr, 1) == 16 {
                    "out16"
                } else {
                    "out"
                };
                self.line(format!(
                    "::dos::{f}(ctx, {port}, {});",
                    self.get_op(instr, 1)
                ));
            }

            Lds | Les | Lfs | Lgs | Lss => {
                assert_eq!(instr.op_count(), 2);
                if self.module.bitness() != 16 {
                    if self.module.is_flat_dos() {
                        self.flat_far_pointer_load(instr);
                        return true;
                    }
                    // Usually a junk block from a misidentified code pointer.
                    super::unsupported(format_args!("far pointer load outside 16-bit code"));
                }
                self.line(format!(
                    "let ptr = {};",
                    get_mem("u32".into(), self.gen_addr(instr)),
                ));
                self.line(format!(
                    "ctx.cpu.regs.{} = (ptr >> 16) as u16;",
                    match instr.mnemonic() {
                        Lds => "ds",
                        Les => "es",
                        Lfs => "fs",
                        Lgs => "gs",
                        Lss => "ss",
                        _ => unreachable!(),
                    }
                ));
                self.line(self.set_op(instr, 0, "ptr as u16".into()));
            }

            Xlatb => self.line(format!("ctx.xlat({});", get_reg(instr.memory_segment()))),

            // irops: the decimal adjusts, runtime ops/bcd.rs as the interpreter runs them. aam's
            // imm8 0 is a divide error: a translation gap, the interpreter delivering it.
            Aam | Aad => {
                let imm = instr.immediate8();
                if instr.mnemonic() == Aam && imm == 0 {
                    return false;
                }
                let call = if instr.mnemonic() == Aam {
                    format!(
                        "runtime::aam(ctx.cpu.regs.eax, {imm:#x}, ctx.cpu.flags.bits()) \
                         .unwrap_or((ctx.cpu.regs.eax, ctx.cpu.flags.bits()))"
                    )
                } else {
                    format!("runtime::aad(ctx.cpu.regs.eax, {imm:#x}, ctx.cpu.flags.bits())")
                };
                self.line(format!("let (bcd_eax, bcd_flags) = {call};"));
                self.line("ctx.cpu.regs.eax = bcd_eax;");
                self.line("ctx.cpu.flags = Flags::from_bits_retain(bcd_flags);");
            }
            Aaa | Aas | Daa | Das => {
                let op = match instr.mnemonic() {
                    Aaa => "runtime::BCD_AAA",
                    Aas => "runtime::BCD_AAS",
                    Daa => "runtime::BCD_DAA",
                    _ => "runtime::BCD_DAS",
                };
                self.line(format!(
                    "let (bcd_eax, bcd_flags) = runtime::bcd({op}, ctx.cpu.regs.eax, ctx.cpu.flags.bits(), {:#x});",
                    instr.ip32()
                ));
                self.line("ctx.cpu.regs.eax = bcd_eax;");
                self.line("ctx.cpu.flags = Flags::from_bits_retain(bcd_flags);");
            }

            _ => return false,
        }
        true
    }

    /// lds/les/lfs/lgs/lss in a flat DOS program's 32-bit code: a far pointer (offset, then a
    /// 16-bit selector) loaded into the register and the segment register (Intel SDM
    /// LDS/LES/LFS/LGS/LSS: a 32-bit operand reads a 6-byte m16:32, a 16-bit one a 4-byte
    /// m16:16; both parts are read before either register is written). Accesses through es, fs
    /// and gs then add the selector's base; ds and ss keep base 0 for translated accesses, but
    /// the selector is what DOS services read (X-COM: `lds edx,[saved int 08h vector]` before
    /// int 21h AX=2508h). Watcom's runtime reads the environment through the PSP:2Ch selector
    /// with lfs (samdemo; issue 1500).
    fn flat_far_pointer_load(&mut self, instr: &iced_x86::Instruction) {
        use iced_x86::Mnemonic::*;
        use iced_x86::Register;
        let sreg = match instr.mnemonic() {
            Lds => Register::DS,
            Les => Register::ES,
            Lfs => Register::FS,
            Lgs => Register::GS,
            _ => Register::SS,
        };
        let wide = op_size(instr, 0) == 32;
        let (typ, sel_at) = if wide { ("u32", 4u32) } else { ("u16", 2) };
        self.line(format!("let fp_addr: u32 = {};", self.gen_addr(instr)));
        self.line(format!(
            "let fp_off = {}; let fp_sel = {};",
            get_mem(typ.into(), "fp_addr".into()),
            get_mem("u16".into(), format!("fp_addr.wrapping_add({sel_at})")),
        ));
        // The module, not the codegen-wide flat-DOS flag set_reg reads: the same text whichever
        // module another CodeGen last set it for.
        let n = super::sreg_index(sreg).unwrap_or(0);
        self.line(format!("ctx.set_sreg({n}, fp_sel);"));
        // `lss esp`: translated code addresses the stack linearly, so esp is the offset plus
        // the new ss's base, as after `mov ss; mov esp` (gen_instr; issue 1767).
        let off = if sreg == Register::SS && instr.op0_register() == Register::ESP {
            "fp_off.wrapping_add(ctx.seg_base(2))"
        } else {
            "fp_off"
        };
        self.line(self.set_op(instr, 0, off.into()));
    }
}

/// The signed bit offset of bt/bts/btr/btc with a memory operand and a register index: the
/// register sign-extended (a 16-bit index ranges over -32768..32767 bits).
pub(super) fn bit_offset(reg: iced_x86::Register) -> String {
    let r = get_reg(reg);
    if reg.size() == 2 {
        format!("{r} as i16 as i32")
    } else {
        format!("{r} as i32")
    }
}

#[cfg(test)]
mod tests {
    use super::bit_offset;
    use iced_x86::Register;

    /// A 16-bit bit index is sign-extended, not zero-extended.
    #[test]
    fn bit_offset_sign_extends_16_bit_index() {
        assert!(bit_offset(Register::CX).ends_with(" as i16 as i32"));
        assert!(bit_offset(Register::ECX).ends_with(" as i32"));
        assert!(!bit_offset(Register::ECX).contains("i16"));
    }
}

impl CodeGen<'_> {
    /// The port of `in`/`out` imm8: read at run time when the instruction is patched (issue
    /// 1766), first into a local, since the port expression sits in a call taking ctx.
    fn imm8_port(&mut self, instr: &iced_x86::Instruction) -> String {
        match self.patched_imm(instr, "u8") {
            Some(v) => {
                self.line(format!("let port = {v} as u16;"));
                "port".into()
            }
            None => format!("{:#x}u16", instr.immediate8()),
        }
    }
}
