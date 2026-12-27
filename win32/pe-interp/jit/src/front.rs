//! The x86 front end: region formation (which guest blocks a region holds) and lowering to the
//! region IR (ir.rs).
//!
//! **Formation.** From a hot head, guest basic blocks reachable by direct branches are added
//! breadth-first, within a budget. A direct call to code the interpreter would run is followed
//! inline (a new inline frame, up to MAX_DEPTH deep): the region pushes the return address and
//! goes on in the callee; the callee's `ret` compares the popped address with the one pushed
//! and, when they agree, goes on in the caller's continuation block. Everything else leaves the
//! region: indirect jumps and calls, calls past the budget, `ret` at the region's own level,
//! and instructions no block may hold (see `decode`). A block's key is its pc and inline frame.
//!
//! **Lowering.** Inside a block the front end forwards stores to later loads of the same
//! address and computes flags lazily: an op records how its flags would be computed, a later
//! flag writer replaces the record, and a reader, an exit or a live edge materialises it. A
//! `jcc` after `cmp`/`sub`/`test` uses the operands directly. Flag liveness across the region
//! (per flag, from iced's flag info) lets an edge into a block that writes the flags before
//! reading them pass the flags unmaterialised. Instructions the front end doesn't lower become
//! `Fallback(k)`: the interpreter's own step for the region's instruction `k`.

use std::collections::{HashMap, HashSet};

use iced_x86::{
    Code, ConditionCode, FlowControl, Instruction, MemorySize, Mnemonic, OpKind, Register,
    RflagsBits,
};

use crate::ir::*;

#[path = "front_dos.rs"]
mod dos;
pub use dos::{dos_lowers, loads_ds};

#[path = "front_real.rs"]
mod real;
pub use real::real_lowers;

pub const MAX_INSTRS_PER_BLOCK: usize = 64;
pub const MAX_BLOCKS: usize = 48;
pub const MAX_INSTRS: usize = 768;
pub const MAX_DEPTH: usize = 3;
/// Exit kind of a back edge's poll (the host reports it as the jump, counting the back edges).
///
/// A back edge is what the interpreter counts as one (`body`: a jump whose target is at or before
/// the jump): a `jcc`/`jmp` edge staying in the region with `target <= at`. Exactly those poll,
/// so the region's back-edge count, and where the host may serve an interrupt, are the
/// interpreter's. Every cycle of a region has one: match each inline call with its `ret`, and the
/// edges left at the cycle's outermost frame are jumps, fall-throughs and call-to-continuation
/// steps, of which only a jump can go back.
pub const EXIT_POLL: u32 = runtime::exit_kind::EXIT_POLL;

/// Exit kind of a store into the region's own code (self-modifying code): the region leaves at
/// the next instruction, which the interpreter decodes from the new bytes (the host reports it
/// as `Next`). The region is then stale at its next entry. As interpblk does after a store into
/// the rest of its block (runtime interp.rs `same_from`).
pub const EXIT_SMC: u32 = runtime::exit_kind::EXIT_SMC;

/// Exit kind of a fldcw that loaded a control word whose notice (runtime note_control: PC 24 or
/// 64 bits) wasn't given when the region was compiled (`X87Cfg::unnoted`): the region leaves at
/// the next instruction, the host gives the notice and compiles the head again, without the
/// check (deusex-web issue 2552). As interpreted, the notice fires at the fldcw.
pub const EXIT_NOTE: u32 = runtime::exit_kind::EXIT_NOTE;

/// Exit kind of a region whose control word isn't of its mode (ir::X87Mode): at its entry
/// (nothing run) or before an op that rounds by it or its block's last instruction, after
/// something that may have changed it (fldcw, a fallback, an Op::Ext). The interpreter carries
/// on there; the host compiles the head again for the control word it is entered with, or for
/// any (Generic) after two such exits (deusex-web issue 2620).
pub const EXIT_MODE: u32 = runtime::exit_kind::EXIT_MODE;

/// How a region's x87 ops that round by the control word are lowered (`lower_cfg`).
#[derive(Clone, Copy, Debug, Default)]
pub struct X87Cfg {
    /// The control word its head was entered with: the region's ir::X87Mode (`X87Mode::of`),
    /// if it has such ops. None: Generic.
    pub cw: Option<u16>,
    /// The notices not given yet (runtime note_control's bits, 1: PC 24, 2: PC 64 or reserved,
    /// `3 & !runtime::x87_noted()`): a fldcw that loads such a control word leaves (EXIT_NOTE).
    pub unnoted: u8,
}

/// The flags the IR models (iced's bit numbering), for liveness.
const TRACKED: u32 =
    RflagsBits::OF | RflagsBits::SF | RflagsBits::ZF | RflagsBits::CF | RflagsBits::PF;

/// tc: the longest `rep movs` or `rep stos`, in elements, that runs in line as loads and stores
/// (`End::RepLoop`); a longer one is the runtime's (Op::RepStr). One number for every element
/// size and for copies and fills, from what each way costs in host instructions: the loop about
/// 6 an element (load, store, two steps, the count, the branch) after 7 for the two tests of
/// ecx and the direction, the call what it takes to put nine registers in the state, enter
/// `tcir_rep_movs`, test the ranges, copy and read three registers back (PROVISIONAL: measured
/// at the tip, see the commit). A count the block itself set is a constant in both tests, and
/// LLVM unrolls the loop.
pub(crate) const REP_INLINE: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Stopped before `pc` (an instruction no block holds, a translated block, the size limit).
    Stop(u32),
    Jcc,
    Jmp,
    Call,
    CallInd,
    Ret,
    JmpInd,
    /// tc: a rep-prefixed string instruction, alone in its block, which loops on itself: ecx
    /// == 0 (or repe/repne's ZF) goes on to the next instruction.
    Rep,
    /// tc: the block's last instruction is a rep movs or rep stos (tcfn::is_rep_bulk). ecx == 0
    /// goes on to the next instruction; a count up to `REP_INLINE` runs in block `.0` (an
    /// `End::RepLoop`), a longer one in the runtime (Op::RepStr), and then on.
    RepBulk(usize),
    /// tc: the element loop of an `End::RepBulk`'s instruction, which is its only one: one
    /// iteration and ecx - 1, back to itself until ecx is 0. Entered with ecx in 1..=REP_INLINE
    /// and only from its head, so it is in no index and is no entry of the function; it has
    /// the instruction's pc and comes after every block an address names.
    RepLoop,
    /// tc: a block stopped before the trap at `.0` (its own start, or after its instructions),
    /// with the next instruction at `.1`: leaves with EXIT_TRAP there.
    Gap(u32, u32),
}

struct SBlock {
    pc: u32,
    frame: u32,
    /// The region's instructions [from, to).
    from: usize,
    to: usize,
    end: End,
}

/// A region before lowering: its guest blocks, instructions and inline frames.
pub struct Formed {
    pub pc: u32,
    pub instrs: Vec<Instruction>,
    blocks: Vec<SBlock>,
    index: HashMap<(u32, u32), usize>,
    pub frames: Vec<Vec<u32>>,
    /// The code bytes the region was formed from, as (address, length) ranges.
    pub ranges: Vec<(u32, u32)>,
    /// A tc function (tcfn.rs): a fall-through into a block of the region is an edge, a direct
    /// call with a block at its return address returns there (`Call::cont`), and back edges
    /// don't poll.
    tc: bool,
    /// tc: the blocks (by pc) that only go on from a rep movs or rep stos in the middle of one
    /// of tc's own blocks (`End::RepBulk`). No address in the runtime's function table names
    /// them, so they are no entries of the function, and what the block before them knew
    /// reaches them.
    inner: HashSet<u32>,
    /// tc: the known targets of a jump-table `jmp` (by its address); its block branches to
    /// those that are blocks of the function, and any other address leaves with `EXIT_JUMP`.
    jumps: HashMap<u32, Vec<u32>>,
    /// tc: indirect jumps in `jumps` whose target list is incomplete (trimmed against a
    /// suspected neighbour or with unkept cross-function targets routed to the dispatcher):
    /// the fallback exit is reachable and must keep all flags/regs/x87 (`Exit::incomplete`).
    incomplete_jumps: HashSet<u32>,
    /// tc: the loop heads with a spin check (`ir::Op::Spin`), true for every time round.
    spins: HashMap<u32, bool>,
    /// tc: the loop heads with a loop barrier (`ir::Op::Barrier`).
    barriers: HashSet<u32>,
    /// tc: cpuid's leaves, as Rust mode's (`runtime::cpuid_leaves`, sse or not); none, it stays
    /// a fallback (the JIT's, 64-bit code's).
    cpuid: Option<bool>,
    /// tc: TC_ATOMICS, as Rust mode has it for the module (codegen atomics_on): xchg with
    /// memory is an atomic swap (`Op::Swap`) and mfence a fence; off, the plain instruction.
    atomics: bool,
    /// tc: a chunk of a function too big to compile whole (tc's MAX_FUNC_BLOCKS): the blocks
    /// of its sibling chunks. A jump or fall-through there, or a call returning there, leaves
    /// with `EXIT_RET` and that address, as Rust mode's `goto` returns it to the trampoline
    /// (which dispatches it) instead of entering the sibling: a loop across chunks would grow
    /// the stack. So does an indirect jump to any address not in the chunk (the dispatcher's
    /// default arm, `return pc`). None: not a chunk. Each block with the entry of the chunk it
    /// is in (0 from `with_siblings`).
    siblings: Option<HashMap<u32, u32>>,
    /// tc: with `siblings`, the whole function's entry when the edges to sibling blocks whose
    /// address is known leave with `EXIT_CHUNK` instead (`with_chunks`).
    chunk_jumps: Option<u32>,
    /// tc: TC_IR_COUNT, the counted build: each straight run of code adds its guest
    /// instructions to the runtime's executed-instruction counters (`ir::Op::Count`).
    count: bool,
    /// tc: TC_COVERAGE=1 / TC_COVERAGE=counts: guest block entry pc -> (coverage byte index,
    /// tick). `tick == 0` stores 1 (`TC_COVERAGE=1`); `tick > 0` saturating-increments the byte
    /// up to 255 and charges `tick` guest instructions to `tcir_cov_tick` (`TC_COVERAGE=counts`).
    coverage: HashMap<u32, (u32, u32)>,
    /// tc: the instructions whose operands the program may patch, by address (Rust mode's
    /// smc_offsets: a writable section's, and detect_smc's): their displacement and first
    /// immediate are read from the code bytes at run time, as Rust mode reads them (get_op,
    /// the address's displacement), not baked.
    patched: HashMap<u32, Patched>,
    /// tc: the instructions the program may rewrite (Rust mode's sites, tc codegen smc.rs), by
    /// address: the code bytes to compare before each runs. Others than these leave with
    /// `EXIT_GUARD` there.
    checks: HashMap<u32, Vec<ByteCheck>>,
    /// tc: of those, the sites with other versions compiled in too, by address.
    versions: HashMap<u32, Versions>,
    /// tc: a flat DOS module's function (front_dos.rs).
    dos: Option<dos::DosForm>,
    /// tc: a real-mode 16-bit DOS module's function (front_real.rs).
    real: Option<real::RealForm>,
    /// tc, a Windows image: the functions whose entry reads arithmetic flags a direct call
    /// hands them (tc func::flag_modes: they read them before writing them, or pass them back
    /// to a caller that reads them after the call). A way out through a call to any other
    /// function, through a pointer, or to an address a jump table doesn't name reads none
    /// (`Formed::need`), as no compiler's code hands flags there: Rust mode's rule. None (the
    /// JIT, DOS programs): every way out reads all of them.
    call_reads: Option<HashSet<u32>>,
    /// With `call_reads`: a caller of the function reads the flags after its call (tc
    /// func::flag_modes' `ret`), so its returns hand them back. Else a return reads none:
    /// llvm.rs stores no flags at one (callflags.rs' marks, which tc checks are among these).
    returns_flags: bool,
    /// Companion AF-only cross-function sets (`tc func::af_modes`): direct callees/jumps/chunks
    /// that can read AF at entry, and whether a caller can read AF after this function returns.
    /// None: intra-function D2 behavior (zero overhead on non-AF exits).
    af_reads: Option<HashSet<u32>>,
    returns_af: bool,
    /// tc, a Windows image: indirect jumps (`End::JmpInd`) known to be tail calls into Windows
    /// imports (not context-restoring ones), by instruction address. Combined with ESP-balanced
    /// pointer tail jumps in `pointer_tail_jumps()`.
    tail_jumps: HashSet<u32>,
    /// tc, a Windows image: known net stack-pop (`ret N`, bytes popped past the return address)
    /// of direct callees (`func::direct_ret_pops`), so `exit_flags()` preserves ESP tracking
    /// across direct calls and flags intra-frame `push; ret` exits after a call (H320).
    callee_pops: HashMap<u32, i32>,
    /// tc: the instructions left to an interpreter step (`tcfn::form_steps`), by address. Each
    /// block that reaches one leaves there with `EXIT_TRAP`, which comes back: whatever reads
    /// the region must take such an exit as reading and writing all the state (the registers,
    /// the flags word, x87, memory), and the instruction after it as entered by address.
    pub stepped: HashSet<u32>,
}

/// Code bytes that must be as they were when the code was compiled: the `size` (1, 2 or 4) at
/// `addr` and `mask` are `val`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteCheck {
    pub addr: u32,
    pub size: u8,
    pub mask: u32,
    pub val: u32,
}

/// The other versions of a site the program is known to write there (tc codegen smc.rs), each
/// compiled beside the original in blocks of its own: they run where the code bytes are theirs,
/// and the code after the site is shared. Bytes of no version leave with `EXIT_GUARD`.
#[derive(Clone, Debug)]
pub struct Versions {
    /// The original's instructions, all in one block, before its last unless it is that one: a
    /// branch, whose versions are the same branch to other targets.
    pub len: usize,
    pub other: Vec<Version>,
}

/// One such version: the bytes that tell it, its instructions and their constants read from the
/// code (`Formed::with_patched`).
#[derive(Clone, Debug)]
pub struct Version {
    pub checks: Vec<ByteCheck>,
    pub instrs: Vec<Instruction>,
    pub patched: HashMap<u32, Patched>,
}

/// Where a patchable instruction's constants sit (iced ConstantOffsets): its displacement's
/// and its first immediate's offset within it and size in bytes; size 0: none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Patched {
    pub disp: (u8, u8),
    pub imm: (u8, u8),
}

impl Patched {
    pub fn of(co: &iced_x86::ConstantOffsets) -> Self {
        let at = |has: bool, o: usize, n: usize| if has { (o as u8, n as u8) } else { (0, 0) };
        Patched {
            disp: at(
                co.has_displacement(),
                co.displacement_offset(),
                co.displacement_size(),
            ),
            imm: at(
                co.has_immediate(),
                co.immediate_offset(),
                co.immediate_size(),
            ),
        }
    }
}

impl Formed {
    /// The blocks of the function's other chunks, when it is a chunk (tc's Partition::split).
    pub fn with_siblings(mut self, siblings: HashSet<u32>) -> Self {
        self.siblings = Some(siblings.into_iter().map(|b| (b, 0)).collect());
        self.chunk_jumps = None;
        self
    }

    /// As `with_siblings`, with the entry of the chunk each sibling block is in and the whole
    /// function's entry `whole`: a jump or fall-through to a sibling's block, or a call
    /// returning to one, leaves with `EXIT_CHUNK`, which the LLVM back end can turn into a
    /// tail call of that chunk (`Region::chunks`). An indirect jump out of the chunk still
    /// leaves with `EXIT_RET`: its target is known only when it runs.
    pub fn with_chunks(mut self, siblings: HashMap<u32, u32>, whole: u32) -> Self {
        self.siblings = Some(siblings);
        self.chunk_jumps = Some(whole);
        self
    }

    /// The kind an edge to `pc` leaves with when a block of a sibling chunk starts there.
    fn sibling(&self, pc: u32) -> Option<u32> {
        let known = self.siblings.as_ref()?.contains_key(&pc);
        known.then_some(if self.chunk_jumps.is_some() {
            EXIT_CHUNK
        } else {
            EXIT_RET
        })
    }

    /// tc, a Windows image: the direct callees that read the flags a call hands them
    /// (`call_reads`).
    pub fn with_call_reads(mut self, reads: HashSet<u32>, returns_flags: bool) -> Self {
        self.call_reads = Some(reads);
        self.returns_flags = returns_flags;
        self
    }

    /// tc, a Windows image: direct callees/jumps/chunks that can read AF at entry (`reads`),
    /// and whether a caller can read AF after this function returns (`returns_af`).
    pub fn with_af_reads(mut self, reads: HashSet<u32>, returns_af: bool) -> Self {
        self.af_reads = Some(reads);
        self.returns_af = returns_af;
        self
    }

    /// tc, a Windows image: indirect jumps (`End::JmpInd`) known to target non-context Windows
    /// imports (`jmp [iat]`).
    pub fn with_tail_jumps(mut self, jumps: HashSet<u32>) -> Self {
        self.tail_jumps = jumps;
        self
    }

    /// The jump `l` goes through a table with a case nobody may have found: one that is said to
    /// (`incomplete_jumps`), or any with an index and no known targets (`jmp [ebx+ecx*4]`).
    fn through_table(&self, l: &Instruction) -> bool {
        self.incomplete_jumps.contains(&l.ip32())
            || l.memory_index() != Register::None && !self.jumps.contains_key(&l.ip32())
    }

    /// tc, a Windows image: known `ret N` stack cleanup (bytes past the return address) of direct
    /// callees (`callee_pops`), used by `exit_flags()` to preserve ESP tracking across direct
    /// calls (H320).
    pub fn with_callee_pops(mut self, pops: HashMap<u32, i32>) -> Self {
        self.callee_pops = pops;
        self
    }
}

/// Per-region exit flag overrides computed before liveness:
/// - `tail_jumps`: indirect jumps proven to leave at `entry_esp` (or known non-context Windows
///   imports), where flags are dead.
/// - `intra_rets`: `End::Ret` instructions that may execute as intra-frame `push target; ret`
///   (`esp <= entry_esp` after the pop), where flags stay live even when `!returns_flags` (H273).
#[derive(Default)]
struct ExitFlags {
    tail_jumps: HashSet<u32>,
    intra_rets: HashSet<u32>,
    unknown_esp_rets: u32,
}

impl Formed {
    /// True if any address-taken block inside this function reads arithmetic flags at its start.
    /// Such a function may be using an un-tabled `jmp reg` / `jmp [mem]` as an intra-function
    /// computed jump into flag-reading code (e.g. an unrolled `adc` chain) rather than a tail call.
    ///
    /// `pointer_tail_jumps` asks only when the function has such a jump, by register or through
    /// memory. If the function also computes with one of its labels, the jump may go to any of
    /// its instructions, back from the label too, and into the middle of a block: then a flag
    /// reader anywhere counts.
    fn has_address_taken_flag_reader(&self) -> bool {
        let n = self.blocks.len();
        let mut has_pred = vec![false; n];
        let mut min_pc = u32::MAX;
        let mut max_end = 0u32;
        for (bi, b) in self.blocks.iter().enumerate() {
            if b.frame == 0 && b.to > b.from {
                min_pc = min_pc.min(b.pc);
                if let Some(last) = self.instrs.get(b.to - 1) {
                    max_end = max_end.max(last.next_ip32());
                }
            }
            let last = self
                .instrs
                .get(b.to.wrapping_sub(1))
                .filter(|_| b.to > b.from);
            let mark = |pc: u32, has_pred: &mut [bool]| {
                if let Some(s) = self.block_of(pc, b.frame) {
                    has_pred[s] = true;
                }
            };
            match (b.end, last) {
                (End::Jcc, Some(l)) => {
                    mark(l.near_branch32(), &mut has_pred);
                    mark(l.next_ip32(), &mut has_pred);
                }
                (End::Jmp, Some(l)) => mark(l.near_branch32(), &mut has_pred),
                (End::Stop(pc) | End::Gap(pc, _), _) if self.tc => {
                    if let Some(s) = self.block_of(pc, b.frame)
                        && s != bi
                    {
                        has_pred[s] = true;
                    }
                }
                (End::Call | End::CallInd, Some(l)) if self.tc => {
                    mark(l.next_ip32(), &mut has_pred)
                }
                (End::Rep, Some(l)) => {
                    mark(l.ip32(), &mut has_pred);
                    mark(l.next_ip32(), &mut has_pred);
                }
                (End::RepBulk(lp), Some(l)) => {
                    has_pred[lp] = true;
                    mark(l.next_ip32(), &mut has_pred);
                }
                (End::RepLoop, Some(l)) => {
                    has_pred[bi] = true;
                    mark(l.next_ip32(), &mut has_pred);
                }
                (End::JmpInd, Some(l)) if b.frame == 0 => {
                    if let Some(ts) = self.jumps.get(&l.ip32()) {
                        for &t in ts {
                            mark(t, &mut has_pred);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut taken_pcs = HashSet::new();
        let mut min_indexed: Option<u32> = None;
        let mut mark_indexed = |addr: u32| {
            min_indexed = Some(min_indexed.map_or(addr, |m| m.min(addr)));
        };
        let mut any_instr_taken = false;
        if min_pc < max_end {
            for i in &self.instrs {
                for op in 0..i.op_count() {
                    if i.op_kind(op) == OpKind::Immediate32 {
                        let imm = i.immediate32();
                        if imm >= min_pc && imm < max_end {
                            taken_pcs.insert(imm);
                            if matches!(i.mnemonic(), Mnemonic::Add) {
                                mark_indexed(imm);
                                any_instr_taken = true;
                            } else if matches!(i.mnemonic(), Mnemonic::Mov | Mnemonic::Sub)
                                && i.op0_kind() == OpKind::Register
                            {
                                any_instr_taken = true;
                            }
                        }
                    }
                }
                if i.mnemonic() == Mnemonic::Lea
                    || (0..i.op_count()).any(|op| i.op_kind(op) == OpKind::Memory)
                {
                    let disp = i.memory_displacement32();
                    if disp >= min_pc && disp < max_end {
                        taken_pcs.insert(disp);
                        let indexed =
                            i.memory_base() != Register::None || i.memory_index() != Register::None;
                        if indexed {
                            mark_indexed(disp);
                            any_instr_taken = true;
                        } else if i.mnemonic() == Mnemonic::Lea {
                            any_instr_taken = true;
                        }
                    }
                }
            }
        }
        let mut taken = vec![false; n];
        let mut any_taken = false;
        for (bi, b) in self.blocks.iter().enumerate() {
            if b.frame == 0
                && b.end != End::RepLoop
                && !self.inner.contains(&b.pc)
                && (any_instr_taken
                    || (bi > 0 && !has_pred[bi])
                    || taken_pcs.contains(&b.pc)
                    || min_indexed.is_some_and(|m| b.pc >= m))
            {
                taken[bi] = true;
                any_taken = true;
            }
        }
        if !any_taken {
            return false;
        }
        let mut used = vec![0u32; n];
        let mut def = vec![0u32; n];
        let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut out_need = vec![0u32; n];
        for (bi, b) in self.blocks.iter().enumerate() {
            let is = self.instrs.get(b.from..b.to).unwrap_or(&[]);
            (used[bi], def[bi]) = flag_use(self, is);
            let last = is.last();
            let add =
                |pc: u32, succ: &mut Vec<usize>, need: &mut u32| match self.block_of(pc, b.frame) {
                    Some(s) => succ.push(s),
                    None if self.tc => *need |= self.need_jump(pc, b.frame),
                    None => {}
                };
            let succ = &mut succs[bi];
            let need = &mut out_need[bi];
            match (b.end, last) {
                (End::Jcc, Some(l)) => {
                    add(l.near_branch32(), succ, need);
                    add(l.next_ip32(), succ, need);
                }
                (End::Jmp, Some(l)) => add(l.near_branch32(), succ, need),
                (End::Stop(pc) | End::Gap(pc, _), _) if self.tc => match self.block_of(pc, b.frame)
                {
                    Some(s) if s != bi => succ.push(s),
                    _ => *need |= self.need_jump(pc, b.frame),
                },
                (End::Call, Some(l)) if self.tc => {
                    if self
                        .call_reads
                        .as_ref()
                        .is_some_and(|r| r.contains(&l.near_branch32()))
                    {
                        *need |= TRACKED;
                    }
                }
                (End::Rep, Some(l)) => {
                    add(l.ip32(), succ, need);
                    add(l.next_ip32(), succ, need);
                }
                (End::RepBulk(lp), Some(l)) => {
                    succ.push(lp);
                    add(l.next_ip32(), succ, need);
                }
                (End::RepLoop, Some(l)) => {
                    succ.push(bi);
                    add(l.next_ip32(), succ, need);
                }
                (End::JmpInd, Some(l)) if b.frame == 0 => {
                    if let Some(ts) = self.jumps.get(&l.ip32()) {
                        for &t in ts {
                            if let Some(s) = self.block_of(t, 0) {
                                succ.push(s);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let mut live = vec![0u32; n];
        loop {
            let mut changed = false;
            for bi in (0..n).rev() {
                let mut out = out_need[bi];
                for &s in &succs[bi] {
                    out |= live[s];
                }
                let v = used[bi] | (out & !def[bi]);
                if v != live[bi] {
                    live[bi] = v;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if (0..n).any(|bi| taken[bi] && live[bi] != 0) {
            return true;
        }
        // A flag set earlier in a block hides its later readers from the block's start.
        any_instr_taken
            && self.blocks.iter().enumerate().any(|(bi, b)| {
                let mut need = succs[bi].iter().fold(out_need[bi], |o, &s| o | live[s]);
                let is = self.instrs.get(b.from..b.to).unwrap_or(&[]);
                b.frame == 0
                    && is.iter().rev().any(|i| {
                        let (used, def) = flag_use(self, std::slice::from_ref(i));
                        need = used | (need & !def);
                        need != 0
                    })
            })
    }

    /// Indirect jumps (`End::JmpInd` with no jump table) that are tail calls to a callee rather
    /// than intra-function computed jumps or `longjmp` (`tail_jumps`), plus `End::Ret` sites that
    /// may be intra-frame `push target; ret` (`intra_rets`, H273).
    fn exit_flags(&self) -> ExitFlags {
        let mut out = if self.call_reads.is_some() {
            ExitFlags {
                tail_jumps: self.tail_jumps.clone(),
                intra_rets: HashSet::new(),
                unknown_esp_rets: 0,
            }
        } else {
            return ExitFlags::default();
        };
        // Not one through a table with a case nobody may have found (3429).
        let through_pointer =
            |l: &Instruction| !self.jumps.contains_key(&l.ip32()) && !self.through_table(l);
        let has_tail_candidate = self.siblings.is_none()
            && self.blocks.iter().any(|b| {
                b.frame == 0
                    && b.end == End::JmpInd
                    && b.to > b.from
                    && (self.instrs.get(b.to - 1))
                        .is_some_and(|l| through_pointer(l) && !out.tail_jumps.contains(&l.ip32()))
            });
        let has_ret_candidate = !self.returns_flags
            && self.blocks.iter().any(|b| {
                b.frame == 0
                    && b.end == End::Ret
                    && b.to > b.from
                    && self
                        .instrs
                        .get(b.to - 1)
                        .is_some_and(|l| l.code() != Code::Iretd)
            })
            && self.instrs.iter().any(|i| {
                matches!(
                    i.mnemonic(),
                    Mnemonic::Push
                        | Mnemonic::Pusha
                        | Mnemonic::Pushad
                        | Mnemonic::Pushf
                        | Mnemonic::Pushfd
                        | Mnemonic::Sub
                        | Mnemonic::Add
                        | Mnemonic::Lea
                ) || (i.op_count() > 0
                    && i.op0_kind() == OpKind::Memory
                    && i.memory_base() == Register::ESP)
            });
        // A jump that may go to a flag reader inside the function is no tail call (P5, U1).
        let has_tail_candidate = has_tail_candidate && !self.has_address_taken_flag_reader();
        if !has_tail_candidate && !has_ret_candidate {
            return out;
        }
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Esp {
            Exact(i32),
            Range(i32, i32),
            /// Relative stack offset after an unknown-pop call: `rel` is the delta since the
            /// baseline, `high` is the highest `rel` reached (cleanup high-water), and `wrote_at`
            /// is the highest `rel` written via `push` or a store to `[esp + disp]` (`i32::MIN`
            /// = none). A normal frameless epilogue (`add esp, N; pop reg; ret`) stays clean
            /// (`rel >= high && !wrote_high`), while `push T; ret` or `mov [esp], T; ret`
            /// after an unknown-pop call makes `rel < high || wrote_high` (H366/H434 without
            /// disabling dead-flag elimination on ordinary import/pointer callers or stores above
            /// the return slot).
            AfterCall {
                rel: i32,
                high: i32,
                wrote_high: bool,
            },
            /// Normalized join of mismatching clean states (keeps lattice height finite).
            CleanJoin,
            /// Truly dynamic ESP (e.g. `sub esp, eax`) or dirty mismatching join.
            Unknown,
        }
        impl Esp {
            fn clean_call() -> Self {
                Esp::AfterCall {
                    rel: 0,
                    high: 0,
                    wrote_high: false,
                }
            }
            fn is_clean(self) -> bool {
                match self {
                    Esp::Exact(d) => d >= 0,
                    Esp::Range(lo, _) => lo >= 0,
                    Esp::AfterCall {
                        rel,
                        high,
                        wrote_high,
                    } => rel >= high && !wrote_high,
                    Esp::CleanJoin => true,
                    Esp::Unknown => false,
                }
            }
            fn add(self, d: i32) -> Self {
                match self {
                    Esp::Exact(x) => Esp::Exact(x.wrapping_add(d)),
                    Esp::Range(lo, hi) => Esp::Range(lo.saturating_add(d), hi.saturating_add(d)),
                    Esp::AfterCall {
                        rel,
                        high,
                        wrote_high,
                    } => {
                        let nr = rel.saturating_add(d);
                        if nr > high {
                            Esp::AfterCall {
                                rel: nr,
                                high: nr,
                                wrote_high: false,
                            }
                        } else {
                            Esp::AfterCall {
                                rel: nr,
                                high,
                                wrote_high,
                            }
                        }
                    }
                    Esp::CleanJoin => Esp::AfterCall {
                        rel: d,
                        high: d.max(0),
                        wrote_high: false,
                    },
                    Esp::Unknown => Esp::Unknown,
                }
            }
            fn push(self, bytes: i32) -> Self {
                self.add(-bytes)
            }
            fn write_esp(self, disp: Option<i32>, size: i32) -> Self {
                match (self, disp) {
                    (
                        Esp::AfterCall {
                            rel,
                            high,
                            wrote_high,
                        },
                        Some(d),
                    ) => {
                        let at = rel.saturating_add(d);
                        let hit = at < high.saturating_add(4) && at.saturating_add(size) > high;
                        Esp::AfterCall {
                            rel,
                            high,
                            wrote_high: wrote_high || hit,
                        }
                    }
                    (Esp::CleanJoin, Some(d)) => {
                        let hit = d < 4 && d.saturating_add(size) > 0;
                        Esp::AfterCall {
                            rel: 0,
                            high: 0,
                            wrote_high: hit,
                        }
                    }
                    (Esp::AfterCall { .. } | Esp::CleanJoin, None) => Esp::Unknown,
                    (other, _) => other,
                }
            }
            fn join_into(self, other: Self) -> Self {
                use Esp::*;
                if self == other {
                    return self;
                }
                match (self, other) {
                    (Exact(a), Exact(b)) => Range(a.min(b), a.max(b)),
                    (Exact(a), Range(lo, hi)) => Range(lo.min(a), hi.max(a)),
                    (Range(lo, hi), Exact(a)) if a >= lo && a <= hi => Range(lo, hi),
                    (Range(l1, h1), Range(l2, h2)) if l2 >= l1 && h2 <= h1 => Range(l1, h1),
                    (Unknown, _) | (_, Unknown) => Unknown,
                    (a, b) if a.is_clean() && b.is_clean() => CleanJoin,
                    _ => Unknown,
                }
            }
            /// Whether `ret` at this ESP state may pop a return address written by the function
            /// itself (H273, H366, H403, H432, H434).
            ///
            /// Accepted hand-written edge cases (H434/H470/H480): flags dropped where ESP is unknown;
            /// stores above `high` that are later popped into place; blocks behind a sibling-seeded
            /// chunk block; partial/wider slot-0 writes and `pop dword [esp]`; a return slot written
            /// through `[ebp+4]` in a chunk; slot-0 overwrites after an unknown-pop call via string
            /// stores or copies of ESP.
            fn may_be_intra(self, wrote_slot_0: bool) -> bool {
                match self {
                    // H403 + H432: any `d < 0` pops a slot below entry ESP (including `push T;
                    // ret 4`), and `d == 0` is intra-frame when the function itself wrote slot 0.
                    Esp::Exact(d) => d < 0 || (d == 0 && wrote_slot_0),
                    Esp::Range(lo, _) => lo < 0 || (lo <= 0 && wrote_slot_0),
                    Esp::AfterCall {
                        rel,
                        high,
                        wrote_high,
                    } => rel < high || wrote_high,
                    Esp::CleanJoin => false,
                    // H366 scope cut: with unknown ESP we do not keep flags at `ret` (counted and
                    // warned once per module, H433).
                    Esp::Unknown => false,
                }
            }
        }
        // Track offsets from entry ESP in [ESP, EBP, EBX, ESI, EDI].
        let slot = |r: Register| -> Option<usize> {
            match r {
                Register::ESP => Some(0),
                Register::EBP => Some(1),
                Register::EBX => Some(2),
                Register::ESI => Some(3),
                Register::EDI => Some(4),
                _ => None,
            }
        };
        let sub_slot = |r: Register| -> Option<usize> {
            match r {
                Register::ESP | Register::SP => Some(0),
                Register::EBP | Register::BP => Some(1),
                Register::EBX | Register::BX | Register::BL | Register::BH => Some(2),
                Register::ESI | Register::SI => Some(3),
                Register::EDI | Register::DI => Some(4),
                _ => None,
            }
        };
        let n = self.blocks.len();
        let mut info = iced_x86::InstructionInfoFactory::new();
        let mut step_esp = |i: &Instruction, st: &mut [Esp; 5], wrote_slot_0: &mut bool| {
            use Mnemonic::*;
            if st.iter().all(|&s| s == Esp::Unknown) {
                return;
            }
            let imm_patched = self.imm_patched(i);
            let disp_patched = self.patched.get(&i.ip32()).is_some_and(|p| p.disp.1 != 0);
            match i.mnemonic() {
                Push if i.op_count() == 1
                    && !matches!(
                        i.code(),
                        Code::Push_r16 | Code::Push_rm16 | Code::Pushw_imm8 | Code::Push_imm16
                    ) =>
                {
                    st[0] = st[0].push(4);
                    if matches!(st[0], Esp::Exact(0))
                        || matches!(st[0], Esp::Range(lo, hi) if lo <= 0 && hi >= 0)
                    {
                        *wrote_slot_0 = true;
                    }
                }
                Pusha | Pushad => {
                    st[0] = st[0].push(32);
                    if matches!(st[0], Esp::Exact(d) if d <= 0 && d + 32 > 0)
                        || matches!(st[0], Esp::Range(lo, hi) if lo <= 0 && hi + 32 > 0)
                    {
                        *wrote_slot_0 = true;
                    }
                }
                Pushfd => {
                    st[0] = st[0].push(4);
                    if matches!(st[0], Esp::Exact(0))
                        || matches!(st[0], Esp::Range(lo, hi) if lo <= 0 && hi >= 0)
                    {
                        *wrote_slot_0 = true;
                    }
                }
                Pushf => st[0] = st[0].push(2),
                Pop if i.op_count() == 1
                    && !matches!(i.code(), Code::Pop_r16 | Code::Pop_rm16)
                    && !(i.op0_kind() == OpKind::Register
                        && matches!(i.op0_register(), Register::ESP | Register::SP)) =>
                {
                    if i.op0_kind() == OpKind::Register
                        && let Some(k) = sub_slot(i.op0_register())
                    {
                        st[k] = Esp::Unknown;
                    }
                    st[0] = st[0].add(4);
                }
                Popa | Popad => {
                    st[0] = st[0].add(32);
                    for s in &mut st[1..] {
                        *s = Esp::Unknown;
                    }
                }
                Popfd => st[0] = st[0].add(4),
                Popf => st[0] = st[0].add(2),
                Add | Sub
                    if !imm_patched
                        && i.op0_kind() == OpKind::Register
                        && slot(i.op0_register()).is_some()
                        && matches!(
                            i.op1_kind(),
                            OpKind::Immediate8 | OpKind::Immediate8to32 | OpKind::Immediate32
                        ) =>
                {
                    let k = slot(i.op0_register()).unwrap();
                    let imm = match i.op1_kind() {
                        OpKind::Immediate8 => i.immediate8() as i32,
                        OpKind::Immediate8to32 => i.immediate8to32(),
                        OpKind::Immediate32 => i.immediate32() as i32,
                        _ => unreachable!(),
                    };
                    let delta = if i.mnemonic() == Add {
                        imm
                    } else {
                        imm.wrapping_neg()
                    };
                    st[k] = st[k].add(delta);
                }
                Mov if i.op0_kind() == OpKind::Register && i.op1_kind() == OpKind::Register => {
                    if let Some(dst) = slot(i.op0_register()) {
                        st[dst] = slot(i.op1_register()).map_or(Esp::Unknown, |src| st[src]);
                    } else if let Some(dst) = sub_slot(i.op0_register()) {
                        st[dst] = Esp::Unknown;
                    }
                }
                Lea if !disp_patched
                    && i.op0_kind() == OpKind::Register
                    && slot(i.op0_register()).is_some()
                    && i.memory_index() == Register::None =>
                {
                    let dst = slot(i.op0_register()).unwrap();
                    let disp = i.memory_displacement32() as i32;
                    st[dst] = slot(i.memory_base()).map_or(Esp::Unknown, |b| st[b].add(disp));
                }
                Leave => {
                    // H470 / H480: in a split chunk, EBP is unknown at chunk entry, so `leave`
                    // resets ESP to a clean baseline (allowing a subsequent `cmp; push T; ret`
                    // in the chunk to keep flags live instead of staying `Esp::Unknown`).
                    st[0] = if self.siblings.is_some() && st[1] == Esp::Unknown {
                        Esp::clean_call()
                    } else {
                        st[1].add(4)
                    };
                    st[1] = Esp::Unknown;
                }
                _ => {
                    // H299: clear any tracked register written explicitly or implicitly
                    // (e.g. ESI/EDI by movs/lods/stos/scas/cmps, EBX by cpuid, ESP/EBP by enter).
                    let ins_info = info.info(i);
                    for u in ins_info.used_registers() {
                        if matches!(
                            u.access(),
                            iced_x86::OpAccess::Write
                                | iced_x86::OpAccess::CondWrite
                                | iced_x86::OpAccess::ReadWrite
                                | iced_x86::OpAccess::ReadCondWrite
                        ) && let Some(k) = sub_slot(u.register())
                        {
                            st[k] = Esp::Unknown;
                        }
                    }
                    // H366 + H403: record stores to `[esp/ebp/ebx/esi/edi + disp]` so
                    // `mov [esp], T; ret` marks slot 0 (when exact) or `wrote_at` (when after a
                    // call or inside a split chunk).
                    for m in ins_info.used_memory() {
                        if !matches!(
                            m.access(),
                            iced_x86::OpAccess::Write
                                | iced_x86::OpAccess::CondWrite
                                | iced_x86::OpAccess::ReadWrite
                                | iced_x86::OpAccess::ReadCondWrite
                        ) {
                            continue;
                        }
                        let disp = (i.memory_index() == Register::None && !disp_patched)
                            .then(|| i.memory_displacement32() as i32);
                        if m.base() == Register::ESP
                            && matches!(st[0], Esp::AfterCall { .. } | Esp::CleanJoin)
                        {
                            let sz = (m.memory_size().size() as i32).max(1);
                            st[0] = st[0].write_esp(disp, sz);
                        }
                        if let Some(k) = slot(m.base())
                            && let Some(d) = disp
                        {
                            match st[k] {
                                Esp::Exact(b) if b.wrapping_add(d) == 0 => *wrote_slot_0 = true,
                                Esp::Range(lo, hi)
                                    if lo.saturating_add(d) <= 0 && hi.saturating_add(d) >= 0 =>
                                {
                                    *wrote_slot_0 = true
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        };
        let push_edge = |to: usize,
                         next: ([Esp; 5], bool),
                         state: &mut [Option<([Esp; 5], bool)>],
                         work: &mut Vec<usize>| {
            match &mut state[to] {
                None => {
                    state[to] = Some(next);
                    work.push(to);
                }
                Some(old) => {
                    let joined = (
                        std::array::from_fn(|k| old.0[k].join_into(next.0[k])),
                        old.1 || next.1,
                    );
                    if joined != *old {
                        *old = joined;
                        work.push(to);
                    }
                }
            }
        };
        let mut run_esp = |use_callee_pops: bool,
                           entry_esp: Esp|
         -> Vec<Option<([Esp; 5], bool)>> {
            let mut state: Vec<Option<([Esp; 5], bool)>> = vec![None; n];
            state[0] = Some((
                [
                    entry_esp,
                    Esp::Unknown,
                    Esp::Unknown,
                    Esp::Unknown,
                    Esp::Unknown,
                ],
                false,
            ));
            let mut work = vec![0usize];
            let mut seed_siblings = use_callee_pops && self.siblings.is_some();
            loop {
                while let Some(bi) = work.pop() {
                    let Some((mut st, mut wrote0)) = state[bi] else {
                        continue;
                    };
                    let b = &self.blocks[bi];
                    let instrs = self.instrs.get(b.from..b.to).unwrap_or(&[]);
                    let ends = !matches!(b.end, End::Stop(_) | End::Gap(_, _));
                    let body = if ends {
                        instrs.split_last().map_or(&[][..], |(_, r)| r)
                    } else {
                        instrs
                    };
                    for i in body {
                        step_esp(i, &mut st, &mut wrote0);
                    }
                    let last = instrs.last();
                    match (b.end, last) {
                        (End::Jcc, Some(l)) => {
                            if let Some(s) = self.block_of(l.near_branch32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::Jmp, Some(l)) => {
                            if let Some(s) = self.block_of(l.near_branch32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::Stop(pc), _)
                            if self.tc && self.block_of(pc, b.frame).is_some_and(|s| s != bi) =>
                        {
                            if let Some(s) = self.block_of(pc, b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::Call, Some(l)) if self.tc => {
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                // H364: use known direct callee pops for `intra_rets` only; for
                                // `tail_jumps`, ESP stays unknown after a call so `call fetch; cmp;
                                // jmp eax` never gets classified as a flag-dropping tail call.
                                let mut next = st;
                                next[0] = if use_callee_pops {
                                    match self.callee_pops.get(&l.near_branch32()).copied() {
                                        Some(pop) => st[0].add(pop),
                                        None => Esp::clean_call(),
                                    }
                                } else {
                                    Esp::Unknown
                                };
                                push_edge(s, (next, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::CallInd, Some(l)) if self.tc => {
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                // Callee cleanup unknown for ESP; preserve ABI callee-saved EBP/EBX/ESI/EDI.
                                let mut next = st;
                                next[0] = if use_callee_pops {
                                    Esp::clean_call()
                                } else {
                                    Esp::Unknown
                                };
                                push_edge(s, (next, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::Rep, Some(l)) => {
                            step_esp(l, &mut st, &mut wrote0);
                            if let Some(s) = self.block_of(l.ip32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::RepBulk(lp), Some(l)) => {
                            step_esp(l, &mut st, &mut wrote0);
                            push_edge(lp, (st, wrote0), &mut state, &mut work);
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::RepLoop, Some(l)) => {
                            step_esp(l, &mut st, &mut wrote0);
                            push_edge(bi, (st, wrote0), &mut state, &mut work);
                            if let Some(s) = self.block_of(l.next_ip32(), b.frame) {
                                push_edge(s, (st, wrote0), &mut state, &mut work);
                            }
                        }
                        (End::JmpInd, Some(l))
                            if b.frame == 0 && self.jumps.contains_key(&l.ip32()) =>
                        {
                            for &t in &self.jumps[&l.ip32()] {
                                if let Some(s) = self.block_of(t, 0) {
                                    push_edge(s, (st, wrote0), &mut state, &mut work);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // H431: in a split chunk, any block not reached from block 0 may still be
                // entered from a sibling chunk; seed those blocks as clean and propagate.
                if !seed_siblings {
                    break;
                }
                seed_siblings = false;
                for (bi, b) in self.blocks.iter().enumerate() {
                    if state[bi].is_none()
                        && b.frame == 0
                        && b.end != End::RepLoop
                        && !self.inner.contains(&b.pc)
                    {
                        state[bi] = Some((
                            [
                                Esp::clean_call(),
                                Esp::Unknown,
                                Esp::Unknown,
                                Esp::Unknown,
                                Esp::Unknown,
                            ],
                            false,
                        ));
                        work.push(bi);
                    }
                }
                if work.is_empty() {
                    break;
                }
            }
            state
        };
        let tail_state = has_tail_candidate.then(|| run_esp(false, Esp::Exact(0)));
        // H404: split chunks have unknown entry ESP, so start them at `clean_call()` rather than
        // skipping `intra_rets`: normal epilogues stay clean while `cmp; push T; ret` stays live.
        let intra_entry = if self.siblings.is_some() {
            Esp::clean_call()
        } else {
            Esp::Exact(0)
        };
        let intra_state = has_ret_candidate.then(|| run_esp(true, intra_entry));
        if let Some(tail_state) = tail_state {
            for (bi, b) in self.blocks.iter().enumerate() {
                if b.frame != 0 || b.to <= b.from || b.end != End::JmpInd {
                    continue;
                }
                let Some((mut st, mut wrote0)) = tail_state[bi] else {
                    continue;
                };
                let instrs = &self.instrs[b.from..b.to];
                let Some((l, body)) = instrs.split_last() else {
                    continue;
                };
                if !through_pointer(l) {
                    continue;
                }
                for i in body {
                    step_esp(i, &mut st, &mut wrote0);
                }
                if st[0] == Esp::Exact(0) {
                    out.tail_jumps.insert(l.ip32());
                }
            }
        }
        if let Some(intra_state) = intra_state {
            for (bi, b) in self.blocks.iter().enumerate() {
                if b.frame != 0 || b.to <= b.from || b.end != End::Ret {
                    continue;
                }
                let Some((mut st, mut wrote0)) = intra_state[bi] else {
                    continue;
                };
                let instrs = &self.instrs[b.from..b.to];
                let Some((l, body)) = instrs.split_last() else {
                    continue;
                };
                if self.returns_flags || l.code() == Code::Iretd {
                    continue;
                }
                for i in body {
                    step_esp(i, &mut st, &mut wrote0);
                }
                if st[0].may_be_intra(wrote0) {
                    out.intra_rets.insert(l.ip32());
                } else if st[0] == Esp::Unknown && self.siblings.is_none() {
                    // H479: omit split chunks from the unknown-ESP warning count (EBP is unknown
                    // at chunk entry so ordinary epilogues cannot be distinguished from dynamic ESP).
                    out.unknown_esp_rets += 1;
                }
            }
        }
        out
    }

    /// The arithmetic flags a direct jump or fall-through leaving the region to `pc` reads.
    fn need_jump(&self, pc: u32, frame: u32) -> u32 {
        if frame != 0 || self.sibling(pc).is_some() {
            return TRACKED;
        }
        let Some(reads) = &self.call_reads else {
            return TRACKED;
        };
        if reads.contains(&pc) { TRACKED } else { 0 }
    }

    /// The arithmetic flags a divide error's handler gets (`liveness`).
    fn fault_need(&self) -> u32 {
        if self.call_reads.is_some() {
            0
        } else {
            TRACKED
        }
    }

    /// The arithmetic flags the way out at the end of `l` (a block's last instruction, of
    /// `end`) reads: a call's callee, a jump table's other addresses, or a tail jump through a
    /// pointer/import. Every other way out reads all of them. Liveness (`liveness`) and the
    /// state the way out takes (`Fe::state`) both come from here.
    fn need(&self, end: End, l: &Instruction, exits: &ExitFlags) -> u32 {
        let Some(reads) = &self.call_reads else {
            return TRACKED;
        };
        match end {
            // Natively nothing is handed through a pointer or into Windows; the scan
            // (tc callflags.rs) fails the build of a program whose code reads flags after
            // such a call.
            End::CallInd => 0,
            End::Call if reads.contains(&l.near_branch32()) => TRACKED,
            End::Call => 0,
            // An iretd's flags are the runtime's to restore; an intra-frame `push target; ret`
            // keeps arithmetic flags live for its target (H273).
            End::Ret
                if !self.returns_flags
                    && l.code() != Code::Iretd
                    && !exits.intra_rets.contains(&l.ip32()) =>
            {
                0
            }
            // A table's other addresses: none of its targets, so no code that reads what
            // the compare before the table left (Rust mode follows only the table's known
            // targets). A target another chunk or function has still reads them. Also a tail
            // jump through a pointer at entry ESP or into a Windows import.
            End::JmpInd
                if self.jumps.get(&l.ip32()).is_some_and(|ts| {
                    !self.incomplete_jumps.contains(&l.ip32())
                        && !ts.is_empty()
                        && ts.iter().all(|&t| self.block_of(t, 0).is_some())
                }) || exits.tail_jumps.contains(&l.ip32()) =>
            {
                0
            }
            _ => TRACKED,
        }
    }

    /// Whether an external direct jump or fall-through leaving the region to `pc` reads AF.
    fn af_need_jump(&self, pc: u32, frame: u32) -> bool {
        if frame != 0 {
            return false;
        }
        match &self.af_reads {
            Some(reads) => reads.contains(&pc),
            None => self.sibling(pc).is_some(),
        }
    }

    /// Whether the way out at the end of `l` (of `end`) reads AF.
    fn af_need(&self, end: End, l: &Instruction, tail_jumps: &ExitFlags) -> bool {
        let Some(reads) = &self.af_reads else {
            return false;
        };
        match end {
            End::CallInd => false,
            End::Call => reads.contains(&l.near_branch32()),
            // `push T; ret` within the function (H273) goes on at T: AF counts there if the
            // function reads it at all.
            End::Ret => {
                l.code() != Code::Iretd
                    && (self.returns_af
                        || tail_jumps.intra_rets.contains(&l.ip32())
                            && self.instrs.iter().any(reads_af))
            }
            End::JmpInd => {
                if let Some(ts) = self.jumps.get(&l.ip32()).filter(|ts| !ts.is_empty()) {
                    ts.iter()
                        .any(|&t| self.block_of(t, 0).is_none() && reads.contains(&t))
                        || self.incomplete_jumps.contains(&l.ip32())
                            && (self.returns_af || reads.contains(&l.ip32()))
                } else if tail_jumps.tail_jumps.contains(&l.ip32()) {
                    false
                } else {
                    self.returns_af || reads.contains(&l.ip32())
                }
            }
            _ => false,
        }
    }

    /// Whether any external exit of block `bi` reads AF (mirroring `Formed::succ`).
    fn af_out(&self, bi: usize, tail_jumps: &ExitFlags) -> bool {
        let Some(b) = self.blocks.get(bi) else {
            return false;
        };
        let last = self
            .instrs
            .get(b.to.wrapping_sub(1))
            .filter(|_| b.to > b.from);
        match (b.end, last) {
            (End::Jcc, Some(l)) if self.tc => [l.near_branch32(), l.next_ip32()]
                .into_iter()
                .any(|pc| self.block_of(pc, b.frame).is_none() && self.af_need_jump(pc, b.frame)),
            (End::Jmp, Some(l)) if self.tc => {
                let t = l.near_branch32();
                self.block_of(t, b.frame).is_none() && self.af_need_jump(t, b.frame)
            }
            (End::Call | End::CallInd, Some(l)) if self.tc => self.af_need(b.end, l, tail_jumps),
            (End::Stop(pc), Some(_))
                if self.tc && !self.block_of(pc, b.frame).is_some_and(|s| s != bi) =>
            {
                self.af_need_jump(pc, b.frame)
            }
            (End::Rep | End::RepBulk(_) | End::RepLoop, Some(l)) if self.tc => {
                let next = l.next_ip32();
                self.block_of(next, b.frame).is_none() && self.af_need_jump(next, b.frame)
            }
            (End::Ret | End::JmpInd, Some(l)) if self.tc => self.af_need(b.end, l, tail_jumps),
            _ => false,
        }
    }

    /// The instructions whose displacement and immediate are read from the code bytes at run
    /// time (tc: Rust mode's smc_offsets), by address.
    pub fn with_patched(mut self, patched: HashMap<u32, Patched>) -> Self {
        self.patched = patched;
        self
    }

    /// The code bytes to compare before an instruction runs (tc: a rewritten site's), by
    /// address.
    pub fn with_checks(mut self, checks: HashMap<u32, Vec<ByteCheck>>) -> Self {
        self.checks = checks;
        self
    }

    /// Compile `versions` in at these sites (each with a check of its original, `with_checks`).
    pub fn with_versions(mut self, versions: HashMap<u32, Versions>) -> Self {
        self.versions = versions;
        self
    }

    /// Linear address of instruction `i` (`(CS << 4) + ip16` in real mode, else `ip32`).
    pub(super) fn ip_of(&self, i: &Instruction) -> u32 {
        match &self.real {
            Some(r) => r.lin(i.ip16()),
            None => i.ip32(),
        }
    }

    /// Linear address of the instruction following `i`.
    pub(super) fn next_of(&self, i: &Instruction) -> u32 {
        match &self.real {
            Some(r) => r.lin(i.next_ip16()),
            None => i.next_ip32(),
        }
    }

    /// Linear target of a direct near branch `i`.
    pub(super) fn near_of(&self, i: &Instruction) -> u32 {
        match &self.real {
            Some(r) => {
                let off = if i.op0_kind() == OpKind::NearBranch32 {
                    i.near_branch32() as u16
                } else {
                    i.near_branch16()
                };
                r.lin(off)
            }
            None => i.near_branch32(),
        }
    }

    /// Linear code address at byte offset `off` inside instruction `i`.
    pub(super) fn real_code_at(&self, i: &Instruction, off: u8) -> u32 {
        match &self.real {
            Some(r) => r.lin(i.ip16().wrapping_add(off as u16)),
            None => i.ip32().wrapping_add(off as u32),
        }
    }

    /// `i`'s immediate is read from the code bytes (with_patched).
    fn imm_patched(&self, i: &Instruction) -> bool {
        self.patched
            .get(&self.ip_of(i))
            .is_some_and(|p| p.imm.1 != 0)
    }

    /// xchg with memory and mfence as Rust mode's TC_ATOMICS code (gen_locked, misc.rs).
    pub fn with_atomics(mut self, on: bool) -> Self {
        self.atomics = on;
        self
    }

    /// The counted build (TC_IR_COUNT): executed guest instructions by how they run.
    pub fn with_count(mut self, on: bool) -> Self {
        self.count = on;
        self
    }

    /// tc: mark each listed guest block at its entry (`ir::Op::Cov`), storing 1 (`tick == 0`) or
    /// saturating-incrementing and charging `tick` instructions to `tcir_cov_tick` (`tick > 0`).
    pub fn with_coverage(mut self, coverage: HashMap<u32, (u32, u32)>) -> Self {
        self.coverage = coverage;
        self
    }

    /// The loop heads that get a spin check (tc's func::spin_heads), true for every time round.
    pub fn with_spins(mut self, spins: HashMap<u32, bool>) -> Self {
        self.spins = spins;
        self
    }

    /// tc: a loop barrier (`ir::Op::Barrier`) heads each of these blocks (tc's
    /// func::barrier_heads: where Rust mode calls `runtime::loop_barrier()`).
    pub fn with_barriers(mut self, barriers: HashSet<u32>) -> Self {
        self.barriers = barriers;
        self
    }

    /// cpuid's results: Rust mode's for 32-bit code, `runtime::cpuid_leaves(sse)` (tc).
    pub fn with_cpuid(mut self, sse: bool) -> Self {
        self.cpuid = Some(sse);
        self
    }

    pub fn blocks(&self) -> usize {
        self.blocks.len()
    }

    /// The known targets of the function's jump-table `jmp`s, by the jump's address (tc).
    pub fn with_jumps(mut self, jumps: HashMap<u32, Vec<u32>>) -> Self {
        self.jumps = jumps
            .into_iter()
            .map(|(at, mut v)| {
                v.sort_unstable();
                v.dedup();
                (at, v)
            })
            .collect();
        self
    }

    /// Indirect jumps in `jumps` whose target list is not proven complete (tc): their fallback
    /// exit stays live (preserving flags, registers, and x87 for the dispatcher).
    pub fn with_incomplete_jumps(mut self, jumps: HashSet<u32>) -> Self {
        self.incomplete_jumps = jumps;
        self
    }

    /// Each block's address, instruction count and inline frame (0: the region's own level).
    pub fn block_list(&self) -> Vec<(u32, u32, u32)> {
        self.blocks
            .iter()
            .map(|b| {
                // A block's instructions are instrs[from..to]: `to` is never below `from`.
                debug_assert!(b.to >= b.from, "block {:#x} ends before it starts", b.pc);
                (b.pc, b.to.saturating_sub(b.from) as u32, b.frame)
            })
            .collect()
    }
}

fn is_jcc_or_jmp(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Jmp | Jo
            | Jno
            | Jb
            | Jae
            | Je
            | Jne
            | Jbe
            | Ja
            | Js
            | Jns
            | Jp
            | Jnp
            | Jl
            | Jge
            | Jle
            | Jg
            | Jecxz
    )
}

/// An indirect branch's operand the front end reads: a 32-bit register or flat dword memory.
fn ind_operand_ok(i: &Instruction) -> bool {
    match i.op0_kind() {
        OpKind::Register => i.op0_register().is_gpr32(),
        OpKind::Memory => mem_ok(i) && i.memory_size().size() == 4,
        _ => false,
    }
}

fn mem_ok(i: &Instruction) -> bool {
    // Flat: ds/ss (bases 0 in Win32 code), or fs (the TEB: `ea` adds S_FS), 32-bit addressing.
    if !matches!(
        i.memory_segment(),
        Register::DS | Register::SS | Register::FS
    ) || i.segment_prefix() != Register::None
        && !matches!(
            i.segment_prefix(),
            Register::DS | Register::SS | Register::FS
        )
    {
        return false;
    }
    let ok = |r: Register| r == Register::None || r.is_gpr32();
    ok(i.memory_base()) && ok(i.memory_index())
}

/// One guest block from `pc`: straight-line code up to and including its control-flow
/// instruction, or stopping before an instruction no block may hold.
fn decode(
    pc: u32,
    read: &dyn Fn(u32) -> [u8; 15],
    plain: &dyn Fn(u32) -> bool,
    out: &mut Vec<Instruction>,
) -> End {
    let mut at = pc;
    for _ in 0..MAX_INSTRS_PER_BLOCK {
        if at != pc && !plain(at) {
            return End::Stop(at);
        }
        let bytes = read(at);
        let mut d =
            iced_x86::Decoder::with_ip(32, &bytes, at as u64, iced_x86::DecoderOptions::NONE);
        let i = d.decode();
        if i.is_invalid() {
            return End::Stop(at);
        }
        let end = match i.flow_control() {
            FlowControl::Next => None,
            FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch
                if i.op0_kind() == OpKind::NearBranch32 && is_jcc_or_jmp(i.mnemonic()) =>
            {
                Some(if i.mnemonic() == Mnemonic::Jmp {
                    End::Jmp
                } else {
                    End::Jcc
                })
            }
            FlowControl::Call if i.op0_kind() == OpKind::NearBranch32 => Some(End::Call),
            FlowControl::IndirectCall if ind_operand_ok(&i) => Some(End::CallInd),
            FlowControl::IndirectBranch if ind_operand_ok(&i) && i.mnemonic() == Mnemonic::Jmp => {
                Some(End::JmpInd)
            }
            FlowControl::Return if matches!(i.code(), Code::Retnd | Code::Retnd_imm16) => {
                Some(End::Ret)
            }
            _ => return End::Stop(at),
        };
        at = i.next_ip32();
        out.push(i);
        if let Some(e) = end {
            return e;
        }
    }
    End::Stop(at)
}

/// Form the region headed at `pc`. `plain(a)`: the interpreter would run guest code at `a`
/// itself (no translation starts there). None if no block can start at `pc`.
pub fn form(
    pc: u32,
    read: &dyn Fn(u32) -> [u8; 15],
    plain: &dyn Fn(u32) -> bool,
) -> Option<Formed> {
    let mut f = Formed {
        pc,
        instrs: Vec::new(),
        blocks: Vec::new(),
        index: HashMap::new(),
        frames: vec![Vec::new()],
        ranges: Vec::new(),
        tc: false,
        inner: HashSet::new(),
        jumps: HashMap::new(),
        incomplete_jumps: HashSet::new(),
        spins: HashMap::new(),
        barriers: HashSet::new(),
        cpuid: None,
        atomics: false,
        siblings: None,
        chunk_jumps: None,
        count: false,
        coverage: HashMap::new(),
        patched: HashMap::new(),
        checks: HashMap::new(),
        versions: HashMap::new(),
        dos: None,
        real: None,
        call_reads: None,
        returns_flags: true,
        af_reads: None,
        returns_af: false,
        tail_jumps: HashSet::new(),
        callee_pops: HashMap::new(),
        stepped: HashSet::new(),
    };
    let mut child: HashMap<(u32, u32), u32> = HashMap::new();
    let mut work = std::collections::VecDeque::new();
    work.push_back((pc, 0u32));
    f.index.insert((pc, 0), 0);
    while let Some((at, frame)) = work.pop_front() {
        let from = f.instrs.len();
        let end = decode(at, read, plain, &mut f.instrs);
        let to = f.instrs.len();
        if to == from {
            // Nothing at all. At the head there is no region. Elsewhere the block is kept: it
            // exits to its pc (a block that stops at its first instruction, such as MSVC's
            // `je +1; int3`, issue 2208), and it has no code range.
            if at == pc && frame == 0 {
                return None;
            }
        }
        f.blocks.push(SBlock {
            pc: at,
            frame,
            from,
            to,
            end,
        });
        let Some(last) = f
            .instrs
            .get(to.wrapping_sub(1))
            .filter(|_| to > from)
            .copied()
        else {
            continue;
        };
        let mut succ: Vec<(u32, u32)> = Vec::new();
        match end {
            End::Jcc => {
                succ.push((last.near_branch32(), frame));
                succ.push((last.next_ip32(), frame));
            }
            End::Jmp => succ.push((last.near_branch32(), frame)),
            End::Call => {
                let depth = f.frames.get(frame as usize).map_or(usize::MAX, |v| v.len());
                if depth < MAX_DEPTH {
                    let next = last.next_ip32();
                    let id = *child.entry((frame, next)).or_insert_with(|| {
                        let mut v = f.frames.get(frame as usize).cloned().unwrap_or_default();
                        v.push(next);
                        f.frames.push(v);
                        (f.frames.len() - 1) as u32
                    });
                    succ.push((last.near_branch32(), id));
                }
            }
            End::Ret | End::JmpInd if frame != 0 => {
                // The continuation, in the caller's frame (a tail jump out of an inline call
                // continues there when the host runs its builtin in place: Op::Ext).
                if let Some(v) = f.frames.get(frame as usize)
                    && let Some((&n, outer)) = v.split_last()
                    && let Some(p) = f.frames.iter().position(|x| x == outer)
                {
                    succ.push((n, p as u32));
                }
            }
            _ => {}
        }
        for k in succ {
            if f.index.contains_key(&k)
                || f.index.len() >= MAX_BLOCKS
                || f.instrs.len() >= MAX_INSTRS
                || !plain(k.0)
            {
                continue;
            }
            f.index.insert(k, f.index.len());
            work.push_back(k);
        }
    }
    // Blocks were numbered as they were queued, and are formed in the same order.
    debug_assert!(
        f.blocks
            .iter()
            .enumerate()
            .all(|(i, b)| f.index.get(&(b.pc, b.frame)) == Some(&i))
    );
    // The code ranges (merged where blocks touch). A block that decoded to nothing (it stops at
    // its first instruction) has none: its from..to is empty, and instrs[from] and instrs[to - 1]
    // are other blocks' (issue 2208).
    let r: Vec<(u32, u32)> = f
        .blocks
        .iter()
        .filter(|b| b.to > b.from)
        .filter_map(|b| {
            let first = f.instrs.get(b.from)?;
            let last = f.instrs.get(b.to.checked_sub(1)?)?;
            Some((first.ip32(), last.next_ip32()))
        })
        .collect();
    f.ranges = code_ranges(r)?;
    Some(f)
}

/// The most code a region's ranges can cover: its instructions at 15 bytes each. MAX_INSTRS only
/// stops new blocks being queued, and every block already queued is still formed, so a region
/// holds up to MAX_BLOCKS blocks of MAX_INSTRS_PER_BLOCK instructions.
pub const MAX_CODE_BYTES: u32 = (MAX_BLOCKS * MAX_INSTRS_PER_BLOCK * 15) as u32;

/// The code ranges (address, length) of blocks' code spans (start, end), merged where they
/// touch. None (the head is interpreted) if a span runs backwards, which is a front-end bug like
/// 2208's or code that wraps past 4 GiB, or if the ranges cover more than MAX_CODE_BYTES:
/// `form_region` snapshots every byte of them.
pub fn code_ranges(mut spans: Vec<(u32, u32)>) -> Option<Vec<(u32, u32)>> {
    spans.sort_unstable();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for (a, e) in spans {
        let Some(len) = e.checked_sub(a) else {
            eprintln!("jit: code span {a:#x}..{e:#x} runs backwards; not formed");
            return None;
        };
        match ranges.last_mut() {
            Some((s, n)) if a <= *s + *n => *n = (*s + *n).max(e) - *s,
            _ => ranges.push((a, len)),
        }
    }
    let total: u64 = ranges.iter().map(|&(_, n)| u64::from(n)).sum();
    if total > u64::from(MAX_CODE_BYTES) {
        eprintln!(
            "jit: code ranges at {:#x} cover {total} bytes (more than {MAX_CODE_BYTES}); not formed",
            ranges[0].0
        );
        return None;
    }
    Some(ranges)
}

// ---- Flag liveness.

/// Whether `i` reads AF (`aaa`, `aas`, `daa`, `das`, `lahf`, `pushf`, `pushfd`; D2).
fn reads_af(i: &Instruction) -> bool {
    matches!(
        i.mnemonic(),
        Mnemonic::Aaa
            | Mnemonic::Aas
            | Mnemonic::Daa
            | Mnemonic::Das
            | Mnemonic::Lahf
            | Mnemonic::Pushf
            | Mnemonic::Pushfd
    )
}

/// Whether `i` unconditionally overwrites AF (matching `tc::codegen::flaglive::kills_af`).
/// When `div_kills` is false (`f.call_reads.is_none()`), `div`/`idiv` do not kill AF because a
/// divide-error handler observes the incoming flags (matching `flag_use`).
fn kills_af(i: &Instruction, imm_patched: bool, div_kills: bool) -> bool {
    use Mnemonic::*;
    if i.has_rep_prefix() || i.has_repne_prefix() {
        return false;
    }
    match i.mnemonic() {
        Shl | Sal | Shr | Sar | Shld | Shrd => {
            !imm_patched
                && i.op_count() >= 2
                && i.op_kind(i.op_count() - 1) == OpKind::Immediate8
                && (i.immediate8() & 31) != 0
        }
        Div | Idiv => div_kills,
        Add | Adc | Sub | Sbb | Inc | Dec | Neg | Cmp | Xadd | Cmpxchg | Cmpsb | Cmpsw | Cmpsd
        | Scasb | Scasw | Scasd | And | Or | Xor | Test | Mul | Imul | Sahf | Popf | Popfd
        | Iretd | Ucomiss | Ucomisd | Comiss | Comisd | Fcomi | Fcomip | Fucomi | Fucomip | Aaa
        | Aas | Daa | Das | Aam | Aad => true,
        _ => false,
    }
}

/// Per block: whether an AF reader (`reads_af`) is reachable from block entry before AF is
/// unconditionally overwritten (`kills_af`). Seeds from external exits only when `with_af_reads`
/// marks that callee/jump/return as reading AF (preserving D2's zero-overhead rule).
fn af_liveness(f: &Formed, tail_jumps: &ExitFlags) -> Vec<bool> {
    let n = f.blocks.len();
    let div_kills = f.call_reads.is_some();
    let mut reads = vec![false; n];
    let mut kills = vec![false; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        let is = f.instrs.get(b.from..b.to).unwrap_or(&[]);
        for i in is {
            if reads_af(i) {
                reads[bi] = true;
                break;
            }
            if kills_af(i, f.imm_patched(i), div_kills) {
                kills[bi] = true;
                break;
            }
        }
        if !reads[bi] && !kills[bi] {
            if f.af_out(bi, tail_jumps) {
                reads[bi] = true;
            } else if f.tc && matches!(b.end, End::Call | End::CallInd) {
                // In tc mode a non-AF-reading call reloads flags after returning; pre-call
                // arithmetic does not feed an AF reader (e.g. a CPUID `pushfd`) after the call.
                kills[bi] = true;
            }
        }
    }
    let succs: Vec<Vec<usize>> = (0..n)
        .map(|bi| {
            f.succ(bi, tail_jumps)
                .0
                .into_iter()
                .map(|(s, _)| s)
                .collect()
        })
        .collect();
    let mut live = reads.clone();
    loop {
        let mut changed = false;
        for bi in (0..n).rev() {
            let v = reads[bi] || (!kills[bi] && succs[bi].iter().any(|&s| live[s]));
            if v != live[bi] {
                live[bi] = v;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    live
}

/// Whether an AF reader is reachable after instruction `after_k` (0-based exclusive) of block `bi`.
fn af_live_after(
    f: &Formed,
    tail_jumps: &ExitFlags,
    af_in: &[bool],
    bi: usize,
    after_k: usize,
) -> bool {
    let b = &f.blocks[bi];
    let div_kills = f.call_reads.is_some();
    for i in f.instrs.get(b.from + after_k..b.to).unwrap_or(&[]) {
        if reads_af(i) {
            return true;
        }
        if kills_af(i, f.imm_patched(i), div_kills) {
            return false;
        }
    }
    if f.af_out(bi, tail_jumps) {
        return true;
    }
    if f.tc && matches!(b.end, End::Call | End::CallInd) {
        return false;
    }
    f.succ(bi, tail_jumps).0.iter().any(|&(s, _)| af_in[s])
}

/// Per block: the tracked flags live on entry.
fn liveness(f: &Formed, tail_jumps: &ExitFlags) -> Vec<u32> {
    let n = f.blocks.len();
    // use: read before written in the block; def: written in it.
    let mut used = vec![0u32; n];
    let mut def = vec![0u32; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        let is = f.instrs.get(b.from..b.to).unwrap_or(&[]);
        if let (Some(x), Some(y)) = (used.get_mut(bi), def.get_mut(bi)) {
            (*x, *y) = flag_use(f, is);
        }
    }
    let succs: Vec<(Vec<(usize, bool)>, u32)> = (0..n).map(|bi| f.succ(bi, tail_jumps)).collect();
    let mut live = vec![0u32; n];
    loop {
        let mut changed = false;
        for bi in (0..n).rev() {
            let out = live_out(f, &succs[bi], &live);
            let v = used[bi] | (out & !def[bi]);
            if v != live[bi] {
                live[bi] = v;
                changed = true;
            }
        }
        if !changed {
            return live;
        }
    }
}

/// The tracked flags live at the end of a block with these successors (`Formed::succ`).
fn live_out(f: &Formed, (ss, need): &(Vec<(usize, bool)>, u32), live: &[u32]) -> u32 {
    let mut out = *need;
    for &(s, polls) in ss {
        // Only JIT back edges can exit through a poll.
        out |= if polls && !f.tc { TRACKED } else { live[s] };
    }
    out
}

/// The tracked flags live before the `k`th instruction of block `bi`.
fn live_within(f: &Formed, tail_jumps: &ExitFlags, live: &[u32], bi: usize, k: usize) -> u32 {
    let b = &f.blocks[bi];
    let (u, d) = flag_use(f, f.instrs.get(b.from + k..b.to).unwrap_or(&[]));
    u | (live_out(f, &f.succ(bi, tail_jumps), live) & !d)
}

/// The tracked flags `is` reads before writing them, and those it writes.
fn flag_use(f: &Formed, is: &[Instruction]) -> (u32, u32) {
    let (mut u, mut d) = (0u32, 0u32);
    for i in is {
        // The guard before a rewritten instruction leaves with the flags as they are.
        if f.checks.contains_key(&f.ip_of(i)) {
            u |= TRACKED & !d;
        }
        if f.real.is_some()
            && let Some((reads, writes)) = real::flag_use(i)
        {
            u |= reads & !d;
            d |= writes;
            continue;
        }
        if f.dos.is_some()
            && let Some((reads, writes)) = dos::flag_use(i)
        {
            u |= reads & !d;
            d |= writes;
            continue;
        }
        u |= i.rflags_read() & TRACKED & !d;
        // A divide error leaves at the div (Op::Div) with the flags it came in with (the
        // exception's context has them). aam 0 too (Op::DivError; Intel SDM vol. 2A AAM:
        // #DE with an immediate of 0; issue 2882). With `call_reads` (tc, a Windows image)
        // the handler's context is no reader, as callflags.rs takes it (`fault_flags`):
        // natively it has the flags, and no compiler's handler looks at them.
        if (matches!(i.mnemonic(), Mnemonic::Div | Mnemonic::Idiv)
            || (i.mnemonic() == Mnemonic::Aam && (i.immediate8() == 0 || f.imm_patched(i))))
            && f.call_reads.is_none()
        {
            u |= TRACKED & !d;
        }
        // (A rep form defines nothing: it may run no iteration. flags_defined.)
        d |= flags_defined(i, f.imm_patched(i));
    }
    (u, d)
}

impl Formed {
    fn block_of(&self, pc: u32, frame: u32) -> Option<usize> {
        self.index.get(&(pc, frame)).copied()
    }

    /// Block `bi`'s successors in the region (and whether that edge is a back edge, which
    /// polls), and whether it may also leave the region.
    fn succ(&self, bi: usize, tail_jumps: &ExitFlags) -> (Vec<(usize, bool)>, u32) {
        let Some(b) = self.blocks.get(bi) else {
            return (Vec::new(), TRACKED);
        };
        let last = self
            .instrs
            .get(b.to.wrapping_sub(1))
            .filter(|_| b.to > b.from);
        let mut v = Vec::new();
        // The flags the ways out read: TRACKED where one leaves the region (`add(None)`), and
        // what `need` / `need_jump` says where a call, jump, table jump or return does.
        let (mut out, mut need) = (0, 0);
        let mut add = |s: Option<usize>, polls: bool| match s {
            Some(s) => v.push((s, polls)),
            None => out = TRACKED,
        };
        match (b.end, last) {
            (End::Jcc, Some(l)) => {
                let t = self.near_of(l);
                let ip = self.ip_of(l);
                for (pc, polls) in [(t, is_back(t, ip)), (self.next_of(l), false)] {
                    match self.block_of(pc, b.frame) {
                        Some(s) => v.push((s, polls)),
                        None if self.tc => need |= self.need_jump(pc, b.frame),
                        None => out = TRACKED,
                    }
                }
            }
            (End::Jmp, Some(l)) => {
                if self.real.is_some()
                    && matches!(l.op0_kind(), OpKind::FarBranch16 | OpKind::FarBranch32)
                {
                    need |= TRACKED;
                } else {
                    let t = self.near_of(l);
                    match self.block_of(t, b.frame) {
                        Some(s) => v.push((s, is_back(t, self.ip_of(l)))),
                        None if self.tc => need |= self.need_jump(t, b.frame),
                        None => out = TRACKED,
                    }
                }
            }
            (End::Call | End::CallInd, Some(l)) if self.tc => {
                need |= self.need(b.end, l, tail_jumps);
                if self.real.is_none()
                    && let Some(s) = self.block_of(self.next_of(l), b.frame)
                {
                    v.push((s, false));
                }
            }
            // Not to itself: an empty block stopped before its own pc (a trap) leaves.
            (End::Stop(pc), _)
                if self.tc && self.block_of(pc, b.frame).is_some_and(|s| s != bi) =>
            {
                add(self.block_of(pc, b.frame), false);
            }
            (End::Stop(pc), Some(_)) if self.tc => {
                need |= self.need_jump(pc, b.frame);
            }
            (End::Call, Some(l)) => add(self.callee(b.frame, l), false),
            (End::Rep, Some(l)) => {
                let (ip, next) = (self.ip_of(l), self.next_of(l));
                add(self.block_of(ip, b.frame), true);
                match self.block_of(next, b.frame) {
                    Some(s) => v.push((s, false)),
                    None if self.tc => need |= self.need_jump(next, b.frame),
                    None => out = TRACKED,
                }
            }
            (End::RepBulk(lp), Some(l)) => {
                add(Some(lp), false);
                let next = self.next_of(l);
                match self.block_of(next, b.frame) {
                    Some(s) => v.push((s, false)),
                    None if self.tc => need |= self.need_jump(next, b.frame),
                    None => out = TRACKED,
                }
            }
            (End::RepLoop, Some(l)) => {
                add(Some(bi), true);
                let next = self.next_of(l);
                match self.block_of(next, b.frame) {
                    Some(s) => v.push((s, false)),
                    None if self.tc => need |= self.need_jump(next, b.frame),
                    None => out = TRACKED,
                }
            }
            (End::JmpInd, Some(l)) if self.real.is_some() && l.mnemonic() == Mnemonic::Into => {
                need |= TRACKED;
                let next = self.next_of(l);
                if let Some(s) = self.block_of(next, 0) {
                    v.push((s, false));
                }
            }
            (End::JmpInd, Some(l)) if b.frame == 0 && self.jumps.contains_key(&self.ip_of(l)) => {
                let ip = self.ip_of(l);
                need |= self.need(b.end, l, tail_jumps);
                for &t in &self.jumps[&ip] {
                    if let Some(s) = self.block_of(t, 0) {
                        v.push((s, is_back(t, ip)));
                    }
                }
            }
            (End::JmpInd, Some(l)) if b.frame == 0 => {
                need |= self.need(b.end, l, tail_jumps);
            }
            (End::Ret, Some(l)) | (End::JmpInd, Some(l)) if b.end == End::Ret || b.frame != 0 => {
                // A mismatched return address (or a declined Op::Ext) leaves; out of the
                // function itself, a return reads what its callers do (`need`).
                if b.frame == 0 {
                    need |= self.need(b.end, l, tail_jumps);
                } else {
                    add(None, false);
                }
                if let Some(s) = self.continuation(b.frame) {
                    add(Some(s), false);
                }
            }
            _ => add(None, false),
        }
        (v, out | need)
    }

    /// The callee's block of a direct call at frame `frame`, if the region runs it inline.
    fn callee(&self, frame: u32, call: &Instruction) -> Option<usize> {
        let next = call.next_ip32();
        let id = self.frames.iter().position(|v| {
            v.split_last().is_some_and(|(&n, outer)| {
                n == next
                    && self
                        .frames
                        .get(frame as usize)
                        .is_some_and(|f| f[..] == outer[..])
            })
        })?;
        self.block_of(call.near_branch32(), id as u32)
    }

    /// The caller's continuation block for a `ret` in frame `frame` (> 0).
    fn continuation(&self, frame: u32) -> Option<usize> {
        let v = self.frames.get(frame as usize)?;
        let (&n, outer) = v.split_last()?;
        let p = self.frames.iter().position(|x| x == outer)?;
        self.block_of(n, p as u32)
    }
}

/// The tracked flags `i` surely writes, as the interpreter runs it: iced's modified set less
/// the flags the SDM leaves undefined (the interpreter keeps some of those: imul's SF ZF PF),
/// nothing for a shift or rotate whose count may be 0 (no flag changes then), and nothing for
/// a rep/repe/repne-prefixed instruction (a repe cmps or repne scas with ecx 0 writes none).
fn flags_defined(i: &Instruction, count_patched: bool) -> u32 {
    use Mnemonic::*;
    if i.has_rep_prefix() || i.has_repne_prefix() {
        return 0;
    }
    let shift = matches!(
        i.mnemonic(),
        Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr | Shld | Shrd
    );
    let last = i.op_count().saturating_sub(1);
    if shift && (count_patched || i.op_kind(last) != OpKind::Immediate8 || i.immediate8() & 31 == 0)
    {
        return 0;
    }
    i.rflags_modified() & !i.rflags_undefined() & TRACKED
}

// ---- Lowering.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fk {
    Add,
    Sub,
    Logic,
    /// add/sub with the carry in (`Pending::c`, 0 or 1).
    Adc,
    Sbb,
    /// Shifts by `Pending::n` (1 to the width less 1).
    Shl,
    Shr,
    Sar,
}

/// A flag computation not yet done: the op, its operand size, operands and (masked) result.
#[derive(Clone, Copy)]
struct Pending {
    kind: Fk,
    size: u8,
    a: V,
    b: V,
    r: V,
    /// inc/dec: CF keeps its old value.
    keep_cf: bool,
    /// adc/sbb: the carry in (0 or 1).
    c: V,
    /// Shifts: the count.
    n: u32,
}

/// An address as an affine form: a root value plus a constant (alias analysis for forwarding).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Aff {
    root: V,
    off: u32,
}

const CF: u32 = 1;
const PF: u32 = 1 << 2;
const AF: u32 = 1 << 4;
const ZF: u32 = 1 << 6;
const SF: u32 = 1 << 7;
const OF: u32 = 1 << 11;
/// The direction flag (runtime Flags::DF): cld/std only, never a tracked flag.
const DF: u32 = 1 << 10;

/// iced's 32-bit register (EAX..EDI) -> its block parameter.
fn gpr_param(r32: Register) -> u32 {
    match r32 {
        Register::EAX => 0,
        Register::ECX => 1,
        Register::EDX => 2,
        Register::EBX => 3,
        Register::ESI => 4,
        Register::EDI => 5,
        Register::ESP => 6,
        _ => 7,
    }
}

struct Fe<'a> {
    ops: Vec<Op>,
    regs: [Option<V>; 8],
    flags: Option<V>,
    /// (packed arithmetic result, word before this chain of arithmetic).
    /// Both words agree on every untracked bit. A non-arithmetic update
    /// changes the SSA index and automatically invalidates this shortcut.
    flag_base: Option<(V, V)>,
    pending: Option<Pending>,
    /// Whether an AF reader (`reads_af`) is reachable from `pending` before AF is overwritten.
    pending_af: bool,
    /// `pending` is already folded into `flags`. Set only by `cur_flags`, cleared by every new
    /// pending computation (`set_pending`). It was the folded computation's result value, which
    /// two computations can share (issue 2185: `cmp x, 0` folds `x - 0` to `x`, the result of
    /// the add before it, so the add's flags stood for the cmp's).
    applied: bool,
    /// After a fallback the state struct holds the state (else the block parameters do).
    from_state: bool,
    aff: HashMap<V, Aff>,
    /// Stores still valid for forwarding: address, size, value stored.
    mem: Vec<(Aff, u8, V)>,
    /// The current instruction's stores (address, size), for the code check (`smc_exit`).
    stores: Vec<(V, u8)>,
    /// Vector register lanes (register * 4 + lane; xmm0-7, then mm0-7 as 8-15, `ir::xmm_off`)
    /// known in this block: their value in the state struct.
    xmm: [Option<V>; 64],
    /// The vector registers the lowered code used (bit r: register r, as `xmm`).
    xmm_used: u32,
    /// Compile-time MMX-mode tracking within a block so cold `fnsave`/`fnstenv`/`fxsave`
    /// images match the interpreter's x87/MMX tag and exponent transitions (E7.1) without
    /// emitting any IR on hot MMX instructions.
    mmx_mode: bool,
    mmx_dirty: u8,
    /// The region's x87 mode (ir::X87Mode): not Generic, the block checks it (`mode_guard`).
    mode: X87Mode,
    /// The control word may have changed since the block's start or its last check (a fldcw, a
    /// fallback): checked before the next op that rounds by it or the block's last instruction.
    dirty: bool,
    unnoted: u8,
    /// The control word the current instruction's fldcw loaded, for `note_exit`.
    fcw: Option<V>,
    f: &'a Formed,
    /// `Formed::patched`, or a site version's own.
    patched: &'a HashMap<u32, Patched>,
    live: &'a [u32],
    af_in: &'a [bool],
    tail_jumps: &'a ExitFlags,
    bi: usize,
    frame: u32,
    /// The instructions of the block run before the one being lowered (an exit's `count`).
    n: u32,
    /// When `End::Rep` is split into an inner block so `Op::Cov` runs once on block entry rather
    /// than on every string element, this is the inner block's index for the per-element back-edge.
    rep_self: Option<usize>,
}

impl<'a> Fe<'a> {
    /// At the start of guest block `bi` or of an IR block within it: the state is its
    /// parameters.
    fn new(
        f: &'a Formed,
        live: &'a [u32],
        af_in: &'a [bool],
        tail_jumps: &'a ExitFlags,
        bi: usize,
        mode: X87Mode,
        unnoted: u8,
    ) -> Self {
        Fe {
            ops: Vec::new(),
            regs: [None; 8],
            flags: None,
            flag_base: None,
            pending: None,
            pending_af: false,
            applied: false,
            from_state: false,
            aff: HashMap::new(),
            mem: Vec::new(),
            stores: Vec::new(),
            xmm: [None; 64],
            xmm_used: 0,
            mmx_mode: false,
            mmx_dirty: 0,
            mode,
            dirty: false,
            unnoted,
            fcw: None,
            f,
            patched: &f.patched,
            live,
            af_in,
            tail_jumps,
            bi,
            frame: f.blocks[bi].frame,
            n: 0,
            rep_self: None,
        }
    }

    fn af_live_after(&self) -> bool {
        af_live_after(
            self.f,
            self.tail_jumps,
            self.af_in,
            self.bi,
            self.n as usize + 1,
        )
    }

    /// `i`'s immediate is read from the code bytes (`Formed::with_patched`).
    fn imm_patched(&self, i: &Instruction) -> bool {
        self.patched
            .get(&self.f.ip_of(i))
            .is_some_and(|p| p.imm.1 != 0)
    }

    fn emit(&mut self, op: Op) -> V {
        self.ops.push(op);
        (self.ops.len() - 1) as V
    }
    fn c(&mut self, v: u32) -> V {
        self.emit(Op::Const(v))
    }
    fn const_of(&self, v: V) -> Option<u32> {
        match self.ops.get(v as usize) {
            Some(Op::Const(c)) => Some(*c),
            _ => None,
        }
    }
    fn aff(&self, v: V) -> Aff {
        self.aff.get(&v).copied().unwrap_or(Aff { root: v, off: 0 })
    }
    fn bin(&mut self, op: Bin, a: V, b: V) -> V {
        // Fold constants and keep affine forms (addresses, esp).
        match (op, self.const_of(a), self.const_of(b)) {
            (Bin::Add, Some(x), Some(y)) => return self.c(x.wrapping_add(y)),
            (Bin::Add, _, Some(0)) | (Bin::Sub, _, Some(0)) => return a,
            _ => {}
        }
        let r = self.emit(Op::Bin(op, a, b));
        let k = match (op, self.const_of(b)) {
            (Bin::Add, Some(y)) => Some(y),
            (Bin::Sub, Some(y)) => Some(y.wrapping_neg()),
            _ => None,
        };
        if let Some(k) = k {
            let f = self.aff(a);
            self.aff.insert(
                r,
                Aff {
                    root: f.root,
                    off: f.off.wrapping_add(k),
                },
            );
        }
        r
    }
    fn binc(&mut self, op: Bin, a: V, k: u32) -> V {
        let k = self.c(k);
        self.bin(op, a, k)
    }
    /// The high half of the double (lo, hi) with a signalling NaN made quiet: the quiet bit (bit
    /// 51, the half's bit 19) set when the exponent is all ones and the fraction isn't 0. The x87
    /// loads and stores a double's signalling NaN so (Intel SDM vol. 1 4.8.3.4, invalid-operation
    /// masked; deusex-web issue 2190); every other value passes as it is.
    fn quiet_hi(&mut self, lo: V, hi: V) -> V {
        let e = self.binc(Bin::And, hi, 0x7ff0_0000);
        let e = self.binc(Bin::Eq, e, 0x7ff0_0000);
        let f = self.binc(Bin::And, hi, 0x000f_ffff);
        let f = self.bin(Bin::Or, f, lo);
        let f = self.binc(Bin::Ne, f, 0);
        let nan = self.bin(Bin::And, e, f);
        let q = self.binc(Bin::Shl, nan, 19);
        self.bin(Bin::Or, hi, q)
    }
    /// `v` at an operand size (8 and 16 bits masked).
    fn mask(&mut self, v: V, size: u8) -> V {
        if size == 4 {
            v
        } else {
            self.binc(Bin::And, v, mask_of(size))
        }
    }
    /// The low `size` bytes of `v`, sign-extended to 32 bits.
    fn sext(&mut self, v: V, size: u8) -> V {
        if size == 4 {
            return v;
        }
        let sh = 32 - size as u32 * 8;
        let l = self.binc(Bin::Shl, v, sh);
        self.binc(Bin::ShrS, l, sh)
    }

    fn param(&mut self, k: u32) -> V {
        if self.from_state {
            self.emit(Op::LoadState(param_off(k)))
        } else {
            self.emit(Op::Param(k))
        }
    }
    fn reg32(&mut self, r32: Register) -> V {
        let k = gpr_param(r32);
        if let Some(Some(v)) = self.regs.get(k as usize) {
            return *v;
        }
        let v = self.param(k);
        self.set_reg32(r32, v);
        v
    }
    fn set_reg32(&mut self, r32: Register, v: V) {
        if let Some(s) = self.regs.get_mut(gpr_param(r32) as usize) {
            *s = Some(v);
        }
    }

    /// The flags word without the pending computation.
    fn old_flags(&mut self) -> V {
        if let Some(f) = self.flags {
            return f;
        }
        let f = self.param(P_FLAGS);
        self.flags = Some(f);
        f
    }

    /// The flags word with the pending computation done (CF PF AF ZF SF OF).
    /// The pending record stays, for fused conditions.
    fn cur_flags(&mut self) -> V {
        let Some(p) = self.pending else {
            return self.old_flags();
        };
        if self.applied {
            return self.old_flags();
        }
        let sb = 1u32 << (p.size * 8 - 1);
        let zero = self.c(0);
        let zf = self.bin(Bin::Eq, p.r, zero);
        let sbv = self.c(sb);
        let s = self.bin(Bin::And, p.r, sbv);
        let sf = self.bin(Bin::Ne, s, zero);
        let lo = self.binc(Bin::And, p.r, 0xff);
        let pc = self.emit(Op::Popcnt(lo));
        let podd = self.binc(Bin::And, pc, 1);
        let pf = self.emit(Op::Eqz(podd));
        let bits = p.size as u32 * 8;
        // runtime ops/math.rs addc, sbb_impl; ops/shift.rs shl, shr, sar.
        let (cf, of) = match p.kind {
            Fk::Logic => (None, None),
            Fk::Shl => {
                // CF: the last bit out; OF: the operand's top two bits differ.
                let s = self.binc(Bin::ShrU, p.a, bits.wrapping_sub(p.n));
                let cf = self.binc(Bin::And, s, 1);
                let t1 = self.binc(Bin::ShrU, p.a, bits.wrapping_sub(1));
                let t2 = self.binc(Bin::ShrU, p.a, bits.wrapping_sub(2));
                let x = self.bin(Bin::Xor, t1, t2);
                (Some(cf), Some(self.binc(Bin::And, x, 1)))
            }
            Fk::Shr | Fk::Sar => {
                let s = self.binc(Bin::ShrU, p.a, p.n.wrapping_sub(1));
                let cf = self.binc(Bin::And, s, 1);
                // shr: OF is the operand's top bit; sar: 0.
                let of = (p.kind == Fk::Shr).then(|| {
                    let t = self.binc(Bin::ShrU, p.a, bits.wrapping_sub(1));
                    self.binc(Bin::And, t, 1)
                });
                (Some(cf), of)
            }
            Fk::Add | Fk::Adc => {
                let lt = self.bin(Bin::LtU, p.r, p.a);
                let cf = if p.kind == Fk::Adc {
                    let eq = self.bin(Bin::Eq, p.r, p.a);
                    let ec = self.bin(Bin::And, eq, p.c);
                    self.bin(Bin::Or, lt, ec)
                } else {
                    lt
                };
                let nb = self.binc(Bin::Xor, p.b, u32::MAX);
                let x1 = self.bin(Bin::Xor, p.a, nb);
                let x2 = self.bin(Bin::Xor, p.a, p.r);
                let x = self.bin(Bin::And, x1, x2);
                let o = self.bin(Bin::And, x, sbv);
                (Some(cf), Some(self.bin(Bin::Ne, o, zero)))
            }
            Fk::Sub | Fk::Sbb => {
                // Both operands are zero extended from the instruction width.
                // a < b + carry (without wrapping) iff a < b or a == b and
                // carry. In particular SBB r,r propagates CF unchanged.
                let cf = if p.kind == Fk::Sub {
                    self.bin(Bin::LtU, p.a, p.b)
                } else if self.const_of(p.b) == Some(0) {
                    // CF is already 0 or 1. A direct borrow comparison lets
                    // LLVM keep the host carry across a chain of SBBs.
                    self.bin(Bin::LtU, p.a, p.c)
                } else {
                    let lt = self.bin(Bin::LtU, p.a, p.b);
                    let eq = self.bin(Bin::Eq, p.a, p.b);
                    let tie = self.bin(Bin::And, eq, p.c);
                    self.bin(Bin::Or, lt, tie)
                };
                let x1 = self.bin(Bin::Xor, p.a, p.b);
                let x2 = self.bin(Bin::Xor, p.a, p.r);
                let x = self.bin(Bin::And, x1, x2);
                let o = self.bin(Bin::And, x, sbv);
                (Some(cf), Some(self.bin(Bin::Ne, o, zero)))
            }
        };
        let mut bits = zf;
        bits = self.binc(Bin::Shl, bits, 6);
        let s7 = self.binc(Bin::Shl, sf, 7);
        bits = self.bin(Bin::Or, bits, s7);
        let p2 = self.binc(Bin::Shl, pf, 2);
        bits = self.bin(Bin::Or, bits, p2);
        if let Some(of) = of {
            let o = self.binc(Bin::Shl, of, 11);
            bits = self.bin(Bin::Or, bits, o);
        }
        let mut mask = PF | ZF | SF | OF;
        if self.pending_af {
            if matches!(p.kind, Fk::Add | Fk::Adc | Fk::Sub | Fk::Sbb) {
                let x = self.bin(Bin::Xor, p.a, p.b);
                let x = self.bin(Bin::Xor, x, p.r);
                let af = self.binc(Bin::And, x, AF);
                bits = self.bin(Bin::Or, bits, af);
                mask |= AF;
            } else if p.kind == Fk::Logic {
                mask |= AF;
            }
        }
        if !p.keep_cf {
            mask |= CF;
            if let Some(cf) = cf {
                bits = self.bin(Bin::Or, bits, cf);
            }
        }
        let old = self.old_flags();
        let kept = self.binc(Bin::And, old, !mask);
        let f = self.bin(Bin::Or, kept, bits);
        self.flag_base = Some((f, self.untracked_source(old)));
        self.flags = Some(f);
        self.applied = true;
        f
    }

    fn untracked_source(&self, word: V) -> V {
        match self.flag_base {
            Some((result, base)) if word == result => base,
            _ => word,
        }
    }

    /// A new flag computation, not yet in `flags`.
    fn set_pending(&mut self, p: Pending) {
        self.pending = Some(p);
        self.pending_af = self.af_live_after();
        self.applied = false;
    }

    /// The state as block arguments. Only internal edges may discard tracked flags; when
    /// `af_live` is true (e.g. `clc; daa` where `live == 0` for `TRACKED`), materialize pending
    /// flags so AF is preserved even while the five tracked flags are masked away.
    fn state(&mut self, live: u32, af_live: bool) -> [V; NP] {
        let mut s = [0; NP];
        for (k, r) in [
            Register::EAX,
            Register::ECX,
            Register::EDX,
            Register::EBX,
            Register::ESI,
            Register::EDI,
            Register::ESP,
            Register::EBP,
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(x) = s.get_mut(k) {
                *x = self.reg32(r);
            }
        }
        let flags = if live == 0 && !af_live {
            self.old_flags()
        } else {
            self.cur_flags()
        };
        s[P_FLAGS as usize] = if self.f.tc && live == 0 {
            if af_live {
                // Keep AF and untracked bits while still dropping dead CF/PF/ZF/SF/OF.
                self.binc(Bin::And, flags, !(CF | PF | ZF | SF | OF))
            } else {
                // A masked PHI can still carry the previous trip's entire
                // arithmetic chain. Forward the original word when possible.
                let base = self.untracked_source(flags);
                // At a jump table whose unknown-target exit observes flags,
                // mask dead case edges so a later PHI cannot keep the incoming
                // comparison live on every dispatch.
                let jmp_ind_needs = self.f.blocks[self.bi].end == End::JmpInd
                    && self
                        .f
                        .instrs
                        .get(self.f.blocks[self.bi].to.wrapping_sub(1))
                        .is_none_or(|l| self.f.need(End::JmpInd, l, self.tail_jumps) != 0);
                if matches!(self.ops[base as usize], Op::Param(P_FLAGS)) && !jmp_ind_needs {
                    base
                } else {
                    self.binc(Bin::And, base, !(CF | PF | ZF | SF | OF))
                }
            }
        } else if self.f.tc && live != TRACKED {
            // Map iced's liveness bits to EFLAGS. Mask even a previous word
            // materialised by inc/dec so LLVM can drop e.g. parity when only
            // carry crosses an edge. DF, AF and all untracked bits pass through.
            let mut keep = !(CF | PF | ZF | SF | OF);
            for (bit, mask) in [
                (RflagsBits::CF, CF),
                (RflagsBits::PF, PF),
                (RflagsBits::ZF, ZF),
                (RflagsBits::SF, SF),
                (RflagsBits::OF, OF),
            ] {
                if live & bit != 0 {
                    keep |= mask;
                }
            }
            self.binc(Bin::And, flags, keep)
        } else {
            flags
        };
        s
    }

    fn exit(&mut self, kind: u32, at: u32, count: u32, pc: V, frame: u32, next: u32) -> Exit {
        self.exit_reading(TRACKED, false, kind, at, count, pc, frame, next)
    }

    /// `exit`, for a way out that reads only the flags `need` (`Formed::need`) and optionally AF.
    #[allow(clippy::too_many_arguments)]
    fn exit_reading(
        &mut self,
        need: u32,
        af_live: bool,
        kind: u32,
        at: u32,
        count: u32,
        pc: V,
        frame: u32,
        next: u32,
    ) -> Exit {
        let state = self.state(need, af_live);
        Exit {
            kind,
            at,
            count,
            pc,
            frame,
            next,
            flags: need,
            incomplete: false,
            state,
        }
    }

    /// Can a self-loop pass its original flags word on another iteration?
    /// Liveness accounts for x86 flag reads, but a store can also leave with
    /// EXIT_SMC. Only allow register moves, plain loads and address arithmetic
    /// before the first full overwrite. None can leave with the incoming flags.
    fn reuse_entry_flags(&self) -> bool {
        use Mnemonic::*;
        // Host steps can replace the whole word. Of the instructions we lower,
        // only CLD and STD change a bit outside the tracked five.
        if self.from_state {
            return false;
        }
        let b = &self.f.blocks[self.bi];
        let body = &self.f.instrs[b.from..b.to];
        if body.iter().any(|i| matches!(i.mnemonic(), Cld | Std)) {
            return false;
        }
        for i in body {
            if i.op0_kind() != OpKind::Register {
                return false;
            }
            if !matches!(i.mnemonic(), Mov | Movzx | Movsx | Lea) {
                return flags_defined(i, self.imm_patched(i)) == TRACKED
                    && i.rflags_read() & TRACKED == 0;
            }
        }
        false
    }

    /// The edge to block `to` of the region, for one that no pc names (`End::RepLoop`); it
    /// doesn't poll (tc's don't).
    fn edge(&mut self, to: usize, count: u32) -> Target {
        let live = self.live.get(to).copied().unwrap_or(TRACKED);
        let af_live = self.af_in.get(to).copied().unwrap_or(false);
        Target::Block(Edge {
            to: to as B,
            args: self.state(live, af_live),
            count,
            poll: None,
        })
    }

    /// The edge to guest `pc` in `frame` (a block of the region, or out with `kind`). A jump
    /// (`kind` EXIT_JUMP) back to `at` or before polls (see EXIT_POLL).
    fn target(&mut self, pc: u32, frame: u32, kind: u32, at: u32, count: u32) -> Target {
        match self.f.block_of(pc, frame) {
            Some(to) => {
                let poll = (kind == EXIT_JUMP && is_back(pc, at) && !self.f.tc).then(|| {
                    let t = self.c(pc);
                    Box::new(self.exit(EXIT_POLL, at, count, t, frame, 0))
                });
                let live = self.live.get(to).copied().unwrap_or(TRACKED);
                let af_live = self.af_in.get(to).copied().unwrap_or(false);
                let mut args = self.state(live, af_live);
                // The poll just cached the full flags in old_flags(). Keep
                // that snapshot for the poll, off the ordinary loop path.
                if live == 0
                    && !af_live
                    && to == self.bi
                    && poll.is_some()
                    && self.reuse_entry_flags()
                {
                    args[P_FLAGS as usize] = self.param(P_FLAGS);
                }
                Target::Block(Edge {
                    to: to as B,
                    args,
                    count,
                    poll,
                })
            }
            None => {
                let kind = match self.f.sibling(pc) {
                    Some(to) if matches!(kind, EXIT_JUMP | EXIT_NEXT) => to,
                    _ => kind,
                };
                let need = if self.f.tc && matches!(kind, EXIT_JUMP | EXIT_NEXT) {
                    self.f.need_jump(pc, frame)
                } else {
                    TRACKED
                };
                let af_live = self.f.tc && self.f.af_need_jump(pc, frame);
                let t = self.c(pc);
                Target::Out(self.exit_reading(need, af_live, kind, at, count, t, frame, 0))
            }
        }
    }

    /// Some three-way comparisons branch to a block containing just
    /// the opposite inclusive test. Only equality takes both branches.
    /// Keep the second block intact for other incoming edges and resumes.
    fn compare_chain(&self, i: &Instruction) -> Option<Instruction> {
        let p = self.pending?;
        if !self.f.tc || self.f.count || p.kind != Fk::Sub || p.keep_cf {
            return None;
        }
        let target = i.near_branch32();
        let b = &self.f.blocks[self.f.block_of(target, self.frame)?];
        if b.end != End::Jcc
            || self.f.spins.contains_key(&target)
            || self.f.barriers.contains(&target)
            || self.f.checks.contains_key(&target)
            || self.f.dos.as_ref().is_some_and(|d| d.is_due(target))
        {
            return None;
        }
        let [next] = self.f.instrs.get(b.from..b.to)? else {
            return None;
        };
        use Mnemonic::*;
        matches!(
            (i.mnemonic(), next.mnemonic()),
            (Jle, Jge) | (Jge, Jle) | (Jbe, Jae) | (Jae, Jbe)
        )
        .then_some(*next)
    }

    /// JE's taken edge and JNE's fallthrough prove equality. Zero from
    /// a subtraction of equal operands or a logical operation has even
    /// parity, no sign, no overflow and no borrow. DEC preserves carry.
    /// ADD, ADC, SBB and shifts need their original inputs even at zero.
    fn jcc_target(
        &mut self,
        i: &Instruction,
        frame: u32,
        n: u32,
        taken: bool,
        equal: bool,
    ) -> Target {
        let (pc, kind) = if taken {
            (i.near_branch32(), EXIT_JUMP)
        } else {
            (i.next_ip32(), EXIT_NEXT)
        };
        // If both arms of a forward JNE lead to calls, the taken edge
        // may already have materialized flags for a failed depth check.
        // Give the equal edge its own value so LLVM can sink the full
        // computation to the other arm. Leave loop branches alone.
        if self.f.tc
            && equal
            && (!self.applied
                || !taken
                    && !is_back(i.near_branch32(), i.ip32())
                    && [pc, i.near_branch32()].into_iter().all(|target| {
                        self.f
                            .block_of(target, frame)
                            .is_some_and(|b| b > self.bi && self.f.blocks[b].end == End::Call)
                    }))
            && let Some(p) = self.pending
            && matches!(p.kind, Fk::Sub | Fk::Logic)
            && !self.f.block_of(pc, frame).is_some_and(|b| {
                self.live.get(b) == Some(&0) && !self.af_in.get(b).copied().unwrap_or(false)
            })
        {
            let old = self.old_flags();
            let mask = PF
                | ZF
                | SF
                | OF
                | if self.pending_af { AF } else { 0 }
                | if p.keep_cf { 0 } else { CF };
            let kept = self.binc(Bin::And, old, !mask);
            self.flags = Some(self.binc(Bin::Or, kept, PF | ZF));
            self.pending = None;
            let edge = self.target(pc, frame, kind, i.ip32(), n);
            self.pending = Some(p);
            self.flags = Some(old);
            return edge;
        }
        let mut target = self.target(pc, frame, kind, i.ip32(), n);
        // A signed-positive logical result has SF = ZF = 0 (OF is
        // already clear). Leave parity and the untracked bits alone.
        // Do not apply this to CMP: overflow can make SF set on JG.
        // Target a forward arm joining at a jump. A direct RET or CALL
        // can defer the entire flag word to a cold path instead.
        if self.f.tc
            && matches!(
                (i.mnemonic(), taken),
                (Mnemonic::Jg, true) | (Mnemonic::Jle, false)
            )
            && self.pending.is_some_and(|p| p.kind == Fk::Logic)
            && let Target::Block(e) = &mut target
            && (e.to as usize) > self.bi
            && self.f.blocks[e.to as usize].end == End::Jmp
            && self.live.get(e.to as usize) == Some(&TRACKED)
        {
            let flags = &mut e.args[P_FLAGS as usize];
            *flags = self.binc(Bin::And, *flags, !(SF | ZF));
        }
        target
    }

    /// The guard before the instruction at `ip`, `n` instructions into the block
    /// (`Formed::checks`): out with EXIT_GUARD unless its code bytes are the compiled ones.
    fn guard(&mut self, ip: u32, n: u32, checks: &[ByteCheck]) {
        let Some(bad) = self.rewritten(checks) else {
            return;
        };
        let frame = self.frame;
        let t = self.c(ip);
        let x = self.exit(EXIT_GUARD, ip, n, t, frame, 0);
        self.emit(Op::BrIf(bad, Target::Out(x)));
    }

    /// The same check, on to IR block `to` (another version's) with the state as it is.
    fn or_else(&mut self, checks: &[ByteCheck], n: u32, to: usize) {
        if let Some(bad) = self.rewritten(checks) {
            let t = self.within(to, TRACKED, true, n);
            self.emit(Op::BrIf(bad, t));
        }
    }

    /// The edge to IR block `to` within this guest block, `n` instructions into it, where the
    /// flags `live` (and optionally AF) are live.
    fn within(&mut self, to: usize, live: u32, af_live: bool, n: u32) -> Target {
        let args = self.state(live, af_live);
        Target::Block(Edge {
            to: to as B,
            args,
            count: n,
            poll: None,
        })
    }

    /// Whether the code bytes differ from `checks`' (None: nothing to compare).
    fn rewritten(&mut self, checks: &[ByteCheck]) -> Option<V> {
        let mut bad = None;
        for c in checks {
            let at = self.c(c.addr);
            let v = self.load(c.size, false, at);
            let v = if c.mask == mask_of(c.size) {
                v
            } else {
                self.binc(Bin::And, v, c.mask)
            };
            let b = self.binc(Bin::Ne, v, c.val);
            bad = Some(match bad {
                Some(p) => self.bin(Bin::Or, p, b),
                None => b,
            });
        }
        bad
    }

    fn fallback(&mut self, k: u32, count: u32) {
        let state = self.state(TRACKED, false);
        self.emit(Op::Fallback {
            k,
            count,
            frame: self.frame,
            state,
        });
        self.reload();
    }

    /// The host may have changed the state struct: read everything from it again.
    fn reload(&mut self) {
        self.regs = [None; 8];
        self.flags = None;
        self.pending = None;
        self.applied = false;
        self.from_state = true;
        self.mem.clear();
        self.xmm = [None; 64];
    }

    /// irops: rep movs or rep stos, whole, in the runtime (Op::RepStr; `End::RepBulk`'s long
    /// counts): on from it with the esi, edi and ecx it leaves, what was known of memory
    /// forgotten, the flags as they were.
    fn rep_bulk(&mut self, i: &Instruction) {
        let movs = matches!(
            i.mnemonic(),
            Mnemonic::Movsb | Mnemonic::Movsw | Mnemonic::Movsd
        );
        let seg = match i.memory_segment() {
            Register::ES => 0,
            Register::CS => 1,
            Register::SS => 2,
            Register::FS => 4,
            Register::GS => 5,
            _ => 3,
        };
        let next = i.next_ip32();
        let need = self
            .f
            .block_of(next, self.frame)
            .and_then(|b| self.live.get(b).copied())
            .unwrap_or_else(|| {
                if self.f.tc {
                    self.f.need_jump(next, self.frame)
                } else {
                    TRACKED
                }
            });
        let af_live = self
            .f
            .block_of(next, self.frame)
            .and_then(|b| self.af_in.get(b).copied())
            .unwrap_or_else(|| self.f.tc && self.f.af_need_jump(next, self.frame));
        let state = self.state(need, af_live);
        self.emit(Op::RepStr {
            movs,
            size: string_size(i),
            seg,
            state,
        });
        for r in [Register::ESI, Register::EDI, Register::ECX] {
            if movs || r != Register::ESI {
                let v = self.emit(Op::LoadState(param_off(gpr_param(r))));
                self.set_reg32(r, v);
            }
        }
        self.mem.clear();
    }

    /// After tc's Op::DivError: where `bad`, the registers and flags are the runtime CPU's (the
    /// handler's, or the truncated quotient and remainder), as Rust mode reloads them; the
    /// memory and vector caches are dropped (a handler may have changed either; the vector
    /// locals came back from the runtime CPU). No cached address can match one made after
    /// this while constants aren't shared between uses (`c`), as every register is a new value;
    /// clearing `mem` doesn't rely on that.
    fn after_divide_error(&mut self, bad: V) {
        const GPRS: [Register; 8] = [
            Register::EAX,
            Register::ECX,
            Register::EDX,
            Register::EBX,
            Register::ESI,
            Register::EDI,
            Register::ESP,
            Register::EBP,
        ];
        for (k, r) in GPRS.into_iter().enumerate() {
            let cur = self.reg32(r);
            let rt = self.emit(Op::LoadState(param_off(k as u32)));
            let v = self.emit(Op::Select(bad, rt, cur));
            self.set_reg32(r, v);
        }
        let after = if std::ptr::eq(self.patched, &self.f.patched) {
            live_within(
                self.f,
                self.tail_jumps,
                self.live,
                self.bi,
                self.n as usize + 1,
            )
        } else {
            TRACKED
        };
        let af_after = if std::ptr::eq(self.patched, &self.f.patched) {
            self.af_live_after()
        } else {
            false
        };
        let f = if after == 0 && !af_after {
            self.old_flags()
        } else {
            self.cur_flags()
        };
        let rt = self.emit(Op::LoadState(param_off(P_FLAGS)));
        let v = self.emit(Op::Select(bad, rt, f));
        self.flags = Some(v);
        self.pending = None;
        self.applied = false;
        self.mem.clear();
        self.xmm = [None; 64];
    }

    /// An indirect branch's target: its register or dword memory operand.
    fn ind_target(&mut self, i: &Instruction) -> V {
        if i.code() == Code::Call_m1632 {
            return self.far_call(i); // flat DOS only (dos::end_of)
        }
        match i.op0_kind() {
            OpKind::Register => self.reg32(i.op0_register()),
            _ => {
                let a = self.ea(i);
                self.load(4, false, a)
            }
        }
    }

    /// The block's control-flow instruction (its last), `n` instructions into the block.
    fn terminate(&mut self, end: End, last: Option<&Instruction>, n: u32) {
        if self.f.real.is_some() {
            self.terminate_real(end, last, n);
            return;
        }
        let frame = self.frame;
        if let End::Gap(pc, next) = end {
            let t = self.c(pc);
            let x = self.exit(EXIT_TRAP, pc, n, t, frame, next);
            self.emit(Op::Br(Target::Out(x)));
            return;
        }
        let Some(i) = last.filter(|_| !matches!(end, End::Stop(_))) else {
            // Stopped before `pc`: the interpreter carries on there. An empty block (stopped
            // before its first instruction, never the head) exits to its own pc.
            let (pc, at) = match (end, last) {
                (End::Stop(pc), Some(l)) => (pc, l.ip32()),
                (End::Stop(pc), None) => (pc, pc),
                _ => (0, 0),
            };
            // tc: a fall-through into the function's next block.
            if self.f.tc && self.f.block_of(pc, frame).is_some_and(|b| b != self.bi) {
                let t = self.target(pc, frame, EXIT_NEXT, at, n);
                self.emit(Op::Br(t));
                return;
            }
            // No block of the region can start at `pc` either: always out (to the trampoline
            // when a sibling chunk's block starts there).
            let kind = self.f.sibling(pc).unwrap_or(EXIT_NEXT);
            let need = if self.f.tc && last.is_some() && matches!(kind, EXIT_JUMP | EXIT_NEXT) {
                self.f.need_jump(pc, frame)
            } else {
                TRACKED
            };
            let af_live = self.f.tc && last.is_some() && self.f.af_need_jump(pc, frame);
            let t = self.c(pc);
            let x = self.exit_reading(need, af_live, kind, at, n, t, frame, 0);
            self.emit(Op::Br(Target::Out(x)));
            return;
        };
        let at = i.ip32();
        match end {
            End::Jcc => {
                // jecxz: on ecx == 0, no flags.
                let c = if matches!(i.mnemonic(), Mnemonic::Jecxz | Mnemonic::Jcxz) {
                    // tc: or jcxz (a 0x67 prefix), on cx == 0.
                    let ecx = self.get_reg(counter(i));
                    self.emit(Op::Eqz(ecx))
                } else if tc_loop(i) {
                    // tc: loop, loope, loopne: ecx -= 1, no flags; taken while ecx != 0 (and ZF
                    // set, or clear), as runtime interp_isa.rs. With a 0x67 prefix the count is
                    // cx, and ecx keeps its upper half (Intel SDM vol. 2A LOOP).
                    let count = counter(i);
                    let ecx = self.get_reg(count);
                    let ecx = self.binc(Bin::Sub, ecx, 1);
                    let ecx = self.mask(ecx, count.size() as u8);
                    self.set_reg(count, ecx);
                    let zero = self.c(0);
                    let go = self.bin(Bin::Ne, ecx, zero);
                    match i.mnemonic() {
                        Mnemonic::Loope | Mnemonic::Loopne => {
                            let zf = self.cond(if i.mnemonic() == Mnemonic::Loope {
                                ConditionCode::e
                            } else {
                                ConditionCode::ne
                            });
                            self.bin(Bin::And, go, zf)
                        }
                        _ => go,
                    }
                } else {
                    self.cond(i.condition_code())
                };
                let t = if let Some(next) = self.compare_chain(i) {
                    let same = self.cond(ConditionCode::e);
                    let t = self.jcc_target(&next, frame, 0, true, true);
                    self.emit(Op::BrIf(same, t));
                    self.target(next.next_ip32(), frame, EXIT_NEXT, next.ip32(), 0)
                } else {
                    self.jcc_target(i, frame, n, true, i.mnemonic() == Mnemonic::Je)
                };
                self.emit(Op::BrIf(c, t));
                let t = self.jcc_target(i, frame, n, false, i.mnemonic() == Mnemonic::Jne);
                self.emit(Op::Br(t));
            }
            End::Jmp => {
                let t = self.target(i.near_branch32(), frame, EXIT_JUMP, at, n);
                self.emit(Op::Br(t));
            }
            End::Call | End::CallInd => {
                let next = i.next_ip32();
                let inline = if end == End::Call {
                    self.f.callee(frame, i)
                } else {
                    None
                };
                if let Some(to) = inline {
                    // Run the callee inline: push the return address and go on there.
                    let esp = self.reg32(Register::ESP);
                    let sp = self.binc(Bin::Sub, esp, 4);
                    // Unless the push would write the region's code: then leave as a call the
                    // region doesn't run inline (the host pushes).
                    if let Some(h) = self.code_hit(sp, 4) {
                        let t = self.c(i.near_branch32());
                        let x = self.exit(EXIT_CALL, at, n, t, frame, next);
                        self.emit(Op::BrIf(h, Target::Out(x)));
                    }
                    let r = self.c(next);
                    self.store(4, sp, r);
                    self.set_reg32(Register::ESP, sp);
                    let callee_frame = self.f.blocks.get(to).map_or(0, |b| b.frame);
                    let t = self.target(i.near_branch32(), callee_frame, EXIT_CALL, at, n);
                    self.emit(Op::Br(t));
                    return;
                }
                let target = if end == End::Call {
                    self.c(i.near_branch32())
                } else {
                    self.ind_target(i)
                };
                let need = self.f.need(end, i, self.tail_jumps);
                let af_live = self.f.tc && self.f.af_need(end, i, self.tail_jumps);
                let exit = self.exit_reading(need, af_live, EXIT_CALL, at, n, target, frame, next);
                let cont = if self.f.tc {
                    self.f.block_of(next, frame).map(|b| b as B)
                } else {
                    None
                };
                // Back at a return address in a sibling chunk: to the trampoline, as a jump there.
                let after = match self.f.sibling(next) {
                    Some(to) if cont.is_none() => to,
                    _ => EXIT_NEXT,
                };
                let cont_af =
                    cont.is_some_and(|b| self.af_in.get(b as usize).copied().unwrap_or(false));
                self.emit(Op::Call(Box::new(Call {
                    conv: Conv::Unknown,
                    stack_adj: None,
                    exit,
                    flags_dead: cont.is_some_and(|b| self.live.get(b as usize) == Some(&0))
                        && !cont_af,
                    flags_carry_only: cont
                        .is_some_and(|b| self.live.get(b as usize) == Some(&RflagsBits::CF))
                        && !cont_af,
                    cont,
                    after,
                })));
            }
            End::Ret => {
                if self.f.dos.is_some()
                    && let Some(t) = self.far_ret(i)
                {
                    let x = self.exit(EXIT_RET, at, n, t, frame, 0);
                    self.emit(Op::Br(Target::Out(x)));
                    return;
                }
                let esp = self.reg32(Register::ESP);
                // irops: retf (tc only) to cs itself: eip popped, then the selector's dword
                // (Intel SDM vol. 2B RET). Another selector leaves before anything is popped:
                // the interpreter's step there reports it (runtime interp_isa.rs retf_far).
                // iretd (tc only) ignores the selector in Windows mode and restores EFLAGS.
                let far = i.mnemonic() == Mnemonic::Retf;
                let iretd = i.code() == Code::Iretd;
                if far {
                    let at_sel = self.binc(Bin::Add, esp, 4);
                    let sel = self.load(4, false, at_sel);
                    let sel = self.binc(Bin::And, sel, 0xffff);
                    let cs = self.get_sreg(Register::CS);
                    let other = self.bin(Bin::Ne, sel, cs);
                    let ip = self.c(i.ip32());
                    let x = self.exit(EXIT_TRAP, i.ip32(), n, ip, frame, 0);
                    self.emit(Op::BrIf(other, Target::Out(x)));
                }
                let t = self.load(4, false, esp);
                if iretd {
                    let at_f = self.binc(Bin::Add, esp, 8);
                    let v = self.load(4, false, at_f);
                    self.flags = Some(v);
                    self.pending = None;
                    self.applied = false;
                }
                let imm = if i.op_count() == 1 {
                    i.immediate16() as u32
                } else {
                    0
                };
                let imm = match i.code() {
                    Code::Iretd => 8,
                    _ if far => imm.wrapping_add(4),
                    _ => imm,
                };
                let sp = self.binc(Bin::Add, esp, 4u32.wrapping_add(imm));
                self.set_reg32(Register::ESP, sp);
                // Back into the inline caller when the address is the one its call pushed.
                if let Some(to) = self.f.continuation(frame)
                    && let Some(b) = self.f.blocks.get(to)
                {
                    let (pc, cf) = (b.pc, b.frame);
                    let want = self.c(pc);
                    let same = self.bin(Bin::Eq, t, want);
                    let tg = self.target(pc, cf, EXIT_RET, at, n);
                    self.emit(Op::BrIf(same, tg));
                }
                let need = if frame == 0 {
                    self.f.need(end, i, self.tail_jumps)
                } else {
                    TRACKED
                };
                let af_live = frame == 0 && self.f.tc && self.f.af_need(end, i, self.tail_jumps);
                let x = self.exit_reading(need, af_live, EXIT_RET, at, n, t, frame, 0);
                self.emit(Op::Br(Target::Out(x)));
            }
            End::JmpInd if frame != 0 => {
                // A tail jump out of an inline call (an import thunk's `jmp [iat]`): the host
                // runs a builtin target in place, as the interpreter's jump would dispatch it,
                // and the call's frame returns where the builtin returned (to the inline
                // caller when that is the address its call pushed). Declined, the jump leaves.
                let t = self.ind_target(i);
                let state = self.state(TRACKED, false);
                let done = self.emit(Op::Ext { target: t, state });
                self.reload();
                let declined = self.emit(Op::Eqz(done));
                let x = self.exit(EXIT_JUMP, at, n, t, frame, 0);
                self.emit(Op::BrIf(declined, Target::Out(x)));
                let r = self.emit(Op::LoadState(S_RES));
                if let Some(to) = self.f.continuation(frame)
                    && let Some(b) = self.f.blocks.get(to)
                {
                    let (pc, cf) = (b.pc, b.frame);
                    // 2: the region's code changed under the builtin; leave.
                    let ok = self.binc(Bin::Eq, done, 1);
                    let want = self.c(pc);
                    let same = self.bin(Bin::Eq, r, want);
                    let mut go = self.bin(Bin::And, ok, same);
                    // The builtin may have changed the control word: back into the region
                    // only under its mode (else the host's next entry checks it).
                    if let Some(bad) = self.mode_bad() {
                        let fits = self.emit(Op::Eqz(bad));
                        go = self.bin(Bin::And, go, fits);
                    }
                    let tg = self.target(pc, cf, EXIT_RET, at, n);
                    self.emit(Op::BrIf(go, tg));
                }
                let x = self.exit(EXIT_RET, at, n, r, frame, 0);
                self.emit(Op::Br(Target::Out(x)));
            }
            End::JmpInd => {
                let t = self.ind_target(i);
                // A jump table (tc): the known targets, by compare and branch (LLVM makes the
                // chain a switch). One that is no block here (another function's entry, a
                // sibling chunk's block) leaves as a direct jump to it does: the facts take
                // the way out behind the compares for one the table never takes
                // (facts.rs `table_default`).
                let known = self.f.jumps.get(&i.ip32()).cloned().unwrap_or_default();
                for pc in known {
                    let want = self.c(pc);
                    let same = self.bin(Bin::Eq, t, want);
                    let tg = self.target(pc, frame, EXIT_JUMP, at, n);
                    self.emit(Op::BrIf(same, tg));
                }
                // Anywhere else: dispatched, or in a chunk back to the trampoline (Rust mode's
                // chunk dispatcher returns any address not its own, func.rs gen_dispatcher).
                let kind = if self.f.siblings.is_some() {
                    EXIT_RET
                } else {
                    EXIT_JUMP
                };
                let need = if frame == 0 {
                    self.f.need(end, i, self.tail_jumps)
                } else {
                    TRACKED
                };
                let af_live = frame == 0 && self.f.tc && self.f.af_need(end, i, self.tail_jumps);
                let mut x = self.exit_reading(need, af_live, kind, at, n, t, frame, 0);
                if frame == 0 && self.f.through_table(i) {
                    x.incomplete = true;
                }
                self.emit(Op::Br(Target::Out(x)));
            }
            End::Rep => {
                // ecx == 0: on to the next instruction. Else one iteration, ecx - 1, and (repe,
                // repne: cmps, scas) on while ZF says so; back to the block's own head.
                let (pc, next) = (i.ip32(), i.next_ip32());
                let ecx = self.reg32(Register::ECX);
                let z = self.emit(Op::Eqz(ecx));
                let done = self.target(next, frame, EXIT_NEXT, pc, n);
                self.emit(Op::BrIf(z, done));
                self.string_step(i);
                let c = self.binc(Bin::Sub, ecx, 1);
                self.set_reg32(Register::ECX, c);
                if is_cmps_scas(i.mnemonic()) && !self.f.count {
                    // Only the instruction's end shows the compare's flags: an iteration that
                    // goes on is followed by another compare, which writes all of them. So the
                    // back edge is taken only when another compare follows (ZF says go on and
                    // ecx isn't 0 yet), with the flags the block came in with, and the flags
                    // of the last compare are made once, on the way out. (The block's head
                    // still tests ecx for the entries from outside.) Kept apart from the
                    // counted build, whose edges count the head's test.
                    let p = self.pending.take().expect("cmps and scas set flags");
                    let zero = self.c(0);
                    let same = self.bin(Bin::Eq, p.r, zero);
                    // repe goes on while ZF = 1, repne while ZF = 0.
                    let on = if i.has_repe_prefix() {
                        same
                    } else {
                        self.emit(Op::Eqz(same))
                    };
                    let more = self.bin(Bin::Ne, c, zero);
                    let go = self.bin(Bin::And, on, more);
                    let again = match self.rep_self {
                        Some(to) => self.within(to, self.live[self.bi], self.af_in[self.bi], n),
                        None => self.target(pc, frame, EXIT_JUMP, pc, n),
                    };
                    self.emit(Op::BrIf(go, again));
                    self.set_pending(p);
                    let done = self.target(next, frame, EXIT_NEXT, pc, n);
                    self.emit(Op::Br(done));
                } else {
                    if is_cmps_scas(i.mnemonic()) {
                        let f = self.cur_flags();
                        let zf = self.binc(Bin::And, f, ZF);
                        // repe goes on while ZF = 1, repne while ZF = 0.
                        let stop = if i.has_repe_prefix() {
                            self.emit(Op::Eqz(zf))
                        } else {
                            zf
                        };
                        let done = self.target(next, frame, EXIT_NEXT, pc, n);
                        self.emit(Op::BrIf(stop, done));
                    }
                    let again = match self.rep_self {
                        Some(to) => self.within(to, self.live[self.bi], self.af_in[self.bi], n),
                        None => self.target(pc, frame, EXIT_JUMP, pc, n),
                    };
                    self.emit(Op::Br(again));
                }
            }
            End::RepBulk(lp) => {
                // What the one instruction does, in its three ranges of ecx. 0: nothing, and
                // nothing is written to the state. Up to REP_INLINE: the element loop, plain
                // loads and stores with the registers where they are. Above: the runtime's
                // copy or fill, which needs the registers in the state and hands three back.
                let (pc, next) = (i.ip32(), i.next_ip32());
                let ecx = self.reg32(Register::ECX);
                // A count the block set, up to REP_INLINE: its elements one after another,
                // each at its own address (`VC`'s `mov ecx, 4 / rep stosd` that clears a
                // local), with the element loop left unused.
                if let Some(count) = self.const_of(ecx).filter(|&c| c <= REP_INLINE) {
                    for _ in 0..count {
                        self.string_step(i);
                    }
                    let zero = self.c(0);
                    self.set_reg32(Register::ECX, zero);
                    let done = self.target(next, frame, EXIT_NEXT, pc, n);
                    self.emit(Op::Br(done));
                    return;
                }
                let z = self.emit(Op::Eqz(ecx));
                let done = self.target(next, frame, EXIT_NEXT, pc, n);
                self.emit(Op::BrIf(z, done));
                let short = self.binc(Bin::LeU, ecx, REP_INLINE);
                let elements = self.edge(lp, n);
                self.emit(Op::BrIf(short, elements));
                self.rep_bulk(i);
                let done = self.target(next, frame, EXIT_NEXT, pc, n);
                self.emit(Op::Br(done));
            }
            End::RepLoop => {
                // Entered with ecx > 0: the test is after the element.
                let (pc, next) = (i.ip32(), i.next_ip32());
                self.string_step(i);
                let ecx = self.reg32(Register::ECX);
                let c = self.binc(Bin::Sub, ecx, 1);
                self.set_reg32(Register::ECX, c);
                let z = self.emit(Op::Eqz(c));
                let done = self.target(next, frame, EXIT_NEXT, pc, n);
                self.emit(Op::BrIf(z, done));
                let again = self.edge(self.bi, n);
                self.emit(Op::Br(again));
            }
            End::Stop(_) | End::Gap(_, _) => {}
        }
    }

    /// One iteration of a string instruction (movs, stos, lods, cmps, scas; 32-bit addressing,
    /// es = ds): its loads, store or compare, and esi/edi stepped by its size, down with DF.
    fn string_step(&mut self, i: &Instruction) {
        use Mnemonic::*;
        let m = i.mnemonic();
        let size = string_size(i);
        let f = self.old_flags();
        let df = self.binc(Bin::And, f, DF);
        let down = self.c(0u32.wrapping_sub(size as u32));
        let up = self.c(size as u32);
        let d = self.emit(Op::Select(df, down, up));
        let acc = match size {
            1 => Register::AL,
            2 => Register::AX,
            _ => Register::EAX,
        };
        let (esi, edi) = (self.reg32(Register::ESI), self.reg32(Register::EDI));
        let (src, dst) = (
            matches!(
                m,
                Movsb | Movsw | Movsd | Lodsb | Lodsw | Lodsd | Cmpsb | Cmpsw | Cmpsd
            ),
            matches!(
                m,
                Movsb
                    | Movsw
                    | Movsd
                    | Stosb
                    | Stosw
                    | Stosd
                    | Cmpsb
                    | Cmpsw
                    | Cmpsd
                    | Scasb
                    | Scasw
                    | Scasd
            ),
        );
        let (from, to) = self.string_at(i, esi, edi, src, dst);
        match m {
            Movsb | Movsw | Movsd => {
                let v = self.load(size, false, from);
                self.store(size, to, v);
            }
            Stosb | Stosw | Stosd => {
                let v = self.get_reg(acc);
                self.store(size, to, v);
            }
            Lodsb | Lodsw | Lodsd => {
                let v = self.load(size, false, from);
                self.set_reg(acc, v);
            }
            _ => {
                // cmps: [esi] - [edi]; scas: acc - [edi]. Flags as cmp's.
                let a = if src {
                    self.load(size, false, from)
                } else {
                    self.get_reg(acc)
                };
                let b = self.load(size, false, to);
                let r = self.bin(Bin::Sub, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                self.set_pending(Pending {
                    kind: Fk::Sub,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
        }
        if src {
            let v = self.bin(Bin::Add, esi, d);
            self.set_reg32(Register::ESI, v);
        }
        if dst {
            let v = self.bin(Bin::Add, edi, d);
            self.set_reg32(Register::EDI, v);
        }
    }
    fn get_reg(&mut self, r: Register) -> V {
        let full = self.reg32(r.full_register32());
        match r.size() {
            4 => full,
            2 => self.binc(Bin::And, full, 0xffff),
            _ if is_high_byte(r) => {
                let s = self.binc(Bin::ShrU, full, 8);
                self.binc(Bin::And, s, 0xff)
            }
            _ => self.binc(Bin::And, full, 0xff),
        }
    }
    fn set_reg(&mut self, r: Register, v: V) {
        let r32 = r.full_register32();
        let v = match r.size() {
            4 => v,
            2 => {
                let full = self.reg32(r32);
                let hi = self.binc(Bin::And, full, 0xffff_0000);
                let lo = self.binc(Bin::And, v, 0xffff);
                self.bin(Bin::Or, hi, lo)
            }
            _ if is_high_byte(r) => {
                let full = self.reg32(r32);
                let keep = self.binc(Bin::And, full, !0xff00);
                let lo = self.binc(Bin::And, v, 0xff);
                let sh = self.binc(Bin::Shl, lo, 8);
                self.bin(Bin::Or, keep, sh)
            }
            _ => {
                let full = self.reg32(r32);
                let keep = self.binc(Bin::And, full, !0xff);
                let lo = self.binc(Bin::And, v, 0xff);
                self.bin(Bin::Or, keep, lo)
            }
        };
        self.set_reg32(r32, v);
    }

    // ---- Memory operands.

    /// The address an operand names: its offset (`ea_offset`) plus the FS base for `fs:`.
    fn ea(&mut self, i: &Instruction) -> V {
        if self.f.real.is_some() {
            return self.real_ea(i);
        }
        if self.f.dos.is_some() {
            return self.dos_ea(i);
        }
        let a = self.ea_offset(i);
        if i.memory_segment() == Register::FS {
            let fs = self.emit(Op::LoadState(S_FS));
            return self.bin(Bin::Add, a, fs);
        }
        a
    }

    /// The operand's offset within its segment: what `lea` computes (it ignores segment
    /// overrides, so `lea eax, fs:[ebx+4]` is ebx + 4; the interpreter's ea_offset).
    fn ea_offset(&mut self, i: &Instruction) -> V {
        let mut a = match self.patched.get(&i.ip32()).map(|p| p.disp) {
            // Patched (Formed::patched): read as Rust mode's address does, 4 bytes or one
            // sign-extended; another size stays baked.
            Some((o, n @ (1 | 4))) => {
                let at = self.c(i.ip32().wrapping_add(o as u32));
                self.load(n, n == 1, at)
            }
            _ => self.c(i.memory_displacement32()),
        };
        if i.memory_base() != Register::None {
            let b = self.reg32(i.memory_base());
            a = if self.const_of(a) == Some(0) {
                b
            } else {
                let d = a;
                self.bin(Bin::Add, b, d)
            };
        }
        if i.memory_index() != Register::None {
            let x = self.reg32(i.memory_index());
            let s = match i.memory_index_scale() {
                1 => x,
                n => self.binc(Bin::Shl, x, n.trailing_zeros()),
            };
            a = self.bin(Bin::Add, a, s);
        }
        a
    }

    fn load128(&mut self, addr: V) -> Vec<V> {
        let of = self.emit(Op::Load128(addr));
        let mut values = vec![of];
        for lane in 1..4 {
            values.push(self.emit(Op::PackedLane { of, lane }));
        }
        values
    }

    /// The two dwords at `addr` as one 8-byte load (tc), unless an earlier store in the block
    /// forwards either: None then, and the caller loads them one at a time.
    fn load64(&mut self, addr: V) -> Option<[V; 2]> {
        if !self.f.tc || self.f.real.is_some() {
            return None;
        }
        let f = self.aff(addr);
        let hit = |s: &Self, off: u32| {
            let g = Aff {
                root: f.root,
                off: f.off.wrapping_add(off),
            };
            s.mem.iter().any(|(a, n, _)| *a == g && *n == 4)
        };
        if hit(self, 0) || hit(self, 4) {
            return None;
        }
        let of = self.emit(Op::Load64(addr));
        Some([of, self.emit(Op::PackedLane { of, lane: 1 })])
    }

    fn store64(&mut self, addr: V, lanes: [V; 2]) {
        if self.f.real.is_some() {
            self.store(4, addr, lanes[0]);
            let hi = self.binc(Bin::Add, addr, 4);
            self.store(4, hi, lanes[1]);
            return;
        }
        // The high dword follows the low one even at the end of the
        // guest address space. A separate guest add could wrap to zero.
        self.mem.clear();
        self.stores.push((addr, 8));
        self.emit(Op::Store64(addr, lanes));
    }

    fn store128(&mut self, addr: V, lanes: &[V]) {
        // Invalidate any scalar forwards overlapping this store.
        self.mem.clear();
        self.stores.push((addr, 16));
        self.emit(Op::Store128(
            addr,
            lanes.try_into().expect("four XMM lanes"),
        ));
    }

    fn vga_may_hit(&self, addr: V, size: u32) -> bool {
        if !self.f.dos.as_ref().is_some_and(|d| d.vga_planar) {
            return false;
        }
        if let Some(k) = self.const_of(addr) {
            let extra = size.saturating_sub(1);
            return k.wrapping_sub(0xA0000 - extra) < 0x10000 + extra;
        }
        true
    }

    fn load(&mut self, size: u8, signed: bool, addr: V) -> V {
        let f = self.aff(addr);
        if self.f.real.is_none()
            && !signed
            && !self.vga_may_hit(addr, u32::from(size))
            && let Some(&(_, _, v)) = self.mem.iter().find(|(a, s, _)| *a == f && *s == size)
        {
            return if size == 4 {
                v
            } else {
                self.binc(Bin::And, v, if size == 1 { 0xff } else { 0xffff })
            };
        }
        self.emit(Op::Load { size, signed, addr })
    }

    fn store(&mut self, size: u8, addr: V, val: V) {
        let f = self.aff(addr);
        // Drop what this store may overlap: other roots (unknown), overlapping ranges.
        self.mem.retain(|(a, s, _)| {
            a.root == f.root && {
                let (x0, x1) = (a.off as i32 as i64, a.off as i32 as i64 + *s as i64);
                let (y0, y1) = (f.off as i32 as i64, f.off as i32 as i64 + size as i64);
                x1 <= y0 || y1 <= x0
            }
        });
        self.mem.push((f, size, val));
        self.stores.push((addr, size));
        self.emit(Op::Store { size, addr, val });
    }

    /// Whether a store of `size` bytes at `addr` may write the region's code (`Formed::ranges`),
    /// as a value; None where it can't (a constant address outside every range).
    fn code_hit(&mut self, addr: V, size: u8) -> Option<V> {
        let f = self.f;
        let k = (size.max(1) - 1) as u32;
        // [addr, addr + size) meets [a, a + len) iff addr - (a - k) < len + k.
        let mut ranges = f
            .ranges
            .iter()
            .map(|&(a, len)| (a.wrapping_sub(k), len.wrapping_add(k)));
        if let Some(x) = self.const_of(addr) {
            return ranges
                .any(|(lo, span)| x.wrapping_sub(lo) < span)
                .then(|| self.c(1));
        }
        // A short straight-line check is cheap. For longer lists give wasm one
        // predicate per store, including each prospective call push.
        if ranges.len() >= 4 {
            return Some(self.emit(Op::InRanges(addr, ranges.collect())));
        }
        let mut hit: Option<V> = None;
        for (lo, span) in ranges {
            let t = self.binc(Bin::Sub, addr, lo);
            let h = self.binc(Bin::LtU, t, span);
            hit = Some(match hit {
                Some(p) => self.bin(Bin::Or, p, h),
                None => h,
            });
        }
        hit
    }

    /// After instruction `i` (the block's `n`th, fully applied): if its stores wrote the
    /// region's code, leave at the next instruction (EXIT_SMC).
    fn smc_exit(&mut self, i: &Instruction, n: u32) {
        let stores = std::mem::take(&mut self.stores);
        let mut hit = None;
        for (addr, size) in stores {
            if let Some(h) = self.code_hit(addr, size) {
                hit = Some(match hit {
                    Some(p) => self.bin(Bin::Or, p, h),
                    None => h,
                });
            }
        }
        let Some(h) = hit else { return };
        let frame = self.frame;
        let t = self.c(i.next_ip32());
        let x = self.exit(EXIT_SMC, i.ip32(), n, t, frame, 0);
        self.emit(Op::BrIf(h, Target::Out(x)));
    }

    /// Leave (EXIT_MODE) to guest `pc`, `count` instructions into the block (the last run at
    /// `at`), if the control word in the state struct isn't of the region's mode; nothing for a
    /// Generic region. The block's control word is then known again (`dirty`).
    fn mode_guard(&mut self, at: u32, count: u32, pc: u32) {
        self.dirty = false;
        let Some(bad) = self.mode_bad() else { return };
        let frame = self.frame;
        let t = self.c(pc);
        let x = self.exit(EXIT_MODE, at, count, t, frame, 0);
        self.emit(Op::BrIf(bad, Target::Out(x)));
    }

    /// Whether the control word in the state struct isn't of the region's mode (ir::X87Mode::fits),
    /// as a value (non-zero: it isn't); None for a Generic region.
    fn mode_bad(&mut self) -> Option<V> {
        if self.mode == X87Mode::Generic {
            return None;
        }
        let cw = self.emit(Op::LoadState(S_FCW));
        Some(match self.mode {
            // (cw & 0xf00) - 0x100 >= 0x300 unsigned: RC isn't nearest, or PC is 24 bits (read
            // as 53 while PC = 24 is ignored: runtime x87_pc_force).
            X87Mode::Plain => {
                let force = runtime::x87_pc_force();
                let cw = if force == 0 {
                    cw
                } else {
                    self.binc(Bin::Or, cw, force as u32)
                };
                let c = self.binc(Bin::And, cw, 0xf00);
                let d = self.binc(Bin::Sub, c, 0x100);
                self.binc(Bin::GeU, d, 0x300)
            }
            X87Mode::Pc24 => self.binc(Bin::And, cw, 0xf00),
            _ => self.binc(Bin::And, cw, 0xc00),
        })
    }

    /// After instruction `i` (the block's `n`th): if its fldcw loaded a control word whose
    /// notice wasn't given when the region was compiled (`unnoted`), leave at the next
    /// instruction (EXIT_NOTE): the host gives it there (runtime note_control).
    fn note_exit(&mut self, i: &Instruction, n: u32) {
        let Some(v) = self.fcw.take() else { return };
        // PC (bits 8-9): 0 is note_control's bit 1, 1 and 3 its bit 2, 2 (53 bits) none.
        let hit = match self.unnoted & 3 {
            0 => return,
            1 => {
                let p = self.binc(Bin::And, v, 0x300);
                self.emit(Op::Eqz(p))
            }
            2 => self.binc(Bin::And, v, 0x100),
            _ => {
                let p = self.binc(Bin::And, v, 0x300);
                self.binc(Bin::Ne, p, 0x200)
            }
        };
        let frame = self.frame;
        let t = self.c(i.next_ip32());
        let x = self.exit(EXIT_NOTE, i.ip32(), n, t, frame, 0);
        self.emit(Op::BrIf(hit, Target::Out(x)));
    }

    // ---- XMM registers: 32-bit lanes in the state struct (ir::S_XMM).

    fn xget(&mut self, x: u32, lane: u32) -> V {
        self.xmm_used |= 1 << x;
        let k = (x * 4 + lane) as usize;
        if let Some(v) = self.xmm[k] {
            return v;
        }
        let v = self.emit(Op::LoadState(xmm_off(x, lane)));
        self.xmm[k] = Some(v);
        v
    }

    fn xset(&mut self, x: u32, lane: u32, v: V) {
        self.xmm_used |= 1 << x;
        self.emit(Op::StoreState(xmm_off(x, lane), v));
        self.xmm[(x * 4 + lane) as usize] = Some(v);
    }

    /// The SSE forms `supported` admits (`is_sse`), as the interpreter runs them (runtime
    /// interp_isa.rs sse): no alignment check for movaps/movdqa; compiled SSE rounds to nearest
    /// while `ldmxcsr`/`stmxcsr` live in `cpu64.mxcsr`.
    fn sse(&mut self, i: &Instruction, addr: Option<V>) {
        use Mnemonic::*;
        let m = i.mnemonic();
        let xr = |r: Register| r as u32 - Register::XMM0 as u32;
        // unpcklps reads the source's low two lanes.
        let lanes = match m {
            _ if is_sse_scalar(m) => 1,
            Unpcklps => 2,
            _ => 4,
        };
        let at = |s: &mut Self, l: u32| {
            let a = addr.expect("memory operand");
            if l == 0 {
                a
            } else {
                s.binc(Bin::Add, a, l * 4)
            }
        };
        let src = if self.f.tc && lanes == 4 && i.op1_kind() == OpKind::Memory {
            self.load128(addr.expect("memory operand"))
        } else {
            (0..lanes)
                .map(|l| {
                    if i.op1_kind() == OpKind::Memory {
                        let a = at(self, l);
                        self.load(4, false, a)
                    } else {
                        self.xget(xr(i.op1_register()), l)
                    }
                })
                .collect()
        };
        if i.op0_kind() == OpKind::Memory {
            if self.f.tc && lanes == 4 {
                self.store128(addr.expect("memory operand"), &src);
                return;
            }
            for (l, &v) in src.iter().enumerate() {
                let a = at(self, l as u32);
                self.store(4, a, v);
            }
            // One code check (`smc_exit`) for the 16 bytes, not one per lane.
            if lanes == 4 {
                let n = self.stores.len();
                self.stores.truncate(n - 4);
                self.stores.push((addr.expect("memory operand"), 16));
            }
            return;
        }
        let d = xr(i.op0_register());
        match m {
            Addss | Subss | Mulss | Divss => {
                let a = self.xget(d, 0);
                let op = match m {
                    Addss => Bin::FAdd,
                    Subss => Bin::FSub,
                    // irsimd: divss.
                    Divss => Bin::FDiv,
                    _ => Bin::FMul,
                };
                // Not `bin`: no integer folding.
                let r = self.emit(Op::Bin(op, a, src[0]));
                self.xset(d, 0, r);
            }
            // irsimd: sqrtss, the source's low single; lanes 1-3 kept (ir::Op::F32Sqrt).
            Sqrtss => {
                let r = self.emit(Op::F32Sqrt(src[0]));
                self.xset(d, 0, r);
            }
            // Each lane all ones or 0 by the predicate (runtime sse.rs cmpps, cmp_pred): eq, lt,
            // le, unord, and their negations from 4.
            // cmpss: lane 0 alone, the others kept (runtime interp_isa.rs Cmpss).
            // tc: the four lanes at once (ir::Op::Packed), as the bitwise forms are.
            Cmpps | Minps | Maxps | Cvtdq2ps if self.f.tc => {
                let op = match m {
                    Cmpps => Packed::CmpPs(i.immediate8() & 7),
                    Minps => Packed::MinPs,
                    Maxps => Packed::MaxPs,
                    _ => Packed::CvtDq2Ps,
                };
                let a: Vec<V> = (0..4).map(|l| self.xget(d, l)).collect();
                let of = self.emit(Op::Packed {
                    op,
                    wide: true,
                    a: [a[0], a[1], a[2], a[3]],
                    b: [src[0], src[1], src[2], src[3]],
                });
                self.xset(d, 0, of);
                for lane in 1..4u8 {
                    let v = self.emit(Op::PackedLane { of, lane });
                    self.xset(d, lane as u32, v);
                }
            }
            Cmpps | Cmpss => {
                let p = i.immediate8() & 7;
                let base = [Bin::FEq, Bin::FLt, Bin::FLe, Bin::FUno][(p & 3) as usize];
                let a: Vec<V> = (0..lanes).map(|l| self.xget(d, l)).collect();
                for l in 0..lanes as usize {
                    let mut c = self.emit(Op::Bin(base, a[l], src[l]));
                    if p >= 4 {
                        c = self.emit(Op::Eqz(c));
                    }
                    let z = self.c(0);
                    let m = self.bin(Bin::Sub, z, c);
                    self.xset(d, l as u32, m);
                }
            }
            // cmpps's predicates on the two doubles, each lane pair all ones or 0 (runtime sse.rs
            // cmppd).
            Cmppd => {
                let p = i.immediate8() & 7;
                let base = [Bin::FEq, Bin::FLt, Bin::FLe, Bin::FUno][(p & 3) as usize];
                let a: Vec<V> = (0..4).map(|l| self.xget(d, l)).collect();
                for q in 0..2 {
                    let h = [a[2 * q], a[2 * q + 1], src[2 * q], src[2 * q + 1]];
                    let mut c = self.emit(Op::FCmp64(base, h));
                    if p >= 4 {
                        c = self.emit(Op::Eqz(c));
                    }
                    let z = self.c(0);
                    let m = self.bin(Bin::Sub, z, c);
                    self.xset(d, 2 * q as u32, m);
                    self.xset(d, 2 * q as u32 + 1, m);
                }
            }
            // d < s ? d : s (min), d > s ? d : s (max) in each lane, so the source as it is when
            // either is a NaN or both are zeros (runtime sse.rs minps, maxps, interp_isa.rs
            // Minss, Maxss; Intel SDM vol. 2B MINPS, MINSS).
            Minss | Maxss | Minps | Maxps => {
                for (l, &b) in src.iter().enumerate() {
                    let a = self.xget(d, l as u32);
                    let c = if matches!(m, Minss | Minps) {
                        self.emit(Op::Bin(Bin::FLt, a, b))
                    } else {
                        self.emit(Op::Bin(Bin::FLt, b, a))
                    };
                    let r = self.emit(Op::Select(c, a, b));
                    self.xset(d, l as u32, r);
                }
            }
            // Intel's approximations, by runtime sse.rs's tables (ir::RtF32, tc only).
            Rcpss | Rsqrtss | Rcpps | Rsqrtps => {
                let f = if matches!(m, Rcpss | Rcpps) {
                    RtF32::Rcp
                } else {
                    RtF32::Rsqrt
                };
                for (l, &b) in src.iter().enumerate() {
                    let r = self.emit(Op::RtF32(f, b));
                    self.xset(d, l as u32, r);
                }
            }
            // SSE3's horizontal add/subtract: d0 op d1, d2 op d3, s0 op s1, s2 op s3 (runtime
            // sse.rs haddps, hsubps). Bin::FAdd/FSub's NaNs are SSE's first-operand rule (Intel
            // SDM vol. 2A HADDPS: the pairs' first lane is the first operand). tc only.
            // Adjacent pairs, d's then the source's, the lower lane first (runtime sse.rs
            // haddps; Bin::FAdd's x86 NaN, the interpreter's since issue 2528).
            Haddps | Hsubps => {
                let op = if m == Haddps { Bin::FAdd } else { Bin::FSub };
                let dl: Vec<V> = (0..4).map(|l| self.xget(d, l)).collect();
                let r: Vec<V> = [
                    (dl[0], dl[1]),
                    (dl[2], dl[3]),
                    (src[0], src[1]),
                    (src[2], src[3]),
                ]
                .into_iter()
                .map(|(a, b)| self.emit(Op::Bin(op, a, b)))
                .collect();
                for (l, &v) in r.iter().enumerate() {
                    self.xset(d, l as u32, v);
                }
            }
            // irsimd: even lanes subtract, odd lanes add (runtime sse.rs addsubps, x86_nan_ps).
            Addsubps => {
                for (l, &b) in src.iter().enumerate() {
                    let a = self.xget(d, l as u32);
                    let op = if l % 2 == 0 { Bin::FSub } else { Bin::FAdd };
                    let r = self.emit(Op::Bin(op, a, b));
                    self.xset(d, l as u32, r);
                }
            }
            // irsimd: the even (odd) singles, each twice (runtime sse.rs movsldup, movshdup).
            Movsldup | Movshdup => {
                let o = usize::from(m == Movshdup);
                for l in 0..4 {
                    self.xset(d, l as u32, src[(l & 2) + o]);
                }
            }
            // irsimd: each dword as a single, to nearest even (runtime sse.rs cvtdq2ps).
            Cvtdq2ps => {
                for (l, &b) in src.iter().enumerate() {
                    let r = self.emit(Op::I32ToF32(b));
                    self.xset(d, l as u32, r);
                }
            }
            // irsimd: ZF PF CF from the low singles' compare, OF SF cleared, the rest kept
            // (runtime sse.rs ucomi): 0x45 unordered, 1 less, 0x40 equal, 0 greater.
            Ucomiss | Comiss => {
                let a = self.xget(d, 0);
                let un = self.emit(Op::Bin(Bin::FUno, a, src[0]));
                let lt = self.emit(Op::Bin(Bin::FLt, a, src[0]));
                let eq = self.emit(Op::Bin(Bin::FEq, a, src[0]));
                let (c45, c40, z) = (self.c(CF | PF | ZF), self.c(ZF), self.c(0));
                let v = self.emit(Op::Select(eq, c40, z));
                let v = self.emit(Op::Select(lt, lt, v));
                let v = self.emit(Op::Select(un, c45, v));
                let f = self.cur_flags();
                let af = if self.af_live_after() { AF } else { 0 };
                let kept = self.binc(Bin::And, f, !(CF | PF | ZF | SF | OF | af));
                self.flags = Some(self.bin(Bin::Or, kept, v));
                self.pending = None;
                self.applied = false;
            }
            // Interleaves the high lanes: d2, s2, d3, s3 (runtime sse.rs punpckhdq).
            Unpckhps => {
                let (d2, d3) = (self.xget(d, 2), self.xget(d, 3));
                self.xset(d, 0, d2);
                self.xset(d, 1, src[2]);
                self.xset(d, 2, d3);
                self.xset(d, 3, src[3]);
            }
            // Interleaves the low lanes: d0, s0, d1, s1.
            Unpcklps => {
                let d1 = self.xget(d, 1);
                self.xset(d, 1, src[0]);
                self.xset(d, 2, d1);
                self.xset(d, 3, src[1]);
            }
            // From memory, movss zeroes the upper lanes; from a register it keeps them.
            Movss => {
                self.xset(d, 0, src[0]);
                if i.op1_kind() == OpKind::Memory {
                    let z = self.c(0);
                    for l in 1..4 {
                        self.xset(d, l, z);
                    }
                }
            }
            _ => {
                for (l, &v) in src.iter().enumerate() {
                    self.xset(d, l as u32, v);
                }
            }
        }
    }

    /// The x87 forms `x87_code` admits, as the interpreter runs them (runtime interp_isa.rs fpu:
    /// fadd ... fdivrp, fld, fst, fstp, fild, fist, fistp, fxch, fldcw, fnstcw): on the stack
    /// and the control word in the state struct (`ir::X87`, `S_FCW`). A double or an i64 moves
    /// as two 4-byte halves.
    /// The scalar SSE2 double forms `sd_code` admits, as the interpreter runs them (runtime
    /// interp_isa.rs sse): the arithmetic, compares and conversions as ir::Sd ops on the state
    /// struct, the 64- and 128-bit moves as lanes.
    fn sd(&mut self, i: &Instruction, addr: Option<V>) {
        use Code::*;
        let xr = |r: Register| r as u32 - Register::XMM0 as u32;
        let at = |s: &mut Self, off: u32| {
            let a = addr.expect("memory operand");
            if off == 0 {
                a
            } else {
                s.binc(Bin::Add, a, off)
            }
        };
        // Operand n's lane l (an XMM register's, or memory's dword l).
        let lane = |s: &mut Self, n: u32, l: u32| {
            if i.op_kind(n) == OpKind::Memory {
                let a = at(s, l * 4);
                s.load(4, false, a)
            } else {
                s.xget(xr(i.op_register(n)), l)
            }
        };
        // Operand n as an Sd source.
        let src = |s: &mut Self, n: u32| {
            if i.op_kind(n) == OpKind::Memory {
                let a0 = at(s, 0);
                let lo = s.load(4, false, a0);
                let a4 = at(s, 4);
                let hi = s.load(4, false, a4);
                SdSrc::Mem(lo, hi)
            } else {
                let k = xr(i.op_register(n));
                s.xmm_used |= 1 << k;
                SdSrc::Xmm(k)
            }
        };
        let c = i.code();
        match c {
            // To memory: the low 64 bits (movsd, movlpd), the high ones (movhpd), all 128.
            Movsd_xmmm64_xmm | Movlpd_m64_xmm | Movhpd_m64_xmm | Movlps_m64_xmm
            | Movhps_m64_xmm | Movapd_xmmm128_xmm | Movupd_xmmm128_xmm
                if i.op0_kind() == OpKind::Memory =>
            {
                let x = xr(i.op1_register());
                let (from, n) = match c {
                    Movhpd_m64_xmm | Movhps_m64_xmm => (2, 2),
                    Movapd_xmmm128_xmm | Movupd_xmmm128_xmm => (0, 4),
                    _ => (0, 2),
                };
                let vals: Vec<V> = (from..from + n).map(|l| self.xget(x, l)).collect();
                if self.f.tc {
                    let a = addr.expect("memory operand");
                    if n == 4 {
                        self.store128(a, &vals);
                    } else {
                        self.store64(a, [vals[0], vals[1]]);
                    }
                    return;
                }
                for (k, &v) in vals.iter().enumerate() {
                    let a = at(self, k as u32 * 4);
                    self.store(4, a, v);
                }
            }
            // movsd xmm, xmm: the low 64 bits, the rest kept; from memory: zero-extended.
            Movsd_xmm_xmmm64 | Movsd_xmmm64_xmm => {
                let d = xr(i.op0_register());
                let whole = if i.op1_kind() == OpKind::Memory {
                    self.load64(addr.expect("memory operand"))
                } else {
                    None
                };
                let v: Vec<V> = match whole {
                    Some(w) => w.to_vec(),
                    None => (0..2).map(|l| lane(self, 1, l)).collect(),
                };
                for (l, &x) in v.iter().enumerate() {
                    self.xset(d, l as u32, x);
                }
                if i.op1_kind() == OpKind::Memory {
                    let z = self.c(0);
                    self.xset(d, 2, z);
                    self.xset(d, 3, z);
                }
            }
            Movapd_xmm_xmmm128 | Movupd_xmm_xmmm128 | Movapd_xmmm128_xmm | Movupd_xmmm128_xmm => {
                let d = xr(i.op0_register());
                let v = if self.f.tc && i.op1_kind() == OpKind::Memory {
                    self.load128(addr.expect("memory operand"))
                } else {
                    (0..4).map(|l| lane(self, 1, l)).collect()
                };
                for (l, &x) in v.iter().enumerate() {
                    self.xset(d, l as u32, x);
                }
            }
            // movlpd / movhpd xmm, m64 (and the ps forms, the same bits): the low / high 64
            // bits from memory, the others kept.
            Movlpd_xmm_m64 | Movhpd_xmm_m64 | Movlps_xmm_m64 | Movhps_xmm_m64 => {
                let d = xr(i.op0_register());
                let from = if matches!(c, Movhpd_xmm_m64 | Movhps_xmm_m64) {
                    2
                } else {
                    0
                };
                let v: Vec<V> = match self.load64(addr.expect("memory operand")) {
                    Some(w) => w.to_vec(),
                    None => (0..2).map(|l| lane(self, 1, l)).collect(),
                };
                for (l, &x) in v.iter().enumerate() {
                    self.xset(d, from + l as u32, x);
                }
            }
            Addsd_xmm_xmmm64 | Subsd_xmm_xmmm64 | Mulsd_xmm_xmmm64 | Divsd_xmm_xmmm64
            | Minsd_xmm_xmmm64 | Maxsd_xmm_xmmm64 | Sqrtsd_xmm_xmmm64 | Cvtsi2sd_xmm_rm32 => {
                let d = xr(i.op0_register());
                let op = match c {
                    Addsd_xmm_xmmm64 => SdOp::Add,
                    Subsd_xmm_xmmm64 => SdOp::Sub,
                    Mulsd_xmm_xmmm64 => SdOp::Mul,
                    Divsd_xmm_xmmm64 => SdOp::Div,
                    Minsd_xmm_xmmm64 => SdOp::Min,
                    Maxsd_xmm_xmmm64 => SdOp::Max,
                    Sqrtsd_xmm_xmmm64 => SdOp::Sqrt,
                    _ => SdOp::Mov,
                };
                let s = if c == Cvtsi2sd_xmm_rm32 {
                    SdSrc::I32(self.read(i, 1, 4, addr))
                } else {
                    src(self, 1)
                };
                self.xmm_used |= 1 << d;
                self.emit(Op::Sd(Sd::Arith(op, d, s)));
                // The state struct holds the new low lanes: reload them where used.
                self.xmm[(d * 4) as usize] = None;
                self.xmm[(d * 4 + 1) as usize] = None;
            }
            // Both doubles, as the scalar forms (runtime sse.rs addpd .. sqrtpd, x86_nan_pd):
            // Sd::Arith on the low, Sd::ArithHi on the high, both sources read first (the
            // destination may be the source). tc only.
            Addpd_xmm_xmmm128 | Subpd_xmm_xmmm128 | Mulpd_xmm_xmmm128 | Divpd_xmm_xmmm128
            | Minpd_xmm_xmmm128 | Maxpd_xmm_xmmm128 | Sqrtpd_xmm_xmmm128 | Cvtdq2pd_xmm_xmmm64 => {
                let d = xr(i.op0_register());
                let op = match c {
                    Addpd_xmm_xmmm128 => SdOp::Add,
                    Subpd_xmm_xmmm128 => SdOp::Sub,
                    Mulpd_xmm_xmmm128 => SdOp::Mul,
                    Divpd_xmm_xmmm128 => SdOp::Div,
                    Minpd_xmm_xmmm128 => SdOp::Min,
                    Maxpd_xmm_xmmm128 => SdOp::Max,
                    Sqrtpd_xmm_xmmm128 => SdOp::Sqrt,
                    _ => SdOp::Mov,
                };
                let (lo, hi) = if c == Cvtdq2pd_xmm_xmmm64 {
                    // The low two dwords, converted (runtime sse.rs cvtdq2pd).
                    let (a, b) = (lane(self, 1, 0), lane(self, 1, 1));
                    (SdSrc::I32(a), SdSrc::I32(b))
                } else if i.op1_kind() == OpKind::Memory {
                    let v: Vec<V> = (0..4).map(|l| lane(self, 1, l)).collect();
                    (SdSrc::Mem(v[0], v[1]), SdSrc::Mem(v[2], v[3]))
                } else {
                    let s = src(self, 1);
                    (s, s)
                };
                self.xmm_used |= 1 << d;
                self.emit(Op::Sd(Sd::Arith(op, d, lo)));
                self.emit(Op::Sd(Sd::ArithHi(op, d, hi)));
                for l in 0..4 {
                    self.xmm[(d * 4 + l) as usize] = None;
                }
            }
            // irsimd: the two low singles (or the one) widened (runtime sse.rs cvtps2pd,
            // interp_isa.rs Cvtss2sd: the high double kept).
            Cvtss2sd_xmm_xmmm32 | Cvtps2pd_xmm_xmmm64 => {
                let d = xr(i.op0_register());
                let two = c == Cvtps2pd_xmm_xmmm64;
                let v: Vec<V> = (0..1 + u32::from(two)).map(|l| lane(self, 1, l)).collect();
                self.xmm_used |= 1 << d;
                self.emit(Op::Sd(Sd::Arith(SdOp::Mov, d, SdSrc::F32(v[0]))));
                if two {
                    self.emit(Op::Sd(Sd::ArithHi(SdOp::Mov, d, SdSrc::F32(v[1]))));
                }
                for l in 0..v.len() as u32 * 2 {
                    self.xmm[(d * 4 + l) as usize] = None;
                }
            }
            // irsimd: the low double narrowed into lane 0, the others kept (interp_isa.rs
            // Cvtsd2ss).
            Cvtsd2ss_xmm_xmmm64 => {
                let d = xr(i.op0_register());
                let s = src(self, 1);
                let v = self.emit(Op::Sd(Sd::ToF32(s)));
                self.xset(d, 0, v);
            }
            // irsimd: both doubles to singles or i32s in the low half, the high half zeroed
            // (runtime sse.rs cvtpd2ps, cvtpd2dq, cvttpd2dq).
            Cvtpd2ps_xmm_xmmm128 | Cvtpd2dq_xmm_xmmm128 | Cvttpd2dq_xmm_xmmm128 => {
                let d = xr(i.op0_register());
                let v: Vec<V> = (0..4).map(|l| lane(self, 1, l)).collect();
                for q in 0..2 {
                    let s = SdSrc::Mem(v[2 * q], v[2 * q + 1]);
                    let r = self.emit(Op::Sd(match c {
                        Cvtpd2ps_xmm_xmmm128 => Sd::ToF32(s),
                        _ => Sd::ToI32(s, c == Cvtpd2dq_xmm_xmmm128),
                    }));
                    self.xset(d, q as u32, r);
                }
                let z = self.c(0);
                self.xset(d, 2, z);
                self.xset(d, 3, z);
            }
            // irsimd: low - low, high + high (runtime sse.rs addsubpd, x86_nan_pd).
            Addsubpd_xmm_xmmm128 => {
                let d = xr(i.op0_register());
                let v: Vec<V> = (0..4).map(|l| lane(self, 1, l)).collect();
                self.xmm_used |= 1 << d;
                let (lo, hi) = (SdSrc::Mem(v[0], v[1]), SdSrc::Mem(v[2], v[3]));
                self.emit(Op::Sd(Sd::Arith(SdOp::Sub, d, lo)));
                self.emit(Op::Sd(Sd::ArithHi(SdOp::Add, d, hi)));
                for l in 0..4 {
                    self.xmm[(d * 4 + l) as usize] = None;
                }
            }
            // irsimd: d's low op its high, the source's low op its high (runtime sse.rs haddpd,
            // hsubpd; the lower double is the first operand, x86_nan_hpd).
            Haddpd_xmm_xmmm128 | Hsubpd_xmm_xmmm128 => {
                let d = xr(i.op0_register());
                let op = if c == Haddpd_xmm_xmmm128 {
                    SdOp::Add
                } else {
                    SdOp::Sub
                };
                let v: Vec<V> = (0..4).map(|l| lane(self, 1, l)).collect();
                let h = SdSrc::Mem(self.xget(d, 2), self.xget(d, 3));
                self.xmm_used |= 1 << d;
                self.emit(Op::Sd(Sd::Arith(op, d, h)));
                self.xset(d, 2, v[0]);
                self.xset(d, 3, v[1]);
                self.emit(Op::Sd(Sd::ArithHi(op, d, SdSrc::Mem(v[2], v[3]))));
                for l in 0..4 {
                    self.xmm[(d * 4 + l) as usize] = None;
                }
            }
            // irsimd: a double of d by imm bit 0, one of the source by bit 1 (runtime sse.rs
            // shufpd).
            Shufpd_xmm_xmmm128_imm8 => {
                let d = xr(i.op0_register());
                let m = i.immediate8() as u32;
                let (a, b) = (2 * (m & 1), 2 * (m >> 1 & 1));
                let dv = [self.xget(d, a), self.xget(d, a + 1)];
                let sv = [lane(self, 1, b), lane(self, 1, b + 1)];
                for (l, x) in dv.into_iter().chain(sv).enumerate() {
                    self.xset(d, l as u32, x);
                }
            }
            // irsimd: the source's low double twice (interp_isa.rs Movddup).
            Movddup_xmm_xmmm64 => {
                let d = xr(i.op0_register());
                let v = [lane(self, 1, 0), lane(self, 1, 1)];
                for l in 0..4 {
                    self.xset(d, l as u32, v[l % 2]);
                }
            }
            // irsimd: cmppd's predicates on the low doubles, the low 64 bits all ones or 0, the
            // high kept (runtime sse.rs cmp_pred). The SSE2 compare, not the string cmpsd.
            Cmpsd_xmm_xmmm64_imm8 => {
                let d = xr(i.op0_register());
                let p = i.immediate8() & 7;
                let base = [Bin::FEq, Bin::FLt, Bin::FLe, Bin::FUno][(p & 3) as usize];
                let h = [
                    self.xget(d, 0),
                    self.xget(d, 1),
                    lane(self, 1, 0),
                    lane(self, 1, 1),
                ];
                let mut c = self.emit(Op::FCmp64(base, h));
                if p >= 4 {
                    c = self.emit(Op::Eqz(c));
                }
                let z = self.c(0);
                let m = self.bin(Bin::Sub, z, c);
                self.xset(d, 0, m);
                self.xset(d, 1, m);
            }
            // irsimd: persists guest MXCSR in cpu.mxcsr (masked by MXCSR_MASK) and reports
            // unmodelled modes via tcir_ldmxcsr (F7).
            Ldmxcsr_m32 => {
                let a = at(self, 0);
                let v = self.load(4, false, a);
                self.emit(Op::Ldmxcsr(v));
            }
            // unpcklpd: the source's low double to the high one; unpckhpd: the destination's
            // high double to the low one, the source's high to the high (runtime sse.rs
            // punpcklqdq, punpckhqdq).
            Unpcklpd_xmm_xmmm128 | Unpckhpd_xmm_xmmm128 => {
                let d = xr(i.op0_register());
                let v: Vec<V> = if c == Unpcklpd_xmm_xmmm128 {
                    let s: Vec<V> = (0..2).map(|l| lane(self, 1, l)).collect();
                    vec![self.xget(d, 0), self.xget(d, 1), s[0], s[1]]
                } else {
                    let h: Vec<V> = (2..4).map(|l| self.xget(d, l)).collect();
                    let s: Vec<V> = (2..4).map(|l| lane(self, 1, l)).collect();
                    vec![h[0], h[1], s[0], s[1]]
                };
                for (l, &x) in
                    v.iter()
                        .enumerate()
                        .skip(if c == Unpcklpd_xmm_xmmm128 { 2 } else { 0 })
                {
                    self.xset(d, l as u32, x);
                }
            }
            // ZF PF CF from the compare, OF SF cleared, the rest kept (runtime sse.rs ucomi).
            Comisd_xmm_xmmm64 | Ucomisd_xmm_xmmm64 => {
                let d = xr(i.op0_register());
                let s = src(self, 1);
                self.xmm_used |= 1 << d;
                let v = self.emit(Op::Sd(Sd::Cmp(d, s)));
                let f = self.cur_flags();
                let af = if self.af_live_after() { AF } else { 0 };
                let kept = self.binc(Bin::And, f, !(CF | PF | ZF | SF | OF | af));
                self.flags = Some(self.bin(Bin::Or, kept, v));
                self.pending = None;
                self.applied = false;
            }
            // movhlps: the source's high half to the low one; movlhps: its low half to the high.
            Movhlps_xmm_xmm | Movlhps_xmm_xmm => {
                let (d, s) = (xr(i.op0_register()), xr(i.op1_register()));
                let (from, to) = if c == Movhlps_xmm_xmm { (2, 0) } else { (0, 2) };
                let v: Vec<V> = (0..2).map(|l| self.xget(s, from + l)).collect();
                for (l, &x) in v.iter().enumerate() {
                    self.xset(d, to + l as u32, x);
                }
            }
            // The i32 as a single, round to nearest (MXCSR isn't modelled: runtime
            // interp_isa.rs `v as f32`), the other lanes kept.
            Cvtsi2ss_xmm_rm32 => {
                let d = xr(i.op0_register());
                let v = self.read(i, 1, 4, addr);
                let f = self.emit(Op::I32ToF32(v));
                self.xset(d, 0, f);
            }
            // stmxcsr: reads `ctx.cpu.mxcsr` (F7).
            Stmxcsr_m32 => {
                let a = at(self, 0);
                self.xmm_used |= MXCSR_USED;
                let v = self.emit(Op::Stmxcsr);
                self.store(4, a, v);
            }
            Cvttsd2si_r32_xmmm64 | Cvtsd2si_r32_xmmm64 => {
                let s = src(self, 1);
                let v = self.emit(Op::Sd(Sd::ToI32(s, c == Cvtsd2si_r32_xmmm64)));
                self.set_reg(i.op0_register(), v);
            }
            _ => unreachable!("sd_code admits {c:?}"),
        }
    }

    /// st(0) in the 80-bit format fstp m80 writes, as the mantissa's low and high halves and the
    /// sign|exponent word: runtime fpu.rs f64_to_f80 (exact; a denormal normalised, inf and NaN
    /// with exponent 0x7fff). Integer ops only, so every backend has it.
    fn st0_f80(&mut self) -> (V, V, V) {
        let lo = self.emit(Op::X87(X87::St0Lo));
        let hi = self.emit(Op::X87(X87::St0Hi));
        let sh = self.binc(Bin::ShrU, hi, 16);
        let sign = self.binc(Bin::And, sh, 0x8000);
        let e0 = self.binc(Bin::ShrU, hi, 20);
        let exp = self.binc(Bin::And, e0, 0x7ff);
        let fh = self.binc(Bin::And, hi, 0xfffff);
        let den = self.emit(Op::Eqz(exp));
        // f = the significand, with the integer bit (2^52) unless denormal or zero.
        let fh1 = self.binc(Bin::Or, fh, 0x10_0000);
        let fh = self.emit(Op::Select(den, fh, fh1));
        // lz = the shift that puts f's top bit at bit 63: 11 when normal, clz64(f) when
        // denormal (63 for zero, whose mantissa is 0 at any shift).
        let zh = self.clz32(fh);
        let zl = self.clz32(lo);
        let zl32 = self.binc(Bin::Add, zl, 32);
        let hz = self.emit(Op::Eqz(fh));
        let z = self.emit(Op::Select(hz, zl32, zh));
        let z63 = self.binc(Bin::LtU, z, 64);
        let c63 = self.c(63);
        let z = self.emit(Op::Select(z63, z, c63));
        let c11 = self.c(11);
        let lz = self.emit(Op::Select(den, z, c11));
        // mant = f << lz, as halves: lz < 32 or not.
        let s = self.binc(Bin::And, lz, 31);
        // lz is 11 or more: 32 - s is a shift in range whenever lz < 32.
        let c32 = self.c(32);
        let r0 = self.bin(Bin::Sub, c32, s);
        let r = self.binc(Bin::And, r0, 31);
        let a = self.bin(Bin::Shl, fh, s);
        let b = self.bin(Bin::ShrU, lo, r);
        let mh_small = self.bin(Bin::Or, a, b);
        let ml_small = self.bin(Bin::Shl, lo, s);
        let mh_big = self.bin(Bin::Shl, lo, s);
        let small = self.binc(Bin::LtU, lz, 32);
        let zero = self.c(0);
        let mh = self.emit(Op::Select(small, mh_small, mh_big));
        let ml = self.emit(Op::Select(small, ml_small, zero));
        // The exponent: 0 for zero, 15372 - lz for a denormal, 0x7fff for inf and NaN, else
        // exp - 1023 + 16383.
        let fz = self.bin(Bin::Or, fh, lo);
        let is_zero = self.emit(Op::Eqz(fz));
        let base = self.c(16383 + 63 - 1074);
        let ed0 = self.bin(Bin::Sub, base, lz);
        let ed = self.emit(Op::Select(is_zero, zero, ed0));
        let en = self.binc(Bin::Add, exp, 16383 - 1023);
        let top = self.binc(Bin::Eq, exp, 0x7ff);
        let c7fff = self.c(0x7fff);
        let en = self.emit(Op::Select(top, c7fff, en));
        let e80 = self.emit(Op::Select(den, ed, en));
        let se = self.bin(Bin::Or, sign, e80);
        (ml, mh, se)
    }

    /// The leading zeros of a 32-bit value (32 for 0): the bits below the top one smeared
    /// down, then counted.
    fn clz32(&mut self, x: V) -> V {
        let mut v = x;
        for k in [1, 2, 4, 8, 16] {
            let s = self.binc(Bin::ShrU, v, k);
            v = self.bin(Bin::Or, v, s);
        }
        let n = self.emit(Op::Popcnt(v));
        let c32 = self.c(32);
        self.bin(Bin::Sub, c32, n)
    }

    fn set_fcw(&mut self, v: V) {
        self.emit(Op::StoreState(S_FCW, v));
        self.dirty = true;
        self.fcw = Some(v);
    }

    fn x87(&mut self, i: &Instruction, addr: Option<V>) {
        use Code::*;
        self.xmm_used |= X87_USED;
        let sti = |n: u32| i.op_register(n) as u32 - Register::ST0 as u32;
        let a = |s: &mut Self, off: u32| {
            let a = addr.expect("memory operand");
            if off == 0 {
                a
            } else {
                s.binc(Bin::Add, a, off)
            }
        };
        let c = i.code();
        // The m32fp/m64fp operand of a one-operand arithmetic or compare form.
        let mem_src = |s: &mut Self| {
            let a0 = a(s, 0);
            match i.memory_size() {
                MemorySize::Int16 => return FSrc::I32(s.load(2, true, a0)),
                MemorySize::Int32 => return FSrc::I32(s.load(4, false, a0)),
                _ => {}
            }
            if s.f.tc && i.memory_size() == MemorySize::Float64 {
                return FSrc::Mem64(a0);
            }
            let lo = s.load(4, false, a0);
            if i.memory_size() == MemorySize::Float32 {
                FSrc::F32(lo)
            } else {
                let a4 = a(s, 4);
                let hi = s.load(4, false, a4);
                FSrc::F64(lo, hi)
            }
        };
        match i.mnemonic() {
            // st(0) against m32/m64 or st(i) (fcompp, fucompp: st(1)), then 0-2 pops, as
            // runtime interp_isa.rs fpu.
            m @ (Mnemonic::Fcom
            | Mnemonic::Fcomp
            | Mnemonic::Fucom
            | Mnemonic::Fucomp
            | Mnemonic::Fcompp
            | Mnemonic::Fucompp
            | Mnemonic::Ficom
            | Mnemonic::Ficomp
            | Mnemonic::Ftst) => {
                let src = match i.op_count() {
                    // ftst: against +0.0 (interp_isa.rs: st0.partial_cmp(&0.0)).
                    0 if m == Mnemonic::Ftst => {
                        let z = self.c(0);
                        FSrc::F64(z, z)
                    }
                    0 => FSrc::St(1),
                    1 => mem_src(self),
                    _ => FSrc::St(sti(1)),
                };
                let cc = self.emit(Op::X87(X87::Com(src)));
                self.emit(Op::StoreState(S_FCC, cc));
                let pops = match m {
                    Mnemonic::Fcompp | Mnemonic::Fucompp => 2,
                    Mnemonic::Fcomp | Mnemonic::Fucomp | Mnemonic::Ficomp => 1,
                    _ => 0,
                };
                for _ in 0..pops {
                    self.emit(Op::X87(X87::Pop));
                }
                return;
            }
            // irsimd: fcomi, fucomi (p: then a pop): ZF PF CF from st(0) against st(i), OF SF
            // cleared, the rest kept (runtime sse.rs ucomi, as comisd here).
            Mnemonic::Fcomi | Mnemonic::Fcomip | Mnemonic::Fucomi | Mnemonic::Fucomip => {
                let v = self.emit(Op::X87(X87::Comi(sti(1))));
                let f = self.cur_flags();
                let af = if self.af_live_after() { AF } else { 0 };
                let kept = self.binc(Bin::And, f, !(CF | PF | ZF | SF | OF | af));
                self.flags = Some(self.bin(Bin::Or, kept, v));
                self.pending = None;
                self.applied = false;
                if matches!(i.mnemonic(), Mnemonic::Fcomip | Mnemonic::Fucomip) {
                    self.emit(Op::X87(X87::Pop));
                }
                return;
            }
            // irsimd: fcmovcc: st(0) = st(i) when the integer flags' condition holds.
            m @ (Mnemonic::Fcmovb
            | Mnemonic::Fcmovnb
            | Mnemonic::Fcmove
            | Mnemonic::Fcmovne
            | Mnemonic::Fcmovbe
            | Mnemonic::Fcmovnbe
            | Mnemonic::Fcmovu
            | Mnemonic::Fcmovnu) => {
                use ConditionCode as C;
                let cc = match m {
                    Mnemonic::Fcmovb => C::b,
                    Mnemonic::Fcmovnb => C::ae,
                    Mnemonic::Fcmove => C::e,
                    Mnemonic::Fcmovne => C::ne,
                    Mnemonic::Fcmovbe => C::be,
                    Mnemonic::Fcmovnbe => C::a,
                    Mnemonic::Fcmovu => C::p,
                    _ => C::np,
                };
                let t = self.cond(cc);
                self.emit(Op::X87(X87::Cmov(t, sti(1))));
                return;
            }
            // The status word: the condition codes | (top & 7) << 11 (runtime fpu.rs
            // FPU::status), to ax or m16.
            Mnemonic::Fnstsw => {
                let cc = self.emit(Op::LoadState(S_FCC));
                let top = self.emit(Op::LoadState(S_FTOP));
                let t7 = self.binc(Bin::And, top, 7);
                let ts = self.binc(Bin::Shl, t7, 11);
                let sw = self.bin(Bin::Or, cc, ts);
                if c == Fnstsw_AX {
                    self.set_reg(Register::AX, sw);
                } else {
                    let a0 = a(self, 0);
                    self.store(2, a0, sw);
                }
                return;
            }
            _ => {}
        }
        if let Some(op) = fop(i.mnemonic()) {
            // st(0) op m32/m64 (one operand), or st(d) op st(s) with d or s 0.
            let (d, src) = if i.op_count() == 1 {
                (0, mem_src(self))
            } else {
                (sti(0), FSrc::St(sti(1)))
            };
            self.emit(Op::X87(X87::Arith(op, d, src)));
            if matches!(
                i.mnemonic(),
                Mnemonic::Faddp
                    | Mnemonic::Fsubp
                    | Mnemonic::Fsubrp
                    | Mnemonic::Fmulp
                    | Mnemonic::Fdivp
                    | Mnemonic::Fdivrp
            ) {
                self.emit(Op::X87(X87::Pop));
            }
            return;
        }
        match c {
            Fld_m32fp => {
                let a0 = a(self, 0);
                let b = self.load(4, false, a0);
                self.emit(Op::X87(X87::PushF32(b)));
            }
            Fld_m64fp if self.f.tc => {
                let addr = a(self, 0);
                self.emit(Op::X87(X87::LoadF64(addr)));
            }
            Fld_m64fp => {
                let a0 = a(self, 0);
                let lo = self.load(4, false, a0);
                let a4 = a(self, 4);
                let hi = self.load(4, false, a4);
                let hi = self.quiet_hi(lo, hi);
                self.emit(Op::X87(X87::PushF64(lo, hi)));
            }
            Fld_sti => {
                self.emit(Op::X87(X87::PushSt(sti(0))));
            }
            // fldz, fld1: push +0.0 / 1.0 (runtime interp_isa.rs fpu: push(0.0), push(1.0)).
            Fldz | Fld1 => {
                let lo = self.c(0);
                let hi = self.c(if c == Fld1 { 0x3ff0_0000 } else { 0 });
                self.emit(Op::X87(X87::PushF64(lo, hi)));
            }
            // The constants as doubles (runtime interp_isa.rs: push(std::f64::consts::PI) ..).
            Fldpi | Fldl2e | Fldln2 | Fldl2t | Fldlg2 => {
                use std::f64::consts::*;
                let v = match c {
                    Fldpi => PI,
                    Fldl2e => LOG2_E,
                    Fldln2 => LN_2,
                    Fldl2t => LOG2_10,
                    _ => LOG10_2,
                }
                .to_bits();
                let lo = self.c(v as u32);
                let hi = self.c((v >> 32) as u32);
                self.emit(Op::X87(X87::PushF64(lo, hi)));
            }
            Fchs => {
                self.emit(Op::X87(X87::Un(FUn::Chs)));
            }
            Fabs => {
                self.emit(Op::X87(X87::Un(FUn::Abs)));
            }
            Fsqrt => {
                self.emit(Op::X87(X87::Un(FUn::Sqrt)));
            }
            Frndint => {
                self.emit(Op::X87(X87::Un(FUn::Round)));
            }
            Fsin | Fcos => {
                self.emit(Op::X87(X87::Un(if c == Fsin {
                    FUn::Sin
                } else {
                    FUn::Cos
                })));
            }
            // fptan: st(0) = tan st(0), then push 1.0 (runtime interp_isa.rs).
            Fptan => {
                self.emit(Op::X87(X87::Un(FUn::Tan)));
                let lo = self.c(0);
                let hi = self.c(0x3ff0_0000);
                self.emit(Op::X87(X87::PushF64(lo, hi)));
            }
            // fsincos: st(0) = sin x, then push cos x: as a copy of x pushed, sin taken one
            // below it, cos on top.
            Fsincos => {
                self.emit(Op::X87(X87::PushSt(0)));
                self.emit(Op::X87(X87::Un(FUn::Sin)));
                self.emit(Op::X87(X87::Xch(1)));
                self.emit(Op::X87(X87::Un(FUn::Cos)));
            }
            // fpatan: st(1) = atan2(st(1), st(0)), pop.
            Fpatan => {
                self.emit(Op::X87(X87::Patan));
                self.emit(Op::X87(X87::Pop));
            }
            // f2xm1, fscale: st(0) by runtime x87_fns.rs (ir::X87Rt, tc only); fyl2x, fyl2xp1:
            // st(1), then the pop.
            F2xm1 => {
                self.emit(Op::X87(X87::Rt(X87Rt::F2xm1)));
            }
            Fscale => {
                self.emit(Op::X87(X87::Rt(X87Rt::Scale)));
            }
            Fyl2x | Fyl2xp1 => {
                self.emit(Op::X87(X87::Rt(if c == Fyl2x {
                    X87Rt::Yl2x
                } else {
                    X87Rt::Yl2xp1
                })));
                self.emit(Op::X87(X87::Pop));
            }
            // irsimd: fxam, fprem, fprem1: the condition codes to S_FCC (ir::X87::Xam, Prem).
            Fxam => {
                let cc = self.emit(Op::X87(X87::Xam));
                self.emit(Op::StoreState(S_FCC, cc));
            }
            Fprem | Fprem1 => {
                let cc = self.emit(Op::X87(X87::Prem(c == Fprem1)));
                self.emit(Op::StoreState(S_FCC, cc));
            }
            // No exception flags in the model (runtime interp_isa.rs: Fnclex | Fnop => {}).
            Fnclex | Fnop => {}
            Fst_m32fp | Fstp_m32fp => {
                let v = self.emit(Op::X87(X87::St0F32));
                let a0 = a(self, 0);
                self.store(4, a0, v);
            }
            Fst_m64fp | Fstp_m64fp if self.f.tc => {
                let addr = a(self, 0);
                self.emit(Op::X87(X87::StoreF64(addr)));
                self.mem.clear();
                self.stores.push((addr, 8));
            }
            Fst_m64fp | Fstp_m64fp => {
                let lo = self.emit(Op::X87(X87::St0Lo));
                let hi = self.emit(Op::X87(X87::St0Hi));
                let hi = self.quiet_hi(lo, hi);
                let a0 = a(self, 0);
                self.store(4, a0, lo);
                let a4 = a(self, 4);
                self.store(4, a4, hi);
            }
            // fstp1 (d9 d8+i) and fstp8/fstp9 (df d0+i, df d8+i): fstp st(i)'s aliases (iced
            // Fstpnce_sti, Fstp_sti_DFD0, Fstp_sti_DFD8; runtime interp_isa.rs Fstp).
            Fst_sti | Fstp_sti | Fstpnce_sti | Fstp_sti_DFD0 | Fstp_sti_DFD8 => {
                self.emit(Op::X87(X87::SetSt(sti(0))));
            }
            Fstp_m80fp => {
                let (lo, hi, se) = self.st0_f80();
                let a0 = a(self, 0);
                self.store(4, a0, lo);
                let a4 = a(self, 4);
                self.store(4, a4, hi);
                let a8 = a(self, 8);
                self.store(2, a8, se);
            }
            Fild_m16int | Fild_m32int => {
                let a0 = a(self, 0);
                let n = if c == Fild_m16int { 2 } else { 4 };
                // Unsigned at 4 bytes (the same value), so a store forwards.
                let v = self.load(n, n == 2, a0);
                self.emit(Op::X87(X87::PushI32(v)));
            }
            Fild_m64int => {
                let a0 = a(self, 0);
                let lo = self.load(4, false, a0);
                let a4 = a(self, 4);
                let hi = self.load(4, false, a4);
                self.emit(Op::X87(X87::PushI64(lo, hi)));
            }
            Fld_m80fp => {
                let a0 = a(self, 0);
                let lo = self.load(4, false, a0);
                let a4 = a(self, 4);
                let hi = self.load(4, false, a4);
                let a8 = a(self, 8);
                let se = self.load(2, false, a8);
                self.emit(Op::X87(X87::PushF80(lo, hi, se)));
            }
            Fist_m16int | Fistp_m16int => {
                let v = self.emit(Op::X87(X87::St0I16));
                let a0 = a(self, 0);
                self.store(2, a0, v);
            }
            Fist_m32int | Fistp_m32int => {
                let v = self.emit(Op::X87(X87::St0I32));
                let a0 = a(self, 0);
                self.store(4, a0, v);
            }
            Fistp_m64int => {
                let lo = self.emit(Op::X87(X87::St0I64Lo));
                let hi = self.emit(Op::X87(X87::St0I64Hi));
                let a0 = a(self, 0);
                self.store(4, a0, lo);
                let a4 = a(self, 4);
                self.store(4, a4, hi);
            }
            // fxch st(0), st(i): the interpreter's fpu_get/fpu_set of both.
            Fxch_st0_sti | Fxch_st0_sti_DDC8 | Fxch_st0_sti_DFC8 => {
                self.emit(Op::X87(X87::Xch(sti(1))));
            }
            // Read where it's used: a fallback may change it.
            Fldcw_m2byte => {
                let a0 = a(self, 0);
                let v = self.load(2, false, a0);
                // Match FPU::set_control before a subsequent FNSTCW or
                // environment save can observe the guest control word.
                let v = self.binc(Bin::And, v, u32::from(runtime::FPU::CONTROL_WRITABLE));
                let v = self.binc(Bin::Or, v, u32::from(runtime::FPU::CONTROL_FIXED));
                self.set_fcw(v);
            }
            // irsimd: fninit: the control word 0x37f (as fldcw: FPU::set_control), the status
            // word cleared (condition codes included, Intel SDM FNINIT; issue 908), the stack
            // empty (runtime interp_isa.rs).
            Fninit => {
                let v = self.c(0x037f);
                self.set_fcw(v);
                let z = self.c(0);
                self.emit(Op::StoreState(S_FCC, z));
                let e = self.c(8);
                self.emit(Op::StoreState(S_FTOP, e));
                self.mmx_mode = false;
                self.mmx_dirty = 0;
            }
            // irsimd: `ffree st(0)` is a pop and `ffree st(i)` (i > 0) nothing; a fincstp right
            // after `ffree st(0)` is part of that pop (the compiled code has no tags). `step` and
            // `tcfn::form` admit no other fincstp.
            Ffree_sti => {
                if sti(0) == 0 {
                    self.emit(Op::X87(X87::Pop));
                }
            }
            Fincstp => {}
            // ffreep st(i): st(i) freed, then a pop; compiled code has no tags, so the pop.
            Ffreep_sti => {
                self.emit(Op::X87(X87::Pop));
            }
            // fneni, fndisi: the 8087's interrupt mask; a no-op from the 80287 on (the host
            // runs them as such: tc_native_x87_more).
            Fneni | Fndisi => {}
            // fdecstp: TOP - 1 mod 8 (Intel SDM vol. 2A FDECSTP), on the model's top.
            Fdecstp => {
                let top = self.emit(Op::LoadState(S_FTOP));
                let t = self.binc(Bin::Add, top, 7);
                let t = self.binc(Bin::And, t, 7);
                self.emit(Op::StoreState(S_FTOP, t));
            }
            // fxtract, fbld, fbstp: the runtime's, on the state written back (tcir_fpu_image;
            // runtime fpu.rs FPU::fxtract, Context::fbld, fbstp, which the interpreter runs).
            Fxtract => {
                let z = self.c(0);
                self.emit(Op::FpuImage(FpuImage::Xtract, z));
            }
            Fbld_m80bcd | Fbstp_m80bcd => {
                let a0 = a(self, 0);
                let op = if c == Fbld_m80bcd {
                    FpuImage::Bld
                } else {
                    FpuImage::Bstp
                };
                self.emit(Op::FpuImage(op, a0));
                self.mem.clear();
            }
            // irsimd: fisttp: st(0) truncated whatever RC says (the control word's RC set to
            // toward zero around the conversion), the integer indefinite out of range or for a
            // NaN, as fist; then the pop (runtime interp_isa.rs).
            Fisttp_m16int | Fisttp_m32int | Fisttp_m64int => {
                let cw = self.emit(Op::LoadState(S_FCW));
                let t = self.binc(Bin::Or, cw, 0x0c00);
                self.emit(Op::StoreState(S_FCW, t));
                let (lo, hi) = match c {
                    Fisttp_m16int => (self.emit(Op::X87(X87::St0I16)), None),
                    Fisttp_m32int => (self.emit(Op::X87(X87::St0I32)), None),
                    _ => {
                        let lo = self.emit(Op::X87(X87::St0I64Lo));
                        (lo, Some(self.emit(Op::X87(X87::St0I64Hi))))
                    }
                };
                // Before the stores, which may fault.
                self.emit(Op::StoreState(S_FCW, cw));
                let a0 = a(self, 0);
                self.store(if c == Fisttp_m16int { 2 } else { 4 }, a0, lo);
                if let Some(hi) = hi {
                    let a4 = a(self, 4);
                    self.store(4, a4, hi);
                }
                self.emit(Op::X87(X87::Pop));
            }
            Fnstcw_m2byte => {
                let v = self.emit(Op::LoadState(S_FCW));
                let a0 = a(self, 0);
                self.store(2, a0, v);
            }
            // The environment and state images: runtime fpu.rs's, through a helper call as in
            // Rust mode (codegen/fpu.rs; the interpreter's too). The 16-bit operand size forms
            // take the 14/94-byte images. fnsave/fnstenv write memory: what the front end
            // remembers of it goes.
            Fnstenv_m14byte | Fnstenv_m28byte | Fstenv_m14byte | Fstenv_m28byte
            | Fldenv_m14byte | Fldenv_m28byte | Fnsave_m94byte | Fnsave_m108byte
            | Fsave_m94byte | Fsave_m108byte | Frstor_m94byte | Frstor_m108byte => {
                let wide = matches!(i.memory_size().size(), 28 | 108);
                let k = match c {
                    Fnstenv_m14byte | Fnstenv_m28byte | Fstenv_m14byte | Fstenv_m28byte => {
                        FpuImage::Stenv(wide)
                    }
                    Fldenv_m14byte | Fldenv_m28byte => FpuImage::Ldenv(wide),
                    Fnsave_m94byte | Fnsave_m108byte | Fsave_m94byte | Fsave_m108byte => {
                        FpuImage::Save(wide)
                    }
                    _ => FpuImage::Rstor(wide),
                };
                let a0 = a(self, 0);
                if self.mmx_mode && matches!(k, FpuImage::Save(_) | FpuImage::Stenv(_)) {
                    let z = self.c(0);
                    self.emit(Op::FpuImage(FpuImage::MmxSync(self.mmx_dirty), z));
                }
                self.emit(Op::FpuImage(k, a0));
                if matches!(
                    k,
                    FpuImage::Save(_) | FpuImage::Rstor(_) | FpuImage::Ldenv(_)
                ) {
                    self.mmx_mode = false;
                    self.mmx_dirty = 0;
                }
                self.mem.clear();
                // frstor rewrites the eight MMX registers from the image's (runtime fpu.rs
                // load_stack): what the front end holds of them (lanes 32-63) goes (issue 2881).
                if matches!(k, FpuImage::Rstor(_)) {
                    for l in &mut self.xmm[32..] {
                        *l = None;
                    }
                }
            }
            // irsimd: fxsave, fxrstor: the 512-byte image through the same helper (runtime
            // fpu.rs Context::fxsave, fxrstor: x87, MMX, xmm0-7, and MXCSR stored from / restored
            // into `cpu64.mxcsr`). fxrstor rewrites the xmm registers: what the front end holds of
            // them goes.
            Fxsave_m512byte => {
                let a0 = a(self, 0);
                if self.mmx_mode {
                    let z = self.c(0);
                    self.emit(Op::FpuImage(FpuImage::MmxSync(self.mmx_dirty), z));
                }
                self.emit(Op::FpuImage(FpuImage::FxSave, a0));
                self.mem.clear();
            }
            Fxrstor_m512byte => {
                let a0 = a(self, 0);
                self.emit(Op::FpuImage(FpuImage::FxRstor, a0));
                self.mmx_mode = false;
                self.mmx_dirty = 0;
                self.mem.clear();
                self.xmm = [None; 64];
            }
            _ => unreachable!("x87_code admits {c:?}"),
        }
        if matches!(
            c,
            Fstp_m32fp
                | Fstp_m64fp
                | Fstp_m80fp
                | Fstp_sti
                | Fstpnce_sti
                | Fstp_sti_DFD0
                | Fstp_sti_DFD8
                | Fistp_m16int
                | Fistp_m32int
                | Fistp_m64int
        ) {
            self.emit(Op::X87(X87::Pop));
        }
    }

    /// bt, bts, btr, btc (tc only), as Rust mode's codegen/misc.rs and the interpreter run
    /// them: CF = the bit, the other flags kept; then set, cleared or flipped. A register or
    /// immediate offset into a register or memory operand is taken modulo its width; a register
    /// offset into memory is bit-string addressing, signed (a 16-bit register's as an i16),
    /// touching a word of the operand's size (Intel SDM vol. 2A BT: 2 bytes at
    /// addr + (offset >> 4) * 2 with bit offset & 15, or 4 bytes at addr + (offset >> 5) * 4
    /// with bit offset & 31).
    fn bit_test(&mut self, i: &Instruction, addr: Option<V>) {
        let m = i.mnemonic();
        let size = op_size(i, 0);
        let string = i.op0_kind() == OpKind::Memory && i.op1_kind() == OpKind::Register;
        let (at, v, bit) = if string {
            let r = i.op1_register();
            let off = self.get_reg(r);
            let off = if r.is_gpr16() {
                let x = self.binc(Bin::Shl, off, 16);
                self.binc(Bin::ShrS, x, 16)
            } else {
                off
            };
            let (shift, scale, mask) = if size == 2 { (4, 1, 15) } else { (5, 2, 31) };
            let word = self.binc(Bin::ShrS, off, shift);
            let word = self.binc(Bin::Shl, word, scale);
            let at = self.bin(Bin::Add, addr.expect("memory operand"), word);
            let v = self.load(size, false, at);
            (Some(at), v, self.binc(Bin::And, off, mask))
        } else {
            let v = self.read(i, 0, size, addr);
            let n = self.read(i, 1, size, addr);
            (None, v, self.binc(Bin::And, n, size as u32 * 8 - 1))
        };
        let t = self.bin(Bin::ShrU, v, bit);
        let cf = self.binc(Bin::And, t, 1);
        let f = self.cur_flags();
        let f = self.binc(Bin::And, f, !CF);
        let f = self.bin(Bin::Or, f, cf);
        self.flags = Some(f);
        self.pending = None;
        self.applied = false;
        if m == Mnemonic::Bt {
            return;
        }
        let one = self.c(1);
        let b = self.bin(Bin::Shl, one, bit);
        let new = match m {
            Mnemonic::Bts => self.bin(Bin::Or, v, b),
            Mnemonic::Btr => {
                let nb = self.binc(Bin::Xor, b, u32::MAX);
                self.bin(Bin::And, v, nb)
            }
            _ => self.bin(Bin::Xor, v, b),
        };
        match at {
            Some(at) => self.store(size, at, new),
            None => self.write(i, 0, size, addr, new),
        }
    }

    /// bsf, bsr and tzcnt (tc only), as Rust mode's codegen/misc.rs runs them. bsf and bsr: ZF
    /// set for a 0 source and the destination then unchanged, else the lowest (highest) set bit's
    /// index. tzcnt: the trailing zeros, the operand's width for 0; CF set for a 0 source, ZF for
    /// a 0 count. The other flags are kept, as Rust mode keeps them.
    fn bit_scan(&mut self, i: &Instruction, addr: Option<V>) {
        let m = i.mnemonic();
        let size = op_size(i, 0);
        let v = self.read(i, 1, size, addr);
        let zero = self.emit(Op::Eqz(v));
        // The trailing zeros: the bits below the lowest set one, counted (32 for 0).
        let c0 = self.c(0);
        let nv = self.bin(Bin::Sub, c0, v);
        let low = self.bin(Bin::And, v, nv);
        let below = self.binc(Bin::Sub, low, 1);
        let tz = self.emit(Op::Popcnt(below));
        let f = self.cur_flags();
        let (f, new) = if m == Mnemonic::Tzcnt {
            let width = self.c(size as u32 * 8);
            let n = self.emit(Op::Select(zero, width, tz));
            let nz = self.emit(Op::Eqz(n));
            let f = self.binc(Bin::And, f, !(CF | ZF));
            let f = self.bin(Bin::Or, f, zero);
            let z = self.binc(Bin::Shl, nz, 6);
            (self.bin(Bin::Or, f, z), n)
        } else {
            let index = if m == Mnemonic::Bsf {
                tz
            } else {
                let lz = self.clz32(v);
                let c31 = self.c(31);
                self.bin(Bin::Sub, c31, lz)
            };
            let old = self.read(i, 0, size, addr);
            let new = self.emit(Op::Select(zero, old, index));
            let f = self.binc(Bin::And, f, !ZF);
            let z = self.binc(Bin::Shl, zero, 6);
            (self.bin(Bin::Or, f, z), new)
        };
        self.flags = Some(f);
        self.pending = None;
        self.applied = false;
        self.write(i, 0, size, addr, new);
    }

    /// The segment register moves `sreg_code` admits (tc only), as Rust mode's codegen/misc.rs
    /// and the interpreter's misc run them: the selectors are u16s in the runtime CPU's Regs
    /// (`TC_SREGS`), which 32-bit Windows code moves but addresses nothing through. push and pop
    /// move 4 bytes (the selector zero-extended; the popped dword's low half); mov to a 32-bit
    /// register zero-extends, to memory stores 2 bytes; les .. lss load the offset, then the
    /// selector after it (Intel SDM vol. 2 LDS/LES/LFS/LGS/LSS: m16:32, or m16:16 for a 16-bit
    /// register), the register first. Rust mode hands les .. lss to the interpreter (a
    /// translation gap), which runs them so.
    fn sreg(&mut self, i: &Instruction, addr: Option<V>) {
        use Code::*;
        match i.code() {
            Pushd_CS | Pushd_SS | Pushd_DS | Pushd_ES | Pushd_FS | Pushd_GS => {
                let v = self.get_sreg(i.op0_register());
                let esp = self.reg32(Register::ESP);
                let sp = self.binc(Bin::Sub, esp, 4);
                self.store(4, sp, v);
                self.set_reg32(Register::ESP, sp);
            }
            Popd_SS | Popd_DS | Popd_ES | Popd_FS | Popd_GS => {
                let esp = self.reg32(Register::ESP);
                let v = self.load(4, false, esp);
                let sp = self.binc(Bin::Add, esp, 4);
                self.set_reg32(Register::ESP, sp);
                self.set_sreg(i.op0_register(), v);
            }
            Mov_Sreg_r32m16 | Mov_Sreg_rm16 => {
                let v = self.read(i, 1, op_size(i, 1), addr);
                self.set_sreg(i.op0_register(), v);
            }
            Mov_r32m16_Sreg | Mov_rm16_Sreg => {
                let v = self.get_sreg(i.op1_register());
                self.write(i, 0, op_size(i, 0), addr, v);
            }
            _ => {
                let size = op_size(i, 0);
                let a = addr.expect("memory operand");
                let off = self.load(size, false, a);
                let at = self.binc(Bin::Add, a, size as u32);
                let sel = self.load(2, false, at);
                self.write(i, 0, size, addr, off);
                let seg = match i.mnemonic() {
                    Mnemonic::Les => Register::ES,
                    Mnemonic::Lds => Register::DS,
                    Mnemonic::Lfs => Register::FS,
                    Mnemonic::Lgs => Register::GS,
                    _ => Register::SS,
                };
                self.set_sreg(seg, sel);
            }
        }
    }

    /// Segment register `r`'s word in the state (TC_SREGS) and whether it is that word's high
    /// half: Regs' order, cs ds es fs gs ss.
    fn sreg_slot(r: Register) -> (u32, bool) {
        let k = match r {
            Register::CS => 0,
            Register::DS => 1,
            Register::ES => 2,
            Register::FS => 3,
            Register::GS => 4,
            Register::SS => 5,
            _ => unreachable!("segment register {r:?}"),
        };
        (TC_SREGS + 4 * (k / 2), k % 2 == 1)
    }

    /// Segment register `r`'s selector, zero-extended.
    fn get_sreg(&mut self, r: Register) -> V {
        let (off, hi) = Self::sreg_slot(r);
        let w = self.emit(Op::LoadState(off));
        if hi {
            self.binc(Bin::ShrU, w, 16)
        } else {
            self.binc(Bin::And, w, 0xffff)
        }
    }

    /// Segment register `r` = `v`'s low 16 bits; its neighbour in the word is kept.
    fn set_sreg(&mut self, r: Register, v: V) {
        let (off, hi) = Self::sreg_slot(r);
        let w = self.emit(Op::LoadState(off));
        let sel = self.binc(Bin::And, v, 0xffff);
        let new = if hi {
            let keep = self.binc(Bin::And, w, 0xffff);
            let up = self.binc(Bin::Shl, sel, 16);
            self.bin(Bin::Or, keep, up)
        } else {
            let keep = self.binc(Bin::And, w, 0xffff_0000);
            self.bin(Bin::Or, keep, sel)
        };
        self.emit(Op::StoreState(off, new));
    }

    /// The forms `vec_code` admits, as the interpreter runs them (runtime interp_isa.rs mmx,
    /// xmm_int, sse.rs cvt_i32): mm j is vector register 8 + j, two lanes in the state struct.
    /// The interpreter keeps MMX apart from x87 (no tag word), so these touch only the lanes.
    fn vec(&mut self, i: &Instruction, addr: Option<V>) {
        use Code::*;
        let vr = |r: Register| {
            if r.is_mm() {
                8 + (r as u32 - Register::MM0 as u32)
            } else {
                r as u32 - Register::XMM0 as u32
            }
        };
        // Lane l of operand n: a vector register's, or memory's.
        let get = |s: &mut Self, n: u32, l: u32| {
            if i.op_kind(n) == OpKind::Memory {
                let a = addr.expect("memory operand");
                let a = if l == 0 {
                    a
                } else {
                    s.binc(Bin::Add, a, l * 4)
                };
                s.load(4, false, a)
            } else {
                s.xget(vr(i.op_register(n)), l)
            }
        };
        // The destination register's lanes from `vals`; an XMM register's others are zeroed.
        let put = |s: &mut Self, vals: &[V]| {
            let d = vr(i.op0_register());
            let z = s.c(0);
            for l in 0..if d < 8 { 4 } else { 2 } {
                s.xset(d, l, vals.get(l as usize).copied().unwrap_or(z));
            }
        };
        match i.code() {
            Movd_mm_rm32 | Movd_xmm_rm32 => {
                let v = self.read(i, 1, 4, addr);
                put(self, &[v]);
            }
            Movd_rm32_mm | Movd_rm32_xmm => {
                let v = self.xget(vr(i.op1_register()), 0);
                self.write(i, 0, 4, addr, v);
            }
            // movntq: a store as movq's (the hint is no-op in the model).
            Movq_mm_mmm64 | Movq_mmm64_mm | Movq_xmm_xmmm64 | Movq_xmmm64_xmm | Movntq_m64_mm => {
                if i.op1_kind() == OpKind::Memory
                    && let Some(lanes) = self.load64(addr.expect("memory operand"))
                {
                    put(self, &lanes);
                    return;
                }
                let (lo, hi) = (get(self, 1, 0), get(self, 1, 1));
                if i.op0_kind() == OpKind::Memory {
                    let a = addr.expect("memory operand");
                    if self.f.tc {
                        self.store64(a, [lo, hi]);
                        return;
                    }
                    self.store(4, a, lo);
                    let a4 = self.binc(Bin::Add, a, 4);
                    self.store(4, a4, hi);
                    // One code check for the 8 bytes.
                    let n = self.stores.len();
                    self.stores.truncate(n - 2);
                    self.stores.push((a, 8));
                } else {
                    put(self, &[lo, hi]);
                }
            }
            // Dwords to words, signed saturation: the destination's two, then the source's.
            Packssdw_mm_mmm64 => {
                let d = vr(i.op0_register());
                let (d0, d1) = (self.xget(d, 0), self.xget(d, 1));
                let (s0, s1) = (get(self, 1, 0), get(self, 1, 1));
                // tc: whole (ir::Op::Packed), as `packed`'s forms.
                if self.f.tc {
                    let of = self.emit(Op::Packed {
                        op: Packed::PackSD,
                        wide: false,
                        a: [d0, d1, d0, d1],
                        b: [s0, s1, s0, s1],
                    });
                    let hi = self.emit(Op::PackedLane { of, lane: 1 });
                    put(self, &[of, hi]);
                } else {
                    let lo = self.pack16(d0, d1);
                    let hi = self.pack16(s0, s1);
                    put(self, &[lo, hi]);
                }
            }
            // The XMM form: d's four dwords, then the source's (runtime ops/mmx.rs packssdw).
            // tc only.
            Packssdw_xmm_xmmm128 => {
                let d = vr(i.op0_register());
                let dl: Vec<V> = (0..4).map(|l| self.xget(d, l)).collect();
                let sl: Vec<V> = (0..4).map(|l| get(self, 1, l)).collect();
                if self.f.tc {
                    let of = self.emit(Op::Packed {
                        op: Packed::PackSD,
                        wide: true,
                        a: [dl[0], dl[1], dl[2], dl[3]],
                        b: [sl[0], sl[1], sl[2], sl[3]],
                    });
                    let mut r = vec![of];
                    for lane in 1..4 {
                        r.push(self.emit(Op::PackedLane { of, lane }));
                    }
                    put(self, &r);
                } else {
                    let w = [
                        self.pack16(dl[0], dl[1]),
                        self.pack16(dl[2], dl[3]),
                        self.pack16(sl[0], sl[1]),
                        self.pack16(sl[2], sl[3]),
                    ];
                    put(self, &w);
                }
            }
            Cvttps2pi_mm_xmmm64 | Cvtps2pi_mm_xmmm64 => {
                let near = i.code() == Cvtps2pi_mm_xmmm64;
                let (a, b) = (get(self, 1, 0), get(self, 1, 1));
                let (x, y) = (self.cvt(a, near), self.cvt(b, near));
                put(self, &[x, y]);
            }
            // Four singles to dwords (runtime sse.rs cvttps2dq, cvtps2dq). tc only.
            Cvttps2dq_xmm_xmmm128 | Cvtps2dq_xmm_xmmm128 => {
                let near = i.code() == Cvtps2dq_xmm_xmmm128;
                let v: Vec<V> = (0..4).map(|l| get(self, 1, l)).collect();
                if self.f.tc {
                    let b = [v[0], v[1], v[2], v[3]];
                    let of = self.emit(Op::Packed {
                        op: Packed::CvtPs2Dq(near),
                        wide: true,
                        a: b,
                        b,
                    });
                    let mut w = vec![of];
                    for lane in 1..4u8 {
                        w.push(self.emit(Op::PackedLane { of, lane }));
                    }
                    put(self, &w);
                } else {
                    let w: Vec<V> = v.into_iter().map(|a| self.cvt(a, near)).collect();
                    put(self, &w);
                }
            }
            Cvttss2si_r32_xmmm32 | Cvtss2si_r32_xmmm32 => {
                let a = get(self, 1, 0);
                let v = self.cvt(a, i.code() == Cvtss2si_r32_xmmm32);
                self.set_reg(i.op0_register(), v);
            }
            // irsimd: the low qword to mm, and mm to xmm with the high qword cleared (Intel SDM
            // vol. 2B MOVDQ2Q, MOVQ2DQ).
            Movdq2q_mm_xmm | Movq2dq_xmm_mm => {
                let (lo, hi) = (get(self, 1, 0), get(self, 1, 1));
                put(self, &[lo, hi]);
            }
            // irsimd: the bytes the mask selects to [edi] (runtime Context::maskmov), in ds or
            // the prefix's segment: 0-based, or fs's (`ea`).
            Maskmovq_rDI_mm_mm | Maskmovdqu_rDI_xmm_xmm => {
                let n = if i.op1_register().is_mm() { 2 } else { 4 };
                let mut at = self.get_reg(Register::EDI);
                if i.memory_segment() == Register::FS {
                    let fs = self.emit(Op::LoadState(S_FS));
                    at = self.bin(Bin::Add, at, fs);
                }
                for l in 0..n {
                    let addr = self.binc(Bin::Add, at, 4 * l);
                    let val = self.xget(vr(i.op_register(1)), l);
                    let mask = self.xget(vr(i.op_register(2)), l);
                    self.emit(Op::MaskMov { addr, val, mask });
                    // A write behind the forwarding; its code check, as a store's.
                    self.stores.push((addr, 4));
                }
                self.mem.clear();
            }
            // Two dwords to doubles, exact (Intel SDM vol. 2A CVTPI2PD; runtime sse.rs
            // cvtdq2pd).
            Cvtpi2pd_xmm_mmm64 => {
                let (a, b) = (get(self, 1, 0), get(self, 1, 1));
                let d = vr(i.op0_register());
                self.xmm_used |= 1 << d;
                self.emit(Op::Sd(Sd::Arith(SdOp::Mov, d, SdSrc::I32(a))));
                self.emit(Op::Sd(Sd::ArithHi(SdOp::Mov, d, SdSrc::I32(b))));
                for l in 0..4 {
                    self.xmm[(d * 4 + l) as usize] = None;
                }
            }
            // Two doubles to dwords in mm, rounded by MXCSR (nearest: not modelled) or
            // truncated, the integer indefinite out of range (Intel SDM vol. 2A CVTPD2PI,
            // CVTTPD2PI; runtime sse.rs cvtpd2dq, cvttpd2dq).
            Cvtpd2pi_mm_xmmm128 | Cvttpd2pi_mm_xmmm128 => {
                let near = i.code() == Cvtpd2pi_mm_xmmm128;
                let v: Vec<V> = (0..4).map(|l| get(self, 1, l)).collect();
                let w: Vec<V> = (0..2)
                    .map(|q| {
                        let s = SdSrc::Mem(v[2 * q], v[2 * q + 1]);
                        self.emit(Op::Sd(Sd::ToI32(s, near)))
                    })
                    .collect();
                put(self, &w);
            }
            // irsimd: two dwords to singles, to nearest even, in the low half; the high kept
            // (runtime sse.rs cvtpi2ps).
            Cvtpi2ps_xmm_mmm64 => {
                let (a, b) = (get(self, 1, 0), get(self, 1, 1));
                let d = vr(i.op0_register());
                for (l, x) in [a, b].into_iter().enumerate() {
                    let r = self.emit(Op::I32ToF32(x));
                    self.xset(d, l as u32, r);
                }
            }
            // Word imm & 7 (3 for mm), zero-extended (runtime ops/mmx.rs pextrw). tc only.
            Pextrw_r32_mm_imm8 | Pextrw_r32_xmm_imm8 => {
                let k = if i.op1_register().is_mm() { 3 } else { 7 };
                let w = (i.immediate8() & k) as u32;
                let x = get(self, 1, w / 2);
                let v = if w % 2 == 0 {
                    self.binc(Bin::And, x, 0xffff)
                } else {
                    self.binc(Bin::ShrU, x, 16)
                };
                self.set_reg(i.op0_register(), v);
            }
            // The source's low word into word imm & 7, the others kept (ops/mmx.rs pinsrw).
            Pinsrw_mm_r32m16_imm8 | Pinsrw_xmm_r32m16_imm8 => {
                let k = if i.op0_register().is_mm() { 3 } else { 7 };
                let w = (i.immediate8() & k) as u32;
                let d = vr(i.op0_register());
                let v = self.read(i, 1, 2, addr);
                let x = self.xget(d, w / 2);
                let (keep, sh) = if w % 2 == 0 {
                    (0xffff_0000, 0)
                } else {
                    (0xffff, 16)
                };
                let k = self.binc(Bin::And, x, keep);
                let v = self.binc(Bin::And, v, 0xffff);
                let v = if sh == 0 {
                    v
                } else {
                    self.binc(Bin::Shl, v, sh)
                };
                let r = self.bin(Bin::Or, k, v);
                self.xset(d, w / 2, r);
            }
            // tc: the mask as one operation on the register (ir::Packed MaskPs, MaskPd, MaskB),
            // which a back end has an instruction for. pmovmskb is tc's only (`jit_supported`).
            Pmovmskb_r32_mm | Pmovmskb_r32_xmm | Movmskps_r32_xmm | Movmskpd_r32_xmm
                if self.f.tc =>
            {
                let n = if i.op1_register().is_mm() { 2 } else { 4 };
                let x: Vec<V> = (0..n).map(|l| get(self, 1, l)).collect();
                let lanes = [x[0], x[1], x[n as usize - 2], x[n as usize - 1]];
                let op = match i.code() {
                    Movmskps_r32_xmm => Packed::MaskPs,
                    Movmskpd_r32_xmm => Packed::MaskPd,
                    _ => Packed::MaskB,
                };
                let v = self.emit(Op::Packed {
                    op,
                    wide: n == 4,
                    a: lanes,
                    b: lanes,
                });
                self.set_reg(i.op0_register(), v);
            }
            // The JIT, whose back ends have no `Packed`: the sign bits of the singles (lanes 0-3) or
            // doubles (lanes 1, 3) as bits 0-3 / 0-1 (runtime sse.rs movmskps, movmskpd).
            Movmskps_r32_xmm | Movmskpd_r32_xmm => {
                let lanes: &[u32] = if i.code() == Movmskps_r32_xmm {
                    &[0, 1, 2, 3]
                } else {
                    &[1, 3]
                };
                let mut r = None;
                for (b, &l) in lanes.iter().enumerate() {
                    let x = get(self, 1, l);
                    let s = self.binc(Bin::ShrU, x, 31);
                    let s = if b == 0 {
                        s
                    } else {
                        self.binc(Bin::Shl, s, b as u32)
                    };
                    r = Some(match r {
                        None => s,
                        Some(p) => self.bin(Bin::Or, p, s),
                    });
                }
                let v = r.unwrap_or_else(|| self.c(0));
                self.set_reg(i.op0_register(), v);
            }
            c => {
                // The packed forms: every lane of both operands read before the first write
                // (the destination may be the source).
                let d = vr(i.op0_register());
                let n = if d < 8 { 4 } else { 2 };
                // Zeroing a vector register with itself does not read its prior value.
                if matches!(
                    c,
                    Pxor_mm_mmm64 | Pxor_xmm_xmmm128 | Xorps_xmm_xmmm128 | Xorpd_xmm_xmmm128
                ) && i.op1_kind() == OpKind::Register
                    && i.op0_register() == i.op1_register()
                {
                    let z = self.c(0);
                    put(self, &vec![z; n as usize]);
                    return;
                }
                let dl: Vec<V> = if matches!(
                    c,
                    Pshufw_mm_mmm64_imm8
                        | Pshuflw_xmm_xmmm128_imm8
                        | Pshufhw_xmm_xmmm128_imm8
                        | Pshufd_xmm_xmmm128_imm8
                ) {
                    let z = self.c(0);
                    vec![z; n as usize]
                } else {
                    (0..n).map(|l| self.xget(d, l)).collect()
                };
                // punpckl*'s MMX memory form reads 32 bits (runtime interp_isa.rs mget_low).
                let sn = match c {
                    Punpcklbw_mm_mmm32 | Punpcklwd_mm_mmm32 | Punpckldq_mm_mmm32 => 1,
                    _ if i.op_count() == 2 && i.op1_kind() == OpKind::Immediate8 => 0,
                    _ => n,
                };
                let sl = if self.f.tc
                    && sn == 4
                    && i.op1_kind() == OpKind::Memory
                    && i.memory_size().size() == 16
                {
                    self.load128(addr.expect("memory operand"))
                } else if self.f.tc
                    && sn == 2
                    && i.op1_kind() == OpKind::Memory
                    && i.memory_size().size() == 8
                    && let Some(lanes) = self.load64(addr.expect("memory operand"))
                {
                    lanes.to_vec()
                } else {
                    (0..sn).map(|l| get(self, 1, l)).collect()
                };
                let r = self.packed(c, &dl, &sl, i);
                put(self, &r);
            }
        }
    }

    /// The packed forms of `vec_code` (`packed_code`) on the destination's lanes `d` and the
    /// source's `s` (mm: 2, xmm: 4; none for a shift by an immediate, the low one for punpckl*
    /// from MMX memory), as runtime ops/mmx.rs and sse.rs compute them: the result's lanes.
    fn packed(&mut self, c: Code, d: &[V], s: &[V], i: &Instruction) -> Vec<V> {
        use Code::*;
        let n = d.len();
        // Word w of a register's lanes, in the low half / in the high half.
        let wlo = |f: &mut Self, x: &[V], w: usize| {
            if w % 2 == 0 {
                f.binc(Bin::And, x[w / 2], 0xffff)
            } else {
                f.binc(Bin::ShrU, x[w / 2], 16)
            }
        };
        let whi = |f: &mut Self, x: &[V], w: usize| {
            if w % 2 == 0 {
                f.binc(Bin::Shl, x[w / 2], 16)
            } else {
                f.binc(Bin::And, x[w / 2], 0xffff_0000)
            }
        };
        let each = |f: &mut Self, op: &dyn Fn(&mut Self, V, V) -> V| -> Vec<V> {
            (0..n).map(|l| op(f, d[l], s[l])).collect()
        };
        // tc: the whole register's operation at once (ir::Op::Packed), which the x86-64 module
        // (whose lanes LLVM won't pack on its own) keeps in the register. A register with
        // itself stays on the lanes, where it folds (pxor's zero), except for products
        // and variable shifts.
        if self.f.tc {
            let op = match c {
                Por_mm_mmm64 | Por_xmm_xmmm128 | Orps_xmm_xmmm128 | Orpd_xmm_xmmm128 => {
                    Some(Packed::Or)
                }
                Pand_mm_mmm64 | Pand_xmm_xmmm128 | Andps_xmm_xmmm128 | Andpd_xmm_xmmm128 => {
                    Some(Packed::And)
                }
                Pxor_mm_mmm64 | Pxor_xmm_xmmm128 | Xorps_xmm_xmmm128 | Xorpd_xmm_xmmm128 => {
                    Some(Packed::Xor)
                }
                Pandn_mm_mmm64 | Pandn_xmm_xmmm128 | Andnps_xmm_xmmm128 | Andnpd_xmm_xmmm128 => {
                    Some(Packed::AndN)
                }
                Pmullw_mm_mmm64 | Pmullw_xmm_xmmm128 => Some(Packed::MulLW),
                Pmulhw_mm_mmm64 | Pmulhw_xmm_xmmm128 => Some(Packed::MulHW),
                Pmulhuw_mm_mmm64 | Pmulhuw_xmm_xmmm128 => Some(Packed::MulHUW),
                Paddd_mm_mmm64 | Paddd_xmm_xmmm128 => Some(Packed::AddD),
                Psubd_mm_mmm64 | Psubd_xmm_xmmm128 => Some(Packed::SubD),
                Psllq_mm_mmm64 | Psllq_xmm_xmmm128 => Some(Packed::ShlQ),
                Psrlq_mm_mmm64 | Psrlq_xmm_xmmm128 => Some(Packed::ShrQ),
                // The word, dword and qword forms that are shifts and masks on the lanes
                // below: whole, a chain of them with the forms above and `packed_moves`'s
                // stays in a vector register.
                Paddw_mm_mmm64 | Paddw_xmm_xmmm128 => Some(Packed::AddW),
                Psubw_mm_mmm64 | Psubw_xmm_xmmm128 => Some(Packed::SubW),
                Paddsw_mm_mmm64 | Paddsw_xmm_xmmm128 => Some(Packed::AddSW),
                Psubsw_mm_mmm64 | Psubsw_xmm_xmmm128 => Some(Packed::SubSW),
                Psubusw_mm_mmm64 | Psubusw_xmm_xmmm128 => Some(Packed::SubUW),
                Pmaxsw_mm_mmm64 | Pmaxsw_xmm_xmmm128 => Some(Packed::MaxSW),
                Pminsw_mm_mmm64 | Pminsw_xmm_xmmm128 => Some(Packed::MinSW),
                Psllw_mm_mmm64 | Psllw_xmm_xmmm128 => Some(Packed::ShlW),
                Psrlw_mm_mmm64 | Psrlw_xmm_xmmm128 => Some(Packed::ShrW),
                Psraw_mm_mmm64 | Psraw_xmm_xmmm128 => Some(Packed::SarW),
                Pslld_mm_mmm64 | Pslld_xmm_xmmm128 => Some(Packed::ShlD),
                Psrld_mm_mmm64 | Psrld_xmm_xmmm128 => Some(Packed::ShrD),
                Psrad_mm_mmm64 | Psrad_xmm_xmmm128 => Some(Packed::SarD),
                Pcmpeqd_mm_mmm64 | Pcmpeqd_xmm_xmmm128 => Some(Packed::EqD),
                Pcmpgtd_mm_mmm64 | Pcmpgtd_xmm_xmmm128 => Some(Packed::GtD),
                Paddq_mm_mmm64 | Paddq_xmm_xmmm128 => Some(Packed::AddQ),
                Psubq_mm_mmm64 | Psubq_xmm_xmmm128 => Some(Packed::SubQ),
                _ => None,
            };
            // A register with itself: on the lanes whatever is a constant or the register
            // there (pxor, psubw, pcmpeqd, pand ..).
            let op = op.filter(|o| {
                d != s
                    || matches!(
                        o,
                        Packed::MulLW
                            | Packed::MulHW
                            | Packed::MulHUW
                            | Packed::ShlQ
                            | Packed::ShrQ
                            | Packed::AddW
                            | Packed::AddSW
                            | Packed::ShlW
                            | Packed::ShrW
                            | Packed::SarW
                            | Packed::ShlD
                            | Packed::ShrD
                            | Packed::SarD
                            | Packed::AddQ
                    )
            });
            if let Some(op) = op {
                let four = |x: &[V]| [x[0], x[1], x[n - 2], x[n - 1]];
                let of = self.emit(Op::Packed {
                    op,
                    wide: n == 4,
                    a: four(d),
                    b: four(s),
                });
                let mut r = vec![of];
                for lane in 1..n as u8 {
                    r.push(self.emit(Op::PackedLane { of, lane }));
                }
                return r;
            }
        }
        match c {
            Por_mm_mmm64 | Por_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Or, a, b)),
            Pand_mm_mmm64 | Pand_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::And, a, b)),
            Pxor_mm_mmm64 | Pxor_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Xor, a, b)),
            Paddd_mm_mmm64 | Paddd_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Add, a, b)),
            Psubd_mm_mmm64 | Psubd_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Sub, a, b)),
            // Two words per lane, wrapping: the high words' sum drops its carry out.
            Paddw_mm_mmm64 | Paddw_xmm_xmmm128 | Psubw_mm_mmm64 | Psubw_xmm_xmmm128 => {
                let op = if matches!(c, Paddw_mm_mmm64 | Paddw_xmm_xmmm128) {
                    Bin::Add
                } else {
                    Bin::Sub
                };
                each(self, &|f, a, b| {
                    let (ah, bh) = (
                        f.binc(Bin::And, a, 0xffff_0000),
                        f.binc(Bin::And, b, 0xffff_0000),
                    );
                    let hi = f.bin(op, ah, bh);
                    let lo = f.bin(op, a, b);
                    let lo = f.binc(Bin::And, lo, 0xffff);
                    f.bin(Bin::Or, hi, lo)
                })
            }
            // Signed words, saturating at -0x8000 and 0x7fff: each pair sign-extended, so the sum
            // or difference can't overflow 32 bits, then clamped (`sat16`).
            Paddsw_mm_mmm64 | Paddsw_xmm_xmmm128 | Psubsw_mm_mmm64 | Psubsw_xmm_xmmm128 => {
                let op = if matches!(c, Paddsw_mm_mmm64 | Paddsw_xmm_xmmm128) {
                    Bin::Add
                } else {
                    Bin::Sub
                };
                each(self, &|f, a, b| {
                    let (al, bl) = (f.binc(Bin::Shl, a, 16), f.binc(Bin::Shl, b, 16));
                    let (al, bl) = (f.binc(Bin::ShrS, al, 16), f.binc(Bin::ShrS, bl, 16));
                    let lo = f.bin(op, al, bl);
                    let lo = f.sat16(lo);
                    let (ah, bh) = (f.binc(Bin::ShrS, a, 16), f.binc(Bin::ShrS, b, 16));
                    let hi = f.bin(op, ah, bh);
                    let hi = f.sat16(hi);
                    let hi = f.binc(Bin::Shl, hi, 16);
                    f.bin(Bin::Or, hi, lo)
                })
            }
            // Unsigned words, saturating at 0.
            Psubusw_mm_mmm64 | Psubusw_xmm_xmmm128 => each(self, &|f, a, b| {
                let sat = |f: &mut Self, x: V, y: V| {
                    let z = f.c(0);
                    let gt = f.bin(Bin::GtU, x, y);
                    let v = f.bin(Bin::Sub, x, y);
                    f.emit(Op::Select(gt, v, z))
                };
                let (al, bl) = (f.binc(Bin::And, a, 0xffff), f.binc(Bin::And, b, 0xffff));
                let lo = sat(f, al, bl);
                let (ah, bh) = (f.binc(Bin::ShrU, a, 16), f.binc(Bin::ShrU, b, 16));
                let hi = sat(f, ah, bh);
                let hi = f.binc(Bin::Shl, hi, 16);
                f.bin(Bin::Or, hi, lo)
            }),
            // andps/andpd/andnps/andnpd/orps/orpd/xorps/xorpd are pand/pandn/por/pxor on the
            // bits (runtime interp_isa.rs: one arm); pandn is !d & s.
            Andps_xmm_xmmm128 | Andpd_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::And, a, b)),
            Orps_xmm_xmmm128 | Orpd_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Or, a, b)),
            Xorps_xmm_xmmm128 | Xorpd_xmm_xmmm128 => each(self, &|f, a, b| f.bin(Bin::Xor, a, b)),
            Pandn_mm_mmm64 | Pandn_xmm_xmmm128 | Andnps_xmm_xmmm128 | Andnpd_xmm_xmmm128 => {
                each(self, &|f, a, b| {
                    let na = f.binc(Bin::Xor, a, u32::MAX);
                    f.bin(Bin::And, na, b)
                })
            }
            // Words, low 16 bits of the product (pmullw), or the high 16 of the signed
            // (pmulhw) or unsigned (pmulhuw) one (SDM vol. 2B PMULLW, PMULHW, PMULHUW; the
            // interpreter's are the host's _mm_mullo/_mm_mulhi/_mm_mulhi_epu16, ops/mmx.rs).
            // A 16x16 product fits 32 bits, so each word's is one Mul of the word pair.
            Pmullw_mm_mmm64 | Pmullw_xmm_xmmm128 => each(self, &|f, a, b| {
                // (ah << 16) * bh keeps ah * bh's low 16 bits in the high word.
                let ah = f.binc(Bin::And, a, 0xffff_0000);
                let bh = f.binc(Bin::ShrU, b, 16);
                let hi = f.bin(Bin::Mul, ah, bh);
                let lo = f.bin(Bin::Mul, a, b);
                let lo = f.binc(Bin::And, lo, 0xffff);
                f.bin(Bin::Or, hi, lo)
            }),
            Pmulhw_mm_mmm64 | Pmulhw_xmm_xmmm128 | Pmulhuw_mm_mmm64 | Pmulhuw_xmm_xmmm128 => {
                let signed = matches!(c, Pmulhw_mm_mmm64 | Pmulhw_xmm_xmmm128);
                each(self, &|f, a, b| {
                    let (al, bl, ah, bh) = if signed {
                        (
                            f.sext(a, 2),
                            f.sext(b, 2),
                            f.binc(Bin::ShrS, a, 16),
                            f.binc(Bin::ShrS, b, 16),
                        )
                    } else {
                        (
                            f.binc(Bin::And, a, 0xffff),
                            f.binc(Bin::And, b, 0xffff),
                            f.binc(Bin::ShrU, a, 16),
                            f.binc(Bin::ShrU, b, 16),
                        )
                    };
                    let pl = f.bin(Bin::Mul, al, bl);
                    let lo = f.binc(Bin::ShrU, pl, 16);
                    let ph = f.bin(Bin::Mul, ah, bh);
                    let hi = f.binc(Bin::And, ph, 0xffff_0000);
                    f.bin(Bin::Or, hi, lo)
                })
            }
            // Word shifts by an immediate: past 15 the logical ones give 0 and psraw the sign.
            Psllw_mm_imm8 | Psllw_xmm_imm8 | Psrlw_mm_imm8 | Psrlw_xmm_imm8 | Psraw_mm_imm8
            | Psraw_xmm_imm8 => {
                let k = i.immediate8() as u32;
                let op = match c {
                    Psllw_mm_imm8 | Psllw_xmm_imm8 => Bin::Shl,
                    Psrlw_mm_imm8 | Psrlw_xmm_imm8 => Bin::ShrU,
                    _ => Bin::ShrS,
                };
                if k > 15 && op != Bin::ShrS {
                    let z = self.c(0);
                    vec![z; n]
                } else if self.f.tc && k != 0 {
                    let whole = match op {
                        Bin::Shl => Packed::ShlW,
                        Bin::ShrU => Packed::ShrW,
                        _ => Packed::SarW,
                    };
                    self.packed_by(whole, d, k.min(15))
                } else {
                    let kv = self.c(k.min(15));
                    d.iter().map(|&x| self.wshift(op, x, kv)).collect()
                }
            }
            // By the source's low 64 bits: 16 or more (any high bit) as for an immediate.
            Psllw_mm_mmm64 | Psllw_xmm_xmmm128 | Psrlw_mm_mmm64 | Psrlw_xmm_xmmm128
            | Psraw_mm_mmm64 | Psraw_xmm_xmmm128 => {
                let op = match c {
                    Psllw_mm_mmm64 | Psllw_xmm_xmmm128 => Bin::Shl,
                    Psrlw_mm_mmm64 | Psrlw_xmm_xmmm128 => Bin::ShrU,
                    _ => Bin::ShrS,
                };
                let hi = self.binc(Bin::Ne, s[1], 0);
                let over = self.binc(Bin::GtU, s[0], 15);
                let big = self.bin(Bin::Or, hi, over);
                let k15 = self.c(15);
                let k = self.emit(Op::Select(big, k15, s[0]));
                if op == Bin::ShrS {
                    d.iter().map(|&x| self.wshift(op, x, k)).collect()
                } else {
                    let z = self.c(0);
                    d.iter()
                        .map(|&x| {
                            let v = self.wshift(op, x, k);
                            self.emit(Op::Select(big, z, v))
                        })
                        .collect()
                }
            }
            // Lane l from the source's lane (imm >> 2l) & 3 (ops/mmx.rs pshufd). tc only.
            Pshufd_xmm_xmmm128_imm8 => {
                let imm = i.immediate8() as usize;
                (0..n).map(|l| s[(imm >> (2 * l)) & 3]).collect()
            }
            // All ones where the dwords are equal, else 0.
            Pcmpeqd_mm_mmm64 | Pcmpeqd_xmm_xmmm128 => each(self, &|f, a, b| {
                let c = f.bin(Bin::Eq, a, b);
                let z = f.c(0);
                f.bin(Bin::Sub, z, c)
            }),
            // Each qword (lane pair) wrapping, the low half's carry or borrow into the high.
            Paddq_mm_mmm64 | Paddq_xmm_xmmm128 | Psubq_mm_mmm64 | Psubq_xmm_xmmm128 => {
                let add = matches!(c, Paddq_mm_mmm64 | Paddq_xmm_xmmm128);
                let mut r = Vec::with_capacity(n);
                for q in 0..n / 2 {
                    let (a0, a1, b0, b1) = (d[2 * q], d[2 * q + 1], s[2 * q], s[2 * q + 1]);
                    let (lo, cy) = if add {
                        let lo = self.bin(Bin::Add, a0, b0);
                        (lo, self.bin(Bin::LtU, lo, a0))
                    } else {
                        (self.bin(Bin::Sub, a0, b0), self.bin(Bin::LtU, a0, b0))
                    };
                    let op = if add { Bin::Add } else { Bin::Sub };
                    let hi = self.bin(op, a1, b1);
                    let hi = self.bin(op, hi, cy);
                    r.extend([lo, hi]);
                }
                r
            }
            // Signed words, the greater (pmaxsw) or lesser (pminsw) of each pair.
            Pmaxsw_mm_mmm64 | Pmaxsw_xmm_xmmm128 | Pminsw_mm_mmm64 | Pminsw_xmm_xmmm128 => {
                let cmp = if matches!(c, Pmaxsw_mm_mmm64 | Pmaxsw_xmm_xmmm128) {
                    Bin::GtS
                } else {
                    Bin::LtS
                };
                each(self, &|f, a, b| {
                    let (al, bl) = (f.binc(Bin::Shl, a, 16), f.binc(Bin::Shl, b, 16));
                    let (al, bl) = (f.binc(Bin::ShrS, al, 16), f.binc(Bin::ShrS, bl, 16));
                    let cl = f.bin(cmp, al, bl);
                    let lo = f.emit(Op::Select(cl, al, bl));
                    let lo = f.binc(Bin::And, lo, 0xffff);
                    let (ah, bh) = (f.binc(Bin::ShrS, a, 16), f.binc(Bin::ShrS, b, 16));
                    let ch = f.bin(cmp, ah, bh);
                    let hi = f.emit(Op::Select(ch, ah, bh));
                    let hi = f.binc(Bin::Shl, hi, 16);
                    f.bin(Bin::Or, hi, lo)
                })
            }
            // Each qword (lane pair lo, hi) by an immediate: past 63, 0 (runtime ops/mmx.rs psllq,
            // psrlq).
            Psllq_mm_imm8 | Psllq_xmm_imm8 | Psrlq_mm_imm8 | Psrlq_xmm_imm8 => {
                let k = i.immediate8() as u32;
                let left = matches!(c, Psllq_mm_imm8 | Psllq_xmm_imm8);
                // tc: whole, but for the counts that only move or clear lanes.
                if self.f.tc && !matches!(k, 0 | 32 | 64..) {
                    let whole = if left { Packed::ShlQ } else { Packed::ShrQ };
                    return self.packed_by(whole, d, k);
                }
                let mut r = Vec::with_capacity(n);
                for q in 0..n / 2 {
                    let (lo, hi) = (d[2 * q], d[2 * q + 1]);
                    let z = self.c(0);
                    let (l, h) = match (left, k) {
                        (_, 0) => (lo, hi),
                        (_, 64..) => (z, z),
                        (true, 32) => (z, lo),
                        (false, 32) => (hi, z),
                        (true, 33..) => (z, self.binc(Bin::Shl, lo, k - 32)),
                        (false, 33..) => (self.binc(Bin::ShrU, hi, k - 32), z),
                        (true, _) => {
                            let h = self.binc(Bin::Shl, hi, k);
                            let cy = self.binc(Bin::ShrU, lo, 32 - k);
                            (self.binc(Bin::Shl, lo, k), self.bin(Bin::Or, h, cy))
                        }
                        (false, _) => {
                            let l = self.binc(Bin::ShrU, lo, k);
                            let cy = self.binc(Bin::Shl, hi, 32 - k);
                            (self.bin(Bin::Or, l, cy), self.binc(Bin::ShrU, hi, k))
                        }
                    };
                    r.extend([l, h]);
                }
                r
            }
            // By the source's low qword: 64 or more (any high bit) gives 0. With m = count & 31,
            // the bits crossing halves are (x >> 1) >> (31 - m), never a shift by 32.
            Psllq_mm_mmm64 | Psllq_xmm_xmmm128 | Psrlq_mm_mmm64 | Psrlq_xmm_xmmm128 => {
                let left = matches!(c, Psllq_mm_mmm64 | Psllq_xmm_xmmm128);
                let hi = self.binc(Bin::Ne, s[1], 0);
                let over = self.binc(Bin::GtU, s[0], 63);
                let big = self.bin(Bin::Or, hi, over);
                let ge32 = self.binc(Bin::And, s[0], 32);
                let out = self.bin(Bin::Or, big, ge32);
                let m = self.binc(Bin::And, s[0], 31);
                let back = self.binc(Bin::Xor, m, 31);
                let z = self.c(0);
                let mut r = Vec::with_capacity(n);
                for q in 0..n / 2 {
                    let (lo, hi) = (d[2 * q], d[2 * q + 1]);
                    // `near`: the half the crossing bits leave (`from`), shifted alone; `far`:
                    // the other half shifted, with them in.
                    let (from, to) = if left { (lo, hi) } else { (hi, lo) };
                    let (sh, un) = if left {
                        (Bin::Shl, Bin::ShrU)
                    } else {
                        (Bin::ShrU, Bin::Shl)
                    };
                    let near = self.bin(sh, from, m);
                    let cy = self.binc(un, from, 1);
                    let cy = self.bin(un, cy, back);
                    let far = self.bin(sh, to, m);
                    let far = self.bin(Bin::Or, far, cy);
                    // ge32: `from`'s half gets 0, the other `near`.
                    let a = self.emit(Op::Select(out, z, near));
                    let b = self.emit(Op::Select(ge32, near, far));
                    let b = self.emit(Op::Select(big, z, b));
                    r.extend(if left { [a, b] } else { [b, a] });
                }
                r
            }
            // By an immediate: past 31 the logical shifts give 0 and psrad the sign.
            Pslld_mm_imm8 | Pslld_xmm_imm8 | Psrld_mm_imm8 | Psrld_xmm_imm8 | Psrad_mm_imm8
            | Psrad_xmm_imm8 => {
                let k = i.immediate8() as u32;
                let (op, k) = match c {
                    Pslld_mm_imm8 | Pslld_xmm_imm8 => (Bin::Shl, k),
                    Psrld_mm_imm8 | Psrld_xmm_imm8 => (Bin::ShrU, k),
                    _ => (Bin::ShrS, k.min(31)),
                };
                if k > 31 {
                    let z = self.c(0);
                    vec![z; n]
                } else if self.f.tc && k != 0 {
                    let whole = match op {
                        Bin::Shl => Packed::ShlD,
                        Bin::ShrU => Packed::ShrD,
                        _ => Packed::SarD,
                    };
                    self.packed_by(whole, d, k)
                } else {
                    d.iter().map(|&x| self.binc(op, x, k)).collect()
                }
            }
            // By the source's low 64 bits: 32 or more (any high bit) as for an immediate.
            _ => {
                let (op, count) = match c {
                    Pslld_mm_mmm64 | Pslld_xmm_xmmm128 => (Bin::Shl, true),
                    Psrld_mm_mmm64 | Psrld_xmm_xmmm128 => (Bin::ShrU, true),
                    Psrad_mm_mmm64 | Psrad_xmm_xmmm128 => (Bin::ShrS, true),
                    _ => (Bin::Add, false),
                };
                if count {
                    let hi = self.binc(Bin::Ne, s[1], 0);
                    let over = self.binc(Bin::GtU, s[0], 31);
                    let big = self.bin(Bin::Or, hi, over);
                    if op == Bin::ShrS {
                        let k31 = self.c(31);
                        let k = self.emit(Op::Select(big, k31, s[0]));
                        d.iter().map(|&x| self.bin(op, x, k)).collect()
                    } else {
                        let z = self.c(0);
                        d.iter()
                            .map(|&x| {
                                let v = self.bin(op, x, s[0]);
                                self.emit(Op::Select(big, z, v))
                            })
                            .collect()
                    }
                } else {
                    self.packed_moves(c, d, s, i, &wlo, &whi)
                }
            }
        }
    }

    /// tc: a shift of ir::Packed (ShlW .. SarD, ShlQ, ShrQ) of the lanes `d` by the count `k`
    /// of an immediate form, which the caller has brought into the form's range.
    fn packed_by(&mut self, op: Packed, d: &[V], k: u32) -> Vec<V> {
        let n = d.len();
        let (kv, z) = (self.c(k), self.c(0));
        let of = self.emit(Op::Packed {
            op,
            wide: n == 4,
            a: [d[0], d[1], d[n - 2], d[n - 1]],
            b: [kv, z, z, z],
        });
        let mut r = vec![of];
        for lane in 1..n as u8 {
            r.push(self.emit(Op::PackedLane { of, lane }));
        }
        r
    }

    /// `packed`'s lane moves (unpacks, shufps) and single arithmetic.
    fn packed_moves(
        &mut self,
        c: Code,
        d: &[V],
        s: &[V],
        i: &Instruction,
        wlo: &dyn Fn(&mut Self, &[V], usize) -> V,
        whi: &dyn Fn(&mut Self, &[V], usize) -> V,
    ) -> Vec<V> {
        use Code::*;
        let n = d.len();
        // irsimd: a form on LLVM vectors (ir::Op::Packed).
        let pk = |f: &mut Self, op: Packed| -> Vec<V> {
            let four = |x: &[V]| [x[0], x[1], x[n - 2], x[n - 1]];
            let of = f.emit(Op::Packed {
                op,
                wide: n == 4,
                a: four(d),
                b: four(s),
            });
            let mut r = vec![of];
            for lane in 1..n as u8 {
                r.push(f.emit(Op::PackedLane { of, lane }));
            }
            r
        };
        // tc: one shuffle of the two registers (ir::Packed::UnpackB, UnpackW). The MMX low
        // forms read 32 bits of their source, register or memory: its upper lane, which the
        // low shuffle doesn't select, is given as 0, and a memory source's load stays 32 bits.
        if self.f.tc {
            let op = match c {
                Punpcklbw_mm_mmm32 | Punpcklbw_xmm_xmmm128 => Some(Packed::UnpackB(false)),
                Punpckhbw_mm_mmm64 | Punpckhbw_xmm_xmmm128 => Some(Packed::UnpackB(true)),
                Punpcklwd_mm_mmm32 | Punpcklwd_xmm_xmmm128 => Some(Packed::UnpackW(false)),
                Punpckhwd_mm_mmm64 | Punpckhwd_xmm_xmmm128 => Some(Packed::UnpackW(true)),
                _ => None,
            };
            if let Some(op) = op {
                if s.len() == n {
                    return pk(self, op);
                }
                if let (2, &[low], Packed::UnpackB(false) | Packed::UnpackW(false)) = (n, s, op) {
                    let z = self.c(0);
                    let of = self.emit(Op::Packed {
                        op,
                        wide: false,
                        a: [d[0], d[1], d[0], d[1]],
                        b: [low, z, low, z],
                    });
                    return vec![of, self.emit(Op::PackedLane { of, lane: 1 })];
                }
            }
        }
        match c {
            // Words of the low (high) half interleaved: d, s, d, s.
            Punpcklwd_mm_mmm32
            | Punpcklwd_xmm_xmmm128
            | Punpckhwd_mm_mmm64
            | Punpckhwd_xmm_xmmm128 => {
                let base = if matches!(c, Punpckhwd_mm_mmm64 | Punpckhwd_xmm_xmmm128) {
                    n
                } else {
                    0
                };
                (0..n)
                    .map(|k| {
                        let lo = wlo(self, d, base + k);
                        let hi = whi(self, s, base + k);
                        self.bin(Bin::Or, lo, hi)
                    })
                    .collect()
            }
            // Bytes of the low (high) half interleaved: d, s, d, s.
            Punpcklbw_mm_mmm32
            | Punpcklbw_xmm_xmmm128
            | Punpckhbw_mm_mmm64
            | Punpckhbw_xmm_xmmm128 => {
                let base = if matches!(c, Punpckhbw_mm_mmm64 | Punpckhbw_xmm_xmmm128) {
                    2 * n
                } else {
                    0
                };
                // Byte b of x, moved to byte `to` of a lane.
                let byte = |f: &mut Self, x: &[V], b: usize, to: usize| {
                    let v = x[b / 4];
                    let v = match (b % 4) as i32 - to as i32 {
                        0 => v,
                        k if k > 0 => f.binc(Bin::ShrU, v, 8 * k as u32),
                        k => f.binc(Bin::Shl, v, 8 * (-k) as u32),
                    };
                    f.binc(Bin::And, v, 0xff << (8 * to))
                };
                (0..n)
                    .map(|l| {
                        let b = base + 2 * l;
                        let parts = [
                            byte(self, d, b, 0),
                            byte(self, s, b, 1),
                            byte(self, d, b + 1, 2),
                            byte(self, s, b + 1, 3),
                        ];
                        let x = self.bin(Bin::Or, parts[0], parts[1]);
                        let y = self.bin(Bin::Or, parts[2], parts[3]);
                        self.bin(Bin::Or, x, y)
                    })
                    .collect()
            }
            // Dwords of the low (high) half interleaved.
            Punpckldq_mm_mmm32
            | Punpckldq_xmm_xmmm128
            | Punpckhdq_mm_mmm64
            | Punpckhdq_xmm_xmmm128 => {
                let base = if matches!(c, Punpckhdq_mm_mmm64 | Punpckhdq_xmm_xmmm128) {
                    n / 2
                } else {
                    0
                };
                (0..n).map(|k| [d, s][k % 2][base + k / 2]).collect()
            }
            Shufps_xmm_xmmm128_imm8 => {
                let m = i.immediate8() as usize;
                vec![d[m & 3], d[m >> 2 & 3], s[m >> 4 & 3], s[m >> 6 & 3]]
            }
            // Keep all four lanes together for tc, including the x86 NaN check.
            Addps_xmm_xmmm128 if self.f.tc => pk(self, Packed::AddPs),
            Subps_xmm_xmmm128 if self.f.tc => pk(self, Packed::SubPs),
            Mulps_xmm_xmmm128 if self.f.tc => pk(self, Packed::MulPs),
            Divps_xmm_xmmm128 if self.f.tc => pk(self, Packed::DivPs),
            Sqrtps_xmm_xmmm128 if self.f.tc => pk(self, Packed::SqrtPs),
            // Bin::FAdd..: x86's NaN per lane, as the interpreter's (issue 2278).
            Addps_xmm_xmmm128 | Subps_xmm_xmmm128 | Mulps_xmm_xmmm128 | Divps_xmm_xmmm128 => {
                let op = match c {
                    Addps_xmm_xmmm128 => Bin::FAdd,
                    Subps_xmm_xmmm128 => Bin::FSub,
                    // irsimd: divps.
                    Divps_xmm_xmmm128 => Bin::FDiv,
                    _ => Bin::FMul,
                };
                // Not `bin`: no integer folding.
                (0..n).map(|l| self.emit(Op::Bin(op, d[l], s[l]))).collect()
            }
            // irsimd: sqrtps, each of the source's lanes (ir::Op::F32Sqrt).
            Sqrtps_xmm_xmmm128 => (0..n).map(|l| self.emit(Op::F32Sqrt(s[l]))).collect(),
            Paddb_mm_mmm64 | Paddb_xmm_xmmm128 => pk(self, Packed::AddB),
            Psubb_mm_mmm64 | Psubb_xmm_xmmm128 => pk(self, Packed::SubB),
            Paddsb_mm_mmm64 | Paddsb_xmm_xmmm128 => pk(self, Packed::AddSB),
            Psubsb_mm_mmm64 | Psubsb_xmm_xmmm128 => pk(self, Packed::SubSB),
            Paddusb_mm_mmm64 | Paddusb_xmm_xmmm128 => pk(self, Packed::AddUB),
            Psubusb_mm_mmm64 | Psubusb_xmm_xmmm128 => pk(self, Packed::SubUB),
            Paddusw_mm_mmm64 | Paddusw_xmm_xmmm128 => pk(self, Packed::AddUW),
            Pavgb_mm_mmm64 | Pavgb_xmm_xmmm128 => pk(self, Packed::AvgB),
            Pavgw_mm_mmm64 | Pavgw_xmm_xmmm128 => pk(self, Packed::AvgW),
            Pminub_mm_mmm64 | Pminub_xmm_xmmm128 => pk(self, Packed::MinUB),
            Pmaxub_mm_mmm64 | Pmaxub_xmm_xmmm128 => pk(self, Packed::MaxUB),
            Pcmpeqb_mm_mmm64 | Pcmpeqb_xmm_xmmm128 => pk(self, Packed::EqB),
            Pcmpeqw_mm_mmm64 | Pcmpeqw_xmm_xmmm128 => pk(self, Packed::EqW),
            Pcmpgtb_mm_mmm64 | Pcmpgtb_xmm_xmmm128 => pk(self, Packed::GtB),
            Pcmpgtw_mm_mmm64 | Pcmpgtw_xmm_xmmm128 => pk(self, Packed::GtW),
            Packsswb_mm_mmm64 | Packsswb_xmm_xmmm128 => pk(self, Packed::PackSS),
            Packuswb_mm_mmm64 | Packuswb_xmm_xmmm128 => pk(self, Packed::PackUS),
            Pmaddwd_mm_mmm64 | Pmaddwd_xmm_xmmm128 => pk(self, Packed::MaddW),
            Psadbw_mm_mmm64 | Psadbw_xmm_xmmm128 => pk(self, Packed::SadB),
            // irsimd: signed dwords, all ones where greater.
            Pcmpgtd_mm_mmm64 | Pcmpgtd_xmm_xmmm128 => (0..n)
                .map(|l| {
                    let c = self.bin(Bin::GtS, d[l], s[l]);
                    let z = self.c(0);
                    self.bin(Bin::Sub, z, c)
                })
                .collect(),
            // irsimd: each qword's low dwords, their unsigned 64-bit product.
            Pmuludq_mm_mmm64 | Pmuludq_xmm_xmmm128 => (0..n)
                .map(|l| {
                    let op = if l % 2 == 0 { Bin::Mul } else { Bin::MulHU };
                    self.bin(op, d[l & !1], s[l & !1])
                })
                .collect(),
            // irsimd: word k of the four from the source's word (imm >> 2k) & 3 of the same
            // half; the other half as it is in the source (runtime ops/mmx.rs shuffle_words).
            Pshufw_mm_mmm64_imm8 | Pshuflw_xmm_xmmm128_imm8 | Pshufhw_xmm_xmmm128_imm8
                if self.f.tc =>
            {
                let four = |x: &[V]| [x[0], x[1], x[n - 2], x[n - 1]];
                let of = self.emit(Op::Packed {
                    op: Packed::ShufW(c == Pshufhw_xmm_xmmm128_imm8, i.immediate8()),
                    wide: n == 4,
                    a: four(s),
                    b: four(s),
                });
                let mut r = vec![of];
                for lane in 1..n as u8 {
                    r.push(self.emit(Op::PackedLane { of, lane }));
                }
                r
            }
            Pshufw_mm_mmm64_imm8 | Pshuflw_xmm_xmmm128_imm8 | Pshufhw_xmm_xmmm128_imm8 => {
                let imm = i.immediate8() as usize;
                let at = if c == Pshufhw_xmm_xmmm128_imm8 { 2 } else { 0 };
                let mut r = s.to_vec();
                for l in 0..2 {
                    let (a, b) = (imm >> (4 * l) & 3, imm >> (4 * l + 2) & 3);
                    let lo = wlo(self, &s[at..at + 2], a);
                    let hi = whi(self, &s[at..at + 2], b);
                    r[at + l] = self.bin(Bin::Or, lo, hi);
                }
                r
            }
            // irsimd: the register shifted by imm bytes, zeros in; 16 or more clear it.
            Pslldq_xmm_imm8 | Psrldq_xmm_imm8 => {
                let k = i.immediate8() as usize;
                let left = c == Pslldq_xmm_imm8;
                let (w, b) = (k / 4, 8 * (k % 4) as u32);
                (0..n)
                    .map(|l| {
                        // The dword `near` lands in lane l; `far`, its neighbour, gives the bits
                        // that cross.
                        let (near, far) = if left {
                            (l.checked_sub(w), l.checked_sub(w + 1))
                        } else {
                            (Some(l + w), Some(l + w + 1))
                        };
                        let (sh, un) = if left {
                            (Bin::Shl, Bin::ShrU)
                        } else {
                            (Bin::ShrU, Bin::Shl)
                        };
                        let near = near.and_then(|x| d.get(x).copied());
                        let far = far.and_then(|x| d.get(x).copied());
                        let Some(x) = near else {
                            return self.c(0);
                        };
                        if b == 0 {
                            return x;
                        }
                        let x = self.binc(sh, x, b);
                        let Some(y) = far else {
                            return x;
                        };
                        let y = self.binc(un, y, 32 - b);
                        self.bin(Bin::Or, x, y)
                    })
                    .collect()
            }
            // irsimd: the low (high) qwords, d's then the source's.
            Punpcklqdq_xmm_xmmm128 => vec![d[0], d[1], s[0], s[1]],
            Punpckhqdq_xmm_xmmm128 => vec![d[2], d[3], s[2], s[3]],
            c => unreachable!("vector form {c:?} (vec_code admits it)"),
        }
    }

    /// Two dwords to two words with signed saturation, `a` in the low one.
    /// Both words of `x` shifted by `k` (0..=15): shl and shr drop the bits that cross into
    /// the other word, sar shifts each word in its own sign.
    fn wshift(&mut self, op: Bin, x: V, k: V) -> V {
        match op {
            Bin::ShrS => {
                let h = self.bin(Bin::ShrS, x, k);
                let h = self.binc(Bin::And, h, 0xffff_0000);
                let l = self.binc(Bin::Shl, x, 16);
                let l = self.bin(Bin::ShrS, l, k);
                let l = self.binc(Bin::ShrU, l, 16);
                self.bin(Bin::Or, h, l)
            }
            _ => {
                let w = self.c(0xffff);
                let m = self.bin(op, w, k);
                let m = self.binc(Bin::And, m, 0xffff);
                let m2 = self.binc(Bin::Shl, m, 16);
                let m = self.bin(Bin::Or, m, m2);
                let v = self.bin(op, x, k);
                self.bin(Bin::And, v, m)
            }
        }
    }

    fn pack16(&mut self, a: V, b: V) -> V {
        let lo = self.sat16(a);
        let hi = self.sat16(b);
        let hi = self.binc(Bin::Shl, hi, 16);
        self.bin(Bin::Or, lo, hi)
    }

    fn sat16(&mut self, x: V) -> V {
        let (max, min) = (self.c(0x7fff), self.c(0xffff_8000));
        let over = self.bin(Bin::GtS, x, max);
        let x = self.emit(Op::Select(over, max, x));
        let under = self.bin(Bin::LtS, x, min);
        let x = self.emit(Op::Select(under, min, x));
        self.binc(Bin::And, x, 0xffff)
    }

    /// A single (bits) to i32 as x86 does, truncated or (`near`: cvtps2dq, cvtps2pi, cvtss2si)
    /// rounded to nearest even, as runtime sse.rs cvt_i32: NaN and |x| >= 2^31 give 0x80000000,
    /// the "integer indefinite" (-2^31 itself is that too). Out of range is an exponent test on
    /// the bits (2^31 is 0x4f000000), a saturating conversion the rest (rounding cannot reach
    /// 2^31: a single's largest integer below it is 2^31 - 128).
    fn cvt(&mut self, x: V, near: bool) -> V {
        let t = if near {
            self.emit(Op::F32ToI32Near(x))
        } else {
            self.emit(Op::F32ToI32(x))
        };
        let mag = self.binc(Bin::And, x, 0x7fff_ffff);
        let ok = self.binc(Bin::LtU, mag, 0x4f00_0000);
        let indef = self.c(0x8000_0000);
        self.emit(Op::Select(ok, t, indef))
    }

    // ---- Operands.

    fn read(&mut self, i: &Instruction, n: u32, size: u8, addr: Option<V>) -> V {
        match i.op_kind(n) {
            OpKind::Register => self.get_reg(i.op_register(n)),
            OpKind::Memory => self.load(size, false, addr.unwrap()),
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
                if self.imm_patched(i) =>
            {
                self.patched_imm(i, n, size)
            }
            OpKind::Immediate8 => self.c(i.immediate8() as u32),
            OpKind::Immediate16 => self.c(i.immediate16() as u32),
            OpKind::Immediate32 => self.c(i.immediate32()),
            OpKind::Immediate8to16 => self.c(i.immediate8to16() as u16 as u32),
            OpKind::Immediate8to32 => {
                let v = i.immediate8to32() as u32;
                self.c(v & mask_of(size))
            }
            k => unreachable!("operand kind {k:?} (supported() admits it)"),
        }
    }

    /// A patched instruction's immediate (Formed::patched), from its code bytes as Rust mode's
    /// get_op reads it: imm8, imm16, imm32 as they are, an imm8 sign-extended to the operand.
    fn patched_imm(&mut self, i: &Instruction, n: u32, size: u8) -> V {
        let o = self.patched[&self.f.ip_of(i)].imm.0;
        let at = self.c(self.f.real_code_at(i, o));
        match i.op_kind(n) {
            OpKind::Immediate8 => self.load(1, false, at),
            OpKind::Immediate16 => self.load(2, false, at),
            OpKind::Immediate32 => self.load(4, false, at),
            OpKind::Immediate8to16 => {
                let v = self.load(1, true, at);
                self.binc(Bin::And, v, 0xffff)
            }
            _ => {
                let v = self.load(1, true, at);
                if size < 4 {
                    self.binc(Bin::And, v, mask_of(size))
                } else {
                    v
                }
            }
        }
    }

    /// An op wrote `size` bytes at `addr` behind the store-to-load forwarding: nothing known of
    /// memory, and a code check there, as a store's.
    fn wrote(&mut self, addr: V, size: u8) {
        self.mem.clear();
        self.stores.push((addr, size));
    }

    fn write(&mut self, i: &Instruction, n: u32, size: u8, addr: Option<V>, v: V) {
        match i.op_kind(n) {
            OpKind::Register => self.set_reg(i.op_register(n), v),
            OpKind::Memory => self.store(size, addr.unwrap(), v),
            k => unreachable!("destination kind {k:?}"),
        }
    }

    fn cond(&mut self, cc: ConditionCode) -> V {
        use ConditionCode as C;
        if let Some(p) = self.pending {
            let sh = 32 - p.size as u32 * 8;
            let sext = |fe: &mut Fe, v: V| {
                if sh == 0 {
                    v
                } else {
                    let l = fe.binc(Bin::Shl, v, sh);
                    fe.binc(Bin::ShrS, l, sh)
                }
            };
            let zero = self.c(0);
            match (p.kind, cc) {
                (Fk::Sub, C::e) if !p.keep_cf => return self.bin(Bin::Eq, p.a, p.b),
                (Fk::Sub, C::ne) if !p.keep_cf => return self.bin(Bin::Ne, p.a, p.b),
                (Fk::Sub, C::b) if !p.keep_cf => return self.bin(Bin::LtU, p.a, p.b),
                (Fk::Sub, C::ae) if !p.keep_cf => return self.bin(Bin::GeU, p.a, p.b),
                (Fk::Sub, C::be) if !p.keep_cf => return self.bin(Bin::LeU, p.a, p.b),
                (Fk::Sub, C::a) if !p.keep_cf => return self.bin(Bin::GtU, p.a, p.b),
                // dec: the signed conditions don't read CF.
                (Fk::Sub, C::l | C::ge | C::le | C::g) => {
                    let (a, b) = (sext(self, p.a), sext(self, p.b));
                    let op = match cc {
                        C::l => Bin::LtS,
                        C::ge => Bin::GeS,
                        C::le => Bin::LeS,
                        _ => Bin::GtS,
                    };
                    return self.bin(op, a, b);
                }
                // add (and inc) of a constant k: SF != OF is the sign of the sum taken
                // without wrapping, so a + k < 0 is a < -k, which no -k but the most negative
                // value's wraps. LLVM is left with ZF | (a & r) < 0 otherwise.
                (Fk::Add, C::l | C::ge | C::le | C::g)
                    if self.const_of(p.b).is_some_and(|k| (k << sh) != 0x8000_0000) =>
                {
                    let k = ((self.const_of(p.b).unwrap() << sh) as i32) >> sh;
                    let a = sext(self, p.a);
                    let nk = self.c(k.wrapping_neg() as u32);
                    let op = match cc {
                        C::l => Bin::LtS,
                        C::ge => Bin::GeS,
                        C::le => Bin::LeS,
                        _ => Bin::GtS,
                    };
                    return self.bin(op, a, nk);
                }
                (_, C::e) => return self.bin(Bin::Eq, p.r, zero),
                (_, C::ne) => return self.bin(Bin::Ne, p.r, zero),
                (_, C::s | C::ns) => {
                    let r = sext(self, p.r);
                    return self.bin(if cc == C::s { Bin::LtS } else { Bin::GeS }, r, zero);
                }
                (Fk::Logic | Fk::Sar, C::l | C::ge | C::le | C::g) => {
                    // OF = 0: l is SF, le is ZF or SF.
                    let r = sext(self, p.r);
                    let op = match cc {
                        C::l => Bin::LtS,
                        C::ge => Bin::GeS,
                        C::le => Bin::LeS,
                        _ => Bin::GtS,
                    };
                    return self.bin(op, r, zero);
                }
                _ => {}
            }
        }
        let f = self.cur_flags();
        let bit = |fe: &mut Fe, sh: u32| {
            let s = fe.binc(Bin::ShrU, f, sh);
            fe.binc(Bin::And, s, 1)
        };
        let (base, neg) = match cc {
            C::o | C::no => (bit(self, 11), cc == C::no),
            C::b | C::ae => (bit(self, 0), cc == C::ae),
            C::e | C::ne => (bit(self, 6), cc == C::ne),
            C::be | C::a => {
                let c = bit(self, 0);
                let z = bit(self, 6);
                (self.bin(Bin::Or, c, z), cc == C::a)
            }
            C::s | C::ns => (bit(self, 7), cc == C::ns),
            C::p | C::np => (bit(self, 2), cc == C::np),
            C::l | C::ge => {
                let s = bit(self, 7);
                let o = bit(self, 11);
                (self.bin(Bin::Ne, s, o), cc == C::ge)
            }
            C::le | C::g => {
                let s = bit(self, 7);
                let o = bit(self, 11);
                let lt = self.bin(Bin::Ne, s, o);
                let z = bit(self, 6);
                (self.bin(Bin::Or, lt, z), cc == C::g)
            }
            C::None => unreachable!(),
        };
        if neg { self.emit(Op::Eqz(base)) } else { base }
    }

    fn lower(&mut self, i: &Instruction) {
        if self.f.real.is_some() && self.real(i) {
            return;
        }
        if self.f.dos.is_some() && self.dos(i) {
            return;
        }
        use Mnemonic::*;
        let m = i.mnemonic();
        let size = if i.op_count() > 0 { op_size(i, 0) } else { 4 };
        let addr = (0..i.op_count())
            .any(|n| i.op_kind(n) == OpKind::Memory)
            .then(|| if m == Lea { 0 } else { 1 })
            .map(|_| {
                if m == Lea {
                    self.ea_offset(i)
                } else {
                    self.ea(i)
                }
            });
        let uses_mmx =
            (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Register && i.op_register(n).is_mm());
        if uses_mmx {
            self.mmx_mode = true;
            if i.op0_kind() == OpKind::Register && i.op0_register().is_mm() {
                self.mmx_dirty |= 1u8 << (i.op0_register() as u8 - Register::MM0 as u8);
            }
        }
        match m {
            // Before is_sse: the string movsd and cmpsd share the SSE mnemonics.
            _ if is_string(i) => self.string_step(i),
            _ if sd_code(i.code()) => self.sd(i, addr),
            _ if vec_code(i.code()) => self.vec(i, addr),
            _ if x87_code(i.code()) => self.x87(i, addr),
            _ if sreg_code(i.code()) => self.sreg(i, addr),
            _ if is_sse(m) => self.sse(i, addr),
            // movnti: a store as mov's (the non-temporal hint is no-op in the model; runtime
            // interp_isa.rs Movnti).
            Mov | Movnti => {
                let v = self.read(i, 1, size, addr);
                self.write(i, 0, size, addr, v);
            }
            Movzx | Movsx => {
                let ss = op_size(i, 1);
                let v = self.read(i, 1, ss, addr);
                let v = if m == Movsx {
                    let sh = 32 - ss as u32 * 8;
                    let l = self.binc(Bin::Shl, v, sh);
                    let s = self.binc(Bin::ShrS, l, sh);
                    if size == 4 {
                        s
                    } else {
                        self.binc(Bin::And, s, mask_of(size))
                    }
                } else {
                    v
                };
                self.write(i, 0, size, addr, v);
            }
            // irops: lock-prefixed add, sub, and, or, xor, inc, dec with memory under TC_ATOMICS:
            // the atomic read-modify-write Rust mode's gen_locked does (a CAS loop: runtime
            // tcir.rs tcir_locked), the result and the flags then from the old value, as the
            // plain arms compute them. TC_ATOMICS off: the plain arms (the lock ignored), as
            // Rust mode.
            Add | Sub | And | Or | Xor | Inc | Dec
                if self.f.atomics && i.has_lock_prefix() && addr.is_some() =>
            {
                use runtime::tcir::{LOCKED_ADD, LOCKED_AND, LOCKED_OR, LOCKED_SUB, LOCKED_XOR};
                let step = matches!(m, Inc | Dec);
                if step {
                    // CF is kept: whatever computes it now must be done first.
                    self.cur_flags();
                    self.pending = None;
                }
                let b = if step {
                    self.c(1)
                } else {
                    self.read(i, 1, size, addr)
                };
                let (op, bin, kind) = match m {
                    Add | Inc => (LOCKED_ADD, Bin::Add, Fk::Add),
                    Sub | Dec => (LOCKED_SUB, Bin::Sub, Fk::Sub),
                    And => (LOCKED_AND, Bin::And, Fk::Logic),
                    Or => (LOCKED_OR, Bin::Or, Fk::Logic),
                    _ => (LOCKED_XOR, Bin::Xor, Fk::Logic),
                };
                let at = match addr {
                    Some(a) => a,
                    None => self.c(0),
                };
                let a = self.emit(Op::Locked {
                    op,
                    size,
                    addr: at,
                    val: b,
                });
                // Memory written behind the forwarding; its code check, as a store's (xchg's
                // Swap).
                self.mem.clear();
                self.stores.push((at, size));
                let r = self.bin(bin, a, b);
                let r = self.mask(r, size);
                self.set_pending(Pending {
                    kind,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: step,
                    c: 0,
                    n: 0,
                });
            }
            Add | Sub | And | Or | Xor | Cmp | Test => {
                let a = self.read(i, 0, size, addr);
                let b = self.read(i, 1, size, addr);
                let (op, kind) = match m {
                    Add => (Bin::Add, Fk::Add),
                    Sub | Cmp => (Bin::Sub, Fk::Sub),
                    And | Test => (Bin::And, Fk::Logic),
                    Or => (Bin::Or, Fk::Logic),
                    _ => (Bin::Xor, Fk::Logic),
                };
                let r = self.bin(op, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                if !matches!(m, Cmp | Test) {
                    self.write(i, 0, size, addr, r);
                }
                self.set_pending(Pending {
                    kind,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            Inc | Dec => {
                // CF is kept: whatever computes it now must be done first.
                self.cur_flags();
                self.pending = None;
                let a = self.read(i, 0, size, addr);
                let b = self.c(1);
                let r = self.bin(if m == Inc { Bin::Add } else { Bin::Sub }, a, b);
                let r = if size == 4 {
                    r
                } else {
                    self.binc(Bin::And, r, mask_of(size))
                };
                self.write(i, 0, size, addr, r);
                let kind = if m == Inc { Fk::Add } else { Fk::Sub };
                self.set_pending(Pending {
                    kind,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: true,
                    c: 0,
                    n: 0,
                });
            }
            Not => {
                let a = self.read(i, 0, size, addr);
                let r = self.binc(Bin::Xor, a, mask_of(size));
                self.write(i, 0, size, addr, r);
            }
            // bswap r32 (0f c8+rd; Intel SDM vol. 2A BSWAP): the register's four bytes in the
            // reverse order, no flag changed. Shifts and masks, which the compiler makes one
            // byte swap of (tests_tcfn_bswap). tc only (jit_supported).
            Bswap => {
                let x = self.reg32(i.op0_register());
                let top = self.binc(Bin::Shl, x, 24);
                let up = self.binc(Bin::Shl, x, 8);
                let up = self.binc(Bin::And, up, 0x00ff_0000);
                let down = self.binc(Bin::ShrU, x, 8);
                let down = self.binc(Bin::And, down, 0x0000_ff00);
                let low = self.binc(Bin::ShrU, x, 24);
                let r = self.bin(Bin::Or, top, up);
                let r = self.bin(Bin::Or, r, down);
                let r = self.bin(Bin::Or, r, low);
                self.set_reg32(i.op0_register(), r);
            }
            Neg => {
                // 0 - a, with sub's flags (runtime ops/math.rs neg: CF is r != 0, OF a & r).
                let b = self.read(i, 0, size, addr);
                let a = self.c(0);
                let r = self.bin(Bin::Sub, a, b);
                let r = self.mask(r, size);
                self.write(i, 0, size, addr, r);
                self.set_pending(Pending {
                    kind: Fk::Sub,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            Adc | Sbb => {
                let a = self.read(i, 0, size, addr);
                let b = self.read(i, 1, size, addr);
                let f = self.cur_flags();
                let c = self.binc(Bin::And, f, CF);
                let r = if m == Adc {
                    let s = self.bin(Bin::Add, a, b);
                    self.bin(Bin::Add, s, c)
                } else {
                    let z = self.bin(Bin::Add, b, c);
                    self.bin(Bin::Sub, a, z)
                };
                let r = self.mask(r, size);
                self.write(i, 0, size, addr, r);
                self.set_pending(Pending {
                    kind: if m == Adc { Fk::Adc } else { Fk::Sbb },
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c,
                    n: 0,
                });
            }
            // Double shifts, 16- or 32-bit, by imm8 or cl (runtime ops/shift.rs shld, shrd,
            // shld16, shrd16): n = count & 31; n = 0 changes nothing. Else CF the last bit out of
            // the destination, SF ZF PF from the result, AF kept, and OF only at n = 1 (shld: the
            // destination's top two bits differ; shrd: its sign changed), kept at other counts.
            // Counts masked to 5 bits, so the shifts stay defined at n = 0 (whose result is then
            // dropped). For 16-bit operands, rotating the 32-bit (dst<<16)|src (shld) or
            // (src<<16)|dst (shrd) matches both the SDM for 1..=16 and shld16/shrd16 for 17..=31.
            Shld | Shrd => {
                let x = self.read(i, 0, size, addr);
                let y = self.read(i, 1, size, addr);
                let cnt = if i.op2_kind() == OpKind::Register {
                    self.get_reg(Register::CL)
                } else {
                    self.read(i, 2, 1, addr)
                };
                let n = self.binc(Bin::And, cnt, 31);
                let (zero, one, w) = (self.c(0), self.c(1), self.c(32));
                let inv = self.bin(Bin::Sub, w, n);
                let inv = self.binc(Bin::And, inv, 31);
                let (r, cf, of) = if size == 2 {
                    if m == Shld {
                        let xhi = self.binc(Bin::Shl, x, 16);
                        let wide = self.bin(Bin::Or, xhi, y);
                        let h = self.bin(Bin::Shl, wide, n);
                        let l = self.bin(Bin::ShrU, wide, inv);
                        let rot = self.bin(Bin::Or, h, l);
                        let r = self.binc(Bin::ShrU, rot, 16);
                        let cf = self.binc(Bin::And, rot, 1);
                        let t = self.bin(Bin::Xor, x, r);
                        (r, cf, self.binc(Bin::ShrU, t, 15))
                    } else {
                        let yhi = self.binc(Bin::Shl, y, 16);
                        let wide = self.bin(Bin::Or, yhi, x);
                        let l = self.bin(Bin::ShrU, wide, n);
                        let h = self.bin(Bin::Shl, wide, inv);
                        let rot = self.bin(Bin::Or, l, h);
                        let r = self.binc(Bin::And, rot, 0xffff);
                        let cf = self.binc(Bin::ShrU, rot, 31);
                        let t = self.bin(Bin::Xor, x, r);
                        (r, cf, self.binc(Bin::ShrU, t, 15))
                    }
                } else if m == Shld {
                    let h = self.bin(Bin::Shl, x, n);
                    let l = self.bin(Bin::ShrU, y, inv);
                    let r = self.bin(Bin::Or, h, l);
                    let out = self.bin(Bin::ShrU, x, inv);
                    let cf = self.binc(Bin::And, out, 1);
                    let t1 = self.binc(Bin::ShrU, x, 31);
                    let t2 = self.binc(Bin::ShrU, x, 30);
                    let t = self.bin(Bin::Xor, t1, t2);
                    (r, cf, self.binc(Bin::And, t, 1))
                } else {
                    let l = self.bin(Bin::ShrU, x, n);
                    let h = self.bin(Bin::Shl, y, inv);
                    let r = self.bin(Bin::Or, l, h);
                    let k = self.bin(Bin::Sub, n, one);
                    let k = self.binc(Bin::And, k, 31);
                    let out = self.bin(Bin::ShrU, x, k);
                    let cf = self.binc(Bin::And, out, 1);
                    let t = self.bin(Bin::Xor, x, r);
                    (r, cf, self.binc(Bin::ShrU, t, 31))
                };
                let nz = self.bin(Bin::Ne, n, zero);
                let r = self.emit(Op::Select(nz, r, x));
                self.write(i, 0, size, addr, r);
                let zf = self.bin(Bin::Eq, r, zero);
                let sf = self.binc(Bin::ShrU, r, size as u32 * 8 - 1);
                let lo = self.binc(Bin::And, r, 0xff);
                let pc = self.emit(Op::Popcnt(lo));
                let podd = self.binc(Bin::And, pc, 1);
                let pf = self.emit(Op::Eqz(podd));
                let is1 = self.bin(Bin::Eq, n, one);
                let (ofb, none) = (self.c(OF), self.c(0));
                let ofm = self.emit(Op::Select(is1, ofb, none));
                let mut nf = cf;
                for (v, b) in [(pf, 2), (zf, 6), (sf, 7), (of, 11)] {
                    let t = self.binc(Bin::Shl, v, b);
                    nf = self.bin(Bin::Or, nf, t);
                }
                let base = self.c(CF | PF | ZF | SF);
                let mask = self.bin(Bin::Or, base, ofm);
                let nf = self.bin(Bin::And, nf, mask);
                let f = self.cur_flags();
                let keep = self.binc(Bin::Xor, mask, u32::MAX);
                let kept = self.bin(Bin::And, f, keep);
                let nf = self.bin(Bin::Or, kept, nf);
                let f = self.emit(Op::Select(nz, nf, f));
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Shl | Sal | Shr | Sar
                if i.op1_kind() == OpKind::Register || self.imm_patched(i) || past_width(i) =>
            {
                // A 32-bit operand by cl (supported()), so the count n = cl & 31 is below the
                // width. Flags as runtime ops/shift.rs sets them (CF the last bit out; OF shl's
                // top two operand bits, shr's top bit, sar's 0; SF, ZF, PF from the result; AF
                // kept), computed at once and kept only when n != 0: a count of 0 changes nothing.
                // Every shift count here is masked to 5 bits, so the LLVM backend's shifts stay
                // defined at n = 0 too.
                //
                // An 8 or 16-bit operand is shifted in 32 bits (zero-extended; sar's
                // sign-extended), where every count up to 31 gives the interpreter's result and
                // CF: shl's CF is the wide result's bit `bits` (0 past the width), shr's and sar's
                // bit n-1 of the extended operand (shr: 0 past the width, sar: the sign). So is one
                // by an immediate of at least the width (`past_width`; c0 e0 08: shl al, 8).
                let bits = size as u32 * 8;
                let a = self.read(i, 0, size, addr);
                let cl = self.read(i, 1, 1, addr);
                let n = self.binc(Bin::And, cl, 31);
                let ext = if m == Sar && size < 4 {
                    let l = self.binc(Bin::Shl, a, 32 - bits);
                    self.binc(Bin::ShrS, l, 32 - bits)
                } else {
                    a
                };
                let r = match m {
                    Shr => self.bin(Bin::ShrU, a, n),
                    Sar => self.bin(Bin::ShrS, ext, n),
                    _ => self.bin(Bin::Shl, a, n),
                };
                let r = self.mask(r, size);
                self.write(i, 0, size, addr, r);
                let one = self.c(1);
                let cf = if matches!(m, Shr | Sar) {
                    // Bit n-1.
                    let k = self.bin(Bin::Sub, n, one);
                    let k = self.binc(Bin::And, k, 31);
                    let out = self.bin(Bin::ShrU, ext, k);
                    self.binc(Bin::And, out, 1)
                } else if size == 4 {
                    // Bit 32-n.
                    let w = self.c(32);
                    let k = self.bin(Bin::Sub, w, n);
                    let k = self.binc(Bin::And, k, 31);
                    let out = self.bin(Bin::ShrU, a, k);
                    self.binc(Bin::And, out, 1)
                } else {
                    let wide = self.bin(Bin::Shl, a, n);
                    let out = self.binc(Bin::ShrU, wide, bits);
                    self.binc(Bin::And, out, 1)
                };
                let of = match m {
                    Shr => Some(self.binc(Bin::ShrU, a, bits - 1)),
                    Sar => None,
                    _ => {
                        let t1 = self.binc(Bin::ShrU, a, bits - 1);
                        let t2 = self.binc(Bin::ShrU, a, bits - 2);
                        let x = self.bin(Bin::Xor, t1, t2);
                        Some(self.binc(Bin::And, x, 1))
                    }
                };
                let zero = self.c(0);
                let zf = self.bin(Bin::Eq, r, zero);
                let sf = self.binc(Bin::ShrU, r, bits - 1);
                let lo = self.binc(Bin::And, r, 0xff);
                let pc = self.emit(Op::Popcnt(lo));
                let podd = self.binc(Bin::And, pc, 1);
                let pf = self.emit(Op::Eqz(podd));
                let mut nf = cf;
                for (v, b) in [(pf, 2), (zf, 6), (sf, 7)] {
                    let t = self.binc(Bin::Shl, v, b);
                    nf = self.bin(Bin::Or, nf, t);
                }
                if let Some(of) = of {
                    let t = self.binc(Bin::Shl, of, 11);
                    nf = self.bin(Bin::Or, nf, t);
                }
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | PF | ZF | SF | OF));
                let nf = self.bin(Bin::Or, kept, nf);
                // all ones when n != 0, else 0: the new flags, or the old ones unchanged.
                let nz = self.bin(Bin::Ne, n, zero);
                let keep_new = self.bin(Bin::Sub, zero, nz);
                let keep_old = self.binc(Bin::Xor, keep_new, u32::MAX);
                let x = self.bin(Bin::And, nf, keep_new);
                let y = self.bin(Bin::And, f, keep_old);
                self.flags = Some(self.bin(Bin::Or, x, y));
                self.pending = None;
                self.applied = false;
            }
            Shl | Sal | Shr | Sar => {
                // An immediate count, below the width (supported()); 0 changes nothing.
                let n = (i.immediate8() & 31) as u32;
                if n == 0 {
                    return;
                }
                let a = self.read(i, 0, size, addr);
                let (r, kind) = match m {
                    Shr => (self.binc(Bin::ShrU, a, n), Fk::Shr),
                    Sar => {
                        let sh = 32 - size as u32 * 8;
                        let l = self.binc(Bin::Shl, a, sh);
                        (self.binc(Bin::ShrS, l, sh.wrapping_add(n)), Fk::Sar)
                    }
                    _ => (self.binc(Bin::Shl, a, n), Fk::Shl),
                };
                let r = self.mask(r, size);
                self.write(i, 0, size, addr, r);
                self.set_pending(Pending {
                    kind,
                    size,
                    a,
                    b: a,
                    r,
                    keep_cf: false,
                    c: 0,
                    n,
                });
            }
            Rcl | Rcr if i.op1_kind() == OpKind::Register || self.imm_patched(i) => {
                // By cl, or by an immediate read from the code: the immediate forms below with
                // n = count & 31 modulo the width + 1 (9: x * 57 >> 9 is x / 9 for x < 32), all
                // kept when that is 0 (Intel SDM vol. 2B RCL/RCR/ROL/ROR).
                let bits = size as u32 * 8;
                let cnt = self.read(i, 1, 1, addr);
                let n = self.binc(Bin::And, cnt, 31);
                let n = if size == 4 {
                    n
                } else {
                    let q = match size {
                        1 => {
                            let q = self.binc(Bin::Mul, n, 57);
                            self.binc(Bin::ShrU, q, 9)
                        }
                        _ => {
                            let w = self.c(17);
                            self.bin(Bin::GeU, n, w)
                        }
                    };
                    let q = self.binc(Bin::Mul, q, bits + 1);
                    self.bin(Bin::Sub, n, q)
                };
                let a = self.read(i, 0, size, addr);
                let f = self.cur_flags();
                let c = self.binc(Bin::And, f, CF);
                let zero = self.c(0);
                let nz = self.bin(Bin::Ne, n, zero);
                // Counts stay below 32 at n = 0 too, whose results are dropped.
                let w = self.c(bits);
                // width - n and n - 1: where CF goes in and the last bit comes out for rcr, the
                // other way round for rcl.
                let inv = self.bin(Bin::Sub, w, n);
                let inv = self.binc(Bin::And, inv, 31);
                let less = self.binc(Bin::Sub, n, 1);
                let less = self.binc(Bin::And, less, 31);
                // The bits rotated past CF go width + 1 - n places, in two steps (32 at n = 1).
                let (shift, wrap, cf_in, cf_out) = if m == Rcl {
                    let shift = self.bin(Bin::Shl, a, n);
                    let wrap = self.bin(Bin::ShrU, a, inv);
                    (shift, self.binc(Bin::ShrU, wrap, 1), less, inv)
                } else {
                    let shift = self.bin(Bin::ShrU, a, n);
                    let wrap = self.bin(Bin::Shl, a, inv);
                    (shift, self.binc(Bin::Shl, wrap, 1), inv, less)
                };
                let carry = self.bin(Bin::Shl, c, cf_in);
                let r = self.bin(Bin::Or, shift, carry);
                let r = self.bin(Bin::Or, r, wrap);
                let r = self.mask(r, size);
                let r = self.emit(Op::Select(nz, r, a));
                self.write(i, 0, size, addr, r);
                let out = self.bin(Bin::ShrU, a, cf_out);
                let cf = self.binc(Bin::And, out, 1);
                // OF: rcr's top two bits differ; rcl's top bit and CF do (Intel SDM vol. 2B
                // RCL/RCR, defined for a count of 1; the interpreter's for every one).
                let r1 = self.binc(Bin::ShrU, r, bits - 1);
                let r2 = if m == Rcl {
                    cf
                } else {
                    self.binc(Bin::ShrU, r, bits - 2)
                };
                let x = self.bin(Bin::Xor, r1, r2);
                let of = self.binc(Bin::And, x, 1);
                let of = self.binc(Bin::Shl, of, 11);
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let nf = self.bin(Bin::Or, kept, cf);
                let nf = self.bin(Bin::Or, nf, of);
                let f = self.emit(Op::Select(nz, nf, f));
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Rcl | Rcr => {
                // An immediate count, masked to 5 bits, then taken modulo width + 1 (Intel SDM
                // vol. 2B RCL/RCR/ROL/ROR; runtime ops/shift.rs): 0 changes nothing, flags
                // included. Else n, 1 <= n <= the width: the operand and CF rotated as one
                // width+1-bit value. Only CF and OF change, OF by the rule of a count of 1 for
                // every count, as the interpreter sets it (rcl: CF and the result's top bit
                // differ; rcr: the result's top two bits differ).
                let bits = size as u32 * 8;
                let n = (i.immediate8() & 31) as u32 % (bits + 1);
                let a = self.read(i, 0, size, addr);
                if n == 0 {
                    self.write(i, 0, size, addr, a);
                    return;
                }
                let f = self.cur_flags();
                let c = self.binc(Bin::And, f, CF);
                // Where the operand goes, where CF goes in, where the last bit comes out.
                let (shift, wrap, cf_in, cf_out) = if m == Rcl {
                    // A count of the width leaves CF on top and the operand's low bit in CF.
                    (Bin::Shl, Bin::ShrU, n - 1, bits - n)
                } else {
                    (Bin::ShrU, Bin::Shl, bits - n, n - 1)
                };
                let mut r = self.binc(Bin::Shl, c, cf_in);
                let moved = self.binc(shift, a, n);
                r = self.bin(Bin::Or, moved, r);
                if n >= 2 {
                    // The bits rotated past CF (n = 1 rotates none: only CF wraps in).
                    let wrap = self.binc(wrap, a, bits + 1 - n);
                    r = self.bin(Bin::Or, r, wrap);
                }
                let r = self.mask(r, size);
                self.write(i, 0, size, addr, r);
                let out = self.binc(Bin::ShrU, a, cf_out);
                let cf = self.binc(Bin::And, out, 1);
                let r1 = self.binc(Bin::ShrU, r, bits - 1);
                let r2 = if m == Rcl {
                    cf
                } else {
                    self.binc(Bin::ShrU, r, bits - 2)
                };
                let x = self.bin(Bin::Xor, r1, r2);
                let of = self.binc(Bin::And, x, 1);
                let o = self.binc(Bin::Shl, of, 11);
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let f = self.bin(Bin::Or, kept, cf);
                let f = self.bin(Bin::Or, f, o);
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            // irops: rol/ror by cl, any size (runtime ops/shift.rs rol/ror): n = cl & 31; n = 0
            // changes nothing (the flags neither). Else the rotation by n modulo the width, and
            // CF and OF as the immediate form sets them, even when that rotation is a whole
            // turn. The shift counts stay below the width, so k = 0 rotates to the value itself.
            Rol | Ror if i.op1_kind() == OpKind::Register || self.imm_patched(i) => {
                let bits = size as u32 * 8;
                let cl = self.read(i, 1, 1, addr);
                let n = self.binc(Bin::And, cl, 31);
                let k = self.binc(Bin::And, n, bits - 1);
                let a = self.read(i, 0, size, addr);
                let w = self.c(bits);
                let inv = self.bin(Bin::Sub, w, k);
                let inv = self.binc(Bin::And, inv, bits - 1);
                let (l, rr) = if m == Rol { (k, inv) } else { (inv, k) };
                let x = self.bin(Bin::Shl, a, l);
                let y = self.bin(Bin::ShrU, a, rr);
                let r = self.bin(Bin::Or, x, y);
                let r = self.mask(r, size);
                let zero = self.c(0);
                let nz = self.bin(Bin::Ne, n, zero);
                let r = self.emit(Op::Select(nz, r, a));
                self.write(i, 0, size, addr, r);
                let top = self.binc(Bin::ShrU, r, bits - 1);
                let (cf, other) = if m == Rol {
                    (self.binc(Bin::And, r, 1), top)
                } else {
                    let t2 = self.binc(Bin::ShrU, r, bits - 2);
                    (top, self.binc(Bin::And, t2, 1))
                };
                let x = self.bin(Bin::Xor, cf, other);
                let of = self.binc(Bin::Shl, x, 11);
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let nf = self.bin(Bin::Or, kept, cf);
                let nf = self.bin(Bin::Or, nf, of);
                let f = self.emit(Op::Select(nz, nf, f));
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Rol | Ror => {
                // An immediate count, masked to 5 bits, then rotated modulo the width (runtime
                // ops/shift.rs rol/ror): 0 changes nothing; else only CF and OF change (rol: CF
                // the result's low bit, OF CF ^ its top bit; ror: CF the top bit, OF the top two
                // bits differ), even when the rotation is a whole turn.
                let n = (i.immediate8() & 31) as u32;
                if n == 0 {
                    return;
                }
                let bits = size as u32 * 8;
                let k = n % bits;
                let a = self.read(i, 0, size, addr);
                let r = if k == 0 {
                    a
                } else {
                    let (l, rr) = if m == Rol {
                        (k, bits - k)
                    } else {
                        (bits - k, k)
                    };
                    let x = self.binc(Bin::Shl, a, l);
                    let y = self.binc(Bin::ShrU, a, rr);
                    let r = self.bin(Bin::Or, x, y);
                    self.mask(r, size)
                };
                self.write(i, 0, size, addr, r);
                let top = self.binc(Bin::ShrU, r, bits - 1);
                let (cf, other) = if m == Rol {
                    (self.binc(Bin::And, r, 1), top)
                } else {
                    let t2 = self.binc(Bin::ShrU, r, bits - 2);
                    (top, self.binc(Bin::And, t2, 1))
                };
                let x = self.bin(Bin::Xor, cf, other);
                let of = self.binc(Bin::Shl, x, 11);
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let f = self.bin(Bin::Or, kept, cf);
                let f = self.bin(Bin::Or, f, of);
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Imul if i.op_count() == 1 => {
                // edx:eax = eax * src signed (dx:ax, ax = al * src): CF = OF = the product
                // doesn't fit the low half, the other flags kept (runtime interp_isa.rs).
                let y = self.read(i, 0, size, addr);
                let ovf = if size == 4 {
                    let x = self.get_reg(Register::EAX);
                    let lo = self.bin(Bin::Mul, x, y);
                    let hi = self.bin(Bin::MulHS, x, y);
                    self.set_reg(Register::EAX, lo);
                    self.set_reg(Register::EDX, hi);
                    let s = self.binc(Bin::ShrS, lo, 31);
                    self.bin(Bin::Ne, hi, s)
                } else {
                    let r = if size == 2 {
                        Register::AX
                    } else {
                        Register::AL
                    };
                    let x = self.get_reg(r);
                    let sx = self.sext(x, size);
                    let sy = self.sext(y, size);
                    let p = self.bin(Bin::Mul, sx, sy);
                    if size == 2 {
                        let hi = self.binc(Bin::ShrU, p, 16);
                        self.set_reg(Register::AX, p);
                        self.set_reg(Register::DX, hi);
                    } else {
                        self.set_reg(Register::AX, p);
                    }
                    let low = self.binc(Bin::And, p, (1u32 << (size as u32 * 8)) - 1);
                    let back = self.sext(low, size);
                    self.bin(Bin::Ne, p, back)
                };
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let o = self.binc(Bin::Shl, ovf, 11);
                let f = self.bin(Bin::Or, kept, ovf);
                let f = self.bin(Bin::Or, f, o);
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Imul => {
                // The 2- and 3-operand forms (16 and 32 bits): CF = OF = signed overflow, the
                // other flags kept (runtime ops/math.rs imul2_32, imul2_16).
                let (x, y) = if i.op_count() == 3 {
                    (self.read(i, 1, size, addr), self.read(i, 2, size, addr))
                } else {
                    (self.read(i, 0, size, addr), self.read(i, 1, size, addr))
                };
                let (lo, ovf) = if size == 4 {
                    let lo = self.bin(Bin::Mul, x, y);
                    let hi = self.bin(Bin::MulHS, x, y);
                    let s = self.binc(Bin::ShrS, lo, 31);
                    (lo, self.bin(Bin::Ne, hi, s))
                } else {
                    let sx = self.sext(x, size);
                    let sy = self.sext(y, size);
                    let p = self.bin(Bin::Mul, sx, sy);
                    let lo = self.binc(Bin::And, p, 0xffff);
                    let back = self.sext(lo, size);
                    (lo, self.bin(Bin::Ne, p, back))
                };
                self.write(i, 0, size, addr, lo);
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let o = self.binc(Bin::Shl, ovf, 11);
                let f = self.bin(Bin::Or, kept, ovf);
                let f = self.bin(Bin::Or, f, o);
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Div | Idiv => {
                // edx:eax (dx:ax, ax) / src. A divide error (a zero divisor, a quotient too
                // wide): tc delivers it in place as Rust mode does (Op::DivError); the JIT
                // leaves at the instruction before any register changes, for the interpreter
                // (runtime interp_isa.rs divide). Flags kept, as there.
                let signed = m == Idiv;
                let y = self.read(i, 0, size, addr);
                let (hi, lo, d) = if size == 4 {
                    (self.get_reg(Register::EDX), self.get_reg(Register::EAX), y)
                } else {
                    let x = if size == 2 {
                        let dx = self.get_reg(Register::DX);
                        let ax = self.get_reg(Register::AX);
                        let h = self.binc(Bin::Shl, dx, 16);
                        self.bin(Bin::Or, h, ax)
                    } else {
                        let ax = self.get_reg(Register::AX);
                        if signed { self.sext(ax, 2) } else { ax }
                    };
                    if signed {
                        let h = self.binc(Bin::ShrS, x, 31);
                        let d = self.sext(y, size);
                        (h, x, d)
                    } else {
                        (self.c(0), x, y)
                    }
                };
                let div = |part| Op::Div {
                    signed,
                    part,
                    hi,
                    lo,
                    d,
                };
                // Prove that a 32-bit quotient fits before introducing a
                // handler edge, so a nonfaulting divide need not break the
                // surrounding x87 stack or register forwarding proofs.
                if self.f.tc
                    && size == 4
                    && let Some(d) = self.const_of(d)
                {
                    let safe = if signed {
                        // CDQ sign-extends this very dividend. Only a zero
                        // divisor or INT_MIN / -1 can fault.
                        d != 0
                            && d != u32::MAX
                            && matches!(
                                self.ops[hi as usize],
                                Op::Bin(Bin::ShrS, x, n) if x == lo && self.const_of(n) == Some(31)
                            )
                    } else {
                        // Unsigned edx:eax / d fits iff edx < d.
                        let high = match self.ops[hi as usize] {
                            Op::Bin(Bin::Xor | Bin::Sub, a, b) if a == b => Some(0),
                            _ => self.const_of(hi),
                        };
                        high.is_some_and(|h| h < d)
                    };
                    if safe {
                        let q = self.emit(div(DivPart::Quot));
                        let r = self.emit(div(DivPart::Rem));
                        self.set_reg(Register::EAX, q);
                        self.set_reg(Register::EDX, r);
                        return;
                    }
                }
                let ok = self.emit(div(DivPart::Ok));
                let q = self.emit(div(DivPart::Quot));
                let r = self.emit(div(DivPart::Rem));
                let ok = if size == 4 {
                    ok
                } else {
                    // The quotient fits the operand size too.
                    let fits = if signed {
                        let t = self.sext(q, size);
                        self.bin(Bin::Eq, t, q)
                    } else {
                        self.binc(Bin::LtU, q, 1 << (size as u32 * 8))
                    };
                    self.bin(Bin::And, ok, fits)
                };
                let bad = self.emit(Op::Eqz(ok));
                if self.f.tc {
                    let state = self.state(self.f.fault_need(), false);
                    let (at, next) = if self.f.real.is_some() {
                        (i.ip16() as u32, i.next_ip16() as u32)
                    } else {
                        (i.ip32(), i.next_ip32())
                    };
                    self.emit(Op::DivError {
                        bad,
                        y,
                        op: size as u32 | (signed as u32) << 8,
                        at,
                        next,
                        state,
                    });
                } else {
                    let (frame, n) = (self.frame, self.n);
                    let t = self.c(i.ip32());
                    // First in a block (a dispatch entry of the function): EXIT_GAP, as for
                    // traps.
                    let kind = if n == 0 { EXIT_GAP } else { EXIT_NEXT };
                    let x = self.exit(kind, i.ip32(), n, t, frame, 0);
                    self.emit(Op::BrIf(bad, Target::Out(x)));
                }
                match size {
                    4 => {
                        self.set_reg(Register::EAX, q);
                        self.set_reg(Register::EDX, r);
                    }
                    2 => {
                        self.set_reg(Register::AX, q);
                        self.set_reg(Register::DX, r);
                    }
                    _ => {
                        let qb = self.binc(Bin::And, q, 0xff);
                        let rb = self.binc(Bin::And, r, 0xff);
                        let rh = self.binc(Bin::Shl, rb, 8);
                        let ax = self.bin(Bin::Or, qb, rh);
                        self.set_reg(Register::AX, ax);
                    }
                }
                if self.f.tc {
                    self.after_divide_error(bad);
                }
            }
            Mul => {
                // edx:eax = eax * src (dx:ax = ax * src, ax = al * src): CF = OF = the high
                // half nonzero, the other flags kept (runtime interp_isa.rs Mul, ops/math.rs mul).
                let y = self.read(i, 0, size, addr);
                let hi = if size == 4 {
                    let x = self.get_reg(Register::EAX);
                    let lo = self.bin(Bin::Mul, x, y);
                    let hi = self.bin(Bin::MulHU, x, y);
                    self.set_reg(Register::EAX, lo);
                    self.set_reg(Register::EDX, hi);
                    hi
                } else {
                    let (r, bits) = if size == 2 {
                        (Register::AX, 16)
                    } else {
                        (Register::AL, 8)
                    };
                    let x = self.get_reg(r);
                    let p = self.bin(Bin::Mul, x, y);
                    let hi = self.binc(Bin::ShrU, p, bits);
                    if size == 2 {
                        let lo = self.binc(Bin::And, p, 0xffff);
                        self.set_reg(Register::AX, lo);
                        self.set_reg(Register::DX, hi);
                    } else {
                        self.set_reg(Register::AX, p);
                    }
                    hi
                };
                let z = self.emit(Op::Eqz(hi));
                let ovf = self.binc(Bin::Xor, z, 1);
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(CF | OF));
                let o = self.binc(Bin::Shl, ovf, 11);
                let f = self.bin(Bin::Or, kept, ovf);
                let f = self.bin(Bin::Or, f, o);
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Sete | Setne | Setg | Setge | Setl | Setle | Seta | Setae | Setb | Setbe | Sets
            | Setns | Seto | Setno | Setp | Setnp => {
                let v = self.cond(i.condition_code());
                self.write(i, 0, 1, addr, v);
            }
            Cmove | Cmovne | Cmovb | Cmovae | Cmova | Cmovbe | Cmovs | Cmovns | Cmovl | Cmovge
            | Cmovg | Cmovle | Cmovo | Cmovno | Cmovp | Cmovnp => {
                // A memory source is read whatever the condition (supported()).
                let c = self.cond(i.condition_code());
                let s = self.read(i, 1, size, addr);
                let d = self.read(i, 0, size, addr);
                let v = self.emit(Op::Select(c, s, d));
                self.write(i, 0, size, addr, v);
            }
            // Registers or memory with a register (runtime interp_isa.rs Xchg: operand 0 is
            // written first). xchg with memory is locked on x86 (Intel SDM vol. 2D XCHG: the
            // processor's locking protocol applies whatever LOCK's presence). Under TC_ATOMICS:
            // the atomic swap Rust mode emits (codegen/mod.rs, ctx.memory.atomic_swap; issue
            // 2529). Without it, tc's plain read and write are only safe because tc's threads
            // take turns (winapi gil.rs). The memory form is tc only: the JIT has no atomic swap
            // and may run beside other guest threads (THESEUS_THREADS=parallel), so
            // jit_supported leaves it to the interpreter's locked step (issue 2880).
            Xchg if self.f.atomics && addr.is_some() => {
                let r = if i.op0_kind() == OpKind::Register {
                    0
                } else {
                    1
                };
                let v = self.read(i, r, size, addr);
                let a = addr.unwrap();
                let old = self.emit(Op::Swap {
                    size,
                    addr: a,
                    val: v,
                });
                // The swap wrote memory behind the forwarding; its code check, as a store's.
                self.mem.clear();
                self.stores.push((a, size));
                self.write(i, r, size, addr, old);
            }
            Xchg => {
                let a = self.read(i, 0, size, addr);
                let b = self.read(i, 1, size, addr);
                self.write(i, 0, size, addr, b);
                self.write(i, 1, size, addr, a);
            }
            // irops: xadd: the operands' sum to the destination, its old value to the source (SDM
            // vol. 2D XADD; the same register twice: the sum). lock with memory under
            // TC_ATOMICS: the atomic add, as Rust mode's gen_locked.
            Xadd => {
                let b = self.read(i, 1, size, addr);
                let (a, locked) = match addr {
                    Some(at) if self.f.atomics && i.has_lock_prefix() => {
                        let old = self.emit(Op::Locked {
                            op: runtime::tcir::LOCKED_ADD,
                            size,
                            addr: at,
                            val: b,
                        });
                        self.wrote(at, size);
                        (old, true)
                    }
                    _ => (self.read(i, 0, size, addr), false),
                };
                let r = self.bin(Bin::Add, a, b);
                let r = self.mask(r, size);
                self.write(i, 1, size, addr, a);
                if !locked {
                    self.write(i, 0, size, addr, r);
                }
                self.set_pending(Pending {
                    kind: Fk::Add,
                    size,
                    a,
                    b,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            // irops: cmpxchg: the accumulator against the destination, flags as cmp; equal: the
            // destination takes the source, else the accumulator the destination (SDM vol. 2A
            // CMPXCHG). Equal, writing the old value to the accumulator changes nothing.
            Cmpxchg => {
                let acc = match size {
                    1 => Register::AL,
                    2 => Register::AX,
                    _ => Register::EAX,
                };
                let a = self.get_reg(acc);
                let s = self.read(i, 1, size, addr);
                let old = match addr {
                    Some(at) => {
                        let old = self.emit(Op::CmpXchg {
                            locked: self.f.atomics && i.has_lock_prefix(),
                            size,
                            addr: at,
                            expect: a,
                            new: s,
                        });
                        self.wrote(at, size);
                        self.set_reg(acc, old);
                        old
                    }
                    None => {
                        let d = self.read(i, 0, size, addr);
                        let eq = self.bin(Bin::Eq, a, d);
                        let v = self.emit(Op::Select(eq, s, d));
                        // The destination last: it may be the accumulator.
                        self.set_reg(acc, d);
                        self.write(i, 0, size, addr, v);
                        d
                    }
                };
                let r = self.bin(Bin::Sub, a, old);
                let r = self.mask(r, size);
                self.set_pending(Pending {
                    kind: Fk::Sub,
                    size,
                    a,
                    b: old,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            // irops: cmpxchg8b: edx:eax against the 8 bytes; equal: they take ecx:ebx, else
            // edx:eax them; ZF whether equal, the other flags kept (SDM vol. 2A CMPXCHG8B).
            Cmpxchg8b => {
                let at = addr.expect("memory operand");
                let expect = [Register::EAX, Register::EDX].map(|r| self.reg32(r));
                let new = [Register::EBX, Register::ECX].map(|r| self.reg32(r));
                let lo = self.emit(Op::CmpXchg8 {
                    locked: self.f.atomics && i.has_lock_prefix(),
                    addr: at,
                    expect,
                    new,
                });
                let hi = self.emit(Op::CmpXchg8Hi(lo));
                self.wrote(at, 8);
                let l = self.bin(Bin::Eq, lo, expect[0]);
                let h = self.bin(Bin::Eq, hi, expect[1]);
                let eq = self.bin(Bin::And, l, h);
                let zf = self.binc(Bin::Shl, eq, 6);
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !ZF);
                self.flags = Some(self.bin(Bin::Or, kept, zf));
                self.pending = None;
                self.applied = false;
                self.set_reg32(Register::EAX, lo);
                self.set_reg32(Register::EDX, hi);
            }
            Leave => {
                let ebp = self.reg32(Register::EBP);
                let v = self.load(4, false, ebp);
                let sp = self.binc(Bin::Add, ebp, 4);
                self.set_reg32(Register::ESP, sp);
                self.set_reg32(Register::EBP, v);
            }
            Cdq => {
                let eax = self.reg32(Register::EAX);
                let s = self.binc(Bin::ShrS, eax, 31);
                self.set_reg32(Register::EDX, s);
            }
            Cwde => {
                let eax = self.reg32(Register::EAX);
                let s = self.sext(eax, 2);
                self.set_reg32(Register::EAX, s);
            }
            // cwd: dx = ax's sign; cbw: ax = al sign-extended.
            Cwd => {
                let eax = self.reg32(Register::EAX);
                let l = self.binc(Bin::Shl, eax, 16);
                let s = self.binc(Bin::ShrS, l, 31);
                self.set_reg(Register::DX, s);
            }
            Cbw => {
                let eax = self.reg32(Register::EAX);
                let s = self.sext(eax, 1);
                self.set_reg(Register::AX, s);
            }
            // The interpreter's wait does nothing (no pending x87 exceptions); pause is a hint
            // (the spin check, ir::Op::Spin, is the loop head's).
            Nop | Pause | Wait | Prefetcht0 | Prefetcht1 | Prefetcht2 | Prefetchnta | Prefetch
            | Prefetchw => {}
            // tc: no-ops in the model (runtime interp_isa.rs; MMX state is kept apart from the
            // x87's, so emms has nothing to do, nor has 3DNow!'s femms, which is emms but for
            // leaving the registers' contents undefined); mfence a fence where Rust mode emits
            // one. Our cpuid reports no 3DNow!, so only code that doesn't ask reaches a femms
            // (tc codegen/mmx.rs).
            Sfence | Lfence => {}
            Emms | Femms => {
                self.mmx_mode = false;
                self.mmx_dirty = 0;
            }
            Mfence => {
                if self.f.atomics {
                    // A load after the fence reads memory, not a store from before it: another
                    // thread's store may have come between (tests_tso_fence.rs).
                    self.mem.clear();
                    self.emit(Op::Fence);
                }
            }
            // eax's leaf picks a row of Rust mode's table; the flags stay.
            Cpuid => {
                // It serialises (SDM vol. 3A 9.3): as after mfence, a load after it reads memory.
                if self.f.atomics {
                    self.mem.clear();
                }
                let sse = self.f.cpuid.unwrap_or(false);
                let leaf = self.reg32(Register::EAX);
                let rows: Vec<(V, [u32; 4])> = runtime::cpuid_leaves(sse)
                    .iter()
                    .map(|&(l, r)| (self.binc(Bin::Eq, leaf, l), r))
                    .collect();
                let regs = [Register::EAX, Register::EBX, Register::ECX, Register::EDX];
                for (n, &reg) in regs.iter().enumerate() {
                    let mut v = self.c(runtime::CPUID_OTHER[n]);
                    for &(is, r) in rows.iter().rev() {
                        let k = self.c(r[n]);
                        v = self.emit(Op::Select(is, k, v));
                    }
                    self.set_reg(reg, v);
                }
            }
            // DF is outside the pending computation's flags (CF PF ZF SF OF): the word it applies
            // to is cleared or set, and the computation stays pending.
            Cld | Std => {
                let f = self.old_flags();
                let f = if m == Cld {
                    self.binc(Bin::And, f, !DF)
                } else {
                    self.binc(Bin::Or, f, DF)
                };
                self.flags = Some(f);
            }
            // SF ZF AF PF CF from ah (bits 7, 6, 4, 2, 0), the others kept (runtime interp_isa.rs
            // Sahf; fnstsw ax; sahf is the x87 compare idiom).
            Sahf => {
                let f = self.cur_flags();
                let kept = self.binc(Bin::And, f, !(SF | ZF | AF | PF | CF));
                let eax = self.reg32(Register::EAX);
                let ah = self.binc(Bin::ShrU, eax, 8);
                let bits = self.binc(Bin::And, ah, SF | ZF | AF | PF | CF);
                self.flags = Some(self.bin(Bin::Or, kept, bits));
                self.pending = None;
                self.applied = false;
            }
            // ah = SF ZF 0 AF 0 PF 1 CF (Intel SDM vol. 2A LAHF). The flags stay.
            Lahf => {
                let f = self.cur_flags();
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
                let bits = self.binc(Bin::And, f, SF | ZF | AF | PF | CF);
                let ah = self.binc(Bin::Or, bits, 2);
                self.set_reg(Register::AH, ah);
            }
            // One reading of the counter: eax its low half, edx its high (runtime interp_isa.rs
            // Rdtsc, Rust mode's `rdtsc()`); the flags stay.
            Rdtsc => {
                let lo = self.emit(Op::Rdtsc);
                let hi = self.emit(Op::RdtscHi(lo));
                self.set_reg32(Register::EAX, lo);
                self.set_reg32(Register::EDX, hi);
            }
            // smsw r32 (0f 01 /4): CR0; smsw r16: its low word, the register's upper half kept
            // (Intel SDM vol. 2B SMSW). A constant, CR0 as Windows runs a program: PG, WP, NE,
            // ET, MP and PE set (tc codegen misc.rs; runtime interp_isa.rs Smsw).
            Smsw => {
                let r = i.op0_register();
                let v = self.c(if r.size() == 2 { 0x0033 } else { 0x8001_0033 });
                self.set_reg(r, v);
            }
            // pushf(d): pushes the flags word as it is (short compiled form, G13; exact
            // architectural masking stays in the interpreter). pushfw (66 9c) pushes the low 16
            // bits. Not in a DOS program, whose IF is runtime::dos's (front_dos.rs).
            Pushf | Pushfd => {
                let n = if m == Pushf { 2 } else { 4 };
                let f = self.cur_flags();
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
                let esp = self.reg32(Register::ESP);
                let sp = self.binc(Bin::Sub, esp, n as u32);
                self.store(n, sp, f);
                self.set_reg32(Register::ESP, sp);
            }
            // popfw (66 9d): a word into the flags' low half (SDM vol. 2B POPF), which holds
            // every flag of a pending computation; the upper half stays.
            Popf => {
                let esp = self.reg32(Register::ESP);
                let v = self.load(2, false, esp);
                let sp = self.binc(Bin::Add, esp, 2);
                self.set_reg32(Register::ESP, sp);
                let old = self.old_flags();
                let kept = self.binc(Bin::And, old, 0xffff_0000);
                self.flags = Some(self.bin(Bin::Or, kept, v));
                self.pending = None;
                self.applied = false;
            }
            Popfd => {
                let esp = self.reg32(Register::ESP);
                let v = self.load(4, false, esp);
                let sp = self.binc(Bin::Add, esp, 4);
                self.set_reg32(Register::ESP, sp);
                self.flags = Some(v);
                self.pending = None;
                self.applied = false;
            }
            // irops: xlatb, enter, the decimal adjusts.
            // xlatb: al = the byte at ebx + al, ds or ss (flat: supported()); runtime
            // ops/misc.rs xlat.
            Xlatb => {
                let ebx = self.reg32(Register::EBX);
                let al = self.get_reg(Register::AL);
                let a = self.bin(Bin::Add, ebx, al);
                let v = self.load(1, false, a);
                self.set_reg(Register::AL, v);
            }
            // enter size, level (runtime ops/misc.rs enter; Intel SDM vol. 2A ENTER, operand
            // and stack size 32): ebp pushed; for level L > 0 (mod 32), L - 1 enclosing frame
            // pointers copied from [ebp - 4], [ebp - 8] .., each read before its push, then
            // the frame's own pushed; ebp = the frame, esp less `size`.
            Enter => {
                let size = self.read(i, 0, 2, addr);
                let level = i.immediate8_2nd() as u32 % 32;
                let ebp = self.reg32(Register::EBP);
                let esp = self.reg32(Register::ESP);
                let frame = self.binc(Bin::Sub, esp, 4);
                self.store(4, frame, ebp);
                let mut sp = frame;
                if level > 0 {
                    for k in 1..level {
                        let from = self.binc(Bin::Sub, ebp, 4 * k);
                        let v = self.load(4, false, from);
                        sp = self.binc(Bin::Sub, sp, 4);
                        self.store(4, sp, v);
                    }
                    sp = self.binc(Bin::Sub, sp, 4);
                    self.store(4, sp, frame);
                }
                let sp = self.bin(Bin::Sub, sp, size);
                self.set_reg32(Register::EBP, frame);
                self.set_reg32(Register::ESP, sp);
            }
            // aam imm8: ah = al / imm8, al = al % imm8; aad imm8: al = al + ah * imm8, ah = 0
            // (runtime ops/bcd.rs). SF ZF PF from al, CF OF AF cleared: `and al, al`'s
            // computation on the flags with AF (bit 4) cleared. aam 0: a divide error by zero,
            // delivered in place as div's (Intel SDM vol. 2A AAM: #DE for an immediate of 0).
            Aam if i.immediate8() == 0 => {
                let (bad, y) = (self.c(1), self.c(0));
                let state = self.state(self.f.fault_need(), false);
                self.emit(Op::DivError {
                    bad,
                    y,
                    op: 1,
                    at: i.ip32(),
                    next: i.next_ip32(),
                    state,
                });
                self.after_divide_error(bad);
            }
            // Port I/O and cli/sti in Windows code, as Rust mode has them (tc misc.rs): in
            // reads runtime::port_in (Windows 95's virtualized ports), out, cli and sti do
            // nothing. A flat DOS module's are its emulated hardware: refused there
            // (tc codegen/tcir.rs).
            In => {
                let port = if i.op1_kind() == OpKind::Immediate8 {
                    self.read(i, 1, 1, addr)
                } else {
                    self.get_reg(Register::DX)
                };
                let v = self.emit(Op::PortIn(port));
                let v = self.mask(v, size);
                self.write(i, 0, size, addr, v);
            }
            Out | Cli | Sti => {}
            Aam | Aad => {
                let d = i.immediate8() as u32;
                let eax = self.reg32(Register::EAX);
                let al = self.binc(Bin::And, eax, 0xff);
                let r = if m == Aam {
                    // al / d for al < 256: (al * (65536 / d + 1)) >> 16, exact for every d
                    // from 1 to 255 (the error is below 1/256, a quotient's fraction at most
                    // 1 - 1/d).
                    let magic = 65536u32.checked_div(d).unwrap_or(0).wrapping_add(1);
                    let p = self.binc(Bin::Mul, al, magic);
                    let q = self.binc(Bin::ShrU, p, 16);
                    let qd = self.binc(Bin::Mul, q, d);
                    let r = self.bin(Bin::Sub, al, qd);
                    let hi = self.binc(Bin::Shl, q, 8);
                    let ax = self.bin(Bin::Or, hi, r);
                    self.set_reg(Register::AX, ax);
                    r
                } else {
                    let s = self.binc(Bin::ShrU, eax, 8);
                    let ah = self.binc(Bin::And, s, 0xff);
                    let p = self.binc(Bin::Mul, ah, d);
                    let v = self.bin(Bin::Add, al, p);
                    let v = self.binc(Bin::And, v, 0xff);
                    self.set_reg(Register::AX, v);
                    v
                };
                let old = self.old_flags();
                let f = self.binc(Bin::And, old, !AF);
                self.flags = Some(f);
                self.set_pending(Pending {
                    kind: Fk::Logic,
                    size: 1,
                    a: r,
                    b: r,
                    r,
                    keep_cf: false,
                    c: 0,
                    n: 0,
                });
            }
            // aaa, aas, daa, das: the runtime's helper (ops/bcd.rs, as the interpreter and Rust
            // mode run them); af_liveness ensures AF is materialized when reachable here (D2).
            Aaa | Aas | Daa | Das => {
                let op = match m {
                    Aaa => runtime::BCD_AAA,
                    Aas => runtime::BCD_AAS,
                    Daa => runtime::BCD_DAA,
                    _ => runtime::BCD_DAS,
                };
                let f = self.cur_flags();
                let eax = self.reg32(Register::EAX);
                let v = self.emit(Op::Bcd {
                    op,
                    eax,
                    flags: f,
                    at: i.ip32(),
                });
                let nf = self.emit(Op::BcdHi(v));
                self.set_reg32(Register::EAX, v);
                self.flags = Some(nf);
                self.pending = None;
                self.applied = false;
            }
            // CF cleared, set or flipped, the others kept (runtime interp_isa.rs Clc, Stc, Cmc).
            Bt | Bts | Btr | Btc => self.bit_test(i, addr),
            Bsf | Bsr | Tzcnt => self.bit_scan(i, addr),
            Clc | Stc | Cmc => {
                let f = self.cur_flags();
                let f = match m {
                    Clc => self.binc(Bin::And, f, !CF),
                    Stc => self.binc(Bin::Or, f, CF),
                    _ => self.binc(Bin::Xor, f, CF),
                };
                self.flags = Some(f);
                self.pending = None;
                self.applied = false;
            }
            Lea => {
                let a = addr.unwrap();
                self.set_reg(i.op0_register(), a);
            }
            // push, 4 bytes or with the operand-size prefix 2 (Intel SDM vol. 2B PUSH, a
            // 32-bit stack): the operand is read first, so `push sp` stores sp as it was and
            // an operand at [esp + n] is addressed with esp as it was; one store of the
            // operand's size below esp, and esp less that size.
            Push => {
                let n = if i.stack_pointer_increment() == -2 {
                    2
                } else {
                    4
                };
                let v = self.read(i, 0, n, addr);
                let esp = self.reg32(Register::ESP);
                let sp = self.binc(Bin::Sub, esp, n as u32);
                self.store(n, sp, v);
                self.set_reg32(Register::ESP, sp);
            }
            // pop, 4 bytes or 2 (SDM vol. 2B POP): one load at esp, esp more by its size, then
            // the destination: a 16-bit register keeps its upper half, and `pop sp` puts the
            // word into the incremented esp's lower half.
            Pop => {
                let n = if i.stack_pointer_increment() == 2 {
                    2
                } else {
                    4
                };
                let esp = self.reg32(Register::ESP);
                let v = self.load(n, false, esp);
                let sp = self.binc(Bin::Add, esp, n as u32);
                self.set_reg32(Register::ESP, sp);
                if i.op0_kind() == OpKind::Memory {
                    // pop to memory addresses with esp already incremented (Intel SDM vol. 2
                    // POP; runtime interp_isa.rs pop): `addr` was taken with the old esp, the
                    // operand's size lower.
                    let mut a = addr.expect("memory operand");
                    if i.memory_base() == Register::ESP {
                        a = self.binc(Bin::Add, a, n as u32);
                    }
                    self.store(n, a, v);
                } else {
                    self.set_reg(i.op0_register(), v);
                }
            }
            // eax, ecx, edx, ebx, the esp it started with, ebp, esi, edi, downwards (runtime
            // ops/misc.rs pushad; SDM vol. 2B PUSHA/PUSHAD).
            Pushad => {
                let esp = self.reg32(Register::ESP);
                for (k, r) in PUSHAD.into_iter().enumerate() {
                    let v = if r == Register::ESP {
                        esp
                    } else {
                        self.reg32(r)
                    };
                    let a = self.binc(Bin::Sub, esp, 4 * (k as u32 + 1));
                    self.store(4, a, v);
                }
                let sp = self.binc(Bin::Sub, esp, 32);
                // One code check for the 32 bytes.
                let n = self.stores.len();
                self.stores.truncate(n.saturating_sub(PUSHAD.len()));
                self.stores.push((sp, 32));
                self.set_reg32(Register::ESP, sp);
            }
            // The reverse; the stacked esp is skipped (SDM: "ignored").
            Popad => {
                let esp = self.reg32(Register::ESP);
                for (k, r) in PUSHAD.into_iter().enumerate() {
                    if r != Register::ESP {
                        let a = self.binc(Bin::Add, esp, 28 - 4 * k as u32);
                        let v = self.load(4, false, a);
                        self.set_reg32(r, v);
                    }
                }
                let sp = self.binc(Bin::Add, esp, 32);
                self.set_reg32(Register::ESP, sp);
            }
            // pushaw: ax, cx, dx, bx, the sp it started with, bp, si, di (Intel SDM vol. 2B
            // PUSHA/PUSHAD), on esp.
            Pusha => {
                let sp = self.get_reg(Register::SP);
                for r in PUSHAW {
                    let v = if r == Register::SP {
                        sp
                    } else {
                        self.get_reg(r)
                    };
                    self.push(2, v);
                }
            }
            // The reverse; sp's word is skipped, the registers' upper halves stay.
            Popa => {
                for r in PUSHAW.into_iter().rev() {
                    let v = self.pop(2);
                    if r != Register::SP {
                        self.set_reg(r, v);
                    }
                }
            }
            _ => unreachable!("supported() admits only these"),
        }
    }
}

/// pushad's order, first pushed first.
const PUSHAD: [Register; 8] = [
    Register::EAX,
    Register::ECX,
    Register::EDX,
    Register::EBX,
    Register::ESP,
    Register::EBP,
    Register::ESI,
    Register::EDI,
];

/// pushaw's order, first pushed first.
const PUSHAW: [Register; 8] = [
    Register::AX,
    Register::CX,
    Register::DX,
    Register::BX,
    Register::SP,
    Register::BP,
    Register::SI,
    Register::DI,
];

/// Lower a formed region to the IR, its x87 ops for any control word (ir::X87Mode::Generic).
pub fn lower(f: &Formed) -> (Region, Stats) {
    lower_cfg(f, X87Cfg::default())
}

/// Whether lowered instruction `i` rounds by the control word: x87 arithmetic and fsqrt (PC and
/// RC), fst m32 (RC). ir::X87::Arith, X87::Un(FUn::Sqrt), X87::St0F32 (`Fe::x87`).
fn rounds(i: &Instruction) -> bool {
    fop(i.mnemonic()).is_some() || st_rounds(i)
}

/// fsqrt or fst m32 (`rounds`).
fn st_rounds(i: &Instruction) -> bool {
    matches!(i.code(), Code::Fsqrt | Code::Fst_m32fp | Code::Fstp_m32fp)
}

/// The region's x87 mode under `x` (ir::X87Mode::of), from the lowered instructions that round
/// by the control word: Generic when there are none.
fn x87_mode(f: &Formed, x: X87Cfg) -> X87Mode {
    let Some(cw) = x.cw else {
        return X87Mode::Generic;
    };
    let mut any = false;
    let mut arith = false;
    for b in &f.blocks {
        for i in f.instrs.get(b.from..b.to).unwrap_or(&[]) {
            if supported(i) && rounds(i) {
                any = true;
                arith |= !matches!(i.code(), Code::Fst_m32fp | Code::Fstp_m32fp);
            }
        }
    }
    if any {
        X87Mode::of(cw, arith)
    } else {
        X87Mode::Generic
    }
}

/// The counted build's straight run: its Op::Count (the index) and its counts so far.
type Run = Option<(usize, [u32; 2])>;

/// The address of the instruction before the `k`th of a block's `body` (its pc for the first).
fn before(b: &SBlock, body: &[Instruction], k: usize) -> u32 {
    k.checked_sub(1)
        .and_then(|p| body.get(p))
        .map_or(b.pc, |p| p.ip32())
}

/// Put an IR block's ops in its place: `inner[slot]`, or the guest block's own, the next of
/// `r.blocks`.
fn fill(r: &mut Region, inner: &mut [Block], slot: Option<usize>, pc: u32, ops: Vec<Op>) {
    match slot {
        Some(n) => inner[n].ops = ops,
        None => r.blocks.push(Block { pc, ops }),
    }
}

/// Whether `i` is `ffree st(0)`, which already emits `X87::Pop` so an immediately following
/// `fincstp` in the same straight-line run is part of that pop.
fn is_ffree_st0(i: &Instruction) -> bool {
    i.code() == Code::Ffree_sti && i.op0_register() == Register::ST0
}

/// Lower `i`, the `k`th instruction of block `b`'s `body` (or a version's in its place).
/// `prev` is the instruction that immediately precedes `i` in the same run (`body` or the SMC
/// version's `o.instrs`), or `None` at a block head or after an SMC version merge.
#[allow(clippy::too_many_arguments)]
fn step(
    fe: &mut Fe<'_>,
    st: &mut Stats,
    b: &SBlock,
    body: &[Instruction],
    k: usize,
    prev: Option<&Instruction>,
    i: &Instruction,
    run: &mut Run,
) {
    let f = fe.f;
    if f.count && run.is_none() {
        *run = Some((fe.ops.len(), [0, 0]));
        fe.emit(Op::Count([0, 0]));
    }
    let from = fe.ops.len();
    st.instrs += 1;
    // div and idiv: tc only (Op::Div). A divide error leaves at the instruction, which
    // in a JIT region may be its first: the JIT falls back on them instead.
    let ok = if f.tc {
        (supported(i) || f.dos.is_some() || f.real.is_some())
            && (i.mnemonic() != Mnemonic::Cpuid || f.cpuid.is_some())
            // irsimd: fincstp only as the second half of `ffree st(0); fincstp` (a standalone
            // fincstp cannot be lowered safely without x87 tags and is left to the interpreter).
            && (i.mnemonic() != Mnemonic::Fincstp || prev.is_some_and(is_ffree_st0))
    } else {
        let is_ffree0 =
            |x: &Instruction| x.code() == Code::Ffree_sti && x.op0_register() == Register::ST0;
        jit_supported(i)
            || (is_ffree0(i)
                && body
                    .get(k + 1)
                    .is_some_and(|n| n.mnemonic() == Mnemonic::Fincstp))
            || (i.mnemonic() == Mnemonic::Fincstp
                && k.checked_sub(1)
                    .and_then(|p| body.get(p))
                    .is_some_and(is_ffree0))
    };
    if ok {
        if fe.dirty && rounds(i) {
            fe.mode_guard(before(b, body, k), k as u32, f.ip_of(i));
        }
        st.lowered += 1;
        fe.n = k as u32;
        fe.lower(i);
        fe.smc_exit(i, k as u32 + 1);
        fe.note_exit(i, k as u32 + 1);
    } else {
        st.fallbacks += 1;
        fe.fallback((b.from + k) as u32, k as u32 + 1);
        fe.dirty = true;
    }
    if let Some((at, mut n)) = *run {
        let ops = fe.ops.get(from..).unwrap_or(&[]);
        let (helper, leaves) = (ops.iter().any(Op::is_helper), ops.iter().any(may_leave));
        n[usize::from(helper)] += 1;
        fe.ops[at] = Op::Count(n);
        *run = (!leaves).then_some((at, n));
    }
}

/// Lower a formed region to the IR, its x87 ops that round by the control word for `x`'s
/// (ir::X87Mode; deusex-web issue 2620), checked at the entry (wasm.rs) and after whatever may
/// change it (`Fe::mode_guard`).
pub fn lower_cfg(f: &Formed, x: X87Cfg) -> (Region, Stats) {
    let tail_jumps = f.exit_flags();
    let live = liveness(f, &tail_jumps);
    let af_in = af_liveness(f, &tail_jumps);
    let mode = x87_mode(f, x);
    let writes_df = f.instrs.iter().any(|i| {
        matches!(
            i.mnemonic(),
            Mnemonic::Cld
                | Mnemonic::Std
                | Mnemonic::Popf
                | Mnemonic::Popfd
                | Mnemonic::Iret
                | Mnemonic::Iretd
        )
    });
    let mut r = Region {
        pc: f.pc,
        split: f.siblings.is_some(),
        chunks: match (&f.siblings, f.chunk_jumps) {
            (Some(s), Some(_)) => s.clone(),
            _ => HashMap::new(),
        },
        whole: f.chunk_jumps.unwrap_or(0),
        blocks: Vec::with_capacity(f.blocks.len()),
        slots: 0,
        frames: f.frames.clone(),
        entries: Vec::new(),
        stepped: f.stepped.clone(),
        x87: mode,
        dos: f.dos.is_some(),
        writes_df,
        real: f.real.is_some(),
        rep_loops: Vec::new(),
        hooked: false,
        unknown_esp_rets: tail_jumps.unknown_esp_rets,
        drop_ret_flags: !f.returns_flags,
    };
    let mut st = Stats::default();
    // The IR blocks within guest blocks (site versions, and the code after such a site), which
    // follow the guest blocks' own; none is an entry.
    let mut inner: Vec<Block> = Vec::new();
    for (bi, b) in f.blocks.iter().enumerate() {
        let mut fe = Fe::new(f, &live, &af_in, &tail_jumps, bi, mode, x.unnoted);
        let cov = if b.end != End::RepLoop && !f.inner.contains(&b.pc) {
            f.coverage.get(&b.pc).copied()
        } else {
            None
        };
        // TC_COVERAGE: mark the guest block at its entry, before any barrier or spin check.
        if let Some((idx, tick)) = cov {
            fe.emit(Op::Cov { idx, tick });
        }
        // A loop barrier is the head block's first op, as Rust mode's `runtime::loop_barrier()`
        // comes before its spin check and its code. `fe.mem` is empty here (a block's own).
        if f.barriers.contains(&b.pc) {
            fe.emit(Op::Barrier);
        }
        // A spin check heads the loop's head block, before its code (Rust mode's place).
        if b.end != End::RepLoop
            && let Some(&every) = f.spins.get(&b.pc)
        {
            fe.emit(Op::Spin(every));
        }
        let instrs = f.instrs.get(b.from..b.to).unwrap_or(&[]);
        let ends = !matches!(b.end, End::Stop(_) | End::Gap(_, _));
        let body = if ends {
            instrs.split_last().map_or(&[][..], |(_, rest)| rest)
        } else {
            instrs
        };
        // The counted build: the straight run's Op::Count (its index) and its counts so far.
        let mut run: Run = None;
        // The IR block being filled: `inner`'s, or the guest block's own.
        let mut slot: Option<usize> = None;
        // When a guest block begins with `End::Rep` (`rep scas`/`rep cmps`/`rep lods`), split
        // the element loop into an inner block so the per-element back-edge does not re-execute
        // `Op::Cov` on every character/element.
        if b.end == End::Rep && cov.is_some() {
            let inner_idx = inner.len();
            let rep_bi = f.blocks.len() + inner_idx;
            inner.push(Block {
                pc: b.pc,
                ops: Vec::new(),
            });
            let t = fe.within(rep_bi, live[bi], af_in[bi], 0);
            fe.emit(Op::Br(t));
            r.blocks.push(Block {
                pc: b.pc,
                ops: fe.ops,
            });
            fe = Fe::new(f, &live, &af_in, &tail_jumps, bi, mode, x.unnoted);
            fe.rep_self = Some(rep_bi);
            slot = Some(inner_idx);
        }
        let mut k = 0;
        let mut prev: Option<&Instruction> = None;
        while let Some(i) = body.get(k) {
            // Before the instruction's own count: what the guard hands to the interpreter,
            // the interpreter counts.
            let i_pc = f.ip_of(i);
            if let Some(c) = f.checks.get(&i_pc) {
                run = None;
                if let Some(v) = f.versions.get(&i_pc)
                    && k + v.len <= body.len()
                    && v.len != 0
                {
                    // The original here, each version in a block of its own, then a block for
                    // the code after the site, all three with what is known of the state anew.
                    let first = inner.len();
                    let after = first + v.other.len();
                    let to = |n: usize| f.blocks.len() + n;
                    let next = k + v.len;
                    let live_after = live_within(f, &tail_jumps, &live, bi, next);
                    let af_after = af_live_after(f, &tail_jumps, &af_in, bi, next);
                    let pc = |i: Option<&Instruction>| i.map_or(b.pc, |x| f.ip_of(x));
                    inner.extend(v.other.iter().map(|_| Block {
                        pc: i_pc,
                        ops: Vec::new(),
                    }));
                    inner.push(Block {
                        pc: pc(instrs.get(next).or(instrs.last())),
                        ops: Vec::new(),
                    });
                    fe.or_else(c, k as u32, to(first));
                    let mut orig_prev = prev;
                    for (n, i) in body.iter().enumerate().take(next).skip(k) {
                        step(&mut fe, &mut st, b, body, n, orig_prev, i, &mut run);
                        orig_prev = Some(i);
                    }
                    let t = fe.within(to(after), live_after, af_after, next as u32);
                    fe.emit(Op::Br(t));
                    for (n, o) in v.other.iter().enumerate() {
                        let mut e = Fe::new(f, &live, &af_in, &tail_jumps, bi, mode, x.unnoted);
                        (e.patched, e.dirty) = (&o.patched, fe.dirty);
                        if n + 1 < v.other.len() {
                            e.or_else(&o.checks, k as u32, to(first + n + 1));
                        } else {
                            e.guard(i_pc, k as u32, &o.checks);
                        }
                        let (mut run, mut es) = (None, Stats::default());
                        let mut ver_prev = prev;
                        for i in &o.instrs {
                            step(&mut e, &mut es, b, body, k, ver_prev, i, &mut run);
                            ver_prev = Some(i);
                        }
                        st.fallbacks += es.fallbacks;
                        let t = e.within(to(after), live_after, af_after, next as u32);
                        e.emit(Op::Br(t));
                        st.xmm |= e.xmm_used;
                        inner[first + n].ops = e.ops;
                    }
                    let mut e = Fe::new(f, &live, &af_in, &tail_jumps, bi, mode, x.unnoted);
                    e.dirty = fe.dirty;
                    let done = std::mem::replace(&mut fe, e);
                    st.xmm |= done.xmm_used;
                    fill(&mut r, &mut inner, slot, b.pc, done.ops);
                    slot = Some(after);
                    run = None;
                    prev = None;
                    k = next;
                    continue;
                }
                fe.guard(i_pc, k as u32, c);
            }
            step(&mut fe, &mut st, b, body, k, prev, i, &mut run);
            prev = Some(i);
            k += 1;
        }
        // The guard of the block's last instruction, as the body's. Its other versions are the
        // same branch to other targets.
        let at_end = body.len() as u32;
        // (An element loop's guard is its head's.)
        let rep = matches!(b.end, End::Rep | End::RepBulk(_));
        if ends
            && b.end != End::RepLoop
            && let Some(last) = instrs.last()
            && let Some(c) = f.checks.get(&f.ip_of(last))
        {
            let last_pc = f.ip_of(last);
            run = None;
            match f.versions.get(&last_pc) {
                Some(v) if v.len == 1 && !v.other.is_empty() && !rep => {
                    let first = inner.len();
                    let to = |n: usize| f.blocks.len() + n;
                    fe.or_else(c, at_end, to(first));
                    for (n, o) in v.other.iter().enumerate() {
                        let mut e = Fe::new(f, &live, &af_in, &tail_jumps, bi, mode, x.unnoted);
                        if n + 1 < v.other.len() {
                            e.or_else(&o.checks, at_end, to(first + n + 1));
                        } else {
                            e.guard(last_pc, at_end, &o.checks);
                        }
                        if f.count {
                            e.emit(Op::Count([1, 0]));
                        }
                        e.terminate(b.end, o.instrs.first(), instrs.len() as u32);
                        inner.push(Block {
                            pc: last_pc,
                            ops: e.ops,
                        });
                    }
                }
                _ => fe.guard(last_pc, at_end, c),
            }
        }
        if f.count && ends {
            // The block's last instruction (its jump, call or return), counted with the run
            // before it, or alone.
            match run {
                Some((at, [a, h])) => fe.ops[at] = Op::Count([a + 1, h]),
                None => {
                    fe.emit(Op::Count([1, 0]));
                }
            }
        }
        if ends {
            // (An element loop's instruction is its head's, counted there.)
            if b.end != End::RepLoop {
                st.instrs += 1;
                st.lowered += 1;
            }
            // Its successors in the region start under the region's mode (a block starts clean);
            // leaving the region, the next entry checks it.
            if fe.dirty
                && !f.succ(bi, &tail_jumps).0.is_empty()
                && let Some(last) = instrs.last()
            {
                fe.mode_guard(before(b, body, body.len()), at_end, f.ip_of(last));
            }
        }
        fe.terminate(b.end, instrs.last(), instrs.len() as u32);
        st.xmm |= fe.xmm_used;
        fill(&mut r, &mut inner, slot, b.pc, fe.ops);
    }
    r.blocks.append(&mut inner);
    if let Some(d) = &f.dos {
        dos::poll_loop_heads(f, d, &mut r);
    }
    if let Some(rf) = &f.real {
        real::poll_loop_heads(f, rf, &mut r);
    }
    st.ops = r.blocks.iter().map(|b| b.ops.len() as u32).sum();
    (r, st)
}

/// Lowering statistics: guest instructions, lowered and fallbacks; IR ops.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub instrs: u32,
    pub lowered: u32,
    pub fallbacks: u32,
    pub ops: u32,
    /// The vector registers the lowered code uses (bit r: xmm r, bit 8 + r: mm r), in the state
    /// struct (`ir::S_XMM`, `ir::S_MM`), and `X87_USED` for the x87 stack, control word and
    /// condition codes (`ir::S_FTOP`, `ir::S_ST`, `ir::S_FCW`, `ir::S_FCC`): the host copies
    /// them in and out around the region and its fallbacks.
    pub xmm: u32,
}

/// Stats::xmm's bit for the x87 stack.
pub const X87_USED: u32 = 1 << 16;
/// Stats::xmm's bit for MXCSR (copied into `ir::S_MXCSR` for regions that execute `stmxcsr`).
pub const MXCSR_USED: u32 = 1 << 17;

/// An op after which the code may not run on to the next instruction: a call (the callee may
/// unwind), a divide error, a fallback, an exit; ends a counted run (`Op::Count`).
fn may_leave(op: &Op) -> bool {
    match op {
        Op::Call(_) | Op::Ext { .. } | Op::Fallback { .. } | Op::DivError { .. } => true,
        Op::Br(t) | Op::BrIf(_, t) => matches!(t, Target::Out(_)),
        _ => op.is_helper(),
    }
}

/// A jump from `at` to `target` is a back edge (the interpreter's `body`: `t <= at`).
fn is_back(target: u32, at: u32) -> bool {
    target <= at
}

fn is_high_byte(r: Register) -> bool {
    matches!(r, Register::AH | Register::CH | Register::DH | Register::BH)
}

fn mask_of(size: u8) -> u32 {
    match size {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    }
}

/// The string instructions `string_step` lowers: 32-bit addressing, no segment override (es is
/// ds's base in Win32 code), not the SSE movsd/cmpsd (which share the mnemonics).
/// tc: loop, loope and loopne counting in ecx, or in cx (a 0x67 prefix), and jcxz, to a 32-bit
/// target. The JIT's `decode` stops at them.
fn tc_loop(i: &Instruction) -> bool {
    matches!(
        i.code(),
        Code::Loop_rel8_32_ECX
            | Code::Loope_rel8_32_ECX
            | Code::Loopne_rel8_32_ECX
            | Code::Loop_rel8_32_CX
            | Code::Loope_rel8_32_CX
            | Code::Loopne_rel8_32_CX
            | Code::Jcxz_rel8_32
    ) && i.op0_kind() == OpKind::NearBranch32
}

/// The register a loop or jecxz counts in: cx under a 0x67 prefix, else ecx.
fn counter(i: &Instruction) -> Register {
    match i.code() {
        Code::Loop_rel8_32_CX
        | Code::Loope_rel8_32_CX
        | Code::Loopne_rel8_32_CX
        | Code::Jcxz_rel8_32 => Register::CX,
        _ => Register::ECX,
    }
}

/// The segment register moves the front end lowers (tc only: `Fe::sreg`): 32-bit push
/// and pop (not of cs), mov to (not cs) and from one, and the far pointer loads.
fn sreg_code(c: Code) -> bool {
    use Code::*;
    matches!(
        c,
        Pushd_CS
            | Pushd_SS
            | Pushd_DS
            | Pushd_ES
            | Pushd_FS
            | Pushd_GS
            | Popd_SS
            | Popd_DS
            | Popd_ES
            | Popd_FS
            | Popd_GS
            | Mov_Sreg_r32m16
            | Mov_Sreg_rm16
            | Mov_r32m16_Sreg
            | Mov_rm16_Sreg
            | Les_r32_m1632
            | Les_r16_m1616
            | Lds_r32_m1632
            | Lds_r16_m1616
            | Lfs_r32_m1632
            | Lfs_r16_m1616
            | Lgs_r32_m1632
            | Lgs_r16_m1616
            | Lss_r32_m1632
            | Lss_r16_m1616
    )
}

/// tc: an explicit cs, es or gs override adds no base in 32-bit Windows code, as Rust mode
/// addresses it (tc codegen gen_addr_offset: only fs has one, fs_base); without the override
/// the operand is the ds/ss one `mem_ok` takes. String instructions keep theirs (their steps
/// don't read it).
pub fn tc_flat_segment(mut i: Instruction) -> Instruction {
    if matches!(
        i.segment_prefix(),
        Register::CS | Register::ES | Register::GS
    ) && !is_string(&i)
    {
        i.set_segment_prefix(Register::None);
    }
    i
}

fn is_string(i: &Instruction) -> bool {
    use Mnemonic::*;
    matches!(
        i.mnemonic(),
        Movsb
            | Movsw
            | Movsd
            | Stosb
            | Stosw
            | Stosd
            | Lodsb
            | Lodsw
            | Lodsd
            | Cmpsb
            | Cmpsw
            | Cmpsd
            | Scasb
            | Scasw
            | Scasd
    ) && (0..i.op_count()).all(|n| {
        matches!(
            i.op_kind(n),
            OpKind::MemorySegESI | OpKind::MemoryESEDI | OpKind::Register
        )
    }) && (0..i.op_count())
        .any(|n| matches!(i.op_kind(n), OpKind::MemorySegESI | OpKind::MemoryESEDI))
        && i.segment_prefix() == Register::None
}

fn is_cmps_scas(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(m, Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd)
}

fn string_size(i: &Instruction) -> u8 {
    use Mnemonic::*;
    match i.mnemonic() {
        Movsb | Stosb | Lodsb | Cmpsb | Scasb => 1,
        Movsw | Stosw | Lodsw | Cmpsw | Scasw => 2,
        _ => 4,
    }
}

fn op_size(i: &Instruction, n: u32) -> u8 {
    match i.op_kind(n) {
        OpKind::Register => i.op_register(n).size() as u8,
        OpKind::Memory => i.memory_size().size() as u8,
        OpKind::Immediate8 => 1,
        OpKind::Immediate16 | OpKind::Immediate8to16 => 2,
        _ => 4,
    }
}

/// An 8 or 16-bit shift by an immediate whose masked count is at least the operand's width.
fn past_width(i: &Instruction) -> bool {
    matches!(
        i.mnemonic(),
        Mnemonic::Shl | Mnemonic::Sal | Mnemonic::Shr | Mnemonic::Sar
    ) && i.op_count() == 2
        && i.op1_kind() == OpKind::Immediate8
        && i.immediate8() as u32 & 31 >= op_size(i, 0) as u32 * 8
}

/// Whether the front end lowers `i` (else it is a fallback).
/// What the JIT lowers: `supported` but for the tc-only forms. div and idiv: a divide error
/// leaves at the instruction, which in a JIT region may be its first. fsin, fcos: the wasm
/// backend has no libm. rdtsc, f2xm1 .. fyl2xp1, rcp/rsqrt: runtime externs (`tcir_*`).
/// pushfd/popfd, pushfw/popfw and the single min/max: lowered for tc first, the JIT's regions
/// unchanged.
/// fnstenv .. frstor: tc's helper call (`tcir_fpu_image`). The segment register moves: tc's
/// state words (`TC_SREGS`). The fences, emms, femms, bt .. btc, bsf/bsr/tzcnt, haddps/hsubps,
/// movntq, the XMM packssdw, the rounding conversions (`Op::F32ToI32Near`), bswap and smsw: tc
/// only.
pub fn jit_supported(i: &Instruction) -> bool {
    supported(i)
        // irops: tc only (Op::Locked; rcl, and the rotates by cl, which no JIT test runs yet).
        && !i.has_lock_prefix()
        // xchg with memory: locked without the prefix (SDM XCHG). The JIT's lowering is a
        // plain read and write, not atomic beside parallel guest threads, so the interpreter's
        // locked step runs it (interp_isa.rs lockish; issue 2880).
        && !(i.mnemonic() == Mnemonic::Xchg
            && (i.op0_kind() == OpKind::Memory || i.op1_kind() == OpKind::Memory))
        && !(matches!(
            i.mnemonic(),
            Mnemonic::Rol | Mnemonic::Ror | Mnemonic::Rcr
        ) && i.op1_kind() == OpKind::Register)
        // tc only: the 8 and 16-bit shifts by an immediate of at least the width.
        && !past_width(i)
        // The 16-bit pushes and pops: lowered for tc only (tests_tcfn_push16).
        && !(matches!(i.mnemonic(), Mnemonic::Push | Mnemonic::Pop)
            && i.stack_pointer_increment().abs() == 2)
        && !matches!(
            i.mnemonic(),
            Mnemonic::Div
                | Mnemonic::Idiv
                | Mnemonic::Fsin
                | Mnemonic::Fcos
                | Mnemonic::Fptan
                | Mnemonic::Fsincos
                | Mnemonic::Fpatan
                | Mnemonic::Cpuid
                | Mnemonic::F2xm1
                | Mnemonic::Fscale
                | Mnemonic::Fyl2x
                | Mnemonic::Fyl2xp1
                | Mnemonic::Rdtsc
                | Mnemonic::Pushfd
                | Mnemonic::Popfd
                // pause: tc only. tc's hand-over is its loop head's spin check (Op::Spin, tc
                // only) and the lowering of pause itself does nothing; a JIT region falls back
                // on it, so the interpreter's pause hands the turn over (runtime spin_wait), as
                // before tc IR lowered it (tests_codewrite codewrite_other_thread_at_hand_over).
                | Mnemonic::Pause
                // irops
                | Mnemonic::Xadd
                | Mnemonic::Cmpxchg
                | Mnemonic::Cmpxchg8b
                | Mnemonic::Xlatb
                | Mnemonic::Rcl
                | Mnemonic::Enter
                | Mnemonic::Aam
                | Mnemonic::In
                | Mnemonic::Out
                | Mnemonic::Cli
                | Mnemonic::Sti
                | Mnemonic::Aad
                | Mnemonic::Aaa
                | Mnemonic::Aas
                | Mnemonic::Daa
                | Mnemonic::Das
                | Mnemonic::Minss
                | Mnemonic::Maxss
                | Mnemonic::Minps
                | Mnemonic::Maxps
                | Mnemonic::Rcpss
                | Mnemonic::Rsqrtss
                | Mnemonic::Rcpps
                | Mnemonic::Rsqrtps
                | Mnemonic::Cmppd
                | Mnemonic::Cmpss
                | Mnemonic::Unpckhps
                | Mnemonic::Psllq
                | Mnemonic::Psrlq
                | Mnemonic::Addpd
                | Mnemonic::Subpd
                | Mnemonic::Mulpd
                | Mnemonic::Divpd
                | Mnemonic::Minpd
                | Mnemonic::Maxpd
                | Mnemonic::Sqrtpd
                | Mnemonic::Cvtdq2pd
                | Mnemonic::Unpcklpd
                | Mnemonic::Unpckhpd
                | Mnemonic::Pshufd
                | Mnemonic::Pcmpeqd
                | Mnemonic::Paddq
                | Mnemonic::Psubq
                | Mnemonic::Pmaxsw
                | Mnemonic::Pminsw
                | Mnemonic::Pextrw
                | Mnemonic::Pinsrw
                | Mnemonic::Pmovmskb
                | Mnemonic::Fnstenv
                | Mnemonic::Fstenv
                | Mnemonic::Fldenv
                | Mnemonic::Fnsave
                | Mnemonic::Fsave
                | Mnemonic::Frstor
                | Mnemonic::Sfence
                | Mnemonic::Lfence
                | Mnemonic::Mfence
                | Mnemonic::Emms
                | Mnemonic::Femms
                | Mnemonic::Bt
                | Mnemonic::Bts
                | Mnemonic::Btr
                | Mnemonic::Btc
                | Mnemonic::Bsf
                | Mnemonic::Bsr
                | Mnemonic::Tzcnt
                | Mnemonic::Haddps
                | Mnemonic::Hsubps
                | Mnemonic::Movntq
                | Mnemonic::Cvtps2pi
                | Mnemonic::Cvttps2dq
                | Mnemonic::Cvtps2dq
                | Mnemonic::Cvtss2si
                // irsimd: lowered for tc first.
                | Mnemonic::Divss
                | Mnemonic::Divps
                | Mnemonic::Sqrtss
                | Mnemonic::Sqrtps
                | Mnemonic::Fxam
                | Mnemonic::Fprem
                | Mnemonic::Fprem1
                | Mnemonic::Fcomi
                | Mnemonic::Fcomip
                | Mnemonic::Fucomi
                | Mnemonic::Fucomip
                | Mnemonic::Fcmovb
                | Mnemonic::Fcmovnb
                | Mnemonic::Fcmove
                | Mnemonic::Fcmovne
                | Mnemonic::Fcmovbe
                | Mnemonic::Fcmovnbe
                | Mnemonic::Fcmovu
                | Mnemonic::Fcmovnu
                | Mnemonic::Fninit
                | Mnemonic::Ffree
                | Mnemonic::Fincstp
                | Mnemonic::Fisttp
                | Mnemonic::Fxsave
                | Mnemonic::Fxrstor
                | Mnemonic::Addsubpd
                | Mnemonic::Addsubps
                | Mnemonic::Comiss
                | Mnemonic::Cvtdq2ps
                | Mnemonic::Cvtpd2dq
                | Mnemonic::Cvtpd2ps
                | Mnemonic::Cvtps2pd
                | Mnemonic::Cvtsd2ss
                | Mnemonic::Cvtss2sd
                | Mnemonic::Cvttpd2dq
                | Mnemonic::Haddpd
                | Mnemonic::Hsubpd
                | Mnemonic::Lddqu
                | Mnemonic::Ldmxcsr
                | Mnemonic::Movddup
                | Mnemonic::Movntdq
                | Mnemonic::Movntpd
                | Mnemonic::Movntps
                | Mnemonic::Movshdup
                | Mnemonic::Movsldup
                | Mnemonic::Shufpd
                | Mnemonic::Ucomiss
                | Mnemonic::Lahf
                | Mnemonic::Movnti
                | Mnemonic::Fstpnce
                | Mnemonic::Ffreep
                | Mnemonic::Fneni
                | Mnemonic::Fndisi
                | Mnemonic::Fdecstp
                | Mnemonic::Fxtract
                | Mnemonic::Fbld
                | Mnemonic::Fbstp
                | Mnemonic::Cvtpi2pd
                | Mnemonic::Cvtpd2pi
                | Mnemonic::Cvttpd2pi
                // Lowered for tc only (tests_tcfn_*); the JIT's regions are unchanged.
                | Mnemonic::Bswap
                | Mnemonic::Pushf
                | Mnemonic::Popf
                | Mnemonic::Smsw
                | Mnemonic::Pusha
                | Mnemonic::Popa
                | Mnemonic::Prefetch
                | Mnemonic::Prefetchw
        )
        && i.code() != Code::Fstp_sti_DFD0
        && i.code() != Code::Fstp_sti_DFD8
        && i.code() != Code::Cmpsd_xmm_xmmm64_imm8
        && !vec_tc_code(i.code())
        && i.code() != Code::Fld_m80fp
        && i.code() != Code::Packssdw_xmm_xmmm128
        && !sreg_code(i.code())
}

pub fn supported(i: &Instruction) -> bool {
    use Mnemonic::*;
    if i.has_rep_prefix() || i.has_repne_prefix() {
        return false;
    }
    // irops: lock only on the read-modify-writes to memory that lower as Op::Locked (Rust
    // mode's gen_locked forms; the others stay refused), and on xchg with memory, which is
    // locked without it: the same lowering.
    if i.has_lock_prefix()
        && !(matches!(
            i.mnemonic(),
            Add | Sub | And | Or | Xor | Inc | Dec | Xadd | Cmpxchg | Cmpxchg8b | Xchg
        ) && i.op0_kind() == OpKind::Memory)
    {
        return false;
    }
    // One iteration (the rep forms: tc's End::Rep blocks).
    if is_string(i) {
        return true;
    }
    // Segment register moves (tc only); not mov cs, (a #UD).
    if sreg_code(i.code()) {
        return !(i.op_kind(0) == OpKind::Register
            && i.op0_register() == Register::CS
            && matches!(i.code(), Code::Mov_Sreg_r32m16 | Code::Mov_Sreg_rm16))
            && (0..i.op_count()).all(|n| i.op_kind(n) != OpKind::Memory || mem_ok(i));
    }
    // The memory forms take 2, 4 or 8 bytes, which mem_ok's address forms cover.
    if x87_code(i.code()) {
        return (0..i.op_count()).all(|n| i.op_kind(n) != OpKind::Memory || mem_ok(i));
    }
    // irsimd: the store at [edi], in the segments mem_ok takes.
    if matches!(
        i.code(),
        Code::Maskmovq_rDI_mm_mm | Code::Maskmovdqu_rDI_xmm_xmm
    ) {
        return i.op0_kind() == OpKind::MemorySegEDI
            && matches!(
                i.memory_segment(),
                Register::DS | Register::SS | Register::FS
            );
    }
    let m = i.mnemonic();
    // Hints, no fault and no architectural effect (runtime interp_isa.rs: no-ops).
    // 3DNow!'s prefetch and prefetchw (0f 0d /0, /1) too, tc only: on a processor without
    // 3DNow! they are prefetchw or a no-op (Intel SDM vol. 2B PREFETCHW), never a fault.
    if matches!(
        m,
        Prefetcht0 | Prefetcht1 | Prefetcht2 | Prefetchnta | Prefetch | Prefetchw
    ) {
        return mem_ok(i);
    }
    let sse = is_sse(m) || vec_code(i.code()) || sd_code(i.code());
    // The lowering is leave's 32-bit form; 66-prefixed leave pops bp.
    if m == Leave && i.code() != Code::Leaved {
        return false;
    }
    // irops: xlatb through ds or ss with ebx (flat), enter's 32-bit form, the decimal
    // adjusts, port I/O and cli/sti as Windows code has them. tc only (jit_supported).
    match m {
        Xlatb => {
            return matches!(i.memory_segment(), Register::DS | Register::SS)
                && i.memory_base() == Register::EBX;
        }
        Enter => return i.code() == Code::Enterd_imm16_imm8,
        Cmpxchg8b => return i.op0_kind() == OpKind::Memory && mem_ok(i),
        Aam | Aad | Aaa | Aas | Daa | Das | In | Out | Cli | Sti => return true,
        _ => {}
    }
    if !matches!(
        m,
        Mov | Movnti
            | Movzx
            | Movsx
            | Add
            | Sub
            | And
            | Or
            | Xor
            | Cmp
            | Test
            | Inc
            | Dec
            | Lea
            | Push
            | Pop
            | Pushad
            | Popad
            | Pusha
            | Popa
            | Not
            | Neg
            | Adc
            | Sbb
            | Shl
            | Sal
            | Shr
            | Sar
            | Rcl
            | Rcr
            | Rol
            | Ror
            | Imul
            | Mul
            | Div
            | Idiv
            | Xchg
            | Leave
            | Cdq
            | Cwde
            | Cwd
            | Cbw
            | Nop
            | Pause
            | Clc
            | Stc
            | Cmc
            | Shld
            | Shrd
            | Cpuid
            | Rdtsc
            | Smsw
            | Pushf
            | Popf
            | Pushfd
            | Popfd
            | Wait
            | Cld
            | Std
            | Lahf
            | Sahf
            | Sfence
            | Lfence
            | Mfence
            | Emms
            | Femms
            | Bt
            | Bts
            | Btr
            | Btc
            | Bsf
            | Bsr
            | Tzcnt
            | Xadd
            | Cmpxchg
            | Bswap
    ) && !is_setcc(m)
        && !is_cmov(m)
        && !sse
    {
        return false;
    }
    for n in 0..i.op_count() {
        match i.op_kind(n) {
            OpKind::Register => {
                let r = i.op_register(n);
                if !(r.is_gpr32()
                    || r.is_gpr16()
                    || r.is_gpr8()
                    || sse && (r.is_xmm() || r.is_mm()))
                {
                    return false;
                }
            }
            OpKind::Memory => {
                if !mem_ok(i) {
                    return false;
                }
                if !matches!(i.memory_size().size(), 1 | 2 | 4) && m != Lea && !sse {
                    return false;
                }
            }
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::NearBranch32 => {}
            _ => return false,
        }
    }
    match m {
        // Pushes and pops of registers, immediates and memory: 32-bit, and 16-bit under the
        // operand-size prefix (66 50+rw, 66 ff /6, 66 68 iw, 66 6a ib; 66 58+rw, 66 8f /0),
        // which move esp by 2.
        Push => match (i.stack_pointer_increment(), i.op0_kind()) {
            (-4, OpKind::Register) => i.op0_register().is_gpr32(),
            (-2, OpKind::Register) => i.op0_register().is_gpr16(),
            (-4 | -2, _) => true,
            _ => false,
        },
        Pop => match (i.stack_pointer_increment(), i.op0_kind()) {
            (4, OpKind::Register) => i.op0_register().is_gpr32(),
            (2, OpKind::Register) => i.op0_register().is_gpr16(),
            (4 | 2, OpKind::Memory) => true,
            _ => false,
        },
        Lea => i.op0_register().is_gpr32() || i.op0_register().is_gpr16(),
        // r/m16, r16 or r/m32, r32, by imm8 or cl.
        Shld | Shrd => {
            matches!(op_size(i, 0), 2 | 4)
                && (i.op2_kind() == OpKind::Immediate8
                    || i.op2_kind() == OpKind::Register && i.op2_register() == Register::CL)
        }
        Shl | Sal | Shr | Sar if i.op1_kind() == OpKind::Register => {
            // By cl, at any size (8 and 16-bit counts can pass the width).
            i.op_count() == 2 && i.op1_register() == Register::CL
        }
        Shl | Sal | Shr | Sar => i.op_count() == 2 && i.op1_kind() == OpKind::Immediate8,
        // rol/ror by an immediate; a masked count of 0 changes nothing (no flags either).
        // irops: or by cl, any size (a masked count of 0 changes nothing). rcl and rcr too,
        // where a count of the width + 1 changes nothing either.
        Rol | Ror | Rcl | Rcr => {
            i.op_count() == 2
                && (i.op1_kind() == OpKind::Immediate8
                    || i.op1_kind() == OpKind::Register && i.op1_register() == Register::CL)
        }
        Imul if i.op_count() == 1 => matches!(op_size(i, 0), 1 | 2 | 4),
        Imul => i.op_count() >= 2 && matches!(op_size(i, 0), 2 | 4),
        Mul | Div | Idiv => i.op_count() == 1 && matches!(op_size(i, 0), 1 | 2 | 4),
        // r/m16 or r/m32, by a register or an immediate.
        Bt | Bts | Btr | Btc => i.op_count() == 2 && matches!(op_size(i, 0), 2 | 4),
        // r16, r/m16 or r32, r/m32.
        Bsf | Bsr | Tzcnt => i.op_count() == 2 && matches!(op_size(i, 0), 2 | 4),
        // A 32-bit register. With a 16-bit one (66 0f c8+rd) the result is undefined (Intel
        // SDM vol. 2A BSWAP): not lowered.
        Bswap => i.code() == Code::Bswap_r32,
        // Into a register, 16 or 32 bits.
        Smsw => i.op0_kind() == OpKind::Register,
        // Its forms are the codes themselves.
        _ if vec_code(i.code()) || sd_code(i.code()) => true,
        // xmm, xmm/mem or mem, xmm: 4 bytes of memory for the scalar ones, 16 for the moves.
        // cmpps xmm, xmm/m128, imm8.
        _ if sse => {
            let cmp = matches!(m, Cmpps | Cmppd | Cmpss);
            i.op_count() == if cmp { 3 } else { 2 }
                && (!cmp || i.op0_kind() == OpKind::Register)
                && (0..2).all(|n| i.op_kind(n) != OpKind::Register || i.op_register(n).is_xmm())
                && (0..2).all(|n| {
                    i.op_kind(n) != OpKind::Memory
                        || i.memory_size().size() == if is_sse_scalar(m) { 4 } else { 16 }
                })
        }
        Xchg => i.op1_kind() == OpKind::Register || i.op0_kind() == OpKind::Register,
        // A memory source too: the processor reads it whatever the condition (Intel SDM vol. 2
        // CMOVcc, Operation: temp := SRC first), so a program that runs natively has it
        // mapped. (The interpreter reads it only when the condition holds: the same values.)
        _ if is_cmov(m) => op_size(i, 0) != 1,
        _ => true,
    }
}

/// The scalar SSE2 double forms lowered (`Fe::sd`): movsd, movapd/movupd, movlpd/movhpd, the
/// arithmetic, comisd/ucomisd, cvtsi2sd and cvt(t)sd2si.
fn sd_code(c: Code) -> bool {
    use Code::*;
    matches!(
        c,
        Movsd_xmm_xmmm64
            | Movsd_xmmm64_xmm
            | Movapd_xmm_xmmm128
            | Movapd_xmmm128_xmm
            | Movupd_xmm_xmmm128
            | Movupd_xmmm128_xmm
            | Movlpd_xmm_m64
            | Movlpd_m64_xmm
            | Movhpd_xmm_m64
            | Movhpd_m64_xmm
            | Movlps_xmm_m64
            | Movlps_m64_xmm
            | Movhps_xmm_m64
            | Movhps_m64_xmm
            | Movhlps_xmm_xmm
            | Movlhps_xmm_xmm
            | Cvtsi2ss_xmm_rm32
            | Stmxcsr_m32
            | Addsd_xmm_xmmm64
            | Subsd_xmm_xmmm64
            | Mulsd_xmm_xmmm64
            | Divsd_xmm_xmmm64
            | Minsd_xmm_xmmm64
            | Maxsd_xmm_xmmm64
            | Sqrtsd_xmm_xmmm64
            | Comisd_xmm_xmmm64
            | Ucomisd_xmm_xmmm64
            | Cvtsi2sd_xmm_rm32
            | Cvttsd2si_r32_xmmm64
            | Cvtsd2si_r32_xmmm64
            | Addpd_xmm_xmmm128
            | Subpd_xmm_xmmm128
            | Mulpd_xmm_xmmm128
            | Divpd_xmm_xmmm128
            | Minpd_xmm_xmmm128
            | Maxpd_xmm_xmmm128
            | Sqrtpd_xmm_xmmm128
            | Cvtdq2pd_xmm_xmmm64
            | Unpcklpd_xmm_xmmm128
            | Unpckhpd_xmm_xmmm128
            // irsimd:
            | Cvtss2sd_xmm_xmmm32
            | Cvtps2pd_xmm_xmmm64
            | Cvtsd2ss_xmm_xmmm64
            | Cvtpd2ps_xmm_xmmm128
            | Cvtpd2dq_xmm_xmmm128
            | Cvttpd2dq_xmm_xmmm128
            | Addsubpd_xmm_xmmm128
            | Haddpd_xmm_xmmm128
            | Hsubpd_xmm_xmmm128
            | Shufpd_xmm_xmmm128_imm8
            | Movddup_xmm_xmmm64
            | Cmpsd_xmm_xmmm64_imm8
            | Ldmxcsr_m32
    )
}

/// The MMX and SSE integer forms lowered (`Fe::vec`): movd, movq, movntq, packssdw (MMX and,
/// tc only, XMM), the conversions from singles (truncating; rounding, tc only), and
/// `packed_code`'s.
fn vec_code(c: Code) -> bool {
    use Code::*;
    packed_code(c)
        || matches!(
            c,
            Movd_mm_rm32
                | Movd_rm32_mm
                | Movd_xmm_rm32
                | Movd_rm32_xmm
                | Movq_mm_mmm64
                | Movq_mmm64_mm
                | Movq_xmm_xmmm64
                | Movq_xmmm64_xmm
                | Packssdw_mm_mmm64
                | Cvttps2pi_mm_xmmm64
                | Cvttss2si_r32_xmmm32
                | Movntq_m64_mm
                | Packssdw_xmm_xmmm128
                | Cvtps2pi_mm_xmmm64
                | Cvttps2dq_xmm_xmmm128
                | Cvtps2dq_xmm_xmmm128
                | Cvtss2si_r32_xmmm32
                | Movmskps_r32_xmm
                | Movmskpd_r32_xmm
        )
}

/// The packed forms lowered per lane (`Fe::packed`), MMX and XMM alike: the logic ops, dword and
/// word adds and subtracts, psubusw, the dword shifts, the word and dword unpacks, shufps and
/// the single add/sub/mul.
fn packed_code(c: Code) -> bool {
    use Code::*;
    matches!(
        c,
        Por_mm_mmm64
            | Por_xmm_xmmm128
            | Pand_mm_mmm64
            | Pand_xmm_xmmm128
            | Pxor_mm_mmm64
            | Pxor_xmm_xmmm128
            | Paddd_mm_mmm64
            | Paddd_xmm_xmmm128
            | Psubd_mm_mmm64
            | Psubd_xmm_xmmm128
            | Paddw_mm_mmm64
            | Paddw_xmm_xmmm128
            | Psubw_mm_mmm64
            | Psubw_xmm_xmmm128
            | Psubusw_mm_mmm64
            | Psubusw_xmm_xmmm128
            | Pslld_mm_imm8
            | Pslld_xmm_imm8
            | Psrld_mm_imm8
            | Psrld_xmm_imm8
            | Psrad_mm_imm8
            | Psrad_xmm_imm8
            | Pslld_mm_mmm64
            | Pslld_xmm_xmmm128
            | Psrld_mm_mmm64
            | Psrld_xmm_xmmm128
            | Psrad_mm_mmm64
            | Psrad_xmm_xmmm128
            | Punpcklwd_mm_mmm32
            | Punpcklwd_xmm_xmmm128
            | Punpckhwd_mm_mmm64
            | Punpckhwd_xmm_xmmm128
            | Punpckldq_mm_mmm32
            | Punpckldq_xmm_xmmm128
            | Punpckhdq_mm_mmm64
            | Punpckhdq_xmm_xmmm128
            | Shufps_xmm_xmmm128_imm8
            | Addps_xmm_xmmm128
            | Subps_xmm_xmmm128
            | Mulps_xmm_xmmm128
            // irsimd:
            | Divps_xmm_xmmm128
            | Sqrtps_xmm_xmmm128
            | Paddsw_mm_mmm64
            | Paddsw_xmm_xmmm128
            | Psubsw_mm_mmm64
            | Psubsw_xmm_xmmm128
            | Punpcklbw_mm_mmm32
            | Punpcklbw_xmm_xmmm128
            | Punpckhbw_mm_mmm64
            | Punpckhbw_xmm_xmmm128
            | Andps_xmm_xmmm128
            | Andpd_xmm_xmmm128
            | Andnps_xmm_xmmm128
            | Andnpd_xmm_xmmm128
            | Orps_xmm_xmmm128
            | Orpd_xmm_xmmm128
            | Xorps_xmm_xmmm128
            | Xorpd_xmm_xmmm128
            | Pandn_mm_mmm64
            | Pandn_xmm_xmmm128
            | Pmullw_mm_mmm64
            | Pmullw_xmm_xmmm128
            | Pmulhw_mm_mmm64
            | Pmulhw_xmm_xmmm128
            | Pmulhuw_mm_mmm64
            | Pmulhuw_xmm_xmmm128
            | Psllw_mm_imm8
            | Psllw_xmm_imm8
            | Psrlw_mm_imm8
            | Psrlw_xmm_imm8
            | Psraw_mm_imm8
            | Psraw_xmm_imm8
            | Psllw_mm_mmm64
            | Psllw_xmm_xmmm128
            | Psrlw_mm_mmm64
            | Psrlw_xmm_xmmm128
            | Psraw_mm_mmm64
            | Psraw_xmm_xmmm128
            | Psllq_mm_imm8
            | Psllq_xmm_imm8
            | Psrlq_mm_imm8
            | Psrlq_xmm_imm8
            | Psllq_mm_mmm64
            | Psllq_xmm_xmmm128
            | Psrlq_mm_mmm64
            | Psrlq_xmm_xmmm128
            | Pshufd_xmm_xmmm128_imm8
            | Pcmpeqd_xmm_xmmm128
            | Paddq_xmm_xmmm128
            | Psubq_xmm_xmmm128
            | Pmaxsw_xmm_xmmm128
            | Pminsw_xmm_xmmm128
            | Pextrw_r32_xmm_imm8
            | Pinsrw_xmm_r32m16_imm8
            | Pmovmskb_r32_xmm
    ) || vec_tc_code(c)
}

// irsimd:
/// The vector integer forms lowered for tc first (`Fe::vec`, `Fe::packed`); the JIT leaves them
/// to the interpreter (`jit_supported`).
fn vec_tc_code(c: Code) -> bool {
    use Code::*;
    matches!(
        c,
        Paddb_mm_mmm64
            | Paddb_xmm_xmmm128
            | Psubb_mm_mmm64
            | Psubb_xmm_xmmm128
            | Paddsb_mm_mmm64
            | Paddsb_xmm_xmmm128
            | Psubsb_mm_mmm64
            | Psubsb_xmm_xmmm128
            | Paddusb_mm_mmm64
            | Paddusb_xmm_xmmm128
            | Psubusb_mm_mmm64
            | Psubusb_xmm_xmmm128
            | Paddusw_mm_mmm64
            | Paddusw_xmm_xmmm128
            | Pavgb_mm_mmm64
            | Pavgb_xmm_xmmm128
            | Pavgw_mm_mmm64
            | Pavgw_xmm_xmmm128
            | Pminub_mm_mmm64
            | Pminub_xmm_xmmm128
            | Pmaxub_mm_mmm64
            | Pmaxub_xmm_xmmm128
            | Pcmpeqb_mm_mmm64
            | Pcmpeqb_xmm_xmmm128
            | Pcmpeqw_mm_mmm64
            | Pcmpeqw_xmm_xmmm128
            | Pcmpgtb_mm_mmm64
            | Pcmpgtb_xmm_xmmm128
            | Pcmpgtw_mm_mmm64
            | Pcmpgtw_xmm_xmmm128
            | Packsswb_mm_mmm64
            | Packsswb_xmm_xmmm128
            | Packuswb_mm_mmm64
            | Packuswb_xmm_xmmm128
            | Pmaddwd_mm_mmm64
            | Pmaddwd_xmm_xmmm128
            | Psadbw_mm_mmm64
            | Psadbw_xmm_xmmm128
            | Pcmpgtd_mm_mmm64
            | Pcmpgtd_xmm_xmmm128
            | Pmuludq_mm_mmm64
            | Pmuludq_xmm_xmmm128
            | Pcmpeqd_mm_mmm64
            | Paddq_mm_mmm64
            | Psubq_mm_mmm64
            | Pmaxsw_mm_mmm64
            | Pminsw_mm_mmm64
            | Pshufw_mm_mmm64_imm8
            | Pshuflw_xmm_xmmm128_imm8
            | Pshufhw_xmm_xmmm128_imm8
            | Pslldq_xmm_imm8
            | Psrldq_xmm_imm8
            | Punpcklqdq_xmm_xmmm128
            | Punpckhqdq_xmm_xmmm128
            | Pextrw_r32_mm_imm8
            | Pinsrw_mm_r32m16_imm8
            | Pmovmskb_r32_mm
            | Movdq2q_mm_xmm
            | Movq2dq_xmm_mm
            | Cvtpi2ps_xmm_mmm64
            | Cvtpi2pd_xmm_mmm64
            | Cvtpd2pi_mm_xmmm128
            | Cvttpd2pi_mm_xmmm128
            | Maskmovq_rDI_mm_mm
            | Maskmovdqu_rDI_xmm_xmm
    )
}

/// X87::Arith's operation for an x87 arithmetic mnemonic (fadd ... fdivrp).
fn fop(m: Mnemonic) -> Option<FOp> {
    use Mnemonic::*;
    Some(match m {
        Fadd | Faddp | Fiadd => FOp::Add,
        Fsub | Fsubp | Fisub => FOp::Sub,
        Fsubr | Fsubrp | Fisubr => FOp::SubR,
        Fmul | Fmulp | Fimul => FOp::Mul,
        Fdiv | Fdivp | Fidiv => FOp::Div,
        Fdivr | Fdivrp | Fidivr => FOp::DivR,
        _ => return None,
    })
}

/// The x87 forms lowered (`Fe::x87`): fadd, fsub, fsubr, fmul, fdiv and fdivr of singles,
/// doubles and st(i) (st(0), st(i) and st(i), st(0)), and their popping forms; fld, fst and
/// fstp of singles, doubles and st(i); fild of 16-, 32- and 64-bit integers, fist/fistp of 16-
/// and 32-bit ones, fistp of 64-bit ones; fxch st(i) (its DD C8+i and DF C8+i aliases too,
/// which the interpreter runs as fxch); fldcw and fnstcw (fstcw decodes as wait, then fnstcw);
/// fcom, fcomp, fucom, fucomp (m32fp, m64fp, st(i) and the DC D0+i, DC D8+i, DE D0+i
/// aliases), fcompp, fucompp; fnstsw ax and m16. Not ficom, ftst, fxam, fcomi, the 80-bit forms, fisttp, fiadd and the like, nor fstp's aliases (DF D0+i, DF D8+i).
fn x87_code(c: Code) -> bool {
    use Code::*;
    matches!(
        c,
        Fcom_m32fp
            | Fcom_m64fp
            | Fcom_st0_sti
            | Fcom_st0_sti_DCD0
            | Fcomp_m32fp
            | Fcomp_m64fp
            | Fcomp_st0_sti
            | Fcomp_st0_sti_DCD8
            | Fcomp_st0_sti_DED0
            | Fucom_st0_sti
            | Fucomp_st0_sti
            | Fcompp
            | Fucompp
            | Fnstsw_AX
            | Fnstsw_m2byte
            | Fadd_m32fp
            | Fadd_m64fp
            | Fadd_st0_sti
            | Fadd_sti_st0
            | Faddp_sti_st0
            | Fsub_m32fp
            | Fsub_m64fp
            | Fsub_st0_sti
            | Fsub_sti_st0
            | Fsubp_sti_st0
            | Fsubr_m32fp
            | Fsubr_m64fp
            | Fsubr_st0_sti
            | Fsubr_sti_st0
            | Fsubrp_sti_st0
            | Fmul_m32fp
            | Fmul_m64fp
            | Fmul_st0_sti
            | Fmul_sti_st0
            | Fmulp_sti_st0
            | Fdiv_m32fp
            | Fdiv_m64fp
            | Fdiv_st0_sti
            | Fdiv_sti_st0
            | Fdivp_sti_st0
            | Fdivr_m32fp
            | Fdivr_m64fp
            | Fdivr_st0_sti
            | Fdivr_sti_st0
            | Fdivrp_sti_st0
            | Fld_m32fp
            | Fld_m64fp
            | Fld_sti
            | Fst_m32fp
            | Fst_m64fp
            | Fstp_m32fp
            | Fstp_m64fp
            | Fst_sti
            | Fstp_sti
            | Fild_m16int
            | Fild_m32int
            | Fild_m64int
            | Fist_m16int
            | Fist_m32int
            | Fistp_m16int
            | Fistp_m32int
            | Fistp_m64int
            | Fxch_st0_sti
            | Fxch_st0_sti_DDC8
            | Fxch_st0_sti_DFC8
            | Fldcw_m2byte
            | Fnstcw_m2byte
            | Fldz
            | Fld1
            | Fldpi
            | Fldl2e
            | Fldln2
            | Fldl2t
            | Fldlg2
            | Ftst
            | Fchs
            | Fabs
            | Fsqrt
            | Fiadd_m16int
            | Fiadd_m32int
            | Fisub_m16int
            | Fisub_m32int
            | Fisubr_m16int
            | Fisubr_m32int
            | Fimul_m16int
            | Fimul_m32int
            | Fidiv_m16int
            | Fidiv_m32int
            | Fidivr_m16int
            | Fidivr_m32int
            | Ficom_m16int
            | Ficom_m32int
            | Ficomp_m16int
            | Ficomp_m32int
            | Frndint
            | Fsin
            | Fcos
            | Fnclex
            | Fnop
            | Fstp_m80fp
            | Fld_m80fp
            | Fptan
            | Fsincos
            | Fpatan
            | F2xm1
            | Fscale
            | Fyl2x
            | Fyl2xp1
            | Fnstenv_m14byte
            | Fnstenv_m28byte
            | Fstenv_m14byte
            | Fstenv_m28byte
            | Fldenv_m14byte
            | Fldenv_m28byte
            | Fnsave_m94byte
            | Fnsave_m108byte
            | Fsave_m94byte
            | Fsave_m108byte
            | Frstor_m94byte
            | Frstor_m108byte
            // irsimd:
            | Fxam
            | Fprem
            | Fprem1
            | Fcomi_st0_sti
            | Fcomip_st0_sti
            | Fucomi_st0_sti
            | Fucomip_st0_sti
            | Fcmovb_st0_sti
            | Fcmovnb_st0_sti
            | Fcmove_st0_sti
            | Fcmovne_st0_sti
            | Fcmovbe_st0_sti
            | Fcmovnbe_st0_sti
            | Fcmovu_st0_sti
            | Fcmovnu_st0_sti
            | Fninit
            | Ffree_sti
            | Fincstp
            | Fstpnce_sti
            | Fstp_sti_DFD0
            | Fstp_sti_DFD8
            | Ffreep_sti
            | Fneni
            | Fndisi
            | Fdecstp
            | Fxtract
            | Fbld_m80bcd
            | Fbstp_m80bcd
            | Fisttp_m16int
            | Fisttp_m32int
            | Fisttp_m64int
            | Fxsave_m512byte
            | Fxrstor_m512byte
    )
}

/// The SSE instructions lowered: movss, the 128-bit moves and unpcklps (bits, no rounding),
/// and the single-precision scalar arithmetic (`Bin::FAdd`..).
fn is_sse(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Movaps
            | Movups
            | Movdqa
            | Movdqu
            | Unpcklps
            | Unpckhps
            | Cmpps
            | Cmppd
            | Minps
            | Maxps
            | Rcpps
            | Rsqrtps
            | Haddps
            | Hsubps
            // irsimd:
            | Addsubps
            | Movsldup
            | Movshdup
            | Cvtdq2ps
            | Lddqu
            | Movntps
            | Movntpd
            | Movntdq
    ) || is_sse_scalar(m)
}

fn is_sse_scalar(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Movss | Addss | Subss | Mulss | Minss | Maxss | Rcpss | Rsqrtss | Cmpss
            // irsimd:
            | Divss
            | Sqrtss
            | Ucomiss
            | Comiss
    )
}

fn is_setcc(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Sete | Setne
            | Setg
            | Setge
            | Setl
            | Setle
            | Seta
            | Setae
            | Setb
            | Setbe
            | Sets
            | Setns
            | Seto
            | Setno
            | Setp
            | Setnp
    )
}

fn is_cmov(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Cmove
            | Cmovne
            | Cmovb
            | Cmovae
            | Cmova
            | Cmovbe
            | Cmovs
            | Cmovns
            | Cmovl
            | Cmovge
            | Cmovg
            | Cmovle
            | Cmovo
            | Cmovno
            | Cmovp
            | Cmovnp
    )
}

/// tc's whole functions (deusex-web traces/jit-NOTES.md, "tc IR v1"): a `Formed` from the
/// function's own blocks instead of `form`'s budgeted search, lowered into one region with
/// every block an entry.
pub mod tcfn {
    use super::*;

    /// Why a function can't be lowered whole: the instruction, and what about it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Reject {
        pub at: u32,
        pub mnemonic: Mnemonic,
        pub why: &'static str,
    }

    /// How `i` ends a block (None: it doesn't), as `decode` classifies it; Err for control flow
    /// the front end has no block end for (it would `Stop` there).
    pub(super) fn end_of(i: &Instruction) -> Option<Result<End, ()>> {
        Some(Ok(match i.flow_control() {
            FlowControl::Next => return None,
            FlowControl::ConditionalBranch if super::tc_loop(i) => End::Jcc,
            FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch
                if i.op0_kind() == OpKind::NearBranch32 && is_jcc_or_jmp(i.mnemonic()) =>
            {
                if i.mnemonic() == Mnemonic::Jmp {
                    End::Jmp
                } else {
                    End::Jcc
                }
            }
            FlowControl::Call if i.op0_kind() == OpKind::NearBranch32 => End::Call,
            FlowControl::IndirectCall if ind_operand_ok(i) => End::CallInd,
            FlowControl::IndirectBranch if ind_operand_ok(i) && i.mnemonic() == Mnemonic::Jmp => {
                End::JmpInd
            }
            // irops: a far jump through memory (`jmp m16:32`), to the pointer's offset: the
            // dword `ind_target` loads at the operand's address. The selector is not read, as
            // in Rust mode and the interpreter (tc codegen func.rs indirect_target; runtime
            // interp_isa.rs control_flow).
            FlowControl::IndirectBranch if i.code() == Code::Jmp_m1632 && mem_ok(i) => End::JmpInd,
            FlowControl::Return if matches!(i.code(), Code::Retnd | Code::Retnd_imm16) => End::Ret,
            // irops: a far return with 32-bit operands.
            FlowControl::Return if matches!(i.code(), Code::Retfd | Code::Retfd_imm16) => End::Ret,
            // irops: iretd (pops eip, ignores selector in Windows mode, restores eflags).
            FlowControl::Return if i.code() == Code::Iretd => End::Ret,
            _ => return Some(Err(())),
        }))
    }

    /// rep/repe/repne with a string instruction `string_step` lowers.
    pub fn is_rep_string(i: &Instruction) -> bool {
        (i.has_rep_prefix() || i.has_repne_prefix()) && !i.has_lock_prefix() && is_string(i)
    }

    /// irops: of `is_rep_string`, rep movs and rep stos (repe and repne act as rep: Intel SDM
    /// vol. 2B REP, and the runtime's): the last instruction of its block (End::RepBulk), in
    /// line for a short count and the runtime's call (Op::RepStr, as Rust mode's) for a long
    /// one. lods, cmps and scas loop in blocks of their own (End::Rep).
    pub fn is_rep_bulk(i: &Instruction) -> bool {
        use Mnemonic::*;
        is_rep_string(i) && matches!(i.mnemonic(), Movsb | Movsw | Movsd | Stosb | Stosw | Stosd)
    }

    /// int3, int n, ud2, hlt: exceptions (or a privileged stop) the interpreter delivers.
    /// irops: and ins, outs, bound, into, which Rust mode leaves to the interpreter's step in a
    /// Windows module (in, out, cli and sti it runs itself, as `supported`'s lowering does).
    pub fn is_trap(i: &Instruction) -> bool {
        use Mnemonic::*;
        matches!(
            i.mnemonic(),
            Int3 | Int
                | Int1
                | Ud2
                | Hlt
                | Insb
                | Insw
                | Insd
                | Outsb
                | Outsw
                | Outsd
                | Bound
                | Into
        )
    }

    /// Whether `i` is a trap in a flat DOS module (`dos::is_trap`: traps excluding int/ins/outs).
    pub fn is_trap_dos(i: &Instruction) -> bool {
        dos::is_trap(i)
    }

    /// Whether the front end takes `i` in a Windows module, as a trap or lowered; `prev` is the
    /// instruction before it in its block. What it doesn't take can only be stepped
    /// (`form_steps`).
    pub fn lowers(i: &Instruction, prev: Option<&Instruction>) -> bool {
        let i = &tc_flat_segment(*i);
        // fincstp only as the second half of `ffree st(0); fincstp` (`step`).
        if i.mnemonic() == Mnemonic::Fincstp {
            return prev.is_some_and(super::is_ffree_st0);
        }
        is_trap(i)
            || is_rep_string(i)
            || match end_of(i) {
                None => super::supported(i),
                Some(end) => end.is_ok(),
            }
    }

    /// Whether the front end takes `i` in a flat DOS module, as a trap or lowered; `prev` is the
    /// instruction before it in its block. What it doesn't take can only be stepped
    /// (`form_dos_steps`).
    pub fn lowers_dos(i: &Instruction, prev: Option<&Instruction>) -> bool {
        if i.mnemonic() == Mnemonic::Fincstp {
            return prev.is_some_and(super::is_ffree_st0);
        }
        let kind = dos::bare(i);
        dos::is_trap(i)
            || is_rep_bulk(&kind)
            || is_rep_string(&kind)
            || match dos::end_of(i, end_of) {
                None => dos::refused(i).is_none(),
                Some(end) => end.is_ok(),
            }
    }

    /// Why `form` refuses an instruction `supported` doesn't take: a lock prefix on a form
    /// lowered without it is a reason of its own.
    pub(super) fn unsupported(i: &Instruction) -> &'static str {
        if i.has_lock_prefix() {
            "unsupported lock"
        } else {
            "unsupported"
        }
    }

    /// Every instruction of the blocks `form` refuses for itself ("unsupported", "control
    /// flow"), not only the first: what keeps a function out of IR mode (tc's coverage report).
    pub fn blockers(blocks: &[(u32, &[Instruction])]) -> Vec<(&'static str, Mnemonic)> {
        let mut v = Vec::new();
        for (_, is) in blocks {
            for (k, i) in is.iter().enumerate() {
                let prev = k.checked_sub(1).map(|p| &is[p]);
                let i = &tc_flat_segment(*i);
                match end_of(i) {
                    _ if is_trap(i) || is_rep_string(i) => {}
                    None if !supported(i)
                        || (i.mnemonic() == Mnemonic::Fincstp
                            && !prev.is_some_and(super::is_ffree_st0)) =>
                    {
                        v.push((unsupported(i), i.mnemonic()))
                    }
                    Some(Err(())) => v.push(("control flow", i.mnemonic())),
                    _ => {}
                }
            }
        }
        v
    }

    /// `blockers` in a flat DOS module, with their addresses: tc's error lists them.
    pub fn blockers_dos(blocks: &[(u32, &[Instruction])]) -> Vec<Reject> {
        let mut v = Vec::new();
        for (_, is) in blocks {
            for (k, i) in is.iter().enumerate() {
                if dos::is_trap(i) || is_rep_string(&dos::bare(i)) {
                    continue;
                }
                let prev = k.checked_sub(1).map(|p| &is[p]);
                let why = match dos::end_of(i, end_of) {
                    None => {
                        if i.mnemonic() == Mnemonic::Fincstp
                            && !prev.is_some_and(super::is_ffree_st0)
                        {
                            "unsupported"
                        } else if let Some(w) = dos::refused(i) {
                            w
                        } else {
                            continue;
                        }
                    }
                    Some(Err(())) => "control flow",
                    Some(Ok(_)) => continue,
                };
                v.push(Reject {
                    at: i.ip32(),
                    mnemonic: i.mnemonic(),
                    why,
                });
            }
        }
        v
    }

    /// `blockers` in a real-mode 16-bit DOS module, with linear addresses.
    pub fn blockers_real(seg: u16, blocks: &[(u32, &[Instruction])]) -> Vec<Reject> {
        let lin = |i: &Instruction| ((seg as u32) << 4) + (i.ip16() as u32);
        blocks
            .iter()
            .flat_map(|(_, is)| is.iter())
            .filter(|i| !real::is_trap(i) && !real::is_real_rep_string(i))
            .filter_map(|i| {
                let why = match real::end_of(i) {
                    None => real::refused(i)?,
                    Some(Err(())) => "control flow",
                    Some(Ok(_)) => return None,
                };
                Some(Reject {
                    at: lin(i),
                    mnemonic: i.mnemonic(),
                    why,
                })
            })
            .collect()
    }

    /// What `form` refuses a function for when two of its pieces start at one address and
    /// aren't the same code.
    const TWICE: &str = "block twice";

    /// The piece of one of tc's blocks that starts at `pc`, `f.instrs[from..]`, ending with
    /// `end`: a block of the function. tc's blocks may overlap (one decoded from the middle of
    /// another's instruction, a false entry a scan found, falls back into step with it), and
    /// each is split after its calls, so two of them can each hold a piece starting at the
    /// same address. Both were decoded from the same bytes there, so they are the same code as
    /// far as the shorter goes, and where one stops first it falls through to the block that
    /// holds the rest: the function keeps the first and drops this one. Err: the two differ
    /// in their first instruction (none: the piece is only a trap's stop), which decoding the
    /// same bytes can't give.
    fn piece(f: &mut Formed, pc: u32, from: usize, end: End) -> Result<(), ()> {
        if let Some(&k) = f.index.get(&(pc, 0)) {
            let first = |from: usize, to: usize| f.instrs[from..to].first().map(|i| (i.ip32(), *i));
            let kept = &f.blocks[k];
            if first(kept.from, kept.to) != first(from, f.instrs.len()) {
                return Err(());
            }
            f.instrs.truncate(from);
            return Ok(());
        }
        f.index.insert((pc, 0), f.blocks.len());
        f.blocks.push(SBlock {
            pc,
            frame: 0,
            from,
            to: f.instrs.len(),
            end,
        });
        Ok(())
    }

    /// The function at `entry` from its blocks (start address, instructions; the entry's block
    /// first is not required). A block runs on past calls (tc's builtin calls): it is split
    /// after each, the next instruction starting a block of its own. All or nothing: Err names
    /// the first instruction the front end would leave the region at or fall back on.
    pub fn form(entry: u32, blocks: &[(u32, &[Instruction])]) -> Result<Formed, Reject> {
        form_steps(entry, blocks, HashSet::new())
    }

    /// `form`, with the instructions at `stepped` left to the interpreter one at a time
    /// (deusex-web issue 2958: those the IR can't lower, and those a test forces): each ends
    /// its block as a trap does.
    pub fn form_steps(
        entry: u32,
        blocks: &[(u32, &[Instruction])],
        stepped: HashSet<u32>,
    ) -> Result<Formed, Reject> {
        form_in(entry, blocks, None, None, stepped)
    }

    /// `form` for a flat DOS module's function (front_dos.rs). `ds_moves`: it loads ds
    /// (`loads_ds`), in this chunk of it or another.
    pub fn form_dos(
        entry: u32,
        blocks: &[(u32, &[Instruction])],
        ds_moves: bool,
    ) -> Result<Formed, Reject> {
        form_dos_steps(entry, blocks, ds_moves, HashSet::new())
    }

    /// `form_dos`, with the instructions at `stepped` left to the interpreter one at a time
    /// (as `form_steps`): each ends its block as a trap does (`End::Gap`).
    pub fn form_dos_steps(
        entry: u32,
        blocks: &[(u32, &[Instruction])],
        ds_moves: bool,
        stepped: HashSet<u32>,
    ) -> Result<Formed, Reject> {
        form_in(
            entry,
            blocks,
            Some(dos::DosForm::new(ds_moves)),
            None,
            stepped,
        )
    }

    /// `form` for a real-mode 16-bit DOS module's function (front_real.rs) in segment `seg`.
    pub fn form_real(
        entry: u32,
        seg: u16,
        blocks: &[(u32, &[Instruction])],
    ) -> Result<Formed, Reject> {
        form_in(
            entry,
            blocks,
            None,
            Some(real::RealForm::new(seg)),
            HashSet::new(),
        )
    }

    fn form_in(
        entry: u32,
        blocks: &[(u32, &[Instruction])],
        in_dos: Option<dos::DosForm>,
        in_real: Option<real::RealForm>,
        stepped: HashSet<u32>,
    ) -> Result<Formed, Reject> {
        let is_dos = in_dos.is_some();
        let is_real = in_real.is_some();
        let mut f = Formed {
            pc: entry,
            instrs: Vec::new(),
            blocks: Vec::new(),
            index: HashMap::new(),
            frames: vec![Vec::new()],
            // No store checks against the function's code (Rust mode has its own SMC guards,
            // and functions that need them stay in Rust mode).
            ranges: Vec::new(),
            tc: true,
            inner: HashSet::new(),
            jumps: HashMap::new(),
            incomplete_jumps: HashSet::new(),
            spins: HashMap::new(),
            barriers: HashSet::new(),
            cpuid: None,
            atomics: false,
            siblings: None,
            chunk_jumps: None,
            count: false,
            coverage: HashMap::new(),
            patched: HashMap::new(),
            checks: HashMap::new(),
            versions: HashMap::new(),
            dos: in_dos,
            real: in_real,
            call_reads: None,
            returns_flags: true,
            af_reads: None,
            returns_af: false,
            tail_jumps: HashSet::new(),
            callee_pops: HashMap::new(),
            stepped,
        };
        let reject = |f: &Formed, i: &Instruction, why| Reject {
            at: f.ip_of(i),
            mnemonic: i.mnemonic(),
            why,
        };
        // The blocks that end in a rep movs or rep stos (End::RepBulk).
        let mut loops = Vec::new();
        let mut order: Vec<(u32, &[Instruction])> = blocks.to_vec();
        // The entry's block is block 0 (the region's pc).
        order.sort_by_key(|&(pc, _)| (pc != entry, pc));
        // Where tc's blocks start, and the pieces after a call, a trap or a loop: entries, also
        // where another block that overlaps goes on after a rep movs (`inner`).
        let mut named: HashSet<u32> = order.iter().map(|&(pc, _)| pc).collect();
        // H216: compiled `ffree st(0)` pops immediately without setting the interpreter's
        // `FFREE_ST0_END` mark. If a function mixes any stepped `fincstp` with any compiled
        // `ffree st(0)` not immediately paired with a compiled `fincstp` (e.g. `ffree st(0);
        // ffree st(1); fincstp; fincstp`), stepping `fincstp` would over-pop; refuse the
        // function aloud so the whole function runs in the interpreter instead.
        let mut stepped_fincstp: Option<Instruction> = None;
        let mut unpaired_compiled_ffree_st0 = false;
        for (pc, ins) in order {
            if ins.is_empty() {
                continue;
            }
            let mut at = pc;
            let mut from = f.instrs.len();
            for (k, i) in ins.iter().enumerate() {
                let i = &if is_dos || is_real {
                    *i
                } else {
                    tc_flat_segment(*i)
                };
                let i_pc = f.ip_of(i);
                let i_next = f.next_of(i);
                // What the instruction is, whatever its operand's segment and addressing.
                let kind = if is_dos {
                    dos::bare(i)
                } else if is_real {
                    real::bare(i)
                } else {
                    *i
                };
                let trap = if is_real {
                    real::is_trap(i)
                } else if is_dos {
                    dos::is_trap(i)
                } else {
                    is_trap(i)
                };
                if trap || f.stepped.contains(&i_pc) {
                    if !trap && i.mnemonic() == Mnemonic::Fincstp && stepped_fincstp.is_none() {
                        stepped_fincstp = Some(*i);
                    }
                    // The block stops before it and leaves with EXIT_TRAP (End::Gap): the
                    // runtime does what the interpreter's step there does (tcir_trap), as Rust
                    // mode's translation gap comes to. The code after it, where a handler may
                    // resume, starts a block. (An EXIT_NEXT at the trap would have the
                    // interpreter step it, or, at the start of one of tc's blocks, a dispatch
                    // entry of this function, come straight back.)
                    piece(&mut f, at, from, End::Gap(i_pc, i_next))
                        .map_err(|()| reject(&f, i, TWICE))?;
                    at = i_next;
                    from = f.instrs.len();
                    named.insert(at);
                    continue;
                }
                if !is_real && is_rep_bulk(&kind) {
                    // It ends the block it is in (End::RepBulk), so a count the block set is
                    // known where it is tested; the code after it starts another, which is
                    // no entry unless tc's block ends here too (`inner`). Its element loop's
                    // block comes after all of these (`loops`).
                    f.instrs.push(*i);
                    let head = f.blocks.len();
                    piece(&mut f, at, from, End::RepBulk(usize::MAX))
                        .map_err(|()| reject(&f, i, TWICE))?;
                    if f.blocks.len() > head {
                        loops.push(head);
                    }
                    at = i_next;
                    from = f.instrs.len();
                    if k + 1 < ins.len() {
                        f.inner.insert(at);
                    }
                    continue;
                }
                if (is_real && real::is_real_rep_string(i)) || (!is_real && is_rep_string(&kind)) {
                    // A block of its own, looping on itself (End::Rep); the block so far falls
                    // into it, the code after it starts another.
                    if at != i_pc {
                        piece(&mut f, at, from, End::Stop(i_pc))
                            .map_err(|()| reject(&f, i, TWICE))?;
                    }
                    let rep = f.instrs.len();
                    f.instrs.push(*i);
                    piece(&mut f, i_pc, rep, End::Rep).map_err(|()| reject(&f, i, TWICE))?;
                    at = i_next;
                    from = f.instrs.len();
                    named.insert(at);
                    continue;
                }
                let end = if is_real {
                    real::end_of(i)
                } else if is_dos {
                    dos::end_of(i, end_of)
                } else {
                    end_of(i)
                };
                let end = match end {
                    None => {
                        let refused = if i.mnemonic() == Mnemonic::Fincstp
                            && (f.instrs.len() <= from
                                || !super::is_ffree_st0(&f.instrs[f.instrs.len() - 1]))
                        {
                            Some("unsupported")
                        } else if is_real {
                            real::refused(i)
                        } else if is_dos {
                            dos::refused(i)
                        } else {
                            (!supported(i)).then(|| unsupported(i))
                        };
                        if let Some(why) = refused {
                            return Err(reject(&f, i, why));
                        }
                        if super::is_ffree_st0(i) {
                            let paired_next = ins.get(k + 1).is_some_and(|nxt| {
                                nxt.mnemonic() == Mnemonic::Fincstp
                                    && !f.stepped.contains(&f.ip_of(nxt))
                            });
                            if !paired_next {
                                unpaired_compiled_ffree_st0 = true;
                            }
                        }
                        f.instrs.push(*i);
                        continue;
                    }
                    Some(Err(())) => return Err(reject(&f, i, "control flow")),
                    Some(Ok(e)) => e,
                };
                f.instrs.push(*i);
                piece(&mut f, at, from, end).map_err(|()| reject(&f, i, TWICE))?;
                at = i_next;
                from = f.instrs.len();
                named.insert(at);
                let real_int = is_real
                    && matches!(
                        i.mnemonic(),
                        Mnemonic::Int | Mnemonic::Int3 | Mnemonic::Into
                    );
                if k + 1 < ins.len() && !matches!(end, End::Call | End::CallInd) && !real_int {
                    return Err(reject(&f, i, "code after a branch"));
                }
            }
            if from < f.instrs.len() {
                // Falls through to the next block.
                let next = f.instrs.last().map_or(at, |l| f.next_of(l));
                piece(&mut f, at, from, End::Stop(next))
                    .map_err(|()| reject(&f, &ins[0], TWICE))?;
            }
        }
        if let Some(fi) = stepped_fincstp.filter(|_| unpaired_compiled_ffree_st0) {
            return Err(reject(&f, &fi, "unpaired fincstp with ffree st(0)"));
        }
        f.inner.retain(|pc| !named.contains(pc));
        // The element loops, after the blocks an address names, which keep their numbers.
        for head in loops {
            let at = f.blocks[head].to - 1;
            f.blocks[head].end = End::RepBulk(f.blocks.len());
            f.blocks.push(SBlock {
                pc: f.instrs[at].ip32(),
                frame: 0,
                from: at,
                to: at + 1,
                end: End::RepLoop,
            });
        }
        if f.blocks.first().is_none_or(|b| b.pc != entry) {
            return Err(Reject {
                at: entry,
                mnemonic: Mnemonic::INVALID,
                why: "no entry block",
            });
        }
        // A fall-through (or a call's return) to an address that is no block of the function
        // would leave it mid-way: Rust mode treats that as a jump out, so allowed; but an
        // empty-bodied fall-through can't be (no instructions); nothing to check here.
        Ok(f)
    }

    /// Lower a function formed by `form`: every block is an entry but the two kinds that a
    /// rep movs or rep stos makes (`Formed::inner` after it, its `End::RepLoop`), which only
    /// the function's own edges reach. The `Stats` say what state beyond the GPRs and flags it
    /// uses (`xmm`) and whether anything fell back.
    pub fn lower(f: &Formed) -> (Region, Stats) {
        let (mut r, st) = super::lower(f);
        r.entries = f
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.end != End::RepLoop && !f.inner.contains(&b.pc))
            .map(|(k, b)| (b.pc, k as B))
            .collect();
        r.rep_loops = f
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.end == End::RepLoop)
            .map(|(k, _)| k as B)
            .collect();
        (r, st)
    }
}
