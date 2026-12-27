//! What a runtime function that compiled code calls does with the guest's registers. Between two
//! such calls the registers live in host registers (calls.rs); `Context` holds an old value. So
//! a caller stores the words a helper reads before the call and takes those it writes after it,
//! no more: this table is the only place that says which. A helper without a row can't be
//! called (`row` is an error, tests_helpers.rs fails).
//!
//! The rows are what the runtime's functions do today; tests_helpers.rs runs those that take
//! the state and compares. Memory isn't listed: any helper may read and write the guest's.

use crate::ir;

/// Words of the CPU state, a set. The eight registers are bits 0-7 in the order of
/// ir::Op::Param (`calls::REGS`).
pub type Words = u32;

pub const EAX: Words = 1 << 0;
pub const ECX: Words = 1 << 1;
pub const EDX: Words = 1 << 2;
pub const EBX: Words = 1 << 3;
pub const ESI: Words = 1 << 4;
pub const EDI: Words = 1 << 5;
pub const ESP: Words = 1 << ir::P_ESP;
pub const EBP: Words = 1 << 7;
pub const GPRS: Words = 0xff;
/// The flags word, the direction flag with it.
pub const FLAGS: Words = 1 << 8;
/// The x87 stack, its count, the control word and the condition codes.
pub const X87: Words = 1 << 9;
pub const MMX: Words = 1 << 10;
pub const XMM: Words = 1 << 11;
pub const ALL: Words = GPRS | FLAGS | X87 | MMX | XMM;

/// A runtime function's row.
#[derive(Debug, PartialEq)]
pub struct Row {
    /// Its symbol, or the start of it for a family (`FAMILIES`).
    pub name: &'static str,
    pub reads: Words,
    pub writes: Words,
    /// It may run guest code on this thread: it reads and writes everything, and what the
    /// caller knows about memory is gone.
    pub guest: bool,
    /// It may not return: either it hands back another address to go on at than the one after
    /// the call (RaiseException, longjmp, a C++ throw), or it unwinds the host stack (the
    /// guest's thread or process ends, a trap is reported). The first is a word like any
    /// function's, EXIT_JUMP and the address, made where the runtime's function is called, so
    /// that no caller has to know that the runtime keeps it in `Context::redirect`.
    pub leaves: bool,
}

const fn uses(name: &'static str, reads: Words, writes: Words) -> Row {
    Row {
        name,
        reads,
        writes,
        guest: false,
        leaves: false,
    }
}

/// It works on its arguments, or on memory alone: no word of the state, but it may well do
/// something (a report, a wait, a store), so its call stays.
const fn pure(name: &'static str) -> Row {
    uses(name, 0, 0)
}

const fn guest(name: &'static str) -> Row {
    Row {
        name,
        reads: ALL,
        writes: ALL,
        guest: true,
        leaves: true,
    }
}

const COPY: Words = ECX | ESI | EDI;

/// One row a function, by name.
pub const ROWS: &[Row] = &[
    // The JIT's host functions work on a state of their own (ir::STATE_SIZE).
    guest("jit_call"),
    guest("jit_ext"),
    guest("jit_fallback"),
    guest("jit_poll"),
    guest("tcir_attention"),
    pure("tcir_bcd"),
    guest("tcir_builtin"),
    guest("tcir_call"),
    guest("tcir_call_nested"),
    guest("tcir_call_skipped"),
    pure("tcir_cmpxchg"),
    pure("tcir_cmpxchg8b"),
    // Coverage instruction-budget tick (TC_COVERAGE=counts); reads no guest CPU state.
    pure("tcir_cov_tick"),
    guest("tcir_dispatch"),
    // The handler of a divide error is the guest's.
    guest("tcir_divide_error"),
    // An INT and an interrupt served run the program's handlers.
    guest("tcir_dos"),
    // A TC_HOOK entry hook may run a lifted replacement or call back into guest code.
    guest("tcir_entry_hook"),
    pure("tcir_f2xm1"),
    // It dispatches a jump out of the function, or interprets on.
    guest("tcir_finish"),
    pure("tcir_fist"),
    pure("tcir_fprem"),
    pure("tcir_fprem_cc"),
    // fnsave, fxsave and their loads: MMX is the x87 registers' other name.
    uses("tcir_fpu_image", X87 | MMX | XMM, X87 | MMX | XMM),
    pure("tcir_fscale"),
    pure("tcir_fyl2x"),
    pure("tcir_fyl2xp1"),
    // What a body leaves with: a word like any function's, and the state is the guest's again.
    guest("tcir_jump"),
    pure("tcir_ldmxcsr"),
    guest("tcir_leave"),
    // It reads the runtime's own note of a jump, no register.
    pure("tcir_left"),
    pure("tcir_locked"),
    pure("tcir_maskmov"),
    pure("tcir_port_in"),
    pure("tcir_rcpss"),
    pure("tcir_rdtsc"),
    // Real-mode DOS helpers (runtime tcir_real.rs).
    guest("tcir_real_divide_error"),
    guest("tcir_real_hlt"),
    pure("tcir_real_in"),
    guest("tcir_real_int"),
    pure("tcir_real_out"),
    guest("tcir_real_serve"),
    guest("tcir_real_str_io"),
    // The call depth, which is no register.
    pure("tcir_recursion_room"),
    uses("tcir_rep_movs", COPY | FLAGS, COPY),
    uses("tcir_rep_stos", EAX | ECX | EDI | FLAGS, ECX | EDI),
    guest("tcir_ret_dispatch"),
    guest("tcir_ret_flags_trap"),
    pure("tcir_rsqrtss"),
    // A suspended thread waits in it (kernel32's hook); it reads no guest CPU state.
    pure("tcir_safepoint"),
    // Another thread may take the turn; its registers are its own.
    pure("tcir_spin"),
    pure("tcir_stmxcsr"),
    guest("tcir_trap"),
    pure("tcir_vga_read_1"),
    pure("tcir_vga_read_2"),
    pure("tcir_vga_read_4"),
    pure("tcir_vga_write_1"),
    pure("tcir_vga_write_2"),
    pure("tcir_vga_write_4"),
    pure("tcir_x87"),
    pure("tcir_xchg"),
];

/// Rows for names with a number at the end: tcic_X compares a cached address.
pub const FAMILIES: &[Row] = &[pure("tcic_")];

/// The row of the runtime function `name`.
pub fn row(name: &str) -> Result<&'static Row, String> {
    if let Some(r) = ROWS.iter().find(|r| r.name == name) {
        return Ok(r);
    }
    let family = FAMILIES.iter().find(|r| {
        name.strip_prefix(r.name)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_hexdigit()))
    });
    family.ok_or_else(|| format!("{name} has no row in theseus-jit helpers.rs"))
}
