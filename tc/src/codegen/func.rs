//! Function mode (`tc --functions`): translate each recovered x86 function into one Rust
//! function instead of one Rust function per basic block.
//!
//! Shape of the output, for a function whose entry block is at X:
//!
//! ```ignore
//! pub fn f_X(ctx: &mut Context, entry: u32) -> u32 {
//!     let mut regs = Regs::entry(&ctx.cpu.regs); // registers and flags live in locals
//!     let mut flags = LFlags::from_flags(ctx.cpu.flags);
//!     let mut pc = entry;
//!     loop {
//!         match pc {
//!             0x... => { ...block...; pc = <successor>; }
//!             _ => { regs.spill(&mut ctx.cpu.regs); return ctx.dispatch(pc); }
//!         }
//!     }
//! }
//! ```
//!
//! - The function returns the address its `ret` popped, i.e. where the guest continues.
//! - A direct call is a Rust call. The caller compares the returned address with the one it
//!   pushed; on a mismatch (exceptions, longjmp) it returns that address upward, and the
//!   trampoline (`Context::enter_func`) eventually dispatches it.
//! - Registers are spilled to `ctx` around calls and exits. Flags are not spilled at call/ret
//!   (dead by ABI) except DF, so LLVM can delete flag computations nothing reads.
//! - A block that branches to itself becomes an inner `loop`, so simple loops never go
//!   through the `match`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iced_x86::{FlowControl, Mnemonic, OpKind};

use super::{CodeGen, get_reg};
use crate::{Block, BlockType, Instr};

pub struct Func {
    pub entry: u32,
    pub blocks: BTreeSet<u32>,
}

pub struct Partition {
    pub funcs: Vec<Func>,
    /// block address -> entry of the function that dispatch uses for it
    pub owner: BTreeMap<u32, u32>,
    /// total block instances emitted, counting blocks shared by several functions
    pub emitted_blocks: usize,
}

fn instrs(block: &Block) -> Option<&[Instr]> {
    match &block.ty {
        BlockType::Instrs(i) => Some(i),
        _ => None,
    }
}

fn near_target(instr: &iced_x86::Instruction) -> Option<u32> {
    match instr.op0_kind() {
        OpKind::NearBranch32 => Some(instr.near_branch32()),
        OpKind::NearBranch16 => Some(instr.near_branch16() as u32),
        _ => None,
    }
}

/// Intra-procedural successors and direct call targets of a block.
fn edges(block: &[Instr]) -> (Vec<u32>, Vec<u32>) {
    let last = block.last().unwrap();
    let next = last.next_ip().to_addr();
    let mut succ = Vec::new();
    let mut calls = Vec::new();
    for instr in block {
        if instr.iced.mnemonic() == Mnemonic::Call && instr.hint.is_none() {
            if let Some(t) = near_target(&instr.iced) {
                calls.push(t);
            }
        }
    }
    match last.iced.flow_control() {
        FlowControl::Next | FlowControl::Call | FlowControl::IndirectCall => succ.push(next),
        FlowControl::ConditionalBranch => {
            succ.extend(near_target(&last.iced));
            succ.push(next);
        }
        FlowControl::UnconditionalBranch => succ.extend(near_target(&last.iced)),
        FlowControl::Interrupt if last.iced.mnemonic() == Mnemonic::Int => succ.push(next),
        _ => {}
    }
    (succ, calls)
}

pub fn partition(blocks: &HashMap<u32, Block>, module_entry: u32) -> Partition {
    let mut succs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut has_pred: BTreeSet<u32> = BTreeSet::new();
    let mut entries: BTreeSet<u32> = BTreeSet::new();
    for (&addr, block) in blocks {
        let Some(instrs) = instrs(block) else { continue };
        let (s, c) = edges(instrs);
        for &t in &s {
            if t != addr {
                has_pred.insert(t);
            }
        }
        for t in c {
            if matches!(blocks.get(&t).map(|b| &b.ty), Some(BlockType::Instrs(_))) {
                entries.insert(t);
            }
        }
        succs.insert(addr, s);
    }
    if succs.contains_key(&module_entry) {
        entries.insert(module_entry);
    }
    for &addr in succs.keys() {
        if !has_pred.contains(&addr) {
            entries.insert(addr);
        }
    }

    let mut funcs = Vec::new();
    let mut assigned: BTreeSet<u32> = BTreeSet::new();
    let mut pending: Vec<u32> = entries.iter().copied().collect();
    loop {
        for entry in std::mem::take(&mut pending) {
            let mut set = BTreeSet::new();
            let mut stack = vec![entry];
            while let Some(b) = stack.pop() {
                if !succs.contains_key(&b) || !set.insert(b) {
                    continue;
                }
                for &t in &succs[&b] {
                    // Jumping to another function's entry is a tail call, not part of this one.
                    if t == entry || !entries.contains(&t) {
                        stack.push(t);
                    }
                }
            }
            assigned.extend(set.iter().copied());
            funcs.push(Func { entry, blocks: set });
        }
        // Blocks only reachable from unreachable cycles: root a function at the lowest one.
        match succs.keys().find(|a| !assigned.contains(a)) {
            Some(&a) => {
                entries.insert(a);
                pending.push(a);
            }
            None => break,
        }
    }
    funcs.sort_by_key(|f| f.entry);

    let mut owner = BTreeMap::new();
    let mut emitted_blocks = 0;
    for f in &funcs {
        emitted_blocks += f.blocks.len();
        for &b in &f.blocks {
            let o = if entries.contains(&b) { b } else { f.entry };
            owner.entry(b).or_insert(o);
            if entries.contains(&b) {
                owner.insert(b, b);
            }
        }
    }
    Partition { funcs, owner, emitted_blocks }
}

const SPILL_DF: &str = "ctx.cpu.flags.set(Flags::DF, flags.contains(Flags::DF));";

fn flag(f: &str) -> String {
    format!("flags.contains(Flags::{f})")
}

/// The condition under which a conditional jump is taken.
fn jcc_cond(m: Mnemonic) -> Option<String> {
    use Mnemonic::*;
    Some(match m {
        Je => flag("ZF"),
        Jne => format!("!{}", flag("ZF")),
        Jb => flag("CF"),
        Jae => format!("!{}", flag("CF")),
        Ja => format!("!{} && !{}", flag("CF"), flag("ZF")),
        Jbe => format!("({} || {})", flag("CF"), flag("ZF")),
        Js => flag("SF"),
        Jns => format!("!{}", flag("SF")),
        Jl => format!("({} != {})", flag("SF"), flag("OF")),
        Jge => format!("({} == {})", flag("SF"), flag("OF")),
        Jg => format!("(!{} && {} == {})", flag("ZF"), flag("SF"), flag("OF")),
        Jle => format!("({} || {} != {})", flag("ZF"), flag("SF"), flag("OF")),
        Jp => flag("PF"),
        Jnp => format!("!{}", flag("PF")),
        Jo => flag("OF"),
        Jno => format!("!{}", flag("OF")),
        Jecxz => "regs.ecx == 0".into(),
        Jcxz => "(regs.ecx & 0xffff) == 0".into(),
        _ => return None,
    })
}

/// Does generated statement text call a Context method that reads or writes the CPU state
/// behind our back (anything but ctx.memory / ctx.cpu field access)?
fn needs_sync(text: &str) -> bool {
    let bytes = text.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while let Some(off) = text[i..].find("ctx") {
        let at = i + off;
        let end = at + 3;
        i = end;
        if at > 0 && is_ident(bytes[at - 1]) || end < bytes.len() && is_ident(bytes[end]) {
            continue; // part of a longer identifier
        }
        let after = &text[end..];
        // Field accesses on memory and CPU state are rewritten or safe; anything else
        // (a method call, or ctx passed to a helper like `sahf(ctx)`) needs real state.
        if !(after.starts_with(".memory") || after.starts_with(".cpu.")) {
            return true;
        }
    }
    false
}

/// Rewrite block-mode instruction text to operate on the function's local registers/flags.
fn localize(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut line = line.to_string();
        if let Some(inner) = t.strip_prefix("ctx.push32(").and_then(|r| r.strip_suffix(");")) {
            line = format!(
                "{{ let pushed: u32 = {inner}; push32(&mut regs, &mut ctx.memory, pushed); }}"
            );
        }
        if line.contains("ctx.pop32()") {
            line = format!(
                "let popped = pop32(&mut regs, &ctx.memory); {}",
                line.replace("ctx.pop32()", "popped")
            );
        }
        out.push_str(&line);
        out.push('\n');
    }
    if needs_sync(&out) {
        // Rare instructions implemented as Context methods (string ops, cpuid, enter/leave,
        // pushad...): run them on the real CPU state. Inner text keeps using ctx.cpu.
        return format!(
            "regs.spill(&mut ctx.cpu.regs); ctx.cpu.flags = flags.to_flags();\n{text}regs.reload(&ctx.cpu.regs); flags = LFlags::from_flags(ctx.cpu.flags);\n"
        );
    }
    out.replace("ctx.cpu.regs", "regs")
        .replace("ctx.cpu.flags = Flags::from_bits_retain(", "flags = LFlags::from_bits_retain(")
        .replace("ctx.cpu.flags", "flags")
}

impl<'a> CodeGen<'a> {
    pub fn func_name(entry: u32) -> String {
        format!("f_{entry:x}")
    }

    /// Code for transferring control to block `t` from inside function `f`.
    fn goto(&mut self, f: &Func, part: &Partition, t: u32) -> String {
        if f.blocks.contains(&t) {
            return format!("pc = {t:#x};");
        }
        match part.owner.get(&t) {
            Some(&o) => format!(
                "regs.spill(&mut ctx.cpu.regs); ctx.cpu.flags = flags.to_flags(); return {}(ctx, {t:#x});",
                Self::func_name(o)
            ),
            None => {
                log::warn!("function-mode jump to unknown block {t:08x}");
                format!("regs.spill(&mut ctx.cpu.regs); return ctx.dispatch({t:#x});")
            }
        }
    }

    /// Emit one non-terminator instruction (including builtin calls, which don't end blocks).
    fn gen_func_instr(&mut self, instr: &Instr) {
        if instr.iced.mnemonic() == Mnemonic::Call {
            if let Some(func) = &instr.hint {
                self.line(format!("// {} {}", instr.ip, instr.iced));
                self.line(format!(
                    "regs.spill(&mut ctx.cpu.regs); ctx.call_builtin({:#x}, {func}); regs.reload(&ctx.cpu.regs);",
                    instr.next_ip().to_addr()
                ));
                self.line("if ctx.redirect != 0 { return std::mem::take(&mut ctx.redirect); }");
                return;
            }
        }
        let start = self.buf.len();
        if let Err(e) = self.gen_instr(instr) {
            self.line(format!("panic!({:?});", e.to_string()));
        }
        let text = self.buf.split_off(start);
        self.buf.push_str(&localize(&text));
    }

    /// Code for an indirect operand (call/jmp target) as a u32 expression on local regs.
    fn indirect_target(&self, instr: &Instr) -> String {
        let expr = match instr.iced.op0_kind() {
            OpKind::Memory => format!("ctx.memory.read::<u32>({})", self.gen_addr(&instr.iced)),
            OpKind::Register => get_reg(instr.iced.op0_register()),
            k => format!("todo!(\"indirect target {k:?}\")"),
        };
        expr.replace("ctx.cpu.regs", "regs")
    }

    fn gen_func_block(&mut self, f: &Func, part: &Partition, blocks: &HashMap<u32, Block>, addr: u32) {
        let instrs = instrs(&blocks[&addr]).unwrap();
        let last = instrs.last().unwrap();
        let next = last.next_ip().to_addr();
        let m = last.iced.mnemonic();
        let flow = last.iced.flow_control();
        let is_terminator = !(flow == FlowControl::Next
            || (m == Mnemonic::Call && last.hint.is_some()));
        let body = if is_terminator { &instrs[..instrs.len() - 1] } else { &instrs[..] };
        let self_loop = flow == FlowControl::ConditionalBranch
            && near_target(&last.iced) == Some(addr)
            && next != addr;

        self.line(format!("{addr:#x} => {{"));
        if self_loop {
            self.line("loop {");
        }
        for instr in body {
            self.gen_func_instr(instr);
        }
        if !is_terminator {
            let g = self.goto(f, part, next);
            self.line(g);
            self.line("}");
            return;
        }
        self.line(format!("// {} {}", last.ip, last.iced));
        let cond = match m {
            Mnemonic::Loop => Some("{ regs.ecx = regs.ecx.wrapping_sub(1); regs.ecx != 0 }".to_string()),
            Mnemonic::Loopne => Some(format!(
                "{{ regs.ecx = regs.ecx.wrapping_sub(1); regs.ecx != 0 && !{} }}",
                flag("ZF")
            )),
            Mnemonic::Loope => Some(format!(
                "{{ regs.ecx = regs.ecx.wrapping_sub(1); regs.ecx != 0 && {} }}",
                flag("ZF")
            )),
            _ => jcc_cond(m),
        };
        match flow {
            FlowControl::ConditionalBranch => {
                let cond = cond.unwrap_or_else(|| format!("todo!(\"{m:?}\")"));
                let target = near_target(&last.iced).unwrap();
                if self_loop {
                    self.line(format!("if {cond} {{ continue; }}"));
                    self.line("break;");
                    self.line("}");
                    let g = self.goto(f, part, next);
                    self.line(g);
                } else {
                    let gt = self.goto(f, part, target);
                    let gn = self.goto(f, part, next);
                    self.line(format!("if {cond} {{ {gt} }} else {{ {gn} }}"));
                }
            }
            FlowControl::UnconditionalBranch => {
                let g = self.goto(f, part, near_target(&last.iced).unwrap());
                self.line(g);
            }
            FlowControl::IndirectBranch => {
                // pc may land in this function (switch tables); otherwise the default arm
                // dispatches it. Flags may be live across a jump out, so spill them here.
                let t = self.indirect_target(last);
                self.line(format!("let target = {t}; ctx.cpu.flags = flags.to_flags(); pc = target;"));
            }
            FlowControl::Call | FlowControl::IndirectCall => {
                let call = match (flow, near_target(&last.iced)) {
                    (FlowControl::Call, Some(t)) => match part.owner.get(&t) {
                        Some(&o) => format!("{}(ctx, {t:#x})", Self::func_name(o)),
                        None => format!("ctx.dispatch({t:#x})"),
                    },
                    _ => {
                        let t = self.indirect_target(last);
                        self.line(format!("let target = {t};"));
                        "ctx.dispatch(target)".to_string()
                    }
                };
                self.line(format!(
                    "push32(&mut regs, &mut ctx.memory, {next:#x}); regs.spill(&mut ctx.cpu.regs); {SPILL_DF}"
                ));
                self.line(format!(
                    "let ret = {call}; regs.reload(&ctx.cpu.regs); if ret != {next:#x} {{ return ret; }}"
                ));
                let g = self.goto(f, part, next);
                self.line(g);
            }
            FlowControl::Return if m == Mnemonic::Ret => {
                let n = if last.iced.op_count() == 1 { last.iced.immediate16() as u32 } else { 0 };
                self.line(format!(
                    "let ret = pop32(&mut regs, &ctx.memory); regs.esp = regs.esp.wrapping_add({n}); \
                     regs.spill(&mut ctx.cpu.regs); {SPILL_DF} return ret;"
                ));
            }
            _ => {
                self.line(format!(
                    "panic!(\"unsupported terminator in function mode: {}\");",
                    last.iced
                ));
            }
        }
        self.line("}");
    }

    pub fn gen_function(&mut self, f: &Func, part: &Partition, blocks: &HashMap<u32, Block>) {
        self.line(format!(
            "pub fn {}(ctx: &mut Context, entry: u32) -> u32 {{",
            Self::func_name(f.entry)
        ));
        self.line("let mut regs = Regs::entry(&ctx.cpu.regs); let mut flags = LFlags::from_flags(ctx.cpu.flags); let mut pc = entry;");
        self.line("loop { match pc {");
        for &b in &f.blocks {
            self.gen_func_block(f, part, blocks, b);
        }
        self.line("_ => { regs.spill(&mut ctx.cpu.regs); return ctx.dispatch(pc); }");
        self.line("} }");
        self.line("}\n");
    }
}
