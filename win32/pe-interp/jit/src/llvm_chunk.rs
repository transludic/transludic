//! tc: a jump from one chunk of a split function into another, as a tail call.
//!
//! tc compiles a function of more than its MAX_FUNC_BLOCKS blocks as several chunks, each its
//! own `t_<chunk entry>`. The front end marks a jump or fall-through to a block of a sibling
//! chunk, and a call whose return address is one, `EXIT_CHUNK` (front::Formed::with_chunks).
//! In the module written for every target such an exit is a return of that address
//! (`Lx::ret_tc`): the caller's wrapper hands it upward, every native frame above it returns
//! too, and the trampoline (runtime Context::enter_func) dispatches the address to its chunk.
//! That costs a trip for each jump, and each caller on the stack is entered again at a return
//! address once the function gets back to it.
//!
//! Here, for a target that has guaranteed tail calls (x86-64: `module_tc_linked`'s second
//! text), the chunk calls its sibling in place of returning. `musttail` replaces this chunk's
//! native frame with the sibling's, so a loop across chunks grows no stack, and the sibling's
//! result goes to this chunk's caller as this chunk's own would: a return to the caller's
//! return address, or any other exit for runtime tcir::finish. The depth isn't counted: the
//! split function is one guest frame, as it is one native frame.
//!
//! What a trip through the trampoline did and a jump must still do:
//! - The flags at a chunk's entry (runtime tcir::enter): none at the whole function's own
//!   entry, DF clear elsewhere.
//! - Interrupts and thread switches. The trampoline serves a requested interrupt
//!   (`tcir_max_depth` is 0 while one is) and takes the deferred request
//!   (`tcir_after_return`, runtime interrupt::request_after_return). With either pending the
//!   chunk returns the address as before, so a loop across chunks is interrupted where it was.

use super::*;

/// The first line of an x86-64 variant that has the generic lowering and exists for its chunk
/// jumps alone: tc's build.rs compiles it with the plain configuration, not the one for the
/// native x87 and SSE lowering (tcir_build.rs `PLAIN_VARIANT`, the same text).
pub const PLAIN_VARIANT: &str = "; tc: generic lowering, chunk jumps\n";

/// How a body the back end wrote makes a chunk jump (`module_tc_linked` looks for it to tell
/// whether the variant differs from the module for every target).
pub(super) const JUMP: &str = "musttail call i64 @t_";

impl Lx<'_> {
    /// The chunk an `EXIT_CHUNK` exit to `pc` jumps into, if this body can make the jump: it
    /// is the function `t_<chunk>` itself with nothing of its own to do after its exits (a
    /// `musttail` call needs the caller's own prototype and must be what it returns), and the
    /// sibling chunk is lowered, named by this translation and has a block at `pc`.
    pub(super) fn chunk_target(&self, pc: u32) -> Option<u32> {
        if !self.chunk_tail
            || self.private_regs
            || self.guarded_return
            || self.values.is_some()
            || self.self_loop.is_some()
        {
            return None;
        }
        let &chunk = self.r.chunks.get(&pc)?;
        let to = self.by_pc?.get(&chunk)?;
        let named = self.tc.and_then(|resolve| resolve(chunk)) == Some(format!("tcc_{chunk:x}"));
        let counted = to
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::Count(_)));
        (chunk != self.r.pc
            && to.split
            && to.entries.iter().any(|&(p, _)| p == pc)
            && named
            && !counted)
            .then_some(chunk)
    }

    /// Leave for block `pc` of chunk `chunk` (`chunk_target`), everything already in the
    /// Context as for a return: the jump, or the return of `pc` while an interrupt is wanted.
    pub(super) fn chunk_jump(&mut self, chunk: u32, pc: u32) {
        let whole = self.r.whole;
        self.tail_jump(&format!("@t_{chunk:x}"), pc, pc == whole);
        self.declare(format!("declare i64 @t_{chunk:x}(ptr, ptr, i32)"));
    }

    /// Ends the block by entering `callee` (an `i64 (ptr st, ptr mem, i32 pc)` function, as
    /// this body must be) at `pc` in place of this function: its result is this function's.
    /// The state is in the Context. `fresh`: `pc` is a function's own entry, which starts with
    /// no flags; elsewhere DF is cleared (runtime tcir::enter). While an interrupt is requested
    /// or one is owed at the next return to the trampoline, returns `pc` instead, the flags
    /// as they are: the trampoline's `enter` sets them.
    pub(super) fn tail_jump(&mut self, callee: &str, pc: u32, fresh: bool) {
        let t = self.fresh("tj");
        let (jump, stay) = (self.fresh("jump"), self.fresh("stay"));
        let _ = writeln!(
            self.body,
            "  %{t}lim = load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4, !tbaa !9
  %{t}owed = load atomic volatile i8, ptr @tcir_after_return monotonic, align 1
  %{t}free = icmp ne i32 %{t}lim, 0
  %{t}none = icmp eq i8 %{t}owed, 0
  %{t}go = and i1 %{t}free, %{t}none
  br i1 %{t}go, label %{jump}, label %{stay}, !prof !5"
        );
        self.label(stay);
        let _ = writeln!(
            self.body,
            "  ret i64 {}",
            runtime::exit_kind::pack(EXIT_RET, pc)
        );
        self.label(jump);
        let flags = if fresh {
            "0".to_string()
        } else {
            let old = self.load_state(param_off(P_FLAGS));
            let _ = writeln!(
                self.body,
                "  %{t}fl = and i32 {old}, {}",
                !(runtime::Flags::DF.bits() as i32)
            );
            format!("%{t}fl")
        };
        self.store_state(param_off(P_FLAGS), &flags);
        let _ = writeln!(
            self.body,
            "  %{t}r = musttail call i64 {callee}(ptr %st, ptr %mem, i32 {pc})\n  ret i64 %{t}r"
        );
    }
}
