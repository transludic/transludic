//! Stack and call facts over all of a module's regions (deusex-web issue 2972): a census. Nothing
//! reads these facts when code is generated; tc dumps them under TC_IR_FACTS (tc codegen
//! tcir_facts.rs).
//!
//! **What a fact means.** A fact holds only for an activation that entered the region at its
//! primary entry (`Region::pc`, as a direct call does) and has stayed inside the region since,
//! along its edges and the normal continuations of its calls. In tc every block is also a
//! dispatch entry (front.rs `tcfn::lower`): an activation that arrives at a block that way (a
//! call that came back at another address and was resumed by the trampoline, the call-depth
//! bailout, an exception continuation, a jump the function doesn't know) has no facts, and a
//! consumer has to keep the generic path for it.
//!
//! A function's summary is about its **normal returns**: an `EXIT_RET` that pops the return
//! address the function was entered with, and a jump to another lowered function's primary entry
//! (a tail call), composed with that function's summary. A jump whose target isn't known, or
//! isn't a lowered function, loses the summary. The other ways out say nothing and lose
//! nothing: a trap, a translation gap, a self-modified code guard, an unwind, a jump table's
//! arm for an address not in the table (`Counts::side_*`), and a call that comes back at another
//! address than its return address. A caller may use a callee's summary only when it knows the
//! callee left through one of its normal returns: the runtime gives a caller the address alone
//! (runtime tcir.rs `finish`), and a redirect can happen to name the caller's continuation
//! (`tcir_call_nested`), so a consumer needs the callee to tell the two apart.
//!
//! Each fact is known only if it holds on every such path; otherwise it is unknown, with the
//! first reason (`Why`). Two variants (`Mode`) are kept apart everywhere:
//! - **strict**: nothing read from guest memory is trusted. A register is kept only if it holds
//!   its entry value at every normal return by copies and constant arithmetic alone.
//! - **private frame**: a 4-byte load from the function's own frame (entry ESP plus a constant)
//!   gives what the function last stored there, when no store with a known entry-relative
//!   address overlapped it since. A store through any other pointer is taken to miss the frame,
//!   and a callee is taken to leave its caller's frame at and above the call's ESP alone. This
//!   is Rust mode's rule (tc codegen regflow.rs `clobbers`, checked by TC_REGMASK=check);
//!   llvm_abi.rs's header forbids it for IR mode.
//!
//! Recursion: a cycle of the direct-call graph starts with "doesn't return" for its members and
//! is iterated until nothing changes, each round taking of a member only what every round so
//! far found (so it ends). That is sound for these facts, which only say what holds if a call
//! returns: by induction on the calls nested inside a call that did return. A member with no
//! return outside the cycle stays "doesn't return".
//!
//! Registers are bit masks and indices in block-parameter order: eax ecx edx ebx esi edi esp ebp.

//!
//! **Frame accesses** (for stack slots): each guest load and store is counted by its address:
//! the entry ESP plus a constant (a known frame offset), a stack address at an offset the
//! analysis lost, or anything else. A function **exposes** its frame when a stack address goes
//! anywhere but into a load's or store's address: stored to memory (an argument, an exception
//! registration), in eax, ecx or edx at a call to a callee that isn't known not to read it, or
//! into an op the analysis doesn't follow (`Escape`). Arithmetic on a stack address that isn't
//! an offset gives a value that may still be one (`Av::Stack`), unless it keeps at most eight
//! bits of it (a comparison, a small mask: the flags of `add esp, 8`).
//!
//! **Incoming flags.** Per bit of the flags word a function was entered with (the five the IR
//! models, `ARITH`, and the direction flag apart): whether the function may read it
//! (`Summary::flags_read`), may leave with it through a trap or another way out an exception
//! context shows (`flags_side`), or may still have it at a normal return (`flags_pass`). A
//! function **kills** the incoming arithmetic flags when none of the three has one of them: on
//! every path it overwrites each before any of that. The word is followed through the ops that
//! keep its bits apart (masks and shifts by a constant, or, xor, select, block arguments); any
//! other use of a value with an incoming bit in it is a read of that bit. A callee's masks apply
//! at a direct call and a tail jump; a callee nothing is known of reads whatever reaches it. AF
//! and the system flags aren't followed (the IR has no AF). A poll on a back edge isn't a use:
//! it comes back to the edge's target.
//!
//! **Flags after a return.** The other side, from the readers: per call site, what the
//! continuation makes of the flags word the callee returns with (`Site::after`, the same three
//! masks from the continuation on), and from those which functions must leave flags at their
//! normal returns (`return_flags`). A site's masks hold for every activation, not only one
//! that entered at the primary entry: a continuation reads the same whichever way it was
//! reached, and every block's sites count. A function's needs also cover the activations of
//! other functions that may run its code after a dispatch (`Facts::shared`).
//!
//! **Windows functions** are annotated, not analysed (`Outside`): a callee outside the regions
//! reads the incoming flags it is said to and returns none of the arithmetic flags, so a
//! continuation that reads them after such a call (`Site::outside` with `Site::reads_after`)
//! reads what no one promised. The runtime's helpers aren't calls in the IR: a rep string op
//! reads DF, a divide error hands its handler the word (`flags_side`; `Options::fault_flags`
//! off leaves that out). A trap leaves with the word too, unless `Outside` says what its
//! handling sees: tc says "nothing" for `int3` (a breakpoint's context is no reader of flags;
//! the compilers put one after each call that doesn't come back).
//!
//! **Chunks of a split function** are regions of their own. A jump to a sibling chunk goes
//! through the trampoline, as a return does: the flags that reach one count as read, and a
//! chunk's returns have to leave every flag (`Reader::Split`). What a chunk does with the word
//! it is entered with at a block, with the bits that reach such a jump apart, is in
//! `BlockFacts::flags` and `flags_sibling`: the form a direct jump between chunks needs.
//!
//! **Whose return.** A `ret` is taken to pop the return address its activation was entered
//! with wherever esp isn't known at it (most functions that call through a pointer or call a
//! Windows function: the callee's cleanup is unknown). `FuncFacts::returns_placed` says for
//! which functions that is shown, not taken.
//!
//! **Callees through pointers.** With `Options::pointer` at `POINTER_UNKNOWN` a call through a
//! register or memory may read every flag it gets. `analyze_closed` gives the rule for PE
//! images: such a callee is a function of the image whose address is somewhere (in the image's
//! bytes, or exported), with its own facts, or a Windows function. Any other target (a function
//! of another image, code found only at run time, code the interpreter runs) is taken to read
//! the direction flag only and to return none of the arithmetic flags, as a Windows function
//! is. A jump through a pointer where esp is shown to be the entry esp is a tail call to such a
//! callee (`Options::pointer_tails`, part of the rule); any other jump through a pointer still
//! reads everything: its target needn't be a function (`longjmp`'s). DOS programs are outside
//! the rule (their services return errors in the carry flag).

use crate::ir::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const EBX: usize = 3;
pub const ESI: usize = 4;
pub const EDI: usize = 5;
pub const ESP: usize = P_ESP as usize;
pub const EBP: usize = 7;
/// ebx esi edi ebp.
pub const SAVED: u8 = 1 << EBX | 1 << ESI | 1 << EDI | 1 << EBP;
/// Every general register but esp.
pub const ALL: u8 = 0xff & !(1 << ESP);
/// CF PF ZF SF OF in the flags word: the flags the IR models (front.rs).
pub const ARITH: u32 = 1 | 1 << 2 | 1 << 6 | 1 << 7 | 1 << 11;
/// The direction flag.
pub const DF: u32 = 1 << 10;
/// The bits of the incoming flags word that are followed.
pub const FLAGS_IN: u32 = ARITH | DF;
/// eax ecx edx: what a callee nothing is known of may take as arguments.
const SCRATCH: u8 = 0b111;
/// Rounds a recursive cycle gets beyond what its size allows for.
const ROUNDS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    Strict,
    Private,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Options {
    pub mode: Mode,
    /// A divide error delivered in place (`Op::DivError`: the handler's registers come back and
    /// the block carries on) is taken as one more way out that says nothing, not as a path of
    /// the function. A consumer would have to send that path to generic code.
    pub div_side: bool,
    /// A jump table's arm for an address that isn't in the table (the jump leaves the function
    /// by dispatch) is taken as one more way out that says nothing, as Rust mode's rule takes
    /// it (regflow.rs follows a table's known targets only). Off: an indirect jump, which loses
    /// the function's cleanup.
    pub table_side: bool,
    /// Every callee, known or not, is taken to return with ebx, esi, edi and ebp as it got
    /// them: what a caller sees when callees check that themselves at each return and report a
    /// miss (the caller then leaves the paths these facts are about). A function's `kept` is
    /// then about its own body: the registers whose value at every return is the entry value
    /// without a load (strict), which such a check needn't compare.
    pub callee_keeps: bool,
    /// What a callee reached through a pointer is taken to do with the incoming flags: the
    /// bits it may read, show at a way out that says nothing, and still have at its return
    /// (as `Summary::flags_read`, `flags_side`, `flags_pass`). `POINTER_UNKNOWN`: it may read
    /// them all. `analyze_closed` finds the masks that hold when every such callee is a
    /// function whose address is somewhere, or a Windows function.
    pub pointer: [u32; 3],
    /// A divide error's handler sees the flags in its context record, so a divide error counts
    /// as a way out that shows them (`flags_side`). Off: it doesn't count; the flags a divide
    /// error's handler is shown are then whatever they are.
    pub fault_flags: bool,
    /// A jump through a pointer with esp at the entry esp (a tail call: `jmp [eax+0x30]` in a
    /// virtual thunk) goes to a callee as a call through a pointer does (`pointer`). Off: it
    /// reads every flag, as a jump through a pointer anywhere else does (its target needn't
    /// be a function).
    pub pointer_tails: bool,
}

/// `Options::pointer` when nothing is known of the callees reached through pointers.
pub const POINTER_UNKNOWN: [u32; 3] = [FLAGS_IN, 0, 0];

/// Why a value, or a function's cleanup, is unknown: the first reason met.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Why {
    /// The flags word.
    Flags,
    /// Read from guest memory.
    Memory,
    /// Read from the state struct (after a helper ran on it: rep movs/stos).
    State,
    /// Arithmetic the analysis doesn't follow.
    Computed,
    /// esp masked (`and esp, -16`).
    AndEsp,
    /// esp moved by a value that isn't a constant (`sub esp, eax`).
    EspDynamic,
    /// Incoming edges disagree (a loop that moves esp each trip, two paths with other depths).
    Disagree,
    /// A divide error's handler may have changed it.
    DivideError,
    /// A call through a register or memory.
    IndirectCall,
    /// A direct call to an address that isn't a lowered function's primary entry (a function
    /// that stayed Rust mode, a builtin, the middle of a function).
    CallNotLowered(u32),
    /// The callee's cleanup is unknown (also a tail jump's target).
    CalleeCleanup(u32),
    /// The callee doesn't keep this register (its index there).
    CalleeWrites(u32, u8),
    /// The register holds another known value than its entry value.
    Written,
    /// The block is entered by dispatch only.
    Dispatch,
    // A function's cleanup only:
    /// A chunk of a split function.
    Split,
    /// A jump through a register or memory that leaves the function.
    IndirectJump,
    /// A jump to an address that isn't a lowered function's primary entry.
    TailNotLowered(u32),
    /// A call whose return address is no block of the function.
    CallNoCont,
    /// Normal returns leave esp at different offsets.
    ReturnsDisagree,
    /// A `ret` that doesn't pop the return address the function was entered with.
    RetElsewhere,
    /// A recursive cycle that didn't settle.
    Recursion,
    /// A write to the state struct's registers, an interpreter fallback, a JIT-only exit.
    NotTc,
    // An incoming flag only:
    /// An op of the function reads it.
    FlagRead,
    /// A normal return still has it.
    FlagReturned,
    /// A trap, a translation gap, a guard or an unwind leaves with it; a divide error's handler
    /// gets it.
    SideExit,
    /// The callee (or a tail jump's target) reads it, or returns with it.
    CalleeFlags(u32),
}

impl Why {
    /// The callee or jump target the reason names.
    pub fn target(self) -> Option<u32> {
        match self {
            Why::CallNotLowered(t)
            | Why::CalleeCleanup(t)
            | Why::CalleeWrites(t, _)
            | Why::TailNotLowered(t)
            | Why::CalleeFlags(t) => Some(t),
            _ => None,
        }
    }

    /// A short name for reports.
    pub fn name(self) -> &'static str {
        match self {
            Why::Flags => "flags",
            Why::Memory => "from-memory",
            Why::State => "from-state",
            Why::Computed => "computed",
            Why::AndEsp => "and-esp",
            Why::EspDynamic => "esp-dynamic",
            Why::Disagree => "edges-disagree",
            Why::DivideError => "divide-error",
            Why::IndirectCall => "indirect-call",
            Why::CallNotLowered(_) => "call-not-lowered",
            Why::CalleeCleanup(_) => "callee-cleanup",
            Why::CalleeWrites(..) => "callee-writes",
            Why::Written => "written",
            Why::Dispatch => "dispatch-entry",
            Why::Split => "split",
            Why::IndirectJump => "indirect-jump",
            Why::TailNotLowered(_) => "tail-not-lowered",
            Why::CallNoCont => "call-no-continuation",
            Why::ReturnsDisagree => "returns-disagree",
            Why::RetElsewhere => "ret-elsewhere",
            Why::Recursion => "recursion",
            Why::NotTc => "not-tc",
            Why::FlagRead => "read",
            Why::FlagReturned => "returned",
            Why::SideExit => "side-exit",
            Why::CalleeFlags(_) => "callee-flags",
        }
    }
}

/// An abstract value. `Entry(ESP, d)` is a frame address.
#[derive(Clone, Copy, Debug)]
pub enum Av {
    /// A register's value at the primary entry plus a constant.
    Entry(u8, i32),
    Const(u32),
    /// Not known, and no stack address unless one the function exposed already.
    Unknown(Why),
    /// Not known, and maybe a stack address (esp after a callee with no cleanup, a frame
    /// address plus an index, one of two frame addresses).
    Stack(Why),
}

impl PartialEq for Av {
    /// Reasons don't count, so a reason never keeps a fixed point going.
    fn eq(&self, o: &Av) -> bool {
        match (self, o) {
            (Av::Entry(a, x), Av::Entry(b, y)) => a == b && x == y,
            (Av::Const(a), Av::Const(b)) => a == b,
            (Av::Unknown(_), Av::Unknown(_)) | (Av::Stack(_), Av::Stack(_)) => true,
            _ => false,
        }
    }
}

impl Av {
    /// The offset of a frame address.
    fn frame(self) -> Option<i32> {
        match self {
            Av::Entry(k, d) if k as usize == ESP => Some(d),
            _ => None,
        }
    }

    /// A stack address, or maybe one.
    fn stacky(self) -> bool {
        self.frame().is_some() || matches!(self, Av::Stack(_))
    }

    fn why(self) -> Option<Why> {
        match self {
            Av::Unknown(w) | Av::Stack(w) => Some(w),
            _ => None,
        }
    }

    /// Unknown for `why`, keeping whether it may be a stack address.
    fn lose(self, why: Why) -> Av {
        if self.stacky() {
            Av::Stack(why)
        } else {
            Av::Unknown(why)
        }
    }

    /// What two paths agree on.
    fn join(self, o: Av) -> Av {
        if self == o {
            return self;
        }
        let why = self.why().or(o.why()).unwrap_or(Why::Disagree);
        if self.stacky() || o.stacky() {
            Av::Stack(why)
        } else {
            Av::Unknown(why)
        }
    }
}

/// A function's stack cleanup.
#[derive(Clone, Copy, Debug)]
pub enum Cleanup {
    /// No normal return can be reached.
    NoReturn,
    /// At every normal return esp is the entry esp plus 4 plus this (`ret n`'s n).
    Known(i32),
    Unknown(Why),
}

impl PartialEq for Cleanup {
    fn eq(&self, o: &Cleanup) -> bool {
        match (self, o) {
            (Cleanup::NoReturn, Cleanup::NoReturn) => true,
            (Cleanup::Known(a), Cleanup::Known(b)) => a == b,
            (Cleanup::Unknown(_), Cleanup::Unknown(_)) => true,
            _ => false,
        }
    }
}

/// What a caller may take from a call that returned normally.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub cleanup: Cleanup,
    /// Registers that hold their entry value at every normal return.
    pub kept: u8,
    /// Of `kept`, and esp's bit for the cleanup: those whose value at some return the function
    /// loaded from its own frame (private frame only: a saved register popped, `leave`). The
    /// rest are kept by copies and constant arithmetic, here and in the callees they pass
    /// through. A consumer that checks the private-frame rule at run time compares these.
    pub guarded: u8,
    /// Registers that hold another value than their entry value at some block boundary, call
    /// or exit of the function (or of a callee), kept or not. The IR has no register writes
    /// inside a block, so a register changed and put back within one block isn't in here.
    pub may_write: u8,
    /// Registers whose entry value the function uses: computes with, stores (private frame: not
    /// a store to its own frame), passes to a callee that uses it, or returns in another
    /// register. Writing the state back at a call or a side exit isn't a use.
    pub reads: u8,
    /// Bits of the incoming flags word (of `FLAGS_IN`) the function may read, here or in a
    /// callee, or take out through a jump or call nothing is known of.
    pub flags_read: u32,
    /// Those it may have at a way out that says nothing (a trap, a gap, a guard, an unwind) or
    /// hand a divide error's handler.
    pub flags_side: u32,
    /// Those a normal return may still have.
    pub flags_pass: u32,
}

impl Summary {
    const NO_RETURN: Summary = Summary {
        cleanup: Cleanup::NoReturn,
        kept: ALL,
        guarded: 0,
        may_write: 0,
        reads: 0,
        flags_read: 0,
        flags_side: 0,
        flags_pass: 0,
    };

    fn unknown(why: Why) -> Summary {
        Summary {
            cleanup: Cleanup::Unknown(why),
            kept: 0,
            guarded: 0,
            may_write: ALL,
            reads: ALL,
            flags_read: FLAGS_IN,
            flags_side: 0,
            flags_pass: 0,
        }
    }

    /// What both allow: `self` no stronger than `o`.
    fn under(self, o: Summary) -> Summary {
        let cleanup = match (self.cleanup, o.cleanup) {
            (a, Cleanup::NoReturn) => a,
            (Cleanup::NoReturn, b) => b,
            (Cleanup::Known(a), Cleanup::Known(b)) if a == b => Cleanup::Known(a),
            (Cleanup::Known(_), Cleanup::Known(_)) => Cleanup::Unknown(Why::Recursion),
            (_, Cleanup::Unknown(w)) | (Cleanup::Unknown(w), _) => Cleanup::Unknown(w),
        };
        let kept = self.kept & o.kept;
        Summary {
            cleanup,
            kept,
            guarded: (self.guarded | o.guarded) & (kept | 1 << ESP),
            may_write: self.may_write | o.may_write,
            reads: self.reads | o.reads,
            flags_read: self.flags_read | o.flags_read,
            flags_side: self.flags_side | o.flags_side,
            flags_pass: self.flags_pass | o.flags_pass,
        }
    }

    /// The incoming flags the function doesn't overwrite before a read, a way out or a return.
    pub fn flags_used(&self) -> u32 {
        self.flags_read | self.flags_side | self.flags_pass
    }

    /// Every incoming arithmetic flag is overwritten before anything can see it.
    pub fn kills_flags(&self) -> bool {
        self.flags_used() & ARITH == 0
    }

    /// Known cleanup and ebx, esi, edi and ebp kept.
    pub fn contract(&self) -> bool {
        matches!(self.cleanup, Cleanup::Known(_)) && self.kept & SAVED == SAVED
    }
}

/// A block's entry: esp and ebp as the entry esp plus this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockFacts {
    /// Reached from the primary entry along edges and normal call continuations.
    pub reached: bool,
    pub esp: Option<i32>,
    pub ebp: Option<i32>,
    /// Of the flags word the block is entered with: the bits read, left with by a way out that
    /// says nothing, and still there at a normal return of the function (as
    /// `Summary::flags_read`, `flags_side`, `flags_pass`, from this block on).
    pub flags: [u32; 3],
    /// In a chunk of a split function: the bits that may reach a jump to a sibling chunk (or a
    /// call that comes back in one) as they were, which `flags` leaves out. A summary and a
    /// site's `after` count them as read; once such a jump stays in compiled code they can
    /// take what the sibling's block does with them (`FuncFacts::siblings` names the blocks).
    pub flags_sibling: u32,
    /// From the block on, the region may be left by a return, or for code nothing is known of
    /// (by anything but a trap, a gap, a guard, an unwind, a call that doesn't come back).
    pub returns: bool,
}

/// Guest loads or stores by their address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Accesses {
    pub all: u32,
    /// At the entry esp plus a constant.
    pub frame: u32,
    /// Of `frame`: at or above the return address (the function's stack arguments, and the
    /// return address itself).
    pub args: u32,
    /// At a stack address whose offset the analysis lost.
    pub stack: u32,
}

impl Accesses {
    fn count(&mut self, addr: Av) {
        self.all += 1;
        match addr.frame() {
            Some(d) => {
                self.frame += 1;
                self.args += (d >= 0) as u32;
            }
            None => self.stack += addr.stacky() as u32,
        }
    }

    fn add(&mut self, o: &Accesses) {
        self.all += o.all;
        self.frame += o.frame;
        self.args += o.args;
        self.stack += o.stack;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub blocks: u32,
    pub reached: u32,
    /// Reached blocks with esp, and with ebp, known at their entry.
    pub esp_known: u32,
    pub ebp_known: u32,
    /// Blocks a call continues in: the trampoline resumes them by dispatch after a call that
    /// came back at another address, and after the call-depth bailout.
    pub cont_blocks: u32,
    /// Blocks no path from the primary entry reaches: entered by dispatch only (an exception
    /// continuation, a jump from elsewhere).
    pub unreached: u32,
    pub calls_direct: u32,
    pub calls_indirect: u32,
    /// `ret`s and tail jumps on reached paths.
    pub rets: u32,
    pub tails: u32,
    /// Of `rets`: those that pop the word at the entry esp, and those that pop another one
    /// (the rest: esp isn't known there).
    pub rets_own: u32,
    pub rets_elsewhere: u32,
    /// Ways out that say nothing, on reached paths: traps, translation gaps, self-modified code
    /// guards, a jump table's arm for an address not in it, other (unwind, entry), polls.
    pub side_trap: u32,
    pub side_gap: u32,
    pub side_guard: u32,
    pub side_table: u32,
    pub side_other: u32,
    pub side_poll: u32,
    /// Divides with a divide-error path, on reached paths.
    pub div_errors: u32,
    /// Guest loads and stores, of every block (an unreached block's have no known offset).
    pub loads: Accesses,
    pub stores: Accesses,
    /// Of `loads`: the return address popped by a `ret`, and those of them in `loads.frame`.
    pub ret_loads: u32,
    pub ret_loads_frame: u32,
    /// Places a stack address leaves through (`Escape`), in every block.
    pub escapes: u32,
}

/// How a function exposes its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    /// A stack address stored to memory.
    Stored,
    /// In a register a callee may read.
    Passed,
    /// Into an op the analysis doesn't follow (a divide, a conversion).
    Computed,
}

impl Escape {
    pub fn name(self) -> &'static str {
        match self {
            Escape::Stored => "stored",
            Escape::Passed => "passed",
            Escape::Computed => "computed",
        }
    }
}

/// A call or jump out of a function, as the IR has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    /// The guest instruction's address.
    pub at: u32,
    pub kind: SiteKind,
    /// The target, when it is a constant.
    pub target: Option<u32>,
    /// On a path from the primary entry.
    pub reached: bool,
    /// esp at the call is a known frame address.
    pub esp_known: bool,
    /// A call whose normal continuation overwrites every arithmetic flag before reading any
    /// (`Call::flags_dead`, the front end's liveness), and one that reads at most the carry.
    pub flags_dead: bool,
    pub flags_carry_only: bool,
    /// A call: the address it continues at in the function (None: its return address is no
    /// block of the function).
    pub cont: Option<u32>,
    /// A call: of the flags word the callee returns with, the bits the continuation may read,
    /// may leave with by a way out that says nothing, and may still have at a normal return of
    /// the function (as `Summary::flags_read`, `flags_side`, `flags_pass`, from the
    /// continuation on). With no continuation: every bit read.
    pub after: [u32; 3],
    /// The callee is annotated, not analysed (a Windows function): the incoming flags it is
    /// said to read. It is said to return none of the arithmetic flags.
    pub outside: Option<u32>,
}

impl Site {
    /// The arithmetic flags of the callee's that the continuation may read or leave with before
    /// it overwrites them, not counting those it only hands to its own return.
    pub fn reads_after(&self) -> u32 {
        (self.after[0] | self.after[1]) & ARITH
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteKind {
    Call,
    Jump,
}

#[derive(Clone, Debug)]
pub struct FuncFacts {
    pub pc: u32,
    pub split: bool,
    pub sum: Summary,
    /// Per register: why it isn't kept (None: kept).
    pub reg_why: [Option<Why>; 8],
    pub blocks: Vec<BlockFacts>,
    pub counts: Counts,
    pub sites: Vec<Site>,
    /// The first reached block whose entry esp is unknown, and why.
    pub esp_lost: Option<(u32, Why)>,
    /// The first block in which the function exposes its frame, and how.
    pub escape: Option<(u32, Escape)>,
    /// Why it doesn't kill the incoming arithmetic flags: the first use met (None: it does).
    pub flags_why: Option<Why>,
    /// `Summary::flags_read`, `flags_side` and `flags_pass` again, from the backward pass that
    /// gives the sites their `after`: a check, equal to the summary's.
    pub flags_live: [u32; 3],
    /// A chunk of a split function: the sibling chunks' blocks it leaves for (a jump there, a
    /// call that comes back there).
    pub siblings: BTreeSet<u32>,
}

impl FuncFacts {
    /// Every `ret` of the function pops the word at its entry esp: the return address it was
    /// entered with, unless the function stored there. False when esp isn't known at one of
    /// them, when a block is entered by dispatch only (nothing is known there), and for a
    /// chunk of a split function. Every other fact about "the function's returns" takes a
    /// `ret` whose esp isn't known to be one.
    pub fn returns_placed(&self) -> bool {
        let c = &self.counts;
        !self.split && c.unreached == 0 && c.rets_elsewhere == 0 && c.rets_own == c.rets
    }

    /// Why the cleanup is unknown.
    pub fn lost(&self) -> Option<Why> {
        match self.sum.cleanup {
            Cleanup::Unknown(w) => Some(w),
            _ => None,
        }
    }
}

/// A module's facts, by function entry.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub funcs: BTreeMap<u32, FuncFacts>,
    /// The function each other block start belongs to (the first region that has it).
    pub owner: BTreeMap<u32, u32>,
    /// Pairs (a, b) of functions with a block at the same address (one's entry may be the
    /// other's block), where a return can be reached from that block in a's region: an
    /// activation of b resumed there by dispatch may return from a's code.
    pub shared: BTreeSet<(u32, u32)>,
}

impl Facts {
    /// The function `t` is an entry or a block of.
    pub fn func_of(&self, t: u32) -> Option<u32> {
        match self.funcs.contains_key(&t) {
            true => Some(t),
            false => self.owner.get(&t).copied(),
        }
    }

    /// The reason at the end of a chain of callees: the callee's own reason while the reason is
    /// "the callee's cleanup is unknown", "the callee doesn't keep it" or "the callee uses the
    /// flag".
    pub fn root(&self, why: Why) -> Why {
        self.root_at(0, why).1
    }

    /// `root`, with the function the chain ends in (`pc` when the reason is its own).
    pub fn root_at(&self, mut pc: u32, mut why: Why) -> (u32, Why) {
        for _ in 0..64 {
            let (t, next) = match why {
                Why::CalleeCleanup(t) => (t, self.funcs.get(&t).and_then(|f| f.lost())),
                Why::CalleeWrites(t, k) => {
                    let f = self.funcs.get(&t);
                    (
                        t,
                        f.and_then(|f| f.reg_why.get(k as usize).copied().flatten()),
                    )
                }
                Why::CalleeFlags(t) => (t, self.funcs.get(&t).and_then(|f| f.flags_why)),
                _ => break,
            };
            match next {
                Some(n) if n != why => (pc, why) = (t, n),
                _ => break,
            }
        }
        (pc, why)
    }

    /// Why `pc` has no contract (known cleanup, four kept registers): the cleanup's reason,
    /// else the first of ebx, esi, edi, ebp that isn't kept. None: it has one, or doesn't
    /// return.
    pub fn no_contract(&self, pc: u32) -> Option<Why> {
        let f = self.funcs.get(&pc)?;
        if let Some(w) = f.lost() {
            return Some(self.root(w));
        }
        [EBX, ESI, EDI, EBP]
            .into_iter()
            .find_map(|k| f.reg_why[k])
            .map(|w| self.root(w))
    }
}

/// The frame as the private-frame variant knows it: 4-byte slots by entry-relative offset.
type Mem = Vec<(i32, Av)>;

#[derive(Clone, Debug)]
struct State {
    regs: [Av; 8],
    /// Registers whose value the function loaded from its own frame.
    via: u8,
    /// The bits of the flags word that may still be the function's incoming ones.
    flags: u32,
    mem: Mem,
}

impl State {
    /// Keeps what both agree on; whether `self` changed.
    fn join(&mut self, o: &State) -> bool {
        let mut changed = self.via | o.via != self.via || self.flags | o.flags != self.flags;
        self.via |= o.via;
        self.flags |= o.flags;
        for (a, b) in self.regs.iter_mut().zip(&o.regs) {
            let j = a.join(*b);
            changed |= j != *a;
            *a = j;
        }
        let n = self.mem.len();
        self.mem.retain(|s| o.mem.contains(s));
        changed | (self.mem.len() != n)
    }
}

fn kill(mem: &mut Mem, at: i32, size: i32) {
    mem.retain(|&(o, _)| o.saturating_add(4) <= at || at.saturating_add(size) <= o);
}

/// A guest memory write: its address and size (None: not bounded).
fn mem_write(mode: Mode, mem: &mut Mem, addr: Av, size: Option<i32>) {
    if mode != Mode::Private {
        return;
    }
    match (addr.frame(), size) {
        (Some(d), Some(n)) => kill(mem, d, n),
        // A stack address at an unknown offset, or an unbounded write into the frame.
        _ if addr.stacky() => mem.clear(),
        // Any other pointer is taken to miss the frame.
        _ => {}
    }
}

/// A guest load's or store's address (true: a store).
fn access(op: &Op) -> Option<(V, bool)> {
    Some(match op {
        Op::Load { addr, .. } | Op::Load64(addr) | Op::Load128(addr) => (*addr, false),
        Op::X87(X87::LoadF64(addr)) => (*addr, false),
        Op::X87(X87::Arith(_, _, FSrc::Mem64(addr)) | X87::Com(FSrc::Mem64(addr))) => {
            (*addr, false)
        }
        Op::Store { addr, .. } | Op::Store64(addr, _) | Op::Store128(addr, _) => (*addr, true),
        Op::X87(X87::StoreF64(addr)) => (*addr, true),
        Op::MaskMov { addr, .. }
        | Op::Swap { addr, .. }
        | Op::Locked { addr, .. }
        | Op::CmpXchg { addr, .. }
        | Op::CmpXchg8 { addr, .. } => (*addr, true),
        _ => return None,
    })
}

/// Every value an op uses, with the uses that are a load's or store's address marked `true`.
pub fn inputs(op: &Op, mut f: impl FnMut(V, bool)) {
    let fsrc = |s: &FSrc, f: &mut dyn FnMut(V, bool)| match *s {
        FSrc::St(_) => {}
        FSrc::F32(x) | FSrc::I32(x) => f(x, false),
        FSrc::Mem64(x) => f(x, true),
        FSrc::F64(x, y) => {
            f(x, false);
            f(y, false)
        }
    };
    let sdsrc = |s: &SdSrc, f: &mut dyn FnMut(V, bool)| match *s {
        SdSrc::Xmm(_) => {}
        SdSrc::I32(x) | SdSrc::F32(x) => f(x, false),
        SdSrc::Mem(x, y) => {
            f(x, false);
            f(y, false)
        }
    };
    let target = |t: &Target, f: &mut dyn FnMut(V, bool)| match t {
        Target::Block(e) => {
            e.args.iter().for_each(|&a| f(a, false));
            if let Some(p) = &e.poll {
                f(p.pc, false);
                p.state.iter().for_each(|&a| f(a, false));
            }
        }
        Target::Out(x) => {
            f(x.pc, false);
            x.state.iter().for_each(|&a| f(a, false));
        }
    };
    match op {
        Op::Param(_)
        | Op::Const(_)
        | Op::LoadState(_)
        | Op::Fence
        | Op::Count(_)
        | Op::Spin(_)
        | Op::Barrier
        | Op::Rdtsc
        | Op::LoadSlot(_) => {}
        Op::StoreState(_, x)
        | Op::Eqz(x)
        | Op::Popcnt(x)
        | Op::F32ToI32(x)
        | Op::F32ToI32Near(x)
        | Op::I32ToF32(x)
        | Op::F32Sqrt(x)
        | Op::Ldmxcsr(x)
        | Op::InRanges(x, _)
        | Op::PortIn(x)
        | Op::CmpXchg8Hi(x)
        | Op::RdtscHi(x)
        | Op::BcdHi(x)
        | Op::RtF32(_, x)
        | Op::StoreSlot(_, x)
        | Op::PackedLane { of: x, .. } => f(*x, false),
        Op::Bin(_, x, y) => {
            f(*x, false);
            f(*y, false)
        }
        Op::Select(c, x, y) => {
            f(*c, false);
            f(*x, false);
            f(*y, false)
        }
        Op::Div { hi, lo, d, .. } => {
            f(*hi, false);
            f(*lo, false);
            f(*d, false)
        }
        Op::MaskMov { addr, val, mask } => {
            f(*addr, true);
            f(*val, false);
            f(*mask, false)
        }
        Op::Swap { addr, val, .. } | Op::Locked { addr, val, .. } => {
            f(*addr, true);
            f(*val, false)
        }
        Op::CmpXchg {
            addr, expect, new, ..
        } => {
            f(*addr, true);
            f(*expect, false);
            f(*new, false)
        }
        Op::CmpXchg8 {
            addr, expect, new, ..
        } => {
            f(*addr, true);
            expect.iter().chain(new).for_each(|&v| f(v, false))
        }
        Op::Bcd { eax, flags, .. } => {
            f(*eax, false);
            f(*flags, false)
        }
        Op::FpuImage(_, addr) | Op::Load128(addr) | Op::Load64(addr) => f(*addr, true),
        Op::Load { addr, .. } => f(*addr, true),
        Op::Store { addr, val, .. } => {
            f(*addr, true);
            f(*val, false)
        }
        Op::Store64(addr, lanes) => {
            f(*addr, true);
            lanes.iter().for_each(|&v| f(v, false))
        }
        Op::Store128(addr, lanes) => {
            f(*addr, true);
            lanes.iter().for_each(|&v| f(v, false))
        }
        Op::Packed { a, b, .. } => a.iter().chain(b).for_each(|&v| f(v, false)),
        Op::FCmp64(_, v) => v.iter().for_each(|&v| f(v, false)),
        Op::DivError { bad, y, state, .. } => {
            f(*bad, false);
            f(*y, false);
            state.iter().for_each(|&a| f(a, false))
        }
        Op::RepStr { state, .. } | Op::Fallback { state, .. } => {
            state.iter().for_each(|&a| f(a, false))
        }
        Op::Ext { target: t, state } => {
            f(*t, false);
            state.iter().for_each(|&a| f(a, false))
        }
        Op::X87(x) => match x {
            X87::PushF32(v) | X87::PushI32(v) | X87::Cmov(v, _) => f(*v, false),
            X87::LoadF64(v) | X87::StoreF64(v) => f(*v, true),
            X87::PushF64(a, b) | X87::PushI64(a, b) => {
                f(*a, false);
                f(*b, false)
            }
            X87::PushF80(a, b, c) => {
                f(*a, false);
                f(*b, false);
                f(*c, false)
            }
            X87::Arith(_, _, s) | X87::Com(s) => fsrc(s, &mut f),
            X87::PushSt(_)
            | X87::SetSt(_)
            | X87::Pop
            | X87::St0F32
            | X87::St0Lo
            | X87::St0Hi
            | X87::Patan
            | X87::Rt(_)
            | X87::Xch(_)
            | X87::St0I16
            | X87::St0I32
            | X87::St0I64Lo
            | X87::St0I64Hi
            | X87::Un(_)
            | X87::Xam
            | X87::Prem(_)
            | X87::Comi(_) => {}
        },
        Op::Sd(x) => match x {
            Sd::Arith(_, _, s) | Sd::ArithHi(_, _, s) | Sd::Cmp(_, s) => sdsrc(s, &mut f),
            Sd::ToI32(s, _) | Sd::ToF32(s) => sdsrc(s, &mut f),
        },
        Op::BrIf(c, t) => {
            f(*c, false);
            target(t, &mut f)
        }
        Op::Br(t) => target(t, &mut f),
        Op::Call(c) => {
            f(c.exit.pc, false);
            c.exit.state.iter().for_each(|&a| f(a, false))
        }
    }
}

/// What one walk of a block's ops found.
#[derive(Default)]
struct Found {
    /// In-region edges: the block and the state it gets.
    edges: Vec<(usize, State)>,
    /// Normal returns: the registers after the return (esp included), and which of them the
    /// function loaded from its frame.
    rets: Vec<([Av; 8], u8)>,
    /// Ways out the summary can't account for, by op index.
    lost: Vec<(usize, Why)>,
    may_write: u8,
    reads: u8,
    counts: Counts,
    sites: Vec<Site>,
    /// Per site: the block a call continues in.
    conts: Vec<Option<usize>>,
    escape: Option<Escape>,
    flags_read: u32,
    flags_side: u32,
    flags_pass: u32,
    /// A chunk of a split function: the bits that reach a jump to a sibling chunk, and where
    /// those jumps go.
    flags_sibling: u32,
    siblings: Vec<u32>,
    flags_why: Option<Why>,
    /// The block has a way out that may be a return, or goes on in code nothing is known of
    /// (anything but a trap, a gap, a guard, an unwind).
    leaves: bool,
}

/// What happens to incoming flag bits.
#[derive(Clone, Copy)]
enum FlagUse {
    Read,
    Side,
    Pass,
    Sibling,
}

impl Found {
    fn flag_use(&mut self, how: FlagUse, bits: u32, why: Why) {
        match how {
            FlagUse::Read => self.flags_read |= bits,
            FlagUse::Side => self.flags_side |= bits,
            FlagUse::Pass => self.flags_pass |= bits,
            FlagUse::Sibling => self.flags_sibling |= bits,
        }
        if bits & ARITH != 0 {
            self.flags_why.get_or_insert(why);
        }
    }

    fn escapes(&mut self, how: Escape) {
        self.counts.escapes += 1;
        self.escape.get_or_insert(how);
    }
}

/// A callee as a walk sees it.
#[derive(Clone, Copy)]
enum Callee {
    /// No lowered function has its primary entry there.
    None,
    Sum(Summary),
}

struct Walk<'a> {
    r: &'a Region,
    opt: Options,
    callee: &'a dyn Fn(u32) -> Callee,
    outside: Outside<'a>,
}

/// The incoming flag bits a value may hold: bit `b` of the word is the value's bit
/// `b - shift`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Taint {
    bits: u32,
    shift: i8,
}

impl Taint {
    const NONE: Taint = Taint { bits: 0, shift: 0 };

    fn word(bits: u32) -> Taint {
        Taint { bits, shift: 0 }
    }

    /// What a mask of the value keeps.
    fn and(self, mask: u32) -> Taint {
        let mut bits = 0;
        for b in 0..32i8 {
            let at = b - self.shift;
            if self.bits & (1 << b) != 0 && (0..32).contains(&at) && mask & (1 << at) != 0 {
                bits |= 1 << b;
            }
        }
        Taint {
            bits,
            shift: self.shift,
        }
    }

    /// The value moved `by` places down (up when negative); bits that fall off are gone.
    fn down(self, by: i8) -> Taint {
        Taint {
            bits: self.bits,
            shift: self.shift.saturating_add(by),
        }
        .and(!0)
    }

    /// Two values or'd, xor'd or chosen between: both sets, when the bits are in the same
    /// places.
    fn with(self, o: Taint) -> Option<Taint> {
        match (self.bits, o.bits) {
            (0, _) => Some(o),
            (_, 0) => Some(self),
            _ if self.shift == o.shift => Some(Taint {
                bits: self.bits | o.bits,
                shift: self.shift,
            }),
            _ => None,
        }
    }
}

/// A block's values so far, and which of them came through a load from the frame.
struct Vals {
    av: Vec<Av>,
    via: Vec<bool>,
    /// The incoming flag bits a value may still hold.
    ft: Vec<Taint>,
}

impl Vals {
    fn at(&self, v: V) -> Av {
        self.av
            .get(v as usize)
            .copied()
            .unwrap_or(Av::Unknown(Why::Computed))
    }

    fn through(&self, v: V) -> bool {
        self.via.get(v as usize).copied().unwrap_or(false)
    }

    fn taint(&self, v: V) -> Taint {
        self.ft.get(v as usize).copied().unwrap_or(Taint::NONE)
    }

    fn bits(&self, v: V) -> u32 {
        self.taint(v).bits
    }

    /// The incoming flag bits in a state's flags word, and those in its registers (or out of
    /// their places in the word).
    fn flag_state(&self, args: &[V; NP]) -> (u32, u32) {
        let regs = args.iter().take(8).fold(0, |m, &a| m | self.bits(a));
        match self.taint(args[P_FLAGS as usize]) {
            Taint { bits, shift: 0 } => (bits, regs),
            t => (0, regs | t.bits),
        }
    }

    fn state(&self, args: &[V; NP]) -> ([Av; 8], u8) {
        let mut via = 0;
        for (k, &a) in args.iter().take(8).enumerate() {
            via |= (self.through(a) as u8) << k;
        }
        (std::array::from_fn(|k| self.at(args[k])), via)
    }
}

/// Registers that hold another value than their own entry value.
fn written(regs: &[Av; 8]) -> u8 {
    let mut m = 0;
    for (k, r) in regs.iter().enumerate() {
        if k != ESP && *r != Av::Entry(k as u8, 0) {
            m |= 1 << k;
        }
    }
    m
}

/// The registers after a callee that keeps `kept` returned normally (esp is the caller's).
fn after_call(regs: &[Av; 8], kept: u8, why: impl Fn(u8) -> Why) -> [Av; 8] {
    std::array::from_fn(|k| {
        if kept & (1 << k) != 0 {
            regs[k]
        } else {
            Av::Unknown(why(k as u8))
        }
    })
}

fn read_bit(v: Av) -> u8 {
    match v {
        Av::Entry(k, _) if k as usize != ESP => 1 << k,
        _ => 0,
    }
}

/// The entry values a callee that reads `reads` uses.
fn passed(regs: &[Av; 8], reads: u8) -> u8 {
    let mut m = 0;
    for (k, r) in regs.iter().enumerate() {
        if reads & (1 << k) != 0 {
            m |= read_bit(*r);
        }
    }
    m
}

/// The entry values a return hands the caller in another register than their own.
fn returned(regs: &[Av; 8]) -> u8 {
    let mut m = 0;
    for (k, r) in regs.iter().enumerate() {
        if k != ESP && *r != Av::Entry(k as u8, 0) {
            m |= read_bit(*r);
        }
    }
    m
}

impl Walk<'_> {
    /// Runs block `bi` from the state `input`.
    fn block(&self, bi: usize, input: &State) -> Found {
        let ops = &self.r.blocks[bi].ops;
        let mode = self.opt.mode;
        let mut out = Found::default();
        let mut vals = Vals {
            av: Vec::with_capacity(ops.len()),
            via: Vec::with_capacity(ops.len()),
            ft: Vec::with_capacity(ops.len()),
        };
        let mut mem = input.mem.clone();
        // The `bad` of the block's last DivError; the registers at its last RepStr.
        let mut div_bad: Option<V> = None;
        let mut rep: Option<[Av; 8]> = None;
        // The incoming bits in the flags word the block's last helper (divide error, rep) got.
        let mut helper_flags: Option<u32> = None;
        for (i, op) in ops.iter().enumerate() {
            let a = |v: V| vals.at(v);
            if let Some((addr, store)) = access(op) {
                let c = &mut out.counts;
                if store { &mut c.stores } else { &mut c.loads }.count(a(addr));
            }
            // The op only hands its inputs on: no use of an entry value, no stack address
            // going anywhere new.
            let mut forwards = false;
            let mut via = false;
            let val = match op {
                Op::Param(k) => {
                    via = (*k as usize) < 8 && input.via & (1 << k) != 0;
                    match input.regs.get(*k as usize) {
                        Some(&r) => r,
                        None => Av::Unknown(Why::Flags),
                    }
                }
                Op::Const(c) => Av::Const(*c),
                // esi, edi and ecx as a rep movs/stos left them: still stack addresses if they
                // were.
                Op::LoadState(off) => match rep.and_then(|s| s.get((*off / 4) as usize).copied()) {
                    Some(was) if *off < 32 => was.lose(Why::State),
                    _ => Av::Unknown(Why::State),
                },
                Op::Bin(b @ (Bin::Add | Bin::Sub), x, y) => {
                    let add = *b == Bin::Add;
                    let (p, q) = (a(*x), a(*y));
                    let v = match (p, q) {
                        (Av::Entry(k, d), Av::Const(c)) => Av::Entry(
                            k,
                            if add {
                                d.wrapping_add(c as i32)
                            } else {
                                d.wrapping_sub(c as i32)
                            },
                        ),
                        (Av::Const(c), Av::Entry(k, d)) if add => {
                            Av::Entry(k, d.wrapping_add(c as i32))
                        }
                        (Av::Const(p), Av::Const(q)) => Av::Const(if add {
                            p.wrapping_add(q)
                        } else {
                            p.wrapping_sub(q)
                        }),
                        (Av::Entry(k, p), Av::Entry(j, q)) if !add && k == j => {
                            Av::Const(p.wrapping_sub(q) as u32)
                        }
                        // A stack address moved by something that isn't a constant.
                        _ if p.stacky() && !(q.stacky() && !add) => {
                            Av::Stack(p.why().unwrap_or(Why::EspDynamic))
                        }
                        _ if q.stacky() && add => Av::Stack(q.why().unwrap_or(Why::EspDynamic)),
                        // The distance between two addresses is no address.
                        _ => Av::Unknown(p.why().or(q.why()).unwrap_or(Why::Computed)),
                    };
                    forwards = matches!(v, Av::Entry(..) | Av::Const(_));
                    via = vals.through(*x) || vals.through(*y);
                    v
                }
                Op::Bin(b, x, y) => {
                    let (p, q) = (a(*x), a(*y));
                    let stack = p.stacky() || q.stacky();
                    let compare = matches!(
                        b,
                        Bin::Eq
                            | Bin::Ne
                            | Bin::LtU
                            | Bin::LtS
                            | Bin::LeU
                            | Bin::LeS
                            | Bin::GtU
                            | Bin::GtS
                            | Bin::GeU
                            | Bin::GeS
                    );
                    // At most eight bits of an address are no address: a comparison, a small
                    // mask, a shift that leaves the top byte (the flags of `add esp, 8`).
                    let few = compare
                        || match (b, p, q) {
                            (Bin::And, _, Av::Const(c)) | (Bin::And, Av::Const(c), _) => {
                                c.count_ones() <= 8
                            }
                            (Bin::ShrU | Bin::ShrS, _, Av::Const(c)) => (24..32).contains(&c),
                            _ => false,
                        };
                    let why = p.why().or(q.why()).unwrap_or(Why::Computed);
                    if !stack || few {
                        Av::Unknown(why)
                    } else if *b == Bin::And {
                        Av::Stack(Why::AndEsp)
                    } else {
                        // Still an address for all the analysis knows (`or`, `xor`, a product).
                        Av::Stack(why)
                    }
                }
                Op::Select(c, x, y) => {
                    let (p, q) = (a(*x), a(*y));
                    let div = div_bad == Some(*c)
                        && matches!(ops.get(*x as usize), Some(Op::LoadState(_)));
                    if div && self.opt.div_side {
                        forwards = true;
                        via = vals.through(*y);
                        q
                    } else if div {
                        forwards = true;
                        q.lose(Why::DivideError)
                    } else if p == q && p.why().is_none() {
                        forwards = true;
                        via = vals.through(*x) || vals.through(*y);
                        p
                    } else {
                        // One of the two.
                        let why = p.why().or(q.why()).unwrap_or(Why::Computed);
                        if p.stacky() || q.stacky() {
                            Av::Stack(why)
                        } else {
                            Av::Unknown(why)
                        }
                    }
                }
                Op::Load { size, addr, .. } => {
                    let slot = a(*addr)
                        .frame()
                        .filter(|_| *size == 4 && mode == Mode::Private)
                        .and_then(|d| mem.iter().find(|s| s.0 == d).map(|s| s.1));
                    via = slot.is_some();
                    slot.unwrap_or(Av::Unknown(Why::Memory))
                }
                Op::Store { size, addr, val } => {
                    let (to, v) = (a(*addr), a(*val));
                    if v.stacky() {
                        out.escapes(Escape::Stored);
                    }
                    mem_write(mode, &mut mem, to, Some(*size as i32));
                    if let (Some(d), 4, Mode::Private) = (to.frame(), *size, mode) {
                        // The slot holds the value; reading it back hands the value on.
                        if v.why().is_none() {
                            mem.push((d, v));
                        }
                        forwards = true;
                    }
                    Av::Unknown(Why::Computed)
                }
                Op::Store64(addr, _) | Op::X87(X87::StoreF64(addr)) => {
                    mem_write(mode, &mut mem, a(*addr), Some(8));
                    Av::Unknown(Why::Computed)
                }
                Op::Store128(addr, _) => {
                    mem_write(mode, &mut mem, a(*addr), Some(16));
                    Av::Unknown(Why::Computed)
                }
                // Up to 16 bytes, by the mask.
                Op::MaskMov { addr, .. } => {
                    mem_write(mode, &mut mem, a(*addr), Some(16));
                    Av::Unknown(Why::Computed)
                }
                Op::Swap { size, addr, .. }
                | Op::Locked { size, addr, .. }
                | Op::CmpXchg { size, addr, .. } => {
                    mem_write(mode, &mut mem, a(*addr), Some(*size as i32));
                    Av::Unknown(Why::Memory)
                }
                Op::CmpXchg8 { addr, .. } => {
                    mem_write(mode, &mut mem, a(*addr), Some(8));
                    Av::Unknown(Why::Memory)
                }
                // An image's size depends on its kind: not bounded here.
                Op::FpuImage(_, addr) => {
                    mem_write(mode, &mut mem, a(*addr), None);
                    Av::Unknown(Why::Computed)
                }
                // Through edi, any length, up or down.
                Op::RepStr { state, .. } => {
                    let (s, _) = vals.state(state);
                    out.may_write |= written(&s);
                    mem_write(mode, &mut mem, s[EDI], None);
                    rep = Some(s);
                    Av::Unknown(Why::Computed)
                }
                Op::DivError { bad, state, .. } => {
                    out.counts.div_errors += 1;
                    out.may_write |= written(&vals.state(state).0);
                    div_bad = Some(*bad);
                    if !self.opt.div_side {
                        // The handler ran on this stack.
                        mem.clear();
                    }
                    Av::Unknown(Why::Computed)
                }
                Op::StoreState(off, _) if *off < 4 * 8 || *off == S_FLAGS => {
                    out.lost.push((i, Why::NotTc));
                    Av::Unknown(Why::Computed)
                }
                Op::Fallback { .. } | Op::Ext { .. } => {
                    out.lost.push((i, Why::NotTc));
                    mem.clear();
                    Av::Unknown(Why::Computed)
                }
                Op::Load64(_) | Op::Load128(_) | Op::X87(X87::LoadF64(_)) => {
                    Av::Unknown(Why::Memory)
                }
                Op::StoreState(..)
                | Op::InRanges(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::F32ToI32(_)
                | Op::F32ToI32Near(_)
                | Op::Fence
                | Op::Count(_)
                | Op::PortIn(_)
                | Op::CmpXchg8Hi(_)
                | Op::I32ToF32(_)
                | Op::Div { .. }
                | Op::X87(_)
                | Op::Sd(_)
                | Op::Spin(_)
                | Op::Barrier
                | Op::Rdtsc
                | Op::RdtscHi(_)
                | Op::Bcd { .. }
                | Op::BcdHi(_)
                | Op::RtF32(..)
                | Op::F32Sqrt(_)
                | Op::Ldmxcsr(_)
                | Op::Packed { .. }
                | Op::PackedLane { .. }
                | Op::FCmp64(..)
                | Op::LoadSlot(_)
                | Op::StoreSlot(..) => Av::Unknown(Why::Computed),
                Op::BrIf(_, t) | Op::Br(t) => {
                    self.target(t, i, ops, &vals, &mem, &mut out);
                    Av::Unknown(Why::Computed)
                }
                Op::Call(c) => {
                    self.call(c, i, &vals, &mem, &mut out);
                    Av::Unknown(Why::Computed)
                }
            };
            // Reads: a use of a value that still is some register's entry value plus a
            // constant, by an op that doesn't just hand it on. Edges, exits and calls account
            // for their state themselves (`target`, `call`). The same uses expose a stack
            // address, except as the address of a load or store, or in a comparison (the
            // ops above that count their own).
            match op {
                Op::Br(_) | Op::Call(_) => {}
                Op::BrIf(c, _) => out.reads |= read_bit(a(*c)),
                Op::DivError { y, .. } => out.reads |= read_bit(a(*y)),
                Op::RepStr { movs, .. } => {
                    // ecx, edi, and eax (stos) or esi (movs).
                    let s = rep.unwrap_or([Av::Unknown(Why::Computed); 8]);
                    out.reads |= read_bit(s[1]) | read_bit(s[EDI]);
                    out.reads |= read_bit(if *movs { s[ESI] } else { s[0] });
                }
                _ if forwards => {}
                _ => {
                    let own = matches!(
                        op,
                        Op::Bin(..)
                            | Op::Select(..)
                            | Op::Store { .. }
                            | Op::Eqz(_)
                            | Op::InRanges(..)
                    );
                    let (mut reads, mut exposed) = (0, false);
                    inputs(op, |v, addr| {
                        reads |= read_bit(a(v));
                        exposed |= !addr && !own && a(v).stacky();
                    });
                    out.reads |= reads;
                    if exposed {
                        out.escapes(Escape::Computed);
                    }
                }
            }
            // The incoming flags: the word through the ops that keep its bits apart (masks,
            // shifts by a constant, or, xor, select); any other use reads the bits the value
            // holds. Edges, exits and calls account for their state themselves.
            let t = |v: V| vals.taint(v);
            let mut read = |bits: u32| out.flag_use(FlagUse::Read, bits, Why::FlagRead);
            let ft = match op {
                Op::Param(P_FLAGS) => Taint::word(input.flags),
                // After a helper: the word it was handed. Otherwise (a host step) taken as the
                // incoming word still.
                Op::LoadState(S_FLAGS) => Taint::word(helper_flags.unwrap_or(FLAGS_IN)),
                Op::Bin(b @ (Bin::And | Bin::Or | Bin::Xor), x, y) => match (b, a(*x), a(*y)) {
                    (Bin::And, _, Av::Const(c)) => t(*x).and(c),
                    (Bin::And, Av::Const(c), _) => t(*y).and(c),
                    // Any other mask keeps each bit in its place too: the carry out of
                    // `adc eax, 0` is the carry in where the sum wraps, a shift by cl of zero
                    // leaves the word as it was.
                    _ => t(*x).with(t(*y)).unwrap_or_else(|| {
                        read(t(*x).bits | t(*y).bits);
                        Taint::NONE
                    }),
                },
                Op::Bin(b @ (Bin::Shl | Bin::ShrU | Bin::ShrS), x, y) => match a(*y) {
                    // An arithmetic shift of a value with a bit at the top spreads it.
                    Av::Const(c)
                        if c < 32 && !(*b == Bin::ShrS && t(*x).and(1 << 31).bits != 0) =>
                    {
                        t(*x).down(if *b == Bin::Shl { -(c as i8) } else { c as i8 })
                    }
                    _ => {
                        read(t(*x).bits | t(*y).bits);
                        Taint::NONE
                    }
                },
                Op::Select(c, x, y) => {
                    read(t(*c).bits);
                    t(*x).with(t(*y)).unwrap_or_else(|| {
                        read(t(*x).bits | t(*y).bits);
                        Taint::NONE
                    })
                }
                Op::Br(_) | Op::Call(_) => Taint::NONE,
                Op::BrIf(c, _) => {
                    read(t(*c).bits);
                    Taint::NONE
                }
                // The helper steps by DF; the block reloads esi, edi and ecx only.
                Op::RepStr { state, .. } => {
                    let (word, regs) = vals.flag_state(state);
                    read(regs | word & DF);
                    helper_flags = Some(word);
                    Taint::NONE
                }
                // The handler's context has the flags as they are.
                Op::DivError { bad, y, state, .. } => {
                    let (word, regs) = vals.flag_state(state);
                    read(regs | t(*bad).bits | t(*y).bits);
                    if self.opt.fault_flags {
                        out.flag_use(FlagUse::Side, word, Why::SideExit);
                    }
                    helper_flags = Some(word);
                    Taint::NONE
                }
                // aaa and aas read AF alone (not followed) and keep OF SF ZF PF; daa and das read
                // CF too and keep OF (runtime ops/bcd.rs).
                Op::Bcd { op, eax, flags, .. } => {
                    let word = t(*flags);
                    let decimal = matches!(*op, runtime::BCD_DAA | runtime::BCD_DAS);
                    read(t(*eax).bits);
                    read(match (word.shift, decimal) {
                        (0, false) => 0,
                        (0, true) => word.bits & 1,
                        _ => word.bits,
                    });
                    Taint::NONE
                }
                Op::BcdHi(x) => match ops.get(*x as usize) {
                    Some(Op::Bcd { op, flags, .. }) if t(*flags).shift == 0 => {
                        let decimal = matches!(*op, runtime::BCD_DAA | runtime::BCD_DAS);
                        // CF; PF ZF SF.
                        t(*flags).and(if decimal { !0xc5 } else { !1 })
                    }
                    _ => Taint::NONE,
                },
                _ => {
                    let mut m = 0;
                    inputs(op, |v, _| m |= t(v).bits);
                    read(m);
                    Taint::NONE
                }
            };
            vals.av.push(val);
            vals.via.push(via);
            vals.ft.push(ft);
        }
        out
    }

    /// A `ret` that pops the return address the function was entered with: the 4-byte load at
    /// the entry esp (with esp unknown there, any 4-byte load).
    fn own_return(x: &Exit, ops: &[Op], vals: &Vals) -> bool {
        let Some(Op::Load { size: 4, addr, .. }) = ops.get(x.pc as usize) else {
            return false;
        };
        match vals.at(*addr) {
            Av::Entry(k, 0) => k as usize == ESP,
            Av::Unknown(_) | Av::Stack(_) => vals.at(x.state[ESP]).why().is_some(),
            _ => false,
        }
    }

    /// The incoming flags at a way out of the region.
    fn exit_flags(&self, x: &Exit, ops: &[Op], vals: &Vals, out: &mut Found) {
        let (word, regs) = vals.flag_state(&x.state);
        out.flag_use(FlagUse::Read, regs | vals.bits(x.pc), Why::FlagRead);
        // A Windows function at the end of the jump: what it is said to read.
        let said = (self.outside)(x.at).unwrap_or(FLAGS_IN);
        match x.kind {
            // A chunk of a split function: a `ret` with a constant address is the jump to a
            // sibling chunk (front.rs `Formed::with_siblings`); any other is taken for the
            // function's return (esp isn't the function's entry esp in a chunk).
            EXIT_RET if self.r.split => match vals.at(x.pc) {
                Av::Const(t) => {
                    out.flag_use(FlagUse::Sibling, word, Why::Split);
                    out.siblings.push(t);
                }
                _ => out.flag_use(FlagUse::Pass, word, Why::FlagReturned),
            },
            EXIT_JUMP | EXIT_NEXT if self.r.split => out.flag_use(FlagUse::Read, word, Why::Split),
            EXIT_RET if Self::own_return(x, ops, vals) => {
                out.flag_use(FlagUse::Pass, word, Why::FlagReturned)
            }
            EXIT_RET => out.flag_use(FlagUse::Read, word, Why::RetElsewhere),
            EXIT_JUMP | EXIT_NEXT => match vals.at(x.pc) {
                Av::Const(t) => match (self.callee)(t) {
                    Callee::Sum(s) => {
                        out.flag_use(FlagUse::Read, word & s.flags_read, Why::CalleeFlags(t));
                        out.flag_use(FlagUse::Side, word & s.flags_side, Why::CalleeFlags(t));
                        out.flag_use(FlagUse::Pass, word & s.flags_pass, Why::CalleeFlags(t));
                    }
                    Callee::None => {
                        out.flag_use(FlagUse::Read, word & said, Why::TailNotLowered(t))
                    }
                },
                _ if self.opt.table_side && Self::table_default(ops, x.pc) => {}
                _ if self.opt.pointer_tails
                    && (self.outside)(x.at).is_none()
                    && vals.at(x.state[ESP]) == Av::Entry(ESP as u8, 0) =>
                {
                    let [read, side, pass] = self.opt.pointer;
                    out.flag_use(FlagUse::Read, word & read, Why::IndirectJump);
                    out.flag_use(FlagUse::Side, word & side, Why::IndirectJump);
                    out.flag_use(FlagUse::Pass, word & pass, Why::IndirectJump);
                }
                _ => out.flag_use(FlagUse::Read, word & said, Why::IndirectJump),
            },
            EXIT_TRAP => {
                let seen = (self.outside)(x.at).unwrap_or(FLAGS_IN);
                out.flag_use(FlagUse::Side, word & seen, Why::SideExit)
            }
            EXIT_GAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY => {
                out.flag_use(FlagUse::Side, word, Why::SideExit)
            }
            _ => out.flag_use(FlagUse::Read, word, Why::NotTc),
        }
    }

    fn target(&self, t: &Target, i: usize, ops: &[Op], vals: &Vals, mem: &Mem, out: &mut Found) {
        match t {
            Target::Block(e) => {
                let (regs, via) = vals.state(&e.args);
                out.may_write |= written(&regs);
                let (flags, in_regs) = vals.flag_state(&e.args);
                out.flag_use(FlagUse::Read, in_regs, Why::FlagRead);
                // A poll comes back to the edge's target with the state as it left: no use of
                // the flags beyond what the target makes of them.
                out.counts.side_poll += e.poll.is_some() as u32;
                out.edges.push((
                    e.to as usize,
                    State {
                        regs,
                        via,
                        flags,
                        mem: mem.clone(),
                    },
                ));
            }
            Target::Out(x) => self.exit(x, i, ops, vals, out),
        }
    }

    /// The exit is a jump table's arm for an address that isn't in the table: its block
    /// branched on the same address being one of the table's (front.rs `End::JmpInd`).
    fn table_default(ops: &[Op], pc: V) -> bool {
        ops.iter().any(|op| {
            let Op::BrIf(c, Target::Block(_)) = op else {
                return false;
            };
            matches!(ops.get(*c as usize), Some(Op::Bin(Bin::Eq, x, k))
                if *x == pc && matches!(ops.get(*k as usize), Some(Op::Const(_))))
        })
    }

    fn exit(&self, x: &Exit, i: usize, ops: &[Op], vals: &Vals, out: &mut Found) {
        self.exit_flags(x, ops, vals, out);
        out.leaves |= !matches!(
            x.kind,
            EXIT_TRAP | EXIT_GAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY
        );
        let (regs, via) = vals.state(&x.state);
        let pc = vals.at(x.pc);
        let jump = |target| Site {
            at: x.at,
            kind: SiteKind::Jump,
            target,
            reached: true,
            esp_known: regs[ESP].frame().is_some(),
            flags_dead: false,
            flags_carry_only: false,
            cont: None,
            after: [0; 3],
            outside: (self.outside)(x.at),
        };
        match x.kind {
            EXIT_RET | EXIT_JUMP | EXIT_NEXT if self.r.split => out.lost.push((i, Why::Split)),
            EXIT_RET => {
                out.counts.rets += 1;
                out.may_write |= written(&regs);
                // The address popped has to be the one the function was entered with: the
                // 4-byte load at the entry esp. With esp unknown there, the return counts as
                // one, and the cleanup is unknown for esp's reason.
                let from = match ops.get(x.pc as usize) {
                    Some(Op::Load { size: 4, addr, .. }) => Some(vals.at(*addr)),
                    _ => None,
                };
                if let Some(from) = from {
                    out.counts.ret_loads += 1;
                    out.counts.ret_loads_frame += from.frame().is_some() as u32;
                }
                match from {
                    Some(Av::Entry(k, 0)) if k as usize == ESP => out.counts.rets_own += 1,
                    Some(Av::Unknown(_) | Av::Stack(_)) if regs[ESP].why().is_some() => {}
                    _ => {
                        out.counts.rets_elsewhere += 1;
                        out.lost.push((i, Why::RetElsewhere));
                        return;
                    }
                }
                out.reads |= returned(&regs);
                out.rets.push((regs, via));
            }
            EXIT_JUMP | EXIT_NEXT => {
                out.reads |= read_bit(pc);
                let Av::Const(t) = pc else {
                    if self.opt.table_side && Self::table_default(ops, x.pc) {
                        out.counts.side_table += 1;
                    } else {
                        out.sites.push(jump(None));
                        out.conts.push(None);
                        out.lost.push((i, Why::IndirectJump));
                    }
                    return;
                };
                out.counts.tails += 1;
                out.sites.push(jump(Some(t)));
                out.conts.push(None);
                out.may_write |= written(&regs);
                let Callee::Sum(s) = (self.callee)(t) else {
                    out.lost.push((i, Why::TailNotLowered(t)));
                    return;
                };
                out.may_write |= s.may_write;
                out.reads |= passed(&regs, s.reads);
                // The jump pushes nothing: the target returns for this function.
                let esp = match (regs[ESP], s.cleanup) {
                    (_, Cleanup::NoReturn) => return,
                    (Av::Unknown(w) | Av::Stack(w), _) => Av::Stack(w),
                    (_, Cleanup::Unknown(_)) => Av::Stack(Why::CalleeCleanup(t)),
                    (Av::Entry(k, d), Cleanup::Known(n)) => {
                        Av::Entry(k, d.wrapping_add(4).wrapping_add(n))
                    }
                    (Av::Const(c), Cleanup::Known(n)) => {
                        Av::Const(c.wrapping_add(4).wrapping_add(n as u32))
                    }
                };
                let kept = s.kept | if self.opt.callee_keeps { SAVED } else { 0 };
                let mut after = after_call(&regs, kept, |k| Why::CalleeWrites(t, k));
                after[ESP] = esp;
                out.reads |= returned(&after);
                out.rets.push((after, via));
            }
            EXIT_TRAP => out.counts.side_trap += 1,
            EXIT_GAP => out.counts.side_gap += 1,
            EXIT_GUARD => out.counts.side_guard += 1,
            EXIT_UNWIND | EXIT_ENTRY => out.counts.side_other += 1,
            // The JIT's kinds (EXIT_CALL, EXIT_FLOW, its polls and notes).
            _ => out.lost.push((i, Why::NotTc)),
        }
    }

    fn call(&self, c: &Call, i: usize, vals: &Vals, mem: &Mem, out: &mut Found) {
        let (regs, via) = vals.state(&c.exit.state);
        let pc = vals.at(c.exit.pc);
        let target = match pc {
            Av::Const(t) => Some(t),
            _ => None,
        };
        out.sites.push(Site {
            at: c.exit.at,
            kind: SiteKind::Call,
            target,
            reached: true,
            esp_known: regs[ESP].frame().is_some(),
            flags_dead: c.flags_dead,
            flags_carry_only: c.flags_carry_only,
            cont: c
                .cont
                .and_then(|b| self.r.blocks.get(b as usize).map(|b| b.pc)),
            // Until the function's blocks are solved (`function`).
            after: [FLAGS_IN, 0, 0],
            outside: (self.outside)(c.exit.at),
        });
        out.conts.push(c.cont.map(|b| b as usize));
        out.may_write |= written(&regs);
        out.reads |= read_bit(pc);
        // The callee's summary, and why everything is unknown after it when it has none.
        let (mut s, unknown): (Summary, Option<Why>) = match target {
            None => {
                out.counts.calls_indirect += 1;
                let mut s = Summary::unknown(Why::IndirectCall);
                [s.flags_read, s.flags_side, s.flags_pass] = self.opt.pointer;
                (s, Some(Why::IndirectCall))
            }
            Some(t) => {
                out.counts.calls_direct += 1;
                match (self.callee)(t) {
                    Callee::None => (
                        Summary::unknown(Why::CallNotLowered(t)),
                        Some(Why::CallNotLowered(t)),
                    ),
                    Callee::Sum(s) => (s, None),
                }
            }
        };
        // A Windows function: it reads what it is said to, and returns none of them.
        if let (Some(said), Some(_)) = ((self.outside)(c.exit.at), unknown) {
            [s.flags_read, s.flags_side, s.flags_pass] = [said & FLAGS_IN, 0, 0];
        }
        out.may_write |= s.may_write;
        out.reads |= passed(&regs, s.reads);
        // The incoming flags the callee gets: what it reads of them, and what it returns with.
        let (word, in_regs) = vals.flag_state(&c.exit.state);
        let flags_why = unknown.unwrap_or(Why::CalleeFlags(target.unwrap_or(0)));
        out.flag_use(FlagUse::Read, in_regs | vals.bits(c.exit.pc), Why::FlagRead);
        out.flag_use(FlagUse::Read, word & s.flags_read, flags_why);
        out.flag_use(FlagUse::Side, word & s.flags_side, flags_why);
        // A stack address in a register the callee may read. A callee nothing is known of is
        // taken to read eax, ecx and edx (register arguments), not the ones it has to keep.
        let reads = if unknown.is_some() { SCRATCH } else { s.reads };
        if (0..8).any(|k| k != ESP && reads & (1 << k) != 0 && regs[k].stacky()) {
            out.escapes(Escape::Passed);
        }
        if s.cleanup == Cleanup::NoReturn {
            return;
        }
        let t = target.unwrap_or(0);
        let Some(cont) = c.cont else {
            // On at the return address by dispatch: out of the function, or in a sibling chunk.
            out.leaves = true;
            if self.r.split {
                out.flag_use(FlagUse::Sibling, word & s.flags_pass, flags_why);
                out.siblings.push(c.exit.next);
            } else {
                out.flag_use(FlagUse::Read, word & s.flags_pass, flags_why);
            }
            out.lost.push((
                i,
                if self.r.split {
                    Why::Split
                } else {
                    Why::CallNoCont
                },
            ));
            return;
        };
        let kept = s.kept | if self.opt.callee_keeps { SAVED } else { 0 };
        let mut after = after_call(&regs, kept, |k| unknown.unwrap_or(Why::CalleeWrites(t, k)));
        // The host pushes the return address; the callee pops it and its cleanup.
        after[ESP] = match (regs[ESP], s.cleanup) {
            (Av::Unknown(w), _) => Av::Unknown(w),
            (Av::Stack(w), _) => Av::Stack(w),
            (p, Cleanup::Unknown(_)) => p.lose(unknown.unwrap_or(Why::CalleeCleanup(t))),
            (Av::Entry(k, d), Cleanup::Known(n)) => Av::Entry(k, d.wrapping_add(n)),
            (Av::Const(c), Cleanup::Known(n)) => Av::Const(c.wrapping_add(n as u32)),
            (p, Cleanup::NoReturn) => p,
        };
        // Private frame: the callee leaves the frame at and above the call's esp alone (its
        // own arguments too); what is below is its to use. With esp unknown the slots can't
        // be placed.
        let mut m = mem.clone();
        match regs[ESP].frame() {
            Some(d) => m.retain(|&(o, _)| o >= d),
            None => m.clear(),
        }
        out.edges.push((
            cont as usize,
            State {
                regs: after,
                via: via & (kept | 1 << ESP),
                flags: word & s.flags_pass,
                mem: m,
            },
        ));
    }
}

/// One function, with its callees' summaries from `callee`.
fn function(
    r: &Region,
    opt: Options,
    callee: &dyn Fn(u32) -> Callee,
    outside: Outside,
) -> FuncFacts {
    let n = r.blocks.len();
    let w = Walk {
        r,
        opt,
        callee,
        outside,
    };
    let mut states: Vec<Option<State>> = vec![None; n];
    let entry = r.blocks.iter().position(|b| b.pc == r.pc);
    let mut work = BTreeSet::new();
    if let Some(e) = entry {
        states[e] = Some(State {
            regs: std::array::from_fn(|k| Av::Entry(k as u8, 0)),
            via: 0,
            flags: FLAGS_IN,
            mem: Vec::new(),
        });
        work.insert(e);
    }
    while let Some(bi) = work.pop_first() {
        let Some(input) = states[bi].clone() else {
            continue;
        };
        for (to, st) in w.block(bi, &input).edges {
            let Some(slot) = states.get_mut(to) else {
                continue;
            };
            let changed = match slot {
                Some(have) => have.join(&st),
                None => {
                    *slot = Some(st);
                    true
                }
            };
            if changed {
                work.insert(to);
            }
        }
    }
    // The fixed point's states; one more walk of each block for what it found.
    let mut counts = Counts {
        blocks: n as u32,
        ..Counts::default()
    };
    let mut sites = Vec::new();
    let mut rets = Vec::new();
    let mut lost: Option<Why> = entry.is_none().then_some(Why::NotTc);
    let mut conts = Vec::new();
    let (mut may_write, mut reads) = (0u8, 0u8);
    let (mut esp_lost, mut escape) = (None, None);
    let mut flags = [0u32; 3];
    let mut flags_why = lost;
    let mut blocks = Vec::with_capacity(n);
    // A block entered by dispatch: esp is a stack address, ebp may be one.
    let mut nowhere = State {
        regs: [Av::Unknown(Why::Dispatch); 8],
        via: 0,
        flags: FLAGS_IN,
        mem: Vec::new(),
    };
    nowhere.regs[ESP] = Av::Stack(Why::Dispatch);
    nowhere.regs[EBP] = Av::Stack(Why::Dispatch);
    for (bi, st) in states.iter().enumerate() {
        let mut f = w.block(bi, st.as_ref().unwrap_or(&nowhere));
        counts.loads.add(&f.counts.loads);
        counts.stores.add(&f.counts.stores);
        counts.ret_loads += f.counts.ret_loads;
        counts.ret_loads_frame += f.counts.ret_loads_frame;
        counts.escapes += f.counts.escapes;
        if escape.is_none() {
            escape = f.escape.map(|e| (r.blocks[bi].pc, e));
        }
        let Some(st) = st else {
            // Entered by dispatch only: its sites too, for a profile's sake.
            for s in &mut f.sites {
                s.reached = false;
                s.esp_known = false;
            }
            sites.append(&mut f.sites);
            conts.append(&mut f.conts);
            blocks.push(BlockFacts::default());
            continue;
        };
        let (esp, ebp) = (st.regs[ESP].frame(), st.regs[EBP].frame());
        counts.reached += 1;
        counts.esp_known += esp.is_some() as u32;
        counts.ebp_known += ebp.is_some() as u32;
        if esp.is_none() && esp_lost.is_none() {
            esp_lost = Some((r.blocks[bi].pc, st.regs[ESP].why().unwrap_or(Why::Computed)));
        }
        blocks.push(BlockFacts {
            reached: true,
            esp,
            ebp,
            flags: [0; 3],
            flags_sibling: 0,
            returns: false,
        });
        let c = &f.counts;
        counts.calls_direct += c.calls_direct;
        counts.calls_indirect += c.calls_indirect;
        counts.rets += c.rets;
        counts.tails += c.tails;
        counts.rets_own += c.rets_own;
        counts.rets_elsewhere += c.rets_elsewhere;
        counts.side_trap += c.side_trap;
        counts.side_gap += c.side_gap;
        counts.side_guard += c.side_guard;
        counts.side_table += c.side_table;
        counts.side_other += c.side_other;
        counts.side_poll += c.side_poll;
        counts.div_errors += c.div_errors;
        may_write |= f.may_write;
        reads |= f.reads;
        // What goes on to a sibling chunk is read, for a caller.
        flags[0] |= f.flags_read | f.flags_sibling;
        flags[1] |= f.flags_side;
        flags[2] |= f.flags_pass;
        flags_why = flags_why.or(f.flags_why);
        lost = lost.or(f.lost.first().map(|l| l.1));
        sites.append(&mut f.sites);
        conts.append(&mut f.conts);
        rets.append(&mut f.rets);
    }
    counts.unreached = counts.blocks - counts.reached;
    // The flags a call returns with: what its continuation makes of them. Per block, what it
    // does with the word it is entered with (read, side way out, normal return), and the bits
    // each edge hands on; then backward over the edges.
    let mut live = vec![[0u32; 4]; n];
    let mut succ: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n];
    let mut siblings = BTreeSet::new();
    let mut returns = vec![false; n];
    for (bi, st) in states.iter().enumerate() {
        let mut input = st.clone().unwrap_or_else(|| nowhere.clone());
        input.flags = FLAGS_IN;
        let f = w.block(bi, &input);
        returns[bi] = f.leaves;
        live[bi] = [f.flags_read, f.flags_side, f.flags_pass, f.flags_sibling];
        siblings.extend(f.siblings);
        succ[bi] = f
            .edges
            .iter()
            .filter(|e| e.0 < n)
            .map(|e| (e.0, e.1.flags))
            .collect();
    }
    loop {
        let mut changed = false;
        for bi in (0..n).rev() {
            for &(to, mask) in &succ[bi] {
                changed |= returns[to] && !returns[bi];
                returns[bi] |= returns[to];
                for k in 0..4 {
                    let more = live[bi][k] | live[to][k] & mask;
                    changed |= more != live[bi][k];
                    live[bi][k] = more;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // What goes on to a sibling chunk counts as read, except in the blocks' own masks.
    let strict = |l: &[u32; 4]| [l[0] | l[3], l[1], l[2]];
    for (s, cont) in sites.iter_mut().zip(&conts) {
        if let (SiteKind::Call, Some(b)) = (s.kind, cont) {
            s.after = live.get(*b).map_or([FLAGS_IN, 0, 0], strict);
        }
    }
    for (bi, (b, l)) in blocks.iter_mut().zip(&live).enumerate() {
        b.flags = [l[0], l[1], l[2]];
        b.flags_sibling = l[3];
        b.returns = returns[bi];
    }
    let flags_live = entry.map_or([FLAGS_IN, 0, 0], |e| strict(&live[e]));
    let conts: BTreeSet<B> = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter_map(|op| match op {
            Op::Call(c) => c.cont,
            _ => None,
        })
        .collect();
    counts.cont_blocks = conts.len() as u32;

    let mut reg_why = [None; 8];
    let mut sum = if let Some(why) = lost {
        // A way out with nothing known after it: nothing is known of the function.
        for (k, w) in reg_why.iter_mut().enumerate() {
            if k != ESP {
                *w = Some(why);
            }
        }
        Summary::unknown(why)
    } else {
        let (mut kept, mut via) = (ALL, 0);
        for (regs, v) in &rets {
            via |= v;
            for k in (0..8).filter(|&k| k != ESP) {
                if regs[k] != Av::Entry(k as u8, 0) && reg_why[k].is_none() {
                    kept &= !(1 << k);
                    reg_why[k] = Some(regs[k].why().unwrap_or(Why::Written));
                }
            }
        }
        let esp = |r: &([Av; 8], u8)| r.0[ESP];
        let cleanup = match rets.split_first() {
            None => Cleanup::NoReturn,
            Some((first, rest)) => match esp(first) {
                Av::Unknown(w) | Av::Stack(w) => Cleanup::Unknown(w),
                Av::Entry(k, d) if k as usize == ESP => {
                    match rest.iter().find(|r| esp(r) != esp(first)) {
                        None => Cleanup::Known(d.wrapping_sub(4)),
                        Some(o) => Cleanup::Unknown(esp(o).why().unwrap_or(Why::ReturnsDisagree)),
                    }
                }
                // esp is another register's entry value or a constant: not a cleanup.
                _ => Cleanup::Unknown(Why::Computed),
            },
        };
        let known = matches!(cleanup, Cleanup::Known(_)) as u8;
        Summary {
            cleanup,
            kept,
            guarded: via & (kept | known << ESP),
            may_write,
            reads,
            ..Summary::NO_RETURN
        }
    };
    // The flags facts don't depend on the cleanup: each way out accounted for its own.
    if entry.is_some() {
        [sum.flags_read, sum.flags_side, sum.flags_pass] = flags;
    }
    FuncFacts {
        pc: r.pc,
        split: r.split,
        sum,
        reg_why,
        blocks,
        counts,
        sites,
        esp_lost,
        escape,
        flags_why,
        flags_live,
        siblings,
    }
}

/// The direct calls and constant jumps out of `r`: the call graph's edges.
fn targets(r: &Region) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for b in &r.blocks {
        let konst = |v: V| match b.ops.get(v as usize) {
            Some(Op::Const(c)) => Some(*c),
            _ => None,
        };
        for op in &b.ops {
            let pc = match op {
                Op::Call(c) => konst(c.exit.pc),
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x))
                    if matches!(x.kind, EXIT_JUMP | EXIT_NEXT) =>
                {
                    konst(x.pc)
                }
                _ => None,
            };
            out.extend(pc);
        }
    }
    out
}

/// The strongly connected components of the call graph, callees before callers (Tarjan's
/// algorithm, without recursion; roots and edges in address order, so the order is fixed).
fn components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const NONE: usize = usize::MAX;
    let n = edges.len();
    let (mut index, mut low) = (vec![NONE; n], vec![0usize; n]);
    let mut on = vec![false; n];
    let (mut stack, mut out) = (Vec::new(), Vec::new());
    let mut next = 0;
    for root in 0..n {
        if index[root] != NONE {
            continue;
        }
        // (node, the next edge of it to look at)
        let mut calls = vec![(root, 0usize)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on[root] = true;
        while let Some(&mut (v, ref mut e)) = calls.last_mut() {
            if let Some(&to) = edges[v].get(*e) {
                *e += 1;
                if index[to] == NONE {
                    index[to] = next;
                    low[to] = next;
                    next += 1;
                    stack.push(to);
                    on[to] = true;
                    calls.push((to, 0));
                } else if on[to] {
                    low[v] = low[v].min(index[to]);
                }
                continue;
            }
            calls.pop();
            if let Some(&(up, _)) = calls.last() {
                low[up] = low[up].min(low[v]);
            }
            if low[v] == index[v] {
                let mut scc = Vec::new();
                while let Some(x) = stack.pop() {
                    on[x] = false;
                    scc.push(x);
                    if x == v {
                        break;
                    }
                }
                scc.sort_unstable();
                out.push(scc);
            }
        }
    }
    out
}

/// A callee's summary: a cycle member's as it stands, else the finished function's.
fn callee_of(
    t: u32,
    at: &HashMap<u32, usize>,
    sums: &HashMap<usize, Summary>,
    done: &[Option<FuncFacts>],
) -> Callee {
    let Some(i) = at.get(&t) else {
        return Callee::None;
    };
    match (sums.get(i), done.get(*i)) {
        (Some(s), _) => Callee::Sum(*s),
        (None, Some(Some(f))) => Callee::Sum(f.sum),
        // Not a member and not done: no edge leads there.
        _ => Callee::None,
    }
}

/// What is said, not analysed, of the callee at a call or jump (by the site's address): the
/// incoming flags a Windows function may read. It returns none of the arithmetic flags. None:
/// nothing is said. For a trap (by the trapping instruction's address): the flags its handling
/// is said to see; None: all of them.
pub type Outside<'a> = &'a dyn Fn(u32) -> Option<u32>;

/// The facts of a module's regions. A region is a function when no other has its `pc`; the
/// first of two with one `pc` counts.
pub fn analyze(regions: &[&Region], opt: Options, outside: Outside) -> Facts {
    let mut order: Vec<&Region> = Vec::new();
    let mut seen = BTreeSet::new();
    for r in regions {
        if seen.insert(r.pc) {
            order.push(r);
        }
    }
    order.sort_by_key(|r| r.pc);
    let at: HashMap<u32, usize> = order.iter().enumerate().map(|(i, r)| (r.pc, i)).collect();
    let edges: Vec<Vec<usize>> = order
        .iter()
        .map(|r| {
            targets(r)
                .iter()
                .filter_map(|t| at.get(t).copied())
                .collect()
        })
        .collect();
    let mut done: Vec<Option<FuncFacts>> = vec![None; order.len()];
    for scc in components(&edges) {
        let cyclic = scc.len() > 1 || scc.iter().any(|&v| edges[v].contains(&v));
        // In a cycle every member starts as "doesn't return" and only comes down from there:
        // what the callers in the cycle take of a member is what every round so far allowed
        // (`Summary::under`). A round can find more than the one before it: with a private
        // frame, a store through a register a callee is no longer known to keep is no store
        // through a stack address any more. When no member comes down further, each one's
        // facts were found with no more taken of the others than those facts give.
        let mut sums: HashMap<usize, Summary> = scc
            .iter()
            .filter(|_| cyclic)
            .map(|&v| (v, Summary::NO_RETURN))
            .collect();
        // Each round but the last brings a member's summary down, which can happen
        // 2 + 7 + 8 + 7 + 7 + 3 * 6 times: more rounds than that is a fault in the analysis.
        let rounds = if cyclic { ROUNDS + 64 * scc.len() } else { 1 };
        let mut settled = false;
        // The reason a member's cleanup first was unknown for: later rounds only blame each
        // other.
        let mut first: HashMap<usize, Why> = HashMap::new();
        for _ in 0..rounds {
            let mut changed = false;
            for &v in &scc {
                let mut f = function(order[v], opt, &|t| callee_of(t, &at, &sums, &done), outside);
                if let Cleanup::Unknown(w) = f.sum.cleanup {
                    f.sum.cleanup = Cleanup::Unknown(*first.entry(v).or_insert(w));
                }
                if let Some(had) = sums.get_mut(&v) {
                    let now = f.sum.under(*had);
                    changed |= now != *had;
                    *had = now;
                }
                done[v] = Some(f);
            }
            if !changed {
                settled = true;
                break;
            }
        }
        if !settled {
            for &v in &scc {
                sums.insert(v, Summary::unknown(Why::Recursion));
            }
            for &v in &scc {
                let mut f = function(order[v], opt, &|t| callee_of(t, &at, &sums, &done), outside);
                f.sum = Summary::unknown(Why::Recursion);
                f.reg_why = std::array::from_fn(|k| (k != ESP).then_some(Why::Recursion));
                f.flags_why = Some(Why::Recursion);
                done[v] = Some(f);
            }
        }
    }
    let mut owner = BTreeMap::new();
    // Per block address: the functions that have a block there, and whether a return can be
    // reached from it in each.
    let mut having: BTreeMap<u32, Vec<(u32, bool)>> = BTreeMap::new();
    for (r, f) in order.iter().zip(&done) {
        for (bi, b) in r.blocks.iter().enumerate() {
            if !at.contains_key(&b.pc) {
                owner.entry(b.pc).or_insert(r.pc);
            }
            let returns = f
                .as_ref()
                .and_then(|f| f.blocks.get(bi))
                .is_none_or(|b| b.returns);
            having.entry(b.pc).or_default().push((r.pc, returns));
        }
    }
    let mut shared = BTreeSet::new();
    for fs in having.values() {
        for &(a, _) in fs.iter().filter(|f| f.1) {
            shared.extend(fs.iter().filter(|f| f.0 != a).map(|f| (a, f.0)));
        }
    }
    Facts {
        funcs: done.into_iter().flatten().map(|f| (f.pc, f)).collect(),
        owner,
        shared,
    }
}

/// The facts when a callee reached through a pointer is one of the functions `open` names
/// (its address is somewhere: in the image, exported) or a Windows function, which reads the
/// direction flag at most. `Options::pointer` is then what those functions do with the
/// incoming flags: the smallest masks that agree with the facts they give, and at least
/// `floor`. Returns the facts, the masks, and how many times the regions were analysed. The
/// floor `[0; 3]` takes a function `open` names that isn't among the regions to read the
/// direction flag only, like any other target outside them; `POINTER_UNKNOWN` takes it to read
/// everything. A jump through a pointer stays what it was: its target needn't be a function.
pub fn analyze_closed(
    regions: &[&Region],
    mut opt: Options,
    outside: Outside,
    open: &dyn Fn(u32) -> bool,
    floor: [u32; 3],
) -> (Facts, [u32; 3], u32) {
    opt.pointer = [floor[0] | DF, floor[1], floor[2]];
    let mut rounds = 0;
    loop {
        let facts = analyze(regions, opt, outside);
        rounds += 1;
        let mut found = opt.pointer;
        for (_, f) in facts.funcs.iter().filter(|&(&pc, _)| open(pc)) {
            found[0] |= f.sum.flags_read;
            found[1] |= f.sum.flags_side;
            found[2] |= f.sum.flags_pass;
        }
        if found == opt.pointer {
            return (facts, found, rounds);
        }
        opt.pointer = found;
    }
}

/// Why a function's normal returns have to leave flags: the first reason met.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The continuation of this direct call (its address) reads them, or leaves with them by a
    /// way out that says nothing.
    Call(u32),
    /// The continuation of this direct call hands them to its own function's return, where
    /// they are needed.
    Passed(u32),
    /// A function (its entry) that needs them ends in a jump here.
    Jump(u32),
    /// The function's address is somewhere, and the continuation of this call through a
    /// pointer reads them (or a function that needs them jumps through one).
    Indirect(u32),
    /// Code outside the regions calls or jumps here, or may through a pointer.
    Outside,
    /// A chunk of a split function.
    Split,
    /// One of its `ret`s pops another word than the return address it was entered with: where
    /// it goes isn't known.
    Elsewhere,
    /// A function (its entry) that needs them has a block at the same address as one of this
    /// function's, from which this one can return: resumed there by dispatch, its activation
    /// may return from this one's code.
    Shared(u32),
}

impl Reader {
    pub fn name(self) -> &'static str {
        match self {
            Reader::Call(_) => "call",
            Reader::Passed(_) => "passed-on",
            Reader::Jump(_) => "jump",
            Reader::Indirect(_) => "indirect",
            Reader::Outside => "outside",
            Reader::Split => "split",
            Reader::Elsewhere => "ret-elsewhere",
            Reader::Shared(_) => "shared-block",
        }
    }

    /// The site or function the reason names.
    pub fn at(self) -> Option<u32> {
        match self {
            Reader::Call(a)
            | Reader::Passed(a)
            | Reader::Jump(a)
            | Reader::Indirect(a)
            | Reader::Shared(a) => Some(a),
            Reader::Outside | Reader::Split | Reader::Elsewhere => None,
        }
    }
}

/// Who else may call into the regions.
pub struct Callers<'a> {
    /// A function whose address is somewhere a call or jump through a pointer can take it from
    /// (in the image, exported).
    pub open: &'a dyn Fn(u32) -> bool,
    /// Addresses that code outside the regions calls or jumps to directly, with continuations
    /// nothing is known of.
    pub direct: &'a BTreeSet<u32>,
    /// The flags that continuations outside the regions may read after a call through a
    /// pointer.
    pub indirect: u32,
}

/// The flags each function's normal returns must leave (`return_flags`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReturnFlags {
    /// Per function: the bits of the flags word (of `FLAGS_IN`) something that follows a
    /// normal return of it may read, and why for the arithmetic ones.
    pub need: BTreeMap<u32, (u32, Option<Reader>)>,
    /// What the continuations of calls through a pointer may read (with what `Callers` says
    /// of those outside), and the first such site in the regions.
    pub indirect: u32,
    pub indirect_at: Option<u32>,
}

/// From the readers: which functions must leave which flags at their normal returns. A
/// function's `ret` runs for whoever made the activation it ends, so a function needs
/// - what the continuation of a direct call to it reads, or leaves with by a way out that says
///   nothing (`Site::after`), and what that continuation hands to its own function's return
///   if that function needs it;
/// - what a function that jumps to it (to its entry or into it) needs;
/// - what the continuations of calls through a pointer read, if its address is somewhere
///   (`Callers::open`), and whatever a function that jumps through a pointer needs;
/// - everything, when code outside the regions calls it, it is a chunk of a split function, or
///   one of its `ret`s is known to pop another word than its return address;
/// - what a function needs whose activations may return from this one's code
///   (`Facts::shared`).
///
/// A `ret` reached with esp unknown is taken to return to the activation's caller, as
/// everywhere in these facts; `FuncFacts::returns_placed` says where that is shown.
/// A call to an annotated callee (`Site::outside`) asks nothing of a function here. Smallest
/// fixed point; the direction flag is in the masks like the rest.
pub fn return_flags(facts: &Facts, callers: &Callers) -> ReturnFlags {
    fn add(
        need: &mut BTreeMap<u32, (u32, Option<Reader>)>,
        t: u32,
        bits: u32,
        why: Reader,
    ) -> bool {
        let Some(n) = need.get_mut(&t) else {
            return false;
        };
        if bits & ARITH != 0 {
            n.1.get_or_insert(why);
        }
        let changed = n.0 | bits != n.0;
        n.0 |= bits;
        changed
    }
    let mut need: BTreeMap<u32, (u32, Option<Reader>)> =
        facts.funcs.keys().map(|&pc| (pc, (0, None))).collect();
    for (&pc, f) in &facts.funcs {
        if f.split {
            add(&mut need, pc, FLAGS_IN, Reader::Split);
        }
        if f.counts.rets_elsewhere > 0 {
            add(&mut need, pc, FLAGS_IN, Reader::Elsewhere);
        }
    }
    for t in callers.direct.iter().filter_map(|&t| facts.func_of(t)) {
        add(&mut need, t, FLAGS_IN, Reader::Outside);
    }
    let (mut indirect, mut indirect_at) = (callers.indirect & FLAGS_IN, None);
    loop {
        let mut changed = false;
        for (&pc, f) in &facts.funcs {
            let own = need[&pc].0;
            for s in f.sites.iter().filter(|s| s.outside.is_none()) {
                let (bits, why) = match s.kind {
                    SiteKind::Call => {
                        let now = s.after[0] | s.after[1];
                        let why = match now & ARITH {
                            0 => Reader::Passed(s.at),
                            _ => Reader::Call(s.at),
                        };
                        (now | s.after[2] & own, why)
                    }
                    SiteKind::Jump => (own, Reader::Jump(pc)),
                };
                match s.target {
                    Some(t) => {
                        if let Some(t) = facts.func_of(t) {
                            changed |= add(&mut need, t, bits, why);
                        }
                    }
                    None => {
                        changed |= indirect | bits != indirect;
                        indirect |= bits;
                        if bits & ARITH != 0 {
                            indirect_at.get_or_insert(s.at);
                        }
                    }
                }
            }
        }
        for &(a, b) in &facts.shared {
            let bits = need.get(&b).map_or(0, |n| n.0);
            changed |= add(&mut need, a, bits, Reader::Shared(b));
        }
        if indirect != 0 {
            let why = match indirect_at {
                Some(at) => Reader::Indirect(at),
                None => Reader::Outside,
            };
            for &pc in facts.funcs.keys().filter(|&&pc| (callers.open)(pc)) {
                changed |= add(&mut need, pc, indirect, why);
            }
        }
        if !changed {
            break;
        }
    }
    ReturnFlags {
        need,
        indirect,
        indirect_at,
    }
}
