//! What the analyses refuse or guess: `<out>/refused.tsv`, written with TC_DATAFLOW_STATS set
//! (deusex-web issue 3010; doc/tcir-refusals/refusals.py reads it). One row per function
//!
//! ```text
//! func  <entry>  <instructions>  <blocks>  <ir|rust>
//! ```
//!
//! and one per function, analysis, reason and address (the first of each reason)
//!
//! ```text
//! why   <entry>  <analysis>      <reason>  <address or ->
//! ```
//!
//! A split function's chunks count as one function, but for the lowering, which each chunk
//! passes or fails on its own (`func` rows then name the chunk and its function).
//!
//! The analyses: `lowering` (tcir.rs try_ir), `x87 depth` (FpuDepth, and an instruction that
//! reads below the depth it proves), `x87 return` (a call whose x87 effect is guessed), `control
//! word` (x87cw.rs), `direct call` (llvm_abi.rs: the values a direct call may pass and leave in
//! registers) and `leaf` (llvm_leaf.rs: a function without calls that no caller may inline).
//!
//! `<out>/x87calls.tsv`, to find guesses that are wrong: what each function does to the x87 stack
//! as its code says (`Net`),
//!
//! ```text
//! net   <entry>  <effect or ?>  <firm|guess>  <where its paths disagree, or ->
//! ```
//!
//! firm if no guess is in it, and what follows each call suggests (`returns_float`):
//!
//! ```text
//! call  <entry>  <address>  <callee, import's name or ->  <1 a float, 0 none>  <guess|known>
//! ```
//!
//! `guess` where FpuDepth goes by it.

use super::*;
use std::borrow::Cow;
use std::fmt::Write;

type Row = (u32, &'static str, Cow<'static, str>, Option<u32>);

/// FpuDepth, noting the block it is in when it gives up.
struct At<'p> {
    depth: FpuDepth<'p>,
    block: u32,
}

impl Analysis for At<'_> {
    type State = usize;
    type Err = &'static str;

    fn transfer(&mut self, cfg: &Cfg, b: u32, d: &mut usize) -> Result<(), &'static str> {
        self.block = b;
        self.depth.transfer(cfg, b, d)
    }

    fn join(&mut self, into: &mut usize, d: &usize) -> Result<bool, &'static str> {
        self.depth.join(into, d)
    }

    fn exit(&mut self, to: u32, d: &usize) -> Result<(), &'static str> {
        self.depth.exit(to, d)
    }
}

/// The address of the last instruction of `b`.
fn last(cfg: &Cfg, b: u32) -> u32 {
    cfg.code(b).last().map_or(b, |i| i.ip.to_addr())
}

fn depth(cfg: &Cfg, part: &Partition, ret_depths: &HashMap<u32, usize>) -> Vec<Row> {
    let entry = cfg.f.entry;
    let mut a = At {
        depth: FpuDepth {
            extra: None,
            part,
            ret_depths,
            after_call: HashMap::new(),
            call_effect: HashMap::new(),
            ret: None,
        },
        block: entry,
    };
    let depths = match dataflow::forward(cfg, &mut a, entry, 0) {
        Ok(d) => d,
        Err(why) => return vec![(entry, "x87 depth", why.into(), Some(last(cfg, a.block)))],
    };
    // The proof only counts: find an operand it has no value for.
    let mut info = iced_x86::InstructionInfoFactory::new();
    for (&b, &depth) in &depths {
        let mut d = depth as i32;
        for (k, i) in cfg.code(b).iter().enumerate() {
            let m = i.iced.mnemonic();
            let pops = |i: &Instr| {
                i.iced.mnemonic() == Mnemonic::Ffree
                    && i.iced.op0_register() == iced_x86::Register::ST0
            };
            if is_fpu_state_image(m) {
                // As the analysis: fnsave empties the stack, a restore keeps the depth.
                if matches!(m, Mnemonic::Fnsave | Mnemonic::Fsave) {
                    d = 0;
                }
            } else if let Some(&after) = a.depth.after_call.get(&i.ip.to_addr()) {
                d = after as i32;
            } else if is_fpu(&i.iced) {
                let below = info.info(&i.iced).used_registers().iter().any(|r| {
                    use iced_x86::{OpAccess::*, Register};
                    r.register().is_st()
                        && matches!(r.access(), Read | CondRead | ReadWrite | ReadCondWrite)
                        && r.register() as i32 - Register::ST0 as i32 >= d
                });
                if below {
                    let at = Some(i.ip.to_addr());
                    return vec![(entry, "x87 depth", "operand below the depth".into(), at)];
                }
                if pops(i) {
                    d -= 1;
                } else if m != Mnemonic::Fincstp || k == 0 || !pops(&cfg.code(b)[k - 1]) {
                    d -= i.iced.fpu_stack_increment_info().increment();
                }
            }
        }
    }
    Vec::new()
}

/// The calls whose x87 effect FpuDepth guesses from the code after them.
fn guesses(cfg: &Cfg, part: &Partition, ret_depths: &HashMap<u32, usize>) -> Vec<Row> {
    let mut v = Vec::new();
    for &b in &cfg.f.blocks {
        let code = cfg.code(b);
        for (k, i) in code.iter().enumerate() {
            if !matches!(
                i.iced.flow_control(),
                FlowControl::Call | FlowControl::IndirectCall
            ) {
                continue;
            }
            let c = CallSite::new(cfg, code, k);
            let kind = match c.callee {
                Callee::Import(h) if builtin_fpu_effect(&h).is_some() => continue,
                Callee::Import(_) => [
                    "system call, taken as none",
                    "system call, taken as a float",
                ],
                Callee::Code(t) => {
                    if (part.owner.get(&t)).is_some_and(|o| ret_depths.contains_key(o)) {
                        continue;
                    }
                    [
                        "unanalyzed callee, taken as none",
                        "unanalyzed callee, taken as a float",
                    ]
                }
                Callee::Pointer => [
                    "call through a pointer, taken as none",
                    "call through a pointer, taken as a float",
                ],
            };
            let why = kind[c.float as usize];
            v.push((cfg.f.entry, "x87 return", why.into(), Some(i.ip.to_addr())));
        }
    }
    v
}

/// What a function does to the x87 stack, relative to the depth it is entered with: FpuDepth
/// without its refusals. A call does what its callee's `Net` says, or else what is guessed.
struct Net<'p> {
    part: &'p Partition,
    known: &'p HashMap<u32, Effect>,
    /// The effect at the first `ret` or tail jump, and the first block where two paths (or two
    /// returns) disagree.
    ret: Option<(i32, bool)>,
    uneven: Option<u32>,
}

#[derive(Clone, Copy, PartialEq)]
struct Effect {
    /// None: no return, or a jump to code without one.
    net: Option<(i32, bool)>,
    uneven: Option<u32>,
}

impl Net<'_> {
    fn leave(&mut self, at: u32, (d, firm): (i32, bool)) {
        match &mut self.ret {
            None => self.ret = Some((d, firm)),
            Some((old, f)) => {
                *f &= firm;
                if *old != d {
                    self.uneven.get_or_insert(at);
                }
            }
        }
    }

    fn of(&self, target: u32) -> Option<(i32, bool)> {
        let owner = self.part.owner.get(&target)?;
        let whole = self.part.split.get(owner).unwrap_or(owner);
        self.known.get(whole).filter(|e| e.uneven.is_none())?.net
    }
}

impl Analysis for Net<'_> {
    type State = (u32, i32, bool);
    type Err = ();

    fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut Self::State) -> Result<(), ()> {
        let code = cfg.code(b);
        let (_, mut d, mut firm) = *s;
        for (k, i) in code.iter().enumerate() {
            let m = i.iced.mnemonic();
            let st0 = |i: &Instr| {
                i.iced.mnemonic() == Mnemonic::Ffree
                    && i.iced.op0_register() == iced_x86::Register::ST0
            };
            match i.iced.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall => {
                    let c = CallSite::new(cfg, code, k);
                    let effect = match c.callee {
                        Callee::Import(h) => builtin_fpu_effect(&h).map(|e| (e, true)),
                        Callee::Code(t) => self.of(t),
                        Callee::Pointer => None,
                    };
                    let (e, f) = effect.unwrap_or((c.float as i32, false));
                    d += e;
                    firm &= f;
                }
                FlowControl::Return => self.leave(b, (d, firm)),
                _ if is_fpu_state_image(m) => {}
                _ if st0(i) => d -= 1,
                _ if m == Mnemonic::Fincstp && k > 0 && st0(&code[k - 1]) => {}
                _ if is_fpu(&i.iced) => d -= i.iced.fpu_stack_increment_info().increment(),
                _ => {}
            }
        }
        *s = (b, d, firm);
        Ok(())
    }

    fn join(&mut self, into: &mut Self::State, s: &Self::State) -> Result<bool, ()> {
        if into.1 != s.1 {
            self.uneven.get_or_insert(s.0);
        }
        let less = into.2 && !s.2;
        into.2 &= s.2;
        Ok(less)
    }

    fn exit(&mut self, to: u32, s: &Self::State) -> Result<(), ()> {
        if let Some((e, f)) = self.of(to) {
            self.leave(s.0, (s.1 + e, s.2 && f));
        }
        Ok(())
    }
}

enum Callee {
    Import(String),
    Code(u32),
    Pointer,
}

struct CallSite {
    callee: Callee,
    float: bool,
}

impl CallSite {
    /// The call at `code[k]`, resolved as FpuDepth resolves it.
    fn new(cfg: &Cfg, code: &[Instr], k: usize) -> CallSite {
        let i = &code[k];
        let target = near_target(&i.iced).map(|t| resolve_call(cfg.blocks, t));
        let hint = match target {
            Some(CallTarget::Builtin(h)) => Some(h),
            _ => i.hint.as_deref(),
        };
        let next = cfg.blocks.get(&i.iced.next_ip32()).and_then(instrs);
        let after = match hint {
            Some(_) => &code[k + 1..],
            None => next.unwrap_or(&[]),
        };
        CallSite {
            float: returns_float(cfg.blocks, after) != 0,
            callee: match (hint, target) {
                (Some(h), _) => Callee::Import(h.to_string()),
                (_, Some(CallTarget::Code(t))) => Callee::Code(t),
                _ => Callee::Pointer,
            },
        }
    }
}

/// `<outdir>/x87calls.tsv` (module doc).
fn x87_calls(
    whole: &BTreeMap<u32, BTreeSet<u32>>,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
) -> String {
    let funcs: Vec<Func> = (whole.iter())
        .map(|(&entry, blocks)| Func {
            entry,
            blocks: blocks.clone(),
        })
        .collect();
    let cfgs: Vec<Cfg> = (funcs.iter())
        .map(|f| Cfg::new(f, blocks, &part.jump_targets))
        .collect();
    let mut known: HashMap<u32, Effect> = HashMap::new();
    for _ in 0..12 {
        let mut changed = false;
        for cfg in &cfgs {
            let mut a = Net {
                part,
                known: &known,
                ret: None,
                uneven: None,
            };
            let _ = dataflow::forward(cfg, &mut a, cfg.f.entry, (cfg.f.entry, 0, true));
            let e = Effect {
                net: a.ret,
                uneven: a.uneven,
            };
            changed |= known.insert(cfg.f.entry, e) != Some(e);
        }
        if !changed {
            break;
        }
    }
    let mut out = String::new();
    for cfg in &cfgs {
        let entry = cfg.f.entry;
        let e = known[&entry];
        let net = e.net.map_or("?".to_string(), |(d, _)| d.to_string());
        let firm = if e.net.is_some_and(|n| n.1) {
            "firm"
        } else {
            "guess"
        };
        let uneven = e.uneven.map_or("-".to_string(), |a| format!("{a:x}"));
        let _ = writeln!(out, "net\t{entry:x}\t{net}\t{firm}\t{uneven}");
        for &b in &cfg.f.blocks {
            let code = cfg.code(b);
            for (k, i) in code.iter().enumerate() {
                if !matches!(
                    i.iced.flow_control(),
                    FlowControl::Call | FlowControl::IndirectCall
                ) {
                    continue;
                }
                let c = CallSite::new(cfg, code, k);
                let (callee, known) = match c.callee {
                    Callee::Code(t) => (
                        format!("{t:x}"),
                        (part.owner.get(&t)).is_some_and(|o| ret_depths.contains_key(o)),
                    ),
                    Callee::Pointer => ("-".to_string(), false),
                    Callee::Import(h) => {
                        let known = builtin_fpu_effect(&h).is_some();
                        (h, known)
                    }
                };
                let _ = writeln!(
                    out,
                    "call\t{entry:x}\t{:x}\t{callee}\t{}\t{}",
                    i.ip.to_addr(),
                    c.float as u8,
                    if known { "known" } else { "guess" }
                );
            }
        }
    }
    out
}

/// Write `<outdir>/refused.tsv` (module doc).
pub(in super::super) fn write(
    outdir: &str,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
    ir: &crate::codegen::tcir::Ir,
    flat_dos: bool,
) -> std::io::Result<()> {
    let mut whole: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for f in &part.funcs {
        let entry = *part.split.get(&f.entry).unwrap_or(&f.entry);
        whole.entry(entry).or_default().extend(&f.blocks);
    }
    let count = |b: &BTreeSet<u32>| -> usize {
        b.iter()
            .filter_map(|b| blocks.get(b).and_then(instrs))
            .map(|i| i.len())
            .sum()
    };
    let refused: BTreeSet<u32> = ir.unlowered.iter().map(|u| u.0).collect();
    let mut out = String::new();
    for f in &part.funcs {
        let _ = writeln!(
            out,
            "func\t{:x}\t{}\t{}\t{}\t{:x}",
            f.entry,
            count(&f.blocks),
            f.blocks.len(),
            if refused.contains(&f.entry) {
                "rust"
            } else {
                "ir"
            },
            part.split.get(&f.entry).unwrap_or(&f.entry),
        );
    }
    let mut rows: Vec<Row> = Vec::new();
    for &(e, why, at) in &ir.unlowered {
        // Which instruction: one kind having a test case says nothing of the others.
        let why = match at {
            Some((_, m)) if why.starts_with("unsupported") => format!("{why} {m:?}").into(),
            _ => why.into(),
        };
        rows.push((e, "lowering", why, at.map(|a| a.0)));
    }
    let calls = x87_calls(&whole, part, blocks, ret_depths);
    std::fs::write(format!("{outdir}/x87calls.tsv"), calls)?;
    for (entry, blocks_of) in whole {
        let f = Func {
            entry,
            blocks: blocks_of,
        };
        let cfg = Cfg::new(&f, blocks, &part.jump_targets);
        rows.extend(depth(&cfg, part, ret_depths));
        rows.extend(guesses(&cfg, part, ret_depths));
    }
    super::super::x87cw::keeps_noting(part, blocks, flat_dos, &mut |e, at, why| {
        rows.push((e, "control word", why.into(), at));
    });
    for r in &ir.regions {
        for (analysis, why) in crate::llvm::refusals(r) {
            rows.push((r.pc, analysis, why.into(), None));
        }
    }
    let mut seen = BTreeSet::new();
    for (e, analysis, why, at) in rows {
        if seen.insert((e, analysis, why.clone())) {
            let at = at.map_or("-".to_string(), |a| format!("{a:x}"));
            let _ = writeln!(out, "why\t{e:x}\t{analysis}\t{why}\t{at}");
        }
    }
    std::fs::write(format!("{outdir}/refused.tsv"), out)
}
