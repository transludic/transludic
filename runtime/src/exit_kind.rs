//! How compiled code says where it left: the one definition of the exit kinds, for the runtime
//! (tcir.rs), the JIT (theseus-jit ir.rs and front.rs re-export these; lib.rs, wasm.rs and
//! chain.rs read them) and tc's LLVM modules (theseus-jit llvm*.rs writes the numbers into the
//! module text). A tc function returns `(kind << 32) | pc` (`pack`; EXIT_KEPT's form is its
//! own); a JIT region stores the kind in its state (ir::S_KIND) and returns the pc.
//!
//! `EXIT_RET` is 0, so an ordinary return is just the zero-extended return address and a caller
//! checks "returned where I expected" with one 64-bit compare against a constant.
//!
//! The numbers are part of what `ABI` counts: change one, or anything else compiled code and
//! the runtime must agree on (the `Context` layout the IR reads, a `tcir_*` signature), and
//! `ABI` goes up. `ir_mode_check!` (ir_mode.rs) then refuses, at compile time, a generated
//! crate whose tc had another number; tc's object cache has its own format string
//! (tc tcir_build.rs FORMAT), bumped with it.

/// The number of the convention between tc's compiled code and this runtime. 1 (never written
/// down) was EXIT_NEXT = 0 and EXIT_RET = 4; 2 loaded the call depth's offset from a global
/// (`tcir_depth_off`); 3 had nothing of compiled code's below the call depth (`LEFT_OFF`);
/// 4 used `LEFT_OFF` and `tcir_cold`; 5 returns word 0 for a normal return and drops `LEFT_OFF`;
/// 6 added shared register-form indirect dispatch `@tr_via`; 7 adds the per-thread attention
/// word (`ATTN_OFF`), `EXIT_TERMINATE`, in-place `tcir_attention`, and native depthless calls;
/// 8 adds `RET_FLAGS_ESP_OFF` and `tcir_ret_flags_trap` for pointer-called flag-returning callees;
/// 9 adds `JUMP_DEPTH_OFF` (`Context::jump_depth`) for native cross-form jump nesting bound;
/// 10 replaces `JUMP_DEPTH_OFF` with `HOST_STACK_FLOOR_OFF` (`Context::host_stack_floor`, a
/// `u64` 24 bytes below `cpu`) to bound native nesting directly by the host stack pointer (H387).
pub const ABI: u32 = 10;

/// Where the native host stack floor (`Context::host_stack_floor`, a `u64`) is from the state
/// pointer compiled code is given (`Context::cpu`'s address): 24 bytes below it on every target,
/// 8-byte aligned. Armed by the trampoline (`cpu_loop_inner`, `call_seh_handler`, `call_x64`,
/// `enter_func`) to `host_sp - budget`; native nesting checks (`begin_bounded_call`, `tcir_jump`,
/// `tcir_ret_dispatch`, `tcir_call`, `tcir_dispatch`, portable `finish`, and `interp`) compare
/// the current host SP against this floor and unwind cleanly when below (H387).
/// machine.rs lays `Context` out so and asserts it.
pub const HOST_STACK_FLOOR_OFF: i64 = -24;

/// Where the returned-flags ESP mark (`Context::ret_flags_esp`, a `u32`) is from the state
/// pointer compiled code is given (`Context::cpu`'s address): 12 bytes below it on every
/// target. A pointer call whose caller reads returned flags clears this word to 0 before the
/// call; a marked callee writes its post-`ret` ESP here at `ret`; the caller compares it with
/// its own ESP after the call and traps via `tcir_ret_flags_trap` on mismatch.
/// machine.rs lays `Context` out so and asserts it.
pub const RET_FLAGS_ESP_OFF: i64 = -12;

/// Where the per-thread attention bitmask (`Context::attention`, an `AtomicU32`) is from the
/// state pointer compiled code is given (`Context::cpu`'s address): 8 bytes below it on every
/// target, so loop headers and call-graph cycle cuts poll it at a constant negative offset.
/// machine.rs lays `Context` out so and asserts it.
pub const ATTN_OFF: i64 = -8;

/// Where the call depth (`Context::depth`, a u32) is from the state pointer compiled code is
/// given (`Context::cpu`'s address): just below it on every target, so a call's depth check is
/// a load at a constant offset. machine.rs lays `Context` out so and asserts it.
pub const DEPTH_OFF: i64 = -4;

/// The `ret` at `at` returned to `pc` (already popped).
pub const EXIT_RET: u32 = 0;
/// The jump at `at` goes to `pc`.
pub const EXIT_JUMP: u32 = 1;
/// A fallback instruction changed control flow (the JIT's host keeps its Flow).
pub const EXIT_FLOW: u32 = 2;
/// The call at `at` calls `pc`, returning to `next` (the JIT's host pushes `next`).
pub const EXIT_CALL: u32 = 3;
/// Go on at `pc` (`at` was an ordinary instruction).
pub const EXIT_NEXT: u32 = 4;
/// JIT regions: a back edge whose poll countdown ran out (front.rs).
pub const EXIT_POLL: u32 = 5;
/// JIT regions: a store into the region's own code (front.rs).
pub const EXIT_SMC: u32 = 6;
/// JIT regions: a fldcw whose notice wasn't given at compile time (front.rs).
pub const EXIT_NOTE: u32 = 7;
/// JIT regions: the control word isn't of the region's mode (front.rs).
pub const EXIT_MODE: u32 = 8;
/// tc: a trap at the start of one of the function's blocks; the interpreter runs on from `pc`.
pub const EXIT_GAP: u32 = 9;
/// tc: a trap instruction at `pc`; the LLVM back end turns it into the `tcir_trap` call, so
/// the kind never reaches the runtime.
pub const EXIT_TRAP: u32 = 10;
/// tc: the program rewrote the instruction at `pc`; the interpreter runs it.
pub const EXIT_GUARD: u32 = 11;
/// tc: the function was entered at `pc`, which is none of its entries.
pub const EXIT_ENTRY: u32 = 12;
/// tc: a call returned to `pc`, not its return address (or a divide error's handler goes on
/// there): as EXIT_RET, with the Context marked unwinding.
pub const EXIT_UNWIND: u32 = 13;
/// tc: a jump to another chunk of the same split function. Reserved: the LLVM back end will
/// turn it into a tail call to that chunk, and no other consumer accepts it.
pub const EXIT_CHUNK: u32 = 14;
/// tc: the thread was terminated (TerminateThread / attention ATTN_TERMINATE); every compiled
/// frame unwinds all the way out to the trampoline without resuming locally. Bit 0 is set so
/// promoting `EXIT_RET` to `EXIT_JUMP` via bitwise OR leaves `EXIT_TERMINATE` intact.
pub const EXIT_TERMINATE: u32 = 15;

/// tc: an ordinary return to `pc`, and EBX, ESI, EDI and EBP hold the values they had when
/// this host function was entered, so the caller needn't reload them. (EXIT_RET says nothing
/// about them: the caller reloads everything.) Only the guard at a compiled body's own `ret`
/// writes it, never a chunk of a split function; whatever returns a u32 pc never carries it.
///
/// Its result is not `kind << 32 | pc` but the complement of the bare address, `!(pc as u64)`:
/// the high half is all ones (this constant, which no numbered kind and no bare address can
/// be) and the low half is `!pc`. So "returned where I expected, registers kept" is again one
/// compare with a constant, a sign-extended 32-bit one for addresses below 0x8000_0000.
/// `pack` and `unpack` do the complement.
///
/// Before anything produces it: one consumer takes a result's low half without testing the
/// kind, the `leaf` path of the jit's `call_primary` (llvm_leaf.rs). It is reached by calls
/// of return-only bodies, which give EXIT_RET, and of guarded helpers, which have a `ret` of
/// their own and can also give EXIT_UNWIND: both kinds keep the address in the low half.
/// Either none of those bodies returns EXIT_KEPT, or that path decodes it.
pub const EXIT_KEPT: u32 = u32::MAX;

/// Every kind, with its name.
pub const ALL: [(u32, &str); 17] = [
    (EXIT_RET, "EXIT_RET"),
    (EXIT_JUMP, "EXIT_JUMP"),
    (EXIT_FLOW, "EXIT_FLOW"),
    (EXIT_CALL, "EXIT_CALL"),
    (EXIT_NEXT, "EXIT_NEXT"),
    (EXIT_POLL, "EXIT_POLL"),
    (EXIT_SMC, "EXIT_SMC"),
    (EXIT_NOTE, "EXIT_NOTE"),
    (EXIT_MODE, "EXIT_MODE"),
    (EXIT_GAP, "EXIT_GAP"),
    (EXIT_TRAP, "EXIT_TRAP"),
    (EXIT_GUARD, "EXIT_GUARD"),
    (EXIT_ENTRY, "EXIT_ENTRY"),
    (EXIT_UNWIND, "EXIT_UNWIND"),
    (EXIT_CHUNK, "EXIT_CHUNK"),
    (EXIT_TERMINATE, "EXIT_TERMINATE"),
    (EXIT_KEPT, "EXIT_KEPT"),
];

/// Every kind that travels in a word is below this (theseus-jit calls.rs, ARM64's packed word).
pub const KINDS: u32 = 64;

// An ordinary return is the bare address, no two kinds share a number, and each is below
// KINDS. EXIT_TERMINATE has bit 0 set so `kind | EXIT_JUMP == kind`.
const _: () = {
    assert!(EXIT_RET == 0);
    assert!(EXIT_TERMINATE | EXIT_JUMP == EXIT_TERMINATE);
    assert!(EXIT_TERMINATE < KINDS);
    let mut i = 0;
    while i < ALL.len() {
        assert!(ALL[i].0 < KINDS || ALL[i].0 == EXIT_KEPT);
        let mut j = i + 1;
        while j < ALL.len() {
            assert!(ALL[i].0 != ALL[j].0);
            j += 1;
        }
        i += 1;
    }
};

/// A tc function's result for leaving with `kind` at `pc`.
#[inline(always)]
pub const fn pack(kind: u32, pc: u32) -> u64 {
    if kind == EXIT_KEPT {
        !(pc as u64)
    } else {
        (kind as u64) << 32 | pc as u64
    }
}

/// The kind and pc of a tc function's result.
#[inline(always)]
pub const fn unpack(r: u64) -> (u32, u32) {
    let kind = (r >> 32) as u32;
    if kind == EXIT_KEPT {
        (kind, !(r as u32))
    } else {
        (kind, r as u32)
    }
}

// EXIT_KEPT's result has the high half its number says, and comes back out.
const _: () = {
    let r = pack(EXIT_KEPT, 0x0040_1000);
    assert!(r == 0xffff_ffff_ffbf_efff && r as i64 == r as i32 as i64);
    let (kind, pc) = unpack(r);
    assert!(kind == EXIT_KEPT && pc == 0x0040_1000);
    let (kind, pc) = unpack(pack(EXIT_UNWIND, 0xfedc_ba98));
    assert!(kind == EXIT_UNWIND && pc == 0xfedc_ba98);
};
