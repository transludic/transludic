//! Stack and call facts over all of a module's regions (deusex-web issue 2972). Code
//! generation reads them for register-body calling conventions, live register masks, flag
//! handoff, and x87 return depth (llvm_body.rs, tc codegen callflags.rs); tc also dumps
//! them under TC_IR_FACTS (tc codegen tcir_facts.rs).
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
//! bits of it (a comparison, a small mask: the flags of `add esp, 8`). After a callee that isn't
//! shown to keep ebx, esi, edi or ebp, a frame address in one of them is taken both ways
//! (`Av::Was`): an access through it is one of the slot it would address, and one through an
//! unrelated pointer.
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
//! **Flags a function is entered with** (`Facts::flags_in`) are the two together: the bits it
//! may read, and the bits it may return with where something after the return reads them. A
//! caller has to hand it those and no others.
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
//! of another image, code found only at run time, code the interpreter runs) is taken to do what
//! a Windows function does. No flags go through a pointer (`Options::pointer_flags` off):
//! every such callee, whatever its own facts, reads the direction flag only and returns none of
//! the arithmetic flags. `Facts::flags_unfed` names the functions this leaves without a flag
//! they read. A jump through a pointer where esp is shown to be the entry esp is a tail call to such a
//! callee (`Options::pointer_tails`, part of the rule); any other jump through a pointer still
//! reads everything: its target needn't be a function (`longjmp`'s). DOS programs are outside
//! the rule (their services return errors in the carry flag).

use crate::ir::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Which words of a frame no pointer reaches.
#[path = "facts_frame.rs"]
pub mod frame;
/// The words of the vector registers across calls.
#[path = "facts_lanes.rs"]
pub mod lanes;
/// The calls' stack cleanups.
#[path = "facts_pops.rs"]
pub mod pops;
/// Those the runtime CPU must have, per call and way out.
#[path = "facts_words.rs"]
pub mod words;
use pops::Popped;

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
    /// Whether flags go through a call or a tail call through a pointer. Off, `analyze_closed`
    /// takes every such callee to read the direction flag only and to return no arithmetic
    /// flag, whatever the functions whose address is somewhere do: the calling form doesn't
    /// hand them any.
    pub pointer_flags: bool,
    /// A divide error's handler sees the flags in its context record, so a divide error counts
    /// as a way out that shows them (`flags_side`). Off: it doesn't count; the flags a divide
    /// error's handler is shown are then whatever they are.
    pub fault_flags: bool,
    /// A jump through a pointer with esp at the entry esp (a tail call: `jmp [eax+0x30]` in a
    /// virtual thunk) goes to a callee as a call through a pointer does (`pointer`). Off: it
    /// reads every flag, as a jump through a pointer anywhere else does (its target needn't
    /// be a function).
    pub pointer_tails: bool,
    /// What a callee reached through a pointer is taken to do with the registers it is
    /// entered with: those it may use, those it may show at a way out that says nothing,
    /// those it may return with as they were, those it may leave where another callee or a
    /// pointer can read them, and those it may return with a value out of memory (as
    /// `Summary::live` without `live_exposed`, `live_side`, not `must_write`, `live_exposed`,
    /// `ret_wild`). It is taken to take any number of stack arguments.
    /// `POINTER_REGS_UNKNOWN`: it may use and return with any. `analyze_closed` finds the
    /// masks as it finds `pointer`.
    pub pointer_regs: [u8; 5],
    /// Per register of those such a callee may return with as they were (`pointer_regs[2]`):
    /// the bits of it that may come back (`Summary::pass_bits`).
    pub pointer_pass: [u32; 8],
    /// The calls' cleanups from the functions' stack equations (`pops::solve`): `Site::popped`
    /// says what each call takes off, esp behind a call is known where they prove it, and a
    /// `ret` they place counts as one that pops the function's own return address. Off: the
    /// cleanup of a callee nothing is known of is unknown.
    pub pops: bool,
}

/// `Options::pointer_regs` when nothing is known of the callees reached through pointers.
pub const POINTER_REGS_UNKNOWN: [u8; 5] = [0xff, 0xff, 0xff, 0, 0xff];
/// What a callee outside the regions that is reached through a pointer is taken to do
/// (another image's function, a Windows function): it uses eax, ecx and edx at most, and
/// returns with its own in them, so what the caller had there doesn't come back (as it is
/// said to return none of the arithmetic flags). A Windows function called directly too.
pub const POINTER_REGS_OUTSIDE: [u8; 5] = [SCRATCH, 0, !SCRATCH, 0, 0];
/// The same when it may be code nobody looked at: a function that wasn't lowered, code without a
/// block, the middle of a block. That may use any register. The rest is as above: a register the
/// callee uses reaches it with all its bits, so nobody has to know whether it comes back.
pub const POINTER_REGS_ANYWHERE: [u8; 5] = [ALL, 0, !SCRATCH, 0, 0];

/// `Options::pointer_pass` when nothing is known of the callees reached through pointers.
pub const POINTER_PASS_UNKNOWN: [u32; 8] = [!0; 8];
/// And for a callee outside the regions (`POINTER_REGS_OUTSIDE`).
pub const POINTER_PASS_OUTSIDE: [u32; 8] = [0, 0, 0, !0, !0, !0, !0, !0];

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
    /// ebx, esi, edi or ebp after a callee that isn't shown to keep it, when it was the entry
    /// esp plus this before the call: the same still if the callee kept it, as the code after
    /// the call takes it to, and anything else if it didn't. An access through it is one of
    /// that slot or one through some other pointer.
    Was(i32, Why),
}

impl PartialEq for Av {
    /// Reasons don't count, so a reason never keeps a fixed point going.
    fn eq(&self, o: &Av) -> bool {
        match (self, o) {
            (Av::Entry(a, x), Av::Entry(b, y)) => a == b && x == y,
            (Av::Const(a), Av::Const(b)) => a == b,
            (Av::Unknown(_), Av::Unknown(_)) | (Av::Stack(_), Av::Stack(_)) => true,
            (Av::Was(x, _), Av::Was(y, _)) => x == y,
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

    /// The offset of what is a frame address if a callee kept its register (`Av::Was`).
    fn was(self) -> Option<i32> {
        match self {
            Av::Was(d, _) => Some(d),
            _ => None,
        }
    }

    /// A stack address, or maybe one.
    fn stacky(self) -> bool {
        self.frame().is_some() || matches!(self, Av::Stack(_) | Av::Was(..))
    }

    fn why(self) -> Option<Why> {
        match self {
            Av::Unknown(w) | Av::Stack(w) | Av::Was(_, w) => Some(w),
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
        // The frame address on one path, and it if a callee kept it on the other.
        match (self, o) {
            (Av::Was(d, w), e) | (e, Av::Was(d, w)) if e.frame() == Some(d) => {
                return Av::Was(d, w);
            }
            _ => {}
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
    /// Registers (not esp) a normal return may leave a stack address in, or what may be one
    /// (`__SEH_prolog` sets up its caller's ebp): the caller's accesses through it are of its
    /// frame, where isn't known. A callee nothing is known of is taken to hand none back in a
    /// register but one it was given.
    pub ret_stack: u8,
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
    /// Registers whose entry value the function may use on some path (compute with, store
    /// where it is read again or where a callee or a pointer may read it, hand to a callee
    /// that uses it, return in another register): live at its entry. A value put in the frame
    /// and never read again isn't used (private frame); with a strict frame every store is a
    /// use.
    pub live: u8,
    /// Of `live`: those the function doesn't use, but leaves where a callee or a pointer may
    /// read them without being shown to (`LiveFacts::exposed`, without `LiveFacts::regs`).
    pub live_exposed: u8,
    /// Registers whose entry value a way out that says nothing may show (a trap, a gap, a
    /// guard, an unwind, a divide error's handler), here or in a callee.
    pub live_side: u8,
    /// Per register of `live`: the bits of its entry value that may be used (a function that
    /// reads `cl` uses the low byte of ecx). All of them where that isn't followed.
    pub live_bits: [u32; 8],
    /// Per register: the bits of its entry value a normal return may leave in the same bits
    /// of it (a function that returns a bool in `al` leaves the rest of eax as it was). For a
    /// register in `must_write`, none.
    pub pass_bits: [u32; 8],
    /// Registers that at every normal return hold something else than a copy of what the
    /// function was entered with in them: no path hands the register on untouched, restores
    /// it from where it was saved, or returns with a value read from memory or a helper that
    /// could be it. (`kept`: the entry value always comes back. Neither: on some paths.) A
    /// callee may still compute the same value again from a register in `live`.
    pub must_write: u8,
    /// Registers a normal return may leave with a value out of memory or a helper's state
    /// that the analysis doesn't follow (a `pop` with a strict frame, a load through a
    /// pointer): it may be anything the function was entered with, so not in `must_write`.
    pub ret_wild: u8,
    /// The argument words the function may use before it stores to them: bit `i - 1` for the
    /// word at `4 * i` from the entry esp, the top bit for an unknown number (a word beyond
    /// the 31st, an access at an unknown offset, an argument's address taken).
    pub args: u32,
    /// Why the x87 stack's depth at its returns isn't known from the depth at its entry; 0: it
    /// is `x87_net` more at every return (in the model: no push on a full stack, no pop off
    /// an empty one); `X87_NONE`: it has no return.
    pub x87_st: u8,
    pub x87_net: i8,
    /// The lowest x87 stack slot the function, with its callees, reads, writes or pops where
    /// the depth is known, as a count from the depth at its entry: 0 when it touches nothing
    /// its caller left on the stack, -1 for the caller's st(0) (`_ftol`'s shape), ..
    pub x87_low: i8,
}

/// Why the x87 stack's depth at a function's returns isn't a known count from the one it was
/// entered with (`Summary::x87_st`). An instruction of its own that sets the top (fninit,
/// fdecstp, the state images).
pub const X87_OWN: u8 = 1;
/// A divide: its error's handler may go on with a changed context.
pub const X87_DIV: u8 = 2;
/// A Windows function that isn't said what it does to it (`OUT_ST_SAME` ..).
pub const X87_WINDOWS: u8 = 4;
/// A callee or a jump through a pointer.
pub const X87_POINTER: u8 = 8;
/// Code the regions don't hold (a callee, an instruction the interpreter runs), or a way out
/// that says nothing.
pub const X87_UNKNOWN: u8 = 16;
/// Paths to a block or to the returns disagree.
pub const X87_PATHS: u8 = 32;
/// A way out of the lowered code that says nothing (a gap, a guard, a trap that is no
/// breakpoint): the interpreter goes on from there for the function, and where that returns
/// the caller carries on. It is charged where the function leaves: a block that is only
/// entered from outside the region afterwards adds nothing of its own.
pub const X87_SIDE: u8 = 64;
/// The reasons under which the depth is still counted, the callee, the handler or what runs
/// after a way out taken to leave the stack as the lowered code's returns do: with nothing but
/// these, `Summary::x87_net` is the count if they do.
pub const X87_SOFT: u8 = X87_DIV | X87_WINDOWS | X87_SIDE;

/// In the word `Outside` gives for a Windows function, above the flags it reads: what it does
/// to the x87 stack's depth (one of the three, or it isn't known): nothing, one more (a
/// floating-point result), one less (`_ftol`, `_CIpow`).
pub const OUT_ST_SAME: u32 = 1 << 25;
pub const OUT_ST_PUSH: u32 = 1 << 26;
pub const OUT_ST_POP: u32 = 1 << 27;
/// With one of the three: the function takes one or two operands on the x87 stack (the
/// compiler's `_CI` helpers, `_ftol`); neither: none.
pub const OUT_ST_TAKES_1: u32 = 1 << 28;
pub const OUT_ST_TAKES_2: u32 = 1 << 29;

/// No path gets there: after a callee that doesn't return (in a cycle of callers: not yet).
/// Joins leave it out. As `Summary::x87_st`: the function has no return.
pub const X87_NONE: u8 = 128;

/// An x87 stack depth, as a count from the function's entry, and why it isn't known.
type Depth = (i16, u8);

fn depth(d: i16, why: u8) -> Depth {
    if why & X87_NONE != 0 {
        (0, X87_NONE)
    } else if why & !X87_SOFT != 0 {
        (0, why)
    } else {
        (d.clamp(-64, 64), why)
    }
}

fn depth_join(a: Depth, b: Depth) -> Depth {
    if a.1 == X87_NONE {
        return b;
    }
    if b.1 == X87_NONE {
        return a;
    }
    let why = a.1 | b.1;
    let apart = a.0 != b.0 && why & !X87_SOFT == 0;
    depth(a.0, why | if apart { X87_PATHS } else { 0 })
}

/// The lowest slot touched so far (`Summary::x87_low`) with `n` slots from the top used at the
/// depth `at`; unchanged where the depth isn't known.
fn x87_low(low: i16, at: Depth, n: i16) -> i16 {
    if at.1 & !X87_SOFT == 0 {
        low.min(at.0 - n).max(-64)
    } else {
        low
    }
}

/// The x87 stack slots, from the top, an op reads, writes or pops.
fn x87_takes(x: &X87) -> i16 {
    let src = |s: &FSrc| match s {
        FSrc::St(i) => *i as i16 + 1,
        _ => 0,
    };
    match x {
        X87::PushF32(_)
        | X87::PushF64(..)
        | X87::LoadF64(_)
        | X87::PushI32(_)
        | X87::PushI64(..)
        | X87::PushF80(..) => 0,
        X87::PushSt(i) | X87::SetSt(i) | X87::Xch(i) | X87::Comi(i) | X87::Cmov(_, i) => {
            *i as i16 + 1
        }
        X87::Arith(_, d, s) => (*d as i16 + 1).max(src(s)),
        X87::Com(s) => src(s).max(1),
        X87::Patan | X87::Prem(_) | X87::Rt(X87Rt::Scale | X87Rt::Yl2x | X87Rt::Yl2xp1) => 2,
        X87::Pop
        | X87::StoreF64(_)
        | X87::St0F32
        | X87::St0Lo
        | X87::St0Hi
        | X87::St0I16
        | X87::St0I32
        | X87::St0I64Lo
        | X87::St0I64Hi
        | X87::Un(_)
        | X87::Xam
        | X87::Rt(X87Rt::F2xm1) => 1,
    }
}

/// The depth after a Windows function with the word `said`.
fn x87_said(said: u32, at: Depth) -> Depth {
    match said & (OUT_ST_SAME | OUT_ST_PUSH | OUT_ST_POP) {
        OUT_ST_SAME => depth(at.0, at.1),
        OUT_ST_PUSH => depth(at.0 + 1, at.1),
        OUT_ST_POP => depth(at.0 - 1, at.1),
        _ => depth(at.0, at.1 | X87_WINDOWS),
    }
}

impl Summary {
    /// The x87 stack's depth at every return of the function when it is entered with an
    /// empty stack, in the terms of Rust mode's static plan (tc `func::ret_depths`): 0, or 1
    /// for a result left on the stack. None where the depth isn't known (`x87_st`), and for
    /// a function that touches what its caller left on the stack (`x87_low`: it reads or
    /// pops it; no plan of that kind fits it). With a depth, a caller's own values on the
    /// stack are as they were after the call.
    pub fn x87_ret_depth(&self) -> Option<usize> {
        (self.x87_st == 0 && self.x87_net >= 0 && self.x87_low == 0)
            .then_some(self.x87_net as usize)
    }

    const NO_RETURN: Summary = Summary {
        cleanup: Cleanup::NoReturn,
        kept: ALL,
        guarded: 0,
        ret_stack: 0,
        may_write: 0,
        reads: 0,
        flags_read: 0,
        flags_side: 0,
        flags_pass: 0,
        live: 0,
        live_exposed: 0,
        live_side: 0,
        live_bits: [0; 8],
        pass_bits: [0; 8],
        must_write: ALL,
        ret_wild: 0,
        args: 0,
        x87_st: X87_NONE,
        x87_net: 0,
        x87_low: 0,
    };

    fn unknown(why: Why) -> Summary {
        Summary {
            cleanup: Cleanup::Unknown(why),
            kept: 0,
            guarded: 0,
            ret_stack: 0,
            may_write: ALL,
            reads: ALL,
            flags_read: FLAGS_IN,
            flags_side: 0,
            flags_pass: 0,
            live: ALL,
            live_exposed: 0,
            live_side: ALL,
            live_bits: [!0; 8],
            pass_bits: [!0; 8],
            must_write: 0,
            ret_wild: ALL,
            args: 1 << 31,
            x87_st: X87_UNKNOWN,
            x87_net: 0,
            x87_low: 0,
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
        // One that doesn't return yet says nothing of the depth.
        let st = depth_join(
            (self.x87_net as i16, self.x87_st),
            (o.x87_net as i16, o.x87_st),
        );
        Summary {
            x87_st: st.1,
            x87_net: st.0 as i8,
            x87_low: self.x87_low.min(o.x87_low),
            cleanup,
            kept,
            guarded: (self.guarded | o.guarded) & (kept | 1 << ESP),
            ret_stack: self.ret_stack | o.ret_stack,
            may_write: self.may_write | o.may_write,
            reads: self.reads | o.reads,
            flags_read: self.flags_read | o.flags_read,
            flags_side: self.flags_side | o.flags_side,
            flags_pass: self.flags_pass | o.flags_pass,
            live: self.live | o.live,
            live_exposed: (self.live_exposed | o.live_exposed)
                & !((self.live & !self.live_exposed) | (o.live & !o.live_exposed)),
            live_side: self.live_side | o.live_side,
            live_bits: std::array::from_fn(|k| self.live_bits[k] | o.live_bits[k]),
            pass_bits: std::array::from_fn(|k| self.pass_bits[k] | o.pass_bits[k]),
            must_write: self.must_write & o.must_write,
            ret_wild: self.ret_wild | o.ret_wild,
            args: self.args | o.args,
        }
    }

    /// Per register, the bits of what a caller had in it that a normal return may leave there
    /// (`keeps`: registers taken to be kept whatever the function does).
    pub fn through(&self, keeps: u8) -> [u32; 8] {
        std::array::from_fn(|k| {
            let b = 1u8 << k;
            if (self.ret_wild | keeps | !ALL) & b != 0 {
                !0
            } else if self.must_write & b != 0 {
                0
            } else {
                self.pass_bits[k]
            }
        })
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
    /// Stores at a known offset that write a byte of the word at the entry esp (the return
    /// address's slot), and calls that push their return address over it, on reached paths.
    pub ret_slot_stores: u32,
    /// Stores of four bytes to the function's own frame (private frame) of a value that has
    /// only some bits of a register's entry value (`mov al, [ecx]` then `push eax`): the
    /// store counts as a use of them, whatever reads the bytes.
    pub partial_stores: u32,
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
    /// The target, when it is a syntactic constant (`vals.lit`).
    pub target: Option<u32>,
    /// Dataflow-only constant target (`Av::Const` when `target` is `None`): reached on the
    /// primary path, while a middle entry may call or jump elsewhere.
    pub maybe: Option<u32>,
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
    /// A call: the registers whose value after the callee returned the continuation may use
    /// (or return in another register), may show a way out that says nothing, and may still
    /// have in the same register at a normal return of the function. With no continuation:
    /// every register used.
    pub regs_after: [u8; 3],
    /// Per register of the first two of `regs_after`: the bits of it that are used or shown.
    pub bits_after: [u32; 8],
    /// esp at the call or jump, as an offset from the function's entry esp.
    pub esp: Option<i32>,
    /// A call: the callee's argument words (`Bytes::args`) the continuation may read again
    /// before it stores to them (private frame; every word with esp unknown or no
    /// continuation).
    pub reread: u32,
    /// A call, private frame: the callee's argument words (`Bytes::args`) that the call's own
    /// block stored as one 4-byte value each and nothing may have written into since (a
    /// `push`, a `mov [esp+n], x`).
    pub pushed: u32,
    /// A call: the bytes the callee takes off beyond its return address (`Options::pops`).
    pub popped: Popped,
    /// A jump to the word at the entry esp: a return by another way than `ret`, wherever esp is
    /// (a stack probe leaves it below, `mov eax, [eax+4]; jmp eax`), if nothing wrote the word.
    pub to_ret: bool,
}

impl Site {
    /// Any known target — syntactic (`target`) or dataflow-only (`maybe`).
    pub fn any_target(&self) -> Option<u32> {
        self.target.or(self.maybe)
    }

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
    /// Per block of `blocks`: what it does when a call through a pointer enters it.
    pub enters: Vec<Enter>,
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
    /// The registers and the stack the function is entered with: what it uses of them.
    pub live: LiveFacts,
    /// How the function returns (`Options::pops`).
    pub returns: pops::Sum,
    /// Constant targets observed on non-own / split / unknown-ESP `ret` exits (`push T; ret`,
    /// H367, H368), used by `return_regs` to propagate caller-live return registers only to the
    /// pushed target functions instead of every open function.
    pub ret_targets: BTreeSet<u32>,
    /// True when a non-`Sum::Moved` `ret` pops a dynamic non-constant value pushed inside the
    /// function (`push reg; ret`), so `return_regs` propagates return register liveness to open
    /// functions.
    pub ret_unknown: bool,
    own: frame::Own,
}

/// What a function uses of the registers and the stack it is entered with, from the backward
/// pass over its blocks. As the flags facts, these hold whatever the cleanup is: each way out
/// accounts for itself, and one nothing is known of uses everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveFacts {
    /// Registers whose entry value the function may use: itself, by a callee that uses the
    /// register or the argument word it is in, by returning it in another register.
    pub regs: u8,
    /// Registers whose entry value is in stack bytes that a callee or a pointer may read
    /// without being shown to: put in the frame (a `push ecx` that makes room for a local)
    /// and still there when the frame's address is somewhere, or at a call whose callee takes
    /// an unknown number of arguments. `Summary::live` is `regs` and these.
    pub exposed: u8,
    /// `Summary::live_side`.
    pub side: u8,
    /// Registers whose entry value may still be in them at a normal return: never written,
    /// put back, handed on by a callee. `Summary::must_write` is neither these nor `ret_wild`.
    pub survive: u8,
    /// The argument words used before the function stores to them (`Bytes::args`; without
    /// what makes `Summary::args` unknown).
    pub args: u32,
    /// An access to the arguments at an unknown offset (a variable index into them; a load
    /// at an offset from esp after a callee whose cleanup isn't known, or through a register a
    /// callee handed a stack address back in).
    pub args_indexed: bool,
    /// The parts of the stack an address of which goes somewhere it can be taken from
    /// (stored, passed to a callee, computed with): 1 the function's own frame, 2 the
    /// arguments (and the return address).
    pub escaped: u8,
    /// The offsets from the entry esp of the stack addresses that go somewhere, where known;
    /// whether one's isn't.
    pub escaped_at: BTreeSet<i32>,
    pub escaped_wild: bool,
    /// Stores through the FS segment, in reached blocks: the function links or unlinks an
    /// exception handler (`mov fs:[0], esp`).
    pub fs_stores: u32,
    /// `Summary::ret_wild`.
    pub ret_wild: u8,
    /// Bytes of its own frame (below the entry esp) the function may use before it stored
    /// them: by its own loads, or by a callee whose argument count isn't known.
    pub frame: Bytes,
}

/// What a callee a call through a pointer enters at `pc` does with what it is entered with, in
/// the form of `Options::pointer`, `pointer_regs` and `pointer_pass`.
#[derive(Clone, Copy, Debug)]
pub struct Enter {
    pub pc: u32,
    pub flags: [u32; 3],
    pub regs: [u8; 5],
    pub pass: [u32; 8],
}

impl FuncFacts {
    /// Where a call or jump through a pointer enters the function, if `open` says of each
    /// address whether it is somewhere: at its start, and at any other block, whose return is
    /// one of this function.
    pub fn entered(&self, open: &dyn Fn(u32) -> bool) -> Vec<Enter> {
        let s = &self.sum;
        let start = Enter {
            pc: self.pc,
            flags: [s.flags_read, s.flags_side, s.flags_pass],
            regs: [
                s.live & !s.live_exposed,
                s.live_side,
                !s.must_write,
                s.live_exposed,
                s.ret_wild,
            ],
            pass: s.through(0),
        };
        let inner = self.enters.iter().filter(|e| e.pc != self.pc);
        (std::iter::once(&start).chain(inner))
            .filter(|e| open(e.pc))
            .copied()
            .collect()
    }

    /// Every `ret` of the function pops the word at its entry esp, and no store of the
    /// function is shown to hit that word: none at a known offset to any byte of it (a push
    /// after the address was popped is one), no call that pushes its return address there. So
    /// each `ret` goes to the return address the function was entered with. Only a store that
    /// provably hits the word clears this: overwriting a return address is a rare trick, and
    /// ordinary code doesn't lose the fact for what a store might do. So does the function's
    /// handing on the word's own address (`&` of the return address: `LiveFacts::escaped_at`). Taken to miss the word,
    /// with a private frame or without: a store through a pointer that is no stack address, a
    /// store at a stack address of unknown offset (an indexed store into a local array or the
    /// arguments), and a callee, also one handed an address in the frame. Where one of those
    /// does hit it, the caller's test of the address returned to keeps control right; only
    /// the flags facts could be stale. False when esp isn't known at one of the
    /// `ret`s, when a block is entered by dispatch only (nothing is known there), and for a
    /// chunk of a split function. Every other fact about "the function's returns" takes a
    /// `ret` whose esp isn't known to be one.
    pub fn returns_placed(&self) -> bool {
        let c = &self.counts;
        !self.split
            && c.unreached == 0
            && c.rets_elsewhere == 0
            && c.rets_own == c.rets
            && c.ret_slot_stores == 0
            && self.live.escaped_at.range(0..4).next().is_none()
    }

    /// Why the cleanup is unknown.
    pub fn lost(&self) -> Option<Why> {
        match self.sum.cleanup {
            Cleanup::Unknown(w) => Some(w),
            _ => None,
        }
    }
}

/// Functions that share a block at the same address (one's entry may be another's block):
/// an activation of any function in `all` resumed there by dispatch may return from any other
/// function in `returning` (those from which a return can be reached from that block).
/// Stored per shared block rather than as all `(a, b)` pairs so K functions sharing one tail stay
/// O(K) instead of O(K^2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharedBlock {
    /// Every function containing this block address, sorted and unique (`len() >= 2`).
    pub all: Vec<u32>,
    /// Subset of `all` from which a return is reachable from this block, sorted and unique
    /// (non-empty).
    pub returning: Vec<u32>,
}

/// A module's facts, by function entry.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub funcs: BTreeMap<u32, FuncFacts>,
    /// The function each other block start belongs to (the first region that has it).
    pub owner: BTreeMap<u32, u32>,
    /// Per shared block address, the functions that contain it and those that can return from it:
    /// an activation of any `b` in `all` resumed there by dispatch may return from any `a != b`
    /// in `returning`.
    pub shared: Vec<SharedBlock>,
}

impl Facts {
    /// Every function `a` that can return from a block shared with another function `b != a`.
    pub fn shared_returning(&self) -> impl Iterator<Item = u32> + '_ {
        self.shared.iter().flat_map(|g| g.returning.iter().copied())
    }

    /// The `(a, b)` pairs represented by `self.shared` (`a` in `returning`, `b` in `all`, `a != b`).
    #[cfg(test)]
    pub fn shared_pairs(&self) -> BTreeSet<(u32, u32)> {
        let mut pairs = BTreeSet::new();
        for g in &self.shared {
            for &a in &g.returning {
                pairs.extend(g.all.iter().copied().filter(|&b| b != a).map(|b| (a, b)));
            }
        }
        pairs
    }
    /// The function `t` is an entry or a block of.
    pub fn func_of(&self, t: u32) -> Option<u32> {
        match self.funcs.contains_key(&t) {
            true => Some(t),
            false => self.owner.get(&t).copied(),
        }
    }

    /// The bits of the flags word (of `FLAGS_IN`) function `pc` has to be entered with: those
    /// it, a callee or the target of a tail call may read before overwriting them, and those it
    /// may return with that `need` (`return_flags` of these facts) says are read after a
    /// return of it. Every bit for a function without facts. What a trap's context would show
    /// (`Summary::flags_side`) isn't in it.
    pub fn flags_in(&self, need: &ReturnFlags, pc: u32) -> u32 {
        let after = need.need.get(&pc).map_or(FLAGS_IN, |n| n.0);
        self.funcs
            .get(&pc)
            .map_or(FLAGS_IN, |f| f.sum.flags_read | f.sum.flags_pass & after)
    }

    /// The functions `open` names (their address is somewhere) that no direct call or jump in
    /// the regions goes to, and that need arithmetic flags they are entered with (`flags_in`):
    /// their entries and those flags. With no flags handed through a pointer these get none.
    pub fn flags_unfed(&self, need: &ReturnFlags, open: &dyn Fn(u32) -> bool) -> Vec<(u32, u32)> {
        let direct: BTreeSet<u32> = (self.funcs.values().flat_map(|f| &f.sites))
            .filter_map(|s| self.func_of(s.target?))
            .collect();
        (self.funcs.keys())
            .filter(|&&pc| open(pc) && !direct.contains(&pc))
            .map(|&pc| (pc, self.flags_in(need, pc) & ARITH))
            .filter(|&(_, bits)| bits != 0)
            .collect()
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

/// Byte ranges of the stack by their offset from the function's entry esp (0: the return
/// address, 4: the first argument word, below 0: the function's own frame). Sorted, apart;
/// `i32::MIN` and `i32::MAX` stand for "all below" and "all above".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bytes(Vec<(i32, i32)>);

impl Bytes {
    pub fn ranges(&self) -> &[(i32, i32)] {
        &self.0
    }

    fn add(&mut self, lo: i32, hi: i32) {
        if lo >= hi {
            return;
        }
        let mut out = Vec::with_capacity(self.0.len() + 1);
        let (mut lo, mut hi) = (lo, hi);
        let mut placed = false;
        for &(a, b) in &self.0 {
            if b < lo {
                out.push((a, b));
            } else if hi < a {
                if !placed {
                    out.push((lo, hi));
                    placed = true;
                }
                out.push((a, b));
            } else {
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        if !placed {
            out.push((lo, hi));
        }
        self.0 = out;
    }

    fn cut(&mut self, lo: i32, hi: i32) {
        if lo >= hi || !self.meets(lo, hi) {
            return;
        }
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for &(a, b) in &self.0 {
            if b <= lo || hi <= a {
                out.push((a, b));
                continue;
            }
            if a < lo {
                out.push((a, lo));
            }
            if hi < b {
                out.push((hi, b));
            }
        }
        self.0 = out;
    }

    pub fn meets(&self, lo: i32, hi: i32) -> bool {
        self.0.iter().any(|&(a, b)| a < hi && lo < b)
    }

    /// Whether `self` grew.
    fn join(&mut self, o: &Bytes) -> bool {
        let was = self.0.clone();
        for &(a, b) in &o.0 {
            self.add(a, b);
        }
        self.0 != was
    }

    /// The argument words in the ranges: bit `i - 1` for the word at offset `4 * i`, the top
    /// bit for any beyond the 31st.
    pub fn args(&self) -> u32 {
        arg_words_of(&self.0)
    }
}

fn arg_words_of(ranges: &[(i32, i32)]) -> u32 {
    let mut m = 0u32;
    for &(a, b) in ranges {
        let (a, b) = (a.max(4), b);
        if a >= b {
            continue;
        }
        if b > 4 * 32 {
            m |= 1 << 31;
        }
        let (first, last) = (a / 4, ((b.min(4 * 32) - 1) / 4).min(31));
        for i in first..=last {
            m |= 1 << (i - 1);
        }
    }
    m
}

/// Where a value is when a block is entered: a register, or the four bytes of the stack at an
/// offset from the function's entry esp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loc {
    Reg(u8),
    Mem(i32),
}

/// The bits of a value that are the same bits of what was somewhere at the block's entry: a
/// register's low byte written (`mov al, 1`: front.rs `set_reg` masks and merges) leaves the
/// other bits a copy.
type Part = Option<(Loc, u32)>;

/// `p` without the bits outside `m`.
fn masked(p: Part, m: u32) -> Part {
    p.and_then(|(l, n)| (n & m != 0).then_some((l, n & m)))
}

/// Registers and stack bytes whose contents (at a block's entry, at the function's entry) are
/// used later.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub regs: u8,
    /// Per register of `regs`: the bits of it that are used.
    pub bits: [u32; 8],
    pub mem: Bytes,
}

impl Live {
    fn loc(&mut self, l: Option<Loc>) {
        self.part(l.map(|l| (l, !0)), !0)
    }

    /// The bits `bits` of a value are used, of which `p` is what was somewhere.
    fn part(&mut self, p: Part, bits: u32) {
        match masked(p, bits) {
            Some((Loc::Reg(k), m)) => {
                self.regs |= 1 << k;
                self.bits[k as usize] |= m;
            }
            Some((Loc::Mem(d), m)) => {
                for b in (0..4).filter(|b| m & (0xff << (8 * b)) != 0) {
                    self.mem.add(d.saturating_add(b), d.saturating_add(b + 1));
                }
            }
            None => {}
        }
    }

    fn join(&mut self, o: &Live) -> bool {
        let mut changed = false;
        for k in 0..8 {
            changed |= self.bits[k] | o.bits[k] != self.bits[k];
            self.bits[k] |= o.bits[k];
        }
        self.regs |= o.regs;
        self.mem.join(&o.mem) | changed
    }
}

/// The questions the backward pass answers per block: the contents used (`READ`), those a way
/// out that says nothing shows a handler (`SIDE`), those in stack bytes that may be read
/// without that being shown (`SEEN`: by a callee with an unknown number of arguments, through
/// a pointer when the frame's address is somewhere, by a load at a stack offset that isn't
/// known), and per register those a normal return of the function may leave in it
/// (`PASS + k`).
const READ: usize = 0;
const SIDE: usize = 1;
const SEEN: usize = 2;
const PASS: usize = 3;
const NQ: usize = PASS + 8;

/// A stack range a block stored to before some point, and what it stored: a value that was
/// somewhere at the block's entry (four bytes of it), or a computed one.
#[derive(Clone, Copy, Debug)]
struct Cell {
    lo: i32,
    hi: i32,
    src: Option<Loc>,
    /// Stored as one value and not written into since: a load of exactly these bytes gets it.
    whole: bool,
}

/// What a block stored to its frame so far (private frame).
#[derive(Clone, Debug, Default)]
struct Stored(Vec<Cell>);

impl Stored {
    fn store(&mut self, lo: i32, hi: i32, src: Option<Loc>) {
        let mut out = Vec::with_capacity(self.0.len() + 2);
        for c in &self.0 {
            if c.hi <= lo || hi <= c.lo {
                out.push(*c);
                continue;
            }
            if c.lo < lo {
                out.push(Cell {
                    hi: lo,
                    whole: false,
                    ..*c
                });
            }
            if hi < c.hi {
                out.push(Cell {
                    lo: hi,
                    whole: false,
                    ..*c
                });
            }
        }
        out.push(Cell {
            lo,
            hi,
            src,
            whole: true,
        });
        self.0 = out;
    }

    /// A write that may have hit the frame anywhere: no stored value is known to be whole.
    fn blur(&mut self) {
        for c in &mut self.0 {
            c.whole = false;
        }
    }

    /// What a 4-byte load at `d` gets when it is one value: a stored one, or what was there at
    /// the block's entry.
    fn value(&self, d: i32) -> Option<Option<Loc>> {
        let hi = d.saturating_add(4);
        let mut over = self.0.iter().filter(|c| c.lo < hi && d < c.hi);
        match (over.next(), over.next()) {
            (None, _) => Some(Some(Loc::Mem(d))),
            (Some(c), None) if c.whole && c.lo == d && c.hi == hi => Some(c.src),
            _ => None,
        }
    }

    /// The words stored whole so far, as argument words (`Bytes::args`) of a callee whose
    /// entry esp is at `base`.
    fn words(&self, base: i32) -> u32 {
        let mut m = 0;
        for c in self.0.iter().filter(|c| c.whole && c.hi - c.lo == 4) {
            let off = c.lo as i64 - base as i64;
            if off >= 4 && off % 4 == 0 && off / 4 <= 31 {
                m |= 1 << (off / 4 - 1);
            }
        }
        m
    }

    /// A read of `[lo, hi)` now, as a read of what was where at the block's entry.
    fn read(&self, lo: i32, hi: i32, into: &mut Live) {
        let mut rest = Bytes::default();
        rest.add(lo, hi);
        for c in self.0.iter().filter(|c| c.lo < hi && lo < c.hi) {
            into.loc(c.src);
            rest.cut(c.lo, c.hi);
        }
        into.mem.join(&rest);
    }

    /// What is live after this point (`after`), as of the block's entry.
    fn before(&self, after: &Bytes, into: &mut Live) {
        let mut rest = after.clone();
        for c in &self.0 {
            if rest.meets(c.lo, c.hi) {
                into.loc(c.src);
                rest.cut(c.lo, c.hi);
            }
        }
        into.mem.join(&rest);
    }
}

/// An in-region edge for the backward pass.
#[derive(Clone, Debug)]
struct FlowEdge {
    to: usize,
    /// The target's registers as of this block's entry.
    regs: [Part; 8],
    stored: Stored,
    /// A call's continuation: per register the bits the callee may return with as they were
    /// (`Summary::through`), and the registers it may return with a value out of memory
    /// (`Summary::ret_wild`).
    through: [u32; 8],
    wild: u8,
    /// A call's continuation, private frame: the stack below this offset was the callee's.
    below: Option<i32>,
}

impl FlowEdge {
    /// What is live at this block's entry for `after` being live at the edge's target.
    fn before(&self, after: &Live, into: &mut Live) {
        for k in 0..8 {
            into.part(self.regs[k], after.bits[k] & self.through[k]);
        }
        match self.below {
            Some(b) => {
                let mut mem = after.mem.clone();
                mem.cut(i32::MIN, b);
                self.stored.before(&mem, into);
            }
            None => self.stored.before(&after.mem, into),
        }
    }
}

/// The stack below the entry esp (the function's own frame), and from it up (the return
/// address and the arguments): the two parts an address of unknown offset is taken to stay in.
const LOCALS: u8 = 1;
const ARGS: u8 = 2;
/// With one of the two, of esp after a callee whose cleanup isn't known: esp is in that part
/// still, and so is what is stored through it (a push, an outgoing argument), but a load at an
/// offset from it may be of an argument.
const LOST: u8 = 4;
/// With one of the two, of what was a stack address in ebx, esi, edi or ebp before a callee that
/// isn't shown to keep it: a stack address in that part if the callee kept it, and some other
/// pointer if not.
const OTHER: u8 = 8;

fn zone_bytes(zone: u8) -> (i32, i32) {
    match zone {
        LOCALS => (i32::MIN, 0),
        ARGS => (0, i32::MAX),
        _ => (i32::MIN, i32::MAX),
    }
}

#[derive(Clone, Debug)]
struct State {
    regs: [Av; 8],
    /// Registers whose value the function loaded from its own frame.
    via: u8,
    /// The bits of the flags word that may still be the function's incoming ones.
    flags: u32,
    mem: Mem,
    /// Per register that is a stack address at an unknown offset: the part of the stack it is
    /// in (`LOCALS`, `ARGS`; 0: either).
    zone: [u8; 8],
    /// The x87 stack's depth.
    x87: Depth,
    /// Whether any path to this block wrote `[entry_esp + 0..4]` (H430).
    ret_slot_written: bool,
}

impl State {
    /// Keeps what both agree on; whether `self` changed.
    fn join(&mut self, o: &State) -> bool {
        let mut changed = self.via | o.via != self.via
            || self.flags | o.flags != self.flags
            || (o.ret_slot_written && !self.ret_slot_written);
        self.ret_slot_written |= o.ret_slot_written;
        let st = depth_join(self.x87, o.x87);
        changed |= st != self.x87;
        self.x87 = st;
        for (a, b) in self.zone.iter_mut().zip(&o.zone) {
            // Both parts, once one path doesn't say.
            let z = if *a == 0 || *b == 0 { 0 } else { *a | *b };
            changed |= z != *a;
            *a = z;
        }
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
    match (addr.frame().or(addr.was()), size) {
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
        | Op::Cov { .. }
        | Op::Spin(_)
        | Op::Barrier
        | Op::Rdtsc
        | Op::Stmxcsr
        | Op::DosDue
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
        | Op::SegBase(x)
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
        Op::Dos { a, b, state, .. } => {
            f(*a, false);
            f(*b, false);
            state
                .iter()
                .flat_map(|s| s.iter())
                .for_each(|&a| f(a, false))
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
    /// For the backward pass over registers and stack bytes: what the block uses of what was
    /// where at its entry (`READ`, `SIDE`, `PASS + k`), and its edges.
    uses: [Live; NQ],
    /// What it reads if the frame's address is somewhere a pointer or a callee can take it
    /// from, by the part of the stack that address is in (`LOCALS`, `ARGS`).
    uses_escaped: [Live; 2],
    flow: Vec<FlowEdge>,
    /// The parts of the stack an address of which leaves the block's hands; the offsets of
    /// those addresses, and whether one's offset isn't known.
    escaped: u8,
    escaped_at: Vec<i32>,
    escaped_wild: bool,
    /// Same as `escaped*` for `facts_frame.rs`, excluding `EBP` passed directly to a lowered
    /// callee (recorded in `ebp_passed` so `Facts::frames` can ignore opaque `push ebp`/`pop ebp`).
    frame_escaped: u8,
    frame_escaped_at: Vec<i32>,
    frame_escaped_wild: bool,
    ebp_passed: Vec<(u32, u8, Option<i32>)>,
    /// Stores through the FS segment (the thread's exception handler list at `fs:[0]`).
    fs_stores: u32,
    /// Constant targets observed on non-own / split / unknown-ESP `ret` exits (`push T; ret`).
    ret_targets: Vec<u32>,
    /// Dynamic non-constant `push reg; ret` observed in this block.
    ret_unknown: bool,
    /// Registers a normal return of the function may leave with a value out of memory or a
    /// helper that the analysis doesn't follow.
    pass_wild: u8,
    /// The x87 stack's depth at each of the block's returns.
    x87_rets: Vec<Depth>,
    /// The block has a way out that says nothing (`X87_SIDE`).
    x87_side: bool,
    /// `Summary::x87_low` so far.
    x87_low: i16,
    /// An access to the arguments at an unknown offset.
    args_indexed: bool,
    /// The loads and stores: the op, its address, what it touches (facts_frame.rs).
    touch: Vec<(V, V, frame::Touch)>,
    /// Real unknown-offset stack access (excluding `Av::Was(_, CalleeWrites(_, EBP))`).
    any_touch: bool,
    /// Access through `Av::Was(_, CalleeWrites(_, EBP))` (resolved if all callees keep EBP).
    was_ebp_touch: bool,
    /// Highest `d + n` for `ARGS` accesses through `Av::Was(_, CalleeWrites(_, EBP))`.
    was_ebp_top: i32,
    /// Guest memory ops outside `access(op)` that may touch the stack (RepStr, FpuImage,
    /// Fallback, Ext, Dos).
    stacky_mem: bool,
    /// Entry-relative ESP at calls, exits and divide errors in this block.
    op_esp: Vec<(V, Option<i32>)>,
    /// The interpreter runs an instruction for the function.
    steps: bool,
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

    /// A stack address goes somewhere: the part of the stack it is in, and its offset from
    /// the entry esp when that is known.
    fn escapes(&mut self, how: Escape, zone: u8, at: Option<i32>) {
        self.counts.escapes += 1;
        self.escape.get_or_insert(how);
        let z = match zone & (LOCALS | ARGS) {
            0 => LOCALS | ARGS,
            z => z,
        };
        self.escaped |= z;
        self.frame_escaped |= z;
        match at {
            Some(d) => {
                self.escaped_at.push(d);
                self.frame_escaped_at.push(d);
            }
            None => {
                self.escaped_wild = true;
                self.frame_escaped_wild = true;
            }
        }
    }

    /// Passing `EBP` holding a frame address to a direct lowered callee `callee`: counts as a
    /// strict escape for `facts::analyze`, while `Facts::frames` may discount it when `callee` is
    /// proved to treat incoming `EBP` as an opaque callee-saved cookie.
    fn escapes_ebp_call(&mut self, callee: u32, zone: u8, at: Option<i32>) {
        self.counts.escapes += 1;
        self.escape.get_or_insert(Escape::Passed);
        let z = match zone & (LOCALS | ARGS) {
            0 => LOCALS | ARGS,
            z => z,
        };
        self.escaped |= z;
        match at {
            Some(d) => self.escaped_at.push(d),
            None => self.escaped_wild = true,
        }
        self.ebp_passed.push((callee, z, at));
    }
}

/// A point in a block's walk, for its edges, exits and calls.
struct Point<'a> {
    mem: &'a Mem,
    stored: &'a Stored,
    x87: Depth,
    ret_written: bool,
}

/// A guest memory access: the address, the part of the stack an address of unknown offset is
/// in, and the size (None: any length, or a write that may not happen).
struct Place {
    addr: Av,
    zone: u8,
    size: Option<i32>,
}

/// What a callee does with the registers and the stack it is entered with: the registers it
/// uses, those a way out of it
/// that says nothing shows, its argument words (`Summary::args`), the registers it may return
/// with as they were, and whether it returns at all.
struct Takes {
    live: u8,
    /// Per register of `live` and `seen`: the bits (`Summary::live_bits`).
    live_bits: [u32; 8],
    /// Registers whose value it may leave where a callee or a pointer can read it
    /// (`Summary::live_exposed`).
    seen: u8,
    /// `Summary::ret_wild`.
    wild: u8,
    side: u8,
    args: u32,
    /// Per register: the bits it may return with as they were (`Summary::through`).
    through: [u32; 8],
    returns: bool,
}

impl Takes {
    const ANYTHING: Takes = Takes {
        live: 0xff,
        live_bits: [!0; 8],
        seen: 0,
        wild: 0xff,
        side: 0xff,
        args: 1 << 31,
        through: [!0; 8],
        returns: true,
    };

    fn join(self, other: Self) -> Self {
        let bits = |t: &Takes, k: usize| {
            if (t.live | t.seen) & (1 << k) != 0 {
                t.live_bits[k]
            } else {
                0
            }
        };
        Takes {
            live: self.live | other.live,
            live_bits: std::array::from_fn(|k| bits(&self, k) | bits(&other, k)),
            seen: self.seen | other.seen,
            wild: self.wild | other.wild,
            side: self.side | other.side,
            args: self.args | other.args,
            through: std::array::from_fn(|k| self.through[k] | other.through[k]),
            returns: self.returns || other.returns,
        }
    }
}

/// The size of the access `access` finds.
fn access_size(op: &Op) -> Option<i32> {
    Some(match op {
        Op::Load { size, .. }
        | Op::Store { size, .. }
        | Op::Swap { size, .. }
        | Op::Locked { size, .. }
        | Op::CmpXchg { size, .. } => *size as i32,
        Op::Load64(_) | Op::Store64(..) | Op::CmpXchg8 { .. } => 8,
        Op::X87(X87::LoadF64(_) | X87::StoreF64(_) | X87::Arith(..) | X87::Com(_)) => 8,
        Op::Load128(_) | Op::Store128(..) | Op::MaskMov { .. } => 16,
        _ => return None,
    })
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
    pops: Option<&'a pops::Solved>,
    intra_ret: Vec<bool>,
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
    /// The bits of the value that are what was somewhere at the block's entry; all of them
    /// when it is just that.
    part: Vec<Part>,
    /// Bits of the value that are zero whatever it is.
    zeros: Vec<u32>,
    /// A stack address: the part of the stack it is in (`LOCALS`, `ARGS`, both).
    zone: Vec<u8>,
    /// Out of memory or a helper's state by a way the analysis doesn't follow.
    wild: Vec<bool>,
    /// Syntactic constant value (only from `Op::Const` and pure ops on such, never from data flow).
    lit: Vec<Option<u32>>,
}

impl Vals {
    fn at(&self, v: V) -> Av {
        self.av
            .get(v as usize)
            .copied()
            .unwrap_or(Av::Unknown(Why::Computed))
    }

    fn lit(&self, v: V) -> Option<u32> {
        self.lit.get(v as usize).copied().flatten()
    }

    /// Syntactic constant target (`target`) and, when absent, any dataflow-only `Av::Const`
    /// target (`maybe`).
    fn maybe_target(&self, v: V) -> (Option<u32>, Option<u32>) {
        let target = self.lit(v);
        let maybe = match self.at(v) {
            Av::Const(t) if target.is_none() => Some(t),
            _ => None,
        };
        (target, maybe)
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

    fn wild(&self, v: V) -> bool {
        self.wild.get(v as usize).copied().unwrap_or(true)
    }

    fn part(&self, v: V) -> Part {
        self.part.get(v as usize).copied().flatten()
    }

    /// Where the value was at the block's entry, when it is just that.
    fn src(&self, v: V) -> Option<Loc> {
        match self.part(v) {
            Some((l, m)) if m == !0 => Some(l),
            _ => None,
        }
    }

    fn zeros(&self, v: V) -> u32 {
        self.zeros.get(v as usize).copied().unwrap_or(0)
    }

    fn zone(&self, v: V) -> u8 {
        self.zone.get(v as usize).copied().unwrap_or(LOCALS | ARGS)
    }

    /// The parts of the stack a state's registers point into.
    fn zones(&self, args: &[V; NP]) -> [u8; 8] {
        std::array::from_fn(|k| match self.at(args[k]) {
            Av::Stack(_) => match self.zone(args[k]) {
                z if z & (LOCALS | ARGS) == LOCALS | ARGS => 0,
                z => z,
            },
            Av::Entry(r, d) if r as usize == ESP => {
                if d < 0 {
                    LOCALS
                } else {
                    ARGS
                }
            }
            Av::Was(d, _) => OTHER | if d < 0 { LOCALS } else { ARGS },
            _ => 0,
        })
    }

    /// The registers of a state as of the block's entry.
    fn parts(&self, args: &[V; NP]) -> [Part; 8] {
        std::array::from_fn(|k| self.part(args[k]))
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
/// `stack`: the ones it hands a stack address back in (`Summary::ret_stack`). ebx, esi, edi
/// or ebp that isn't shown to be kept may still be what it was: a frame address stays one for
/// the code that goes on using it (`Av::Was`).
fn after_call(regs: &[Av; 8], kept: u8, stack: u8, why: impl Fn(u8) -> Why) -> [Av; 8] {
    std::array::from_fn(|k| {
        let w = why(k as u8);
        if kept & (1 << k) != 0 {
            regs[k]
        } else if stack & (1 << k) != 0 {
            Av::Stack(w)
        } else if SAVED & (1 << k) == 0 {
            Av::Unknown(w)
        } else {
            match regs[k].frame().or(regs[k].was()) {
                Some(d) => Av::Was(d, w),
                None => regs[k].lose(w),
            }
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
            part: Vec::with_capacity(ops.len()),
            zeros: Vec::with_capacity(ops.len()),
            zone: Vec::with_capacity(ops.len()),
            wild: Vec::with_capacity(ops.len()),
            lit: Vec::with_capacity(ops.len()),
        };
        let mut mem = input.mem.clone();
        let mut stored = Stored::default();
        // The values that are an address in the FS segment.
        let mut fs: Vec<V> = Vec::new();
        // The values a stack address was subtracted from: subtracted in turn, they give it back.
        let mut less: Vec<V> = Vec::new();
        // The `bad` of the block's last DivError; the registers at its last RepStr.
        let mut div_bad: Option<V> = None;
        let mut rep: Option<[Av; 8]> = None;
        // The incoming bits in the flags word the block's last helper (divide error, rep) got.
        let mut helper_flags: Option<u32> = None;
        // The x87 stack's depth.
        let mut st = input.x87;
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::StoreState(S_FTOP, _) => st = depth(0, st.1 | X87_OWN),
                Op::X87(x) => {
                    let by = match x {
                        X87::PushF32(_)
                        | X87::PushF64(..)
                        | X87::LoadF64(_)
                        | X87::PushSt(_)
                        | X87::PushI32(_)
                        | X87::PushI64(..)
                        | X87::PushF80(..) => 1,
                        X87::Pop => -1,
                        _ => 0,
                    };
                    out.x87_low = x87_low(out.x87_low, st, x87_takes(x));
                    st = depth(st.0 + by, st.1);
                }
                Op::FpuImage(k, _) => match k {
                    FpuImage::Xtract => {
                        out.x87_low = x87_low(out.x87_low, st, 1);
                        st = depth(st.0 + 1, st.1);
                    }
                    FpuImage::Bld => st = depth(st.0 + 1, st.1),
                    FpuImage::Bstp => {
                        out.x87_low = x87_low(out.x87_low, st, 1);
                        st = depth(st.0 - 1, st.1);
                    }
                    FpuImage::FxSave | FpuImage::Stenv(_) | FpuImage::MmxSync(_) => {}
                    FpuImage::Ldenv(_)
                    | FpuImage::Save(_)
                    | FpuImage::Rstor(_)
                    | FpuImage::FxRstor => st = depth(0, st.1 | X87_OWN),
                },
                Op::DivError { .. } => st = depth(st.0, st.1 | X87_DIV),
                Op::Fallback { .. } | Op::Ext { .. } => st = depth(0, st.1 | X87_UNKNOWN),
                _ => {}
            }
            let a = |v: V| vals.at(v);
            if let Some((addr, store)) = access(op) {
                let c = &mut out.counts;
                let av = a(addr);
                let sz = access_size(op);
                if store { &mut c.stores } else { &mut c.loads }.count(av);
                let t = frame::Touch::of(av, sz);
                if let (Av::Was(d, Why::CalleeWrites(_, k)), Some(n)) = (av, sz)
                    && k as usize == EBP
                {
                    match d.checked_add(n) {
                        None => out.any_touch = true,
                        Some(hi) if d < 0 && hi > 0 => out.any_touch = true,
                        Some(hi) => {
                            out.was_ebp_touch = true;
                            if d >= 0 {
                                out.was_ebp_top = out.was_ebp_top.max(hi);
                            }
                        }
                    }
                } else if t == frame::Touch::Any {
                    out.any_touch = true;
                }
                out.touch.push((i as V, addr, t));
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
                // `xor eax, eax`, `sub eax, eax`: zero, whatever the register held.
                Op::Bin(Bin::Xor | Bin::Sub, x, y) if x == y => {
                    forwards = true;
                    Av::Const(0)
                }
                // `or eax, -1`, `and eax, 0`: the same.
                Op::Bin(Bin::Or, x, y) if a(*x) == Av::Const(!0) || a(*y) == Av::Const(!0) => {
                    forwards = true;
                    Av::Const(!0)
                }
                Op::Bin(Bin::And, x, y) if a(*x) == Av::Const(0) || a(*y) == Av::Const(0) => {
                    forwards = true;
                    Av::Const(0)
                }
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
                        (Av::Was(d, w), Av::Const(c)) => Av::Was(
                            if add {
                                d.wrapping_add(c as i32)
                            } else {
                                d.wrapping_sub(c as i32)
                            },
                            w,
                        ),
                        (Av::Const(c), Av::Was(d, w)) if add => {
                            Av::Was(d.wrapping_add(c as i32), w)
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
                        _ if !add && less.contains(y) => Av::Stack(Why::Computed),
                        // The distance between two addresses is no address.
                        _ => Av::Unknown(p.why().or(q.why()).unwrap_or(Why::Computed)),
                    };
                    if !add && !p.stacky() && q.stacky()
                        || add && (less.contains(x) || less.contains(y)) && !v.stacky()
                    {
                        less.push(i as V);
                    }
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
                        out.escapes(Escape::Stored, vals.zone(*val), v.frame().or(v.was()));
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
                    out.stacky_mem |= a(*addr).stacky();
                    mem_write(mode, &mut mem, a(*addr), None);
                    Av::Unknown(Why::Computed)
                }
                // Through edi, any length, up or down.
                Op::RepStr { movs, state, .. } => {
                    let (s, _) = vals.state(state);
                    out.stacky_mem |= s[EDI].stacky() || (*movs && s[ESI].stacky());
                    out.may_write |= written(&s);
                    mem_write(mode, &mut mem, s[EDI], None);
                    rep = Some(s);
                    Av::Unknown(Why::Computed)
                }
                Op::DivError { bad, state, .. } => {
                    out.op_esp.push((i as V, a(state[ESP]).frame()));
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
                Op::Fallback { .. } | Op::Ext { .. } | Op::Dos { .. } => {
                    out.stacky_mem = true;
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
                | Op::Cov { .. }
                | Op::PortIn(_)
                | Op::DosDue
                | Op::SegBase(_)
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
                | Op::Stmxcsr
                | Op::Packed { .. }
                | Op::PackedLane { .. }
                | Op::FCmp64(..)
                | Op::LoadSlot(_)
                | Op::StoreSlot(..) => Av::Unknown(Why::Computed),
                Op::BrIf(_, t) | Op::Br(t) => {
                    if let Target::Out(x) = t {
                        out.op_esp.push((i as V, a(x.state[ESP]).frame()));
                    }
                    let at = Point {
                        mem: &mem,
                        stored: &stored,
                        x87: st,
                        ret_written: input.ret_slot_written || out.counts.ret_slot_stores > 0,
                    };
                    self.target(bi, t, i, ops, &vals, &at, &mut out);
                    Av::Unknown(Why::Computed)
                }
                Op::Call(c) => {
                    out.op_esp.push((i as V, a(c.exit.state[ESP]).frame()));
                    let at = Point {
                        mem: &mem,
                        stored: &stored,
                        x87: st,
                        ret_written: input.ret_slot_written || out.counts.ret_slot_stores > 0,
                    };
                    self.call(c, i, &vals, &at, &mut out);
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
                    let (mut reads, mut exposed, mut zone) = (0, false, 0);
                    inputs(op, |v, addr| {
                        reads |= read_bit(a(v));
                        if !addr && !own && a(v).stacky() {
                            exposed = true;
                            zone |= vals.zone(v);
                        }
                    });
                    out.reads |= reads;
                    if exposed {
                        out.escapes(Escape::Computed, zone, None);
                    }
                }
            }
            // Syntactic constant: known purely from constants in the emitted code (`Op::Const`
            // and pure operations on them), never from data flow (`Param`, frame load, state
            // load, or a call's result). Only a syntactic constant may justify treating another
            // operand or bit as unused (`undef`) in emitted IR.
            let lit = |v: V| vals.lit(v);
            let lit_val: Option<u32> = match op {
                Op::Const(c) => Some(*c),
                Op::Bin(Bin::Xor | Bin::Sub, x, y) if x == y => Some(0),
                Op::Bin(Bin::And, x, y) if lit(*x) == Some(0) || lit(*y) == Some(0) => Some(0),
                Op::Bin(Bin::Or, x, y) if lit(*x) == Some(!0) || lit(*y) == Some(!0) => Some(!0),
                Op::Bin(b, x, y) => match (lit(*x), lit(*y)) {
                    (Some(p), Some(q)) => match b {
                        Bin::Add => Some(p.wrapping_add(q)),
                        Bin::Sub => Some(p.wrapping_sub(q)),
                        Bin::And => Some(p & q),
                        Bin::Or => Some(p | q),
                        Bin::Xor => Some(p ^ q),
                        Bin::Mul => Some(p.wrapping_mul(q)),
                        Bin::Shl if q < 32 => Some(p << q),
                        Bin::ShrU if q < 32 => Some(p >> q),
                        Bin::ShrS if q < 32 => Some(((p as i32) >> q) as u32),
                        Bin::Eq => Some((p == q) as u32),
                        Bin::Ne => Some((p != q) as u32),
                        Bin::LtU => Some((p < q) as u32),
                        Bin::LeU => Some((p <= q) as u32),
                        Bin::GtU => Some((p > q) as u32),
                        Bin::GeU => Some((p >= q) as u32),
                        Bin::LtS => Some(((p as i32) < (q as i32)) as u32),
                        Bin::LeS => Some(((p as i32) <= (q as i32)) as u32),
                        Bin::GtS => Some(((p as i32) > (q as i32)) as u32),
                        Bin::GeS => Some(((p as i32) >= (q as i32)) as u32),
                        _ => None,
                    },
                    _ => None,
                },
                Op::Eqz(x) => lit(*x).map(|c| (c == 0) as u32),
                Op::Select(c, x, y) => match lit(*c) {
                    Some(0) => lit(*y),
                    Some(_) => lit(*x),
                    None => None,
                },
                _ => None,
            };
            // The incoming flags: the word through the ops that keep its bits apart (masks,
            // shifts by a syntactic constant, or, xor, select); any other use reads the bits
            // the value holds. Edges, exits and calls account for their state themselves.
            let t = |v: V| vals.taint(v);
            let mut read = |bits: u32| out.flag_use(FlagUse::Read, bits, Why::FlagRead);
            let ft = match op {
                Op::Param(P_FLAGS) => Taint::word(input.flags),
                // After a helper: the word it was handed. Otherwise (a host step) taken as the
                // incoming word still.
                Op::LoadState(S_FLAGS) => Taint::word(helper_flags.unwrap_or(FLAGS_IN)),
                Op::Bin(Bin::Xor | Bin::Sub, x, y) if x == y => Taint::NONE,
                Op::Bin(b @ (Bin::And | Bin::Or | Bin::Xor), x, y) => {
                    match (b, lit(*x), lit(*y)) {
                        (Bin::And, _, Some(c)) => t(*x).and(c),
                        (Bin::And, Some(c), _) => t(*y).and(c),
                        // Any other mask keeps each bit in its place too: the carry out of
                        // `adc eax, 0` is the carry in where the sum wraps, a shift by cl of zero
                        // leaves the word as it was.
                        _ => t(*x).with(t(*y)).unwrap_or_else(|| {
                            read(t(*x).bits | t(*y).bits);
                            Taint::NONE
                        }),
                    }
                }
                Op::Bin(b @ (Bin::Shl | Bin::ShrU | Bin::ShrS), x, y) => match lit(*y) {
                    // An arithmetic shift of a value with a bit at the top spreads it.
                    Some(c) if c < 32 && !(*b == Bin::ShrS && t(*x).and(1 << 31).bits != 0) => {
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
            // Registers and stack bytes. A value is what was somewhere at the block's entry
            // only as a copy: a register as it came in, a 4-byte load of frame bytes (private
            // frame: of what the block stored there too), a select of the same thing twice.
            // A mask by a constant and a merge with bits that are zero keep the bits they let
            // through a copy (a register's low byte read or written). Any other op uses what
            // its inputs were; a store to the frame at a known offset (private frame, four
            // bytes) only puts the value there. Edges, exits and calls account for their
            // state themselves.
            let p = |v: V| vals.part(v);
            let private = mode == Mode::Private;
            let mut used = Live::default();
            let mut part: Part = None;
            let zeros = match (op, lit_val) {
                (_, Some(c)) => !c,
                (Op::Bin(Bin::And, x, y), _) => vals.zeros(*x) | vals.zeros(*y),
                (Op::Bin(Bin::Or | Bin::Xor, x, y), _) | (Op::Select(_, x, y), _) => {
                    vals.zeros(*x) & vals.zeros(*y)
                }
                (Op::Bin(Bin::Shl, x, y), _) => match lit(*y) {
                    Some(c) if c < 32 => vals.zeros(*x) << c | !(!0u32 << c),
                    _ => 0,
                },
                (
                    Op::Load {
                        size,
                        signed: false,
                        ..
                    },
                    _,
                ) if *size < 4 => !0u32 << (8 * *size as u32),
                _ => 0,
            };
            // Out of memory or a helper, and not a copy the analysis follows: it may be any
            // value the function was entered with, back from where a store put it.
            let mut wild = false;
            match op {
                Op::Param(k) if (*k as usize) < 8 => part = Some((Loc::Reg(*k as u8), !0)),
                Op::Br(_) | Op::Call(_) => {}
                Op::BrIf(c, _) => used.part(p(*c), !0),
                // A syntactic constant whatever the other operand holds (`xor eax, eax`,
                // `and eax, 0`, `or eax, -1`, or constant ops on syntactic constants). Never
                // drop an operand based on a dataflow-only `Av::Const`: the emitted IR still
                // reads the register or slot, so passing `undef` for it would miscompile.
                Op::Bin(..) if lit_val.is_some() => {}
                // The bits a syntactic constant mask lets through are the input's.
                Op::Bin(Bin::And, x, y) => match (lit(*x), lit(*y)) {
                    (_, Some(c)) => part = masked(p(*x), c),
                    (Some(c), _) => part = masked(p(*y), c),
                    _ => {
                        used.part(p(*x), !vals.zeros(*y));
                        used.part(p(*y), !vals.zeros(*x));
                    }
                },
                // Where one input's bits are zero the other's come through; the rest are
                // computed from both. Of two inputs out of different places one is followed.
                Op::Bin(Bin::Or | Bin::Xor, x, y) => {
                    let (zx, zy) = (vals.zeros(*x), vals.zeros(*y));
                    let (px, py) = (masked(p(*x), zy), masked(p(*y), zx));
                    let (keep_x, keep_y) = match (px, py) {
                        (Some((l, _)), Some((o, _))) if l == o => (true, true),
                        (Some((_, m)), Some((_, n))) => {
                            let x = m.count_ones() >= n.count_ones();
                            (x, !x)
                        }
                        _ => (px.is_some(), py.is_some()),
                    };
                    part = match (px, py) {
                        (Some((l, m)), Some((_, n))) if keep_x && keep_y => Some((l, m | n)),
                        _ if keep_x => px,
                        _ if keep_y => py,
                        _ => None,
                    };
                    used.part(p(*x), if keep_x { !zy } else { !0 });
                    used.part(p(*y), if keep_y { !zx } else { !0 });
                }
                Op::Select(c, x, y) => {
                    let div = div_bad == Some(*c)
                        && matches!(ops.get(*x as usize), Some(Op::LoadState(_)));
                    if div {
                        part = p(*y);
                        wild = vals.wild(*y);
                    } else {
                        used.part(p(*c), !0);
                        if p(*x) == p(*y) {
                            part = p(*x);
                        } else {
                            used.part(p(*x), !0);
                            used.part(p(*y), !0);
                        }
                        wild = vals.wild(*x) || vals.wild(*y);
                    }
                }
                Op::LoadSlot(_) => wild = true,
                Op::LoadState(off) => {
                    wild = true;
                    if *off == S_FS {
                        fs.push(i as V);
                    }
                }
                Op::Bin(Bin::Add, x, y) if fs.contains(x) || fs.contains(y) => {
                    fs.push(i as V);
                    used.part(p(*x), !0);
                    used.part(p(*y), !0);
                }
                Op::Load { size, addr, .. } => {
                    used.part(p(*addr), !0);
                    let one = a(*addr)
                        .frame()
                        .filter(|_| *size == 4)
                        .and_then(|d| stored.value(d));
                    match one {
                        // A copy of what is there; its use is the read.
                        Some(v) if private => part = v.map(|l| (l, !0)),
                        _ => {
                            wild = true;
                            let (at, zone) = (a(*addr), vals.zone(*addr));
                            self.reads_mem(at, zone, Some(*size as i32), &stored, &mut out)
                        }
                    }
                }
                Op::Store { size, addr, val } => {
                    used.part(p(*addr), !0);
                    out.fs_stores += fs.contains(addr) as u32;
                    let keeps = private && *size == 4 && a(*addr).frame().is_some();
                    let v = if keeps { vals.src(*val) } else { None };
                    if v.is_none() {
                        // The bytes it writes; a value that is a copy in some bits only isn't
                        // followed into the frame.
                        used.part(p(*val), !0u32 >> (32 - 8 * (*size as u32).clamp(1, 4)));
                        out.counts.partial_stores += (keeps && p(*val).is_some()) as u32;
                    }
                    let to = Place {
                        addr: a(*addr),
                        zone: vals.zone(*addr),
                        size: Some(*size as i32),
                    };
                    self.writes_mem(to, v, &mut stored, &mut out);
                }
                Op::RepStr { movs, state, .. } => {
                    // ecx, edi, and eax (stos) or esi (movs); a copy reads through esi.
                    let from = vals.parts(state);
                    used.part(from[1], !0);
                    used.part(from[EDI], !0);
                    used.part(from[if *movs { ESI } else { 0 }], !0);
                    if *movs {
                        let esi = state[ESI];
                        self.reads_mem(a(esi), vals.zone(esi), None, &stored, &mut out);
                    }
                    let edi = state[EDI];
                    let to = Place {
                        addr: a(edi),
                        zone: vals.zone(edi),
                        size: None,
                    };
                    self.writes_mem(to, None, &mut stored, &mut out);
                }
                Op::DivError { y, state, .. } => {
                    used.part(p(*y), !0);
                    // The handler's context has every register; it ran on this stack.
                    for l in vals.parts(state) {
                        out.uses[SIDE].part(l, !0);
                    }
                    if !self.opt.div_side {
                        stored.blur();
                    }
                }
                // An image's size depends on its kind, and so does whether it is read or written.
                Op::FpuImage(_, addr) => {
                    used.part(p(*addr), !0);
                    let (at, zone) = (a(*addr), vals.zone(*addr));
                    self.reads_mem(at, zone, None, &stored, &mut out);
                    let to = Place {
                        addr: at,
                        zone,
                        size: None,
                    };
                    self.writes_mem(to, None, &mut stored, &mut out);
                }
                Op::Fallback { .. } | Op::Ext { .. } | Op::Dos { .. } => {
                    inputs(op, |v, _| used.part(p(v), !0));
                    stored.read(i32::MIN, i32::MAX, &mut used);
                    stored.blur();
                }
                _ => {
                    inputs(op, |v, _| used.part(p(v), !0));
                    wild = matches!(op, Op::CmpXchg8Hi(_));
                    if let Some((addr, store)) = access(op) {
                        wild = true;
                        let size = access_size(op);
                        let (at, zone) = (a(addr), vals.zone(addr));
                        // An exchange, a locked op and a compare-and-exchange read the bytes too.
                        let both = matches!(
                            op,
                            Op::Swap { .. }
                                | Op::Locked { .. }
                                | Op::CmpXchg { .. }
                                | Op::CmpXchg8 { .. }
                        );
                        if !store || both {
                            self.reads_mem(at, zone, size, &stored, &mut out);
                        }
                        if store {
                            // A masked move and a compare-and-exchange may leave the bytes.
                            let may = matches!(
                                op,
                                Op::MaskMov { .. } | Op::CmpXchg { .. } | Op::CmpXchg8 { .. }
                            );
                            let size = if may { None } else { size };
                            let to = Place {
                                addr: at,
                                zone,
                                size,
                            };
                            self.writes_mem(to, None, &mut stored, &mut out);
                        }
                    }
                }
            }
            out.uses[READ].join(&used);
            let zone = match val {
                Av::Entry(k, d) if k as usize == ESP => {
                    if d < 0 {
                        LOCALS
                    } else {
                        ARGS
                    }
                }
                Av::Was(d, _) => OTHER | if d < 0 { LOCALS } else { ARGS },
                Av::Stack(_) => match op {
                    Op::Param(k) => match input.zone.get(*k as usize) {
                        Some(&z) if z != 0 => z,
                        _ => LOCALS | ARGS,
                    },
                    Op::Bin(_, x, y) | Op::Select(_, x, y) => {
                        let of = |v: V| if a(v).stacky() { vals.zone(v) } else { 0 };
                        match of(*x) | of(*y) {
                            0 => LOCALS | ARGS,
                            z => z,
                        }
                    }
                    _ => LOCALS | ARGS,
                },
                _ => 0,
            };
            vals.av.push(val);
            vals.via.push(via);
            vals.ft.push(ft);
            vals.part.push(part);
            vals.zeros.push(zeros);
            vals.zone.push(zone);
            vals.wild.push(wild);
            vals.lit.push(lit_val);
        }
        out
    }

    /// A read of guest memory at `addr` (`size` None: of any length from there), as a use of
    /// what was on the stack at the block's entry. Through a pointer that is no stack address
    /// it reads the frame only if the frame's address is somewhere to take it from
    /// (`Found::uses_escaped`).
    fn reads_mem(&self, addr: Av, zone: u8, size: Option<i32>, stored: &Stored, out: &mut Found) {
        // Through a register a callee isn't shown to keep: the slot, if it kept it.
        let kept = match addr {
            Av::Was(d, _) => Av::Entry(ESP as u8, d),
            a => a,
        };
        if addr.was().is_some() || zone & OTHER != 0 {
            // And if it didn't, a load through some other pointer.
            for (i, z) in [LOCALS, ARGS].into_iter().enumerate() {
                let (lo, hi) = zone_bytes(z);
                stored.read(lo, hi, &mut out.uses_escaped[i]);
            }
        }
        match (kept.frame(), size) {
            (Some(d), Some(n)) => stored.read(d, d.saturating_add(n), &mut out.uses[READ]),
            _ if addr.stacky() => {
                let zone = match addr.frame() {
                    Some(d) if d < 0 => LOCALS,
                    Some(_) => ARGS,
                    None if zone & LOST != 0 => 0,
                    None => zone & (LOCALS | ARGS),
                };
                // Which bytes isn't shown.
                for z in [LOCALS, ARGS] {
                    if zone & z != 0 || zone == 0 {
                        let (lo, hi) = zone_bytes(z);
                        stored.read(lo, hi, &mut out.uses[SEEN]);
                    }
                }
                if zone & ARGS != 0 || zone == 0 {
                    out.args_indexed = true;
                }
            }
            _ => {
                for (i, z) in [LOCALS, ARGS].into_iter().enumerate() {
                    let (lo, hi) = zone_bytes(z);
                    stored.read(lo, hi, &mut out.uses_escaped[i]);
                }
            }
        }
    }

    /// A write to guest memory at `addr` (`size` None: of any length, or one that may not
    /// happen), of `src` when it is a whole value that was somewhere at the block's entry.
    fn writes_mem(&self, to: Place, src: Option<Loc>, stored: &mut Stored, out: &mut Found) {
        let Place { addr, zone, size } = to;
        if let (Some(d), Some(n)) = (addr.was(), size) {
            // Through a register a callee isn't shown to keep. Kept, it is a store to the
            // slot; not kept, one through some other pointer, which leaves the slot as it
            // was: what the slot held may be read still, and what it holds now isn't known.
            let hi = d.saturating_add(n);
            if self.opt.mode == Mode::Private {
                stored.read(d, hi, &mut out.uses[SEEN]);
                stored.store(d, hi, None);
            }
            return;
        }
        match (addr.frame(), size) {
            (Some(d), Some(n)) => {
                let hi = d.saturating_add(n);
                out.counts.ret_slot_stores += (d < 4 && hi > 0) as u32;
                if self.opt.mode == Mode::Private {
                    stored.store(d, hi, src);
                }
            }
            _ if addr.stacky() => {
                stored.blur();
                let zone = match addr.frame() {
                    Some(d) if d < 0 => LOCALS,
                    Some(_) => ARGS,
                    None => zone & (LOCALS | ARGS),
                };
                if zone & ARGS != 0 || zone == 0 {
                    out.args_indexed = true;
                }
            }
            _ => {}
        }
    }

    /// A way out with nothing known after it: every register and the whole stack may be read,
    /// and any register may come back to the function's caller as it is.
    fn everything(vals: &Vals, state: &[V; NP], stored: &Stored, out: &mut Found) {
        for k in 0..8 {
            out.uses[READ].part(vals.part(state[k]), !0);
            Self::passes(vals, state, k, !0, out);
        }
        stored.read(i32::MIN, i32::MAX, &mut out.uses[READ]);
    }

    /// The bits `bits` of register `k` of `state` are what the function's caller gets back
    /// in them.
    fn passes(vals: &Vals, state: &[V; NP], k: usize, bits: u32, out: &mut Found) {
        out.uses[PASS + k].part(vals.part(state[k]), bits);
        if vals.wild(state[k]) {
            out.pass_wild |= 1 << k;
        }
    }

    /// What the callee at a call or jump does with the registers and the stack it is entered
    /// with. `pointer`: the target is in a register or in memory, and is taken for a function
    /// (a call; a jump with esp at the entry esp under `Options::pointer_tails`). None:
    /// nothing is known of the target and nothing follows from where it is reached (a jump
    /// to code that wasn't lowered, any other jump through a pointer).
    fn takes(&self, target: Option<u32>, at: u32, call: bool, pointer: bool) -> Option<Takes> {
        if let Some(Callee::Sum(s)) = target.map(|t| (self.callee)(t)) {
            let keeps = if self.opt.callee_keeps { SAVED } else { 0 };
            return Some(Takes {
                live: s.live & !s.live_exposed,
                live_bits: s.live_bits,
                seen: s.live_exposed,
                wild: s.ret_wild,
                side: s.live_side,
                args: s.args,
                through: s.through(keeps),
                returns: s.cleanup != Cleanup::NoReturn,
            });
        }
        match (self.outside)(at).map(|w| w & FLAGS_IN) {
            // A Windows function that captures or restores a context.
            Some(FLAGS_IN) => Some(Takes::ANYTHING),
            // Any other Windows function: its arguments are on the stack.
            Some(_) => Some(Takes {
                live: 0,
                live_bits: [0; 8],
                seen: 0,
                wild: 0,
                side: 0,
                args: 1 << 31,
                through: POINTER_PASS_OUTSIDE,
                returns: true,
            }),
            None if target.is_none() && pointer => Some(Takes {
                live: self.opt.pointer_regs[0],
                live_bits: [!0; 8],
                seen: self.opt.pointer_regs[3],
                wild: self.opt.pointer_regs[4],
                side: self.opt.pointer_regs[1],
                args: 1 << 31,
                through: std::array::from_fn(|k| match k {
                    ESP => !0,
                    _ if self.opt.pointer_regs[2] & (1 << k) == 0 => 0,
                    _ => self.opt.pointer_pass[k],
                }),
                returns: true,
            }),
            // A function that wasn't lowered.
            None if call => Some(Takes::ANYTHING),
            None => None,
        }
    }

    /// Like `takes`, joining the pointer rule with a dataflow-only `maybe` target so neither
    /// a middle entry's arbitrary target nor the primary path's target (which may not be open or
    /// lowered) is under-approximated.
    fn takes_joined(
        &self,
        target: Option<u32>,
        maybe: Option<u32>,
        at: u32,
        call: bool,
        pointer: bool,
    ) -> Option<Takes> {
        if target.is_some() || maybe.is_none() {
            return self.takes(target, at, call, pointer);
        }
        let p = self.takes(None, at, call, pointer)?;
        let t = self.takes(maybe, at, call, false)?;
        Some(p.join(t))
    }

    /// The callee's reads of its arguments, with its entry esp at `esp` (an offset from this
    /// function's entry esp); `top`: where an unknown number of them ends at the latest.
    fn takes_args(args: u32, esp: Option<i32>, top: i32, stored: &Stored, out: &mut Found) {
        let known = args & !(1 << 31);
        let Some(e) = esp else {
            if args != 0 {
                let q = if known != 0 { READ } else { SEEN };
                stored.read(i32::MIN, top, &mut out.uses[q]);
            }
            return;
        };
        for i in (1..32).filter(|i| known & (1 << (i - 1)) != 0) {
            let lo = e.saturating_add(4 * i);
            stored.read(lo, lo.saturating_add(4), &mut out.uses[READ]);
        }
        if args != known {
            stored.read(e.saturating_add(4), top, &mut out.uses[SEEN]);
        }
    }

    /// Whether `x`'s return pops the function's own return address (unmodified `[entry_esp + 0]`,
    /// or placed by `facts_pops::own`, H403/H430). With ESP unknown there, any 4-byte load counts
    /// (H470).
    fn own_return(&self, x: &Exit, ops: &[Op], vals: &Vals, ret_written: bool) -> bool {
        let Some(Op::Load { size: 4, addr, .. }) = ops.get(x.pc as usize) else {
            return false;
        };
        let placed = self.pops.is_some_and(|p| p.own.contains(&x.at));
        let overwritten = (vals.through(x.pc) || ret_written) && !placed;
        match vals.at(*addr) {
            Av::Entry(k, 0) => k as usize == ESP && !overwritten,
            Av::Unknown(_) | Av::Stack(_) | Av::Was(..) => vals.at(x.state[ESP]).why().is_some(),
            _ => false,
        }
    }

    /// If `x.pc` loads a 4-byte word from an address stored to earlier in the same block `ops`,
    /// return `Some(Some(c))` when that store wrote a constant `c`, or `Some(None)` when it wrote
    /// a non-constant value (H401, H402).
    fn same_block_ret_store(x: &Exit, ops: &[Op]) -> Option<Option<u32>> {
        let Some(Op::Load { size: 4, addr, .. }) = ops.get(x.pc as usize) else {
            return None;
        };
        let mut found = None;
        for op in ops.get(..x.pc as usize).unwrap_or(&[]) {
            if let Op::Store {
                size: 4,
                addr: a,
                val,
            } = *op
                && a == *addr
            {
                found = Some(match ops.get(val as usize) {
                    Some(Op::Const(c)) => Some(*c),
                    _ => None,
                });
            }
        }
        found
    }

    /// The exit goes to a word it pops: a `ret`, and not a jump through a pointer.
    fn pops(x: &Exit, ops: &[Op]) -> bool {
        let op = |v: V| ops.get(v as usize);
        match (op(x.pc), op(x.state[ESP])) {
            (Some(Op::Load { size: 4, addr, .. }), Some(Op::Bin(Bin::Add, a, _))) => a == addr,
            _ => false,
        }
    }

    /// The incoming flags at a way out of the region.
    fn exit_flags(&self, x: &Exit, ops: &[Op], vals: &Vals, ret_written: bool, out: &mut Found) {
        let (word, regs) = vals.flag_state(&x.state);
        out.flag_use(FlagUse::Read, regs | vals.bits(x.pc), Why::FlagRead);
        // A Windows function at the end of the jump: what it is said to read.
        let said = (self.outside)(x.at).unwrap_or(FLAGS_IN);
        match x.kind {
            // A chunk of a split function: a `ret` with a constant address is the jump to a
            // sibling chunk (front.rs `Formed::with_siblings`), as is EXIT_CHUNK (`with_chunks`);
            // one that pops its address is taken for the function's return (esp isn't the
            // function's entry esp in a chunk).
            EXIT_RET | EXIT_CHUNK if self.r.split => match vals.lit(x.pc) {
                Some(t) => {
                    out.flag_use(FlagUse::Sibling, word, Why::Split);
                    out.siblings.push(t);
                }
                _ if Self::pops(x, ops) => out.flag_use(FlagUse::Pass, word, Why::FlagReturned),
                _ if self.opt.table_side && Self::table_default(x, ops) => {}
                // An indirect jump, perhaps to a sibling.
                _ => out.flag_use(FlagUse::Read, word, Why::IndirectJump),
            },
            EXIT_JUMP | EXIT_NEXT if self.r.split => out.flag_use(FlagUse::Read, word, Why::Split),
            EXIT_RET if self.own_return(x, ops, vals, ret_written) => {
                out.flag_use(FlagUse::Pass, word, Why::FlagReturned)
            }
            EXIT_RET => out.flag_use(FlagUse::Read, word, Why::RetElsewhere),
            EXIT_JUMP | EXIT_NEXT => {
                let (target, maybe) = vals.maybe_target(x.pc);
                match target {
                    Some(t) => match (self.callee)(t) {
                        Callee::Sum(s) => {
                            out.flag_use(FlagUse::Read, word & s.flags_read, Why::CalleeFlags(t));
                            out.flag_use(FlagUse::Side, word & s.flags_side, Why::CalleeFlags(t));
                            out.flag_use(FlagUse::Pass, word & s.flags_pass, Why::CalleeFlags(t));
                        }
                        Callee::None => {
                            out.flag_use(FlagUse::Read, word & said, Why::TailNotLowered(t))
                        }
                    },
                    None if maybe.is_none()
                        && self.opt.table_side
                        && Self::table_default(x, ops) => {}
                    None => {
                        let [mut read, mut side, mut pass] = if (self.outside)(x.at).is_none()
                            && self.pointer_tail(x, vals.at(x.state[ESP]))
                        {
                            self.opt.pointer
                        } else {
                            [said, 0, 0]
                        };
                        if let Some(m) = maybe {
                            match (self.callee)(m) {
                                Callee::Sum(s) => {
                                    read |= s.flags_read;
                                    side |= s.flags_side;
                                    pass |= s.flags_pass;
                                }
                                Callee::None => read |= said,
                            }
                        }
                        out.flag_use(FlagUse::Read, word & read, Why::IndirectJump);
                        out.flag_use(FlagUse::Side, word & side, Why::IndirectJump);
                        out.flag_use(FlagUse::Pass, word & pass, Why::IndirectJump);
                    }
                }
            }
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

    fn target(
        &self,
        bi: usize,
        t: &Target,
        i: usize,
        ops: &[Op],
        vals: &Vals,
        at: &Point,
        out: &mut Found,
    ) {
        match t {
            Target::Block(e) => {
                let (regs, via) = vals.state(&e.args);
                out.may_write |= written(&regs);
                let (flags, in_regs) = vals.flag_state(&e.args);
                out.flag_use(FlagUse::Read, in_regs, Why::FlagRead);
                // A poll comes back to the edge's target with the state as it left: no use of
                // the flags beyond what the target makes of them.
                out.counts.side_poll += e.poll.is_some() as u32;
                out.flow.push(FlowEdge {
                    to: e.to as usize,
                    regs: vals.parts(&e.args),
                    stored: at.stored.clone(),
                    through: [!0; 8],
                    wild: 0,
                    below: None,
                });
                out.edges.push((
                    e.to as usize,
                    State {
                        regs,
                        via,
                        flags,
                        mem: at.mem.clone(),
                        zone: vals.zones(&e.args),
                        x87: at.x87,
                        ret_slot_written: at.ret_written,
                    },
                ));
            }
            Target::Out(x) => {
                self.exit_uses(x, ops, vals, at.stored, at.ret_written, out);
                self.exit_x87(bi, x, ops, vals, at.x87, at.ret_written, out);
                self.exit(x, i, ops, vals, at.ret_written, out)
            }
        }
    }

    /// The x87 stack's depth after the callee at `target` (None: through a pointer), called or
    /// jumped to at `at` with the depth `st` (`X87_NONE`: the callee doesn't return).
    fn x87_after(&self, target: Option<u32>, at: u32, st: Depth, out: &mut Found) -> Depth {
        if let Some(Callee::Sum(s)) = target.map(|t| (self.callee)(t)) {
            out.x87_low = x87_low(out.x87_low, st, -(s.x87_low as i16));
            return depth(st.0 + s.x87_net as i16, st.1 | s.x87_st);
        }
        match ((self.outside)(at), target) {
            (Some(said), _) => {
                let takes = match said & (OUT_ST_TAKES_1 | OUT_ST_TAKES_2) {
                    0 => 0,
                    OUT_ST_TAKES_1 => 1,
                    _ => 2,
                };
                out.x87_low = x87_low(out.x87_low, st, takes);
                x87_said(said, st)
            }
            (None, None) => depth(0, st.1 | X87_POINTER),
            (None, Some(_)) => depth(0, st.1 | X87_UNKNOWN),
        }
    }

    fn x87_after_joined(
        &self,
        target: Option<u32>,
        maybe: Option<u32>,
        at: u32,
        st: Depth,
        out: &mut Found,
    ) -> Depth {
        if target.is_some() || maybe.is_none() {
            return self.x87_after(target, at, st, out);
        }
        let p = self.x87_after(None, at, st, out);
        let t = self.x87_after(maybe, at, st, out);
        depth_join(p, t)
    }

    /// The x87 stack at a way out of the region: a return's depth, and what the code that goes
    /// on for the function may do to it.
    fn exit_x87(
        &self,
        bi: usize,
        x: &Exit,
        ops: &[Op],
        vals: &Vals,
        st: Depth,
        ret_written: bool,
        out: &mut Found,
    ) {
        let lose = |why: u8, out: &mut Found| {
            out.x87_rets.push(depth(0, st.1 | why));
        };
        match x.kind {
            EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK if self.r.split => lose(X87_UNKNOWN, out),
            // H273 / H303: an intra-frame `push target; ret` (or any ret not popping this frame's
            // return address) jumps to an arbitrary target whose x87 stack effect is unknown.
            // A function whose returns are all proved by `facts_pops` to return the caller's own
            // return address (`Sum::Moved`, e.g. `__SEH_epilog` / `_chkstk`) keeps its x87 depth.
            EXIT_RET
                if !self
                    .pops
                    .is_some_and(|p| matches!(p.sum, pops::Sum::Moved(_)))
                    && (self.intra_ret.get(bi).copied().unwrap_or(false)
                        || !self.own_return(x, ops, vals, ret_written)) =>
            {
                lose(X87_UNKNOWN, out)
            }
            EXIT_RET => out.x87_rets.push(st),
            EXIT_JUMP | EXIT_NEXT => {
                let (target, maybe) = vals.maybe_target(x.pc);
                if target.is_none()
                    && maybe.is_none()
                    && self.opt.table_side
                    && Self::table_default(x, ops)
                {
                    return;
                }
                if target.is_none() && x.incomplete {
                    return lose(X87_UNKNOWN, out);
                }
                let st = self.x87_after_joined(target, maybe, x.at, st, out);
                out.x87_rets.push(st);
            }
            // A breakpoint.
            EXIT_TRAP if (self.outside)(x.at) == Some(0) => {}
            // What the interpreter runs there isn't known, and it goes on for the function.
            EXIT_TRAP | EXIT_GAP | EXIT_GUARD => out.x87_side = true,
            // A call's or a divide's other way out: theirs to account for.
            EXIT_UNWIND | EXIT_ENTRY => {}
            _ => lose(X87_UNKNOWN, out),
        }
    }

    /// The exit is a complete jump table's arm for an address that isn't in the table: its block
    /// branched on the same address being one of the table's (front.rs `End::JmpInd`). Returns
    /// `false` when the table is marked incomplete (`x.incomplete`), because the default exit is
    /// then a live runtime path to the dispatcher.
    fn table_default(x: &Exit, ops: &[Op]) -> bool {
        if x.incomplete {
            return false;
        }
        ops.iter().any(|op| {
            let Op::BrIf(c, Target::Block(_)) = op else {
                return false;
            };
            matches!(ops.get(*c as usize), Some(Op::Bin(Bin::Eq, v, k))
                if *v == x.pc && matches!(ops.get(*k as usize), Some(Op::Const(_))))
        })
    }

    /// The jump `x` through a pointer, with esp at the entry esp, is a tail call. Not one through
    /// a table with a case nobody found: that is the function's own code, which reads and changes
    /// what it likes (deusex-web issue 3429).
    fn pointer_tail(&self, x: &Exit, esp: Av) -> bool {
        self.opt.pointer_tails && !x.incomplete && esp == Av::Entry(ESP as u8, 0)
    }

    /// The registers and stack bytes a way out of the region uses, shows or returns with.
    fn exit_uses(
        &self,
        x: &Exit,
        ops: &[Op],
        vals: &Vals,
        stored: &Stored,
        ret_written: bool,
        out: &mut Found,
    ) {
        let srcs = vals.parts(&x.state);
        out.uses[READ].part(vals.part(x.pc), !0);
        let esp = vals.at(x.state[ESP]);
        match x.kind {
            EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK if self.r.split => {
                Self::everything(vals, &x.state, stored, out)
            }
            EXIT_RET if !self.own_return(x, ops, vals, ret_written) => {
                Self::everything(vals, &x.state, stored, out)
            }
            EXIT_RET => {
                for k in 0..8 {
                    Self::passes(vals, &x.state, k, !0, out);
                }
            }
            EXIT_JUMP | EXIT_NEXT => {
                let (target, maybe) = vals.maybe_target(x.pc);
                if target.is_none()
                    && maybe.is_none()
                    && self.opt.table_side
                    && Self::table_default(x, ops)
                {
                    for l in srcs {
                        out.uses[SIDE].part(l, !0);
                    }
                    return;
                }
                let tail = self.pointer_tail(x, esp);
                let Some(t) = self.takes_joined(target, maybe, x.at, false, tail) else {
                    return Self::everything(vals, &x.state, stored, out);
                };
                for (k, l) in srcs.iter().enumerate() {
                    if t.live & (1 << k) != 0 {
                        out.uses[READ].part(*l, t.live_bits[k]);
                    }
                    if t.seen & (1 << k) != 0 {
                        out.uses[SEEN].part(*l, t.live_bits[k]);
                    }
                    if t.side & (1 << k) != 0 {
                        out.uses[SIDE].part(*l, !0);
                    }
                    if t.returns && t.through[k] != 0 {
                        Self::passes(vals, &x.state, k, t.through[k], out);
                    }
                }
                if t.returns {
                    out.pass_wild |= t.wild;
                }
                // The jump pushes nothing: the target's arguments start where esp is.
                Self::takes_args(t.args, esp.frame(), i32::MAX, stored, out);
            }
            // A breakpoint's context is no reader (as for the flags).
            EXIT_TRAP if (self.outside)(x.at) == Some(0) => {}
            EXIT_TRAP | EXIT_GAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY => {
                for l in srcs {
                    out.uses[SIDE].part(l, !0);
                }
            }
            _ => Self::everything(vals, &x.state, stored, out),
        }
    }

    fn exit(
        &self,
        x: &Exit,
        i: usize,
        ops: &[Op],
        vals: &Vals,
        ret_written: bool,
        out: &mut Found,
    ) {
        self.exit_flags(x, ops, vals, ret_written, out);
        out.leaves |= !matches!(
            x.kind,
            EXIT_TRAP | EXIT_GAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY
        );
        let (mut regs, via) = vals.state(&x.state);
        let pc = vals.at(x.pc);
        let jump = |target, maybe| Site {
            at: x.at,
            kind: SiteKind::Jump,
            target,
            maybe,
            reached: true,
            esp_known: regs[ESP].frame().is_some(),
            flags_dead: false,
            flags_carry_only: false,
            cont: None,
            after: [0; 3],
            outside: (self.outside)(x.at).map(|w| w & FLAGS_IN),
            regs_after: [0; 3],
            bits_after: [0; 8],
            esp: regs[ESP].frame(),
            reread: 0,
            pushed: 0,
            popped: Popped::Unknown,
            to_ret: matches!(
                ops.get(x.pc as usize),
                Some(Op::Load { size: 4, addr, .. }) if vals.at(*addr) == Av::Entry(ESP as u8, 0)
            ),
        };
        match x.kind {
            EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK if self.r.split => {
                out.lost.push((i, Why::Split));
                // A jump to a sibling chunk stays in the function, and a `ret` returns from it;
                // a jump out of it is a tail call as from any function. The front end leaves
                // for a sibling and for an address out of a pointer with `EXIT_RET` too, or for
                // a sibling with `EXIT_CHUNK`.
                let (target, maybe) = vals.maybe_target(x.pc);
                let (target, maybe) = match target {
                    Some(_) if matches!(x.kind, EXIT_RET | EXIT_CHUNK) => return,
                    Some(t) => (Some(t), None),
                    None if x.kind == EXIT_RET && Self::pops(x, ops) => {
                        // H402: if the split chunk itself wrote the popped slot in this block
                        // (`push T; ret` or `push reg; ret`), record `T` or mark `ret_unknown`.
                        if let Some(stored) = Self::same_block_ret_store(x, ops) {
                            match stored {
                                Some(t) => out.ret_targets.push(t),
                                None => out.ret_unknown = true,
                            }
                        }
                        return;
                    }
                    None if maybe.is_none()
                        && self.opt.table_side
                        && Self::table_default(x, ops) =>
                    {
                        return;
                    }
                    None => (None, maybe),
                };
                out.sites.push(jump(target, maybe));
                out.conts.push(None);
            }
            EXIT_RET => {
                out.counts.rets += 1;
                let placed = self.pops.is_some_and(|p| p.own.contains(&x.at));
                out.may_write |= written(&regs);
                // The address popped has to be the one the function was entered with: the
                // 4-byte load at the entry esp, unmodified (H403). With esp unknown there, the
                // return counts as one, and the cleanup is unknown for esp's reason.
                let from = match ops.get(x.pc as usize) {
                    Some(Op::Load { size: 4, addr, .. }) => Some(vals.at(*addr)),
                    _ => None,
                };
                if let Some(from) = from {
                    out.counts.ret_loads += 1;
                    out.counts.ret_loads_frame += from.frame().is_some() as u32;
                }
                let ret_slot_overwritten = (vals.through(x.pc) || ret_written) && !placed;
                match from {
                    Some(Av::Entry(k, 0)) if k as usize == ESP && !ret_slot_overwritten => {
                        out.counts.rets_own += 1
                    }
                    Some(Av::Unknown(_) | Av::Stack(_) | Av::Was(..))
                        if regs[ESP].why().is_some() =>
                    {
                        // H402: if the popped slot was written in this block (`push T; ret` or
                        // `push reg; ret` after an unknown-pop call), propagate return regs to `T`
                        // or mark `ret_unknown`.
                        if let Some(stored) = Self::same_block_ret_store(x, ops) {
                            match stored {
                                Some(t) => out.ret_targets.push(t),
                                None => out.ret_unknown = true,
                            }
                        }
                        // The function's equations place it (failed equations are already
                        // cleared to `Sum::Unknown` by `facts_pops::function`, H388).
                        if let Some(pops::Sum::Own(n)) = self.pops.filter(|_| placed).map(|p| p.sum)
                        {
                            out.counts.rets_own += 1;
                            regs[ESP] = Av::Entry(ESP as u8, n.wrapping_add(4));
                        }
                    }
                    _ => {
                        out.counts.rets_elsewhere += 1;
                        out.lost.push((i, Why::RetElsewhere));
                        // H401: only skip `ret_unknown` when the popped word ITSELF is a proven
                        // constant; unrelated constant stores in the function must never clear it.
                        match pc {
                            Av::Const(t) => out.ret_targets.push(t),
                            _ => match Self::same_block_ret_store(x, ops) {
                                Some(Some(t)) => out.ret_targets.push(t),
                                _ => out.ret_unknown = true,
                            },
                        }
                        return;
                    }
                }
                out.reads |= returned(&regs);
                out.rets.push((regs, via));
            }
            EXIT_JUMP | EXIT_NEXT => {
                out.reads |= read_bit(pc);
                let (target, maybe) = vals.maybe_target(x.pc);
                let Some(t) = target else {
                    if maybe.is_none() && self.opt.table_side && Self::table_default(x, ops) {
                        out.counts.side_table += 1;
                    } else {
                        out.sites.push(jump(None, maybe));
                        out.conts.push(None);
                        out.lost.push((i, Why::IndirectJump));
                    }
                    return;
                };
                out.counts.tails += 1;
                out.sites.push(jump(Some(t), None));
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
                    (Av::Unknown(w) | Av::Stack(w) | Av::Was(_, w), _) => Av::Stack(w),
                    (_, Cleanup::Unknown(_)) => Av::Stack(Why::CalleeCleanup(t)),
                    (Av::Entry(k, d), Cleanup::Known(n)) => {
                        Av::Entry(k, d.wrapping_add(4).wrapping_add(n))
                    }
                    (Av::Const(c), Cleanup::Known(n)) => {
                        Av::Const(c.wrapping_add(4).wrapping_add(n as u32))
                    }
                };
                let kept = s.kept | if self.opt.callee_keeps { SAVED } else { 0 };
                let mut after = after_call(&regs, kept, s.ret_stack, |k| Why::CalleeWrites(t, k));
                after[ESP] = esp;
                out.reads |= returned(&after);
                out.rets.push((after, via));
            }
            EXIT_TRAP => {
                out.counts.side_trap += 1;
                // Not a breakpoint.
                out.steps |= (self.outside)(x.at) != Some(0);
            }
            EXIT_GAP => out.counts.side_gap += 1,
            EXIT_GUARD => out.counts.side_guard += 1,
            EXIT_UNWIND | EXIT_ENTRY => out.counts.side_other += 1,
            // The JIT's kinds (EXIT_CALL, EXIT_FLOW, its polls and notes).
            _ => out.lost.push((i, Why::NotTc)),
        }
    }

    fn call(&self, c: &Call, i: usize, vals: &Vals, at: &Point, out: &mut Found) {
        let mem = at.mem;
        let (regs, via) = vals.state(&c.exit.state);
        // The return address the call pushes, over the one the function was entered with.
        out.counts.ret_slot_stores += regs[ESP].frame().is_some_and(|d| 0 < d && d < 8) as u32;
        let pc = vals.at(c.exit.pc);
        let (target, maybe) = vals.maybe_target(c.exit.pc);
        out.sites.push(Site {
            at: c.exit.at,
            kind: SiteKind::Call,
            target,
            maybe,
            reached: true,
            esp_known: regs[ESP].frame().is_some(),
            flags_dead: c.flags_dead,
            flags_carry_only: c.flags_carry_only,
            cont: c
                .cont
                .and_then(|b| self.r.blocks.get(b as usize).map(|b| b.pc)),
            // Until the function's blocks are solved (`function`).
            after: [FLAGS_IN, 0, 0],
            outside: (self.outside)(c.exit.at).map(|w| w & FLAGS_IN),
            regs_after: [ALL, 0, 0],
            bits_after: [!0; 8],
            esp: regs[ESP].frame(),
            reread: !0,
            popped: self
                .pops
                .and_then(|p| p.sites.get(&c.exit.at))
                .map_or(Popped::Unknown, |s| s.popped),
            pushed: regs[ESP]
                .frame()
                .map_or(0, |d| at.stored.words(d.saturating_sub(4))),
            to_ret: false,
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
                if let Some(m) = maybe {
                    match (self.callee)(m) {
                        Callee::Sum(ms) => {
                            s.flags_read |= ms.flags_read;
                            s.flags_side |= ms.flags_side;
                            s.flags_pass |= ms.flags_pass;
                            s.reads |= ms.reads;
                            s.may_write |= ms.may_write;
                            s.ret_stack |= ms.ret_stack;
                        }
                        Callee::None => {
                            s.flags_read = FLAGS_IN;
                            s.reads = ALL;
                            s.may_write = ALL;
                        }
                    }
                }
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
        let x87_st = self.x87_after_joined(target, maybe, c.exit.at, at.x87, out);
        if c.cont.is_none() {
            // What runs after the callee isn't in the region.
            out.x87_rets.push(depth(0, x87_st.1 | X87_UNKNOWN));
        }
        // A Windows function: it reads what it is said to, and returns none of them.
        if let (Some(said), Some(_)) = ((self.outside)(c.exit.at), unknown) {
            if maybe.is_none() {
                [s.flags_read, s.flags_side, s.flags_pass] = [said & FLAGS_IN, 0, 0];
            } else {
                s.flags_read |= said & FLAGS_IN;
            }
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
        // taken to read eax, ecx and edx (register arguments), not the ones it has to keep;
        // a dataflow `maybe` target also joins what that target may read.
        let mut reads = match unknown {
            Some(_) => SCRATCH,
            None => s.reads | s.live,
        };
        if let Some(m) = maybe {
            reads |= match (self.callee)(m) {
                Callee::Sum(ms) => ms.reads | ms.live | ms.live_side,
                Callee::None => ALL,
            };
        }
        for k in (0..8).filter(|&k| k != ESP && reads & (1 << k) != 0 && regs[k].stacky()) {
            let at = regs[k].frame().or(regs[k].was());
            if k == EBP
                && unknown.is_none()
                && (self.outside)(c.exit.at).is_none()
                && let Some(t) = target
            {
                out.escapes_ebp_call(t, vals.zone(c.exit.state[k]), at);
            } else {
                out.escapes(Escape::Passed, vals.zone(c.exit.state[k]), at);
            }
        }
        // The registers and the stack the callee uses: its arguments start above the return
        // address the host pushes, and with an unknown number of them they end in this
        // function's frame. It may read the frame through a pointer if the frame's address is
        // somewhere.
        let srcs = vals.parts(&c.exit.state);
        out.uses[READ].part(vals.part(c.exit.pc), !0);
        let takes = self
            .takes_joined(target, maybe, c.exit.at, true, true)
            .unwrap_or(Takes::ANYTHING);
        for (k, l) in srcs.iter().enumerate() {
            if takes.live & (1 << k) != 0 {
                out.uses[READ].part(*l, takes.live_bits[k]);
            }
            if takes.seen & (1 << k) != 0 {
                out.uses[SEEN].part(*l, takes.live_bits[k]);
            }
            if takes.side & (1 << k) != 0 {
                out.uses[SIDE].part(*l, !0);
            }
        }
        let entry_esp = regs[ESP].frame().map(|d| d.saturating_sub(4));
        Self::takes_args(takes.args, entry_esp, 0, at.stored, out);
        for (i, z) in [LOCALS, ARGS].into_iter().enumerate() {
            let (lo, hi) = zone_bytes(z);
            at.stored.read(lo, hi, &mut out.uses_escaped[i]);
        }
        if s.cleanup == Cleanup::NoReturn {
            return;
        }
        let t = target.unwrap_or(0);
        let Some(cont) = c.cont else {
            // On at the return address by dispatch: out of the function, or in a sibling chunk.
            Self::everything(vals, &c.exit.state, at.stored, out);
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
        let mut after = after_call(&regs, kept, s.ret_stack, |k| {
            unknown.unwrap_or(Why::CalleeWrites(t, k))
        });
        // The host pushes the return address; the callee pops it and its cleanup.
        after[ESP] = match (regs[ESP], s.cleanup) {
            (Av::Unknown(w), _) => Av::Unknown(w),
            (Av::Stack(w), _) => Av::Stack(w),
            (p, Cleanup::Unknown(_)) => p.lose(unknown.unwrap_or(Why::CalleeCleanup(t))),
            (Av::Entry(k, d), Cleanup::Known(n)) => Av::Entry(k, d.wrapping_add(n)),
            (Av::Was(d, w), Cleanup::Known(n)) => Av::Was(d.wrapping_add(n), w),
            (Av::Const(c), Cleanup::Known(n)) => Av::Const(c.wrapping_add(n as u32)),
            (p, Cleanup::NoReturn) => p,
        };
        let solved = self.pops.and_then(|p| p.sites.get(&c.exit.at));
        let placed = solved.and_then(|s| s.esp);
        if let (Some(d), None) = (placed, after[ESP].frame()) {
            after[ESP] = Av::Entry(ESP as u8, d);
        }
        if let (Some(d), true) = (solved.and_then(|s| s.ebp), after[EBP].why().is_some()) {
            after[EBP] = Av::Entry(ESP as u8, d);
        }
        // Private frame: the callee leaves the frame at and above the call's esp alone (its
        // own arguments too); what is below is its to use. With esp unknown the slots can't
        // be placed.
        let mut m = mem.clone();
        match regs[ESP].frame() {
            Some(d) => m.retain(|&(o, _)| o >= d),
            None => m.clear(),
        }
        out.flow.push(FlowEdge {
            to: cont as usize,
            regs: srcs,
            stored: at.stored.clone(),
            through: takes.through,
            wild: takes.wild,
            below: regs[ESP].frame().filter(|_| self.opt.mode == Mode::Private),
        });
        // A register the callee hands a stack address back in may point anywhere in the
        // frame; one it isn't shown to keep that pointed into the frame may point there still,
        // or be some other pointer (`OTHER`). esp after a cleanup that isn't known is taken
        // to be in the same part still (a callee pops its own arguments, which the caller put
        // in its own frame), and a load at an offset from it to be anywhere (`LOST`).
        let mut zone = vals.zones(&c.exit.state);
        for k in (0..8).filter(|&k| k != ESP && kept & (1 << k) == 0) {
            if s.ret_stack & (1 << k) != 0 {
                zone[k] = 0;
            } else if zone[k] != 0 {
                zone[k] |= OTHER;
            }
        }
        if matches!(s.cleanup, Cleanup::Unknown(_)) && zone[ESP] != 0 {
            zone[ESP] |= LOST;
        }
        for k in [ESP, EBP] {
            if let (Some(d), Some(_)) = (after[k].frame(), solved) {
                zone[k] = if d < 0 { LOCALS } else { ARGS };
            }
        }
        out.edges.push((
            cont as usize,
            State {
                regs: after,
                via: via & (kept | 1 << ESP),
                flags: word & s.flags_pass,
                mem: m,
                zone,
                x87: x87_st,
                ret_slot_written: at.ret_written || out.counts.ret_slot_stores > 0,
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
    pops: Option<&pops::Solved>,
) -> FuncFacts {
    let n = r.blocks.len();
    let w = Walk {
        r,
        opt,
        callee,
        outside,
        pops,
        intra_ret: crate::llvm::intra_frame_ret_blocks_with(r, &|t| match (callee)(t) {
            Callee::Sum(s) => match s.cleanup {
                Cleanup::Known(n) if n >= 0 => Some(n),
                _ => None,
            },
            Callee::None => None,
        }),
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
            zone: [0; 8],
            x87: (0, 0),
            ret_slot_written: false,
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
    let mut x87_st: Option<Depth> = None;
    let mut x87_side = false;
    let mut x87_low = 0i16;
    let mut lost: Option<Why> = entry.is_none().then_some(Why::NotTc);
    let mut conts = Vec::new();
    let (mut may_write, mut reads) = (0u8, 0u8);
    let (mut esp_lost, mut escape) = (None, None);
    let mut flags = [0u32; 3];
    let mut flags_why = lost;
    let mut blocks = Vec::with_capacity(n);
    let mut uses: Vec<[Live; NQ]> = Vec::with_capacity(n);
    let mut uses_escaped: Vec<[Live; 2]> = Vec::with_capacity(n);
    let mut flow: Vec<Vec<FlowEdge>> = Vec::with_capacity(n);
    let mut lv = LiveFacts::default();
    let mut touch = Vec::with_capacity(n);
    let mut steps = false;
    let mut any_touch = false;
    let mut was_ebp_touch = false;
    let mut was_ebp_top = 0i32;
    let mut stacky_mem = false;
    let mut frame_escaped = 0u8;
    let mut frame_escaped_at = BTreeSet::new();
    let mut frame_escaped_wild = false;
    let mut ebp_passed: Vec<(u32, u8, Option<i32>)> = Vec::new();
    // A block entered by dispatch: esp is a stack address, ebp may be one.
    let mut nowhere = State {
        regs: [Av::Unknown(Why::Dispatch); 8],
        via: 0,
        flags: FLAGS_IN,
        mem: Vec::new(),
        zone: [0; 8],
        x87: (0, X87_UNKNOWN),
        ret_slot_written: false,
    };
    nowhere.regs[ESP] = Av::Stack(Why::Dispatch);
    nowhere.regs[EBP] = Av::Stack(Why::Dispatch);
    let mut ret_targets = BTreeSet::new();
    let mut ret_unknown = false;
    for (bi, st) in states.iter().enumerate() {
        let mut f = w.block(bi, st.as_ref().unwrap_or(&nowhere));
        uses.push(std::mem::take(&mut f.uses));
        uses_escaped.push(std::mem::take(&mut f.uses_escaped));
        flow.push(std::mem::take(&mut f.flow));
        touch.push(std::mem::take(&mut f.touch));
        steps |= f.steps;
        any_touch |= f.any_touch;
        was_ebp_touch |= f.was_ebp_touch;
        was_ebp_top = was_ebp_top.max(f.was_ebp_top);
        stacky_mem |= f.stacky_mem;
        if st.is_some() {
            lv.escaped |= f.escaped;
            lv.escaped_at.extend(f.escaped_at.iter().copied());
            lv.escaped_wild |= f.escaped_wild;
            frame_escaped |= f.frame_escaped;
            frame_escaped_at.extend(f.frame_escaped_at.iter().copied());
            frame_escaped_wild |= f.frame_escaped_wild;
            ebp_passed.extend(f.ebp_passed.iter().copied());
            lv.fs_stores += f.fs_stores;
            lv.ret_wild |= f.pass_wild;
            lv.args_indexed |= f.args_indexed;
        }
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
        counts.ret_slot_stores += c.ret_slot_stores;
        counts.partial_stores += c.partial_stores;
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
        ret_targets.extend(f.ret_targets);
        ret_unknown |= f.ret_unknown;
        x87_side |= f.x87_side;
        x87_low = x87_low.min(f.x87_low);
        for &d in f.x87_rets.iter().filter(|d| d.1 != X87_NONE) {
            x87_st = Some(x87_st.map_or(d, |h| depth_join(h, d)));
        }
    }
    if x87_side {
        x87_st = Some(x87_st.map_or((0, X87_SIDE), |d| depth(d.0, d.1 | X87_SIDE)));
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
    // The registers and stack bytes used: per block what it uses of what was where at its
    // entry, then backward over the edges. A read through a pointer, and any callee, reads the
    // part of the stack an address of which the function let go of.
    for (u, esc) in uses.iter_mut().zip(&uses_escaped) {
        for (i, z) in [LOCALS, ARGS].into_iter().enumerate() {
            if lv.escaped & z != 0 {
                u[SEEN].join(&esc[i]);
            }
        }
    }
    loop {
        let mut changed = false;
        for bi in (0..n).rev() {
            for e in flow[bi].iter().filter(|e| e.to < n) {
                for q in 0..NQ {
                    let mut before = Live::default();
                    e.before(&uses[e.to][q], &mut before);
                    changed |= uses[bi][q].join(&before);
                }
            }
        }
        if !changed {
            break;
        }
    }
    // What a callee returned out of memory may come back from this function too.
    for e in flow.iter().flatten().filter(|e| e.to < n && e.wild != 0) {
        for k in 0..8 {
            if uses[e.to][PASS + k].regs & e.wild != 0 {
                lv.ret_wild |= 1 << k;
            }
        }
    }
    lv.ret_wild &= ALL;
    // (used or returned in another register, shown, returned in the same register, in bytes
    // a callee or a pointer may read)
    let regs_of = |l: &[Live; NQ]| {
        let (mut used, mut same) = (l[READ].regs, 0);
        for k in 0..8 {
            same |= l[PASS + k].regs & (1 << k);
            used |= l[PASS + k].regs & !(1 << k);
        }
        [
            used & ALL,
            l[SIDE].regs & ALL,
            same & ALL,
            l[SEEN].regs & ALL,
        ]
    };
    let mem_of = |l: &[Live; NQ]| {
        let mut m = Bytes::default();
        for q in l {
            m.join(&q.mem);
        }
        m
    };
    for (s, cont) in sites.iter_mut().zip(&conts) {
        let esp = s.esp;
        let (SiteKind::Call, Some(l)) = (s.kind, cont.and_then(|b| uses.get(b))) else {
            continue;
        };
        let [used, side, same, seen] = regs_of(l);
        s.regs_after = [used | seen, side, same];
        s.bits_after = std::array::from_fn(|k| {
            let other = (0..8).filter(|&j| j != k);
            l[READ].bits[k]
                | l[SEEN].bits[k]
                | l[SIDE].bits[k]
                | other.fold(0, |m, j| m | l[PASS + j].bits[k])
        });
        // The callee's argument word `i` is at `esp - 4 + 4 * i` here.
        s.reread = esp.map_or(!0, |d| {
            let by = d.saturating_sub(4);
            let moved = |x: i32| match x {
                i32::MIN | i32::MAX => x,
                _ => x.saturating_sub(by),
            };
            let m = mem_of(l);
            arg_words_of(
                &m.ranges()
                    .iter()
                    .map(|&(a, b)| (moved(a), moved(b)))
                    .collect::<Vec<_>>(),
            )
        });
    }
    match entry {
        Some(e) => {
            let l = &uses[e];
            [lv.regs, lv.side, lv.survive, lv.exposed] = regs_of(l);
            let m = mem_of(l);
            lv.args = m.args();
            let mut frame = l[READ].mem.clone();
            frame.cut(0, i32::MAX);
            lv.frame = frame;
        }
        None => {
            lv.regs = ALL;
            lv.side = ALL;
            lv.survive = ALL;
            lv.args = 1 << 31;
        }
    }
    let enters = (r.blocks.iter().enumerate())
        .map(|(bi, b)| {
            let (l, f) = (&uses[bi], &live[bi]);
            let [used, side, same, seen] = regs_of(l);
            // A block that is only entered by dispatch: what it calls wasn't looked at.
            let wild = if states[bi].is_some() {
                lv.ret_wild
            } else {
                0xff
            };
            Enter {
                pc: b.pc,
                flags: strict(f),
                regs: [used, side, same | wild | !ALL, seen & !used, wild],
                pass: std::array::from_fn(|k| match (wild | !ALL) >> k & 1 {
                    0 => l[PASS + k].bits[k],
                    _ => !0,
                }),
            }
        })
        .collect();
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
                Av::Unknown(w) | Av::Stack(w) | Av::Was(_, w) => Cleanup::Unknown(w),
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
        let ret_stack = (0..8)
            .filter(|&k| k != ESP && rets.iter().any(|r| r.0[k].stacky()))
            .fold(0, |m, k| m | 1 << k);
        Summary {
            cleanup,
            kept,
            ret_stack,
            guarded: via & (kept | known << ESP),
            may_write,
            reads,
            ..Summary::NO_RETURN
        }
    };
    // The flags facts don't depend on the cleanup: each way out accounted for its own. The
    // same goes for the registers and arguments used.
    if entry.is_some() {
        [sum.flags_read, sum.flags_side, sum.flags_pass] = flags;
        // A return with the entry value back in its register by arithmetic (`inc`, `dec`).
        for (regs, _) in &rets {
            for k in (0..8).filter(|&k| regs[k] == Av::Entry(k as u8, 0)) {
                lv.survive |= 1 << k;
            }
        }
        lv.survive &= ALL;
        sum.ret_wild = lv.ret_wild;
        if let Some(l) = entry.map(|e| &uses[e]) {
            for k in 0..8 {
                sum.live_bits[k] = l[READ].bits[k] | l[SEEN].bits[k];
                for j in (0..8).filter(|&j| j != k) {
                    sum.live_bits[k] |= l[PASS + j].bits[k];
                }
                sum.pass_bits[k] = l[PASS + k].bits[k];
            }
        }
        // (the entry value back by arithmetic: all of it)
        for (regs, _) in &rets {
            for k in (0..8).filter(|&k| regs[k] == Av::Entry(k as u8, 0)) {
                sum.pass_bits[k] = !0;
            }
        }
        sum.live = lv.regs | lv.exposed;
        sum.live_exposed = lv.exposed & !lv.regs;
        sum.live_side = lv.side;
        sum.must_write = ALL & !(lv.survive | lv.ret_wild);
        let unknown = lv.args_indexed || lv.escaped & ARGS != 0;
        sum.args = lv.args | (unknown as u32) << 31;
        let st = x87_st.unwrap_or((0, X87_NONE));
        (sum.x87_st, sum.x87_net) = (st.1, st.0 as i8);
        sum.x87_low = x87_low as i8;
    } else {
        let u = Summary::unknown(Why::Dispatch);
        (sum.live, sum.live_side, sum.must_write, sum.args) =
            (u.live, u.live_side, u.must_write, u.args);
        (sum.live_bits, sum.pass_bits) = (u.live_bits, u.pass_bits);
        sum.ret_wild = u.ret_wild;
        (sum.x87_st, sum.x87_net) = (u.x87_st, u.x87_net);
    }
    let own = if r.split || r.dos || steps || counts.unreached != 0 {
        frame::Own::default()
    } else {
        frame::Own::new(
            r,
            states,
            &touch,
            frame_escaped,
            frame_escaped_at,
            frame_escaped_wild,
            ebp_passed,
            any_touch || stacky_mem,
            was_ebp_touch,
            was_ebp_top,
        )
    };
    FuncFacts {
        pc: r.pc,
        split: r.split,
        sum,
        reg_why,
        blocks,
        enters,
        counts,
        sites,
        esp_lost,
        escape,
        flags_why,
        flags_live,
        siblings,
        live: lv,
        returns: pops.map_or(pops::Sum::Unknown, |p| p.sum),
        ret_targets,
        ret_unknown,
        own,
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
    order: &[&Region],
    at: &HashMap<u32, usize>,
    sums: &HashMap<usize, Summary>,
    done: &[Option<FuncFacts>],
) -> Callee {
    let Some(&i) = at.get(&t) else {
        return Callee::None;
    };
    if order[i].hooked {
        return Callee::None;
    }
    match (sums.get(&i), done.get(i)) {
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
    let m = Module::new(regions, opt, outside);
    analyze_in(&m, opt, outside)
}

/// The regions in order, their call graph, and what no pointer option changes.
struct Module<'a> {
    order: Vec<&'a Region>,
    at: HashMap<u32, usize>,
    edges: Vec<Vec<usize>>,
    cycles: Vec<Vec<usize>>,
    /// `pops::solve`'s, with `Options::pops`.
    solved: Vec<pops::Solved>,
}

impl<'a> Module<'a> {
    fn new(regions: &[&'a Region], opt: Options, outside: Outside) -> Module<'a> {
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
        let cycles = components(&edges);
        let solved = if opt.pops {
            pops::solve(&order, &at, &cycles, &edges, outside)
        } else {
            Vec::new()
        };
        Module {
            order,
            at,
            edges,
            cycles,
            solved,
        }
    }
}

fn analyze_in(m: &Module, opt: Options, outside: Outside) -> Facts {
    let Module {
        order,
        at,
        edges,
        cycles,
        solved,
    } = m;
    let mut done: Vec<Option<FuncFacts>> = vec![None; order.len()];
    for scc in cycles {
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
        // 2 + 7 + 8 + 7 + 7 + 3 * 6 times for the cleanup, the kept registers and the flags,
        // and 7 + 7 + 7 + 32 for the registers and arguments used: more rounds than that is a
        // fault in the analysis.
        let rounds = if cyclic { ROUNDS + 128 * scc.len() } else { 1 };
        let mut settled = false;
        // The reason a member's cleanup first was unknown for: later rounds only blame each
        // other.
        let mut first: HashMap<usize, Why> = HashMap::new();
        for _ in 0..rounds {
            let mut changed = false;
            for &v in scc {
                let mut f = function(
                    order[v],
                    opt,
                    &|t| callee_of(t, order, &at, &sums, &done),
                    outside,
                    solved.get(v),
                );
                if order[v].hooked {
                    f.sum = Summary::unknown(Why::CallNotLowered(order[v].pc));
                    f.own = frame::Own::default();
                }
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
            for &v in scc {
                sums.insert(v, Summary::unknown(Why::Recursion));
            }
            for &v in scc {
                let mut f = function(
                    order[v],
                    opt,
                    &|t| callee_of(t, order, &at, &sums, &done),
                    outside,
                    solved.get(v),
                );
                if order[v].hooked {
                    f.own = frame::Own::default();
                }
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
    let mut shared = Vec::new();
    for fs in having.values() {
        if fs.len() < 2 {
            continue;
        }
        // `order` is sorted and unique by `r.pc`, so `fs` is already non-decreasing by `r.pc`.
        let mut all: Vec<u32> = Vec::with_capacity(fs.len());
        let mut returning: Vec<u32> = Vec::new();
        let mut i = 0;
        while i < fs.len() {
            let pc = fs[i].0;
            let mut ret = fs[i].1;
            i += 1;
            while i < fs.len() && fs[i].0 == pc {
                ret |= fs[i].1;
                i += 1;
            }
            all.push(pc);
            if ret {
                returning.push(pc);
            }
        }
        if all.len() >= 2 && !returning.is_empty() {
            shared.push(SharedBlock { all, returning });
        }
    }
    Facts {
        funcs: done.into_iter().flatten().map(|f| (f.pc, f)).collect(),
        owner,
        shared,
    }
}

/// The facts when a callee reached through a pointer is one of the functions `open` names or a
/// block of one (`FuncFacts::entered`; its address is somewhere: in the image, exported), or a
/// Windows function, which reads the direction flag at most. `Options::pointer` is then what
/// those functions do with the incoming flags: the smallest masks that agree with the facts they
/// give, and at least `floor`; `Options::pointer_regs` the same for the registers, and at least
/// `regs`. Returns the facts, the flags' masks, and how many times the regions were analysed. The
/// floor `[0; 3]` takes a function `open` names that isn't among the regions to read the
/// direction flag only, like any other target outside them; `POINTER_UNKNOWN` takes it to read
/// everything. A jump through a pointer stays what it was: its target needn't be a function.
pub fn analyze_closed(
    regions: &[&Region],
    mut opt: Options,
    outside: Outside,
    open: &dyn Fn(u32) -> bool,
    floor: [u32; 3],
    regs: [u8; 5],
) -> (Facts, [u32; 3], u32) {
    opt.pointer = [floor[0] | DF, floor[1], floor[2]];
    opt.pointer_regs = if floor == POINTER_UNKNOWN {
        POINTER_REGS_UNKNOWN
    } else {
        regs
    };
    opt.pointer_pass = if floor == POINTER_UNKNOWN {
        POINTER_PASS_UNKNOWN
    } else {
        POINTER_PASS_OUTSIDE
    };
    let m = Module::new(regions, opt, outside);
    let mut rounds = 0;
    loop {
        let facts = analyze_in(&m, opt, outside);
        rounds += 1;
        let (mut found, mut regs) = (opt.pointer, opt.pointer_regs);
        let mut pass = opt.pointer_pass;
        for e in facts.funcs.values().flat_map(|f| f.entered(open)) {
            pass.iter_mut().zip(e.pass).for_each(|(a, b)| *a |= b);
            regs.iter_mut().zip(e.regs).for_each(|(a, b)| *a |= b);
            if opt.pointer_flags {
                found.iter_mut().zip(e.flags).for_each(|(a, b)| *a |= b);
            }
        }
        if found == opt.pointer && regs == opt.pointer_regs && pass == opt.pointer_pass {
            return (facts, found, rounds);
        }
        opt.pointer = found;
        opt.pointer_regs = regs;
        opt.pointer_pass = pass;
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
    /// A function's or a block's address that is somewhere a call or jump through a pointer
    /// can take it from (in the image, exported).
    pub open: &'a dyn Fn(u32) -> bool,
    /// Addresses that code outside the regions calls or jumps to directly, with continuations
    /// nothing is known of.
    pub direct: &'a BTreeSet<u32>,
    /// The flags that continuations outside the regions may read after a call through a
    /// pointer.
    pub indirect: u32,
    /// A chunk of a split function: the function's entry.
    pub whole: &'a dyn Fn(u32) -> Option<u32>,
}

impl Callers<'_> {
    /// A call or jump through a pointer may enter `f`, at its start or in the middle.
    pub fn enter(&self, f: &FuncFacts) -> bool {
        !f.entered(self.open).is_empty()
    }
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
/// - what a function that jumps to it (to its entry or into it) needs; for a jump out of a
///   chunk of a split function, what the callers of that function read (`Callers::whole`);
/// - what the continuations of calls through a pointer read, if its address is somewhere
///   (`Callers::open`), and whatever a function that jumps through a pointer needs;
/// - everything, when code outside the regions calls it, it is a chunk of a split function
///   whose first chunk has no facts here (`Callers::whole`), or one of its `ret`s is known to
///   pop another word than its return address;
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
    let whole = |pc| (callers.whole)(pc).filter(|w| facts.funcs.contains_key(w));
    for (&pc, f) in &facts.funcs {
        if f.split && whole(pc).is_none() {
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
                        if let Some(t) = s.maybe.and_then(|t| facts.func_of(t)) {
                            changed |= add(&mut need, t, bits, why);
                        }
                    }
                }
            }
        }
        for g in &facts.shared {
            let mut one = 0u32;
            let mut two = 0u32;
            let mut first_arith = None;
            let mut second_arith = None;
            for &b in &g.all {
                let bits = need.get(&b).map_or(0, |n| n.0);
                two |= one & bits;
                one |= bits;
                if bits & ARITH != 0 {
                    if first_arith.is_none() {
                        first_arith = Some(b);
                    } else if second_arith.is_none() {
                        second_arith = Some(b);
                    }
                }
            }
            if one == 0 {
                continue;
            }
            for &a in &g.returning {
                let own = need.get(&a).map_or(0, |n| n.0);
                let from_others = two | (one & !own);
                if from_others == 0 {
                    continue;
                }
                let why_b = if first_arith == Some(a) {
                    second_arith
                } else {
                    first_arith
                };
                changed |= add(
                    &mut need,
                    a,
                    from_others,
                    Reader::Shared(why_b.unwrap_or(a)),
                );
            }
        }
        // The chunks of a function return to the same callers.
        for (&pc, _) in facts.funcs.iter().filter(|(_, f)| f.split) {
            let Some(w) = whole(pc) else { continue };
            for (a, b) in [(pc, w), (w, pc)] {
                let other = need[&b];
                changed |= add(&mut need, a, other.0, Reader::Split);
            }
        }
        if indirect != 0 {
            let why = match indirect_at {
                Some(at) => Reader::Indirect(at),
                None => Reader::Outside,
            };
            for (&pc, _) in facts.funcs.iter().filter(|(_, f)| callers.enter(f)) {
                changed |= add(&mut need, pc, indirect, why);
            }
        }
        if !changed {
            break;
        }
    }
    // A chunk's way to a sibling chunk is a return to the trampoline.
    for (pc, _) in facts.funcs.iter().filter(|(_, f)| f.split) {
        need.insert(*pc, (FLAGS_IN, Some(Reader::Split)));
    }
    ReturnFlags {
        need,
        indirect,
        indirect_at,
    }
}

/// From the continuations: per function, the registers something after a normal return of it
/// may use, by the rules of `return_flags` (a continuation's own reads; what it returns with
/// when its own function's callers use that; jumps; functions with a block in common; every
/// register for a chunk of a split function, a function with a `ret` that pops another word,
/// and one that code outside the regions calls). `pointer`: what the continuations of calls
/// through a pointer outside the regions use (a Windows function's of a callback's result:
/// eax, and edx with it for a 64-bit one). Returns the registers per function and those the
/// continuations of calls through a pointer use.
pub fn return_regs(facts: &Facts, callers: &Callers, pointer: u8) -> (BTreeMap<u32, u8>, u8) {
    let mut need: BTreeMap<u32, u8> = facts.funcs.keys().map(|&pc| (pc, 0)).collect();
    let whole = |pc| (callers.whole)(pc).filter(|w| facts.funcs.contains_key(w));
    for (&pc, f) in &facts.funcs {
        if f.split && whole(pc).is_none() || f.counts.rets_elsewhere > 0 {
            need.insert(pc, ALL);
        }
    }
    for t in callers.direct.iter().filter_map(|&t| facts.func_of(t)) {
        need.insert(t, ALL);
    }
    fn add(need: &mut BTreeMap<u32, u8>, t: u32, bits: u8) -> bool {
        let Some(n) = need.get_mut(&t) else {
            return false;
        };
        let changed = *n | bits != *n;
        *n |= bits;
        changed
    }
    let mut indirect = pointer & ALL;
    loop {
        let mut changed = false;
        for (&pc, f) in &facts.funcs {
            let own = need[&pc];
            for s in f.sites.iter().filter(|s| s.outside.is_none()) {
                let bits = match s.kind {
                    SiteKind::Call => s.regs_after[0] | s.regs_after[1] | s.regs_after[2] & own,
                    SiteKind::Jump => own,
                };
                match s.target.map(|t| facts.func_of(t)) {
                    Some(Some(t)) => changed |= add(&mut need, t, bits),
                    Some(None) => {}
                    None => {
                        changed |= indirect | bits != indirect;
                        indirect |= bits;
                        if let Some(t) = s.maybe.and_then(|t| facts.func_of(t)) {
                            changed |= add(&mut need, t, bits);
                        }
                    }
                }
            }
            // H367 + H368: propagate return register liveness across `push T; ret` directly to
            // the pushed target(s) `T` (excluding `pops::Sum::Moved` helpers like `__SEH_epilog`
            // / `_chkstk`), and into `indirect` only when a dynamic `push reg; ret` has no known
            // constant target. Unrelated address-taken functions / virtual methods stay untouched.
            if !matches!(f.returns, pops::Sum::Moved(_)) {
                for &t in f.ret_targets.iter().chain(&f.siblings) {
                    if let Some(target) = facts.func_of(t) {
                        changed |= add(&mut need, target, own);
                    }
                }
                if f.ret_unknown {
                    changed |= indirect | own != indirect;
                    indirect |= own;
                }
            }
        }
        for g in &facts.shared {
            let bits = g
                .all
                .iter()
                .fold(0u8, |acc, b| acc | need.get(b).copied().unwrap_or(0));
            if bits == 0 {
                continue;
            }
            for &a in &g.returning {
                changed |= add(&mut need, a, bits);
            }
        }
        for (&pc, _) in facts.funcs.iter().filter(|(_, f)| f.split) {
            let Some(w) = whole(pc) else { continue };
            for (a, b) in [(pc, w), (w, pc)] {
                let other = need[&b];
                changed |= add(&mut need, a, other);
            }
        }
        for (&pc, _) in facts.funcs.iter().filter(|(_, f)| callers.enter(f)) {
            changed |= add(&mut need, pc, indirect);
        }
        if !changed {
            break;
        }
    }
    for (pc, _) in facts.funcs.iter().filter(|(_, f)| f.split) {
        need.insert(*pc, ALL);
    }
    (need, indirect)
}
