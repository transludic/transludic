//! tc --report-dos-services <file>: the DOS services a DOS program's code asks for, as the dos
//! crate names them (dos/src/services.rs): `int N` with the function in AH/AX where a constant
//! reaches it, `in`/`out` with a constant port, and references to the memory-mapped regions.
//! Read from the code discovery found (the blocks tc would translate), with no run: the
//! pre-translation test gate (deusex-web tools/api_coverage.py) counts each as a required
//! function of the game.
//!
//! Constants: a light forward propagation, as constflow's. Within a block, then into a block
//! from what all its direct predecessors agree on, if all were seen (blocks in address order; a
//! loop head reached by its back edge starts empty, as does a block nothing jumps or falls to).
//! Tracked: the known bytes of the general registers; DX as an unknown base plus a constant
//! (`mov dx, [base]; add dx, 0Ch`: a Sound Blaster register at the base BLASTER names);
//! registers holding the address of a memory slot (`lea edx, [esp+10h]`, `mov edx, esp`,
//! `mov ebx, offset regs`); and the known bytes stored to slots (base register + displacement,
//! or an absolute address; a store through another base doesn't forget them: frames are
//! addressed through one register at a time, in practice). A call forgets everything.
//!
//! Watcom's int386/int386x (`int386(N, &in, &out)`: eax = N, edx = &in, the function in the
//! REGS' ax at offset 0, bl at 4) end in a table of `int N; ret` stubs, entered at a computed
//! address. The table's sites are not listed. Instead: the functions that reach an instruction
//! referring to the table (the core), and up the calls from there, every function that calls
//! one of those with an unknown eax (the vector passed through: int386x, int386, a program's
//! own wrapper), are int386 functions; a call to one with a constant eax is a use of that
//! vector, with the function read from the slot edx points at.
//!
//! Where the function is unknown the vector's wildcard is listed (`int21:*`; `int21:44.*` for
//! a known AH with an unknown subfunction), and `port:*/out` for an unknown port; those sites
//! are listed as unresolved, with the instructions before them. DPMI 0300h (simulate a
//! real-mode interrupt) adds `int<BL>:*` for a constant BL, else every vector the dos crate
//! simulates.

use crate::{BlockType, Instr, State};
use dos::services::{Selector, has_subfunction, int_name, mem_name, port_name, selector};
use iced_x86::{
    FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Passes over the blocks at most (see run).
const MAX_PASSES: usize = 8;

/// The vectors DPMI 0300h simulates (dos/src/flat/dpmi.rs simulate_rm_int).
const RM_VECTORS: [u8; 5] = [0x10, 0x16, 0x1a, 0x21, 0x33];

/// A memory slot: base register (Register::None: an absolute address) and displacement.
type Slot = (Register, i32);

/// The general registers tracked, by their 32-bit name.
const GPRS: [Register; 7] = [
    Register::EAX,
    Register::EBX,
    Register::ECX,
    Register::EDX,
    Register::ESI,
    Register::EDI,
    Register::EBP,
];

fn gpr_index(full: Register) -> Option<usize> {
    GPRS.iter().position(|&r| r == full)
}

/// A register operand's bytes within its 32-bit register: (first byte, count).
fn reg_bytes(r: Register) -> Option<(usize, Register, usize)> {
    use Register::*;
    let full = r.full_register32();
    gpr_index(full)?;
    let (first, n) = match r {
        AH | BH | CH | DH => (1, 1),
        AL | BL | CL | DL | SIL | DIL | BPL => (0, 1),
        AX | BX | CX | DX | SI | DI | BP => (0, 2),
        EAX | EBX | ECX | EDX | ESI | EDI | EBP => (0, 4),
        _ => return Option::None,
    };
    Some((first, full, n))
}

#[derive(Clone, Default, PartialEq)]
struct K {
    /// Known bytes of each of GPRS.
    bytes: [[Option<u8>; 4]; 7],
    /// DX holds an unknown base plus a constant: (the global the base was loaded from, 0 if
    /// none, the constant).
    dx_rel: Option<(u32, i32)>,
    /// Registers (full) holding the address of a slot.
    addr: HashMap<Register, Slot>,
    /// Known bytes in memory slots.
    mem: HashMap<Slot, u8>,
    /// Registers (full) holding a value derived from a register's value at a function's entry:
    /// (the function, that register).
    sym: HashMap<Register, (u32, Register)>,
}

impl K {
    fn meet(&mut self, o: &K) {
        for i in 0..GPRS.len() {
            for b in 0..4 {
                if self.bytes[i][b] != o.bytes[i][b] {
                    self.bytes[i][b] = None;
                }
            }
        }
        if self.dx_rel != o.dx_rel {
            self.dx_rel = None;
        }
        self.addr.retain(|r, s| o.addr.get(r) == Some(s));
        self.mem.retain(|s, v| o.mem.get(s) == Some(v));
        self.sym.retain(|r, s| o.sym.get(r) == Some(s));
    }

    /// At a function's entry (a call target): only the registers' entry values are known.
    fn entry(f: u32) -> K {
        K {
            sym: GPRS.iter().map(|&r| (r, (f, r))).collect(),
            ..K::default()
        }
    }

    fn get(&self, r: Register) -> Option<u32> {
        let (first, full, n) = reg_bytes(r)?;
        let b = &self.bytes[gpr_index(full)?];
        let mut v = 0u32;
        for i in 0..n {
            v |= (b[first + i]? as u32) << (8 * i);
        }
        Some(v)
    }

    fn byte(&self, r: Register) -> Option<u8> {
        self.get(r).map(|v| v as u8)
    }

    /// Set `r` to `v` (None: unknown); a write to a part of a register keeps the rest.
    fn set(&mut self, r: Register, v: Option<u32>) {
        let Some((first, full, n)) = reg_bytes(r) else {
            return;
        };
        let Some(gi) = gpr_index(full) else { return };
        for i in 0..n {
            self.bytes[gi][first + i] = v.map(|v| (v >> (8 * i)) as u8);
        }
        self.addr.remove(&full);
        self.sym.remove(&full);
        if full == Register::EDX {
            // A whole DX from somewhere unknown: a base (an add of a constant may follow).
            self.dx_rel = if v.is_none() && first == 0 && n >= 2 {
                Some((0, 0))
            } else {
                None
            };
        }
    }

    /// A write we don't model to `reg`.
    fn clobber(&mut self, reg: Register) {
        if reg_bytes(reg).is_some() {
            self.set(reg, None);
            return;
        }
        let full = reg.full_register32();
        self.addr.remove(&full);
        self.sym.remove(&full);
        if full == Register::ESP {
            self.addr.retain(|_, s| s.0 != Register::ESP);
            self.mem.retain(|s, _| s.0 != Register::ESP);
        }
    }

    fn forget_regs(&mut self) {
        self.bytes = Default::default();
        self.dx_rel = None;
        self.addr.clear();
        self.sym.clear();
    }

    /// After a call: memory and the registers callers can't rely on are unknown; esi, edi and
    /// ebp survive (callee-saved in Watcom's and Microsoft's conventions alike).
    fn after_call(&mut self) {
        let keep = [Register::ESI, Register::EDI, Register::EBP];
        for (i, r) in GPRS.iter().enumerate() {
            if !keep.contains(r) {
                self.bytes[i] = [None; 4];
                self.sym.remove(r);
            }
        }
        self.dx_rel = None;
        self.addr.clear();
        self.mem.clear();
    }

    fn store(&mut self, slot: Option<Slot>, size: usize, v: Option<u32>) {
        let Some((b, d)) = slot else {
            self.mem.clear();
            return;
        };
        for i in 0..size.max(1) {
            let at = (b, d.wrapping_add(i as i32));
            match v {
                Some(v) if i < 4 => {
                    self.mem.insert(at, (v >> (8 * i)) as u8);
                }
                _ => {
                    self.mem.remove(&at);
                }
            }
        }
    }

    fn load(&self, slot: Slot, size: usize) -> Option<u32> {
        let mut v = 0u32;
        for i in 0..size.min(4) {
            v |= (*self.mem.get(&(slot.0, slot.1.wrapping_add(i as i32)))? as u32) << (8 * i);
        }
        Some(v)
    }

    /// Where a register points: a slot it holds the address of, or a constant address.
    fn points_to(&self, r: Register) -> Option<Slot> {
        if let Some(&s) = self.addr.get(&r) {
            return Some(s);
        }
        let v = self.get(r)?;
        (v >= 0x1000).then_some((Register::None, v as i32))
    }
}

/// A memory operand's slot: base (or none) + displacement, no index.
fn slot(x: &Instruction) -> Option<Slot> {
    if x.memory_index() != Register::None {
        return None;
    }
    let base = x.memory_base();
    if base == Register::EIP || base == Register::RIP {
        return None;
    }
    Some((base.full_register32(), x.memory_displacement32() as i32))
}

#[derive(Default)]
struct Report {
    /// key -> (sites, first site, how: "const", "wildcard", "int386", "base-relative" ...)
    services: BTreeMap<String, (u32, u32, &'static str)>,
    unresolved: Vec<(u32, String)>,
    notes: Vec<String>,
}

impl Report {
    fn add(&mut self, key: String, at: u32, how: &'static str) {
        let e = self.services.entry(key).or_insert((0, at, how));
        e.0 += 1;
        e.1 = e.1.min(at);
    }

    /// List `int vector` with what is known of AH, AL and BL; false if its function is unknown.
    fn add_int(
        &mut self,
        vector: u8,
        ah: Option<u8>,
        al: Option<u8>,
        bl: Option<u8>,
        at: u32,
        how: &'static str,
    ) -> bool {
        let name = match (selector(vector), ah, al) {
            (Selector::None, _, _) => int_name(vector, 0),
            (Selector::Ah, Some(ah), _) if !has_subfunction(vector, ah) => {
                int_name(vector, (ah as u16) << 8)
            }
            (Selector::Ah, Some(ah), Some(al)) | (Selector::Ax, Some(ah), Some(al)) => {
                int_name(vector, (ah as u16) << 8 | al as u16)
            }
            (Selector::Ah, Some(ah), None) => format!("int{vector:02X}:{ah:02X}.*"),
            _ => format!("int{vector:02X}:*"),
        };
        let known = !name.ends_with('*');
        // DPMI 0300h: the real-mode interrupt it simulates.
        if name == "int31:0300" {
            match bl {
                Some(n) if selector(n) != Selector::None => {
                    self.add(format!("int{n:02X}:*"), at, "dpmi-0300")
                }
                Some(n) => self.add(int_name(n, 0), at, "dpmi-0300"),
                None => {
                    for n in RM_VECTORS {
                        self.add(format!("int{n:02X}:*"), at, "dpmi-0300-unknown-bl");
                    }
                }
            }
        }
        self.add(name, at, if known { how } else { "wildcard" });
        known
    }
}

/// The successor block addresses of a block.
fn successors(state: &State, instrs: &[Instr]) -> Vec<u32> {
    let Some(last) = instrs.last() else {
        return vec![];
    };
    let next = last.next_ip().to_addr();
    let target = || {
        last.ip
            .with_local(last.iced.near_branch_target() as u32)
            .to_addr()
    };
    let mut out = vec![];
    match last.iced.flow_control() {
        FlowControl::Next
        | FlowControl::Interrupt
        | FlowControl::Call
        | FlowControl::IndirectCall => out.push(next),
        FlowControl::ConditionalBranch => {
            out.push(next);
            out.push(target());
        }
        FlowControl::UnconditionalBranch => out.push(target()),
        FlowControl::IndirectBranch => {
            if let Some(ts) = state.jump_targets.get(&last.ip.to_addr()) {
                out.extend(ts.iter().copied());
            }
        }
        _ => {}
    }
    out
}

/// Tables of `int N; ret` stubs (Watcom's int386) in the code: address ranges of runs of at
/// least 8 consecutive stubs.
fn stub_tables(state: &State) -> Vec<std::ops::Range<u32>> {
    let code = state.module.code_memory();
    let b = |a: u32| state.mem.read::<u8>(a);
    // A 3-byte cell: `int N; ret`, or int 3's one-byte form with a ret and a pad.
    let stub = |a: u32| {
        a.checked_add(2).is_some_and(|e| e < code.end)
            && ((b(a) == 0xcd && b(a + 2) == 0xc3)
                || (b(a) == 0xcc && (b(a + 1) == 0xc3 || b(a + 2) == 0xc3)))
    };
    let mut out = vec![];
    let mut a = code.start;
    while a.checked_add(2).is_some_and(|e| e < code.end) {
        if b(a) == 0xcd && stub(a) {
            let start = a;
            let mut end = a + 3;
            while stub(end) {
                end += 3;
            }
            if (end - start) / 3 >= 8 {
                out.push(start..end);
                a = end;
                continue;
            }
        }
        a += 1;
    }
    out
}

struct CallSite {
    at: u32,
    target: u32,
    /// Each of GPRS: its constant, and the entry value it derives from.
    consts: [Option<u32>; 7],
    syms: [Option<(u32, Register)>; 7],
    /// The function and BL in the REGS edx points at (int386's `in`).
    ax: Option<u16>,
    bl: Option<u8>,
}

pub fn run(state: &State, out: &str, exe: &str) -> anyhow::Result<()> {
    let flat = state.module.is_flat_dos();
    let mut addrs: Vec<u32> = state
        .blocks
        .iter()
        .filter(|(_, b)| matches!(b.ty, BlockType::Instrs(_)))
        .map(|(&a, _)| a)
        .collect();
    addrs.sort();
    let mut preds: HashMap<u32, Vec<u32>> = HashMap::new();
    for &a in &addrs {
        if let BlockType::Instrs(instrs) = &state.blocks[&a].ty {
            for s in successors(state, instrs) {
                preds.entry(s).or_default().push(a);
            }
        }
    }
    let tables = stub_tables(state);
    let in_table = |v: u32| tables.iter().any(|t| t.contains(&v));
    // Call targets: function entries.
    let mut entries: HashSet<u32> = HashSet::new();
    for &a in &addrs {
        if let BlockType::Instrs(instrs) = &state.blocks[&a].ty {
            for i in instrs
                .iter()
                .filter(|i| i.iced.flow_control() == FlowControl::Call)
            {
                entries.insert(
                    i.ip.with_local(i.iced.near_branch_target() as u32)
                        .to_addr(),
                );
            }
        }
    }
    let mut info = InstructionInfoFactory::new();
    // Passes to a fixpoint: a block starts from what its predecessors' exits agree on (this
    // pass's, else the last pass's; a predecessor not yet seen is left out at first, so loops
    // start optimistic and settle); stores to globals are those of the last pass.
    let mut prev_exit: HashMap<u32, K> = HashMap::new();
    // Blocks whose exit still changed in the last pass: in the last pass allowed (no fixpoint),
    // a block after one of them starts with nothing known.
    let mut unstable: HashSet<u32> = HashSet::new();
    let mut globals: Globals = HashMap::new();
    let mut pass = 0;
    let (mut rep, calls, mut int386, table_unknown, n_instrs) = loop {
        pass += 1;
        let mut exit: HashMap<u32, K> = HashMap::new();
        let mut g2: Globals = HashMap::new();
        let mut rep = Report::default();
        let mut calls: Vec<CallSite> = Vec::new();
        // int386 functions: function -> the register it takes the vector in.
        let mut int386: HashMap<u32, Register> = HashMap::new();
        let mut table_unknown = 0;
        let mut n_instrs = 0usize;
        for &a in &addrs {
            let BlockType::Instrs(instrs) = &state.blocks[&a].ty else {
                continue;
            };
            // Entry state: a function's entry values; else what its predecessors agree on.
            let mut k = match preds.get(&a) {
                _ if entries.contains(&a) => K::entry(a),
                Some(ps) if pass >= MAX_PASSES && ps.iter().any(|p| unstable.contains(p)) => {
                    K::default()
                }
                Some(ps) => {
                    let mut seen = ps
                        .iter()
                        .filter_map(|p| exit.get(p).or_else(|| prev_exit.get(p)));
                    match seen.next() {
                        Some(first) => {
                            let mut k = first.clone();
                            for o in seen {
                                k.meet(o);
                            }
                            k
                        }
                        None => K::default(),
                    }
                }
                None => K::default(),
            };
            for (idx, ins) in instrs.iter().enumerate() {
                n_instrs += 1;
                let x = &ins.iced;
                let at = ins.ip.to_addr();
                regions(&mut rep, x, flat, at);
                if !tables.is_empty() && refers_to(x, &in_table) {
                    // The core: the register the stub's address is computed from holds the vector.
                    let from = [x.memory_base(), x.memory_index(), r0_of(x)]
                        .into_iter()
                        .filter(|r| *r != Register::None)
                        .find_map(|r| k.sym.get(&r.full_register32()).copied());
                    match from {
                        Some((f, r)) => {
                            int386.entry(f).or_insert(r);
                        }
                        None => {
                            table_unknown += 1;
                            rep.unresolved.push((
                                at,
                                format!("{x}: stub table address from an unknown vector"),
                            ));
                        }
                    }
                }
                match x.mnemonic() {
                    Mnemonic::Int => {
                        let n = x.immediate8();
                        if !in_table(at) {
                            let (ah, al, bl) = (
                                k.byte(Register::AH),
                                k.byte(Register::AL),
                                k.byte(Register::BL),
                            );
                            if !rep.add_int(n, ah, al, bl, at, "const") {
                                rep.unresolved.push((
                                    at,
                                    format!(
                                        "{x} (function unknown) after: {}",
                                        context(instrs, idx)
                                    ),
                                ));
                            }
                        }
                        // Results come back in any register.
                        k.forget_regs();
                        continue;
                    }
                    Mnemonic::In
                    | Mnemonic::Out
                    | Mnemonic::Insb
                    | Mnemonic::Insw
                    | Mnemonic::Insd
                    | Mnemonic::Outsb
                    | Mnemonic::Outsw
                    | Mnemonic::Outsd => {
                        let dx = k.get(Register::DX);
                        if !port_site(&mut rep, x, dx, k.dx_rel, &globals, at) {
                            rep.unresolved.push((
                                at,
                                format!("{x} (port unknown) after: {}", context(instrs, idx)),
                            ));
                        }
                    }
                    _ => {}
                }
                if x.flow_control() == FlowControl::Call {
                    let target = ins.ip.with_local(x.near_branch_target() as u32).to_addr();
                    let regs = k.points_to(Register::EDX);
                    let ax = regs.and_then(|s| k.load(s, 2)).map(|v| v as u16);
                    let bl = regs
                        .and_then(|s| k.load((s.0, s.1.wrapping_add(4)), 1))
                        .map(|v| v as u8);
                    calls.push(CallSite {
                        at,
                        target,
                        consts: GPRS.map(|r| k.get(r)),
                        syms: GPRS.map(|r| k.sym.get(&r).copied()),
                        ax,
                        bl,
                    });
                    k.after_call();
                    continue;
                }
                if matches!(x.flow_control(), FlowControl::IndirectCall) {
                    k.after_call();
                    continue;
                }
                model(&mut k, x, &mut info, &mut g2);
            }
            exit.insert(a, k);
        }
        let done = exit == prev_exit || pass >= MAX_PASSES;
        if !done {
            unstable = exit
                .iter()
                .filter(|(a, k)| prev_exit.get(*a) != Some(*k))
                .map(|(a, _)| *a)
                .collect();
        }
        prev_exit = exit;
        globals = g2;
        if done {
            break (rep, calls, int386, table_unknown, n_instrs);
        }
    };
    if pass >= MAX_PASSES {
        rep.notes.push(format!(
            "constants: no fixpoint after {MAX_PASSES} passes: the last started the blocks after the {} still changing from nothing known",
            unstable.len()
        ));
    }

    // Up the calls: a function that passes its own entry value on as an int386 function's
    // vector is one too (int386x, int386, a program's wrapper), to a fixpoint.
    loop {
        let mut grew = false;
        for c in &calls {
            let Some(&vr) = int386.get(&c.target) else {
                continue;
            };
            let Some(i) = gpr_index(vr) else { continue };
            if c.consts[i].is_none() {
                if let Some((f, r)) = c.syms[i] {
                    if f != c.target && !int386.contains_key(&f) {
                        int386.insert(f, r);
                        grew = true;
                    }
                }
            }
        }
        if !grew {
            break;
        }
    }
    let mut int386_sites = 0;
    for c in &calls {
        let Some(&vr) = int386.get(&c.target) else {
            continue;
        };
        let Some(i) = gpr_index(vr) else { continue };
        match c.consts[i] {
            Some(v) if is_vector(Some(v)) => {
                int386_sites += 1;
                let v = v as u8;
                let (ah, al) = (c.ax.map(|ax| (ax >> 8) as u8), c.ax.map(|ax| ax as u8));
                if !rep.add_int(v, ah, al, c.bl, c.at, "int386") {
                    rep.unresolved.push((
                        c.at,
                        format!(
                            "int386 call to {:x}: int {v:02x}h, function not in a tracked REGS",
                            c.target
                        ),
                    ));
                }
            }
            Some(v) => {
                rep.add(format!("int{:02X}", v as u8), c.at, "int386");
            }
            // Its function's own vector (that function is an int386 function itself).
            None if c.syms[i].is_some_and(|(f, _)| int386.contains_key(&f)) => {}
            None => {
                rep.add("int*:*".into(), c.at, "int386-unknown-vector");
                rep.unresolved.push((
                    c.at,
                    format!("int386 call to {:x}: vector unknown", c.target),
                ));
            }
        }
    }
    if !tables.is_empty() {
        let mut f: Vec<_> = int386.iter().map(|(a, r)| (*a, *r)).collect();
        f.sort();
        rep.notes.push(format!(
            "int386: {} stub tables ({} stubs) not listed; functions {}; {int386_sites} call sites with a constant vector; {table_unknown} table references from an unknown vector",
            tables.len(),
            tables.iter().map(|t| (t.end - t.start) / 3).sum::<u32>(),
            f.iter().map(|(a, r)| format!("{a:x}({r:?})")).collect::<Vec<_>>().join(" ")
        ));
    }
    write(state, out, exe, flat, &addrs, n_instrs, &mut rep)
}

/// The 16-bit part of a 32-bit general register.
fn reg16(r: Register) -> Option<Register> {
    use Register::*;
    Some(match r {
        EAX => AX,
        EBX => BX,
        ECX => CX,
        EDX => DX,
        ESI => SI,
        EDI => DI,
        EBP => BP,
        _ => return Option::None,
    })
}

/// The first operand's register, if it is one.
fn r0_of(x: &Instruction) -> Register {
    if x.op_count() > 0 && x.op_kind(0) == OpKind::Register {
        x.op0_register()
    } else {
        Register::None
    }
}

/// eax holds a service vector (an int386 call's first argument).
fn is_vector(eax: Option<u32>) -> bool {
    eax.is_some_and(|v| v < 0x100 && selector(v as u8) != Selector::None)
}

/// Whether an instruction refers to an address `pred` accepts (an immediate or displacement).
fn refers_to(x: &Instruction, pred: &impl Fn(u32) -> bool) -> bool {
    (0..x.op_count()).any(|i| match x.op_kind(i) {
        OpKind::Memory => pred(x.memory_displacement32()),
        OpKind::Immediate32 | OpKind::Immediate16 => pred(x.immediate(i) as u32),
        _ => false,
    })
}

fn write(
    _state: &State,
    out: &str,
    exe: &str,
    flat: bool,
    addrs: &[u32],
    n_instrs: usize,
    rep: &mut Report,
) -> anyhow::Result<()> {
    let mut s = String::new();
    s.push_str("{\n");
    s.push_str(&format!("  \"exe\": {},\n", json_str(exe)));
    s.push_str(&format!(
        "  \"mode\": \"{}\",\n",
        if flat { "flat" } else { "real" }
    ));
    s.push_str(&format!(
        "  \"blocks\": {},\n  \"instructions\": {n_instrs},\n",
        addrs.len()
    ));
    s.push_str("  \"services\": {\n");
    let n = rep.services.len();
    for (i, (key, (sites, first, how))) in rep.services.iter().enumerate() {
        s.push_str(&format!(
            "    {}: {{\"sites\": {sites}, \"first\": \"{first:x}\", \"how\": \"{how}\"}}{}\n",
            json_str(key),
            if i + 1 < n { "," } else { "" }
        ));
    }
    s.push_str("  },\n");
    rep.unresolved.sort();
    s.push_str(&format!(
        "  \"unresolved_count\": {},\n",
        rep.unresolved.len()
    ));
    s.push_str("  \"unresolved\": [\n");
    let shown: Vec<_> = rep.unresolved.iter().take(400).collect();
    for (i, (at, what)) in shown.iter().enumerate() {
        s.push_str(&format!(
            "    [\"{at:x}\", {}]{}\n",
            json_str(what),
            if i + 1 < shown.len() { "," } else { "" }
        ));
    }
    s.push_str("  ],\n");
    s.push_str(&format!(
        "  \"notes\": [{}]\n}}\n",
        rep.notes
            .iter()
            .map(|n| json_str(n))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    if let Some(dir) = std::path::Path::new(out).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, s)?;
    log::info!(
        "dos services: {} listed, {} unresolved sites ({out})",
        rep.services.len(),
        rep.unresolved.len()
    );
    Ok(())
}

/// The instructions before `instrs[i]` in its block (at most 5), for an unresolved site.
fn context(instrs: &[Instr], i: usize) -> String {
    let from = i.saturating_sub(5);
    let mut v: Vec<String> = instrs[from..i].iter().map(|x| x.iced.to_string()).collect();
    if from == 0 {
        v.insert(0, "(block start)".into());
    }
    v.join("; ")
}

/// List a port access; false if its port is unknown (listed as the wildcard).
fn port_site(
    rep: &mut Report,
    x: &Instruction,
    dx: Option<u32>,
    dx_rel: Option<(u32, i32)>,
    globals: &Globals,
    at: u32,
) -> bool {
    let out = matches!(
        x.mnemonic(),
        Mnemonic::Out | Mnemonic::Outsb | Mnemonic::Outsw | Mnemonic::Outsd
    );
    let dir = if out { "out" } else { "in" };
    // Port operand: `in al, imm8` (op 1), `out imm8, al` (op 0); else dx.
    let pi = if x.mnemonic() == Mnemonic::In { 1 } else { 0 };
    let imm =
        matches!(x.mnemonic(), Mnemonic::In | Mnemonic::Out) && x.op_kind(pi) == OpKind::Immediate8;
    let width = match x.mnemonic() {
        Mnemonic::Insw | Mnemonic::Outsw => 2,
        Mnemonic::Insd | Mnemonic::Outsd => 4,
        Mnemonic::In | Mnemonic::Out => x.op_register(1 - pi).size().max(1) as u16,
        _ => 1,
    };
    let (ports, how): (Vec<u16>, &'static str) = if imm {
        (vec![x.immediate8() as u16], "const")
    } else {
        match (dx, dx_rel) {
            (Some(p), _) => (vec![p as u16], "const"),
            // A port loaded from a global every store to which is a constant: each of those.
            (None, Some((gl, off)))
                if gl != 0
                    && globals
                        .get(&gl)
                        .is_some_and(|v| v.as_ref().is_some_and(|s| !s.is_empty())) =>
            {
                let set = globals[&gl]
                    .as_ref()
                    .map(|s| {
                        s.iter()
                            .map(|&v| (v as u16).wrapping_add(off as u16))
                            .collect()
                    })
                    .unwrap_or_default();
                (set, "global")
            }
            // An unknown base plus 1..15: a Sound Blaster register (the only device the dos
            // crate places at a configurable base).
            (None, Some((_, off))) if (1..0x10).contains(&off) => {
                (vec![dos::services::SB_BASE + off as u16], "base-relative")
            }
            _ => (vec![], "wildcard"),
        }
    };
    match ports.is_empty() {
        false => {
            for p in ports {
                for i in 0..width {
                    rep.add(port_name(p.wrapping_add(i), out), at, how);
                }
            }
            true
        }
        true => {
            rep.add(format!("port:*/{dir}"), at, "wildcard");
            false
        }
    }
}

fn regions(rep: &mut Report, x: &Instruction, flat: bool, at: u32) {
    for i in 0..x.op_count() {
        match x.op_kind(i) {
            OpKind::Memory if flat => {
                let d = x.memory_displacement32();
                let no_reg =
                    x.memory_base() == Register::None && x.memory_index() == Register::None;
                if (0xa0000..0xc0000).contains(&d) || (no_reg && (0x400..0x500).contains(&d)) {
                    if let Some(k) = mem_name(d) {
                        rep.add(k, at, "const");
                    }
                }
            }
            OpKind::Immediate32 if flat => {
                let v = x.immediate(i) as u32;
                if matches!(v, 0xa0000 | 0xb0000 | 0xb8000) {
                    if let Some(k) = mem_name(v) {
                        rep.add(k, at, "const");
                    }
                }
            }
            OpKind::Immediate16 if !flat => {
                // Real mode: a segment value.
                let v = x.immediate16() as u32;
                if matches!(v, 0xa000 | 0xb000 | 0xb800) {
                    if let Some(k) = mem_name(v << 4) {
                        rep.add(k, at, "const");
                    }
                }
            }
            _ => {}
        }
    }
}

fn imm_of(x: &Instruction, i: u32) -> Option<u32> {
    match x.op_kind(i) {
        OpKind::Immediate8
        | OpKind::Immediate16
        | OpKind::Immediate32
        | OpKind::Immediate8to16
        | OpKind::Immediate8to32
        | OpKind::Immediate32to64 => Some(x.immediate(i) as u32),
        _ => None,
    }
}

/// The effect of one (non-call, non-int) instruction on what is known.
/// Every value stored to each global (an absolute address): None once a store's value is unknown.
type Globals = HashMap<u32, Option<BTreeSet<u32>>>;

fn note_global(g: &mut Globals, slot: Option<Slot>, size: usize, v: Option<u32>) {
    let Some((Register::None, d)) = slot else {
        return;
    };
    let e = g.entry(d as u32).or_insert_with(|| Some(BTreeSet::new()));
    match (e.as_mut(), v) {
        (Some(set), Some(v)) if set.len() < 8 => {
            let mask = if size >= 4 {
                u32::MAX
            } else {
                (1u32 << (8 * size)) - 1
            };
            set.insert(v & mask);
        }
        _ => *e = None,
    }
}

fn model(k: &mut K, x: &Instruction, info: &mut InstructionInfoFactory, g: &mut Globals) {
    let n = x.op_count();
    let r0 = (n > 0 && x.op_kind(0) == OpKind::Register).then(|| x.op0_register());
    let r1 = (n > 1 && x.op_kind(1) == OpKind::Register).then(|| x.op1_register());
    let imm1 = if n > 1 { imm_of(x, 1) } else { None };
    let mem0 = n > 0 && x.op_kind(0) == OpKind::Memory;
    let mem1 = n > 1 && x.op_kind(1) == OpKind::Memory;
    match x.mnemonic() {
        Mnemonic::Mov => {
            if let Some(r) = r0 {
                if r.full_register32() == Register::ESP {
                    k.clobber(r);
                    return;
                }
                if let Some(v) = imm1 {
                    k.set(r, Some(v));
                    return;
                }
                if let Some(src) = r1 {
                    if src.full_register32() == Register::ESP && r.size() == 4 {
                        k.set(r, None);
                        k.addr.insert(r.full_register32(), (Register::ESP, 0));
                        return;
                    }
                    let v = k.get(src);
                    let a = (r.size() == 4)
                        .then(|| k.addr.get(&src.full_register32()).copied())
                        .flatten();
                    let rel = (src == Register::DX).then_some(k.dx_rel).flatten();
                    let sym = (r.size() == 4)
                        .then(|| k.sym.get(&src.full_register32()).copied())
                        .flatten();
                    k.set(r, v);
                    if let Some(a) = a {
                        k.addr.insert(r.full_register32(), a);
                    }
                    if let Some(sy) = sym {
                        k.sym.insert(r.full_register32(), sy);
                    }
                    if r == Register::DX && v.is_none() {
                        k.dx_rel = rel.or(Some((0, 0)));
                    }
                    return;
                }
                if mem1 {
                    let sl = slot(x);
                    let v = sl.and_then(|s| k.load(s, r.size()));
                    k.set(r, v);
                    if let (None, Some((Register::None, d))) = (v, sl) {
                        if matches!(r, Register::DX | Register::EDX) {
                            k.dx_rel = Some((d as u32, 0));
                        }
                    }
                    if r.full_register32() == Register::ESP {
                        k.clobber(r);
                    }
                    return;
                }
            }
            if mem0 && n == 2 {
                let size = x.memory_size().size();
                let v = imm1.or_else(|| r1.and_then(|r| k.get(r)));
                note_global(g, slot(x), size, v);
                k.store(slot(x), size, v);
                return;
            }
        }
        Mnemonic::Xor | Mnemonic::Sub if r0.is_some() && r0 == r1 => {
            if let Some(r) = r0 {
                k.set(r, Some(0));
            }
            return;
        }
        Mnemonic::Add | Mnemonic::Sub | Mnemonic::Inc | Mnemonic::Dec if r0.is_some() => {
            let r = r0.unwrap_or(Register::None);
            let d = match x.mnemonic() {
                Mnemonic::Inc => Some(1i32),
                Mnemonic::Dec => Some(-1),
                Mnemonic::Add => imm1.map(|v| v as i32),
                _ => imm1.map(|v| (v as i32).wrapping_neg()),
            };
            if let Some(d) = d {
                if r.full_register32() == Register::ESP {
                    k.clobber(r);
                    return;
                }
                let v = k.get(r).map(|v| v.wrapping_add(d as u32));
                let a = k.addr.get(&r.full_register32()).copied();
                let sym = k.sym.get(&r.full_register32()).copied();
                let rel = k.dx_rel;
                // `inc edx` with only dx known: dx moves (a port number doesn't carry out).
                let low16 = (v.is_none() && r.size() == 4)
                    .then(|| reg16(r).and_then(|r16| k.get(r16)))
                    .flatten();
                k.set(r, v);
                if let (Some(lo), Some(r16)) = (low16, reg16(r)) {
                    k.set(r16, Some(lo.wrapping_add(d as u32) & 0xffff));
                }
                if let (Some(sy), 4) = (sym, r.size()) {
                    k.sym.insert(r.full_register32(), sy);
                }
                // `add dl, 8` on a base in dx: the base's low byte doesn't carry, as a port base.
                if v.is_none() && r == Register::DL {
                    k.dx_rel = rel.map(|(gl, o)| (gl, o.wrapping_add(d)));
                }
                if r.size() == 4 {
                    if let Some((b, o)) = a {
                        k.addr.insert(r.full_register32(), (b, o.wrapping_add(d)));
                    }
                }
                if v.is_none() && low16.is_none() && matches!(r, Register::DX | Register::EDX) {
                    k.dx_rel = rel.map(|(gl, o)| (gl, o.wrapping_add(d)));
                }
                return;
            }
        }
        Mnemonic::Lea if r0.is_some_and(|r| r.size() == 4) => {
            let r = r0.unwrap_or(Register::None);
            let s = slot(x);
            // A value derived from an entry value (`lea esi, [esi+esi*2]`).
            let derived: Vec<_> = [x.memory_base(), x.memory_index()]
                .into_iter()
                .filter(|r| *r != Register::None)
                .filter_map(|r| k.sym.get(&r.full_register32()).copied())
                .collect();
            let sym = derived
                .first()
                .copied()
                .filter(|d| derived.iter().all(|e| e == d));
            match s {
                Some((Register::None, d)) => k.set(r, Some(d as u32)),
                Some(s) => {
                    k.set(r, None);
                    k.addr.insert(r, s);
                }
                None => k.set(r, None),
            }
            if let Some(sy) = sym {
                k.sym.insert(r, sy);
            }
            return;
        }
        // Shifts and multiplies by a constant keep a value derived from an entry value.
        Mnemonic::Shl | Mnemonic::Shr | Mnemonic::Sar | Mnemonic::Imul | Mnemonic::And
            if r0.is_some_and(|r| r.size() == 4) && imm_of(x, n - 1).is_some() =>
        {
            let r = r0.unwrap_or(Register::None);
            let sym = k.sym.get(&r).copied();
            k.set(r, None);
            if let Some(sy) = sym {
                k.sym.insert(r, sy);
            }
            return;
        }
        _ => {}
    }
    let used = info.info(x);
    let writes = |a: OpAccess| {
        matches!(
            a,
            OpAccess::Write | OpAccess::ReadWrite | OpAccess::CondWrite | OpAccess::ReadCondWrite
        )
    };
    let regs: Vec<_> = used
        .used_registers()
        .iter()
        .filter(|u| writes(u.access()))
        .map(|u| u.register())
        .collect();
    let mems: Vec<_> = used
        .used_memory()
        .iter()
        .filter(|m| writes(m.access()))
        .map(|m| {
            let s = (m.index() == Register::None)
                .then(|| (m.base().full_register32(), m.displacement() as i32));
            (s, m.memory_size().size())
        })
        .collect();
    let push_pop = x.stack_pointer_increment() != 0;
    for r in regs {
        k.clobber(r);
    }
    for (s, size) in mems {
        // Pushes write below esp: those slots move with it (forgotten with the esp change).
        if push_pop && s.is_some_and(|s| s.0 == Register::ESP) {
            continue;
        }
        note_global(g, s, size, None);
        k.store(s, size, None);
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
