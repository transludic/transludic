//! The interpreter for 64-bit code: an `Engine64` that runs on any processor (deusex-web
//! plans/INTERP64.md). interp_isa64.rs has the instructions; this is the loop and its cache of
//! decoded blocks, a second instance of the 32-bit loop's under the same rules.
//!
//! The loop is flat: a guest call pushes its return address and goes on here, a `ret` is a jump.
//! It leaves only
//! - at the `ret` that pops the return address its caller put on the stack (`Entry`), so that a
//!   translated caller goes on where it called;
//! - at the callback marker, to call_x64;
//! - when something redirects the thread (`unwinding`) or ends it, to the trampoline;
//! - when a pending interrupt or the host stack's end asks for the trampoline.
//!
//! All state is in ctx and guest memory, so whoever gets the address `run64` returns can
//! dispatch it again.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use iced_x86::FlowControl;

use super::isa64::{self, Dec, Flow};
use super::{
    CACHE_BUDGET, CACHE_SIZE, EXIT_FLAGS, EXIT_NONE, EXIT_OK, Engine64, MAX_BLOCK, RANGE_GEN,
};
use crate::{Context, FuncFn, exit_kind, interrupt};

/// Runs one of our functions: called with its address, returns the one the program goes on at.
static BUILTIN: OnceLock<FuncFn> = OnceLock::new();

/// Take 64-bit code (see `set_engine64`). `builtin` runs our functions, whose addresses
/// `find_block` knows. False if there is an engine already.
pub fn install_interp64(builtin: FuncFn) -> bool {
    let engine = Engine64 {
        run: run64,
        code: |_, _| {},
    };
    super::set_engine64(engine) && BUILTIN.set(builtin).is_ok()
}

struct Ins {
    dec: Dec,
    /// It may write guest memory: the rest of its block is then compared again.
    writes: bool,
}

/// Straight-line code decoded once, and compared with memory each time it is entered.
struct Block {
    pc: u32,
    /// What the translation has at `pc` (`EXIT_*`).
    exit: u8,
    /// RANGE_GEN from before `pc` was found to be code.
    range_gen: u64,
    bytes: Box<[u8]>,
    ins: Box<[Ins]>,
    /// The blocks that followed this one last: [0] at its end, [1] anywhere else.
    next: [Cell<Weak<Block>>; 2],
}

impl Block {
    /// Whether memory still has the bytes from `off` on.
    #[inline(always)]
    fn same_from(&self, ctx: &Context, off: usize) -> bool {
        let at = self.pc as usize;
        let have = ctx.memory.bytes.get(at + off..at + self.bytes.len());
        match (have, self.bytes.get(off..)) {
            (Some(have), Some(want)) => super::same_bytes(have, want),
            _ => false,
        }
    }

    /// Whether this is what `pc` holds now, in a page that is still code.
    #[inline(always)]
    fn is(&self, ctx: &Context, pc: u32) -> bool {
        self.pc == pc
            && self.range_gen == RANGE_GEN.load(Ordering::Relaxed)
            && self.same_from(ctx, 0)
    }

    fn side(&self, pc: u32) -> usize {
        (pc.wrapping_sub(self.pc) as usize != self.bytes.len()) as usize
    }

    fn cost(&self) -> usize {
        size_of::<Block>()
            + 2 * size_of::<usize>()
            + self.ins.len() * size_of::<Ins>()
            + self.bytes.len()
    }

    fn decode(ctx: &Context, pc: u32, range_gen: u64) -> Block {
        let mut bytes = Vec::with_capacity(32);
        let mut ins = Vec::with_capacity(8);
        let mut at = pc;
        loop {
            let (i, code) = super::decode_as::<64>(ctx, at);
            // It ends before a translated block's head, and before bytes that are no
            // instruction: any of the fifteen may be why, so they are a block of their own.
            if at != pc && (i.is_invalid() || super::exit_of::<64>(ctx, at) != EXIT_NONE) {
                break;
            }
            let len = if i.is_invalid() { code.len() } else { i.len() };
            bytes.extend_from_slice(&code[..len]);
            ins.push(Ins {
                writes: super::may_write(&i),
                dec: Dec::new(i),
            });
            at = i.next_ip32();
            // (15 bytes must be left to decode from.)
            if i.is_invalid()
                || i.flow_control() != FlowControl::Next
                || ins.len() >= MAX_BLOCK
                || at as usize + 16 > ctx.memory.bytes.len()
            {
                break;
            }
        }
        Block {
            pc,
            exit: super::exit_of::<64>(ctx, pc),
            range_gen,
            bytes: bytes.into(),
            ins: ins.into(),
            next: Default::default(),
        }
    }
}

/// A thread's decoded blocks, direct-mapped by address, `CACHE_BUDGET` bytes at most.
#[derive(Default)]
struct Cache {
    blocks: Vec<Option<Rc<Block>>>,
    bytes: usize,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

impl Cache {
    fn put(&mut self, b: &Rc<Block>) {
        if self.blocks.is_empty() {
            self.blocks.resize(CACHE_SIZE, None);
        }
        let old = self.blocks[super::slot(b.pc)].take();
        self.bytes = self.bytes + b.cost() - old.map_or(0, |o| o.cost());
        if self.bytes > CACHE_BUDGET {
            // (A block being run is held by its Rc.)
            self.blocks.fill(None);
            self.bytes = b.cost();
        }
        self.blocks[super::slot(b.pc)] = Some(b.clone());
    }
}

/// The interpreter's caches are emptied (`super::clear_blocks`).
pub(super) fn clear() {
    CACHE.take();
}

/// The block at `pc`, if it is decoded and still right: `prev`'s link, or the cache's.
#[inline(always)]
fn find(ctx: &Context, prev: Option<&Block>, pc: u32) -> Option<Rc<Block>> {
    if let Some(p) = prev {
        let link = &p.next[p.side(pc)];
        let weak = link.take();
        let hit = weak.upgrade().filter(|b| b.is(ctx, pc));
        link.set(weak);
        if hit.is_some() {
            return hit;
        }
    }
    let b = CACHE
        .with_borrow(|c| c.blocks.get(super::slot(pc)).cloned().flatten())
        .filter(|b| b.is(ctx, pc))?;
    if let Some(p) = prev {
        p.next[p.side(pc)].set(Rc::downgrade(&b));
    }
    Some(b)
}

/// Where `run64`'s caller goes on: the return address on top of the stack, and its place.
struct Entry {
    rsp: u64,
    ret: Option<u64>,
}

impl Entry {
    fn new(ctx: &Context) -> Entry {
        let rsp = ctx.cpu64.regs.rsp;
        let ret = isa64::readable(ctx, rsp).then(|| ctx.memory.read::<u64>(rsp as u32));
        Entry { rsp, ret }
    }

    /// Whether going on at `to`, popped from `slot`, is the return to the caller.
    #[inline(always)]
    fn left(&self, slot: u64, to: u64) -> bool {
        slot == self.rsp && Some(to) == self.ret
    }

    /// Whether this run ends with a function that isn't interpreted, and ended at `to`.
    fn left_by_call(&self, ctx: &Context, to: u32) -> bool {
        ctx.unwinding || ctx.terminating || self.left(ctx.cpu64.regs.rsp.wrapping_sub(8), to as u64)
    }
}

/// Run 64-bit code from `pc` (`Engine64::run`), at the depth bound like a translated function.
pub fn run64(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= interrupt::max_depth() {
        return pc;
    }
    if !super::SEEN.with(|s| s.borrow().contains(&pc)) {
        super::note_entry(ctx, pc);
    }
    ctx.depth += 1;
    let r = body(ctx, pc);
    ctx.cpu.fpu.to_plain();
    ctx.depth -= 1;
    r
}

fn body(ctx: &mut Context, mut pc: u32) -> u32 {
    let entry = Entry::new(ctx);
    let mut first = true;
    // The block just run, the last instruction that jumped, and whether it was a call.
    let mut last: Option<Rc<Block>> = None;
    let mut from = pc;
    let mut called = false;
    loop {
        crate::code_epoch::bump(crate::code_epoch::Site::Interp);
        let b = match find(ctx, last.as_deref(), pc) {
            Some(b) => b,
            None => {
                let range_gen = RANGE_GEN.load(Ordering::Relaxed);
                if ctx.is_return_from_x86(pc) {
                    return pc;
                }
                if ctx.find_block(pc).is_some() {
                    // A longjmp left the callback this runs: call_x64's to handle.
                    if ctx.left_callback64() {
                        return pc;
                    }
                    check_return(ctx, from);
                    ctx.cpu.fpu.to_plain();
                    pc = match BUILTIN.get() {
                        Some(f) => f(ctx, pc),
                        None => ctx.builtin_caught64(pc),
                    };
                    if entry.left_by_call(ctx, pc) || ctx.left_callback64() {
                        return pc;
                    }
                    (last, called) = (None, false);
                    continue;
                }
                if (pc as usize) < crate::ZERO_BASE_MIN || !super::plausible(ctx, pc) {
                    isa64::no_code(ctx, pc as u64, from);
                }
                let b = Rc::new(Block::decode(ctx, pc, range_gen));
                CACHE.with_borrow_mut(|c| c.put(&b));
                b
            }
        };
        // Translated code: by a call always, else where it may be entered (super::exit_ok).
        if b.exit != EXIT_NONE && !first && (called || b.exit == EXIT_OK && !super::df_set(ctx)) {
            match super::dispatch_bounded(ctx, pc) {
                // (At `pc` again: refused at the depth bound, which is the trampoline's.)
                Ok(to) if to != pc && !entry.left_by_call(ctx, to) => {
                    pc = to;
                    (last, called) = (None, false);
                    continue;
                }
                Ok(to) | Err(to) => return to,
            }
        }
        (first, called) = (false, false);
        for i in &b.ins {
            let next = i.dec.next_ip32();
            let flow = match isa64::step(ctx, &i.dec) {
                Ok(flow) => flow,
                Err(t) => {
                    let to = isa64::raise(ctx, &i.dec, &t);
                    if ctx.unwinding || ctx.terminating {
                        return to;
                    }
                    Flow::Jump(to as u64)
                }
            };
            let (to, polls) = match flow {
                Flow::Next => {
                    pc = next;
                    if i.writes && !b.same_from(ctx, next.wrapping_sub(b.pc) as usize) {
                        break;
                    }
                    continue;
                }
                Flow::Jump(to) => {
                    let back = to <= i.dec.ip();
                    if back {
                        super::back_edge();
                    }
                    (to, back)
                }
                Flow::Call(to) => {
                    called = true;
                    interrupt::loop_barrier();
                    (to, true)
                }
                Flow::Ret(to) => {
                    let slot = ctx.cpu64.regs.rsp.wrapping_sub(8 + i.dec.popped());
                    if entry.left(slot, to) {
                        return to as u32;
                    }
                    interrupt::loop_barrier();
                    (to, true)
                }
            };
            from = i.dec.ip32();
            pc = match u32::try_from(to) {
                Ok(to) => to,
                Err(_) => isa64::no_code(ctx, to, from),
            };
            if polls
                && (ctx.attention.load(Ordering::Relaxed) != 0 || interrupt::max_depth() == 0)
                && let Some(to) = serve(ctx, pc, called)
            {
                return to;
            }
            break;
        }
        last = Some(b);
    }
}

/// A function of ours uses the lower halves of rsp and of its return address: a stack that isn't
/// there, or an address above 4 GiB, ends the run here, at the call.
fn check_return(ctx: &Context, from: u32) {
    let rsp = ctx.cpu64.regs.rsp;
    if !isa64::readable(ctx, rsp) {
        isa64::no_stack(ctx, from);
    }
    let to = ctx.memory.read::<u64>(rsp as u32);
    if to >> 32 != 0 {
        isa64::no_code(ctx, to, from);
    }
}

/// What other threads ask of this one, served before it goes on at `to`, as a builtin's call
/// serves it (machine.rs run_builtin_at_bound). Some: leave with that address.
#[cold]
#[inline(never)]
fn serve(ctx: &mut Context, to: u32, called: bool) -> Option<u32> {
    ctx.cpu.fpu.to_plain();
    let w = interrupt::serve_attention(ctx, to);
    if w != 0 {
        let (kind, to) = exit_kind::unpack(w);
        ctx.unwinding = true;
        ctx.jumped |= kind == exit_kind::EXIT_JUMP;
        ctx.terminating |= kind == exit_kind::EXIT_TERMINATE;
        return Some(to);
    }
    // The rest is the trampoline's, which dispatches `to` again: not where translated code would
    // lose the program's flags or DF (super::resumable). It is asked again at the next jump.
    let resumable = called || !super::df_set(ctx) && super::exit_of::<64>(ctx, to) != EXIT_FLAGS;
    (interrupt::max_depth() == 0 && resumable).then(|| {
        super::note_resume(to);
        to
    })
}

#[cfg(test)]
mod tests {
    use iced_x86::{Code, Decoder, DecoderOptions, InstructionInfoFactory, OpAccess};

    /// The helpers shared with the 32-bit loop hold for the forms only 64-bit code has: against
    /// iced's instruction info, `may_write` misses no write to memory, and `count_may_be_zero`
    /// no repeated string compare (it leaves the flags when rcx is 0).
    #[test]
    fn shared_helpers_know_the_64_bit_forms() {
        let mut info = InstructionInfoFactory::new();
        let (mut writes, mut compares) = (0, 0);
        let mut missed = std::collections::BTreeSet::new();
        let maps: [&[u8]; 4] = [&[], &[0x0f], &[0x0f, 0x38], &[0x0f, 0x3a]];
        for prefix in [&[][..], &[0x66], &[0xf2], &[0xf3], &[0x67], &[0x67, 0xf3]] {
            for rex in [&[][..], &[0x40], &[0x48], &[0x4f]] {
                for (map, op) in maps.iter().flat_map(|m| (0..=255u8).map(move |op| (m, op))) {
                    // Memory at [rax] or [r15] by each /reg, and every register form.
                    for modrm in (0..8).map(|n| n << 3).chain(0xc0..=0xff) {
                        let mut code = [prefix, rex, map, &[op, modrm]].concat();
                        code.resize(15, 1);
                        let i = Decoder::with_ip(64, &code, 0x1000, DecoderOptions::NONE).decode();
                        // (The two only a kernel can run.)
                        if i.is_invalid() || matches!(i.code(), Code::Rdmsrlist | Code::Pbndkb) {
                            continue;
                        }
                        let write = i.stack_pointer_increment() < 0
                            || info.info(&i).used_memory().iter().any(|m| {
                                !matches!(
                                    m.access(),
                                    OpAccess::None
                                        | OpAccess::NoMemAccess
                                        | OpAccess::Read
                                        | OpAccess::CondRead
                                )
                            });
                        writes += write as u32;
                        if write && !super::super::may_write(&i) {
                            missed.insert(i.code());
                        }
                        let compare = i.is_string_instruction()
                            && i.rflags_modified() != 0
                            && (i.has_repe_prefix() || i.has_repne_prefix());
                        compares += compare as u32;
                        if compare && !super::super::count_may_be_zero(&i) {
                            missed.insert(i.code());
                        }
                    }
                }
            }
        }
        assert!(missed.is_empty(), "{missed:?}");
        assert!(writes > 10_000 && compares > 1000, "{writes}, {compares}");
    }
}
