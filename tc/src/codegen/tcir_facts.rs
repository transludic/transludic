//! The facts of a module's lowered functions (jit `facts.rs`, deusex-web issue 2972) as tc
//! has them: what the analysis is told of the module (`Told`), the flags facts generated code
//! may ask for (`FlagFacts`; nothing asks yet), and the census.
//!
//! TC_IR_FACTS=1: after a module's IR is written, the stack and call facts go to
//! `<outdir>/facts/` as tab-separated tables, beside Rust mode's rule for the same functions
//! (regflow.rs). Nothing reads them back, and with the variable unset none of this runs:
//! generated code doesn't depend on it.
//!
//! - `funcs.tsv`: one row per variant and lowered function (the columns' names are its first
//!   line). Register sets are hex masks in block-parameter order: eax ecx edx ebx esi edi esp
//!   ebp. Flag sets are hex masks of the flags word.
//! - `sites.tsv`: one row per variant and call or jump out of a function, with what the call's
//!   continuation makes of the flags the callee returns with, the Windows function's name when
//!   the callee is one, and the lowered function the target is in (`callee`).
//! - `live.tsv`: one row per variant and lowered function: the registers and argument words
//!   it uses of those it is entered with (`facts::LiveFacts`), and the registers something
//!   after a normal return of it may use (`facts::return_regs`). `live_bits`, `pass_bits`: for
//!   eax, ecx and edx the bits of the entry value it may use, and those a normal return may
//!   leave in the same bits (`facts::Summary::live_bits`, `through`). In `sites.tsv`,
//!   `bits_after`: the bits of eax, ecx and edx the call's continuation may use or show.
//!   `popped`: the bytes the callee takes off beyond its return address, `popped_by`: how that
//!   is known (`facts::pops::Popped`; a guess is for a check at run time, nothing else rests on
//!   it). `ret_pops` in `funcs.tsv`: what the function itself takes off (`facts::pops::Sum`).
//! - `x87.tsv`: one row per lowered function (the rule's variant): why its x87 stack depth at
//!   its returns isn't known (`facts::X87_OWN` .. as a hex mask, 0: known; 80: no return), the
//!   depth it returns with over the one at its entry, the lowest stack slot it touches from its
//!   entry depth (`facts::Summary::x87_low`) and the depth a caller may rest on
//!   (`facts::Summary::x87_ret_depth`; `-`: none).
//! - `xmm.tsv`: one row per lowered function (the rule): the words of the vector registers as
//!   `facts::lanes::Func` has them, and the loads and stores between them and the runtime CPU,
//!   with every word of each register the function names moved and by the facts.
//! - `module.tsv`: one row per variant: what the continuations of calls through pointers read.
//! - `flags.tsv`: `FlagFacts` per lowered function (the rule: variant `strict+ptr`).
//! - `chunks.tsv`: one row per variant and block of a chunk of a split function: what the
//!   chunk does with the flags word it is entered with there (`facts::BlockFacts::flags`,
//!   `flags_sibling`); `chunk_exits.tsv`: the sibling chunks' blocks each chunk leaves for.
//!
//! TC_IR_FACTS_SHOW=<hex entry> also prints that function's IR to stderr.
//! - `partfuncs.tsv`: every function of the partition: lowered ("ir"), or why not.
//! - `rustcalls.tsv`: the calls, and the jumps to other functions, in the functions that
//!   weren't lowered (a call through a pointer has no target).
//!
//! Windows functions are annotated, not analysed (`windows`): one reads no incoming flag but
//! the direction flag and returns none, except those that capture or restore a context (the
//! ones `regmask::builtin_writes` takes to change every register, and the setjmp family).
//! The flags a function must leave at its returns (`facts::return_flags`) are given twice:
//! `ret_flags` with the code that wasn't lowered taken to read whatever it gets back,
//! `ret_flags_ir` with it taken to read nothing (as Rust mode's code does: it drops the flags
//! at every call).
//! - `regflow.tsv`: regflow's cleanup and changed registers per function, as shipped (an
//!   unknown callee's cleanup guessed) and without the guess.

use super::func::{self, CallTarget, Partition};
use super::pops;
use super::regflow;
use super::regmask;
use super::tcir::Ir;
use super::x87cw;
use crate::Block;
use facts::pops::Sum;
use facts::{Callers, Cleanup, Facts, Mode, Options, SiteKind, Why};
use iced_x86::FlowControl;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(super) use crate::facts;
use std::fmt::Write;

pub(super) fn on() -> bool {
    std::env::var_os("TC_IR_FACTS").is_some()
}

/// The variants: a name, the options, and how callees reached through pointers are taken.
/// Strict and private frame; with a divide error's path taken as a side exit; with a jump
/// table's arm for an address not in it taken as an indirect jump; with every callee taken to
/// keep ebx, esi, edi and ebp (the function's own body); with a divide error's context not
/// counted as a view of the flags; with a jump through a pointer at the entry esp taken to
/// read every flag, not as the tail call to a callee reached through a pointer that the rule
/// takes it for; with flags handed through a pointer (`-flags`).
const VARIANTS: [(&str, Options, Pointers); 12] = {
    const fn opt(mode: Mode, div_side: bool, table_side: bool, callee_keeps: bool) -> Options {
        Options {
            mode,
            div_side,
            table_side,
            callee_keeps,
            pointer: facts::POINTER_UNKNOWN,
            pointer_flags: false,
            fault_flags: true,
            pointer_tails: false,
            pointer_regs: facts::POINTER_REGS_UNKNOWN,
            pointer_pass: facts::POINTER_PASS_UNKNOWN,
            pops: true,
        }
    }
    const fn quiet(mode: Mode) -> Options {
        Options {
            fault_flags: false,
            ..opt(mode, false, true, false)
        }
    }
    const P: Mode = Mode::Private;
    const S: Mode = Mode::Strict;
    use Pointers::{Closed, Unknown};
    [
        ("strict", opt(S, false, true, false), Unknown),
        ("private", opt(P, false, true, false), Unknown),
        ("strict+div", opt(S, true, true, false), Unknown),
        ("private+div", opt(P, true, true, false), Unknown),
        ("private-table", opt(P, false, false, false), Unknown),
        ("strict+own", opt(S, false, true, true), Unknown),
        ("private+own", opt(P, false, true, true), Unknown),
        RULE,
        ("private+ptr", Options { mode: P, ..RULE.1 }, Closed),
        (
            "private+ptr-fault",
            Options {
                pointer_tails: true,
                ..quiet(P)
            },
            Closed,
        ),
        (
            "strict+ptr-tail",
            Options {
                pointer_tails: false,
                ..RULE.1
            },
            Closed,
        ),
        (
            "strict+ptr-flags",
            Options {
                pointer_flags: true,
                ..RULE.1
            },
            Closed,
        ),
    ]
};

/// The variant whose flags facts are the rule (`FlagFacts`).
pub(super) const RULE: (&str, Options, Pointers) = (
    "strict+ptr",
    Options {
        mode: Mode::Strict,
        div_side: false,
        table_side: true,
        callee_keeps: false,
        pointer: facts::POINTER_UNKNOWN,
        pointer_flags: false,
        fault_flags: true,
        pointer_tails: true,
        pointer_regs: facts::POINTER_REGS_UNKNOWN,
        pointer_pass: facts::POINTER_PASS_UNKNOWN,
        pops: true,
    },
    Pointers::Closed,
);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pointers {
    /// A callee reached through a pointer may read every flag it gets.
    Unknown,
    /// It is a function whose address is somewhere, with its facts, or it reads the direction
    /// flag only (`facts::analyze_closed`): a Windows function, a function that wasn't
    /// lowered, anything else.
    Closed,
}

/// regflow's register bits (eax ecx edx ebx esp ebp esi edi) in block-parameter order.
fn param_order(m: u8) -> u8 {
    (m & 0xf) | (m >> 6 & 1) << 4 | (m >> 7 & 1) << 5 | (m >> 5 & 1) << 7
}

/// The functions whose address is somewhere in the image as a 4-byte value (a table, an
/// immediate): they may be called or jumped to indirectly. Chance matches count too.
fn in_image(image: &[u8], entries: &HashSet<u32>) -> HashSet<u32> {
    let (lo, hi) = (
        entries.iter().min().copied().unwrap_or(1),
        entries.iter().max().copied().unwrap_or(0),
    );
    let words = crate::gather::words_in(image, lo..hi.saturating_add(1));
    words
        .map(|(_, v)| v)
        .filter(|v| entries.contains(v))
        .collect()
}

/// Lowered functions targeted by a direct relative call or jump (`E8`/`E9`/`0F 8x`/`EB`/`7x`)
/// from bytes outside any lowered instruction in a virtual-address-indexed `image`.
///
/// Static discovery can miss functions reached dynamically (such as `atexit` handlers) that run
/// in the interpreter and still make direct relative calls into lowered functions; recording
/// their targets in `unseen_direct` keeps return-register, flag, frame, and vector-lane
/// summaries sound.
fn in_image_rel(
    image: &[u8],
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    lowered: &HashSet<u32>,
    having: &HashMap<u32, Vec<u32>>,
) -> Vec<u32> {
    let mut intervals: Vec<(usize, usize)> = Vec::new();
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    for f in part.funcs.iter().filter(|f| lowered.contains(&f.entry)) {
        lo = lo.min(f.entry);
        hi = hi.max(f.entry);
        for &b in &f.blocks {
            lo = lo.min(b);
            hi = hi.max(b);
            for i in blocks.get(&b).and_then(func::instrs).unwrap_or(&[]) {
                let s = i.ip.to_addr() as usize;
                let e = s.saturating_add(i.iced.len());
                intervals.push((s, e));
            }
        }
    }
    // Synthetic tests pass a flat slice of 4-byte addresses shorter than any code address.
    if lo > hi || image.len() <= lo as usize {
        return Vec::new();
    }
    intervals.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
    for (s, e) in intervals {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    let mut out = BTreeSet::new();
    let mut ip = image.iter().position(|&b| b != 0).unwrap_or(image.len());
    let mut ci = merged.partition_point(|&(_, e)| e <= ip);
    while ip < image.len() {
        if ci < merged.len() && ip >= merged[ci].0 {
            ip = merged[ci].1;
            ci += 1;
            continue;
        }
        let target = match image[ip] {
            0xe8 | 0xe9 if ip + 5 <= image.len() => {
                let rel = i32::from_le_bytes([
                    image[ip + 1],
                    image[ip + 2],
                    image[ip + 3],
                    image[ip + 4],
                ]);
                Some((ip as u32).wrapping_add(5).wrapping_add(rel as u32))
            }
            0x0f if ip + 6 <= image.len() && (0x80..=0x8f).contains(&image[ip + 1]) => {
                let rel = i32::from_le_bytes([
                    image[ip + 2],
                    image[ip + 3],
                    image[ip + 4],
                    image[ip + 5],
                ]);
                Some((ip as u32).wrapping_add(6).wrapping_add(rel as u32))
            }
            0xeb | 0x70..=0x7f if ip + 2 <= image.len() => {
                let rel = image[ip + 1] as i8 as i32;
                Some((ip as u32).wrapping_add(2).wrapping_add(rel as u32))
            }
            _ => None,
        };
        if let Some(t) = target
            && lo <= t
            && t <= hi
        {
            if lowered.contains(&t) {
                out.insert(t);
            }
            if let Some(owners) = having.get(&t) {
                for &o in owners {
                    if lowered.contains(&o) {
                        out.insert(o);
                    }
                }
            }
        }
        ip += 1;
    }
    out.into_iter().collect()
}

/// The incoming flags a Windows function is said to read: the direction flag, and all of them
/// for one that captures or restores a context. With them, what is said of the x87
/// stack for the functions Rust mode takes to keep the control word
/// (`x87cw::builtin_keeps`: they run no guest code).
fn said(name: &str) -> u32 {
    if regmask::builtin_writes(name) == regmask::ALL || func::returns_twice(name) {
        facts::FLAGS_IN
    } else if x87cw::builtin_keeps(name) {
        facts::DF | x87_result(func::builtin_base_name(name))
    } else {
        facts::DF
    }
}

/// What one of `x87cw::builtin_keeps`'s functions does to the x87 stack, by the calling
/// conventions (as func.rs `builtin_fpu_effect` for the ones that has): the C math functions
/// take their arguments on the machine stack and return a double in st(0); the compiler's
/// `_CI` helpers take their operands on the x87 stack and leave the result there (one less
/// for the two-operand ones); `_ftol` takes its operand off it; the others have no
/// floating-point argument or result.
fn x87_result(base: &str) -> u32 {
    match base {
        "sqrt" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "exp" | "log"
        | "log10" | "pow" | "fabs" | "floor" | "ceil" | "fmod" | "modf" | "frexp" | "ldexp"
        | "sinh" | "cosh" | "tanh" | "_hypot" => facts::OUT_ST_PUSH,
        "_CIatan2" | "_CIpow" | "_CIfmod" => facts::OUT_ST_POP | facts::OUT_ST_TAKES_2,
        "_ftol" | "_ftol2" | "_ftol2_sse" => facts::OUT_ST_POP | facts::OUT_ST_TAKES_1,
        n if n.starts_with("_CI") => facts::OUT_ST_SAME | facts::OUT_ST_TAKES_1,
        _ => facts::OUT_ST_SAME,
    }
}

/// The addresses of the `int3` instructions (the compilers put one after a call that doesn't
/// return).
fn breakpoints(part: &Partition, blocks: &HashMap<u32, Block>) -> HashSet<u32> {
    part.funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .filter_map(|b| blocks.get(b).and_then(func::instrs))
        .flatten()
        .filter(|i| i.iced.mnemonic() == iced_x86::Mnemonic::Int3)
        .map(|i| i.ip.to_addr())
        .collect()
}

/// The calls and jumps that end in a Windows function, by the instruction's address: through
/// the import table (the instruction's hint) or a `jmp` thunk.
fn windows<'b>(part: &Partition, blocks: &'b HashMap<u32, Block>) -> HashMap<u32, &'b str> {
    let mut out = HashMap::new();
    for i in part
        .funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .filter_map(|b| blocks.get(b).and_then(func::instrs))
        .flatten()
    {
        if !matches!(
            i.iced.flow_control(),
            FlowControl::Call
                | FlowControl::IndirectCall
                | FlowControl::UnconditionalBranch
                | FlowControl::IndirectBranch
        ) {
            continue;
        }
        let name = match &i.hint {
            Some(h) => Some(h.as_str()),
            None => match func::near_target(&i.iced).map(|t| func::resolve_call(blocks, t)) {
                Some(CallTarget::Builtin(h)) => Some(h),
                _ => None,
            },
        };
        if let Some(name) = name {
            out.insert(i.ip.to_addr(), name);
        }
    }
    out
}

/// A reason's name, and the callee or target it names.
fn why_cols(why: Option<Why>) -> (String, String) {
    match why {
        None => ("-".into(), "-".into()),
        Some(w) => (
            w.name().into(),
            w.target().map_or("-".into(), |t| format!("{t:x}")),
        ),
    }
}

/// The reason at the end of the chain of callees, and the function it is in.
fn root_cols(facts: &Facts, pc: u32, why: Option<Why>) -> (String, String) {
    match why {
        None => ("-".into(), "-".into()),
        Some(w) => {
            let (at, root) = facts.root_at(pc, w);
            (root.name().into(), format!("{at:x}"))
        }
    }
}

/// Where a call or jump through a pointer may enter, for what it hands over and gets back: every
/// block of every function. The image doesn't show every address (one computed at run time, a case
/// of a table that another switch reads on into), and code that tc has no block for calls whatever
/// it likes, run by the interpreter (MinGW's landing pads). So each block finds every register its
/// callers had, and each function gives every register and vector word back: the block may be slow,
/// never wrong (deusex-web issue 3445). Accepted limit: arithmetic flags after a call from code
/// without a block, as no compiler keeps a comparison over a call.
fn anywhere(_: u32) -> bool {
    true
}

/// What the analysis is told of a module besides its regions.
pub(super) struct Told<'b> {
    /// Functions whose address is somewhere in the image's bytes, blocks in the middle of one
    /// whose address the program takes (deusex-web issue 3445), and the exported functions.
    taken: HashSet<u32>,
    exported: HashSet<u32>,
    /// The calls and jumps that end in a Windows function.
    pub(super) windows: HashMap<u32, &'b str>,
    /// Per import table slot: what the function in it takes off the stack (pops.rs).
    slots: &'b HashMap<u32, u32>,
    breakpoints: HashSet<u32>,
    lowered: HashSet<u32>,
    /// The code that wasn't lowered: where it calls and jumps to, and whether it calls
    /// through pointers. Code of other images calls the exported functions.
    unseen_direct: BTreeSet<u32>,
    unseen_indirect: bool,
    /// Direct callees/tail-jump targets of hooked functions (their replacements may call them
    /// via `lift_call` and observe returned flags, registers, or lanes; H227).
    pub(super) hooked_callees: BTreeSet<u32>,
    /// The table of those calls (`rustcalls.tsv`).
    rustcalls: String,
    /// Functions with a block that another function has too.
    sharing: usize,
    /// Chunk -> the function it was split from.
    split: &'b HashMap<u32, u32>,
}

impl<'b> Told<'b> {
    pub(super) fn new(
        ir: &Ir,
        part: &'b Partition,
        blocks: &'b HashMap<u32, Block>,
        image: &[u8],
        exports: &[u32],
        slots: &'b HashMap<u32, u32>,
    ) -> Self {
        let entries: HashSet<u32> = part.funcs.iter().map(|f| f.entry).collect();
        let windows = windows(part, blocks);
        let lowered: HashSet<u32> = ir.regions.iter().map(|r| r.pc).collect();
        let hooked: HashSet<u32> = ir
            .regions
            .iter()
            .filter(|r| r.hooked)
            .map(|r| r.pc)
            .collect();
        // H227: a hooked function's replacement may call its own translated body (`run_translated`)
        // and read any register, flag, or vector lane afterwards, and may call any of the hooked
        // function's callees directly (`lift_call`).
        let mut unseen_direct: BTreeSet<u32> = exports
            .iter()
            .copied()
            .chain(hooked.iter().copied())
            .collect();
        let mut hooked_callees: BTreeSet<u32> = BTreeSet::new();
        let mut unseen_indirect = false;
        let mut rustcalls = String::from("caller\tat\tkind\ttarget\twindows\n");
        for f in part
            .funcs
            .iter()
            .filter(|f| !lowered.contains(&f.entry) || hooked.contains(&f.entry))
        {
            let is_hooked = hooked.contains(&f.entry);
            for b in &f.blocks {
                for i in blocks.get(b).and_then(func::instrs).unwrap_or(&[]) {
                    let at = i.ip.to_addr();
                    let name = windows.get(&at).copied();
                    let flow = i.iced.flow_control();
                    let (kind, target) = match (flow, func::near_target(&i.iced)) {
                        (FlowControl::Call, Some(t)) => ("call", Some(t)),
                        (FlowControl::IndirectCall, _) => ("call", None),
                        (_, Some(t)) if entries.contains(&t) && t != f.entry => ("jump", Some(t)),
                        _ => continue,
                    };
                    if name.is_none() {
                        unseen_indirect |= target.is_none();
                        unseen_direct.extend(target);
                        if is_hooked {
                            hooked_callees.extend(target);
                        }
                    }
                    let _ = writeln!(
                        rustcalls,
                        "{:x}\t{at:x}\t{kind}\t{}\t{}",
                        f.entry,
                        target.map_or("-".into(), |t| format!("{t:x}")),
                        name.unwrap_or("-")
                    );
                }
            }
        }
        // A block two functions have: dispatch enters one of them there for an activation of
        // either. A lowered function may so return for one that wasn't lowered, to callers
        // nothing is known of (the lowered ones among themselves: `facts::Facts::shared`).
        let mut having: HashMap<u32, Vec<u32>> = HashMap::new();
        for f in &part.funcs {
            for &b in &f.blocks {
                having.entry(b).or_default().push(f.entry);
            }
        }
        let mut sharing = BTreeSet::new();
        for fs in having.values().filter(|fs| fs.len() > 1) {
            sharing.extend(fs.iter().copied());
            if fs
                .iter()
                .any(|f| !lowered.contains(f) || hooked.contains(f))
            {
                unseen_direct.extend(fs.iter().copied());
            }
        }
        unseen_direct.extend(in_image_rel(image, part, blocks, &lowered, &having));
        let inner = ir.taken.iter().filter(|b| !entries.contains(b)).copied();
        Told {
            sharing: sharing.len(),
            split: &part.split,
            taken: in_image(image, &entries).into_iter().chain(inner).collect(),
            exported: exports.iter().copied().collect(),
            windows,
            slots,
            breakpoints: breakpoints(part, blocks),
            lowered,
            unseen_direct,
            unseen_indirect,
            hooked_callees,
            rustcalls,
        }
    }

    /// A call or jump through a pointer can take this function's or block's address from
    /// somewhere: who is warned of and refused goes by this. What code hands over and gets back
    /// goes by `anywhere`.
    pub(super) fn open(&self, pc: u32) -> bool {
        self.taken.contains(&pc) || self.exported.contains(&pc)
    }

    /// `facts::Outside`: a Windows function at the end of the call or jump at `at`, or the
    /// breakpoint there, whose context is no reader of flags; and for the cleanup the function in
    /// the import table's slot at `at`.
    fn said_at(&self, at: u32) -> Option<u32> {
        match self.windows.get(&at) {
            Some(n) => Some(said(n) | pops::builtin(n)),
            None if self.breakpoints.contains(&at) => Some(0),
            None => self.slots.get(&at).copied(),
        }
    }

    /// The facts, what a callee through a pointer does with the flags, and the rounds.
    pub(super) fn analyze(
        &self,
        ir: &Ir,
        opt: Options,
        pointers: Pointers,
    ) -> (Facts, [u32; 3], u32) {
        let regions: Vec<&crate::ir::Region> = ir.regions.iter().collect();
        let said_at = |at: u32| self.said_at(at);
        match pointers {
            Pointers::Unknown => (facts::analyze(&regions, opt, &said_at), opt.pointer, 1),
            Pointers::Closed => facts::analyze_closed(
                &regions,
                opt,
                &said_at,
                &anywhere,
                [0; 3],
                facts::POINTER_REGS_ANYWHERE,
            ),
        }
    }

    /// The words of each function's frame that no pointer reaches (`facts::frame`). `opt`: the
    /// options `facts` were found with. `setjmp`: lowered functions proved to store their own
    /// return address through a pointer (linked-in `setjmp` and wrappers around it).
    pub(super) fn frames(
        &self,
        facts: &Facts,
        opt: Options,
        setjmp: &BTreeSet<u32>,
    ) -> BTreeMap<u32, facts::frame::Frame> {
        // A second return from setjmp finds the frame as the longjmp's callers left it, and a
        // function that links an EH frame through an external prologue helper owns catch
        // continuations on its stack.
        let skip = |pc: u32| {
            facts.funcs[&pc].sites.iter().any(|s| {
                self.windows.get(&s.at).is_some_and(|n| {
                    super::func::returns_twice(n) || super::func::links_eh_frame(n)
                }) || s.any_target().is_some_and(|t| setjmp.contains(&t))
            })
        };
        let around = facts::frame::Around {
            open: &anywhere,
            unseen: &|pc| {
                self.unseen_direct.contains(&pc) && !self.exported.contains(&pc)
                    || self.unseen_indirect
            },
            skip: &skip,
        };
        facts.frames(opt, &around)
    }

    /// Populate register liveness masks (`call_regs`, `cont_regs`) on `bodies` from the strict
    /// whole-module `facts`. Every function gives back every register (`anywhere`), ecx too: GCC
    /// reads one after a call when it knows that the callee leaves it alone. So `ret_regs` stays
    /// empty.
    pub(super) fn fill_body_regs(&self, facts: &Facts, bodies: &mut crate::llvm::BodyFacts) {
        let callers = Callers {
            open: &anywhere,
            direct: &self.unseen_direct,
            indirect: 0,
            whole: &|pc| self.split.get(&pc).copied(),
        };
        bodies.fill_regs(facts, &callers, facts::ALL);
    }

    /// For the census: the registers something after a normal return of each function may use, and
    /// those the continuations of calls through pointers use, with the code that wasn't seen taken
    /// to use every register it gets back (`seen_only` off; so it is translated) or none, but for
    /// eax and edx, the result that a Windows function gets from a callback.
    fn return_regs(&self, facts: &Facts, seen_only: bool) -> (BTreeMap<u32, u8>, u8) {
        let nothing = BTreeSet::new();
        let (direct, pointer) = match seen_only {
            true => (&nothing, 0b101),
            false => (&self.unseen_direct, facts::ALL),
        };
        let callers = Callers {
            open: &anywhere,
            direct,
            indirect: 0,
            whole: &|pc| self.split.get(&pc).copied(),
        };
        facts::return_regs(facts, &callers, pointer)
    }

    /// The words of the vector registers each function takes, keeps and returns, and what has to
    /// move at its entry, calls and returns (`facts`: by the rule).
    pub(super) fn lanes(&self, ir: &Ir, facts: &Facts) -> BTreeMap<u32, facts::lanes::Func> {
        let regions: Vec<&crate::ir::Region> = ir.regions.iter().collect();
        let callers = Callers {
            open: &anywhere,
            direct: &self.unseen_direct,
            indirect: 0,
            whole: &|pc| self.split.get(&pc).copied(),
        };
        facts::lanes::analyze(&regions, facts, &callers)
    }

    /// The flags each function's returns must leave, with the code that wasn't seen taken to
    /// read whatever it gets back (`seen_only` off) or to read nothing.
    fn return_flags(&self, facts: &Facts, seen_only: bool) -> facts::ReturnFlags {
        let nothing = BTreeSet::new();
        facts::return_flags(
            facts,
            &Callers {
                open: &anywhere,
                direct: if seen_only {
                    &nothing
                } else {
                    &self.unseen_direct
                },
                indirect: match self.unseen_indirect && !seen_only {
                    true => facts::FLAGS_IN,
                    false => 0,
                },
                whole: &|pc| self.split.get(&pc).copied(),
            },
        )
    }
}

/// The flags facts of a module's lowered functions that generated code may rely on (PLAN.md
/// C3), by the rules settled in ticket 2972:
/// - strict frame (nothing read from guest memory is trusted);
/// - a callee reached through a pointer is any function or block of one (`anywhere`), with its
///   own facts, or any other (a Windows function, a function that wasn't
///   lowered, another image's, code found at run time); no arithmetic flags go to one or come
///   back from it (`dump` logs the functions that would miss one: `facts::Facts::flags_unfed`);
/// - a jump through a pointer where esp is shown to be the entry esp is a tail call to such a
///   callee (a virtual thunk's `jmp [eax+0x30]`); any other jump through a pointer reads
///   everything (`longjmp`'s);
/// - a Windows function reads and returns what `said` says;
/// - a breakpoint's context (`int3`) is no reader of flags; a divide error's is, and so is
///   every other trap's, gap's and guard's;
/// - code that wasn't lowered reads whatever its callees return with, and so does code of
///   other images after a call to an exported function;
/// - each return and jump out of a chunk of a split function reads everything;
/// - a function that has a block another function has too, and can return from it, leaves
///   what the other's callers read as well (dispatch may run one's code for the other's
///   activation); with the other not lowered it leaves everything, wherever the block leads;
/// - a function with a `ret` that is known to pop another word than its return address
///   leaves everything.
///
/// The facts are about a function's own returns, and they take a `ret` reached with esp
/// unknown for the activation's own. Where `returns_placed` is false the emitter must be safe
/// without that: compare esp with the entry esp before the `ret`, or keep the flags.
///
/// DOS programs are outside these rules: don't ask for them.
pub(super) struct FlagFacts {
    /// Per lowered function: the flags something after a normal return of it may read,
    /// whether it kills the incoming arithmetic flags, and whether its returns are placed.
    funcs: BTreeMap<u32, (u32, bool, bool)>,
}

impl FlagFacts {
    /// For the emitter: nothing calls it yet (the census goes through `of`).
    #[allow(dead_code)]
    pub(super) fn new(
        ir: &Ir,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        image: &[u8],
        exports: &[u32],
        slots: &HashMap<u32, u32>,
    ) -> Self {
        let told = Told::new(ir, part, blocks, image, exports, slots);
        let facts = told.analyze(ir, RULE.1, RULE.2).0;
        Self::of(&told, &facts)
    }

    fn of(told: &Told, facts: &Facts) -> Self {
        let need = told.return_flags(facts, false).need;
        FlagFacts {
            funcs: facts
                .funcs
                .iter()
                .map(|(&pc, f)| (pc, (need[&pc].0, f.sum.kills_flags(), f.returns_placed())))
                .collect(),
        }
    }

    /// The bits of the flags word (of `facts::FLAGS_IN`) that something may read after a
    /// normal return of the function at `pc`: a caller's continuation, or what follows a
    /// return of the caller it hands them to. Every bit for a function without facts.
    pub(super) fn after_return(&self, pc: u32) -> u32 {
        self.funcs.get(&pc).map_or(facts::FLAGS_IN, |f| f.0)
    }

    /// Does any caller of the function at `pc` need the arithmetic flags it returns with?
    /// When not, a `ret` of it that returns to the caller of its activation needn't build
    /// them. The direction flag is apart (`after_return`).
    ///
    /// Whether a `ret` returns there is shown only for the functions `returns_placed` names.
    /// For the others the analysis takes it so, as tc does everywhere: generated code that
    /// wants more has to check at the `ret` (esp against the entry esp) and build the flags
    /// when the check fails.
    pub(super) fn needed_at_return(&self, pc: u32) -> bool {
        self.after_return(pc) & facts::ARITH != 0
    }

    /// Every `ret` of the function at `pc` pops the word at its entry esp
    /// (`facts::FuncFacts::returns_placed`).
    pub(super) fn returns_placed(&self, pc: u32) -> bool {
        self.funcs.get(&pc).is_some_and(|f| f.2)
    }

    /// The function at `pc` overwrites every arithmetic flag it is entered with before it
    /// reads one, leaves by a way out that shows one, or returns with one: a call to it needn't
    /// pass them. False for a function without facts.
    pub(super) fn kills_incoming(&self, pc: u32) -> bool {
        self.funcs.get(&pc).is_some_and(|f| f.1)
    }
}

/// `xmm.tsv`.
fn dump_lanes(dir: &str, told: &Told, ir: &Ir, facts: &Facts) -> std::io::Result<()> {
    use facts::lanes::{Kind, MM, XMM};
    let all = told.lanes(ir, facts);
    let mut out = String::from(
        "pc\treads\tmay\tmust\tneed\town\tenter\tcalls\tloads_whole\tstores_whole\t\
         loads\tstores\tmm_loads\tmm_stores\n",
    );
    for (pc, f) in &all {
        let calls = f.sites.iter().filter(|s| s.kind == Kind::Call).count();
        // Every word of each register the function names: at its entry and after each call, and
        // before each call, jump out and return.
        let whole = 4 * (0..8).filter(|r| f.own >> (4 * r) & 15 != 0).count();
        let (mut loads, mut stores) = ([0; 2], [0; 2]);
        for (k, m) in [XMM, MM].into_iter().enumerate() {
            loads[k] = (f.enter & m).count_ones();
            for s in &f.sites {
                loads[k] += (s.load & f.own & m).count_ones();
                stores[k] += (s.store & m).count_ones();
            }
        }
        let _ = writeln!(
            out,
            "{pc:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{calls}\t{}\t{}\t{}\t{}\t{}\t{}",
            f.reads,
            f.may,
            f.must,
            f.need,
            f.own,
            f.enter,
            whole * (1 + calls),
            whole * f.sites.len(),
            loads[0],
            stores[0],
            loads[1],
            stores[1],
        );
    }
    std::fs::write(format!("{dir}/xmm.tsv"), out)
}

pub(super) fn dump(
    outdir: &str,
    ir: &Ir,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    image: &[u8],
    exports: &[u32],
    slots: &HashMap<u32, u32>,
) -> std::io::Result<()> {
    let dir = format!("{outdir}/facts");
    std::fs::create_dir_all(&dir)?;
    let told = Told::new(ir, part, blocks, image, exports, slots);
    let (taken, exported, windows, lowered) =
        (&told.taken, &told.exported, &told.windows, &told.lowered);
    let instrs: HashMap<u32, usize> = ir.lowered.iter().map(|&(pc, _, n)| (pc, n)).collect();
    let whole = |pc: u32| part.split.get(&pc).copied().unwrap_or(pc);

    let mut funcs = String::from(
        "variant\tpc\tfunc\tsplit\tinstrs\tin_image\tcleanup\tkept\tguarded\tmay_write\treads\t\
         contract\twhy\twhy_target\troot\troot_at\tblocks\treached\tesp_known\tebp_known\t\
         cont_blocks\tunreached\tcalls_direct\tcalls_indirect\trets\ttails\tside_trap\tside_gap\t\
         side_guard\tside_table\tside_other\tdiv_errors\tloads\tloads_frame\tloads_args\t\
         loads_stack\tstores\tstores_frame\tstores_args\tstores_stack\tret_loads\t\
         ret_loads_frame\tescapes\tescape\tflags_read\tflags_side\tflags_pass\tkills_flags\t\
         flags_why\tflags_why_target\tflags_root\tflags_root_at\tflags_check\texported\t\
         ret_flags\tret_why\tret_at\tret_flags_ir\tret_why_ir\tret_at_ir\trets_own\t\
         rets_elsewhere\treturns_placed\tret_slot_stores\tret_pops\n",
    );
    let mut sites = String::from(
        "variant\tcaller\tat\tkind\ttarget\treached\tesp_known\tflags_dead\tflags_carry_only\t\
         cont\tafter_read\tafter_side\tafter_pass\twindows\tcallee\tregs_used\tregs_side\t\
         regs_same\tesp\treread\tpushed\tbits_after\tpopped\tpopped_by\n",
    );
    let mut live = String::from(
        "variant\tpc\tlive\tused\texposed\tside\tmust_write\tsurvive\targs\targs_used\t\
         args_indexed\tescaped\tescaped_at\tescaped_wild\tfs_stores\tframe_unset\tret_wild\tneed_regs\t\
         need_regs_ir\tpointer_live\tpointer_side\tpointer_through\tpointer_after\t\
         pointer_after_ir\tlive_bits\tpass_bits\tpartial_stores\n",
    );
    let mut module = String::from(
        "variant\tindirect\tindirect_at\tindirect_ir\tindirect_ir_at\trust_indirect\t\
         rust_direct\texports\tpointer_read\tpointer_side\tpointer_pass\trounds\topen\t\
         open_not_lowered\tsharing\n",
    );
    // Functions a pointer may reach that have no facts.
    let open_funcs = part.funcs.iter().filter(|f| told.open(f.entry)).count();
    let open_unknown = part
        .funcs
        .iter()
        .filter(|f| told.open(f.entry) && !lowered.contains(&f.entry))
        .count();
    let mut chunks = String::from("variant\tfunc\tchunk\tblock\tread\tside\tpass\tsibling\n");
    let mut chunk_exits = String::from("func\tchunk\tto\tto_chunk\n");
    let mut rule =
        String::from("pc\tafter_return\tneeded_at_return\tkills_incoming\treturns_placed\n");
    let show: Option<u32> = std::env::var("TC_IR_FACTS_SHOW")
        .ok()
        .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
    for r in ir.regions.iter().filter(|r| Some(r.pc) == show) {
        eprintln!("{r:#x?}");
    }
    let hex = |a: Option<u32>| a.map_or("-".to_string(), |a| format!("{a:x}"));
    // eax, ecx, edx.
    let bits3 = |b: &[u32; 8]| format!("{:x},{:x},{:x}", b[0], b[1], b[2]);
    let mut x87 = String::from("pc\tst\tnet\tlow\tret_depth\n");
    for (name, opt, pointers) in VARIANTS {
        let (facts, pointer, rounds) = told.analyze(ir, opt, pointers);
        if name == RULE.0 {
            for (&pc, f) in &facts.funcs {
                let s = &f.sum;
                let _ = writeln!(
                    x87,
                    "{pc:x}\t{:x}\t{}\t{}\t{}",
                    s.x87_st,
                    s.x87_net,
                    s.x87_low,
                    s.x87_ret_depth().map_or("-".to_string(), |d| d.to_string())
                );
            }
        }
        // With the code that wasn't seen taken to read whatever it gets back, and taken to
        // read nothing.
        let all = told.return_flags(&facts, false);
        let ours = told.return_flags(&facts, true);
        let (regs_all, ptr_all) = told.return_regs(&facts, false);
        let (regs_ours, ptr_ours) = told.return_regs(&facts, true);
        // What the callees reached through pointers were taken to do with the registers.
        let pointer_regs = match pointers {
            Pointers::Unknown => facts::POINTER_REGS_UNKNOWN,
            Pointers::Closed => (facts.funcs.values())
                .flat_map(|f| f.entered(&anywhere))
                .fold(facts::POINTER_REGS_ANYWHERE, |m, e| {
                    std::array::from_fn(|k| m[k] | e.regs[k])
                }),
        };
        if name == RULE.0 {
            for (pc, bits) in facts.flags_unfed(&ours, &|pc| told.open(pc)) {
                log::warn!(
                    "{pc:x} reads flags it is entered with ({bits:x}) and is only reached \
                     through a pointer, which hands it none"
                );
            }
            dump_lanes(&dir, &told, ir, &facts)?;
            let ff = FlagFacts::of(&told, &facts);
            for &pc in ff.funcs.keys() {
                let _ = writeln!(
                    rule,
                    "{pc:x}\t{:x}\t{}\t{}\t{}",
                    ff.after_return(pc),
                    ff.needed_at_return(pc) as u8,
                    ff.kills_incoming(pc) as u8,
                    ff.returns_placed(pc) as u8
                );
            }
            for r in ir.regions.iter().filter(|r| r.split) {
                for &to in facts.funcs.get(&r.pc).iter().flat_map(|f| &f.siblings) {
                    let _ = writeln!(
                        chunk_exits,
                        "{:x}\t{:x}\t{to:x}\t{}",
                        whole(r.pc),
                        r.pc,
                        hex(part.owner.get(&to).copied())
                    );
                }
            }
        }
        for r in ir.regions.iter().filter(|r| r.split) {
            let Some(f) = facts.funcs.get(&r.pc) else {
                continue;
            };
            for (b, bf) in r.blocks.iter().zip(&f.blocks) {
                let _ = writeln!(
                    chunks,
                    "{name}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}",
                    whole(r.pc),
                    r.pc,
                    b.pc,
                    bf.flags[0],
                    bf.flags[1],
                    bf.flags[2],
                    bf.flags_sibling
                );
            }
        }
        let _ = writeln!(
            module,
            "{name}\t{:x}\t{}\t{:x}\t{}\t{}\t{}\t{}\t{:x}\t{:x}\t{:x}\t{rounds}\t{open_funcs}\t\
             {open_unknown}\t{}",
            all.indirect,
            hex(all.indirect_at),
            ours.indirect,
            hex(ours.indirect_at),
            told.unseen_indirect as u8,
            told.unseen_direct.len(),
            exported.len(),
            pointer[0],
            pointer[1],
            pointer[2],
            told.sharing
        );
        for (&pc, f) in &facts.funcs {
            let s = &f.sum;
            let c = &f.counts;
            let cleanup = match s.cleanup {
                Cleanup::Known(n) => n.to_string(),
                Cleanup::NoReturn => "noreturn".into(),
                Cleanup::Unknown(_) => "?".into(),
            };
            // Why there is no contract: the cleanup's reason, else the first of ebx, esi, edi,
            // ebp that isn't kept.
            let why = f.lost().or_else(|| {
                [facts::EBX, facts::ESI, facts::EDI, facts::EBP]
                    .into_iter()
                    .find_map(|k| f.reg_why[k])
            });
            let (w, wt) = why_cols(why);
            let (root, root_at) = root_cols(&facts, pc, why);
            let (fw, fwt) = why_cols(f.flags_why);
            let (froot, froot_at) = root_cols(&facts, pc, f.flags_why);
            let _ = writeln!(
                funcs,
                "{name}\t{pc:x}\t{:x}\t{}\t{}\t{}\t{cleanup}\t{:x}\t{:x}\t{:x}\t{:x}\t{}\t{w}\t{wt}\t\
                 {root}\t{root_at}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t\
                 {}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:x}\t{:x}\t{:x}\t{}\t{fw}\t{fwt}\t\
                 {froot}\t{froot_at}\t{}\t{}\t{:x}\t{}\t{}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                whole(pc),
                f.split as u8,
                instrs.get(&pc).copied().unwrap_or(0),
                taken.contains(&pc) as u8,
                s.kept,
                s.guarded,
                s.may_write,
                s.reads,
                s.contract() as u8,
                c.blocks,
                c.reached,
                c.esp_known,
                c.ebp_known,
                c.cont_blocks,
                c.unreached,
                c.calls_direct,
                c.calls_indirect,
                c.rets,
                c.tails,
                c.side_trap,
                c.side_gap,
                c.side_guard,
                c.side_table,
                c.side_other,
                c.div_errors,
                c.loads.all,
                c.loads.frame,
                c.loads.args,
                c.loads.stack,
                c.stores.all,
                c.stores.frame,
                c.stores.args,
                c.stores.stack,
                c.ret_loads,
                c.ret_loads_frame,
                c.escapes,
                f.escape.map_or("-", |e| e.1.name()),
                s.flags_read,
                s.flags_side,
                s.flags_pass,
                s.kills_flags() as u8,
                (f.flags_live == [s.flags_read, s.flags_side, s.flags_pass]) as u8,
                exported.contains(&pc) as u8,
                all.need[&pc].0,
                all.need[&pc].1.map_or("-", |w| w.name()),
                hex(all.need[&pc].1.and_then(|w| w.at())),
                ours.need[&pc].0,
                ours.need[&pc].1.map_or("-", |w| w.name()),
                hex(ours.need[&pc].1.and_then(|w| w.at())),
                c.rets_own,
                c.rets_elsewhere,
                f.returns_placed() as u8,
                c.ret_slot_stores,
                match f.returns {
                    Sum::Own(n) => n.to_string(),
                    Sum::Moved(Some(n)) => format!("moved:{n}"),
                    Sum::Moved(None) => "moved".into(),
                    Sum::NoReturn => "no-return".into(),
                    Sum::Unknown => "?".into(),
                },
            );
            let l = &f.live;
            let list = |v: &mut dyn Iterator<Item = String>| match v.collect::<Vec<_>>() {
                v if v.is_empty() => "-".to_string(),
                v => v.join(","),
            };
            let _ = writeln!(
                live,
                "{name}\t{pc:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t\
                 {:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{:x}\t{}\t{}\t{}",
                s.live,
                l.regs,
                l.exposed,
                s.live_side,
                s.must_write,
                l.survive,
                s.args,
                l.args,
                l.args_indexed as u8,
                l.escaped,
                list(&mut l.escaped_at.iter().map(|d| d.to_string())),
                l.escaped_wild as u8,
                l.fs_stores,
                list(&mut l.frame.ranges().iter().map(|(a, b)| format!("{a}:{b}"))),
                s.ret_wild,
                regs_all[&pc],
                regs_ours[&pc],
                pointer_regs[0],
                pointer_regs[1],
                pointer_regs[2],
                ptr_all,
                ptr_ours,
                bits3(&s.live_bits),
                bits3(&s.through(0)),
                f.counts.partial_stores,
            );
            for x in &f.sites {
                let _ = writeln!(
                    sites,
                    "{name}\t{pc:x}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:x}\t{:x}\t{:x}\t{}\t{}\t\
                     {:x}\t{:x}\t{:x}\t{}\t{:x}\t{:x}\t{}\t{}\t{}",
                    x.at,
                    match x.kind {
                        SiteKind::Call => "call",
                        SiteKind::Jump => "jump",
                    },
                    x.target.map_or("-".into(), |t| format!("{t:x}")),
                    x.reached as u8,
                    x.esp_known as u8,
                    x.flags_dead as u8,
                    x.flags_carry_only as u8,
                    hex(x.cont),
                    x.after[0],
                    x.after[1],
                    x.after[2],
                    windows.get(&x.at).copied().unwrap_or("-"),
                    // The lowered function the target is the entry or a block of.
                    hex(x.target.and_then(|t| facts.func_of(t))),
                    x.regs_after[0],
                    x.regs_after[1],
                    x.regs_after[2],
                    x.esp.map_or("-".to_string(), |d| d.to_string()),
                    x.reread,
                    x.pushed,
                    bits3(&x.bits_after),
                    x.popped.known().map_or("-".to_string(), |n| n.to_string()),
                    x.popped.name(),
                );
            }
        }
    }
    std::fs::write(format!("{dir}/funcs.tsv"), funcs)?;
    std::fs::write(format!("{dir}/sites.tsv"), sites)?;
    std::fs::write(format!("{dir}/live.tsv"), live)?;
    std::fs::write(format!("{dir}/x87.tsv"), x87)?;
    std::fs::write(format!("{dir}/module.tsv"), module)?;
    std::fs::write(format!("{dir}/rustcalls.tsv"), &told.rustcalls)?;
    std::fs::write(format!("{dir}/chunks.tsv"), chunks)?;
    std::fs::write(format!("{dir}/chunk_exits.tsv"), chunk_exits)?;
    std::fs::write(format!("{dir}/flags.tsv"), rule)?;

    let refused: HashMap<u32, &str> = ir.unlowered.iter().map(|&(pc, w, _)| (pc, w)).collect();
    let mut out = String::from("entry\tfunc\tblocks\tin_image\tstatus\n");
    let by_entry: BTreeMap<u32, usize> = part
        .funcs
        .iter()
        .map(|f| (f.entry, f.blocks.len()))
        .collect();
    for (&pc, &n) in &by_entry {
        let status = if lowered.contains(&pc) {
            "ir"
        } else {
            refused.get(&pc).copied().unwrap_or("not selected")
        };
        let _ = writeln!(
            out,
            "{pc:x}\t{:x}\t{n}\t{}\t{status}",
            whole(pc),
            taken.contains(&pc) as u8
        );
    }
    std::fs::write(format!("{dir}/partfuncs.tsv"), out)?;

    // Rust mode's rule for the same functions.
    let mut out = String::from("entry\tguess\tcleanup\tchanges\n");
    for (guess, name) in [(true, "shipped"), (false, "no-guess")] {
        let Some(sums) = regflow::summaries(part, blocks, guess) else {
            let _ = writeln!(out, "-\t{name}\tdid-not-converge\t-");
            continue;
        };
        let sums: BTreeMap<u32, (Option<u16>, u8)> = sums.into_iter().collect();
        for (pc, (cleanup, changes)) in sums {
            let _ = writeln!(
                out,
                "{pc:x}\t{name}\t{}\t{:x}",
                cleanup.map_or("?".into(), |n| n.to_string()),
                param_order(changes)
            );
        }
    }
    std::fs::write(format!("{dir}/regflow.tsv"), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regflow_bits_in_param_order() {
        // eax ecx edx ebx keep their places; ebp 5 -> 7, esi 6 -> 4, edi 7 -> 5.
        assert_eq!(param_order(0b0000_1111), 0b0000_1111);
        assert_eq!(param_order(1 << 5), 1 << 7);
        assert_eq!(param_order(1 << 6), 1 << 4);
        assert_eq!(param_order(1 << 7), 1 << 5);
        assert_eq!(param_order(0b1110_1111), facts::ALL);
    }

    /// The rules of `FlagFacts`, each on a function of a made-up module.
    #[test]
    fn flag_facts_rules() {
        rules_with(false);
        rules_with(true);
    }

    /// `pointer`: with a call through a pointer that reads the carry it gets back. It may be from any
    /// function.
    fn rules_with(pointer: bool) {
        use crate::codegen::CodeGen;
        use crate::codegen::func::Func;
        use crate::{BlockType, Instr, Module, State, WindowsModule};
        let state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut blocks = HashMap::new();
        let mut funcs = Vec::new();
        let mut func = |entry: u32, code: &[(u32, &[u8])]| {
            for &(pc, bytes) in code {
                let insns = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                    .into_iter()
                    .map(|iced| Instr {
                        ip: state.module.local_addr(iced.ip32()),
                        iced,
                        hint: None,
                    })
                    .collect();
                blocks.insert(
                    pc,
                    Block {
                        name: None,
                        ty: BlockType::Instrs(insns),
                    },
                );
            }
            funcs.push(Func {
                entry,
                blocks: code.iter().map(|c| c.0).collect(),
            });
        };
        const CALL: u32 = 0x1000; // call ADD; jc; ret; ret: reads the carry ADD returns
        const ADD: u32 = 0x1020; // add eax, 1; ret
        const BREAK: u32 = 0x1040; // call ZERO; int3; ret
        const ZERO: u32 = 0x1060; // xor eax, eax; ret
        const EXPORTED: u32 = 0x1080; // xor eax, eax; ret
        const RET: u32 = 0x10a0; // ret
        const POINTER: u32 = 0x10c0; // call eax; jc; ret; ret
        const TAKEN: u32 = 0x10e0; // xor eax, eax; ret: its address is in the image
        func(
            CALL,
            &[
                (CALL, &[0xe8, 0x1b, 0, 0, 0]),
                (CALL + 5, &[0x72, 0x01]),
                (CALL + 7, &[0xc3]),
                (CALL + 8, &[0xc3]),
            ],
        );
        func(ADD, &[(ADD, &[0x83, 0xc0, 0x01, 0xc3])]);
        func(
            BREAK,
            &[
                (BREAK, &[0xe8, 0x1b, 0, 0, 0]),
                (BREAK + 5, &[0xcc]),
                (BREAK + 6, &[0xc3]),
            ],
        );
        func(ZERO, &[(ZERO, &[0x31, 0xc0, 0xc3])]);
        func(EXPORTED, &[(EXPORTED, &[0x31, 0xc0, 0xc3])]);
        func(RET, &[(RET, &[0xc3])]);
        if pointer {
            func(
                POINTER,
                &[
                    (POINTER, &[0xff, 0xd0]),
                    (POINTER + 2, &[0x72, 0x01]),
                    (POINTER + 4, &[0xc3]),
                    (POINTER + 5, &[0xc3]),
                ],
            );
        }
        func(TAKEN, &[(TAKEN, &[0x31, 0xc0, 0xc3])]);
        let mut owner = BTreeMap::new();
        for f in &funcs {
            owner.extend(f.blocks.iter().map(|&b| (b, f.entry)));
        }
        let part = Partition {
            jump_targets: HashMap::new(),
            incomplete_jumps: Default::default(),
            trimmed_jump_targets: Default::default(),
            emitted_blocks: blocks.len(),
            funcs,
            owner,
            split: HashMap::new(),
        };
        let cg = CodeGen::new(&state, false, false, false);
        let mut ir = Ir::default();
        for f in &part.funcs {
            let r = cg
                .try_ir(f, &part, &blocks)
                .unwrap_or_else(|e| panic!("{:x} not lowered: {e:?}", f.entry));
            ir.regions.push(r);
        }
        let image = TAKEN.to_le_bytes();
        let ff = FlagFacts::new(&ir, &part, &blocks, &image, &[EXPORTED], &HashMap::new());
        // A caller's continuation reads the carry.
        assert!(ff.needed_at_return(ADD));
        assert!(ff.kills_incoming(ADD));
        assert_eq!(ff.after_return(ADD) & facts::ARITH, 1);
        // A breakpoint after the call is no reader.
        assert_eq!(ff.needed_at_return(ZERO), pointer);
        assert!(ff.kills_incoming(BREAK));
        // Code of another image may read what an exported function returns with.
        assert!(ff.needed_at_return(EXPORTED));
        // No caller at all; it returns with the flags it got.
        assert_eq!(ff.needed_at_return(RET), pointer);
        assert!(!ff.kills_incoming(RET));
        assert_eq!(ff.needed_at_return(CALL), pointer);
        assert_eq!(ff.needed_at_return(TAKEN), pointer);
        // Not a lowered function: everything is needed, nothing is killed.
        assert_eq!(ff.after_return(0x5000), facts::FLAGS_IN);
        assert!(!ff.kills_incoming(0x5000));
    }

    #[test]
    fn addresses_in_the_image() {
        let mut image = vec![0u8; 64];
        image[9..13].copy_from_slice(&0x40_1000u32.to_le_bytes());
        let entries = HashSet::from([0x40_1000, 0x40_2000]);
        assert_eq!(in_image(&image, &entries), HashSet::from([0x40_1000]));
        assert!(in_image(&[], &entries).is_empty());
    }

    #[test]
    fn undiscovered_rel_call_marks_unseen_direct() {
        // Two lowered functions: CALLEE (0x1000) and CALLER (0x1020) which calls CALLEE and
        // overwrites EBP immediately afterward (so known callers don't need CALLEE's EBP).
        // An undiscovered function at 0x1080 in `image` (not in `part.funcs`) also has
        // `call CALLEE` (`E8 rel32`). `Told::new` must add CALLEE to `unseen_direct` so
        // `fill_body_regs` keeps all of CALLEE's return registers (including EBP) live.
        const CALLEE: u32 = 0x1000;
        const CALLER: u32 = 0x1020;
        const UNDISCOVERED: u32 = 0x1080;
        let callee_code: &[u8] = &[0xc3]; // ret
        let mut caller_code = vec![0xe8];
        caller_code.extend(CALLEE.wrapping_sub(CALLER + 5).to_le_bytes());
        // xor ebp, ebp; ret (doesn't read EBP returned by CALLEE)
        caller_code.extend([0x31, 0xed, 0xc3]);

        let mut state = crate::State {
            module: crate::Module::Windows(crate::WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x1000, 0x1000);
        state.mem.write_bytes(CALLEE, callee_code);
        state.mem.write_bytes(CALLER, &caller_code);
        // Undiscovered code at 0x1080: `call CALLEE; ret` — NOT in `part.funcs` or `blocks`.
        let mut hidden = vec![0xe8];
        hidden.extend(CALLEE.wrapping_sub(UNDISCOVERED + 5).to_le_bytes());
        hidden.push(0xc3);
        state.mem.write_bytes(UNDISCOVERED, &hidden);

        let mut blocks = HashMap::new();
        let mut funcs = Vec::new();
        let mut owner = BTreeMap::new();
        for (entry, bytes) in [(CALLEE, callee_code), (CALLER, caller_code.as_slice())] {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, entry as u64, 0)
                .into_iter()
                .map(|iced| crate::Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            blocks.insert(
                entry,
                Block {
                    name: None,
                    ty: crate::BlockType::Instrs(instrs),
                },
            );
            owner.insert(entry, entry);
            funcs.push(super::super::func::Func {
                entry,
                blocks: BTreeSet::from([entry]),
            });
        }
        let part = Partition {
            jump_targets: HashMap::new(),
            incomplete_jumps: Default::default(),
            trimmed_jump_targets: Default::default(),
            emitted_blocks: blocks.len(),
            funcs,
            owner,
            split: HashMap::new(),
        };
        let cg = super::super::CodeGen::new(&state, false, false, false);
        let mut ir = Ir::default();
        for f in &part.funcs {
            ir.regions
                .push(cg.try_ir(f, &part, &blocks).expect("lowered"));
        }
        let slots = HashMap::new();
        let told = Told::new(&ir, &part, &blocks, &state.mem.bytes, &[], &slots);
        assert!(
            told.unseen_direct.contains(&CALLEE),
            "undiscovered E8 rel32 call at 0x1080 must mark CALLEE in unseen_direct"
        );
        assert!(
            !told.unseen_direct.contains(&CALLER),
            "CALLER has no unseen direct call"
        );
        let facts = told.analyze(&ir, RULE.1, RULE.2).0;
        let mut bodies = crate::llvm::BodyFacts::default();
        told.fill_body_regs(&facts, &mut bodies);
        assert!(
            !bodies.ret_regs.contains_key(&CALLEE),
            "CALLEE must keep all return registers live (omitted from narrowed ret_regs)"
        );
    }

    /// H227: a hooked function's replacement may call its own translated body (`run_translated`)
    /// and read any register, flag, or vector lane afterwards, and may also call any callee of
    /// the hooked function (`lift_call`). Both the hooked function itself and its callees must
    /// therefore count as having unseen callers in `Told::new` and `callflags::marks`.
    #[test]
    fn hooked_function_and_its_callees_are_unseen_in_told() {
        const ROOT: u32 = 0x1000;
        const HOOKED: u32 = 0x1020;
        const CALLEE: u32 = 0x1040;

        // ROOT: call HOOKED; xor esi, esi; xor ebp, ebp; xor eax, eax; ret
        let mut root_code = vec![0xe8];
        root_code.extend(HOOKED.wrapping_sub(ROOT + 5).to_le_bytes());
        root_code.extend([0x31, 0xf6, 0x31, 0xed, 0x31, 0xc0, 0xc3]);

        // HOOKED: call CALLEE; xor esi, esi; xor ebp, ebp; xor eax, eax; ret
        let mut hooked_code = vec![0xe8];
        hooked_code.extend(CALLEE.wrapping_sub(HOOKED + 5).to_le_bytes());
        hooked_code.extend([0x31, 0xf6, 0x31, 0xed, 0x31, 0xc0, 0xc3]);

        // CALLEE: mov esi, 7; add eax, 1; ret
        let callee_code: &[u8] = &[0xbe, 7, 0, 0, 0, 0x83, 0xc0, 0x01, 0xc3];

        let mut state = crate::State {
            module: crate::Module::Windows(crate::WindowsModule {
                bits: 32,
                entry_point: ROOT,
                code_memory: 0x1000..0x2000,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x1000, 0x1000);
        state.mem.write_bytes(ROOT, &root_code);
        state.mem.write_bytes(HOOKED, &hooked_code);
        state.mem.write_bytes(CALLEE, callee_code);

        let mut blocks = HashMap::new();
        let mut funcs = Vec::new();
        let mut owner = BTreeMap::new();
        for (entry, bytes) in [
            (ROOT, root_code.as_slice()),
            (HOOKED, hooked_code.as_slice()),
            (CALLEE, callee_code),
        ] {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, entry as u64, 0)
                .into_iter()
                .map(|iced| crate::Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            blocks.insert(
                entry,
                Block {
                    name: None,
                    ty: crate::BlockType::Instrs(instrs),
                },
            );
            owner.insert(entry, entry);
            funcs.push(super::super::func::Func {
                entry,
                blocks: BTreeSet::from([entry]),
            });
        }
        let part = Partition {
            jump_targets: HashMap::new(),
            incomplete_jumps: Default::default(),
            trimmed_jump_targets: Default::default(),
            emitted_blocks: blocks.len(),
            funcs,
            owner,
            split: HashMap::new(),
        };
        let slots = HashMap::new();

        // Control (no hook): neither HOOKED nor CALLEE is in unseen_direct, and nothing reads
        // the flags they return. (Every register goes back either way: `anywhere`.)
        let cg = super::super::CodeGen::new(&state, false, false, false);
        let mut ir_plain = Ir::default();
        for f in &part.funcs {
            ir_plain
                .regions
                .push(cg.try_ir(f, &part, &blocks).expect("lowered"));
        }
        let told_plain = Told::new(&ir_plain, &part, &blocks, &state.mem.bytes, &[], &slots);
        assert!(!told_plain.unseen_direct.contains(&HOOKED));
        assert!(!told_plain.unseen_direct.contains(&CALLEE));
        let facts_plain = told_plain.analyze(&ir_plain, RULE.1, RULE.2).0;
        let flags_plain = told_plain.return_flags(&facts_plain, false);
        for pc in [HOOKED, CALLEE] {
            let bits = flags_plain.need.get(&pc).map(|&(bits, _)| bits);
            assert_eq!(bits, Some(0), "control: unhooked {pc:x}");
        }

        // Hooked: HOOKED is marked `r.hooked = true`.
        let mut ir_hooked = Ir::default();
        super::super::func::with_hooked_for_test(&[HOOKED], || {
            for f in &part.funcs {
                ir_hooked
                    .regions
                    .push(cg.try_ir(f, &part, &blocks).expect("lowered"));
            }
        });
        let told = Told::new(&ir_hooked, &part, &blocks, &state.mem.bytes, &[], &slots);
        assert!(
            told.unseen_direct.contains(&HOOKED),
            "hooked function itself must be in unseen_direct (run_translated observer)"
        );
        assert!(
            told.unseen_direct.contains(&CALLEE),
            "callee of hooked function must be in unseen_direct (lift_call observer)"
        );
        assert!(told.hooked_callees.contains(&CALLEE));

        let facts = told.analyze(&ir_hooked, RULE.1, RULE.2).0;
        let mut bodies = crate::llvm::BodyFacts::default();
        told.fill_body_regs(&facts, &mut bodies);
        assert!(
            !bodies.ret_regs.contains_key(&HOOKED),
            "HOOKED must keep all return registers live after run_translated"
        );
        assert!(
            !bodies.ret_regs.contains_key(&CALLEE),
            "CALLEE must keep all return registers live for lift_call"
        );
        let ret_flags = told.return_flags(&facts, false);
        assert_eq!(
            ret_flags.need.get(&HOOKED).map(|&(bits, _)| bits),
            Some(facts::FLAGS_IN)
        );
        assert_eq!(
            ret_flags.need.get(&CALLEE).map(|&(bits, _)| bits),
            Some(facts::FLAGS_IN)
        );

        // callflags::marks must also mark both HOOKED and CALLEE as returning flags even when
        // func::flag_modes saw no flag reader in ROOT or HOOKED's translated body.
        let empty_flags = (HashSet::new(), HashSet::new());
        let returned = |ir: &Ir| {
            super::super::callflags::marks(
                ir,
                &part,
                &blocks,
                &state.mem.bytes,
                &[],
                &slots,
                Some(&empty_flags),
                &HashSet::new(),
            )
            .expect("callflags::marks")
            .returned
        };
        let (plain, hooked) = (returned(&ir_plain), returned(&ir_hooked));
        for pc in [HOOKED, CALLEE] {
            assert!(!plain.contains(&pc), "control: unhooked {pc:x}");
            assert!(hooked.contains(&pc), "{pc:x}");
        }
    }
}
