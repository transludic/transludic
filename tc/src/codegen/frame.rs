//! Stack-frame lifting (function mode): a function's locals at [ebp-d] become Rust locals,
//! which the compiler keeps in registers, instead of guest memory traffic.
//!
//! Frames: `push ebp; mov ebp, esp; sub esp, N`, or MSVC's C++ exception-handling one
//! (`push ebp; mov ebp,esp; push -1; push handler; mov eax,fs:[0]; push eax; mov fs:[0],esp;
//! sub esp,N`, nearly every UE1 function through guard/unguard), whose 16-byte registration
//! record below ebp is never lifted. A slot is lifted when every direct `[ebp-d]` access to its
//! bytes has the same offset and size.
//!
//! Writes go to the local and through to guest memory, so memory is always current: callees,
//! catch blocks, the exception dispatcher, re-entry at a resumed return address and faults all
//! see the right values, and nothing needs writing back on any exit. Only reads are lifted.
//! Locals are loaded from memory on entry (any entry point).
//!
//! A function where frame memory may change other than through its own slots "escapes": a
//! local's address is taken (`lea`; three quarters of them are passed straight to a call),
//! ebp/esp is read as a value, or something stores esp-relative or to an indexed local. Its
//! slots are reloaded after every call, and after every store whose address falls in the
//! local area (one compare per store; unconditionally after string ops and stores that move
//! their own address registers). Other guest threads writing to the frame through an escaped
//! pointer aren't covered.
//!
//! Not lifted: ebp written outside the prologue/epilogue, jumps back to the entry,
//! enter/pushad/popad (and the 16-bit pusha/popa). Env: TC_LIFT=1 enables it; TC_LIFT=check
//! also checks every lifted read against memory; TC_LIFT_RANGE=lo-hi (hex) limits it to
//! functions whose entry is in [lo, hi), for bisecting; TC_LIFT_WHY prints why functions
//! aren't lifted.

use super::dataflow::Cfg;
use iced_x86::{InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub struct Frame {
    /// Offset from ebp (negative) -> size in bits.
    pub slots: BTreeMap<i32, usize>,
    /// Frame memory may change other than through the slots (see above).
    pub escapes: bool,
    /// The local area, as offsets from ebp: [lo, hi).
    pub lo: i32,
    pub hi: i32,
    /// Slot liveness: the slots read again (before being overwritten) after each instruction,
    /// by address, and at the entry. Reloads and the entry load only need those.
    pub live_after: std::collections::HashMap<u32, Vec<i32>>,
    pub live_at_entry: Vec<i32>,
}

/// How an instruction uses a slot: (reads, writes).
fn slot_use(
    x: &iced_x86::Instruction,
    slots: &BTreeMap<i32, usize>,
    info: &mut InstructionInfoFactory,
) -> Option<(i32, bool, bool)> {
    let mem = (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory);
    if !mem || x.memory_base() != Register::EBP || x.memory_index() != Register::None {
        return None;
    }
    let d = x.memory_displacement32() as i32;
    if slots.get(&d) != Some(&(x.memory_size().size() * 8)) {
        return None;
    }
    let access = info
        .info(x)
        .used_memory()
        .iter()
        .find(|m| m.base() == Register::EBP)
        .map(|m| m.access())?;
    // A conditional write keeps the old value on one path: a read as far as liveness goes.
    let reads = !matches!(access, OpAccess::Write | OpAccess::NoMemAccess);
    let writes = matches!(access, OpAccess::Write | OpAccess::ReadWrite);
    Some((d, reads, writes))
}

/// Backward liveness of slots over the function (see Frame::live_after).
struct SlotLiveness<'s> {
    slots: &'s BTreeMap<i32, usize>,
    info: InstructionInfoFactory,
}

impl super::dataflow::Analysis for SlotLiveness<'_> {
    type State = BTreeSet<i32>;
    type Err = ();
    fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut BTreeSet<i32>) -> Result<(), ()> {
        for i in cfg.code(b).iter().rev() {
            if let Some((d, reads, writes)) = slot_use(&i.iced, self.slots, &mut self.info) {
                if writes && !reads {
                    s.remove(&d);
                }
                if reads {
                    s.insert(d);
                }
            }
        }
        Ok(())
    }
    fn join(&mut self, into: &mut BTreeSet<i32>, s: &BTreeSet<i32>) -> Result<bool, ()> {
        let n = into.len();
        into.extend(s.iter().copied());
        Ok(into.len() != n)
    }
}

fn liveness(
    cfg: &Cfg,
    slots: &BTreeMap<i32, usize>,
) -> (std::collections::HashMap<u32, Vec<i32>>, Vec<i32>) {
    let mut a = SlotLiveness {
        slots,
        info: InstructionInfoFactory::new(),
    };
    let live_in = super::dataflow::backward(cfg, &mut a).unwrap_or_default();
    let mut after = std::collections::HashMap::new();
    for &b in &cfg.f.blocks {
        let mut s: BTreeSet<i32> = BTreeSet::new();
        for t in cfg.succs(b) {
            if let Some(l) = live_in.get(&t).filter(|_| cfg.f.blocks.contains(&t)) {
                s.extend(l.iter().copied());
            }
        }
        for i in cfg.code(b).iter().rev() {
            after.insert(i.iced.ip32(), s.iter().copied().collect());
            if let Some((d, reads, writes)) = slot_use(&i.iced, slots, &mut a.info) {
                if writes && !reads {
                    s.remove(&d);
                }
                if reads {
                    s.insert(d);
                }
            }
        }
    }
    let entry = live_in
        .get(&cfg.f.entry)
        .map(|s| s.iter().copied().collect())
        .unwrap_or_default();
    (after, entry)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Lift {
    Off,
    On,
    Check,
}

pub fn mode() -> Lift {
    match std::env::var("TC_LIFT").as_deref() {
        Ok("1") => Lift::On,
        Ok("check") => Lift::Check,
        _ => Lift::Off,
    }
}

pub fn in_range(entry: u32) -> bool {
    let Ok(r) = std::env::var("TC_LIFT_RANGE") else {
        return true;
    };
    let parse = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    match r
        .split_once('-')
        .and_then(|(lo, hi)| Some((parse(lo)?, parse(hi)?)))
    {
        Some((lo, hi)) => (lo..hi).contains(&entry),
        None => true,
    }
}

pub fn slot_name(d: i32) -> String {
    format!("fs_{:x}", -d)
}

pub(super) fn writes(a: OpAccess) -> bool {
    matches!(
        a,
        OpAccess::Write | OpAccess::ReadWrite | OpAccess::CondWrite | OpAccess::ReadCondWrite
    )
}

/// Whether the instruction stores to memory (other than push/call's stack writes).
pub fn stores(x: &iced_x86::Instruction) -> bool {
    if matches!(x.mnemonic(), Mnemonic::Push | Mnemonic::Call) {
        return false;
    }
    InstructionInfoFactory::new()
        .info(x)
        .used_memory()
        .iter()
        .any(|m| writes(m.access()))
}

/// Whether the instruction changes a register its memory operand's address uses.
pub fn moves_own_address(x: &iced_x86::Instruction) -> bool {
    let (b, i) = (x.memory_base(), x.memory_index());
    InstructionInfoFactory::new()
        .info(x)
        .used_registers()
        .iter()
        .any(|u| {
            writes(u.access())
                && (u.register().full_register32() == b.full_register32() && b != Register::None
                    || u.register().full_register32() == i.full_register32() && i != Register::None)
        })
}

/// The function's liftable slots, or why it has none.
/// Whether a loop on one block whose body is `body` waits for another thread: it reads memory,
/// stores nothing, calls nothing, and writes no register its memory operands use, so every
/// time round it reads the same places (a flag another thread sets), unlike a scan (`strlen`'s
/// `mov al,[ecx]; inc ecx; test al,al; jne`), which moves on.
pub fn is_spin_wait<'a>(body: impl Iterator<Item = &'a iced_x86::Instruction> + Clone) -> bool {
    let mut info = InstructionInfoFactory::new();
    let mut reads = false;
    let mut addr_regs: Vec<Register> = Vec::new();
    for x in body.clone() {
        if stores(x)
            || matches!(
                x.flow_control(),
                iced_x86::FlowControl::Call | iced_x86::FlowControl::IndirectCall
            )
        {
            return false;
        }
        if (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory) {
            reads = true;
            for r in [x.memory_base(), x.memory_index()] {
                if r != Register::None {
                    addr_regs.push(r.full_register32());
                }
            }
        }
    }
    if !reads {
        return false;
    }
    // Nor x87/SSE state: `fadd [c]; fcom [c]; jcc` (an angle brought into range) reads only
    // constants but computes.
    !body.into_iter().any(|x| {
        info.info(x).used_registers().iter().any(|u| {
            let r = u.register();
            !matches!(u.access(), OpAccess::Read | OpAccess::CondRead)
                && (addr_regs.contains(&r.full_register32()) || r.is_st() || r.is_xmm())
        })
    })
}

/// Whether the function keeps ebp as its frame pointer throughout: it starts with
/// `push ebp; mov ebp, esp`, and nothing else writes ebp but `pop ebp` and `leave` (the
/// epilogue). Then every [ebp+d] access is to its frame or arguments (TC_FOLD_LOW).
pub fn ebp_is_frame(cfg: &Cfg) -> bool {
    let entry = cfg.code(cfg.f.entry);
    let at = |i: usize, m: Mnemonic| entry.get(i).is_some_and(|x| x.iced.mnemonic() == m);
    if !(at(0, Mnemonic::Push)
        && entry[0].iced.op0_kind() == OpKind::Register
        && entry[0].iced.op0_register() == Register::EBP
        && at(1, Mnemonic::Mov)
        && entry[1].iced.op0_kind() == OpKind::Register
        && entry[1].iced.op0_register() == Register::EBP
        && entry[1].iced.op1_kind() == OpKind::Register
        && entry[1].iced.op1_register() == Register::ESP)
    {
        return false;
    }
    let mut info = InstructionInfoFactory::new();
    for (b, k, instr) in cfg.instrs() {
        if b == cfg.f.entry && k < 2 {
            continue;
        }
        let x = &instr.iced;
        match x.mnemonic() {
            Mnemonic::Leave => continue,
            Mnemonic::Pop
                if x.op0_kind() == OpKind::Register && x.op0_register() == Register::EBP =>
            {
                continue;
            }
            Mnemonic::Enter | Mnemonic::Popad => return false,
            _ => {}
        }
        let writes_ebp = info.info(x).used_registers().iter().any(|u| {
            matches!(u.register(), Register::EBP | Register::BP | Register::BPL)
                && !matches!(u.access(), OpAccess::Read | OpAccess::CondRead)
        });
        if writes_ebp {
            return false;
        }
    }
    true
}

pub fn analyze(cfg: &Cfg) -> Result<Frame, &'static str> {
    let f = cfg.f;
    let entry = cfg.code(f.entry);
    if entry.is_empty() {
        return Err("no code");
    }
    let is = |i: usize, m: Mnemonic, ops: &[Register]| {
        entry.get(i).is_some_and(|x| {
            x.iced.mnemonic() == m
                && ops.iter().enumerate().all(|(n, &r)| {
                    x.iced.op_kind(n as u32) == OpKind::Register
                        && x.iced.op_register(n as u32) == r
                })
        })
    };
    let fs0 = |i: usize, op: u32| {
        entry.get(i).is_some_and(|x| {
            x.iced.mnemonic() == Mnemonic::Mov
                && x.iced.memory_segment() == Register::FS
                && x.iced.op_kind(op) == OpKind::Memory
                && x.iced.memory_displacement32() == 0
        })
    };
    let base = is(0, Mnemonic::Push, &[Register::EBP])
        && is(1, Mnemonic::Mov, &[Register::EBP, Register::ESP]);
    let eh = base
        && is(2, Mnemonic::Push, &[])
        && is(3, Mnemonic::Push, &[])
        && fs0(4, 1)
        && is(5, Mnemonic::Push, &[Register::EAX])
        && fs0(6, 0)
        && entry[6].iced.op_register(1) == Register::ESP;
    let prologue = if eh { 8 } else { 3 };
    if !(base && is(prologue - 1, Mnemonic::Sub, &[Register::ESP])) {
        return Err("no push ebp; mov ebp,esp; sub esp,N frame");
    }
    let size = match entry[prologue - 1].iced.op_kind(1) {
        OpKind::Immediate8to32 | OpKind::Immediate32 => {
            entry[prologue - 1].iced.immediate32() as i32
        }
        _ => return Err("no push ebp; mov ebp,esp; sub esp,N frame"),
    };
    // The local area: below the registration record (and its saved-esp slot) in an EH frame.
    let (lo, hi) = if eh { (-12 - size, -16) } else { (-size, 0) };

    let mut info = InstructionInfoFactory::new();
    let mut escapes = false;
    // (offset, bytes) of every direct access to the frame below ebp.
    let mut accesses: Vec<(i32, i32)> = Vec::new();
    for (b, k, instr) in cfg.instrs() {
        if b == f.entry && k < prologue {
            continue;
        }
        let x = &instr.iced;
        let m = x.mnemonic();
        if matches!(
            m,
            Mnemonic::Enter | Mnemonic::Pushad | Mnemonic::Popad | Mnemonic::Pusha | Mnemonic::Popa
        ) {
            return Err("enter/pushad/popad");
        }
        if m == Mnemonic::Int {
            return Err("int (reads guest memory through any register)");
        }
        if x.near_branch_target() == f.entry as u64 && x.near_branch_target() != 0 {
            return Err("jumps back to its entry");
        }
        let reg = |n: u32| (x.op_kind(n) == OpKind::Register).then(|| x.op_register(n));
        let writes_ebp = info
            .info(x)
            .used_registers()
            .iter()
            .any(|u| u.register() == Register::EBP && writes(u.access()));
        if writes_ebp
            && !matches!(
                (m, reg(0)),
                (Mnemonic::Pop, Some(Register::EBP)) | (Mnemonic::Leave, _)
            )
        {
            return Err("writes ebp mid-function");
        }
        // ebp/esp as register operands, other than the epilogue and esp adjustments: the
        // frame's address is in a register, so stores may land in it.
        let frame_reg = |r: Option<Register>| {
            matches!(
                r,
                Some(Register::EBP | Register::BP | Register::ESP | Register::SP)
            )
        };
        if (0..x.op_count()).any(|n| frame_reg(reg(n))) {
            let saves_esp = x.op_kind(0) == OpKind::Memory
                && x.memory_base() == Register::EBP
                && x.memory_displacement32() as i32 == -16;
            escapes |= !match (m, reg(0), reg(1)) {
                (Mnemonic::Mov, None, Some(Register::ESP)) => eh && saves_esp,
                (Mnemonic::Pop, Some(Register::EBP), _) => true,
                (Mnemonic::Mov, Some(Register::ESP), Some(Register::EBP)) => true,
                (Mnemonic::Add | Mnemonic::Sub | Mnemonic::And, Some(Register::ESP), r) => {
                    !frame_reg(r)
                }
                _ => false,
            };
        }
        if m == Mnemonic::Lea && matches!(x.memory_base(), Register::EBP | Register::ESP) {
            escapes = true;
            continue;
        }
        if !(0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory) {
            continue;
        }
        match x.memory_base() {
            Register::ESP | Register::SP => escapes |= stores(x),
            Register::EBP if x.memory_index() != Register::None => escapes |= stores(x),
            Register::EBP => {
                let d = x.memory_displacement32() as i32;
                if d < 0 {
                    accesses.push((d, x.memory_size().size() as i32));
                }
            }
            _ => {}
        }
    }

    let mut slots = BTreeMap::new();
    for &(d, n) in &accesses {
        let liftable = matches!(n, 1 | 2 | 4 | 8)
            && d >= lo
            && d + n <= hi
            && accesses
                .iter()
                .all(|&(d2, n2)| (d2, n2) == (d, n) || d2 + n2 <= d || d + n <= d2);
        if liftable {
            slots.insert(d, n as usize * 8);
        }
    }
    if slots.is_empty() {
        return Err("no liftable locals");
    }
    let (live_after, live_at_entry) = liveness(cfg, &slots);
    Ok(Frame {
        slots,
        escapes,
        lo,
        hi,
        live_after,
        live_at_entry,
    })
}

/// What happens to each `lea r, [ebp/esp+X]` address (TC_LIFT_WHY statistics): followed
/// through register copies and constant adjustments, across blocks. Where paths differ, the
/// fate that escapes most counts. "tail jump" is mostly unwind funclets passing a local's
/// address in ecx to a destructor they jump to.
pub fn classify_escapes(cfg: &Cfg, stats: &mut BTreeMap<&'static str, usize>) {
    const ORDER: [&str; 8] = [
        "stored to memory",
        "passed in a register to a call",
        "pushed as a call argument",
        "returned",
        "tail jump",
        "other arithmetic",
        "dead at return",
        "overwritten (local use only)",
    ];
    for (b, k, lea) in cfg.instrs() {
        let x = &lea.iced;
        if x.mnemonic() != Mnemonic::Lea
            || !matches!(x.memory_base(), Register::EBP | Register::ESP)
        {
            continue;
        }
        let mut a = Escape {
            lea: (b, k),
            first: true,
            fates: BTreeSet::new(),
            derefs: HashSet::new(),
        };
        let Ok(_) = super::dataflow::forward(cfg, &mut a, b, reg_bit(x.op_register(0)));
        let fate = ORDER
            .iter()
            .find(|f| a.fates.contains(*f))
            .unwrap_or(&"never leaves a loop");
        *stats.entry(fate).or_default() += 1;
        *stats.entry("deref (local use)").or_default() += a.derefs.len();
    }
    stats.retain(|_, n| *n > 0);
}

fn reg_bit(r: Register) -> u8 {
    let n = (r as u32).wrapping_sub(Register::EAX as u32);
    if n < 8 { 1 << n } else { 0 }
}

/// The registers holding one lea'd address (bits by register number); empty once it has met
/// its fate on this path.
struct Escape {
    lea: (u32, usize),
    first: bool,
    fates: BTreeSet<&'static str>,
    /// Instructions using it as a memory operand's base or index.
    derefs: HashSet<u32>,
}

impl Escape {
    fn step(&mut self, i: &crate::Instr, held: &mut u8) -> Option<&'static str> {
        use Register as R;
        let y = &i.iced;
        let has = |r: Register| reg_bit(r) & *held != 0;
        let reads = |r: R| {
            (1..y.op_count()).any(|n| y.op_kind(n) == OpKind::Register && y.op_register(n) == r)
                || (y.op_count() == 1
                    && y.op_kind(0) == OpKind::Register
                    && y.op_register(0) == r
                    && y.mnemonic() == Mnemonic::Push)
        };
        let based = (0..y.op_count()).any(|n| y.op_kind(n) == OpKind::Memory)
            && (has(y.memory_base()) || has(y.memory_index()));
        if y.mnemonic() == Mnemonic::Push
            && (0..8).any(|n| *held & 1 << n != 0 && reads(R::EAX + n))
        {
            return Some("pushed as a call argument");
        }
        if y.mnemonic() == Mnemonic::Call {
            // Held in eax/ecx/edx: an argument; otherwise it stays held across the call.
            return (*held & 0b111 != 0).then_some("passed in a register to a call");
        }
        if y.flow_control() == iced_x86::FlowControl::Return {
            return Some(if has(R::EAX) {
                "returned"
            } else {
                "dead at return"
            });
        }
        // A store of the address itself.
        if y.op_count() == 2
            && y.op_kind(0) == OpKind::Memory
            && y.op_kind(1) == OpKind::Register
            && has(y.op_register(1))
        {
            return Some("stored to memory");
        }
        if based {
            self.derefs.insert(i.ip.to_addr());
        }
        // Copies and overwrites of the registers holding it.
        if y.op_count() >= 1 && y.op_kind(0) == OpKind::Register {
            let dst = y.op_register(0);
            let src_held =
                y.op_count() == 2 && y.op_kind(1) == OpKind::Register && has(y.op_register(1));
            match y.mnemonic() {
                Mnemonic::Mov if src_held => *held |= reg_bit(dst),
                Mnemonic::Add | Mnemonic::Sub | Mnemonic::Inc | Mnemonic::Dec
                    if has(dst) && !src_held => {}
                _ if has(dst)
                    && y.mnemonic() != Mnemonic::Cmp
                    && y.mnemonic() != Mnemonic::Test =>
                {
                    *held &= !reg_bit(dst)
                }
                _ if src_held => return Some("other arithmetic"),
                _ => {}
            }
            if *held == 0 {
                return Some("overwritten (local use only)");
            }
        }
        None
    }
}

impl super::dataflow::Analysis for Escape {
    type State = u8;
    type Err = std::convert::Infallible;

    fn transfer(&mut self, cfg: &Cfg, b: u32, held: &mut u8) -> Result<(), Self::Err> {
        let code = cfg.code(b);
        // The lea's own block starts after it the first time; met again (a loop), the lea
        // loads the same address.
        let from = if std::mem::take(&mut self.first) {
            self.lea.1 + 1
        } else {
            0
        };
        for (k, i) in code.iter().enumerate().skip(from) {
            if *held == 0 {
                return Ok(());
            }
            if (b, k) == self.lea {
                *held |= reg_bit(i.iced.op_register(0));
            } else if let Some(fate) = self.step(i, held) {
                self.fates.insert(fate);
                *held = 0;
            }
        }
        // A jump through memory (an import thunk) or a register.
        if *held != 0 && cfg.succs(b).is_empty() {
            self.fates.insert("tail jump");
        }
        Ok(())
    }

    fn join(&mut self, into: &mut u8, s: &u8) -> Result<bool, Self::Err> {
        let old = *into;
        *into |= s;
        Ok(*into != old)
    }

    fn exit(&mut self, _: u32, held: &u8) -> Result<(), Self::Err> {
        if *held != 0 {
            self.fates.insert("tail jump");
        }
        Ok(())
    }
}
