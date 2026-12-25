//! Coverage builds (TC_COVERAGE=1, function mode only): every translated block sets one byte of
//! a static array in its module crate when it runs, so a test run can say which guest code it
//! reached. A separate test build, never deployed; with the variable unset tc's output is
//! unchanged.
//!
//! TC_COVERAGE=counts: the byte counts the block's runs instead (saturating at 255), so a reader
//! that resets the array between reads gets hit counts to bucket the way AFL does (1, 2, 3, 4-7,
//! 8-15, 16-31, 32-127, 128+): the test bots' reward (tools/bots). Readers that only ask
//! whether a byte is nonzero see the same as with 1. Each block also counts its instructions
//! down from the runtime's budget (runtime::cov_tick), the bots' deterministic preemption.
//!
//! - The byte's index is the block's position among the module's blocks sorted by address (the
//!   keys of `Partition::owner`), so a block emitted several times (shared by functions, retried
//!   generation, a structured function's `_r` copy) always sets the same byte.
//! - `init` registers the array with the runtime (runtime::coverage_register): module name,
//!   base, a hash of the block list, and the array's address and length. Natively winapi
//!   writes it to a file; on the web the page reads it straight out of the shared wasm memory.
//! - `coverage.map` beside the crate (`<out>/coverage.map`, private like the rest of out/) maps
//!   indexes back to guest addresses, for tools/coverage_report.py:
//!
//! ```text
//! # theseus coverage map 1
//! M <module file name> <base> <hash> <blocks> <image size>
//! B <block addr> <owning function> [tag ...]     one per block, in index order
//! S <chunk entry> <function entry>               chunks of split functions
//! ```
//!
//! Block tags: `api=<builtin addr>:<dll::func>` (a call to a system import; the address is
//! 0 without --layout), `icall` (an indirect call), `ijmp` (an indirect jump with no known
//! table), `switch` (an indirect jump through a known table), `thunk` (a lone `jmp rel32`,
//! which dispatch skips: runtime follow_thunks), `gap` (the block's code panics: a codegen
//! gap or an unsupported instruction).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use iced_x86::{FlowControl, Mnemonic, OpKind};

use crate::{Block, BlockType};

/// Coverage mode selected by `TC_COVERAGE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Off,
    Flags,
    Counts,
}

impl Mode {
    pub fn is_on(self) -> bool {
        !matches!(self, Mode::Off)
    }

    pub fn is_counts(self) -> bool {
        matches!(self, Mode::Counts)
    }
}

/// Read `TC_COVERAGE`: unset or `0` -> Off; `counts` -> Counts; anything else -> Flags.
pub fn mode() -> Mode {
    match std::env::var_os("TC_COVERAGE") {
        None => Mode::Off,
        Some(v) if v == "0" => Mode::Off,
        Some(v) if v == "counts" => Mode::Counts,
        Some(_) => Mode::Flags,
    }
}

/// TC_COVERAGE=counts: hit counts rather than a flag.
fn counts() -> bool {
    mode().is_counts()
}

/// Linker symbol name for a module's coverage byte array (unique per module hash).
pub fn symbol(hash: u64) -> String {
    format!("tcir_cov_{hash:016x}")
}

/// A module's coverage plan: block address -> byte index, and the blocks whose code panics.
pub struct Coverage {
    pub index: HashMap<u32, u32>,
    pub gaps: BTreeSet<u32>,
    /// Counts builds: each block's instruction count, its charge to the runtime's budget.
    sizes: HashMap<u32, u32>,
    counts: bool,
}

impl Coverage {
    pub fn new(blocks: impl Iterator<Item = u32>, code: &HashMap<u32, Block>) -> Self {
        Self::with_counts(blocks, code, counts())
    }

    pub fn with_counts(
        blocks: impl Iterator<Item = u32>,
        code: &HashMap<u32, Block>,
        counts: bool,
    ) -> Self {
        let index: HashMap<u32, u32> = blocks.enumerate().map(|(i, a)| (a, i as u32)).collect();
        let sizes = index
            .keys()
            .map(|&a| {
                let n = match code.get(&a).map(|b| &b.ty) {
                    Some(BlockType::Instrs(instrs)) => instrs.len().max(1) as u32,
                    _ => 1,
                };
                (a, n)
            })
            .collect();
        Coverage {
            index,
            gaps: BTreeSet::new(),
            sizes,
            counts,
        }
    }

    pub fn is_counts(&self) -> bool {
        self.counts
    }

    /// Block entry -> `(index, tick)` map for IR lowering (`tick == 0` for `TC_COVERAGE=1`,
    /// block instruction count for `TC_COVERAGE=counts`).
    pub fn ir_map(&self, blocks: &BTreeSet<u32>) -> HashMap<u32, (u32, u32)> {
        blocks
            .iter()
            .map(|&addr| {
                let &i = self
                    .index
                    .get(&addr)
                    .unwrap_or_else(|| panic!("coverage: block {addr:#x} has no index"));
                let tick = if self.counts { self.sizes[&addr] } else { 0 };
                (addr, (i, tick))
            })
            .collect()
    }

    /// Mark each block in `func_blocks` whose instructions include any address in `gap_addrs`.
    pub fn mark_gaps(
        &mut self,
        func_blocks: &BTreeSet<u32>,
        code: &HashMap<u32, Block>,
        gap_addrs: impl IntoIterator<Item = u32>,
    ) {
        let addrs: Vec<u32> = gap_addrs.into_iter().collect();
        if addrs.is_empty() {
            return;
        }
        for &b in func_blocks {
            if let Some(BlockType::Instrs(instrs)) = code.get(&b).map(|blk| &blk.ty)
                && instrs.iter().any(|i| addrs.contains(&i.ip.to_addr()))
            {
                self.gaps.insert(b);
            }
        }
    }

    /// The statement that marks block `addr` as run. Counts builds also charge the block's
    /// instruction count to the runtime's budget (so splitting a block, as a new entry does,
    /// leaves the budget's run the same).
    pub fn mark(&self, addr: u32) -> String {
        let Some(i) = self.index.get(&addr) else {
            panic!("coverage: block {addr:#x} has no index");
        };
        if self.counts {
            format!("cv({i}, {});", self.sizes[&addr])
        } else {
            format!("cv({i});")
        }
    }
}

/// FNV-1a over the module name and its block addresses: identifies the block list a coverage
/// dump was taken against.
pub fn hash(name: &str, blocks: &[u32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let bytes = name
        .bytes()
        .chain(blocks.iter().flat_map(|a| a.to_le_bytes()));
    for b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The array, the per-block store and the registration `init` calls (cov_register).
pub fn statics_for(name: &str, base: u32, hash: u64, n: usize, counts: bool) -> String {
    let (args, store) = if counts {
        (
            "i: usize, n: i64",
            "let p = (&raw mut COV).cast::<u8>().add(i); *p = (*p).saturating_add(1); runtime::cov_tick(n);",
        )
    } else {
        ("i: usize", "*(&raw mut COV).cast::<u8>().add(i) = 1;")
    };
    let sym = symbol(hash);
    let export = if n > 0 {
        format!("#[unsafe(export_name = {sym:?})]\n")
    } else {
        String::new()
    };
    format!(
        "/// tc TC_COVERAGE: one byte per translated block, set or counted when it runs
/// (codegen/coverage.rs).
{export}pub(crate) static mut COV: [u8; {n}] = [0; {n}];
#[allow(dead_code)]
#[inline(always)]
pub(crate) fn cv({args}) {{ unsafe {{ {store} }} }}
fn cov_register() {{ runtime::coverage_register({name:?}, {base:#x}, {hash:#x}, (&raw mut COV).cast::<u8>(), {n}); }}
"
    )
}

fn tags(
    block: &Block,
    jump_targets: &HashMap<u32, Vec<u32>>,
    builtins: &HashMap<String, u32>,
) -> String {
    let BlockType::Instrs(instrs) = &block.ty else {
        return String::new();
    };
    let mut out = String::new();
    for instr in instrs {
        let x = &instr.iced;
        if x.mnemonic() == Mnemonic::Call {
            match &instr.hint {
                Some(hint) => {
                    let addr = builtins.get(hint).copied().unwrap_or(0);
                    let name = hint.strip_suffix("_stdcall").unwrap_or(hint);
                    let _ = write!(out, " api={addr:#x}:{name}");
                }
                None if x.flow_control() == FlowControl::IndirectCall => out.push_str(" icall"),
                None => {}
            }
        }
    }
    let last = &instrs.last().unwrap().iced;
    if last.flow_control() == FlowControl::IndirectBranch {
        if jump_targets.contains_key(&instrs.last().unwrap().ip.to_addr()) {
            out.push_str(" switch");
        } else {
            out.push_str(" ijmp");
        }
    }
    if instrs.len() == 1
        && last.mnemonic() == Mnemonic::Jmp
        && matches!(last.op0_kind(), OpKind::NearBranch32 | OpKind::NearBranch16)
    {
        out.push_str(" thunk");
    }
    out
}

/// Write `<outdir>/coverage.map` (see the module comment).
#[allow(clippy::too_many_arguments)]
pub fn write_map(
    outdir: &str,
    name: &str,
    base: u32,
    size: u32,
    hash: u64,
    owner: &BTreeMap<u32, u32>,
    split: &HashMap<u32, u32>,
    blocks: &HashMap<u32, Block>,
    jump_targets: &HashMap<u32, Vec<u32>>,
    builtins: &HashMap<String, u32>,
    gaps: &BTreeSet<u32>,
) -> anyhow::Result<()> {
    let mut out = String::with_capacity(owner.len() * 32);
    let _ = writeln!(out, "# theseus coverage map 1");
    let _ = writeln!(
        out,
        "M {name} {base:#x} {hash:#x} {} {size:#x}",
        owner.len()
    );
    for (&addr, &func) in owner {
        let mut t = tags(&blocks[&addr], jump_targets, builtins);
        if gaps.contains(&addr) {
            t.push_str(" gap");
        }
        let _ = writeln!(out, "B {addr:#x} {func:#x}{t}");
    }
    let mut chunks: Vec<_> = split.iter().collect();
    chunks.sort();
    for (chunk, func) in chunks {
        let _ = writeln!(out, "S {chunk:#x} {func:#x}");
    }
    std::fs::create_dir_all(outdir)?;
    crate::write_if_changed(&format!("{outdir}/coverage.map"), out.as_bytes())
}
