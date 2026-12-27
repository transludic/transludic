//! Real-mode 16-bit DOS modules in tc IR mode (deusex-web issue 2852):
//! partitions real-mode basic blocks into single-segment functions, lowers each function whole
//! through `front::tcfn::form_real` + `llvm::module_tc_linked`, emits `f_<entry>` wrappers calling
//! `runtime::tcir_real::enter`, populates `FUNCS` for every IR entry point, and reports any
//! unlowered instruction all at once via `tcir_dos::Refused`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use anyhow::{Result, bail};
use iced_x86::{FlowControl, Mnemonic, OpKind};

use super::CodeGen;
use super::func::{self, Func, MAX_FUNC_BLOCKS, Partition};
use super::tcir::{self, At, Ir};
use super::tcir_dos::Refused;
use crate::{Block, IP, front, ir, llvm, write_if_changed};

/// Mnemonics allowed in real-mode IR (covered by `theseus-jit::tests_tcexec_real` + core tests).
pub(super) fn tc_supported_real(m: Mnemonic) -> bool {
    use Mnemonic::*;
    tcir::tc_supported(m)
        || matches!(
            m,
            Hlt | Insb
                | Insd
                | Insw
                | Into
                | Iret
                | Iretd
                | Jae
                | Jg
                | Jge
                | Jl
                | Jle
                | Jno
                | Jnp
                | Jns
                | Jo
                | Jp
                | Js
                | Outsb
                | Outsd
                | Outsw
                | Salc
        )
}

/// Why `i` isn't lowered in real mode though the front end could.
pub(super) fn untested(i: &iced_x86::Instruction) -> Option<&'static str> {
    let m = i.mnemonic();
    (front::real_lowers(i) && !tc_supported_real(m)).then(|| {
        if tcir::JIT_ONLY.contains(&m) {
            "jit only"
        } else {
            "no tc test"
        }
    })
}

/// Real-mode linear target of a direct near branch/call `i` in segment `seg`.
fn near_lin(seg: u16, i: &iced_x86::Instruction) -> Option<u32> {
    match i.op0_kind() {
        OpKind::NearBranch16 => Some(((seg as u32) << 4) + (i.near_branch16() as u32)),
        OpKind::NearBranch32 => Some(((seg as u32) << 4) + (i.near_branch32() & 0xffff)),
        _ => None,
    }
}

/// Real-mode linear target of a direct far branch/call `i`.
fn far_lin(i: &iced_x86::Instruction) -> Option<u32> {
    match i.op0_kind() {
        OpKind::FarBranch16 => {
            Some(((i.far_branch_selector() as u32) << 4) + (i.far_branch16() as u32))
        }
        OpKind::FarBranch32 => {
            Some(((i.far_branch_selector() as u32) << 4) + (i.far_branch32() & 0xffff))
        }
        _ => None,
    }
}

/// Intra-segment successors and inter-function entry hints for a real-mode block.
fn real_edges(
    seg: u16,
    is: &[crate::Instr],
    jump_targets: &HashMap<u32, Vec<u32>>,
    block_segs: &HashMap<u32, u16>,
) -> (Vec<u32>, Vec<u32>) {
    let mut succ = Vec::new();
    let mut entries = Vec::new();
    let same_seg = |a: u32| block_segs.get(&a) == Some(&seg);
    for instr in is {
        match instr.iced.mnemonic() {
            Mnemonic::Call => {
                if let Some(t) = near_lin(seg, &instr.iced).or_else(|| far_lin(&instr.iced)) {
                    entries.push(t);
                }
            }
            Mnemonic::Jmp => {
                if let Some(t) = far_lin(&instr.iced) {
                    entries.push(t);
                }
            }
            _ => {}
        }
    }
    let Some(last) = is.last() else {
        return (succ, entries);
    };
    let next = last.next_ip().to_addr();
    match last.iced.flow_control() {
        FlowControl::Next => {
            if same_seg(next) {
                succ.push(next);
            }
        }
        FlowControl::ConditionalBranch => {
            if let Some(t) = near_lin(seg, &last.iced)
                && same_seg(t)
            {
                succ.push(t);
            }
            if same_seg(next) {
                succ.push(next);
            }
        }
        FlowControl::UnconditionalBranch => {
            if let Some(t) = near_lin(seg, &last.iced)
                && same_seg(t)
            {
                succ.push(t);
            }
        }
        FlowControl::IndirectBranch => {
            if let Some(ts) = jump_targets.get(&last.ip.to_addr()) {
                for &t in ts {
                    if same_seg(t) {
                        succ.push(t);
                    }
                }
            }
        }
        FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt => {
            if same_seg(next) {
                succ.push(next);
            }
        }
        _ => {}
    }
    (succ, entries)
}

/// Partition real-mode basic blocks into single-segment functions. Every block belongs to
/// exactly one function, never crossing `CS` segment boundaries, bounded by `MAX_FUNC_BLOCKS`.
pub(super) fn partition_real(
    blocks: &HashMap<u32, Block>,
    jump_targets: &HashMap<u32, Vec<u32>>,
    entry_point: u32,
    extra_entries: &[u32],
    taken: &[u32],
) -> (Partition, HashMap<u32, u16>) {
    let mut block_segs: HashMap<u32, u16> = HashMap::new();
    for (&addr, block) in blocks {
        if let Some(is) = func::instrs(block)
            && let Some(first) = is.first()
            && let IP::Seg(s) = first.ip
        {
            block_segs.insert(addr, s.seg);
        }
    }
    let mut succs: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut roots: BTreeSet<u32> = BTreeSet::new();
    if block_segs.contains_key(&entry_point) {
        roots.insert(entry_point);
    }
    for &a in extra_entries.iter().chain(taken) {
        if block_segs.contains_key(&a) {
            roots.insert(a);
        }
    }
    let mut all_addrs: Vec<u32> = block_segs.keys().copied().collect();
    all_addrs.sort_unstable();
    for &addr in &all_addrs {
        let seg = block_segs[&addr];
        let is = func::instrs(&blocks[&addr]).unwrap();
        let (s, es) = real_edges(seg, is, jump_targets, &block_segs);
        succs.insert(addr, s);
        for e in es {
            if block_segs.contains_key(&e) {
                roots.insert(e);
            }
        }
    }

    let mut owner: BTreeMap<u32, u32> = BTreeMap::new();
    let mut funcs: Vec<Func> = Vec::new();
    let mut func_segs: HashMap<u32, u16> = HashMap::new();
    let build_func = |start: u32,
                      roots: &BTreeSet<u32>,
                      owner: &mut BTreeMap<u32, u32>,
                      funcs: &mut Vec<Func>,
                      func_segs: &mut HashMap<u32, u16>| {
        if owner.contains_key(&start) {
            return;
        }
        let seg = block_segs[&start];
        let mut fblocks = BTreeSet::new();
        let mut q = VecDeque::new();
        fblocks.insert(start);
        owner.insert(start, start);
        q.push_back(start);
        while let Some(b) = q.pop_front() {
            if let Some(nexts) = succs.get(&b) {
                for &t in nexts {
                    if fblocks.len() >= MAX_FUNC_BLOCKS {
                        break;
                    }
                    if t != start && roots.contains(&t) {
                        continue;
                    }
                    if block_segs.get(&t) == Some(&seg) && !owner.contains_key(&t) {
                        owner.insert(t, start);
                        fblocks.insert(t);
                        q.push_back(t);
                    }
                }
            }
        }
        func_segs.insert(start, seg);
        funcs.push(Func {
            entry: start,
            blocks: fblocks,
        });
    };

    for &r in &roots {
        build_func(r, &roots, &mut owner, &mut funcs, &mut func_segs);
    }
    for &addr in &all_addrs {
        build_func(addr, &roots, &mut owner, &mut funcs, &mut func_segs);
    }
    funcs.sort_by_key(|f| f.entry);
    let emitted_blocks = funcs.iter().map(|f| f.blocks.len()).sum();
    let part = Partition {
        jump_targets: jump_targets.clone(),
        incomplete_jumps: HashSet::new(),
        trimmed_jump_targets: HashMap::new(),
        funcs,
        owner,
        emitted_blocks,
        split: HashMap::new(),
    };
    (part, func_segs)
}

/// Loop heads in a real-mode function (any block targeted by an intra-function back edge or
/// cycle), so busy-wait loops serve pending timer/keyboard interrupts (`Op::DosDue`).
fn real_loop_heads(
    f: &Func,
    seg: u16,
    blocks: &HashMap<u32, Block>,
    jump_targets: &HashMap<u32, Vec<u32>>,
) -> HashSet<u32> {
    let mut heads = HashSet::new();
    let mut block_segs = HashMap::new();
    for &b in &f.blocks {
        block_segs.insert(b, seg);
    }
    for &b in &f.blocks {
        let Some(is) = blocks.get(&b).and_then(func::instrs) else {
            continue;
        };
        let (succs, _) = real_edges(seg, is, jump_targets, &block_segs);
        for t in succs {
            if f.blocks.contains(&t) && t <= b {
                heads.insert(t);
            }
        }
    }
    heads
}

/// Byte checks comparing `[start..end)` in guest memory against `bytes` (original image bytes).
fn byte_checks(start: u32, bytes: &[u8]) -> Vec<front::ByteCheck> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < bytes.len() {
        let rem = bytes.len() - off;
        let (size, mask, val) = if rem >= 4 {
            let v = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
            (4u8, u32::MAX, v)
        } else if rem >= 2 {
            let v = u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap()) as u32;
            (2u8, 0xffff, v)
        } else {
            (1u8, 0xff, bytes[off] as u32)
        };
        out.push(front::ByteCheck {
            addr: start + off as u32,
            size,
            mask,
            val,
        });
        off += size as usize;
    }
    out
}

impl CodeGen<'_> {
    /// Lower a real-mode function `f` (in segment `seg`) whole to `ir::Region`.
    pub(super) fn try_ir_real(
        &self,
        f: &Func,
        seg: u16,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> std::result::Result<ir::Region, (&'static str, Option<(u32, Mnemonic)>)> {
        let _at = At("lowering real-mode", f.entry);
        let mut code: Vec<(u32, &[crate::Instr])> = Vec::new();
        for &b in &f.blocks {
            let Some(is) = blocks.get(&b).and_then(func::instrs) else {
                return Err(("builtin block", None));
            };
            if is
                .iter()
                .any(|i| !matches!(i.ip, IP::Seg(s) if s.seg == seg))
            {
                return Err(("mixed segments", None));
            }
            code.push((b, is));
        }
        let mut jumps: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut patched: HashMap<u32, front::Patched> = HashMap::new();
        let mut checks: HashMap<u32, Vec<front::ByteCheck>> = HashMap::new();
        for &(_b, is) in &code {
            if let Some(i) = is.iter().find(|i| tcir::vector_unsupported(&i.iced)) {
                return Err(("mmx/sse", Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            if let Some((i, why)) = is.iter().find_map(|i| Some((i, untested(&i.iced)?))) {
                return Err((why, Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            for i in is {
                let lin = i.ip.to_addr();
                if self.smc_writable16.iter().any(|r| r.contains(&lin))
                    && let Some(bytes) = self
                        .mem
                        .bytes
                        .get(lin as usize..lin as usize + i.iced.len())
                {
                    let mut d =
                        iced_x86::Decoder::with_ip(16, bytes, 0, iced_x86::DecoderOptions::NONE);
                    let decoded = d.decode();
                    let co = d.get_constant_offsets(&decoded);
                    patched.insert(lin, front::Patched::of(&co));
                }
                let end = lin + i.iced.len() as u32;
                if let Some(site) = self
                    .smc_real_sites
                    .iter()
                    .find(|s| s.start < end && s.end > lin)
                    && let Some(orig) = site.variants.first()
                {
                    checks.insert(lin, byte_checks(site.start, orig));
                }
            }
            if let Some(last) = is.last()
                && let Some(ts) = part.jump_targets.get(&last.ip.to_addr())
            {
                let same: Vec<u32> = ts
                    .iter()
                    .copied()
                    .filter(|t| f.blocks.contains(t))
                    .collect();
                if !same.is_empty() {
                    jumps.insert(last.ip.to_addr(), same);
                }
            }
        }

        let iced: Vec<(u32, Vec<iced_x86::Instruction>)> = code
            .iter()
            .map(|(b, is)| (*b, is.iter().map(|i| i.iced).collect()))
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            iced.iter().map(|(b, v)| (*b, &v[..])).collect();
        let heads = real_loop_heads(f, seg, blocks, &part.jump_targets);
        let formed = front::tcfn::form_real(f.entry, seg, &refs)
            .map_err(|e| (e.why, Some((e.at, e.mnemonic))))?
            .with_real_due(heads)
            .with_jumps(jumps)
            .with_patched(patched)
            .with_checks(checks.clone())
            .with_count(super::func::count_on())
            .with_cpuid(super::sse());
        let formed = match &self.coverage {
            Some(cov) => formed.with_coverage(cov.ir_map(&f.blocks)),
            None => formed,
        };
        let (r, st) = front::tcfn::lower(&formed);
        if st.fallbacks != 0 {
            let at = r
                .blocks
                .iter()
                .flat_map(|b| &b.ops)
                .find_map(|op| match op {
                    ir::Op::Fallback { k, .. } => formed.instrs.get(*k as usize),
                    _ => None,
                });
            return Err((
                "fallback",
                at.map(|i| (((seg as u32) << 4) + (i.ip16() as u32), i.mnemonic())),
            ));
        }
        llvm::tc_check(&r).map_err(|_| ("tc_check", None))?;
        if let Err(why) = ir::verify(&r) {
            if self.wrong.borrow_mut().insert(f.entry) {
                log::error!(
                    "tc IR: real-mode function at {:#x} is wrong: {why}",
                    f.entry
                );
            }
            return Err(("verify", None));
        }
        // Every real-mode SMC site must have its guard emitted.
        let guarded = tcir::guard_addrs(&r);
        for (_, is) in &code {
            if let Some(i) = is.iter().find(|i| {
                checks.contains_key(&i.ip.to_addr()) && !guarded.contains(&i.ip.to_addr())
            }) {
                return Err(("smc site", Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
        }
        Ok(r)
    }

    /// Generate a real-mode 16-bit DOS module entirely in IR mode (`TC_IR=...`).
    pub(super) fn gen_real_ir(&mut self, outdir: &str) -> Result<Vec<String>> {
        tcir::check_ir_env()?;
        let hooks = func::hooked_addrs()?;
        if !hooks.is_empty() {
            let list: Vec<String> = hooks.iter().map(|a| format!("{a:#x}")).collect();
            bail!(
                "TC_HOOK is not supported in real-mode DOS (no hook dispatch): {}",
                list.join(", ")
            );
        }
        let mut extern_blocks: Vec<(u32, String)> = self
            .blocks
            .iter()
            .filter(|(_, b)| matches!(b.ty, crate::BlockType::Extern(_)))
            .map(|(&addr, b)| (addr, b.name()))
            .collect();
        extern_blocks.sort_by_key(|&(a, _)| a);
        if extern_blocks
            .iter()
            .any(|(_, name)| name != "::dos::com_exit")
        {
            bail!("--extern blocks are not supported in real-mode IR");
        }
        let blockers = tcir::IrBlockers {
            long: false,
            call_profile: func::call_profile_on(),
            trace: self.trace,
            fold_low: self.fold_low,
        };
        if let Some(why) = tcir::kept_out(blockers) {
            bail!("{why}");
        }
        let entry_addr = self.module.entry_point().to_addr();
        let (part, func_segs) = partition_real(
            self.blocks,
            self.jump_targets,
            entry_addr,
            self.entries,
            self.taken,
        );
        log::info!(
            "real-mode IR: {} functions, {} blocks",
            part.funcs.len(),
            part.owner.len()
        );
        if self.coverage_mode.is_on() {
            self.coverage = Some(super::coverage::Coverage::with_counts(
                part.owner.keys().copied(),
                self.blocks,
                self.coverage_mode.is_counts(),
            ));
        }

        let mut ir = Ir::default();
        let mut refused = Refused::default();
        for f in &part.funcs {
            let seg = func_segs[&f.entry];
            match self.try_ir_real(f, seg, &part, self.blocks) {
                Ok(r) => {
                    if let Some(cov) = &mut self.coverage {
                        cov.mark_gaps(&f.blocks, self.blocks, tcir::region_gap_addrs(&r));
                    }
                    let instrs: usize = f
                        .blocks
                        .iter()
                        .filter_map(|b| self.blocks.get(b).and_then(func::instrs))
                        .map(<[_]>::len)
                        .sum();
                    ir.lowered.push((f.entry, f.blocks.len(), instrs));
                    ir.regions.push(r);
                }
                Err(why) => {
                    refused.add_real(f, seg, self.blocks, why);
                    ir.unlowered.push((f.entry, why.0, why.1));
                }
            }
        }
        self.write_lists(outdir, &ir, &part, self.blocks)?;
        self.stop_if_wrong()?;
        if let Some(err) = refused.error("16-bit real-mode IR requires every function to lower") {
            bail!("{err}");
        }

        // Emit wrappers calling `runtime::tcir_real::enter`.
        let module_buf = std::mem::take(&mut self.buf);
        let mut boundaries = vec![0usize];
        for f in &part.funcs {
            let name = Self::func_name(f.entry);
            self.line(format!(
                "unsafe extern \"C-unwind\" {{ fn t_{e:x}(st: *mut u8, mem: *mut u8, entry: u32) -> u64; }}\n\
                 pub fn {name}(ctx: &mut Context, entry: u32) -> u32 {{\n\
                 if ctx.depth >= runtime::max_depth() {{ return entry; }}\n\
                 ctx.depth += 1;\n\
                 let r = runtime::tcir_real::enter(ctx, entry, {e:#x}, t_{e:x});\n\
                 ctx.depth -= 1;\n\
                 r\n\
                 }}\n",
                e = f.entry
            ));
            boundaries.push(self.buf.len());
        }
        let funcs_text = std::mem::replace(&mut self.buf, module_buf);
        let parts = self.write_parts(outdir, funcs_text, &boundaries)?;

        // Write LLVM IR files + build.rs.
        let dir = format!("{outdir}/ir");
        std::fs::create_dir_all(&dir)?;
        let target = super::target();
        let mut plan = llvm::Indirect::default();
        plan.addresses = llvm::Addresses::Wrapping;
        plan.wasm = target == Some(super::Target::Wasm);
        if self.coverage.is_some() {
            let (_, _, _, hash) = self.coverage_meta(&part);
            plan.cov_sym = Some(super::coverage::symbol(hash));
        }
        let resolve = |_t: u32| -> Option<String> { None };
        let mut names = HashSet::new();
        for (name, ll) in tcir::modules_for(&ir.regions, &resolve, plan, target) {
            write_if_changed(&format!("{dir}/{name}"), ll.as_bytes())?;
            names.insert(name);
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if (n.ends_with(".ll")
                    || n.ends_with(".ll-x86_64")
                    || n.ends_with(".ll-aarch64")
                    || n.ends_with(".ll-wasm32"))
                    && !names.contains(&n)
                {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        log::info!("{}", tcir::wrote(&names));
        log::info!("{}", ir.summary());
        self.line(format!(
            "runtime::ir_mode_check!(real {});",
            runtime::exit_kind::ABI
        ));
        if target != Some(super::Target::Wasm) {
            self.line(tcir::NOT_FOR_WASM);
        }
        write_if_changed(&format!("{outdir}/build.rs"), tcir::BUILD_RS.as_bytes())?;

        // Emit BLOCKS (empty unless .COM system hooks such as `::dos::exit` are registered) and
        // complete FUNCS (every IR entry PC, including split continuations).
        if extern_blocks.is_empty() {
            self.line("pub const BLOCKS: runtime::CodeMap<ContFn> = runtime::CodeMap::EMPTY;");
        } else {
            let map = crate::tables::code_map(&extern_blocks, "ContFn", self.code_map_range())
                .map_err(|e| anyhow::anyhow!("BLOCKS: {e}"))?;
            self.line(format!(
                "pub const BLOCKS: runtime::CodeMap<ContFn> = {map};\n"
            ));
        }
        let mut func_rows: BTreeMap<u32, String> = BTreeMap::new();
        for r in &ir.regions {
            let name = Self::func_name(r.pc);
            for &(pc, _) in &r.entries {
                func_rows.insert(pc, name.clone());
            }
        }
        for (&addr, &owner) in &part.owner {
            func_rows
                .entry(addr)
                .or_insert_with(|| Self::func_name(owner));
        }
        let rows: Vec<(u32, String)> = func_rows.into_iter().collect();
        self.code_map("FUNCS", "FuncFn", &rows)?;
        if let Some(cov) = self.coverage.take() {
            self.gen_coverage(outdir, &part, cov)?;
        }
        let _ = std::fs::remove_file(format!("{outdir}/cold.funcs"));
        self.real_ir = true;
        Ok(parts)
    }
}
