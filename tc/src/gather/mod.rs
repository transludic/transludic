//! Instruction stream traversal, scanning for basic blocks.

mod block;
mod constflow;
mod continuations;
mod coverage;
mod flat_dos;
mod ip;
mod jump_table;
pub(crate) mod ranges;
mod report;
mod steps;
mod tables;
mod taken;
#[cfg(test)]
mod tests_code_sections;
#[cfg(test)]
mod tests_continuations;
#[cfg(test)]
mod tests_flat_dos;
#[cfg(test)]
mod tests_jump_table;
#[cfg(test)]
mod tests_named;
#[cfg(test)]
mod tests_pointer_tables;
#[cfg(test)]
mod tests_scan_headers;
#[cfg(test)]
mod tests_steps;
#[cfg(test)]
mod tests_tables;
mod unrolled;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub use ip::IP;
pub use report::Report;
pub(crate) use taken::words_in;

use crate::{AddrInfo, Block, BlockType, Import, Module, State, memory::Memory};

#[derive(Clone)]
pub enum EntryPoint {
    Single(IP),
    Range(std::ops::Range<IP>),
}

#[derive(Default)]
pub struct Gather {
    pub scan_immediates: bool,
    pub scan_memory: bool,
    pub scan_prologues: bool,

    pub entry_points: Vec<EntryPoint>,
    /// Addresses that may be code; decoded only if they look like it.
    pub candidates: Vec<u32>,
}

impl Gather {
    /// Returns the blocks, the report, the jump tables' targets, the jump-table dispatches whose
    /// target list is incomplete (trimmed against a suspected neighbour), their trimmed valid-code
    /// targets (H215), the addresses that must be function entries (see
    /// Traverse::promote_immediates), the indirect calls/jumps constflow resolved, and the blocks
    /// whose address is taken (taken.rs).
    #[allow(clippy::type_complexity)]
    pub fn run(
        self,
        state: &mut State,
    ) -> (
        HashMap<u32, Block>,
        Report,
        HashMap<u32, Vec<u32>>,
        HashSet<u32>,
        HashMap<u32, Vec<u32>>,
        Vec<u32>,
        HashMap<u32, u32>,
        Vec<u32>,
    ) {
        let mut traverse = Traverse::new(state, &self);
        traverse.discover();
        // Code that runs into a jump table ends there (tables.rs): when a block was decoded
        // through a table's start, discovery runs again knowing where the tables start.
        let mut pass = 1;
        while let Some(stops) = traverse.tables_to_stop_at() {
            pass += 1;
            traverse = Traverse::new(state, &self);
            if pass > tables::PASSES {
                log::warn!(
                    "jump tables: not settled after {} passes, code is not ended at them",
                    tables::PASSES
                );
                traverse.discover();
                break;
            }
            log::info!(
                "jump tables: pass {pass}, code ends at {} table starts",
                stops.len()
            );
            traverse.stops = stops;
            traverse.discover();
        }
        traverse.warn_code_in_data_sections();
        traverse.warn_code_in_pointer_tables();
        traverse.report_coverage();
        let taken = traverse.taken();
        traverse.log_words_in_code(&taken);
        let entries = std::mem::take(&mut traverse.imm_entries);
        let resolved = std::mem::take(&mut traverse.resolved_indirect);
        let report = traverse.generate_report();
        // The tables' dispatches that are jumps; the others are calls.
        let jumps: HashSet<u32> = (traverse.blocks.values())
            .filter_map(|b| match &b.ty {
                BlockType::Instrs(is) => is.last(),
                _ => None,
            })
            .filter(|i| i.iced.flow_control() == iced_x86::FlowControl::IndirectBranch)
            .map(|i| i.ip.to_addr())
            .collect();
        let mut jump_targets = HashMap::new();
        let mut incomplete_jumps = HashSet::new();
        let mut trimmed_jump_targets: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&jmp, &table) in &traverse.jump_table_of {
            let raw = if let Some(&bj) = traverse.bounded_table_len.get(&jmp) {
                Some(traverse.bounded_targets_for(table, bj))
            } else {
                if let Some(dropped) = traverse.trimmed_tables.get(&table) {
                    incomplete_jumps.insert(jmp);
                    let mut dt: Vec<u32> = dropped
                        .iter()
                        .copied()
                        .filter(|a| traverse.blocks.contains_key(a))
                        .collect();
                    dt.sort();
                    dt.dedup();
                    if !dt.is_empty() {
                        trimmed_jump_targets.insert(jmp, dt);
                    }
                }
                traverse.table_targets.get(&table).cloned()
            };
            if let Some(targets) = raw {
                let mut t: Vec<u32> = targets
                    .into_iter()
                    .filter(|a| traverse.blocks.contains_key(a))
                    .collect();
                t.sort();
                t.dedup();
                // Not a call: nothing in the caller goes by its known targets alone, but for
                // the flags they return, and those the call checks (issue 3130).
                if jumps.contains(&jmp) && !traverse.reads_whole_table(jmp, table, &t) {
                    log::info!("jump at {jmp:08x}: the table at {table:08x} may have more cases");
                    incomplete_jumps.insert(jmp);
                }
                jump_targets.insert(jmp, t);
            }
        }
        // Through a table with a case nobody may have found: the cases are the function's own code
        // (deusex-web issue 3429).
        let rest = traverse.incomplete_jmp_tables.keys();
        incomplete_jumps.extend(rest.filter(|at| jumps.contains(at)));
        let blocks = traverse.blocks.into_iter().collect();
        (
            blocks,
            report,
            jump_targets,
            incomplete_jumps,
            trimmed_jump_targets,
            entries,
            resolved,
            taken,
        )
    }
}

/// Queue of IPs that we will visit to read more basic blocks.
/// Internally tracks whether we've visited an IP before.
#[derive(Default)]
struct IPQueue {
    /// Queue of IPs we intend to gather code from.
    queue: VecDeque<IP>,

    /// Lower-confidence code addresses (from scans); validated before decoding.
    /// TODO: switch from u32 to IP, share more code.
    candidates: VecDeque<u32>,

    /// Addresses we've visited already and decided don't contain code.
    /// (Addresses that did contain code are inserted in Traverse.blocks.)
    invalid: HashSet<u32>,

    /// Candidates refused for good: their bytes don't look like code, or a jump table starts
    /// there. Not `invalid`: a direct branch to one is still followed.
    refused: HashSet<u32>,
}

impl IPQueue {
    pub fn enqueue(&mut self, ip: IP) {
        // log::info!("enqueue {ip}");
        // let IP::Seg(seg, ofs) = ip else { panic!() };
        // if ofs > 0x8000 {
        //     panic!();
        // }
        self.queue.push_back(ip);
    }

    pub fn pop(&mut self, blocks: &BTreeMap<u32, Block>) -> Option<IP> {
        while let Some(ip) = self.queue.pop_front() {
            let addr = ip.to_addr();
            if blocks.contains_key(&addr) || self.invalid.contains(&addr) {
                continue;
            }
            return Some(ip);
        }
        None
    }

    fn add_candidate(&mut self, addr: u32) {
        self.candidates.push_back(addr);
    }

    /// TODO: switch from u32 to IP, share more code.
    pub fn pop_candidate(&mut self, blocks: &BTreeMap<u32, Block>) -> Option<u32> {
        while let Some(addr) = self.candidates.pop_front() {
            if blocks.contains_key(&addr) || self.invalid.contains(&addr) {
                continue;
            }
            return Some(addr);
        }
        None
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.candidates.is_empty()
    }
}

#[derive(Clone, Copy, Debug)]
struct CrossBlockBound {
    block_addr: u32,
    ip: u32,
    table: u32,
    entry_reg: Option<iced_x86::Register>,
    bound: usize,
    is_call: bool,
    direct_scale4: bool,
}

/// Data managed while traversing the executable code.
struct Traverse<'a> {
    gather: &'a Gather,
    module: &'a Module,
    mem: &'a Memory,
    addr_info: &'a HashMap<u32, AddrInfo>,
    /// tc IR mode: the instructions left to an interpreter step (State::ir_steps; steps.rs).
    steps: Option<&'a crate::codegen::Steps>,

    /// Address of IAT entry => function it refers to.
    iat_refs: HashMap<u32, &'a Import>,
    queue: IPQueue,
    /// Jump table addresses already scanned -> unbounded flag and forward slots read (H123).
    seen_tables: HashMap<u32, jump_table::SeenTable>,
    /// Jump table address -> scanned forward/backward `(slot_addr, target)` entries (used to
    /// trim adjacent back-to-back tables once all tables in the module are discovered).
    scanned_tables: HashMap<u32, jump_table::ScannedTable>,
    /// Ends of unrolled loops already scanned (unrolled.rs): their own set, since a loop's end
    /// may also be where a jump table starts.
    seen_unrolled: HashSet<u32>,
    /// Ranges within code sections that are known to be data (e.g. jump tables).
    data_ranges: Vec<std::ops::Range<u32>>,
    blocks: BTreeMap<u32, Block>,
    /// Switch dispatch: jmp instruction address -> its jump table.
    jump_table_of: HashMap<u32, u32>,
    /// Jump table address -> the code addresses read from it.
    table_targets: HashMap<u32, Vec<u32>>,
    /// Jump table address -> the byte ranges read from it (for H90 read-only checks).
    table_ranges: HashMap<u32, Vec<std::ops::Range<u32>>>,
    /// Jump tables reached by a `call` rather than a `jmp`: their words are functions, not
    /// labels of the caller (issue 3130).
    called_tables: HashSet<u32>,
    /// Tables reached by an indirect `jmp`, by its address, whose target list is not trusted as
    /// complete (H85 pre-shifted / register-loaded tables, or H90 writable-section tables): their
    /// targets are not placed in `jump_targets`, so they stay `taken` for runtime dispatch.
    incomplete_jmp_tables: HashMap<u32, u32>,
    /// Tables whose cases other code may go to, by what names them (taken.rs, issue 3445).
    used_tables: HashSet<u32>,
    /// Dispatches where a cross-block bound arrived via `edge_states32`, keyed by dispatch
    /// instruction `ip` so a later re-decode after block splitting replaces it (H103/H120).
    cross_block_bounds: HashMap<u32, CrossBlockBound>,
    /// Per-jump proven unsigned bound (same-block, verified cross-block, or 64-bit, H103/H192).
    bounded_table_len: HashMap<u32, jump_table::BoundedJump>,
    /// Unbounded tables whose inline target list had entries dropped against a suspected
    /// neighbour -> the dropped targets (any unbounded jump using one of these is marked in
    /// `incomplete_jumps` and keeps its trimmed valid-code targets in `kept.rs`, H215).
    trimmed_tables: HashMap<u32, Vec<u32>>,
    /// 32-bit code: register facts carried along incoming branches (`scaled` multiples of 2/4
    /// and index bounds from `and` or `cmp` + branch).
    edge_states32: HashMap<u32, block::EdgeState32>,
    /// 64-bit code: what is known at the start of a block from the blocks that branch to it
    /// (see block::EdgeState), for recognizing switch tables addressed through a register.
    edge_states: HashMap<u32, block::EdgeState>,
    /// --scan-immediates: code addresses that `push imm32`/`mov ..., imm32` use, and those of
    /// them promoted to function entries (promote_immediates).
    imm_pointers: Vec<u32>,
    imm_entries: Vec<u32>,
    /// --scan-immediates: data addresses code refers to as tables (recover_tables), and
    /// whether by a store (`mov dword [reg], offset X`).
    table_refs: Vec<(u32, bool)>,
    /// Indirect call/jump address -> the code address constflow found it reaches.
    resolved_indirect: HashMap<u32, u32>,
    /// Addresses found written down as values, not reached by a direct branch (taken.rs).
    taken: taken::Taken,
    /// Where this pass found a jump table to start, where it may not decode (the starts an
    /// earlier pass found), and which of those ended a block or refused a start (tables.rs).
    table_starts: HashSet<u32>,
    stops: HashSet<u32>,
    stops_used: HashSet<u32>,
}

impl<'a> Traverse<'a> {
    fn new(state: &'a State, gather: &'a Gather) -> Traverse<'a> {
        Traverse {
            gather,
            module: &state.module,
            mem: &state.mem,
            addr_info: &state.addr_info,
            steps: state.ir_steps.as_ref(),

            iat_refs: Default::default(),
            queue: IPQueue::default(),
            seen_tables: HashMap::new(),
            scanned_tables: HashMap::new(),
            seen_unrolled: HashSet::new(),
            data_ranges: Vec::new(),
            blocks: Default::default(),
            jump_table_of: Default::default(),
            table_targets: Default::default(),
            table_ranges: Default::default(),
            called_tables: Default::default(),
            incomplete_jmp_tables: Default::default(),
            used_tables: Default::default(),
            cross_block_bounds: HashMap::new(),
            bounded_table_len: HashMap::new(),
            trimmed_tables: HashMap::new(),
            edge_states32: Default::default(),
            edge_states: Default::default(),
            imm_pointers: Vec::new(),
            imm_entries: Vec::new(),
            table_refs: Vec::new(),
            resolved_indirect: HashMap::new(),
            taken: Default::default(),
            table_starts: HashSet::new(),
            stops: HashSet::new(),
            stops_used: HashSet::new(),
        }
    }

    /// Find the blocks: one pass of discovery.
    fn discover(&mut self) {
        if let Module::Windows(module) = self.module {
            for import in &module.imports {
                if import.module {
                    continue; // real code in another module of the program
                }
                if !import.data {
                    let func = format!(
                        "{}::{}{}",
                        import.dll,
                        import.func,
                        self.module.builtin_suffix()
                    );
                    self.blocks.insert(
                        import.addr,
                        Block {
                            name: None, // block.name() will use the stdcall name
                            ty: BlockType::Stdcall(func),
                        },
                    );
                }
                self.iat_refs.insert(import.iat_addr, &import);
            }
        }

        for (&addr, info) in self.addr_info.iter() {
            if info.is_extern {
                self.blocks.insert(
                    addr,
                    Block {
                        name: Some(info.name.clone()),
                        ty: BlockType::Extern(addr),
                    },
                );
            }
        }

        let ep = self.module.entry_point();
        self.mark_entry_edge(ep.to_addr());
        self.queue.enqueue(ep);
        for entry_point in self.gather.entry_points.iter() {
            match entry_point {
                EntryPoint::Single(addr) => {
                    self.mark_entry_edge(addr.to_addr());
                    self.queue.enqueue(*addr);
                }
                EntryPoint::Range(r) => {
                    let mut ip = r.start;
                    while ip < r.end {
                        let Ok(block) = self.decode_one(ip) else {
                            log::warn!("failed to decode range {r:#?} at {}", ip);
                            break;
                        };
                        let BlockType::Instrs(instrs) = &block.ty else {
                            unreachable!();
                        };
                        let next = instrs.last().unwrap().next_ip();
                        self.blocks.insert(ip.to_addr(), block);
                        ip = next;
                    }
                }
            }
        }
        for &addr in &self.gather.candidates {
            self.queue.add_candidate(addr);
        }
        if self.gather.scan_memory {
            self.scan_for_pointers();
        }

        self.drain();

        if self.gather.scan_prologues {
            if self.module.segment_addressed() {
                log::warn!("--scan-prologues not supported for segmented (DOS) modules");
            } else {
                loop {
                    self.scan_gaps_for_prologues();
                    if self.queue.is_empty() {
                        break;
                    }
                    log::info!("prologue scan added new candidates");
                    self.drain();
                }
            }
        }

        if self.gather.scan_immediates && !self.module.segment_addressed() {
            self.promote_immediates();
        }
        // Split blocks before resolving cross-block bounds (H162/H190/H193), and run suspected-
        // neighbour trimming once at the very end when every table and bound is settled.
        self.split_at_continuations();
        self.split_at_named();
        self.split_after_steps();
        self.resolve_cross_block_bounds();
        self.prove_tables();
        self.trim_adjacent_tables();
    }

    /// Record an empty incoming edge state at an entry point so a later jump into it cannot
    /// attach path-specific register facts to a block that can also be entered from outside.
    pub(super) fn mark_entry_edge(&mut self, addr: u32) {
        if self.module.bitness() == 64 {
            self.edge_states.insert(addr, block::EdgeState::default());
        } else if !self.module.segment_addressed() {
            self.edge_states32
                .insert(addr, block::EdgeState32::default());
        }
    }

    /// Merge `state` into `edge_states[target]` (64-bit): inserts `state` if `target` has no
    /// recorded incoming state yet, otherwise keeps only agreeing facts (H122).
    pub(super) fn merge_edge_state64(&mut self, target: u32, state: &block::EdgeState) {
        match self.edge_states.entry(target) {
            std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().merge(state),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(state.clone());
            }
        }
    }

    /// Clear any prior jump-table record for dispatch instruction `ip` (called on every decode
    /// of that instruction so a block split cannot leave a stale cross-block bound or table
    /// entry behind, H120).
    pub(super) fn clear_jump_dispatch(&mut self, ip: u32) {
        self.cross_block_bounds.remove(&ip);
        self.jump_table_of.remove(&ip);
        self.bounded_table_len.remove(&ip);
        self.incomplete_jmp_tables.remove(&ip);
    }

    pub(super) fn record_cross_block_bound(
        &mut self,
        block_addr: u32,
        ip: u32,
        table: u32,
        entry_reg: Option<iced_x86::Register>,
        bound: usize,
        is_call: bool,
        direct_scale4: bool,
    ) {
        self.cross_block_bounds.insert(
            ip,
            CrossBlockBound {
                block_addr,
                ip,
                table,
                entry_reg,
                bound,
                is_call,
                direct_scale4,
            },
        );
    }

    /// Resolve 32-bit jump tables whose index bound arrived across a branch (H103 / H119 / H120).
    ///
    /// During discovery these tables were scanned unbounded (as `main` does) so a later,
    /// weaker branch can never have its cases cut short. Now that all final blocks are known,
    /// verify a table ONLY against the final blocks (never decoding-time `edge_states32`):
    /// every way into `cb.block_addr` must be a direct branch or fall-through whose own block
    /// sets the exact bound itself (`and`, or `cmp` + branch), with nothing in between writing
    /// the register, and `cb.block_addr` must not be taken, promoted, an entry point, or
    /// reached by a call, trap, or jump table. Anything else stays unbounded and incomplete.
    fn resolve_cross_block_bounds(&mut self) {
        if self.cross_block_bounds.is_empty() {
            return;
        }
        let near_branch_target = |instr: &iced_x86::Instruction| {
            use iced_x86::OpKind;
            match instr.op0_kind() {
                OpKind::NearBranch16 => Some(instr.near_branch16() as u32),
                OpKind::NearBranch32 => Some(instr.near_branch32()),
                OpKind::NearBranch64 => Some(instr.near_branch64() as u32),
                _ => None,
            }
        };
        let build_cfg = |this: &Self| {
            let mut unbounded: HashSet<u32> = this.taken().into_iter().collect();
            unbounded.extend(this.imm_entries.iter().copied());
            unbounded.insert(this.module.entry_point().to_addr());
            for ep in &this.gather.entry_points {
                if let EntryPoint::Single(ip) = ep {
                    unbounded.insert(ip.to_addr());
                }
            }
            for targets in this.table_targets.values() {
                unbounded.extend(targets.iter().copied());
            }
            unbounded.extend(this.resolved_indirect.values().copied());

            let mut preds: HashMap<u32, Vec<(u32, bool)>> = HashMap::new();
            for (&baddr, block) in &this.blocks {
                let BlockType::Instrs(instrs) = &block.ty else {
                    continue;
                };
                let Some(last) = instrs.last() else {
                    continue;
                };
                let next = last.next_ip().to_addr();
                use iced_x86::{FlowControl, Mnemonic::*};
                match last.iced.mnemonic() {
                    Call => {
                        if let Some(target) = near_branch_target(&last.iced) {
                            unbounded.insert(target);
                        }
                        unbounded.insert(next);
                    }
                    Jmp => {
                        if let Some(target) = near_branch_target(&last.iced) {
                            preds.entry(target).or_default().push((baddr, true));
                        }
                    }
                    Ja | Jae | Jb | Jbe | Je | Jne | Jg | Jge | Jl | Jle | Jo | Jno | Jp | Jnp
                    | Js | Jns | Jcxz | Jecxz | Jrcxz | Loop | Loope | Loopne => {
                        if let Some(target) = near_branch_target(&last.iced) {
                            preds.entry(target).or_default().push((baddr, true));
                        }
                        preds.entry(next).or_default().push((baddr, false));
                    }
                    Ret | Retf | Iret | Iretd | Iretq | Into | Syscall | Sysexit | Sysret => {}
                    Int | Int1 | Int3 | Ud2 => {
                        unbounded.insert(next);
                    }
                    _ => {
                        if last.iced.flow_control() == FlowControl::Next {
                            preds.entry(next).or_default().push((baddr, false));
                        } else {
                            unbounded.insert(next);
                        }
                    }
                }
            }
            (unbounded, preds)
        };
        let is_verified = |this: &Self,
                           unbounded: &HashSet<u32>,
                           preds: &HashMap<u32, Vec<(u32, bool)>>,
                           cb: &CrossBlockBound| {
            let Some(reg) = cb.entry_reg else {
                return false;
            };
            if unbounded.contains(&cb.block_addr) {
                return false;
            }
            let Some(BlockType::Instrs(b_instrs)) = this.blocks.get(&cb.block_addr).map(|b| &b.ty)
            else {
                return false;
            };
            if !block::block_preserves_index(b_instrs, cb.ip, reg, cb.direct_scale4) {
                return false;
            }
            let Some(incoming) = preds.get(&cb.block_addr) else {
                return false;
            };
            if incoming.is_empty() {
                return false;
            }
            incoming.iter().all(|&(pred_addr, taken)| {
                let Some(BlockType::Instrs(p_instrs)) = this.blocks.get(&pred_addr).map(|b| &b.ty)
                else {
                    return false;
                };
                block::pred_self_edge_bound(p_instrs, taken, reg, cb.direct_scale4)
                    == Some(cb.bound)
            })
        };

        // If a verified table had a non-code hole before `cb.bound`, discover the remaining
        // valid targets within `0..cb.bound` and re-drain (plus re-split) before finalizing.
        let (unbounded, preds) = loop {
            let (unbounded, preds) = build_cfg(self);
            let mut new_targets = Vec::new();
            for cb in self.cross_block_bounds.values() {
                if is_verified(self, &unbounded, &preds, cb) {
                    for (slot, t) in self.bounded_slots(cb.table, 0, cb.bound) {
                        if !self.blocks.contains_key(&t) && !self.queue.invalid.contains(&t) {
                            new_targets.push((cb.table, slot, t));
                        }
                    }
                }
            }
            if new_targets.is_empty() {
                break (unbounded, preds);
            }
            for (table, slot, t) in new_targets {
                self.table_targets.entry(table).or_default().push(t);
                let st = self.scanned_tables.entry(table).or_default();
                st.forward.push((slot, t));
                st.forward.sort_unstable_by_key(|&(s, _)| s);
                st.forward.dedup_by_key(|(s, _)| *s);
                self.mark_entry_edge(t);
                self.queue.enqueue(self.module.local_addr(t));
            }
            self.drain();
            self.split_at_continuations();
            self.split_at_named();
            self.split_after_steps();
        };

        let mut verified = 0usize;
        let mut unverified = 0usize;
        for cb in std::mem::take(&mut self.cross_block_bounds).into_values() {
            if is_verified(self, &unbounded, &preds, &cb) {
                verified += 1;
                // Ensure `scanned_tables` and `table_ranges` reflect the full proven forward
                // span (including tables starting with a non-code hole, H183/H193, and trailing
                // non-code slots for writable-memory checks).
                let slots = self.bounded_slots(cb.table, 0, cb.bound);
                let (fwd_read, bwd_read) = {
                    let st = self.scanned_tables.entry(cb.table).or_default();
                    st.forward.extend(slots);
                    st.forward.sort_unstable_by_key(|&(s, _)| s);
                    st.forward.dedup_by_key(|(s, _)| *s);
                    st.forward_read = st.forward_read.max(cb.bound);
                    (st.forward_read, st.backward_read)
                };
                self.update_table_ranges(cb.table, fwd_read, bwd_read);
                let complete =
                    cb.is_call || (cb.direct_scale4 && self.is_readonly_range(cb.table, cb.bound));
                if complete {
                    self.bounded_table_len.insert(
                        cb.ip,
                        jump_table::BoundedJump {
                            first: 0,
                            len: cb.bound,
                            rel_base: None,
                        },
                    );
                    self.jump_table_of.insert(cb.ip, cb.table);
                } else {
                    self.incomplete_jmp_tables.insert(cb.ip, cb.table);
                }
            } else {
                unverified += 1;
                if cb.is_call {
                    self.jump_table_of.insert(cb.ip, cb.table);
                } else {
                    self.incomplete_jmp_tables.insert(cb.ip, cb.table);
                }
            }
        }
        log::debug!(
            "jump tables: cross-block bounds: {verified} verified (direct pred bounds), \
             {unverified} unverified (kept unbounded and incomplete)"
        );
    }

    /// 32-bit code: which jumps and calls through a table have a known index, and which one
    /// (ranges.rs). For a jump that is the only bound believed. Cases the scan didn't get to are
    /// decoded.
    fn prove_tables(&mut self) {
        if !matches!(self.module, Module::Windows(m) if m.bits == 32) {
            return;
        }
        loop {
            let mut entries: HashSet<u32> = self.taken().into_iter().collect();
            entries.extend(self.imm_entries.iter().copied());
            entries.extend(self.resolved_indirect.values().copied());
            let blocks = self.blocks.iter().map(|(&at, b)| (at, b));
            let targets = |at: u32| self.table_targets.get(self.jump_table_of.get(&at)?);
            let sites = ranges::sites(self.module, self.mem, self.steps, blocks, entries, targets);
            let mut again = false;
            // The jumps that read nothing in front of their table: the index isn't below 0, nor
            // so high that the address wraps around.
            let ahead = |(table, index): (u32, ranges::Range)| {
                index.0 >= 0 && table as u64 + 4 * index.1 as u64 + 3 <= u32::MAX as u64
            };
            let forward: HashSet<u32> = (sites.iter())
                .filter(|s| !s.call && s.table.is_some_and(ahead))
                .map(|s| s.at)
                .collect();
            for s in sites {
                if !s.call {
                    self.bounded_table_len.remove(&s.at);
                }
                let Some((table, index)) = s.table else {
                    continue;
                };
                if ranges::entries(self.module, self.mem, table, index).is_none() {
                    continue;
                }
                let bound = jump_table::BoundedJump {
                    first: index.0,
                    len: (index.1 - index.0) as usize + 1,
                    rel_base: None,
                };
                self.bounded_table_len.insert(s.at, bound);
                // Its cases are no longer entered from anywhere (taken.rs).
                again |= self.jump_table_of.insert(s.at, table).is_none();
                self.incomplete_jmp_tables.remove(&s.at);
                for (_, t) in self.bounded_slots(table, bound.first, bound.len) {
                    let known = self.table_targets.entry(table).or_default();
                    if !known.contains(&t) {
                        known.push(t);
                        self.mark_entry_edge(t);
                        self.queue.enqueue(self.module.local_addr(t));
                        again = true;
                    }
                }
            }
            if !again {
                // Cases that other code may go to are entered from anywhere, which may leave
                // another jump without its bound.
                if !self.note_used_tables(&forward) {
                    return;
                }
                continue;
            }
            self.drain();
            self.split_at_continuations();
            self.split_at_named();
            self.split_after_steps();
            // A jump decoded again, its block being split, has only a bound to be looked at.
            self.resolve_cross_block_bounds();
        }
    }

    /// --scan-immediates: a code address pushed or stored by mov (a callback: `push offset f`
    /// to a thread or window-procedure API, a function pointer stored in a struct) is a function
    /// entry if it looks like a function start, even when discovery already decoded code there
    /// from another path: a block that a misdecode of padding or data runs into, or the middle of
    /// a block decoded at the wrong offset. As a scan candidate it was dropped (drain never splits
    /// a block for one), and a block with a predecessor isn't a function entry, so an indirect
    /// call there found no function. Promoted (the block split at it, as for --force-entries),
    /// when:
    /// - it doesn't look like a constant: low 16 bits zero, or the three low bytes alike
    ///   (0x404040);
    /// - what precedes it ends a function: padding (int3, nop), ret, ret n or jmp;
    /// - it is an instruction start: a block's start, an instruction boundary within a block,
    ///   or bytes that decode as code (then a block running over it mid-instruction is a decode
    ///   at the wrong offset: the bytes before it end a function; decodes may overlap).
    fn promote_immediates(&mut self) {
        let mut hits = std::mem::take(&mut self.imm_pointers);
        hits.sort_unstable();
        hits.dedup();
        let mut promoted: Vec<u32> = hits
            .into_iter()
            .filter(|&a| self.promote(a, false))
            .collect();
        let tables = self.recover_tables();
        // A word of a table of code pointers is reached through the table whether or not it
        // starts a function of its own.
        tables.iter().for_each(|&a| self.taken.name(a));
        promoted.extend(tables.into_iter().filter(|&a| self.promote(a, true)));
        self.drain();
        // Code addresses that flow through registers and memory to a call, an argument or a
        // store (constflow.rs).
        let module = self.module;
        let is_code = |a: u32| module.is_code(a);
        let is_iat = |a: u32| self.iat_refs.contains_key(&a);
        let entries: HashSet<u32> = self.table_targets.values().flatten().copied().collect();
        let mut flow = constflow::flows(&self.blocks, &entries, &is_code, &is_iat);
        flow.evidence.sort_unstable();
        flow.evidence.dedup();
        let n = flow.evidence.len();
        flow.evidence.iter().for_each(|&a| self.taken.name(a));
        let before = promoted.len();
        promoted.extend(flow.evidence.into_iter().filter(|&a| self.promote(a, true)));
        log::info!(
            "constflow: {n} code addresses passed, stored or called, {} taken; {} indirect \
             calls/jumps resolved, {} more to imports",
            promoted.len() - before,
            flow.resolved.len(),
            flow.imports.len()
        );
        // An import reached through a register reports as resolved: 0 marks it.
        self.resolved_indirect = flow.resolved;
        self.resolved_indirect
            .extend(flow.imports.iter().map(|&site| (site, 0)));
        self.drain();
        promoted.sort_unstable();
        promoted.dedup();
        promoted.retain(|a| self.blocks.contains_key(a));
        log::info!(
            "scan-immediates: {} code addresses (pushed, stored, in tables) are function entries",
            promoted.len()
        );
        self.imm_entries = promoted;
    }

    /// Queue `addr` to become a function entry (see promote_immediates); whether it was taken.
    /// `strong`: other evidence says it is called (a table of code pointers), so a block that
    /// already starts there needn't follow a function's end.
    fn promote(&mut self, addr: u32, strong: bool) -> bool {
        if looks_constant(addr) {
            return false;
        }
        if strong && self.blocks.contains_key(&addr) {
            return true;
        }
        let function_end = self.follows_function_end(addr);
        if !function_end {
            return false;
        }
        if self.blocks.contains_key(&addr) {
            return true;
        }
        let boundary = self.find_containing_block(addr).map(|baddr| {
            let BlockType::Instrs(instrs) = &self.blocks[&baddr].ty else {
                return false;
            };
            instrs.iter().any(|i| i.ip.to_addr() == addr)
        });
        // Mid-instruction in a block, that block is a decode at the wrong offset (the bytes
        // before end a function): decodes may overlap.
        if boundary != Some(true)
            && (self.queue.invalid.contains(&addr)
                || !self.looks_like_code(addr)
                || self.reads_as_data(addr))
        {
            return false;
        }
        self.queue.enqueue(self.module.local_addr(addr));
        true
    }

    /// Tables of code pointers in data (C++ vtables, handler tables), found from the code that
    /// refers to them (`table_refs`: a data address a constructor stores, `mov dword [reg],
    /// offset X`, or the base of an indexed read, `call [X+reg*4]`): the words at X while each
    /// is a code address that decodes as code, up to the first that isn't. A table stored by
    /// mov counts from one entry, a table base from two (a single word may be a coincidence).
    /// With relocations these words were scan candidates already, but nothing made them
    /// function entries; exes without relocations had nothing pointing at them.
    fn recover_tables(&mut self) -> Vec<u32> {
        let mut refs = std::mem::take(&mut self.table_refs);
        refs.sort_unstable();
        refs.dedup();
        let mut out = Vec::new();
        let mut tables = 0;
        for (x, stored) in refs {
            // A switch's jump table (its targets are labels within a function). A table
            // reached by a `call` holds functions, so its words still become function entries.
            if !self.called_tables.contains(&x)
                && (self.seen_tables.contains_key(&x) || self.table_targets.contains_key(&x))
            {
                continue;
            }
            let mut words = Vec::new();
            let mut a = x;
            while words.len() < 4096 && self.in_data(a) && self.in_data(a + 3) {
                let w = self.mem.read::<u32>(a);
                if !self.module.is_code(w) || looks_constant(w) || !self.looks_like_code(w) {
                    break;
                }
                words.push(w);
                a += 4;
            }
            if words.len() >= if stored { 1 } else { 2 } {
                tables += 1;
                out.extend(words);
            }
        }
        out.sort_unstable();
        out.dedup();
        log::info!(
            "tables: {tables} tables of code pointers in data, {} entries",
            out.len()
        );
        out
    }

    /// Whether `addr` is in a mapping of the module other than its code (and the null page):
    /// a data section between two code sections is one (Module::is_code). A table of
    /// relocated pointers in a code section is not (Module::in_pointer_table): a switch's
    /// targets are no functions, which the entries of a table in data become
    /// (recover_tables).
    pub(super) fn in_data(&self, addr: u32) -> bool {
        (!self.module.code_memory().contains(&addr) || self.module.in_data_section(addr))
            && self
                .mem
                .mappings
                .vec()
                .iter()
                .any(|m| m.addr != 0 && (m.addr..m.addr + m.size).contains(&addr))
    }

    /// Whether the bytes before `addr` end a function: int3/nop padding, ret, ret n, or a jmp,
    /// possibly followed by alignment padding (see ends_function).
    fn follows_function_end(&self, addr: u32) -> bool {
        let code = self.module.code_memory();
        // Up to PAD_WINDOW bytes before addr, all within the code.
        let Some(n) = (5..=PAD_WINDOW)
            .rev()
            .find(|&n| addr.checked_sub(n).is_some_and(|s| code.contains(&s)))
        else {
            return false;
        };
        let Some(before) = self.mem.slice_all(addr - n).get(..n as usize) else {
            return false;
        };
        // Cheap first: most candidates fail on the bytes alone.
        if !ends_function(before, |_, _| true) {
            return false;
        }
        let ends = follows_end(before, addr, |a| self.block_instrs_at(a));
        if !ends {
            log::debug!("{addr:x}: function end before it is not on an instruction boundary");
        }
        ends
    }

    /// The instructions of the decoded block covering `addr`, if any.
    fn block_instrs_at(&self, addr: u32) -> Option<&[crate::Instr]> {
        let (_, block) = self.blocks.range(..=addr).next_back()?;
        let BlockType::Instrs(instrs) = &block.ty else {
            return None;
        };
        let range = instrs.first()?.ip.to_addr()..instrs.last()?.next_ip().to_addr();
        range.contains(&addr).then_some(&instrs[..])
    }

    /// Process the high-confidence queue to exhaustion, interleaved with promoting
    /// scanned (lower-confidence) candidates one at a time.
    fn drain(&mut self) {
        loop {
            while let Some(ip) = self.queue.pop(&self.blocks) {
                self.process(ip);
            }

            let Some(addr) = self.queue.pop_candidate(&self.blocks) else {
                break;
            };
            if self.stop_at(addr) {
                self.queue.refused.insert(addr);
                continue;
            }
            // Never split an existing block based on a mere scan hit; direct
            // control flow that reaches the address will do that instead. The exception is
            // a hit right after alignment padding: a function placed after one that ends in
            // a no-return call, which the padding block runs into.
            if let Some(baddr) = self.find_containing_block(addr) {
                if !self.follows_padding(baddr, addr) {
                    continue;
                }
            }
            if !self.looks_like_code(addr) || self.reads_as_data(addr) {
                self.queue.refused.insert(addr);
                continue;
            }
            self.mark_entry_edge(addr);
            self.queue.enqueue(self.module.local_addr(addr));
        }
    }

    fn process(&mut self, ip: IP) {
        let addr = ip.to_addr();
        if self.stop_at(addr) {
            // A jump table starts here (tables.rs).
            self.queue.invalid.insert(addr);
            return;
        }

        // If this ip is contained within an existing block, it means it is a
        // jmp within some other code.
        // Re-queue the other block for re-parsing after this one so that it can be split.
        if let Some(baddr) = self.find_containing_block(addr) {
            if let Some(block) = self.blocks.remove(&baddr) {
                if let BlockType::Instrs(instrs) = &block.ty {
                    self.queue.enqueue(instrs[0].ip);
                }
            }
        }

        match self.decode_one(ip) {
            Ok(block) => {
                self.blocks.insert(addr, block);
            }
            Err(e) => {
                log::warn!("omitting {ip}: {e}");
                self.queue.invalid.insert(addr);
            }
        }
    }

    /// Whether the instruction ending at `addr` in block `baddr` is padding (nop, int3).
    fn follows_padding(&self, baddr: u32, addr: u32) -> bool {
        let BlockType::Instrs(instrs) = &self.blocks[&baddr].ty else {
            return false;
        };
        instrs.iter().any(|i| {
            i.next_ip().to_addr() == addr
                && matches!(
                    i.iced.mnemonic(),
                    iced_x86::Mnemonic::Nop | iced_x86::Mnemonic::Int3
                )
        })
    }

    /// If addr falls in the middle of an existing block, return that block's address.
    fn find_containing_block(&self, addr: u32) -> Option<u32> {
        let (&baddr, block) = self.blocks.range(..addr).last()?;
        if let BlockType::Instrs(instrs) = &block.ty {
            let range =
                instrs.first().unwrap().ip.to_addr()..instrs.last().unwrap().next_ip().to_addr();
            if range.contains(&addr) {
                return Some(baddr);
            }
        }
        None
    }

    fn looks_like_ascii(&self, data: &[u8]) -> bool {
        for (i, c) in data.iter().copied().enumerate() {
            if c == 0 {
                return i > 8; // minimum string length
            }
            if !(c == 0xa || (0x20..0x7f).contains(&c)) {
                return false;
            }
        }
        false
    }

    /// Check if the data at the given address looks like it might be utf16 text.
    fn looks_like_utf16(&self, data: &[u8]) -> bool {
        for (i, [lo, hi]) in data.as_chunks::<2>().0.iter().copied().enumerate() {
            if hi != 0 {
                return false;
            }
            if lo == 0 {
                return i > 4; // minimum string length
            }
            if lo > 0x7f {
                return false;
            }
        }
        false
    }

    /// Cheap validation for scanned code address candidates: the bytes must
    /// decode as plausible instructions.
    fn looks_like_code(&self, addr: u32) -> bool {
        // A leading zero byte is padding, or zeroed data.
        self.mem.bytes.get(addr as usize) != Some(&0) && self.decodes_like_code(addr)
    }

    /// looks_like_code's other tests: not text, and decodes as instructions.
    fn decodes_like_code(&self, addr: u32) -> bool {
        if !self.module.is_code(addr) {
            return false;
        }
        let data = self.mem.slice_all(addr);
        if data.len() < 2 {
            return false;
        }
        let len = data.len().min(64);
        if self.looks_like_utf16(&data[..len]) {
            return false;
        }
        if self.looks_like_ascii(&data[..len]) {
            return false;
        }
        let mut decoder = iced_x86::Decoder::with_ip(
            self.module.bitness(),
            &data[..len],
            addr as u64,
            iced_x86::DecoderOptions::NONE,
        );
        let mut n = 0;
        while decoder.can_decode() {
            let instr = decoder.decode();
            if instr.is_invalid() {
                // Truncated final instruction is fine; garbage is not.
                return n > 0 && decoder.position() + 16 > len;
            }
            n += 1;
            use iced_x86::FlowControl::*;
            match instr.flow_control() {
                Return | UnconditionalBranch | IndirectBranch | Interrupt => break,
                _ => {}
            }
            if n >= 4 {
                break;
            }
        }
        n >= 1
    }

    fn decode_one(&mut self, block_ip: IP) -> anyhow::Result<Block> {
        let instrs = block::BlockDecoder::new(self, block_ip).go()?;
        let info = self.addr_info.get(&block_ip.to_addr());
        Ok(Block {
            name: info.map(|info| info.name.clone()),
            ty: BlockType::Instrs(instrs),
        })
    }

    fn scan_for_pointers(&mut self) {
        if self.module.segment_addressed() {
            log::error!("--scan-memory not supported for segmented (DOS) modules");
            return;
        }
        let is64 = self.module.bitness() == 64;
        // 64-bit PE32+ images with a relocation directory list every absolute code pointer in
        // their DIR64 relocations (m.reloc_entries / m.reloc_code), so scanning raw data bytes
        // can only pick up false positives. Without relocations, scan 64-bit pointers only and
        // skip .rsrc (icons/manifests) so 32-bit pixel words aren't mistaken for code pointers.
        if is64 && matches!(self.module, Module::Windows(m) if !m.reloc_dir.is_empty()) {
            return;
        }
        let code = self.module.code_memory();
        // The image's headers, its relocation directory, its IAT slots, and (in 64-bit images)
        // its `.rsrc` section hold no pointers into local code.
        let width: u32 = if is64 { 8 } else { 4 };
        let mut not_pointers = match self.module {
            Module::Windows(m) => {
                let mut v = vec![m.headers.clone(), m.reloc_dir.clone()];
                if is64 && let Some(rsrc) = m.resources.clone() {
                    v.push(rsrc);
                }
                v
            }
            Module::DOS(_) => Vec::new(),
        };
        if !self.iat_refs.is_empty() {
            let mut iat: Vec<u32> = self.iat_refs.keys().copied().collect();
            iat.sort_unstable();
            for addr in iat {
                let end = addr.saturating_add(width);
                if let Some(last) = not_pointers.last_mut()
                    && last.end == addr
                {
                    last.end = end;
                } else {
                    not_pointers.push(addr..end);
                }
            }
        }
        let mut found = Vec::new();
        for mapping in self.mem.mappings.vec() {
            if mapping.addr == 0 || mapping.addr == code.start {
                continue;
            }
            log::info!("scanning mapping {:?}", mapping);
            let data = self.mem.slice(mapping.addr, mapping.size);
            for ofs in 0..data.len().saturating_sub(width as usize) {
                // A word with a byte of one of them is no stored pointer.
                let at = mapping.addr + ofs as u32;
                if not_pointers
                    .iter()
                    .any(|r| at < r.end && at.saturating_add(width) > r.start)
                {
                    continue;
                }
                let value = if is64 {
                    let v = u64::from_le_bytes(data[ofs..ofs + 8].try_into().unwrap());
                    let Ok(v32) = u32::try_from(v) else {
                        continue;
                    };
                    v32
                } else {
                    u32::from_le_bytes([data[ofs], data[ofs + 1], data[ofs + 2], data[ofs + 3]])
                };
                if code.contains(&value) {
                    found.push((at, value));
                }
            }
        }
        // Decode aligned function-start hits before lower-confidence hits so that a coincidental
        // word in an earlier section (such as an ASCII string tail in `.rdata`) does not decode
        // mid-instruction before the real function pointer (in `.data`) is decoded and covers it.
        let mut candidates: Vec<(u8, u32)> = Vec::new();
        for (at, value) in found {
            self.taken.store(at, value);
            if self.module.is_code(value) {
                let aligned = at & 3 == 0;
                let func_start = self.follows_function_end(value);
                let tier = match (func_start, aligned) {
                    (true, true) => 0,
                    (true, false) => 1,
                    (false, true) => 2,
                    (false, false) => 3,
                };
                candidates.push((tier, value));
            }
        }
        candidates.sort_by_key(|&(tier, _)| tier);
        for (_, value) in candidates {
            self.queue.add_candidate(value);
        }
    }

    /// The blocks decoded in a data section inside the code range (Module::in_data_section).
    /// No scan's hit is taken for code there, so a call, a jump, an export or an entry point
    /// led to each, or the code before it ran on into it.
    fn code_in_data_sections(&self) -> Vec<u32> {
        self.blocks
            .iter()
            .filter(|(at, block)| {
                matches!(block.ty, BlockType::Instrs(_)) && self.module.in_data_section(**at)
            })
            .map(|(&at, _)| at)
            .collect()
    }

    /// Say so when code was decoded in a data section: unusual enough to be a mistake of the
    /// program's headers or of discovery (issue 2997).
    fn warn_code_in_data_sections(&self) {
        let at = self.code_in_data_sections();
        if at.is_empty() {
            return;
        }
        let some: Vec<String> = at.iter().take(8).map(|a| format!("{a:08x}")).collect();
        log::warn!(
            "{} blocks of code are in a section without the CODE or EXECUTE flag, kept since a \
             call, a jump, an export or an entry point leads there ({})",
            at.len(),
            some.join(", ")
        );
    }

    /// The blocks decoded inside a table of relocated pointers in the code
    /// (Module::in_pointer_table): no scan's hit is taken for code there either.
    fn code_in_pointer_tables(&self) -> Vec<u32> {
        self.blocks
            .iter()
            .filter(|(at, block)| {
                matches!(block.ty, BlockType::Instrs(_)) && self.module.in_pointer_table(**at)
            })
            .map(|(&at, _)| at)
            .collect()
    }

    /// Say so when a block starts inside a table of relocated pointers: its bytes are
    /// addresses, whatever led there.
    fn warn_code_in_pointer_tables(&self) {
        let at = self.code_in_pointer_tables();
        if at.is_empty() {
            return;
        }
        let some: Vec<String> = at.iter().take(8).map(|a| format!("{a:08x}")).collect();
        log::warn!(
            "{} blocks of code start inside a table of relocated pointers in the code, kept \
             since a call, a jump, an export or an entry point leads there ({})",
            at.len(),
            some.join(", ")
        );
    }

    /// Search uncovered code ranges for `push ebp; mov ebp, esp` function
    /// prologues, adding them as candidates. Not those already decided on: they stay
    /// uncovered, and discover() scans until there is nothing to add.
    fn scan_gaps_for_prologues(&mut self) {
        for gap in self.gaps() {
            let data = self.mem.slice(gap.start, gap.end - gap.start);
            if data.len() < 3 {
                continue;
            }
            for i in 0..data.len() - 2 {
                if data[i] == 0x55 && data[i + 1] == 0x8b && data[i + 2] == 0xec {
                    let addr = gap.start + i as u32;
                    if self.blocks.contains_key(&addr)
                        || self.queue.invalid.contains(&addr)
                        || self.queue.refused.contains(&addr)
                    {
                        continue;
                    }
                    // A guess that something calls it: nothing in the code branches there.
                    self.taken.name(addr);
                    self.queue.add_candidate(addr);
                }
            }
        }
    }

    pub fn generate_report(&self) -> Report {
        use report::*;
        let mut report = Report::default();
        for (&addr, imp) in self.iat_refs.iter() {
            report.iat.push(IATEntry {
                addr,
                func: format!("{dll}!{func}", dll = imp.dll, func = imp.func),
            });
        }
        report
    }
}

/// An immediate that looks like a constant rather than an address: low 16 bits zero, or the
/// three low bytes alike (0x404040, a fill pattern).
fn looks_constant(addr: u32) -> bool {
    let [b0, b1, b2, _] = addr.to_le_bytes();
    addr & 0xffff == 0 || (b0 == b1 && b1 == b2)
}

/// How far back ends_function looks for a function's end through alignment padding.
const PAD_WINDOW: u32 = 16;

/// Whether `before` (the bytes just before an address) ends with the end of a function: ret,
/// ret n, a jmp, or int3/nop padding, possibly followed by alignment padding. Watcom pads
/// between functions with zero bytes and no-op instructions (`mov eax,eax`, `lea eax,[eax+0]`
/// in its 3-, 4-, 6- and 7-byte encodings: Intel SDM vol. 2, LEA and MOV, ModRM/SIB tables), so
/// a callback such as a qsort comparator (`push offset cmp`) often follows those rather than
/// the previous function's ret (issue 1534).
///
/// `is_end(i, len)` vets a match: the `len`-byte ret/jmp/int3/nop at `before[i..]`.
fn ends_function(before: &[u8], is_end: impl Fn(usize, usize) -> bool) -> bool {
    const PADS: [&[u8]; 5] = [
        &[0x8d, 0x84, 0x20, 0, 0, 0, 0], // lea eax,[eax+eiz*1+00000000h]
        &[0x8d, 0x80, 0, 0, 0, 0],       // lea eax,[eax+00000000h]
        &[0x8d, 0x44, 0x20, 0],          // lea eax,[eax+eiz*1+00h]
        &[0x8d, 0x40, 0],                // lea eax,[eax+00h]
        &[0x8b, 0xc0],                   // mov eax,eax
    ];
    let mut b = before;
    loop {
        let n = b.len();
        let at = |back: usize| n.checked_sub(back).and_then(|i| b.get(i)).copied();
        // ...ret / int3 / nop, ...ret n (c2 iw), ...jmp rel32 (e9 id), ...jmp rel8 (eb ib).
        let ends = [
            (1, matches!(at(1), Some(0xcc | 0x90 | 0xc3))),
            (3, at(3) == Some(0xc2)),
            (5, at(5) == Some(0xe9)),
            (2, at(2) == Some(0xeb)),
        ];
        if ends.iter().any(|&(len, m)| m && is_end(n - len, len)) {
            return true;
        }
        if let Some(rest) = PADS.iter().find_map(|pad| b.strip_suffix(*pad)) {
            b = rest;
        } else if let Some((&0, rest)) = b.split_last() {
            b = rest;
        } else {
            return false;
        }
    }
}

/// Whether `before` (the bytes just before `addr`) ends a function (ends_function), with the
/// ret/jmp/int3/nop on an instruction boundary (issue 1546): `83 65 cc 00` (`and dword
/// [ebp-34h],0`) ends in what reads as int3 then a zero pad byte. `block_of(a)` gives the
/// decoded block covering `a`. Where one covers the match, an instruction of it must end where
/// the match ends and be a ret, jmp, int3 or nop (`rep ret` included). No block there: no
/// evidence against the bytes. A block running over `addr` mid-instruction is a decode at the
/// wrong offset (see promote), so it isn't evidence either.
fn follows_end<'b>(
    before: &[u8],
    addr: u32,
    block_of: impl Fn(u32) -> Option<&'b [crate::Instr]>,
) -> bool {
    let base = addr - before.len() as u32;
    ends_function(before, |i, len| {
        let start = base + i as u32;
        let Some(instrs) = block_of(start) else {
            return true;
        };
        let block_end = instrs.last().map_or(0, |x| x.next_ip().to_addr());
        if block_end > addr && !instrs.iter().any(|x| x.ip.to_addr() == addr) {
            return true;
        }
        let end = start + len as u32;
        instrs.iter().any(|x| {
            use iced_x86::FlowControl::*;
            x.next_ip().to_addr() == end
                && (matches!(x.iced.flow_control(), Return | UnconditionalBranch)
                    || matches!(
                        x.iced.mnemonic(),
                        iced_x86::Mnemonic::Int3 | iced_x86::Mnemonic::Nop
                    ))
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn padding_after_function_end() {
        use super::ends_function;
        // Shadow Warrior's qsort comparator at 442914: ret, zero bytes, a 4-byte no-op lea.
        let sw = [0x5b, 0xc3, 0, 0, 0, 0, 0, 0, 0x8d, 0x44, 0x20, 0x00];
        assert!(ends_function(&sw, |_, _| true));
        for pad in [
            &[0xc3, 0x8d, 0x40, 0x00][..],
            &[0x5b, 0xc3, 0x8b, 0xc0],
            &[0x5a, 0xc3, 0x8d, 0x80, 0, 0, 0, 0],
            &[0xc3, 0x8d, 0x84, 0x20, 0, 0, 0, 0],
            &[0xc3, 0, 0, 0],
            &[0xe9, 1, 2, 3, 4, 0x8b, 0xc0],
            &[0x01, 0xc3, 0x90, 0x90],
        ] {
            assert!(ends_function(pad, |_, _| true), "{pad:02x?}");
        }
        // Not after a function's end: code running on, data, a lea that isn't a no-op.
        for not in [
            &[0x0f, 0xbe, 0x1c, 0x5d][..],
            &[0x89, 0xd8, 0x8b, 0xc0],
            &[0x01, 0x02, 0, 0, 0],
            &[0x50, 0x8d, 0x41, 0x00],
            &[0, 0, 0, 0],
            &[],
        ] {
            assert!(!ends_function(not, |_, _| true), "{not:02x?}");
        }
    }

    /// A decoded block at `ip`: `code` up to its first ret/jmp, inclusive.
    fn block_at(code: &[u8], ip: u32) -> Vec<crate::Instr> {
        let mut d = iced_x86::Decoder::with_ip(32, code, ip as u64, iced_x86::DecoderOptions::NONE);
        let mut v = Vec::new();
        while d.can_decode() {
            let iced = d.decode();
            use iced_x86::FlowControl::*;
            let end = matches!(iced.flow_control(), Return | UnconditionalBranch);
            v.push(crate::Instr {
                ip: crate::IP::Flat(iced.ip32()),
                iced,
                hint: None,
            });
            if end {
                break;
            }
        }
        v
    }

    /// follows_end for `code[..at]` before a candidate at `BASE + at`, with `block` (decoded at
    /// BASE) the only known code.
    fn follows(code: &[u8], at: usize, block: Option<&[u8]>) -> bool {
        const BASE: u32 = 0x622830;
        let instrs = block.map(|b| block_at(b, BASE)).unwrap_or_default();
        let covers = |a: u32| {
            let end = instrs.last().map_or(BASE, |x| x.next_ip().to_addr());
            (BASE..end).contains(&a).then_some(&instrs[..])
        };
        super::follows_end(&code[..at], BASE + at as u32, covers)
    }

    #[test]
    fn function_end_on_instruction_boundary() {
        use super::ends_function;
        // Halo's _CallSETranslator lSetup (622840) follows `and dword [ebp-34h],0` (83 65 cc 00):
        // the bytes read as int3 then a zero pad byte, but the cc is the instruction's disp8.
        let halo = [
            0x55, 0x8b, 0xec, 0x83, 0x65, 0xcc, 0x00, 0x83, 0x7d, 0xfc, 0x00, 0xc3,
        ];
        assert!(ends_function(&halo[..7], |_, _| true));
        assert!(!follows(&halo, 7, Some(&halo)));
        // Mid-instruction ret and mov eax,eax: mov [ebp-4],0c3h; mov eax,0c08bc300h.
        let imm = [0xc7, 0x45, 0xfc, 0xc3, 0x00, 0x00, 0x00, 0xc3];
        assert!(!follows(&imm, 7, Some(&imm)));
        let mov = [0xb8, 0x00, 0xc3, 0x8b, 0xc0, 0xc3];
        assert!(!follows(&mov, 5, Some(&mov)));

        // Real ends: ret then Watcom padding (the padding in no block), rep ret, a jmp whose
        // rel32 ends in c3.
        let sw = [0x5b, 0xc3, 0, 0, 0x8d, 0x44, 0x20, 0x00, 0x55];
        assert!(follows(&sw, 8, Some(&sw)));
        let rep = [0x5d, 0xf3, 0xc3, 0x8b, 0xc0, 0x55];
        assert!(follows(&rep, 5, Some(&rep)));
        let jmp = [0x50, 0xe9, 0x01, 0x02, 0x03, 0xc3, 0x55];
        assert!(follows(&jmp, 6, Some(&jmp)));
        // No decoded code there, or a decode running over the candidate mid-instruction (at the
        // wrong offset): no evidence against the bytes.
        assert!(follows(&halo, 7, None));
        let wrong = [0xb8, 0xc3, 0x55, 0x8b, 0xec, 0xc3];
        assert!(follows(&wrong, 2, Some(&wrong)));
    }

    #[test]
    fn constant_immediates() {
        use super::looks_constant;
        for c in [0x404040, 0x606060, 0x4f0000, 0x410000] {
            assert!(looks_constant(c), "{c:x}");
        }
        // Blood Money's callbacks (push offset f).
        for a in [0x406750, 0x4f4d60, 0x736778, 0x737378] {
            assert!(!looks_constant(a), "{a:x}");
        }
    }
}
