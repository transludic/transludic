//! tc IR mode's compiled functions, run (deusex-web issue 2444; 2424: the t_X boundary had no
//! executed test). Each case is a whole function: `tcfn::form` and `lower`, `llvm::module_tc`,
//! rustup's opt and llc (-relocation-model=pic) and the host's cc into a shared object, loaded
//! with dlopen; its `t_<entry>` runs on a test Context as `runtime::tcir::enter` runs it. The
//! interpreter (`step_instr`) runs the same code from the same state: the oracle. Compared: the
//! GPRs, the flags, the x87 stack (top, st[0..8] bits, control word, condition codes), xmm0-7
//! and the bytes of the data and stack windows.
//!
//! Calls go to C entries (`tcc_<target>`, `tcir_dispatch`) that a second object defines: they run
//! the callee in the interpreter on the same Context, so the x87/xmm copies around a call
//! (llvm.rs `vec_copy`: out before it, in after it) are executed too.
//!
//! Skipped with a note when the toolchain has no llvm-tools or the host no cc.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{CString, c_char, c_int, c_void};
use std::rc::Rc;

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use iced_x86::{BlockEncoderOptions, Decoder, DecoderOptions, FlowControl, Instruction, OpKind};
use runtime::interp_api::{Flow, step_instr};
use runtime::{CPU, Context, Memory};

use crate::tests_exec::{Asm, case};
use crate::tests_ir::tool;
use crate::{front, ir, llvm};

pub(crate) const CODE: u32 = 0x1000;
pub(crate) const SPAN: u32 = 0x200;
pub(crate) const DATA: u32 = 0xC_0000;
pub(crate) const STACK: u32 = 0xF_0000;
pub(crate) const DONE: u32 = 0xE_E000;
/// The windows compared byte for byte: DATA.., and the stack below STACK (and its top word).
pub(crate) const DATA_LEN: u32 = 0x200;
pub(crate) const STACK_LO: u32 = STACK - 0x200;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
const RTLD_NOW: c_int = 2;

// "C-unwind", as runtime::tcir::TFn: a trap's panic (tcir_trap) unwinds out of the compiled code.
// Through an `extern "C"` pointer the call is nounwind, and the release build drops the
// catch_unwind around it (tc_trap, tc_ops2_traps failed only in release).
type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;

thread_local! {
    /// The instructions `interp_until` stepped on this thread (the counted build's oracle).
    static STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Active floating-point store slots `(offset_in_out_mem, width)` recorded while the
    /// interpreter runs (P36). Non-FP stores clear any overlapping slots so integers that
    /// happen to resemble IEEE-754 NaN bit patterns are never treated as equal.
    static FP_STORES: RefCell<Vec<(usize, u8)>> = const { RefCell::new(Vec::new()) };
}

fn mem_window_offset(addr: u32) -> Option<usize> {
    if (DATA..DATA + DATA_LEN).contains(&addr) {
        Some((addr - DATA) as usize)
    } else if (STACK_LO..STACK + 4).contains(&addr) {
        Some(DATA_LEN as usize + (addr - STACK_LO) as usize)
    } else {
        None
    }
}

fn mem_ea(ctx: &Context, ins: &Instruction) -> Option<u32> {
    use iced_x86::Register;
    let reg = |r: Register| -> Option<u32> {
        let g = &ctx.cpu.regs;
        Some(match r {
            Register::None => 0,
            Register::EAX => g.eax,
            Register::ECX => g.ecx,
            Register::EDX => g.edx,
            Register::EBX => g.ebx,
            Register::ESP => g.esp,
            Register::EBP => g.ebp,
            Register::ESI => g.esi,
            Register::EDI => g.edi,
            _ => return None,
        })
    };
    let base = reg(ins.memory_base())?;
    let index = reg(ins.memory_index())?;
    let scale = ins.memory_index_scale();
    let disp = ins.memory_displacement32();
    Some(
        base.wrapping_add(index.wrapping_mul(scale))
            .wrapping_add(disp),
    )
}

fn clear_fp_stores_range(addr: u32, len: u32) {
    if len == 0 {
        return;
    }
    let Some(start) = mem_window_offset(addr) else {
        return;
    };
    let end = start + len as usize;
    FP_STORES.with_borrow_mut(|slots| {
        slots.retain(|&(s, w)| s + w as usize <= start || s >= end);
    });
}

fn push_fp_slot(slots: &mut Vec<(usize, u8)>, addr: u32, w: u8) {
    if let Some(off) = mem_window_offset(addr) {
        let win_end = if off < DATA_LEN as usize {
            DATA_LEN as usize
        } else {
            DATA_LEN as usize + (STACK + 4 - STACK_LO) as usize
        };
        if off + w as usize <= win_end {
            slots.push((off, w));
        }
    }
}

/// If `ins` is a floating-point memory store, return `(ea, byte_len, slots)` where `slots` are
/// the `(out.mem offset, width)` FP values written inside the DATA/STACK windows.
fn fp_store_slots(ctx: &Context, ins: &Instruction) -> Option<(u32, u32, Vec<(usize, u8)>)> {
    use iced_x86::{MemorySize, Mnemonic};
    if ins.op0_kind() != OpKind::Memory {
        return None;
    }
    let ea = mem_ea(ctx, ins)?;
    let mut slots = Vec::new();
    let len = match ins.mnemonic() {
        Mnemonic::Fst | Mnemonic::Fstp => match ins.memory_size() {
            MemorySize::Float32 => {
                push_fp_slot(&mut slots, ea, 4);
                4
            }
            MemorySize::Float64 => {
                push_fp_slot(&mut slots, ea, 8);
                8
            }
            _ => return None,
        },
        Mnemonic::Movss => {
            push_fp_slot(&mut slots, ea, 4);
            4
        }
        Mnemonic::Movsd if ins.op1_kind() == OpKind::Register => {
            push_fp_slot(&mut slots, ea, 8);
            8
        }
        Mnemonic::Movlps | Mnemonic::Movhps => {
            push_fp_slot(&mut slots, ea, 4);
            push_fp_slot(&mut slots, ea.wrapping_add(4), 4);
            8
        }
        Mnemonic::Movlpd | Mnemonic::Movhpd => {
            push_fp_slot(&mut slots, ea, 8);
            8
        }
        Mnemonic::Movups | Mnemonic::Movaps | Mnemonic::Movntps => {
            for k in 0..4u32 {
                push_fp_slot(&mut slots, ea.wrapping_add(k * 4), 4);
            }
            for k in 0..2u32 {
                push_fp_slot(&mut slots, ea.wrapping_add(k * 8), 8);
            }
            16
        }
        Mnemonic::Movupd | Mnemonic::Movapd | Mnemonic::Movntpd => {
            for k in 0..2u32 {
                push_fp_slot(&mut slots, ea.wrapping_add(k * 8), 8);
            }
            16
        }
        Mnemonic::Movq if ins.op1_kind() == OpKind::Register && ins.op1_register().is_xmm() => {
            push_fp_slot(&mut slots, ea, 8);
            push_fp_slot(&mut slots, ea, 4);
            push_fp_slot(&mut slots, ea.wrapping_add(4), 4);
            8
        }
        _ => return None,
    };
    Some((ea, len, slots))
}

fn non_fp_write_range(ctx: &Context, ins: &Instruction) -> Option<(u32, u32)> {
    use iced_x86::{InstructionInfoFactory, Mnemonic, OpAccess};
    match ins.mnemonic() {
        Mnemonic::Push | Mnemonic::Pushf | Mnemonic::Pushfd | Mnemonic::Call => {
            let sz = ins.memory_size().size() as u32;
            let sz = if sz == 0 { 4 } else { sz };
            Some((ctx.cpu.regs.esp.wrapping_sub(sz), sz))
        }
        Mnemonic::Pusha | Mnemonic::Pushad => Some((ctx.cpu.regs.esp.wrapping_sub(32), 32)),
        Mnemonic::Stosb | Mnemonic::Movsb => Some((ctx.cpu.regs.edi, 1)),
        Mnemonic::Stosw | Mnemonic::Movsw => Some((ctx.cpu.regs.edi, 2)),
        Mnemonic::Stosd | Mnemonic::Movsd if ins.op0_kind() != OpKind::Register => {
            Some((ctx.cpu.regs.edi, 4))
        }
        _ => {
            let mem_op = (0..ins.op_count()).find(|&k| ins.op_kind(k) == OpKind::Memory)?;
            let mut factory = InstructionInfoFactory::new();
            let info = factory.info(ins);
            let writes = matches!(
                info.op_access(mem_op),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            );
            if !writes {
                return None;
            }
            let sz = ins.memory_size().size() as u32;
            (sz > 0)
                .then(|| mem_ea(ctx, ins).map(|ea| (ea, sz)))
                .flatten()
        }
    }
}

fn slot_bytes(ctx: &Context, off: usize, w: u8) -> [u8; 8] {
    let addr = if off < DATA_LEN as usize {
        DATA + off as u32
    } else {
        STACK_LO + (off - DATA_LEN as usize) as u32
    };
    let mut buf = [0u8; 8];
    for (k, b) in buf.iter_mut().take(w as usize).enumerate() {
        *b = ctx.memory.read::<u8>(addr + k as u32);
    }
    buf
}

/// A `Fun::barrier` run's safepoints, on this thread: the guest's compared windows (`out`'s)
/// each time the compiled code's loop barrier calls the stubs' `tcir_safepoint`
/// (`at_safepoint`), and each time `interp_until` is about to run an instruction that heads a
/// loop (`heads`), there with the interpreter's esp. The two runs' lists must agree
/// (`watch_apart`).
///
/// Then, in both runs alike, the safepoint writes guest memory, as another thread may at any
/// time: it adds 1 to the word at `POKED`; a sweep's TCX_BARRIER_SWEEP=2 (`flips` 2) also
/// flips the low bit of every byte of the data window, =3 that of every byte of the stack
/// window but the function's return address (the word at `kept`: the esp it starts with). A
/// load carried across a barrier misses it.
struct Watch {
    ctx: *mut Context,
    heads: BTreeSet<u32>,
    seen: Vec<(Vec<u8>, u32)>,
    flips: u8,
    kept: u32,
}

/// The data window's last word: what a `Fun::barrier` run's safepoints count in.
pub(crate) const POKED: u32 = DATA + DATA_LEN - 4;

thread_local! {
    static WATCH: std::cell::RefCell<Option<Watch>> = const { std::cell::RefCell::new(None) };
    /// The control of the `Fun::barrier` runs (tests_tcexec_barrier.rs): this thread's
    /// `check_target` lowers its cases without their barriers and checks them as if they had
    /// them, which must fail.
    pub(crate) static BARRIERS_DROPPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn watch_note(ctx: &mut Context, pc: Option<u32>) {
    WATCH.with_borrow_mut(|w| {
        if let Some(w) = w
            && pc.is_none_or(|pc| w.heads.contains(&pc))
        {
            w.seen.push((out(ctx, 0).mem, ctx.cpu.regs.esp));
            let flipped = match w.flips {
                2 => DATA..DATA + DATA_LEN,
                3 => STACK_LO..STACK + 4,
                _ => 0..0,
            };
            for a in flipped {
                if w.flips == 2 || !(w.kept..w.kept.wrapping_add(4)).contains(&a) {
                    let x = ctx.memory.read::<u8>(a);
                    ctx.memory.write::<u8>(a, x ^ 1);
                }
            }
            let n = ctx.memory.read::<u32>(POKED);
            ctx.memory.write::<u32>(POKED, n.wrapping_add(1));
        }
    });
}

/// Where the compiled run's safepoints (`got`) and the interpreter's loop-head visits (`want`)
/// differ: their counts, or the first safepoint whose memory does, and the first such byte's
/// address. Every byte of the data window counts, and the stack's from the interpreter's esp
/// up: what is below esp no correct program can read (deusex-web CLAUDE.md, leftover values).
fn watch_apart(got: &[(Vec<u8>, u32)], want: &[(Vec<u8>, u32)]) -> Option<String> {
    if got.len() != want.len() {
        return Some(format!(
            "{} safepoints, the interpreter ran loop heads {} times",
            got.len(),
            want.len()
        ));
    }
    for (n, ((g, _), (w, top))) in got.iter().zip(want).enumerate() {
        let addrs = (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK + 4);
        for (o, a) in addrs.enumerate() {
            if g[o] != w[o] && !(STACK_LO..*top).contains(&a) {
                return Some(format!(
                    "safepoint {n} of {}: byte {a:#x} is {:#x}, the interpreter's {:#x} (esp \
                     {top:#x})",
                    got.len(),
                    g[o],
                    w[o]
                ));
            }
        }
    }
    None
}

/// What the stubs' `tcir_safepoint` calls (`Loaded::safepoint`).
extern "C" fn at_safepoint() {
    let ctx = WATCH.with_borrow(|w| w.as_ref().map(|w| w.ctx));
    let ctx = ctx.expect("a loop barrier's safepoint outside a Fun::barrier run");
    watch_note(unsafe { &mut *ctx }, None);
}

/// Run the interpreter from `pc` until a `ret` at depth 0 (returns its target) or `limit` steps.
fn interp(ctx: &mut Context, pc: u32, limit: usize) -> Result<u32, String> {
    interp_until(ctx, pc, limit, None)
}

/// `interp`, stopping before `stop` (returns it) if it gets there first.
pub(crate) fn interp_until(
    ctx: &mut Context,
    pc: u32,
    limit: usize,
    stop: Option<u32>,
) -> Result<u32, String> {
    interp_served(ctx, pc, limit, stop, &BTreeSet::new(), None)
}

/// `interp_until`; `heads`: where a flat DOS function serves a requested interrupt (its loop
/// heads). `unwind_esp`: when set (called from `callee`), a jump whose `esp` has already moved
/// past the caller-pushed return address slot (a `longjmp` out of the callee) marks
/// `ctx.unwinding` and returns the jump target.
fn interp_served(
    ctx: &mut Context,
    mut pc: u32,
    limit: usize,
    stop: Option<u32>,
    heads: &BTreeSet<u32>,
    unwind_esp: Option<u32>,
) -> Result<u32, String> {
    let mut depth = 0u32;
    for _ in 0..limit {
        watch_note(ctx, Some(pc));
        if Some(pc) == stop {
            return Ok(pc);
        }
        if heads.contains(&pc) && runtime::interrupt::max_depth() == 0 {
            runtime::interrupt::serve(ctx);
        }
        STEPS.set(STEPS.get() + 1);
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let ins = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
        if ins.is_invalid() {
            return Err(format!("interpreter: invalid code at {pc:#x}"));
        }
        let next = ins.next_ip32();
        let fp_write = fp_store_slots(ctx, &ins);
        let before_slots = if fp_write.is_none() {
            FP_STORES.with_borrow(|slots| {
                if slots.is_empty() {
                    Vec::new()
                } else {
                    slots
                        .iter()
                        .map(|&(off, w)| (off, w, slot_bytes(ctx, off, w)))
                        .collect()
                }
            })
        } else {
            Vec::new()
        };
        let clear_range = if !before_slots.is_empty() {
            non_fp_write_range(ctx, &ins)
        } else {
            None
        };
        let flow = step_instr(ctx, &ins);
        if let Some((ea, len, slots)) = fp_write {
            clear_fp_stores_range(ea, len);
            if !slots.is_empty() {
                FP_STORES.with_borrow_mut(|s| s.extend(slots));
            }
        } else {
            if let Some((ea, len)) = clear_range {
                clear_fp_stores_range(ea, len);
            }
            if !before_slots.is_empty() {
                FP_STORES.with_borrow_mut(|slots| {
                    slots.retain(|&(off, w)| {
                        before_slots
                            .iter()
                            .find(|&&(o, bw, _)| o == off && bw == w)
                            .is_none_or(|&(_, _, ref prev)| slot_bytes(ctx, off, w) == *prev)
                    });
                });
            }
        }
        match flow {
            Flow::Next => pc = next,
            Flow::Jump(t) => {
                if let Some(entry_esp) = unwind_esp
                    && ctx.cpu.regs.esp.wrapping_sub(entry_esp).wrapping_sub(1) < 0x8000_0000
                {
                    ctx.unwinding = true;
                    return Ok(t);
                }
                pc = t;
            }
            Flow::Fault(t) => pc = t,
            Flow::Call(t) => {
                ctx.push32(next);
                depth += 1;
                pc = t;
            }
            Flow::Call16(t) => {
                ctx.push16_flat(next as u16);
                depth += 1;
                pc = t;
            }
            Flow::Ret(t) => {
                if depth == 0 {
                    return Ok(t);
                }
                depth -= 1;
                pc = t;
            }
        }
    }
    Err(format!("interpreter: no return in {limit} steps"))
}

/// The C entry every `tcc_X` and `tcir_dispatch` forwards to: the callee in the interpreter.
unsafe extern "C-unwind" fn callee(st: *mut u8, target: u32) -> u32 {
    let ctx = unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) };
    // A case with the program's functions (tests_tcexec_rep.rs): the runtime's dispatch.
    if !ctx.funcs.is_empty() {
        return ctx.dispatch(target);
    }
    let entry_esp = ctx.cpu.regs.esp;
    let ret = interp_served(
        ctx,
        target,
        100_000,
        None,
        &BTreeSet::new(),
        Some(entry_esp),
    )
    .unwrap_or_else(|e| panic!("callee {target:#x}: {e}"));
    // Match `runtime::interp::run`: every hand-over back to compiled code leaves x87 plain.
    ctx.cpu.fpu.to_plain();
    ret
}

/// The function's blocks as tc's partition gives them: starts at the entry, each branch target
/// inside it and after each jcc/jmp/ret; a block runs on past calls.
/// `extra`: more leaders (a jump table's targets).
pub(crate) fn blocks_of(code: &[u8], at: u32, extra: &[u32]) -> Vec<(u32, Vec<Instruction>)> {
    let mut all = Vec::new();
    let mut d = Decoder::with_ip(32, code, at as u64, DecoderOptions::NONE);
    while d.can_decode() {
        let i = d.decode();
        // int3 pads the end (an int3 with code after it is the code's).
        let rest = &code[(i.ip32() - at) as usize..];
        if i.mnemonic() == iced_x86::Mnemonic::Int3 && rest.iter().all(|&x| x == 0xcc) {
            break;
        }
        all.push(i);
    }
    let mut leaders = BTreeSet::from([at]);
    for i in &all {
        match i.flow_control() {
            FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch => {
                if i.op0_kind() == OpKind::NearBranch32 {
                    leaders.insert(i.near_branch32());
                }
                leaders.insert(i.next_ip32());
            }
            FlowControl::Return | FlowControl::IndirectBranch => {
                leaders.insert(i.next_ip32());
            }
            _ => {}
        }
    }
    leaders.extend(extra.iter().copied());
    let mut out: Vec<(u32, Vec<Instruction>)> = Vec::new();
    for i in all {
        if leaders.contains(&i.ip32()) || out.is_empty() {
            out.push((i.ip32(), Vec::new()));
        }
        out.last_mut().unwrap().1.push(i);
    }
    out
}

/// A case: the function (at its slot) and the callees it calls (each at a slot of its own,
/// run only by the interpreter).
pub(crate) struct Fun {
    pub name: String,
    pub body: Asm,
    pub callees: Vec<Asm>,
    /// A jump table at this address (outside the compared windows): the body pushes its
    /// targets' labels here, in table order, after placing them; the harness writes their addresses there and
    /// hands them to `Formed::with_jumps` for the `jmp [..+addr]` that reads it.
    pub table: Option<(u32, Labels)>,
    /// Some runs leave mid-way (EXIT_NEXT, EXIT_JUMP: a jump the function doesn't know) and
    /// the interpreter carries on there, as `runtime::tcir::enter`'s dispatch does; at least
    /// one run must. Otherwise every run returns (EXIT_RET).
    pub leaves: bool,
    /// Spin checks (front::Formed::with_spins) at the loop heads (blocks a branch jumps back
    /// to), every time round or not; every run must call `tcir_spin` this many times.
    pub spin: Option<(bool, u32)>,
    /// Loop barriers (front::Formed::with_barriers, tc's TC_LOOP_BARRIER) at the loop heads
    /// (as `spin`'s): the request word is 1 in every run, so each barrier calls
    /// `tcir_safepoint`, and at each call the guest's compared memory must be what the
    /// interpreter has when it reaches a loop head for the same time (`Watch`): as many
    /// barriers as the x86 code runs loop heads, each with every earlier store in memory.
    /// Each safepoint then writes guest memory (`POKED`), in both runs: every later load must
    /// see it.
    /// TCX_BARRIER_SWEEP=1 sets it for every case (and only reports the callers' text checks):
    /// which plans still fire at a barrier head. =2: its safepoints also flip a bit of every
    /// byte of the data window, =3: of the stack window (`Watch`); runs the x86 code doesn't
    /// finish that way are skipped, and the tests' own by-hand expectations aren't checked.
    pub barrier: bool,
    /// TC_ATOMICS (front::Formed::with_atomics): xchg with memory as the atomic swap.
    pub atomics: bool,
    /// The counted build (front::Formed::with_count, TC_IR_COUNT): in every run that returns,
    /// the instructions the compiled code counts (`tcir_count`'s inline + helper), with its
    /// callees' (interpreted), are the ones the interpreter steps from the same start, and this
    /// many of them ran through a helper.
    pub count: Option<u64>,
    /// In a writable section (tc's smc_offsets; front::Formed::with_patched): every
    /// instruction's displacement and immediate are read from the code bytes at run time, so
    /// code its callees patch runs patched.
    pub writable: bool,
    /// Rewritten instructions (tc's smc sites; front::Formed::with_checks): the code bytes to
    /// compare before each of these addresses, and how many of the runs must leave there
    /// (EXIT_GUARD), in the state the interpreter reaches it in; the other runs return.
    pub site: Option<(Vec<(u32, Vec<front::ByteCheck>)>, usize)>,
    /// Of those sites, the ones with other versions compiled in (front::Formed::with_versions).
    pub versions: Vec<(u32, front::Versions)>,
    /// Enter at this block start (its index among the function's blocks) instead of the
    /// function's own address, the compiled function and the interpreter alike: tc's dispatch
    /// enters a function at any block (front::tcfn::lower's entries).
    pub enter: usize,
    /// Overlapping blocks (deusex-web issue 2968): for each of these offsets into the body, one
    /// more of tc's blocks, decoded from that byte (the middle of an instruction: a false
    /// entry) to the end of the block the decode runs into.
    pub overlap: Vec<u32>,
    /// Code tc has no block for (deusex-web issue 2968): at each of these offsets into the
    /// body the block before ends, where a jump table starts (tc gather/tables.rs), and no
    /// block starts before the next branch target. A run that gets there leaves for the
    /// interpreter (`leaves`).
    pub cut: Vec<u32>,
    /// A flat DOS module's function (front::tcfn::form_dos; tests_tcexec_dos.rs).
    pub dos: Option<Dos>,
}

#[derive(Clone, Copy)]
pub(crate) struct Dos {
    /// The interpreter runs the case too, serving interrupts at the same loop heads as the
    /// compiled code. False: it doesn't have one of the instructions, and the compiled run has
    /// the hooks' oracle alone (which gets that run's end twice).
    pub interp: bool,
    /// Lower with flat-DOS Mode X (`--vga-planar`) guards on guest memory accesses.
    pub vga_planar: bool,
}

pub(crate) type Labels = Rc<RefCell<Vec<CodeLabel>>>;

/// Where jump tables go: past the data window, never reset by `init` nor compared.
const TABLE: u32 = DATA + 0x400;

pub(crate) fn fun(name: &str, body: Asm, callees: Vec<Asm>) -> Fun {
    Fun {
        name: name.into(),
        body,
        callees,
        table: None,
        leaves: false,
        spin: None,
        barrier: false,
        atomics: false,
        count: None,
        writable: false,
        site: None,
        versions: Vec::new(),
        enter: 0,
        dos: None,
        overlap: Vec::new(),
        cut: Vec::new(),
    }
}

pub(crate) fn assemble(f: &Asm, at: u32, what: &str) -> Vec<u8> {
    assemble_labels(f, at, what, None).0
}

/// The code, and the addresses of the labels `f` pushed onto `labels`.
fn assemble_labels(f: &Asm, at: u32, what: &str, labels: Option<&Labels>) -> (Vec<u8>, Vec<u32>) {
    if let Some(l) = labels {
        l.borrow_mut().clear();
    }
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap_or_else(|e| panic!("{what}: {e}"));
    let r = a
        .assemble_options(
            at as u64,
            BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS,
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let ips = labels.map_or(Vec::new(), |l| {
        l.borrow()
            .iter()
            .map(|x| r.label_ip(x).unwrap_or_else(|e| panic!("{what}: {e}")) as u32)
            .collect()
    });
    let mut b = r.inner.code_buffer;
    assert!(b.len() < SPAN as usize, "{what}: {} bytes", b.len());
    b.resize(SPAN as usize, 0xcc);
    (b, ips)
}

/// The compiled module, loaded: each function's t_X.
pub(crate) struct Loaded {
    handle: *mut c_void,
    x87: bool,
    /// Has functions with their registers in host registers (llvm_body.rs): those leave out
    /// writes below the returned ESP nobody reads (a return address, a promoted slot).
    leftovers: bool,
    pub(crate) fns: Vec<TFn>,
    /// The stubs' count of `tcir_spin` calls.
    pub(crate) spins: *mut u32,
    /// The stubs' `tcir_max_depth`: a test may lower it to simulate an interrupt.
    pub(crate) limit: *mut u32,
    /// The stubs' `tcir_after_return` (runtime interrupt.rs AFTER_RETURN): a test may set it, as
    /// a request deferred to the trampoline does.
    pub(crate) owed: *mut u8,
    /// The simulated scheduler mode, local to these stubs.
    pub(crate) parallel: *mut u8,
    /// The stubs' `tcir_safepoint_requests` (runtime interrupt.rs SAFEPOINT_REQUESTS), 0 at
    /// load, and the function their `tcir_safepoint` calls (`at_safepoint` at load).
    pub(crate) requests: *mut u32,
    pub(crate) safepoint: *mut usize,
    /// The stubs' `tcir_count` (runtime ircount's counters, by class).
    count: *mut [u64; 4],
    /// The stubs' count of calls to each of `EXTERNS`, in its order.
    pub(crate) calls: Vec<*mut u32>,
    /// The function each of `EXTERNS`' stubs calls (`tcx_p_<name>`), in its order: `load` sets
    /// it to the runtime's own (`extern_fns`); a test may point one elsewhere.
    pub(crate) ptrs: Vec<*mut usize>,
}

impl Loaded {
    pub(crate) fn extern_calls(&self, name: &str) -> u32 {
        let i = EXTERNS
            .iter()
            .position(|(n, ..)| *n == name)
            .expect("unknown extern");
        unsafe { *self.calls[i] }
    }

    pub(crate) fn reset_extern_calls(&self, name: &str) {
        let i = EXTERNS
            .iter()
            .position(|(n, ..)| *n == name)
            .expect("unknown extern");
        let p = self.calls[i];
        unsafe { *p = 0 };
    }

    pub(crate) fn dlsym_ptr(&self, name: &str) -> *const u8 {
        let c = CString::new(name).unwrap();
        unsafe { dlsym(self.handle, c.as_ptr()) as *const u8 }
    }
}

fn run_cmd(c: &mut std::process::Command, what: &str) -> Result<(), String> {
    let o = c.output().map_err(|e| format!("{what}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{what}: {}", String::from_utf8_lossy(&o.stderr)))
    }
}

/// opt + llc each module, cc -shared, dlopen; None when the tools are missing.
pub(crate) fn load(ll: &str, stubs: &str, name: &str, entries: &[u32]) -> Option<Loaded> {
    load_modules(&[ll, stubs], name, entries)
}

pub(crate) fn load_modules(modules: &[&str], name: &str, entries: &[u32]) -> Option<Loaded> {
    load_modules_folded(modules, name, entries, false)
}

pub(crate) fn load_modules_folded(
    modules: &[&str],
    name: &str,
    entries: &[u32],
    folded: bool,
) -> Option<Loaded> {
    load_modules_with_args(modules, name, entries, folded, &[], &[])
}

pub(crate) fn load_modules_with_args(
    modules: &[&str],
    name: &str,
    entries: &[u32],
    folded: bool,
    opt_extra: &[&str],
    llc_extra: &[&str],
) -> Option<Loaded> {
    crate::tests_tcexec_callargs::check(name, modules);
    crate::tests_tcgeneric::check_loaded(name, modules);
    crate::tests_tcwasm::loaded(name, modules, entries);
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        eprintln!("{name}: no llvm-tools in the toolchain; skipped");
        return None;
    };
    if std::process::Command::new("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("{name}: no cc; skipped");
        return None;
    }
    // A directory per load: dlopen of a path already open hands back that library, so a
    // second module of the same name ran the first's code (tc_rep_bulk's 16 cases, all
    // "tc_rep_bulk", ran the df-false movsb module; tc_rewritten_sites' counted build ran the
    // uncounted one).
    static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("theseus-tcexec-{}-{n}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Register-form x86-64 modules no longer emit per-function `t_X` wrappers; synthesize a tiny
    // test entry shim delegating to the production `@tcir_enter` adapter when entries need `t_X`.
    let has_def = |sym: &str| {
        let pat = format!("@{sym}(");
        modules.iter().any(|m| {
            m.lines()
                .any(|l| l.starts_with("define ") && l.contains(&pat))
        })
    };
    let host_row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&crate::calls::X86_64);
    let mut shim = String::new();
    let mut need_leave = false;
    for &e in entries {
        if !has_def(&format!("t_{e:x}")) && has_def(&format!("tr_{e:x}")) {
            if shim.is_empty() {
                shim += &llvm::tcir_enter_only(host_row);
            }
            let tr = format!("tr_{e:x}");
            shim += &host_row.declare(&tr);
            let tm = format!("tm_{e:x}");
            let fold_esp = if folded {
                "  %ef = and i32 %esp, 536870911\n  %ez = zext i32 %ef to i64\n"
            } else {
                "  %ez = zext i32 %esp to i64\n"
            };
            if has_def(&tm) {
                shim += &host_row.declare(&tm);
                shim += &format!(
                    "define i64 @t_{e:x}(ptr %st, ptr %mem, i32 %pc_in) {{\n\
                       %start = icmp eq i32 %pc_in, {}\n\
                       br i1 %start, label %first, label %middle\n\
                     first:\n\
                       %esp_p = getelementptr inbounds i8, ptr %st, i64 24\n\
                       %esp = load i32, ptr %esp_p, align 4\n\
                     {fold_esp}\
                       %ep = getelementptr i8, ptr %mem, i64 %ez\n\
                       %er = load i32, ptr %ep, align 1\n\
                       %er64 = zext i32 %er to i64\n\
                       %r = call i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr @{tr})\n\
                       %norm = icmp eq i64 %r, 0\n\
                       %ret = select i1 %norm, i64 %er64, i64 %r\n\
                       ret i64 %ret\n\
                     middle:\n\
                       %rm = tail call i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr @{tm})\n\
                       ret i64 %rm\n\
                     }}\n",
                    e as i32
                );
            } else {
                need_leave = true;
                shim += &format!(
                    "define i64 @t_{e:x}(ptr %st, ptr %mem, i32 %pc_in) {{\n\
                       %start = icmp eq i32 %pc_in, {}\n\
                       br i1 %start, label %first, label %miss\n\
                     first:\n\
                       %esp_p = getelementptr inbounds i8, ptr %st, i64 24\n\
                       %esp = load i32, ptr %esp_p, align 4\n\
                     {fold_esp}\
                       %ep = getelementptr i8, ptr %mem, i64 %ez\n\
                       %er = load i32, ptr %ep, align 1\n\
                       %er64 = zext i32 %er to i64\n\
                       %r = call i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr @{tr})\n\
                       %norm = icmp eq i64 %r, 0\n\
                       %ret = select i1 %norm, i64 %er64, i64 %r\n\
                       ret i64 %ret\n\
                     miss:\n\
                       %bad = call i64 @tcir_leave(ptr %st, i32 %pc_in, i32 {})\n\
                       ret i64 %bad\n\
                     }}\n",
                    e as i32,
                    runtime::exit_kind::EXIT_ENTRY
                );
            }
        }
    }
    if need_leave {
        shim += "declare i64 @tcir_leave(ptr, i32, i32)\n";
    }
    if modules.iter().any(|m| m.contains("@tr_via(")) && !has_def("tr_via") {
        let existing = shim.clone();
        shim += &llvm::tcir_via_folded(host_row, &existing, folded);
    }
    let mut all_modules: Vec<&str> = modules.to_vec();
    if !shim.is_empty() {
        all_modules.push(&shim);
    }
    let v3_env = cfg!(target_arch = "x86_64")
        && opt_extra.is_empty()
        && llc_extra.is_empty()
        && std::env::var_os("THESEUS_TEST_V3").is_some();
    let v3_triple = if cfg!(target_os = "macos") {
        "-mtriple=x86_64-apple-darwin"
    } else if cfg!(target_os = "windows") {
        "-mtriple=x86_64-pc-windows-msvc"
    } else {
        "-mtriple=x86_64-unknown-linux-gnu"
    };
    let v3_opt = [v3_triple, "-mcpu=x86-64-v3"];
    let v3_llc = [v3_triple, "-mcpu=x86-64-v3", "-fp-contract=off"];
    let (opt_extra, llc_extra): (&[&str], &[&str]) = if v3_env {
        (&v3_opt, &v3_llc)
    } else {
        (opt_extra, llc_extra)
    };
    let mut objs = Vec::new();
    for (k, text) in all_modules.iter().enumerate() {
        let src = dir.join(format!("m{k}.ll"));
        std::fs::write(&src, text).unwrap();
        let bc = dir.join(format!("m{k}.bc"));
        let obj = dir.join(format!("m{k}.o"));
        crate::tests_tcexec_opt::optimize(opt.as_ref(), text, &src, &bc, opt_extra);
        let r = run_cmd(
            std::process::Command::new(&llc)
                .args(crate::tests_tcexec_opt::llc_args(text))
                .args(llc_extra)
                .args(["-filetype=obj", "-relocation-model=pic"])
                .arg("-o")
                .arg(&obj)
                .arg(&bc),
            "llc",
        );
        if let Err(e) = r {
            panic!("{name}: {e}\n{text}");
        }
        objs.push(obj);
    }
    let so = dir.join("t.so");
    run_cmd(
        std::process::Command::new("cc")
            .args(["-shared", "-o"])
            .arg(&so)
            .args(&objs)
            .arg("-lm"),
        "cc",
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let path = CString::new(so.to_str().unwrap()).unwrap();
    let h = unsafe { dlopen(path.as_ptr(), RTLD_NOW) };
    if h.is_null() {
        let e = unsafe { std::ffi::CStr::from_ptr(dlerror()) };
        panic!("{name}: dlopen: {e:?}");
    }
    let cb = CString::new("tcx_cb").unwrap();
    let slot = unsafe { dlsym(h, cb.as_ptr()) } as *mut usize;
    assert!(!slot.is_null(), "{name}: no tcx_cb");
    unsafe { *slot = callee as *const () as usize };
    let mut ptrs = Vec::new();
    for ((name, ..), f) in EXTERNS.iter().zip(extern_fns()) {
        let n = CString::new(format!("tcx_p_{name}")).unwrap();
        let p = unsafe { dlsym(h, n.as_ptr()) } as *mut usize;
        assert!(!p.is_null(), "{name}: no tcx_p_{name}");
        unsafe { *p = f };
        ptrs.push(p);
    }
    let fns = entries
        .iter()
        .map(|e| {
            let s = CString::new(format!("t_{e:x}")).unwrap();
            let p = unsafe { dlsym(h, s.as_ptr()) };
            assert!(!p.is_null(), "{name}: no t_{e:x}");
            unsafe { std::mem::transmute::<*mut c_void, TFn>(p) }
        })
        .collect();
    // The object stays loaded (the test process ends soon); the files go.
    let _ = std::fs::remove_dir_all(&dir);
    let sname = CString::new("tcx_spins").unwrap();
    let spins = unsafe { dlsym(h, sname.as_ptr()) } as *mut u32;
    assert!(!spins.is_null(), "{name}: no tcx_spins");
    let cname = CString::new("tcir_count").unwrap();
    let count = unsafe { dlsym(h, cname.as_ptr()) } as *mut [u64; 4];
    assert!(!count.is_null(), "{name}: no tcir_count");
    let calls = EXTERNS
        .iter()
        .map(|(x, ..)| {
            let n = CString::new(format!("tcx_n_{x}")).unwrap();
            let p = unsafe { dlsym(h, n.as_ptr()) } as *mut u32;
            assert!(!p.is_null(), "{name}: no tcx_n_{x}");
            p
        })
        .collect();
    let limit = unsafe { dlsym(h, c"tcx_limit".as_ptr()) } as *mut u32;
    assert!(!limit.is_null(), "{name}: no tcx_limit");
    let parallel = unsafe { dlsym(h, c"tcx_parallel".as_ptr()) } as *mut u8;
    assert!(!parallel.is_null(), "{name}: no tcx_parallel");
    let owed = unsafe { dlsym(h, c"tcx_owed".as_ptr()) } as *mut u8;
    assert!(!owed.is_null(), "{name}: no tcx_owed");
    let requests = unsafe { dlsym(h, c"tcx_requests".as_ptr()) } as *mut u32;
    assert!(!requests.is_null(), "{name}: no tcx_requests");
    let safepoint = unsafe { dlsym(h, c"tcx_safepoint".as_ptr()) } as *mut usize;
    assert!(!safepoint.is_null(), "{name}: no tcx_safepoint");
    unsafe { *safepoint = at_safepoint as *const () as usize };
    Some(Loaded {
        handle: h,
        x87: modules.iter().any(|ll| ll.contains("%vst =")),
        leftovers: (modules.iter().flat_map(|ll| ll.lines()))
            .any(|l| l.starts_with("define ") && l.contains("@tr_")),
        parallel,
        requests,
        safepoint,
        fns,
        spins,
        count,
        calls,
        ptrs,
        limit,
        owed,
    })
}

/// The runtime externs compiled code calls (llvm.rs HEADER): name, return type, parameter
/// types. The stubs call each through a pointer (`tcx_p_<name>`) that `load` sets to the
/// runtime's own function (`extern_fns`).
pub(crate) const EXTERNS: &[(&str, &str, &[&str])] = &[
    ("tcir_recursion_room", "i32", &["ptr"]),
    ("tcir_call_skipped", "i32", &["ptr", "i32", "i32", "ptr"]),
    ("tcir_call_nested", "i32", &["ptr", "i32", "i32", "ptr"]),
    ("tcir_finish", "i32", &["ptr", "i32", "i64"]),
    ("tcir_rdtsc", "i64", &[]),
    ("tcir_rcpss", "i32", &["i32"]),
    ("tcir_rsqrtss", "i32", &["i32"]),
    ("tcir_f2xm1", "double", &["double"]),
    ("tcir_fscale", "double", &["double", "double"]),
    ("tcir_fyl2x", "double", &["double", "double"]),
    ("tcir_fyl2xp1", "double", &["double", "double"]),
    ("tcir_fpu_image", "void", &["ptr", "i32", "i32"]),
    ("tcir_xchg", "i32", &["ptr", "i32", "i32", "i32"]),
    ("tcir_x87", "double", &["i32", "i32", "double", "double"]),
    ("tcir_fist", "i64", &["i32", "i32", "double"]),
    ("tcir_bcd", "i64", &["i32", "i32", "i32", "i32"]),
    ("tcir_locked", "i32", &["ptr", "i32", "i32", "i32", "i32"]),
    ("tcir_port_in", "i32", &["i32"]),
    ("tcir_dos", "i32", &["ptr", "i32", "i32", "i32"]),
    ("tcir_vga_read_1", "i32", &["ptr", "i32"]),
    ("tcir_vga_read_2", "i32", &["ptr", "i32"]),
    ("tcir_vga_read_4", "i32", &["ptr", "i32"]),
    ("tcir_vga_write_1", "void", &["ptr", "i32", "i32"]),
    ("tcir_vga_write_2", "void", &["ptr", "i32", "i32"]),
    ("tcir_vga_write_4", "void", &["ptr", "i32", "i32"]),
    ("tcir_rep_movs", "void", &["ptr", "i32", "i32"]),
    ("tcir_rep_stos", "void", &["ptr", "i32"]),
    ("tcir_cmpxchg", "i32", &["ptr", "i32", "i32", "i32", "i32"]),
    ("tcir_cmpxchg8b", "i64", &["ptr", "i32", "i64", "i64"]),
    (
        "tcir_divide_error",
        "i32",
        &["ptr", "i32", "i32", "i32", "i32"],
    ),
    ("tcir_trap", "i64", &["ptr", "i32"]),
    ("tcir_ret_flags_trap", "void", &["ptr", "i32", "i32"]),
    // irsimd:
    ("tcir_fprem", "double", &["double", "double", "i32"]),
    ("tcir_fprem_cc", "i32", &["double", "double", "i32"]),
    ("tcir_ldmxcsr", "void", &["ptr", "i32"]),
    ("tcir_stmxcsr", "i32", &["ptr"]),
    ("tcir_maskmov", "void", &["ptr", "i32", "i32", "i32"]),
    // llvm_body.rs:
    ("tcir_attention", "i64", &["ptr", "i32"]),
    ("tcir_left", "i64", &["ptr", "i32"]),
    ("tcir_builtin", "i64", &["ptr", "ptr"]),
    ("tcir_call", "i64", &["ptr", "i32"]),
    ("tcir_entry_hook", "i64", &["ptr", "i32"]),
    ("tcir_jump", "i64", &["ptr", "i32"]),
    ("tcir_ret_dispatch", "i64", &["ptr", "i32"]),
    ("tcir_leave", "i64", &["ptr", "i32", "i32"]),
];

/// Index of `name` in `EXTERNS` (for `Loaded::calls` and `Loaded::ptrs`).
pub(crate) fn extern_index(name: &str) -> usize {
    EXTERNS
        .iter()
        .position(|e| e.0 == name)
        .unwrap_or_else(|| panic!("unknown extern: {name}"))
}

/// `EXTERNS`' functions, in its order.
fn extern_fns() -> [usize; EXTERNS.len()] {
    use runtime::tcir as t;
    [
        t::tcir_recursion_room as *const () as usize,
        t::tcir_call_skipped as *const () as usize,
        t::tcir_call_nested as *const () as usize,
        t::tcir_finish as *const () as usize,
        t::tcir_rdtsc as *const () as usize,
        t::tcir_rcpss as *const () as usize,
        t::tcir_rsqrtss as *const () as usize,
        t::tcir_f2xm1 as *const () as usize,
        t::tcir_fscale as *const () as usize,
        t::tcir_fyl2x as *const () as usize,
        t::tcir_fyl2xp1 as *const () as usize,
        t::tcir_fpu_image as *const () as usize,
        t::tcir_xchg as *const () as usize,
        t::tcir_x87 as *const () as usize,
        t::tcir_fist as *const () as usize,
        runtime::tcir_bcd as *const () as usize,
        t::tcir_locked as *const () as usize,
        t::tcir_port_in as *const () as usize,
        runtime::tcir_dos::tcir_dos as *const () as usize,
        runtime::tcir_dos::tcir_vga_read_1 as *const () as usize,
        runtime::tcir_dos::tcir_vga_read_2 as *const () as usize,
        runtime::tcir_dos::tcir_vga_read_4 as *const () as usize,
        runtime::tcir_dos::tcir_vga_write_1 as *const () as usize,
        runtime::tcir_dos::tcir_vga_write_2 as *const () as usize,
        runtime::tcir_dos::tcir_vga_write_4 as *const () as usize,
        t::tcir_rep_movs as *const () as usize,
        t::tcir_rep_stos as *const () as usize,
        t::tcir_cmpxchg as *const () as usize,
        t::tcir_cmpxchg8b as *const () as usize,
        t::tcir_divide_error as *const () as usize,
        t::tcir_trap as *const () as usize,
        t::tcir_ret_flags_trap as *const () as usize,
        // irsimd:
        t::tcir_fprem as *const () as usize,
        t::tcir_fprem_cc as *const () as usize,
        t::tcir_ldmxcsr as *const () as usize,
        t::tcir_stmxcsr as *const () as usize,
        t::tcir_maskmov as *const () as usize,
        // llvm_body.rs:
        t::tcir_attention as *const () as usize,
        t::tcir_left as *const () as usize,
        t::tcir_builtin as *const () as usize,
        call_out as *const () as usize,
        t::tcir_entry_hook as *const () as usize,
        t::tcir_jump as *const () as usize,
        t::tcir_ret_dispatch as *const () as usize,
        t::tcir_leave as *const () as usize,
    ]
}

/// TCX_REGISTERS=1: every check runs its cases in the form that calls with the registers in host
/// registers (llvm_body.rs), here and as wasm. The caller's text checks are of the other form
/// and aren't made.
fn registers() -> bool {
    std::env::var("TCX_REGISTERS").is_ok_and(|v| v == "1")
}

thread_local! {
    /// Where a body left to the runtime, and how: what `t_X` returns in the other form.
    static LEFT: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

/// `tcir_call` for these tests: what is called runs as a `tcc_X` does (`callee`), or through
/// the real `runtime::tcir::tcir_call` when the test installed a `CodeMap` of functions.
extern "C-unwind" fn call_out(st: *mut u8, target: u32) -> u64 {
    let ctx = unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) };
    if !ctx.funcs.is_empty() {
        return unsafe { runtime::tcir::tcir_call(st, target) };
    }
    unsafe { runtime::tcir::tcir_left(st, callee(st, target)) }
}

/// `tcir_jump` for `check`, which goes on in the interpreter itself.
extern "C-unwind" fn jump_out(_: *mut u8, pc: u32) -> u64 {
    LEFT.set(Some((ir::EXIT_JUMP, pc)));
    runtime::exit_kind::pack(ir::EXIT_RET, pc)
}

/// `tcir_leave` likewise: the runtime's own only for a trap.
extern "C-unwind" fn leave(st: *mut u8, pc: u32, kind: u32) -> u64 {
    if kind == ir::EXIT_TRAP {
        return unsafe { runtime::tcir::tcir_leave(st, pc, kind) };
    }
    LEFT.set(Some((kind, pc)));
    runtime::exit_kind::pack(ir::EXIT_RET, pc)
}

/// The second module: tcc_X for the callees and tcir_dispatch, all through `tcx_cb` (which the
/// test points at `callee`), the runtime's tcir_xmm_off and tcir_fpu_cw_off. Each stub counts its
/// calls (`tcx_n_<name>`, `Loaded::calls`).
pub(crate) fn stubs(callees: &BTreeSet<u32>) -> String {
    let mut s = String::from(
        "@tcx_cb = global ptr null\n@tcx_spins = global i32 0\n@tcir_count = global [5 x i64] zeroinitializer\n",
    );
    s += "@tcir_parallel = alias i8, ptr @tcx_parallel\n@tcx_parallel = global i8 0\n";
    s += "@tcir_after_return = alias i8, ptr @tcx_owed\n@tcx_owed = global i8 0\n";
    s += "define void @tcir_spin() {\n  %v = load i32, ptr @tcx_spins\n  %n = add i32 %v, 1\n  store i32 %n, ptr @tcx_spins\n  ret void\n}\n";
    // ir::Op::Barrier's request word and safepoint entry (`Loaded::requests`, `safepoint`).
    s += "@tcir_safepoint_requests = alias i32, ptr @tcx_requests\n@tcx_requests = global i32 0\n@tcx_safepoint = global ptr null\ndefine void @tcir_safepoint() {\n  %p = load ptr, ptr @tcx_safepoint\n  call void %p()\n  ret void\n}\n";
    s += &format!(
        "@tcir_xmm_off = global i64 {}\n@tcir_fpu_cw_off = global i64 {}\n@tcir_mmx_off = global i64 {}\n@tcir_mmx_stride = global i64 {}\n@tcir_func_cache_off = global i64 {}\n",
        runtime::tcir::tcir_xmm_off,
        runtime::tcir::tcir_fpu_cw_off,
        runtime::tcir::tcir_mmx_off,
        runtime::tcir::tcir_mmx_stride,
        runtime::tcir::tcir_func_cache_off
    );
    s += "@tcir_max_depth = alias i32, ptr @tcx_limit\n@tcx_limit = global i32 -1\n";
    for (name, ret, params) in EXTERNS.iter().copied() {
        let decl: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(k, t)| format!("{t} %a{k}"))
            .collect();
        let decl = decl.join(", ");
        let (call, back) = match ret {
            "void" => ("", "ret void".to_string()),
            _ => ("%r = ", format!("ret {ret} %r")),
        };
        s += &format!(
            "@tcx_p_{name} = global ptr null\n@tcx_n_{name} = global i32 0\ndefine {ret} @{name}({decl}) {{\n  %n = load i32, ptr @tcx_n_{name}\n  %n1 = add i32 %n, 1\n  store i32 %n1, ptr @tcx_n_{name}\n  %p = load ptr, ptr @tcx_p_{name}\n  {call}call {ret} %p({decl})\n  {back}\n}}\n"
        );
    }
    let names = callees
        .iter()
        .map(|t| format!("tcc_{t:x}"))
        .chain(["tcir_dispatch".to_string()]);
    for n in names {
        s += &format!(
            "define i32 @{n}(ptr %st, i32 %e) {{\n  %p = load ptr, ptr @tcx_cb\n  %r = call i32 %p(ptr %st, i32 %e)\n  ret i32 %r\n}}\n"
        );
    }
    s
}

/// Doubles of interest for the x87 stack: signs, zeros, infinities, quiet NaNs, denormals,
/// values that round (as integers and to singles), the int16/int32 edges.
const DVALS: [f64; 16] = [
    1.0,
    -1.5,
    0.0,
    -0.0,
    f64::INFINITY,
    f64::NEG_INFINITY,
    2.5,
    -3.5,
    1e-310,
    123456.789,
    -2147483648.5,
    32767.5,
    0.1,
    1e300,
    -7.0,
    3.0,
];

/// Words of interest for the data window: singles, the halves of doubles, integers.
pub(crate) const WVALS: [u32; 16] = [
    0x3f80_0000,
    0xbfc0_0000,
    0x0000_0000,
    0x8000_0000,
    0x7f80_0000,
    0x4049_0fdb,
    0x7fc0_0000,
    0x0000_0001,
    0x4000_0000,
    0x3ff8_0000,
    0xffff_ffff,
    0x0000_7fff,
    0x1234_5678,
    0x4120_0000,
    0xc2c8_0000,
    0x3eaa_aaab,
];

/// The state a run starts from (`k`: the variant): GPRs (esi, edi at DATA), the x87 stack at
/// depth k % 4 (top 8 - depth) with DVALS, the control word's rounding mode by k / 4 % 4, the
/// condition codes, xmm0-7, and the data window.
pub(crate) fn init(ctx: &mut Context, k: usize) {
    FP_STORES.with_borrow_mut(Vec::clear);
    // Everything a run can change, the parts set below included: a register left out would
    // carry the compiled run's value into the interpreter's (fs did).
    ctx.cpu = CPU::default();
    ctx.cpu64 = Default::default();
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx) = (
        WVALS[k % 16],
        (k as u32 % 5) + 1,
        WVALS[(k + 3) % 16],
        k as u32,
    );
    (r.esi, r.edi, r.ebp) = (DATA, DATA + 0x100, 0x0bad_f00d);
    r.esp = STACK;
    // Selectors (tc's segment register moves): Win32's cs, ds, fs and ss, es and gs by k. No
    // base in either run (runtime dos::seg_base_of: none without seg-bases' DOS table).
    (r.cs, r.ds, r.es, r.fs, r.gs, r.ss) = (
        0x1b,
        0x23,
        0x23 ^ (k as u16) << 3,
        0x3b,
        0x2b + k as u16,
        0x23,
    );
    // The flags (none, by default) as at a tc function's own entry (runtime tcir::enter).
    // rdtsc's state, the same for both runs: no clock read for 31 calls (runtime::rdtsc), the
    // low half 2 short of wrapping.
    runtime::set_tsc_state((1, 0x12_ffff_fffe + k as u64));
    let f = &mut ctx.cpu.fpu;
    let depth = k % 4;
    for d in 0..depth {
        f.push(DVALS[(k + 5 * d) % 16]);
    }
    f.control = 0x037f | (((k / 4 % 4) as u16) << 10);
    f.cc = [0x0000, 0x4100, 0x0100, 0x4500][k % 4];
    for (n, x) in ctx.cpu64.xmm.iter_mut().take(8).enumerate() {
        let lane = |l: usize| WVALS[(k + 3 * n + l) % 16] as u128;
        *x = lane(0) | lane(1) << 32 | lane(2) << 64 | lane(3) << 96;
    }
    let m = &mut ctx.cpu.mmx;
    for (n, x) in [
        &mut m.mm0, &mut m.mm1, &mut m.mm2, &mut m.mm3, &mut m.mm4, &mut m.mm5, &mut m.mm6,
        &mut m.mm7,
    ]
    .into_iter()
    .enumerate()
    {
        let lane = |l: usize| WVALS[(k + 5 * n + l + 2) % 16] as u64;
        *x = lane(0) | lane(1) << 32;
    }
    for w in 0..DATA_LEN / 4 {
        let v = WVALS[(k + w as usize * 7) % 16];
        ctx.memory.write::<u32>(DATA + w * 4, v);
    }
    // Doubles at DATA+0x80.. (8 of them).
    for d in 0..8u32 {
        let v = DVALS[(k + 3 * d as usize) % 16].to_bits();
        ctx.memory.write::<u64>(DATA + 0x80 + 8 * d, v);
    }
    for a in (STACK_LO..STACK).step_by(4) {
        ctx.memory.write::<u32>(a, 0x5a5a_5a5a);
    }
    ctx.memory.write::<u32>(STACK, DONE);
}

/// Where run `k` of case `name` starts, the compiled one and the interpreter's alike: all of
/// memory as `image` (the cases' code and tables), `init`, then `hooks`' inputs. `first`: the
/// state the first of the two started from, which the second's must equal, or their ends say
/// nothing.
fn start(
    ctx: &mut Context,
    (name, k): (&str, usize),
    image: &[u8],
    hooks: &Hooks,
    first: Option<&Out>,
) -> Out {
    ctx.memory.bytes.copy_from_slice(image);
    init(ctx, k);
    (hooks.prep)(k, ctx);
    let s = out(ctx, 0);
    if let Some(f) = first {
        let bad = diff(f, &s, !0);
        assert!(
            bad.is_empty(),
            "{name}, run {k}: the two runs start apart: {}",
            bad.join("; ")
        );
    }
    s
}

/// A run's end state: regs eax, ecx, edx, ebx, esi, edi, esp, ebp; sregs cs, ds, es, fs, gs, ss;
/// fpu (top, st[0..8] bits, control word, condition codes); mem the DATA window then
/// STACK_LO..STACK + 4.
#[derive(PartialEq, Debug)]
pub(crate) struct Out {
    pub(crate) ret: u32,
    pub(crate) regs: [u32; 8],
    pub(crate) sregs: [u16; 6],
    pub(crate) flags: u32,
    pub(crate) fpu: (usize, [u64; 8], u16, u16),
    pub(crate) xmm: [u128; 8],
    pub(crate) mmx: [u64; 8],
    pub(crate) mem: Vec<u8>,
    /// The widths (4 for singles, 8 for doubles, or both) of the results of the function's SSE
    /// arithmetic and conversions that llvm.rs lowers to LLVM's own operations (`plain_fp`):
    /// where this run holds a NaN of that width, the run or the hardware it is compared with
    /// may hold any other (`diff`, `Out::same`). 0 from `out`; `check_target` sets it on the
    /// compiled run.
    pub(crate) plain_fp: u8,
    /// Active floating-point store slots `(offset_in_mem, width)` recorded by the interpreter
    /// during this run (P36): only these memory slots may differ in NaN bit patterns.
    pub(crate) fp_stores: Vec<(usize, u8)>,
}

/// The widths of the NaN results `r`'s operations leave to LLVM (ir::Bin::FAdd: NaN bits
/// aren't kept, deusex-web issue 15), 4 for singles and 8 for doubles, or'd: single and double
/// add, subtract, multiply, divide and square root, scalar or packed, and the conversions
/// between the two widths. Not the operations where a NaN operand decides something else (min,
/// max, the compares, the conversions to integers): those must match bit for bit, so a region
/// with only those gives 0.
pub(crate) fn plain_fp(r: &ir::Region) -> u8 {
    use ir::Packed::{AddPs, DivPs, MulPs, SqrtPs, SubPs};
    use ir::{Bin, Op, Sd, SdOp, SdSrc};
    let width = |op: &Op| match op {
        Op::Bin(Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv, ..) | Op::F32Sqrt(_) => 4,
        Op::Packed { op, .. } if matches!(op, AddPs | SubPs | MulPs | DivPs | SqrtPs) => 4,
        Op::Sd(Sd::ToF32(_)) => 4,
        Op::Sd(Sd::Arith(op, _, src) | Sd::ArithHi(op, _, src))
            if !matches!(op, SdOp::Min | SdOp::Max | SdOp::Mov) || matches!(src, SdSrc::F32(_)) =>
        {
            8
        }
        _ => 0,
    };
    (r.blocks.iter().flat_map(|b| &b.ops)).fold(0, |w, op| w | width(op))
}

/// The first byte at which `got` and `want` differ. With `widths` (4, 8 or both), not inside a
/// single or a double of such a width (at any offset: stores aren't aligned) that is a NaN in
/// both: one NaN is as good as another there, and everything else, a NaN against a number
/// included, must be equal. The bytes carry no types, so with both widths the upper half of a
/// double that is an infinity or above 2^1016 reads as a single NaN, and passes against a
/// double NaN: only a function that has results of both widths is compared that loosely.
pub(crate) fn first_apart(got: &[u8], want: &[u8], widths: u8) -> Option<usize> {
    assert_eq!(got.len(), want.len());
    let nan = |b: &[u8]| match b.len() {
        4 => f32::from_le_bytes(b.try_into().unwrap()).is_nan(),
        _ => f64::from_le_bytes(b.try_into().unwrap()).is_nan(),
    };
    let mut o = 0;
    'bytes: while o < got.len() {
        if got[o] == want[o] {
            o += 1;
            continue;
        }
        for w in [4usize, 8].into_iter().filter(|w| widths as usize & w != 0) {
            for s in (o + 1).saturating_sub(w)..=o {
                if s + w <= got.len() && nan(&got[s..s + w]) && nan(&want[s..s + w]) {
                    o = s + w;
                    continue 'bytes;
                }
            }
        }
        return Some(o);
    }
    None
}

/// Like `first_apart`, but allows differing NaN bit patterns ONLY at the exact recorded
/// floating-point store slots `(offset_in_out_mem, width)` whose width is enabled in `widths`
/// (P36). Integers that merely look like NaN (e.g. `-2` vs `-3`) in non-FP slots must match
/// bit for bit.
fn first_apart_slots(
    got: &[u8],
    want: &[u8],
    base: usize,
    widths: u8,
    slots: &[(usize, u8)],
) -> Option<usize> {
    assert_eq!(got.len(), want.len());
    let nan = |b: &[u8]| match b.len() {
        4 => f32::from_le_bytes(b.try_into().unwrap()).is_nan(),
        _ => f64::from_le_bytes(b.try_into().unwrap()).is_nan(),
    };
    let mut o = 0;
    'bytes: while o < got.len() {
        if got[o] == want[o] {
            o += 1;
            continue;
        }
        if widths != 0 {
            let abs = base + o;
            for &(s, w) in slots {
                let w_usize = w as usize;
                if widths & w != 0
                    && s >= base
                    && abs >= s
                    && abs < s + w_usize
                    && s - base + w_usize <= got.len()
                {
                    let rel = s - base;
                    if nan(&got[rel..rel + w_usize]) && nan(&want[rel..rel + w_usize]) {
                        o = rel + w_usize;
                        continue 'bytes;
                    }
                }
            }
        }
        return Some(o);
    }
    None
}

impl Out {
    /// Whether this run's bytes `got` are the reference's `want`, any NaN for a NaN where the
    /// function's arithmetic is LLVM's (`plain_fp`).
    pub(crate) fn same(&self, got: &[u8], want: &[u8]) -> bool {
        first_apart(got, want, self.plain_fp).is_none()
    }
}

pub(crate) fn out(ctx: &Context, ret: u32) -> Out {
    let g = &ctx.cpu.regs;
    let f = &ctx.cpu.fpu;
    let mut mem = Vec::new();
    for a in (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK + 4) {
        mem.push(ctx.memory.read::<u8>(a));
    }
    let mut xmm = [0u128; 8];
    xmm.copy_from_slice(&ctx.cpu64.xmm[..8]);
    let m = &ctx.cpu.mmx;
    let mmx = [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7];
    Out {
        ret,
        regs: [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp],
        sregs: [g.cs, g.ds, g.es, g.fs, g.gs, g.ss],
        flags: ctx.cpu.flags.bits(),
        fpu: (f.st_top, f.st.map(f64::to_bits), f.control, f.cc),
        xmm,
        mmx,
        mem,
        plain_fp: 0,
        fp_stores: FP_STORES.with_borrow(|s| s.clone()),
    }
}

pub(crate) fn same_double(a: u64, b: u64) -> bool {
    a == b || (f64::from_bits(a).is_nan() && f64::from_bits(b).is_nan())
}

/// What differs between the compiled run (`c`) and the interpreter's (`i`); a NaN in both of a
/// width in `c.plain_fp` counts as the same (`Out::same`).
pub(crate) fn diff(c: &Out, i: &Out, flags_mask: u32) -> Vec<String> {
    compare(c, i, flags_mask, c.plain_fp, 0xffff, false)
}

/// Like `diff`, for callers using frame-promoted register forms (`plan.frames = Some(...)` /
/// `%fslot_`) or register forms (`Loaded::leftovers`), where dead writes below the returned ESP
/// are legitimately omitted (P38).
pub(crate) fn diff_frames(c: &Out, i: &Out, flags_mask: u32) -> Vec<String> {
    compare(c, i, flags_mask, c.plain_fp, 0xffff, true)
}

/// Mask of `fpu.cc` bits compared between compiled code and the interpreter: compiled trig
/// (`fsin`, `fcos`, `fsincos`, `fptan`) intentionally omits `C2` (`0x0400`) and compiled `fcomi*`
/// omits `C1` (`0x0200`) per D1/F11/F12, while the interpreter updates them per Intel SDM.
fn cc_mask(r: &ir::Region) -> u16 {
    let mut mask = 0xffffu16;
    for b in &r.blocks {
        for op in &b.ops {
            match op {
                ir::Op::X87(ir::X87::Un(ir::FUn::Sin | ir::FUn::Cos | ir::FUn::Tan)) => {
                    mask &= !0x0400
                }
                ir::Op::X87(ir::X87::Comi(_)) => mask &= !0x0200,
                _ => {}
            }
        }
    }
    mask
}

/// The widths (`first_apart`) of the NaNs a function that has results of `plain` widths, and x87
/// code or not, may leave in memory: an x87 store's type isn't known here, so both.
fn stored_fp(plain: u8, x87: bool) -> u8 {
    plain | if x87 { 4 | 8 } else { 0 }
}

/// `diff`, with the widths of the NaNs that count as the same in memory (`stored_fp`), the
/// x87 condition-code mask (`cc_mask`), and `skip_below_esp`: skip stack bytes strictly below
/// the interpreter's ESP only for the register forms that legitimately drop dead writes there:
/// frame promotion's slots (`Form::frames` / `%fslot_`, P38) and return addresses no callee
/// reads (`Loaded::leftovers`); portable forms compare every stack byte.
fn compare(
    c: &Out,
    i: &Out,
    flags_mask: u32,
    stored: u8,
    cc_mask: u16,
    skip_below_esp: bool,
) -> Vec<String> {
    let mut bad = Vec::new();
    if c.ret != i.ret {
        bad.push(format!("returned to {:#x}, interp {:#x}", c.ret, i.ret));
    }
    if c.regs != i.regs {
        bad.push(format!("regs {:x?} interp {:x?}", c.regs, i.regs));
    }
    if c.sregs != i.sregs {
        bad.push(format!("cs..ss {:x?} interp {:x?}", c.sregs, i.sregs));
    }
    if c.flags & flags_mask != i.flags & flags_mask {
        bad.push(format!("flags {:#x} interp {:#x}", c.flags, i.flags));
    }
    let (top, st, cw, cc) = c.fpu;
    if (top, cw, cc & cc_mask) != (i.fpu.0, i.fpu.2, i.fpu.3 & cc_mask)
        || st
            .iter()
            .zip(i.fpu.1)
            .skip(top)
            .any(|(&a, b)| !same_double(a, b))
    {
        bad.push(format!("x87 {:x?} interp {:x?}", c.fpu, i.fpu));
    }
    if (c.xmm.iter().zip(&i.xmm)).any(|(x, y)| !c.same(&x.to_le_bytes(), &y.to_le_bytes())) {
        bad.push(format!("xmm {:x?} interp {:x?}", c.xmm, i.xmm));
    }
    if c.mmx != i.mmx {
        bad.push(format!("mm {:x?} interp {:x?}", c.mmx, i.mmx));
    }
    let data_len = DATA_LEN as usize;
    if let Some(o) = first_apart_slots(
        &c.mem[..data_len],
        &i.mem[..data_len],
        0,
        stored,
        &i.fp_stores,
    ) {
        let a = DATA + o as u32;
        bad.push(format!(
            "byte {a:#x}: {:#x} interp {:#x}",
            c.mem[o], i.mem[o]
        ));
    } else {
        // Only register forms drop writes strictly below ESP (`skip_below_esp`); portable forms
        // compare every stack byte.
        let stack_top = i.regs[6];
        let skip = if skip_below_esp && (STACK_LO..=STACK + 4).contains(&stack_top) {
            stack_top.min(STACK).saturating_sub(STACK_LO) as usize
        } else {
            0
        };
        let from = data_len + skip;
        if let Some(o) =
            first_apart_slots(&c.mem[from..], &i.mem[from..], from, stored, &i.fp_stores)
        {
            let a = STACK_LO + (skip + o) as u32;
            bad.push(format!(
                "byte {a:#x}: {:#x} interp {:#x}",
                c.mem[from + o],
                i.mem[from + o]
            ));
        }
    }
    bad
}

/// The flags the IR models (CF PF ZF SF OF; front.rs has no AF): what a function leaves for its
/// caller is compared (fcomi, sahf).
const ARITH: u32 = 0x8c5;

/// Lower and compile every case into one module, then run each from `runs` starting states,
/// compiled against the interpreter. Panics on a case that doesn't lower whole or differs.
pub(crate) fn check(name: &str, cases: Vec<Fun>, runs: usize) {
    check_hooked(name, cases, runs, &Hooks::none());
}

/// A native oracle's hooks into `check` (the integer, SIMD and x87 per-op tests: the expected
/// values come from the real instruction on the host, never from the interpreter).
pub(crate) struct Hooks<'a> {
    /// After `init(k)`, before both runs alike: the run's inputs (deterministic in k).
    pub(crate) prep: &'a dyn Fn(usize, &mut Context),
    /// After both runs: (case, k, the compiled run's end, the interpreter's) -> what differs
    /// from the native result for the inputs `prep` set; non-empty fails the test.
    pub(crate) oracle: &'a dyn Fn(&str, usize, &Out, &Out) -> Vec<String>,
}

impl Hooks<'_> {
    pub(crate) fn none() -> Hooks<'static> {
        Hooks {
            prep: &|_, _| {},
            oracle: &|_, _, _, _| Vec::new(),
        }
    }
}

/// `check`, with `hooks`' inputs and native oracle.
pub(crate) fn check_hooked(name: &str, cases: Vec<Fun>, runs: usize, hooks: &Hooks) {
    check_ir(name, cases, runs, hooks, |_| {});
}

/// `check_hooked`, and whether the cases ran: false when the host has no llvm-tools or cc and
/// the harness skipped them, so a test that counts what its oracle saw can tell that apart
/// from runs that never reached it.
pub(crate) fn check_hooked_ran(name: &str, cases: Vec<Fun>, runs: usize, hooks: &Hooks) -> bool {
    let form = llvm::Addresses::Wrapping;
    check_addressed(name, cases, runs, hooks, false, form, |_| {})
}

/// `check_hooked` on both modules tc makes of a function: the portable one, which wasm and the
/// other targets get, and the one that uses x86-64's own instructions (llvm::module_tc_target).
pub(crate) fn check_both(name: &str, cases: &[Fun], runs: usize, hooks: &Hooks) {
    for native_sse in [false, true] {
        let name = format!("{name}{}", if native_sse { "_host" } else { "" });
        check_target(&name, cases, runs, hooks, native_sse, |_| {});
    }
}

/// Inspect the same LLVM module that runs against the oracle.
pub(crate) fn check_ir(
    name: &str,
    cases: Vec<Fun>,
    runs: usize,
    hooks: &Hooks,
    inspect: impl FnOnce(&str),
) {
    check_target(name, cases, runs, hooks, false, |ll| inspect(ll));
}

/// Also exercise the x86-64 module with the host-instruction oracle.
pub(crate) fn check_target(
    name: &str,
    cases: impl AsRef<[Fun]>,
    runs: usize,
    hooks: &Hooks,
    native_sse: bool,
    inspect: impl FnOnce(&mut String),
) {
    let form = llvm::Addresses::Wrapping;
    check_addressed(name, cases, runs, hooks, native_sse, form, inspect);
}

/// `check_target` in a guest address form, such as the one tc chooses for a Windows image (tc tcir.rs flat_addresses), and whether the module was loaded and every run made
/// (`check_hooked_ran`).
pub(crate) fn check_addressed(
    name: &str,
    cases: impl AsRef<[Fun]>,
    runs: usize,
    hooks: &Hooks,
    native_sse: bool,
    addresses: llvm::Addresses,
    inspect: impl FnOnce(&mut String),
) -> bool {
    let form = Form {
        native_sse,
        addresses,
        registers: registers(),
        reads_flags: None,
        predict: &[],
        frames: false,
    };
    check_form(name, cases.as_ref(), runs, hooks, form, inspect)
}

/// The cases as functions of one program, the registers of their calls in host registers: one
/// calls another by its address (number n is at `CODE + n * SPAN`: none has `Fun::callees`), and
/// those at `reads` read the flags they are entered with. The same is repeated as wasm
/// (tests_tcwasm.rs).
pub(crate) fn check_bodies(
    name: &str,
    cases: &[Fun],
    reads: &[u32],
    runs: usize,
    hooks: &Hooks,
) -> bool {
    assert!(cases.iter().all(|f| f.callees.is_empty()), "{name}");
    let form = Form {
        native_sse: true,
        addresses: llvm::Addresses::Wrapping,
        registers: true,
        reads_flags: Some(&reads.iter().copied().collect()),
        predict: &[],
        frames: false,
    };
    check_form(name, cases, runs, hooks, form, |_| {})
}

/// `check_bodies`, with frame alias/promotion facts (`facts_frame.rs` + `llvm_frame.rs`) and
/// `Addresses::Flat`, compiled for both x86-64 and wasm32.
pub(crate) fn check_frames(name: &str, cases: &[Fun], runs: usize, hooks: &Hooks) -> bool {
    assert!(cases.iter().all(|f| f.callees.is_empty()), "{name}");
    let form = Form {
        native_sse: true,
        addresses: llvm::Addresses::Flat,
        registers: true,
        reads_flags: None,
        predict: &[],
        frames: true,
    };
    check_form(name, cases, runs, hooks, form, |_| {})
}

/// `check_bodies`, a profile predicting the targets given for a function at every call through
/// a pointer in it. Any function may read the flags it is entered with.
pub(crate) fn check_predicted(
    name: &str,
    cases: &[Fun],
    predict: &[(u32, Vec<u32>)],
    runs: usize,
    hooks: &Hooks,
) -> bool {
    assert!(cases.iter().all(|f| f.callees.is_empty()), "{name}");
    let form = Form {
        native_sse: true,
        addresses: llvm::Addresses::Wrapping,
        registers: true,
        reads_flags: None,
        predict,
        frames: false,
    };
    check_form(name, cases, runs, hooks, form, |_| {})
}

/// How a check's cases are compiled.
#[derive(Clone, Copy)]
struct Form<'a> {
    /// With x86-64's own instructions (llvm::module_tc_target).
    native_sse: bool,
    addresses: llvm::Addresses,
    /// With the registers of calls in host registers (llvm_body.rs), as the functions of a
    /// Windows program are for x86-64 and wasm32; else through the CPU state.
    registers: bool,
    /// With `registers`: the cases that read the flags they are entered with; None: each may.
    reads_flags: Option<&'a BTreeSet<u32>>,
    /// With `registers`: a function, and the targets predicted at its calls through pointers.
    predict: &'a [(u32, Vec<u32>)],
    /// With `registers`: compute frame facts (`facts::analyze` + `Facts::frames`) for slot
    /// promotion and alias scopes.
    frames: bool,
}

fn check_form(
    name: &str,
    cases: &[Fun],
    runs: usize,
    hooks: &Hooks,
    form: Form,
    inspect: impl FnOnce(&mut String),
) -> bool {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let mut slot = 0u32;
    let mut entries = Vec::new();
    let mut depths = std::collections::HashMap::new();
    let mut regions = Vec::new();
    let mut callees = BTreeSet::new();
    // Each case's block starts: its dispatch entries in the runtime (tc's FUNCS), where an
    // exit to the interpreter (EXIT_NEXT) would come straight back into the function.
    let mut starts = Vec::new();
    // A flat DOS case's loop heads.
    let mut dues: Vec<BTreeSet<u32>> = Vec::new();
    // TCX_BARRIER_SWEEP=1, 2 or 3: every case as with Fun::barrier, the caller's text checks
    // only reported; 2 and 3: the safepoints' flips (`Watch`). TCX_BARRIER_SWEEP_DROP: the
    // sweep's control, every case lowered without its barriers (as BARRIERS_DROPPED).
    let flips: u8 = std::env::var("TCX_BARRIER_SWEEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| (1..=3).contains(v))
        .unwrap_or(0);
    let (sweep, sweep_all) = (flips > 0, flips > 1);
    let dropped =
        BARRIERS_DROPPED.get() || sweep && std::env::var_os("TCX_BARRIER_SWEEP_DROP").is_some();
    // Each case's loop heads with a barrier (Fun::barrier).
    let mut heads = Vec::new();
    // Pure-MMX functions with `emms`/`femms`: per Intel SDM Vol. 1 §9.6, MMX code enters with
    // an empty x87 stack; compiled `emms` is an intentional no-op (F3/F5) while the interpreter
    // resets `st_top = 8` (F6).
    let mut emms_only = Vec::new();
    for f in cases {
        let at = CODE + slot * SPAN;
        slot += 1;
        let mut cal_at = Vec::new();
        for c in &f.callees {
            let a = CODE + slot * SPAN;
            slot += 1;
            let b = assemble(c, a, &f.name);
            for (o, x) in b.iter().enumerate() {
                ctx.memory.write::<u8>(a + o as u32, *x);
            }
            cal_at.push(a);
        }
        assert!(CODE + slot * SPAN <= DATA, "too many cases");
        let (b, targets) = assemble_labels(&f.body, at, &f.name, f.table.as_ref().map(|t| &t.1));
        for (o, x) in b.iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *x);
        }
        let cut: Vec<u32> = f.cut.iter().map(|o| at + o).collect();
        let mut blocks = blocks_of(&b, at, &[&targets[..], &cut[..]].concat());
        assert!(
            cut.iter().all(|c| blocks.iter().any(|(p, _)| p == c)),
            "{}: a cut isn't at an instruction",
            f.name
        );
        blocks.retain(|(p, _)| !cut.contains(p));
        for &o in &f.overlap {
            let mut late = blocks_of(&b[o as usize..], at + o, &[]);
            late.truncate(1);
            let end = late[0].1.last().unwrap().next_ip32();
            assert!(
                blocks.iter().all(|(p, _)| *p != at + o) && blocks.iter().any(|(p, _)| *p == end),
                "{}: a block from byte {o} isn't an overlapping one",
                f.name
            );
            blocks.extend(late);
        }
        starts.push(blocks.iter().map(|(p, _)| *p).collect::<BTreeSet<u32>>());
        let mut jumps = std::collections::HashMap::new();
        if let Some((t, _)) = &f.table {
            for (o, x) in targets.iter().enumerate() {
                ctx.memory.write::<u32>(t + 4 * o as u32, *x);
            }
            for i in blocks.iter().flat_map(|(_, v)| v) {
                if i.mnemonic() == iced_x86::Mnemonic::Jmp
                    && i.op0_kind() == OpKind::Memory
                    && i.memory_displacement32() == *t
                {
                    jumps.insert(i.ip32(), targets.clone());
                }
            }
            assert!(!jumps.is_empty(), "{}: no jmp reads the table", f.name);
        }
        let mut spins = std::collections::HashMap::new();
        if let Some((every, _)) = f.spin {
            for i in blocks.iter().flat_map(|(_, v)| v) {
                let fc = i.flow_control();
                if matches!(
                    fc,
                    iced_x86::FlowControl::ConditionalBranch
                        | iced_x86::FlowControl::UnconditionalBranch
                ) && i.op0_kind() == OpKind::NearBranch32
                    && i.near_branch32() <= i.ip32()
                {
                    spins.insert(i.near_branch32(), every);
                }
            }
            assert!(!spins.is_empty(), "{}: no loop head", f.name);
        }
        // The loop heads, as for `spin`: Fun::barrier's barriers, or every case's in a sweep.
        let mut barriers = std::collections::HashSet::new();
        if f.barrier || sweep {
            for i in blocks.iter().flat_map(|(_, v)| v) {
                let fc = i.flow_control();
                if matches!(
                    fc,
                    iced_x86::FlowControl::ConditionalBranch
                        | iced_x86::FlowControl::UnconditionalBranch
                ) && i.op0_kind() == OpKind::NearBranch32
                    && i.near_branch32() <= i.ip32()
                {
                    barriers.insert(i.near_branch32());
                }
            }
            assert!(sweep || !barriers.is_empty(), "{}: no loop head", f.name);
        }
        heads.push(barriers.iter().copied().collect::<BTreeSet<u32>>());
        let mut patched = std::collections::HashMap::new();
        if f.writable {
            for i in blocks.iter().flat_map(|(_, v)| v) {
                let o = (i.ip32() - at) as usize;
                let mut d = Decoder::with_ip(32, &b[o..], i.ip32() as u64, DecoderOptions::NONE);
                let x = d.decode();
                patched.insert(i.ip32(), front::Patched::of(&d.get_constant_offsets(&x)));
            }
        }
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let due: BTreeSet<u32> = blocks
            .iter()
            .flat_map(|(_, v)| v)
            .filter(|i| {
                f.dos.is_some()
                    && matches!(
                        i.flow_control(),
                        FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch
                    )
                    && i.op0_kind() == OpKind::NearBranch32
                    && i.near_branch32() <= i.ip32()
            })
            .map(|i| i.near_branch32())
            .collect();
        dues.push(due.clone());
        let formed = if let Some(d) = f.dos {
            let ds_moves = refs.iter().flat_map(|(_, v)| *v).any(front::loads_ds);
            front::tcfn::form_dos(at, &refs, ds_moves).map(|f| {
                f.with_due(due.into_iter().collect())
                    .with_vga_planar(d.vga_planar)
            })
        } else {
            front::tcfn::form(at, &refs)
        };
        let formed = formed
            .unwrap_or_else(|e| panic!("{}: not formed: {e:?}", f.name))
            .with_jumps(jumps.clone())
            .with_spins(spins)
            .with_barriers(if dropped {
                Default::default()
            } else {
                barriers
            })
            // The interpreter's cpuid here: cpuid_sse2 (the runtime's x64 feature).
            .with_cpuid(true)
            .with_atomics(f.atomics)
            .with_patched(patched)
            .with_checks(f.site.iter().flat_map(|(c, _)| c.iter().cloned()).collect())
            .with_versions(f.versions.iter().cloned().collect())
            .with_count(f.count.is_some());
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{}: falls back", f.name);
        ir::verify(&r).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        llvm::tc_check(&r).unwrap_or_else(|e| panic!("{}: tc_check: {e}", f.name));
        // tc resolves self calls through the function's own C entry.
        if r.blocks.iter().any(|b| {
            matches!(b.ops.last(), Some(ir::Op::Call(c))
                if matches!(b.ops[c.exit.pc as usize], ir::Op::Const(t) if t == at))
        }) {
            callees.insert(at);
        }
        callees.extend(cal_at);
        if llvm::vec_mask(&r) & llvm::TC_X87 != 0
            && let Some(d) = tc::x87_test_plan(at, &blocks, &jumps, r.blocks.iter().map(|b| b.pc))
        {
            depths.insert(at, d);
        }
        let has_emms = blocks.iter().any(|(_, is)| {
            is.iter().any(|i| {
                matches!(
                    i.mnemonic(),
                    iced_x86::Mnemonic::Emms | iced_x86::Mnemonic::Femms
                )
            })
        });
        let uses_mmx = llvm::vec_mask(&r) & 0xff00 != 0;
        emms_only.push(
            (has_emms || (uses_mmx && !f.callees.is_empty()))
                && llvm::vec_mask(&r) & llvm::TC_X87 == 0,
        );
        entries.push(at);
        regions.push(r);
    }
    let Form {
        native_sse,
        addresses,
        registers,
        reads_flags,
        predict,
        frames,
    } = form;
    // A call or jump from one case to another goes to its body.
    if registers {
        callees.extend(&entries);
    }
    let known = callees.clone();
    let resolve = move |t: u32| known.contains(&t).then(|| format!("tcc_{t:x}"));
    let refs: Vec<&ir::Region> = regions.iter().collect();
    let plain: Vec<u8> = refs.iter().map(|r| plain_fp(r)).collect();
    let vga_planar = cases.iter().any(|f| f.dos.is_some_and(|d| d.vga_planar));
    let module = |sse| {
        llvm::module_tc_dos_planar(&refs, &resolve, sse, Some(&depths), addresses, vga_planar)
    };
    // The call sites, by the address of the call.
    let mut predicted = std::collections::HashMap::new();
    for (at, targets) in predict {
        let r = regions.iter().find(|r| r.pc == *at).unwrap();
        for op in r.blocks.iter().filter_map(|b| b.ops.last()) {
            if let ir::Op::Call(c) = op {
                predicted.insert(c.exit.at, targets.clone());
            }
        }
        assert!(!predicted.is_empty(), "{name}: no call in {at:#x}");
    }
    let frame_map = frames.then(|| {
        let opt = crate::facts::Options {
            pops: true,
            ..crate::tests_facts::STRICT
        };
        let facts = crate::facts::analyze(&refs, opt, &|_| None);
        facts.frames(
            opt,
            &crate::facts::frame::Around {
                open: &|_| false,
                unseen: &|_| false,
                skip: &|_| false,
            },
        )
    });
    let bodies = |row| {
        llvm::module_tc_registers_frames(
            &refs,
            &resolve,
            row,
            Some(&depths),
            reads_flags,
            Some(&predicted),
            frame_map.as_ref(),
            addresses,
        )
    };
    let host_row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&crate::calls::X86_64);
    let mut ll = if registers {
        bodies(host_row)
    } else {
        module(native_sse)
    };
    // What wasm32 compiles for these functions, and without `registers` aarch64 too.
    let generic = if registers {
        let ll = bodies(&crate::calls::WASM32);
        for t in predict.iter().flat_map(|(_, targets)| targets) {
            let direct = format!("@tr_{t:x}(");
            let mut calls = ll.lines().filter(|l| l.contains(&direct));
            assert!(calls.any(|l| l.contains(" call ")), "{name}: {t:#x}");
        }
        Some(ll)
    } else {
        native_sse.then(|| module(false))
    };
    if let Some(generic) = generic {
        crate::tests_tcgeneric::check_generic(name, &generic);
        crate::tests_tcwasm::instead(generic);
    }
    // Every test of the scheduler's mode sends parallel guests to the copy that keeps each access.
    let forks = crate::tests_tcexec_parallel::sites(&ll);
    if sweep {
        let mut kinds: Vec<&str> = forks.iter().map(|s| s.kind).collect();
        kinds.sort_unstable();
        let (heads, barriers) = (
            heads.iter().map(BTreeSet::len).sum::<usize>(),
            ll.matches("fence syncscope").count(),
        );
        // Whether the module still is what the test expects of it without barriers. (A module
        // the test puts in its place has no barriers: not taken.)
        let mut checked = ll.clone();
        let same = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inspect(&mut checked)));
        eprintln!(
            "BARRIER_SWEEP {name}: heads {heads} barriers {barriers} forks {kinds:?} text {}",
            if same.is_ok() { "same" } else { "CHANGED" }
        );
    } else if !registers {
        inspect(&mut ll);
    }
    if cases.iter().any(|f| f.dos.is_some()) {
        // The runtime's own variables, which its int and interrupt services change.
        for (var, at) in [
            (
                "@tcir_max_depth",
                &raw const runtime::interrupt::MAX_DEPTH as usize,
            ),
            (
                "@tcir_seg_bases",
                &raw const runtime::dos::SEG_BASES as usize,
            ),
            (
                "@tcir_vga_planar_active",
                &raw const runtime::vga_planar::ACTIVE as usize,
            ),
        ] {
            ll = ll.replace(
                &format!("ptr {var}"),
                &format!("ptr inttoptr (i64 {at} to ptr)"),
            );
        }
    }
    crate::tests_tcgeneric::expect_native(native_sse || registers);
    let Some(m) = load(&ll, &stubs(&callees), name, &entries) else {
        return false;
    };
    if registers {
        for ((name, ..), p) in EXTERNS.iter().zip(&m.ptrs) {
            match *name {
                "tcir_jump" => unsafe { **p = jump_out as *const () as usize },
                "tcir_leave" => unsafe { **p = leave as *const () as usize },
                _ => {}
            }
        }
    }
    let image = ctx.memory.bytes.to_vec();
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let watched = cases.iter().zip(&starts).zip(regions.iter().zip(&m.fns));
    let extra = heads.iter().zip(&plain).zip(dues.iter().zip(&emms_only));
    for (((f, starts), (r, t)), ((heads, &plain_fp), (due, &is_emms_only))) in watched.zip(extra) {
        let at = r.pc;
        let e = *starts
            .iter()
            .nth(f.enter)
            .unwrap_or_else(|| panic!("{}: no block {}", f.name, f.enter));
        // Block 0, and only block 0, is the function's start.
        assert_eq!(
            f.enter == 0,
            e == at,
            "{}: block {} at {e:#x}, the start {at:#x}",
            f.name,
            f.enter
        );
        // Match the guest ABI at a planned function start. Hooks can seed alternate entries.
        let planned = depths.contains_key(&at)
            && ll
                .split_once(&format!("@{}_{at:x}(", if registers { "tr" } else { "t" }))
                .and_then(|(_, body)| body.split_once("\n}"))
                .is_some_and(|(body, _)| body.contains("%f0 = alloca double"));
        let hooks = &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.control &= !0xc00;
                (hooks.prep)(k, ctx);
                if e == at && (planned || is_emms_only) {
                    ctx.cpu.fpu.st_top = 8;
                }
            },
            oracle: hooks.oracle,
        };
        let mut left = 0;
        for k in 0..runs {
            // EXIT_GAP: the interpreter's state at the trap is the one to match.
            let mut gap = None;
            let first = start(&mut ctx, (&f.name, k), &image, hooks, None);
            let watch = |ctx: &mut Context| {
                (!heads.is_empty()).then(|| Watch {
                    kept: ctx.cpu.regs.esp,
                    ctx,
                    heads: heads.clone(),
                    seen: Vec::new(),
                    flips,
                })
            };
            if sweep_all && !heads.is_empty() {
                // With every byte changing under it the x86 code may never return: then the
                // compiled code isn't run either.
                WATCH.set(watch(&mut ctx));
                let ends = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    interp(&mut ctx, e, 100_000).is_ok()
                }));
                WATCH.set(None);
                if !matches!(ends, Ok(true)) {
                    eprintln!("BARRIER_SWEEP_SKIP {name}: {}, run {k}", f.name);
                    continue;
                }
                start(&mut ctx, (&f.name, k), &image, hooks, Some(&first));
            }
            // Exercise both sides of any turn-taking guards.
            unsafe { *m.parallel = (k & 1) as u8 };
            unsafe { *m.spins = 0 };
            runtime::take_failure();
            unsafe { *m.count = [0; 4] };
            // Fun::barrier: every barrier calls the safepoint, which notes the guest's memory.
            unsafe { *m.requests = !heads.is_empty() as u32 };
            WATCH.set(watch(&mut ctx));
            // (Stack bytes below ESP count, or not, as in `compare` after the run below.)
            let skip = frames || m.leftovers;
            let mut wasm =
                crate::tests_tcwasm::begin(&ctx, &m, f, k, (at, e), &first, &heads, skip);
            STEPS.set(0);
            LEFT.set(None);
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                t(stp, mem, e)
            }));
            let x = match run {
                Ok(x) => x,
                Err(p) => {
                    WATCH.set(None);
                    // A trap (EXIT_TRAP, tcir_trap): the interpreter's step there, run from
                    // the same start, must report and panic alike, in the same state.
                    let got = (panic_text(&*p), runtime::take_failure());
                    let at = got.1.map_or(0, |(_, a)| a);
                    let c = Out {
                        plain_fp,
                        ..out(&ctx, at)
                    };
                    start(&mut ctx, (&f.name, k), &image, hooks, Some(&first));
                    let want = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        interp(&mut ctx, e, 100_000)
                    }));
                    let want = match want {
                        Err(p) => (panic_text(&*p), runtime::take_failure()),
                        Ok(r) => panic!(
                            "{}, run {k}: the compiled code panicked ({got:?}), the interpreter \
                             didn't ({r:?})",
                            f.name
                        ),
                    };
                    assert_eq!(got, want, "{}, run {k}: trap vs the interpreter", f.name);
                    let i = out(&ctx, at);
                    let bad = compare(&c, &i, ARITH, c.plain_fp, 0xffff, frames);
                    assert!(
                        bad.is_empty(),
                        "{}, run {k}: at the trap: {}",
                        f.name,
                        bad.join("; ")
                    );
                    wasm.trap(&got, &c, &i, ARITH);
                    left += 1;
                    continue;
                }
            };
            if let Some((_, n)) = f.spin {
                let got = unsafe { *m.spins };
                assert_eq!(got, n, "{}, run {k}: tcir_spin calls", f.name);
            }
            let (kind, pc) = match (LEFT.get(), runtime::exit_kind::unpack(x)) {
                (Some(left), _) => left,
                // A jump out of the function, which `t_X` hands on this way.
                (None, (ir::EXIT_UNWIND, pc)) if registers => (ir::EXIT_JUMP, pc),
                (None, left) => left,
            };
            let exit = runtime::exit_kind::pack(kind, pc);
            let pc = match kind {
                ir::EXIT_RET => pc,
                ir::EXIT_NEXT | ir::EXIT_JUMP if f.leaves => {
                    assert!(
                        kind != ir::EXIT_NEXT || !starts.contains(&pc),
                        "{}, run {k}: leaves at {pc:#x}, a block start (dispatch would re-enter)",
                        f.name
                    );
                    left += 1;
                    interp(&mut ctx, pc, 100_000)
                        .unwrap_or_else(|er| panic!("{}, run {k}: after the exit: {er}", f.name))
                }
                ir::EXIT_GAP if f.leaves => {
                    let bytes = ctx.memory.read::<[u8; 15]>(pc);
                    let i = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
                    // Never a divide error: those are delivered in place (Op::DivError).
                    assert!(
                        starts.contains(&pc) && front::tcfn::is_trap(&i),
                        "{}, run {k}: EXIT_GAP at {pc:#x} ({:?}), not a trap starting a block",
                        f.name,
                        i.mnemonic()
                    );
                    left += 1;
                    gap = Some(pc);
                    pc
                }
                ir::EXIT_GUARD
                    if (f.site.iter()).any(|(c, _)| c.iter().any(|(at, _)| *at == pc)) =>
                {
                    left += 1;
                    gap = Some(pc);
                    pc
                }
                _ => panic!("{}, run {k}: exit kind {kind} at {pc:#x}", f.name),
            };
            let c = Out {
                plain_fp,
                ..out(&ctx, pc)
            };
            if f.dos.is_some_and(|d| !d.interp) {
                let bad = (hooks.oracle)(&f.name, k, &c, &c);
                assert!(bad.is_empty(), "{}, run {k}: {}", f.name, bad.join("; "));
                continue;
            }
            // The callees ran in the interpreter (`callee`): the runtime counts those as steps.
            let (counted, called) = (unsafe { *m.count }, STEPS.get());
            let safepoints =
                WATCH.with_borrow_mut(|w| w.as_mut().map(|w| std::mem::take(&mut w.seen)));
            start(&mut ctx, (&f.name, k), &image, hooks, Some(&first));
            STEPS.set(0);
            let ret = interp_served(&mut ctx, e, 100_000, gap, due, None)
                .unwrap_or_else(|er| panic!("{}: {er}", f.name));
            if let Some(got) = safepoints {
                let want = WATCH.take().map_or(Vec::new(), |w| w.seen);
                wasm.safepoints(&want);
                if let Some(apart) = watch_apart(&got, &want) {
                    // A sweep lists every case (its serial and its parallel run).
                    assert!(sweep, "{}, run {k}: loop barriers: {apart}", f.name);
                    if k < 2 {
                        eprintln!("BARRIER_SWEEP_FAIL {name}: {}, run {k}: {apart}", f.name);
                    }
                }
            }
            if let Some(h) = f.count
                && matches!(kind, ir::EXIT_RET | ir::EXIT_GUARD)
            {
                let [inline, helper, ..] = counted;
                assert_eq!(
                    (inline + helper + called, helper),
                    (STEPS.get(), h),
                    "{}, run {k}: counted (all, helper) vs the interpreter's steps (inline \
                     {inline}, callees {called})",
                    f.name
                );
            }
            let mut i = out(&ctx, ret);
            if sweep && dropped {
                // The control reaches no safepoint, so the count of them isn't in its memory.
                let at = (POKED - DATA) as usize;
                i.mem[at..at + 4].copy_from_slice(&c.mem[at..at + 4]);
            }
            let stored = stored_fp(plain_fp, llvm::vec_mask(r) & llvm::TC_X87 != 0);
            let fpu_cc_mask = cc_mask(r);
            let bad = compare(&c, &i, ARITH, stored, fpu_cc_mask, frames || m.leftovers);
            assert!(bad.is_empty(), "{}, run {k}: {}", f.name, bad.join("; "));
            // The by-hand expectations know nothing of a sweep's safepoint writes.
            let bad = if sweep {
                Vec::new()
            } else {
                (hooks.oracle)(&f.name, k, &c, &i)
            };
            assert!(
                bad.is_empty(),
                "{}, run {k}: native: {}",
                f.name,
                bad.join("; ")
            );
            wasm.end(
                exit,
                called,
                (&c, &i),
                ARITH,
                fpu_cc_mask,
                (stored, STEPS.get()),
            );
        }
        assert!(!f.leaves || left > 0, "{}: no run left mid-way", f.name);
        if let Some((_, n)) = &f.site {
            assert_eq!(left, *n, "{}: runs that left at a guard", f.name);
        }
    }
    true
}

/// A panic's message (a `String` or `&str` payload).
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub(crate) fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static) -> Asm {
    case("", f).1
}

/// cpuid: Rust mode's table row for eax's leaf (runtime::cpuid_leaves), any other leaf's
/// zeros; ecx in is ignored, the flags stay.
#[test]
fn tc_cpuid() {
    let leaf = |name: &str, l: u32| {
        fun(
            name,
            b(move |a| {
                a.cmp(esi, edi)?;
                a.mov(eax, l)?;
                a.cpuid()?;
                a.setb(byte_ptr(edi + 16))?;
                a.ret()
            }),
            Vec::new(),
        )
    };
    let v = vec![
        leaf("leaf 0", 0),
        leaf("leaf 1", 1),
        leaf("leaf 2", 2),
        leaf("leaf 0x80000000", 0x8000_0000),
        fun(
            "leaf from data, twice",
            b(|a| {
                a.mov(eax, dword_ptr(esi))?;
                a.and(eax, 1)?;
                a.cpuid()?;
                a.mov(dword_ptr(edi), edx)?;
                a.mov(eax, dword_ptr(esi + 4))?;
                a.cpuid()?;
                a.ret()
            }),
            Vec::new(),
        ),
    ];
    check("tc_cpuid", v, 8);
}

/// Spin checks at loop heads (tc's func::spin_heads, Rust mode's `spin_wait`): every time
/// round, or every 4096th by a count that starts at 0 on entry and the function's loops share.
#[test]
fn tc_spin() {
    let mk = |name: &str, every: bool, n: u32, body: Asm| Fun {
        spin: Some((every, n)),
        ..fun(name, body, Vec::new())
    };
    let v = vec![
        mk(
            "pause loop, every time",
            true,
            300,
            b(|a| {
                let mut l = a.create_label();
                a.mov(ecx, 300)?;
                a.set_label(&mut l)?;
                a.pause()?;
                a.add(dword_ptr(edi), ecx)?;
                a.dec(ecx)?;
                a.jnz(l)?;
                a.ret()
            }),
        ),
        mk(
            "10000 round, every 4096th",
            false,
            2,
            b(|a| {
                let mut l = a.create_label();
                a.mov(ecx, 10000)?;
                a.set_label(&mut l)?;
                a.add(dword_ptr(edi), ecx)?;
                a.dec(ecx)?;
                a.jnz(l)?;
                a.ret()
            }),
        ),
        // Two loops: 3000 + 5192 = 8192 rounds share the count, so the second calls twice.
        mk(
            "two loops share the count",
            false,
            2,
            b(|a| {
                let mut l1 = a.create_label();
                let mut l2 = a.create_label();
                a.mov(ecx, 3000)?;
                a.set_label(&mut l1)?;
                a.add(dword_ptr(edi), ecx)?;
                a.dec(ecx)?;
                a.jnz(l1)?;
                a.mov(ecx, 5192)?;
                a.set_label(&mut l2)?;
                a.xor(dword_ptr(edi + 4), ecx)?;
                a.dec(ecx)?;
                a.jnz(l2)?;
                a.ret()
            }),
        ),
        mk(
            "odd register loop, then a memory loop crossing a handoff",
            false,
            2,
            b(|a| {
                let mut first = a.create_label();
                let mut second = a.create_label();
                a.mov(ecx, 8191)?;
                a.set_label(&mut first)?;
                a.xor(edx, edx)?;
                a.cmp(eax, 1)?;
                a.setne(dl)?;
                a.mov(eax, edx)?;
                a.dec(ecx)?;
                a.jnz(first)?;
                a.mov(ecx, 2)?;
                a.set_label(&mut second)?;
                a.add(dword_ptr(edi), eax)?;
                a.dec(ecx)?;
                a.jnz(second)?;
                a.ret()
            }),
        ),
        mk(
            "4095 rounds, none",
            false,
            0,
            b(|a| {
                let mut l = a.create_label();
                a.mov(ecx, 4095)?;
                a.set_label(&mut l)?;
                a.add(dword_ptr(edi), ecx)?;
                a.dec(ecx)?;
                a.jnz(l)?;
                a.ret()
            }),
        ),
    ];
    check_ir("tc_spin", v, 4, &Hooks::none(), |ll| {
        // Only the register loop can expose a recurrence to pair.
        assert_eq!(ll.matches("!llvm.loop !6").count(), 1);
    });
}

/// The integer-operand x87 forms (fiadd .. fidivr, ficom, ficomp; m16int and m32int) on the
/// starting stack and on loaded doubles (NaNs, infinities, zeros among them).
fn x87_int_cases() -> Vec<(String, Asm)> {
    vec![
        case("fiadd fisub fimul m32, m16", |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fiadd(dword_ptr(esi))?;
            a.fisub(word_ptr(esi + 6))?;
            a.fimul(dword_ptr(esi + 8))?;
            a.fimul(word_ptr(esi + 12))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("fisubr fidiv fidivr", |a| {
            a.fld(qword_ptr(esi + 0x88))?;
            a.fisubr(dword_ptr(esi + 4))?;
            a.fidiv(word_ptr(esi + 2))?;
            a.fidivr(dword_ptr(esi + 16))?;
            a.fidivr(word_ptr(esi + 20))?;
            a.fisubr(word_ptr(esi + 22))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("frndint (every RC by run); fnclex, fnop", |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.frndint()?;
            a.fnclex()?;
            a.fld(qword_ptr(esi + 0x98))?;
            a.fmul(qword_ptr(esi + 0x88))?;
            a.frndint()?;
            a.fnop()?;
            a.fstp(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        case("ficom ficomp; fnstsw", |a| {
            a.fld(qword_ptr(esi + 0x90))?;
            a.fild(dword_ptr(esi + 24))?;
            a.ficom(dword_ptr(esi + 24))?;
            a.fnstsw(ax)?;
            a.mov(ebx, eax)?;
            a.ficomp(word_ptr(esi + 28))?;
            a.fnstsw(ax)?;
            a.ficomp(dword_ptr(esi + 32))?;
            a.fnstsw(word_ptr(edi + 8))?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_x87_int() {
    let v = x87_int_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_x87_int", v, 32);
}

/// fstp m80 (tc and the JIT) on loaded doubles, a denormal, a zero, the starting stack.
fn f80_store_cases() -> Vec<(String, Asm)> {
    vec![case("fstp m80: doubles, a denormal, signed zeros", |a| {
        a.fld(qword_ptr(esi + 0x80))?;
        a.fstp(tword_ptr(edi))?;
        a.fld(qword_ptr(esi + 0x88))?;
        a.fmul(qword_ptr(esi + 0x90))?;
        a.fstp(tword_ptr(edi + 0x10))?;
        // The denormals 2^-1074 * (k + 1), and 2^-1074 * 0x8_0000_0000 (a top bit in the
        // high half).
        a.lea(eax, dword_ptr(ebx + 1))?;
        a.mov(dword_ptr(edi + 0x40), eax)?;
        a.mov(dword_ptr(edi + 0x44), 0)?;
        a.fld(qword_ptr(edi + 0x40))?;
        a.fstp(tword_ptr(edi + 0x20))?;
        a.mov(dword_ptr(edi + 0x40), 0)?;
        a.mov(dword_ptr(edi + 0x44), 8)?;
        a.fld(qword_ptr(edi + 0x40))?;
        a.fstp(tword_ptr(edi + 0x30))?;
        a.fldz()?;
        a.fchs()?;
        a.fstp(tword_ptr(edi + 0x50))?;
        a.fstp(tword_ptr(edi + 0x60))?;
        a.ret()
    })]
}

#[test]
fn tc_f80_store() {
    let v = f80_store_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_f80_store", v, 32);
}

#[test]
fn jit_f80_store() {
    crate::tests_exec::check(f80_store_cases(), true);
}

/// fld m80 (tc only): raw 80-bit patterns from the data (any exponent, sign, integer bit),
/// and fstp m80's own output read back.
#[test]
fn tc_f80_load() {
    let v = vec![fun(
        "fld m80 raw and round trip",
        b(|a| {
            a.fld(tword_ptr(esi))?;
            a.fstp(qword_ptr(edi))?;
            a.fld(tword_ptr(esi + 0x16))?;
            a.fstp(qword_ptr(edi + 8))?;
            // A small exponent (a denormal or zero double), then a large one (inf).
            a.mov(ax, word_ptr(esi + 0x28))?;
            a.and(ax, 0x803f)?;
            a.or(ax, 0x3bc0)?;
            a.mov(word_ptr(edi + 0x48), ax)?;
            a.mov(eax, dword_ptr(esi + 0x2c))?;
            a.mov(dword_ptr(edi + 0x40), eax)?;
            a.mov(eax, dword_ptr(esi + 0x30))?;
            a.mov(dword_ptr(edi + 0x44), eax)?;
            a.fld(tword_ptr(edi + 0x40))?;
            a.fstp(qword_ptr(edi + 0x10))?;
            a.or(word_ptr(edi + 0x48), 0x4400)?;
            a.fld(tword_ptr(edi + 0x40))?;
            a.fstp(qword_ptr(edi + 0x18))?;
            a.fld(qword_ptr(esi + 0x98))?;
            a.fstp(tword_ptr(edi + 0x20))?;
            a.fld(tword_ptr(edi + 0x20))?;
            a.fstp(qword_ptr(edi + 0x30))?;
            a.ret()
        }),
        Vec::new(),
    )];
    check("tc_f80_load", v, 32);
}

#[test]
fn tc_f80_normal_powers() {
    {
        let (name, body) =
            crate::tests_exec::case("f80 exponent boundaries and special values", |a| {
                a.fld(tword_ptr(esi))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            });
        let exps = [
            0, 14401, 14402, 14403, 15371, 15372, 15423, 15424, 15425, 16383, 16446, 17468, 17469,
            17470, 18491, 18492, 18493, 32766, 32767,
        ];
        let mantissas = [0, 1, 1u64 << 63, (1 << 63) + 1025, u64::MAX];
        check_ir(
            "tc_f80_normal_powers",
            vec![fun(&name, body, vec![])],
            2 * exps.len() * mantissas.len(),
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.fpu.st_top = 8;
                    let exp = exps[k % exps.len()];
                    let sign = if k / exps.len() < mantissas.len() {
                        0
                    } else {
                        0x8000
                    };
                    ctx.memory
                        .write::<u64>(DATA, mantissas[k / exps.len() % mantissas.len()]);
                    ctx.memory.write::<u16>(DATA + 8, exp | sign);
                },
                ..Hooks::none()
            },
            |ll| assert!(!ll.contains("call double @llvm.powi")),
        );
    }
}

/// fsin, fcos (tc only): the host's libm on loaded doubles and the starting stack.
#[test]
fn tc_x87_trig() {
    let v = vec![
        fun(
            "fsin fcos",
            b(|a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fsin()?;
                a.fld(qword_ptr(esi + 0x90))?;
                a.fcos()?;
                a.fadd_2(st0, st1)?;
                a.fsin()?;
                a.fstp(qword_ptr(edi))?;
                a.fstp(qword_ptr(edi + 8))?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "fptan fsincos fpatan",
            b(|a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fptan()?;
                a.fstp(qword_ptr(edi))?;
                a.fsincos()?;
                a.fstp(qword_ptr(edi + 8))?;
                a.fstp(qword_ptr(edi + 0x10))?;
                a.fld(qword_ptr(esi + 0x88))?;
                a.fld(qword_ptr(esi + 0x90))?;
                a.fpatan()?;
                a.fld(qword_ptr(esi + 0x98))?;
                a.fsincos()?;
                a.fpatan()?;
                a.fpatan()?;
                a.fstp(qword_ptr(edi + 0x18))?;
                a.ret()
            }),
            Vec::new(),
        ),
    ];
    // Finite inputs with |x| >= 2^63 (DVALS[13] = 1e300) deliberately differ between engines:
    // the interpreter leaves st(0) unchanged and sets C2 (Intel SDM Vol. 2A FSIN/FCOS/FPTAN),
    // while compiled code runs libm directly without a range guard (D1). Keep differential runs
    // within |x| < 2^63 (substituting 1e15 for 1e300) and check 1e300's dual contract below.
    check_hooked(
        "tc_x87_trig",
        v,
        32,
        &Hooks {
            prep: &|_k, ctx| {
                for d in 0..8u32 {
                    let a = DATA + 0x80 + 8 * d;
                    let x = f64::from_bits(ctx.memory.read::<u64>(a));
                    if x.is_finite() && x.abs() >= 9223372036854775808.0 {
                        ctx.memory.write::<u64>(a, 1e15_f64.to_bits());
                    }
                }
            },
            ..Hooks::none()
        },
    );

    // Explicitly verify out-of-range |x| >= 2^63 (`1e300`) under both engines.
    let body = b(|a| {
        a.fld(qword_ptr(esi + 0x80))?;
        a.fsin()?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let bytes = assemble(&body, CODE, "tc_x87_trig_range");
    let blocks = blocks_of(&bytes, CODE, &[]);
    let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let formed = front::tcfn::form(CODE, &refs).unwrap();
    let (region, st) = front::tcfn::lower(&formed);
    assert_eq!(st.fallbacks, 0);
    let ll = llvm::module_tc(&[&region], &|_| None);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_trig_range", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[CODE as usize..CODE as usize + bytes.len()].copy_from_slice(&bytes);
    init(&mut ctx, 0);
    ctx.memory.write::<u64>(DATA + 0x80, 1e300_f64.to_bits());
    runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
    assert_eq!(
        ctx.memory.read::<u64>(DATA + 0x100),
        1e300_f64.sin().to_bits(),
        "compiled fsin runs without 2^63 guard (D1)"
    );
    init(&mut ctx, 0);
    ctx.memory.write::<u64>(DATA + 0x80, 1e300_f64.to_bits());
    interp_until(&mut ctx, CODE, 100, None).unwrap();
    assert_eq!(
        ctx.memory.read::<u64>(DATA + 0x100),
        1e300_f64.to_bits(),
        "interpreter fsin preserves out-of-range operand (SDM)"
    );
    assert_ne!(ctx.cpu.fpu.cc & 0x0400, 0, "interpreter fsin sets C2 (SDM)");
}

#[test]
fn jit_x87_int() {
    crate::tests_exec::check(x87_int_cases(), true);
}

/// fldpi, fldl2e, fldln2, fldl2t, fldlg2 (the interpreter's doubles), and ftst against +0.0 on
/// loaded doubles (NaNs, zeros, infinities among them): its condition codes through fnstsw.
fn x87_const_cases() -> Vec<(String, Asm)> {
    let mut v = vec![case("fldpi fldl2e fldln2 fldl2t fldlg2", |a| {
        a.fldpi()?;
        a.fstp(qword_ptr(edi))?;
        a.fldl2e()?;
        a.fstp(qword_ptr(edi + 8))?;
        a.fldln2()?;
        a.fstp(qword_ptr(edi + 16))?;
        a.fldl2t()?;
        a.fldlg2()?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi + 24))?;
        a.ret()
    })];
    for k in 0..4u32 {
        v.push(case(&format!("ftst on loaded double {k}"), move |a| {
            a.fld(qword_ptr(esi + 0x80 + 8 * k as i32))?;
            a.ftst()?;
            a.fnstsw(ax)?;
            a.fstp(st0)?;
            a.fld(qword_ptr(esi + 0xa0 + 8 * k as i32))?;
            a.ftst()?;
            a.fnstsw(word_ptr(edi + 8))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }));
    }
    v
}

#[test]
fn tc_x87_const() {
    let v = x87_const_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_x87_const", v, 32);
}

#[test]
fn jit_x87_const() {
    crate::tests_exec::check(x87_const_cases(), true);
}

/// The memory and register forms of the x87 arithmetic, loads and stores (m32, m64, st(i),
/// popping), from every depth 0-3 and rounding mode.
#[test]
fn tc_x87_arith() {
    let mut v = Vec::new();
    v.push(fun(
        "fld fmul fadd fstp m32",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fadd(dword_ptr(esi + 8))?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "m64 sub subr div divr",
        b(|a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fsub(qword_ptr(esi + 0x88))?;
            a.fsubr(qword_ptr(esi + 0x90))?;
            a.fdiv(qword_ptr(esi + 0x98))?;
            a.fdivr(qword_ptr(esi + 0xa0))?;
            a.fst(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "st(i) forms and pops",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fld(dword_ptr(esi + 4))?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.fmul_2(st0, st2)?;
            a.fadd_2(st1, st0)?;
            a.fsubp(st2, st0)?;
            a.fdivrp(st1, st0)?;
            a.fxch(st0, st1)?;
            a.fsubr_2(st0, st1)?;
            a.fdiv_2(st1, st0)?;
            a.fstp(dword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        vec![],
    ));
    // This case checks the sign bit after negating a NaN and doing arithmetic on it.
    // Keep the other arithmetic and conversion cases on the default path.
    let unary = fun(
        "unary and constants",
        b(|a| {
            a.fld1()?;
            a.fldz()?;
            a.fld(dword_ptr(esi + 12))?;
            a.fabs()?;
            a.fsqrt()?;
            a.fchs()?;
            a.faddp(st1, st0)?;
            a.fmulp(st1, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        vec![],
    );
    check_ir("tc_x87_arith_nan", vec![unary], 32, &Hooks::none(), |_| {});
    v.push(fun(
        "integers in and out",
        b(|a| {
            a.fild(dword_ptr(esi + 0x2c))?;
            a.fild(word_ptr(esi + 0x2c))?;
            a.fild(qword_ptr(esi + 0x80))?;
            a.fmulp(st1, st0)?;
            a.faddp(st1, st0)?;
            a.fist(word_ptr(edi))?;
            a.fist(dword_ptr(edi + 4))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.fistp(dword_ptr(edi + 8))?;
            a.fistp(qword_ptr(edi + 16))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "leaves a result in st0",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul_2(st0, st0)?;
            a.ret()
        }),
        vec![],
    ));
    check("tc_x87_arith", v, 32);
}

/// The compare idioms: fcom/fcomp/fcompp/fucom*/ftst-free MSVC patterns through fnstsw ax and
/// test ah / sahf, branches on the result, and fnstsw m16.
#[test]
fn tc_x87_compare() {
    let mut v = Vec::new();
    for (k, test) in [0x41u32, 0x01, 0x05, 0x44, 0x40].into_iter().enumerate() {
        v.push(fun(
            &format!("fcomp m32; fnstsw ax; test ah, {test:#x}; jcc ({k})"),
            b(move |a| {
                let mut yes = a.create_label();
                let mut end = a.create_label();
                a.fld(dword_ptr(esi + 4 * k as i32))?;
                a.fcomp(dword_ptr(esi + 0x10))?;
                a.fnstsw(ax)?;
                a.test(ah, test)?;
                a.jne(yes)?;
                a.mov(eax, 1)?;
                a.jmp(end)?;
                a.set_label(&mut yes)?;
                a.mov(eax, 2)?;
                a.set_label(&mut end)?;
                a.ret()
            }),
            vec![],
        ));
    }
    v.push(fun(
        "fucompp; fnstsw ax; sahf; ja",
        b(|a| {
            let mut yes = a.create_label();
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.fucompp()?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.mov(ecx, 0)?;
            a.ja(yes)?;
            a.mov(ecx, 7)?;
            a.set_label(&mut yes)?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "fcom st(1); fcomp m64; fucom; fucomp; fnstsw m16",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fld(dword_ptr(esi + 8))?;
            a.fcom_2(st0, st1)?;
            a.fnstsw(word_ptr(edi))?;
            a.fcomp(qword_ptr(esi + 0x80))?;
            a.fnstsw(word_ptr(edi + 2))?;
            a.fld(dword_ptr(esi + 0x18))?;
            a.fucom(st0, st1)?;
            a.fnstsw(word_ptr(edi + 4))?;
            a.fucomp(st0, st1)?;
            a.fnstsw(ax)?;
            a.fcompp()?;
            a.fnstsw(word_ptr(edi + 6))?;
            a.ret()
        }),
        vec![],
    ));
    check("tc_x87_compare", v, 32);
}

/// The call boundary (llvm.rs vec_copy): x87 values live across a call, a callee that returns
/// a float in st0 (pushes), one that takes st0 (pops), one that changes the control word, and
/// xmm across a call.
/// div and idiv, 8, 16 and 32 bits, register and memory divisors (never 0: the default
/// handler panics there), all in place, as Rust mode runs them: defined divisions, and divide
/// errors (quotients too wide, idiv's INT_MIN / -1, one first in a block) through
/// Context::divide_error (Op::DivError) with no handler, so the truncated quotient and
/// remainder, as the interpreter has them. No run may leave (`Fun::leaves` false).
#[test]
fn tc_divide() {
    let v = divide_cases()
        .into_iter()
        .map(|(name, body)| fun(&name, body, Vec::new()))
        .collect();
    check_ir("tc_divide", v, 32, &Hooks::none(), |ll| {
        assert!(
            ll.lines()
                .any(|l| l.contains("call i32 @tcir_divide_error(") && l.ends_with(") cold"))
        );
    });
}

#[test]
fn tc_inline_divide_pair() {
    check_inline_divide_pair(false);
    check_inline_divide_pair(true);
}

fn check_inline_divide_pair(looped: bool) {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    let _serial = crate::tests_exec::serial();
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_inline_divide_pair");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        (
            front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0,
            code,
        )
    };
    const TARGET: u32 = CODE + SPAN;
    let (caller, caller_code) = lower(
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            if looped {
                a.mov(edi, 2)?;
                a.set_label(&mut again)?;
            }
            let sites = if looped { 1 } else { 2 };
            for _ in 0..sites {
                a.mov(eax, 1)?;
                a.stc()?;
                a.call(TARGET as u64)?;
            }
            if looped {
                a.dec(edi)?;
                a.jnz(again)?;
            }
            a.ret()
        }),
    );
    let (mut helper, helper_code) = lower(
        TARGET,
        b(|a| {
            let mut done = a.create_label();
            a.test(esi, esi)?;
            a.jz(done)?;
            a.xor(edx, edx)?;
            a.div(ecx)?;
            a.mov(eax, dword_ptr(esi + 0x34))?;
            a.div(ecx)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let emit = |r: &ir::Region| {
        llvm::module_tc_linked(
            &caller,
            &[(TARGET, r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&helper);
    assert!(ll.contains("define internal i64 @t_1200(ptr %st, ptr %leaf_regs,"));
    assert!(ll.contains("call i64 @t_1200(ptr %st, ptr %leaf_regs,"));
    assert!(ll.contains("q = udiv i64 %b"));
    assert!(ll.contains("call i32 @tcir_finish("));
    // FS and the selectors occupy gaps in the CPU's register layout.
    // A GPR-only private frame has no values at those offsets.
    let mut segmented = helper.clone();
    let tail = &mut segmented.blocks.last_mut().unwrap().ops;
    tail.insert(tail.len() - 1, ir::Op::LoadState(ir::S_FS));
    assert!(emit(&segmented).contains("define internal i64 @t_1200(ptr %st, ptr %mem,"));
    helper.split = true;
    assert!(emit(&helper).contains("call i32 @tcc_1200("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_divide_pair",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, code) in [(CODE, caller_code), (TARGET, helper_code)] {
        for (k, byte) in code.into_iter().enumerate() {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    for (mode, d, limit, want, calls) in [
        (DivMode::Default, 3, 4, DONE, 0),
        (DivMode::Resume, 0, 4, DONE, 4),
        (DivMode::Unwind(DATA), 0, 4, DATA, 1),
        (DivMode::Default, 0, 3, TARGET, 0),
    ] {
        unsafe { *m.limit = limit };
        let reset = |ctx: &mut Context| {
            init(ctx, 3);
            ctx.depth = 3;
            ctx.unwinding = false;
            ctx.cpu.regs.ecx = d;
            ctx.memory.write::<u32>(DATA + 0x34, 5);
        };
        reset(&mut ctx);
        let count = with_div_mode(mode, || {
            assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), want);
        });
        assert_eq!(count, calls);
        assert_eq!((ctx.depth, ctx.unwinding), (3, want != DONE));
        assert_eq!(
            ctx.cpu.regs.esp,
            if want == DONE { STACK + 4 } else { STACK - 4 }
        );
        if d != 0 {
            assert_eq!(ctx.cpu.regs.eax, ((1u64 << 32 | 5) / d as u64) as u32);
        } else if want == DONE {
            assert_eq!(ctx.memory.read::<u32>(DATA + 0x34), 9);
        } else if want == TARGET {
            assert_ne!(ctx.cpu.flags.bits() & 1, 0);
        }
        let got = out(&ctx, want);
        reset(&mut ctx);
        let count = with_div_mode(mode, || {
            assert_eq!(interp_until(&mut ctx, CODE, 100, Some(want)).unwrap(), want);
        });
        assert_eq!(count, calls);
        let differences = diff(&got, &out(&ctx, want), !0);
        assert!(differences.is_empty(), "{mode:?} {limit}: {differences:?}");
    }
}

#[test]
fn tc_divide_chain_x87() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    let _serial = crate::tests_exec::serial();
    const DIV: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for join in [false, true] {
        let mut lower = |pc, body| {
            let bytes = assemble(&body, pc, "tc_divide_chain_x87");
            for (i, &v) in bytes.iter().enumerate() {
                ctx.memory.write::<u8>(pc + i as u32, v);
            }
            lower_leaf_code(pc, &bytes)
        };
        let caller = lower(
            CODE,
            b(move |a| {
                a.fld1()?;
                a.call(DIV as u64)?;
                if join {
                    let mut next = a.create_label();
                    a.test(ebp, ebp)?;
                    a.jz(next)?;
                    a.fld1()?;
                    a.set_label(&mut next)?;
                }
                a.mov(eax, 1)?;
                a.call(DIV as u64)?;
                a.fstp(qword_ptr(esi))?;
                a.fnstcw(word_ptr(esi + 16))?;
                a.ret()
            }),
        );
        let helper = lower(
            DIV,
            b(|a| {
                let mut done = a.create_label();
                a.test(esi, esi)?;
                a.jz(done)?;
                a.xor(edx, edx)?;
                a.div(ecx)?;
                a.mov(eax, dword_ptr(esi + 0x34))?;
                a.div(ecx)?;
                a.set_label(&mut done)?;
                a.ret()
            }),
        );
        let ll = llvm::module_tc_linked(
            &caller,
            &[(DIV, &helper)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0;
        assert!(ll.contains("q = udiv i64 %b"));
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_divide_chain_x87",
            &[CODE],
        ) else {
            return;
        };
        for (mode, d, stop, calls) in [
            (DivMode::Default, 3, DONE, 0),
            (DivMode::Resume, 0, DONE, 4),
            (DivMode::Push, 0, DONE, 4),
            (DivMode::Unwind(DATA), 0, DATA, 1),
        ] {
            for pc in [CODE, caller.blocks[1].pc] {
                let reset = |ctx: &mut Context| {
                    init(ctx, 0);
                    ctx.depth = 3;
                    ctx.unwinding = false;
                    ctx.cpu.fpu.control = 0x027f;
                    if pc != CODE {
                        ctx.cpu.fpu.push(4.0);
                    }
                    ctx.cpu.regs.ecx = d;
                    ctx.cpu.regs.ebp = u32::from(d == 0);
                };
                reset(&mut ctx);
                let got = with_div_mode(mode, || {
                    assert_eq!(runtime::tcir::enter(&mut ctx, pc, CODE, m.fns[0]), stop)
                });
                assert_eq!(
                    got,
                    if pc == CODE || stop != DONE {
                        calls
                    } else {
                        calls / 2
                    }
                );
                let state = out(&ctx, stop);
                reset(&mut ctx);
                let want = with_div_mode(mode, || {
                    assert_eq!(interp_until(&mut ctx, pc, 1000, Some(stop)).unwrap(), stop)
                });
                assert_eq!(got, want);
                let bad = diff(&state, &out(&ctx, stop), !0);
                assert!(bad.is_empty(), "{mode:?} {pc:x} {join}: {bad:?}");
            }
        }
    }
}

#[test]
fn tc_divide_wide_quotient() {
    let body = b(|a| {
        let mut finish = a.create_label();
        a.push(edi)?;
        a.mov(edi, ecx)?;
        a.test(ecx, ecx)?;
        a.jz(finish)?;
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.mov(ebx, eax)?;
        a.mov(eax, dword_ptr(esi))?;
        a.div(ecx)?;
        a.mov(edx, ebx)?;
        a.set_label(&mut finish)?;
        a.pop(edi)?;
        a.mov(ebp, 19088743)?;
        a.ret()
    });
    check_ir(
        "tc_divide_wide_quotient",
        vec![fun("wide unsigned quotient", body, vec![])],
        32,
        &Hooks {
            prep: &|k, ctx| {
                if k >= 16 {
                    ctx.cpu.regs.eax = [0, 1][(k / 8) % 2];
                    ctx.cpu.regs.ecx = [1, 3, 0x8000_0000, u32::MAX][k % 4];
                    ctx.memory.write::<u32>(DATA, [0, u32::MAX][(k / 4) % 2]);
                }
            },
            ..Hooks::none()
        },
        |ll| {
            let (hot, cold) = ll.split_once("define internal").unwrap();
            assert_eq!(hot.matches("call i32 @tcir_divide_error").count(), 2);
            assert!(hot.contains("wide") && hot.contains("bigq = udiv i64 %b"));
            assert!(hot.contains("small = icmp ule i64"));
            assert!(hot.contains("q32 = udiv i32") && hot.contains("r32 = urem i32"));
            // Both the direct result and the handler continuation restore
            // EDI from the stack and commit the new frame register.
            assert_eq!(hot.matches("store i32 19088743,").count(), 2);
            assert_eq!(cold.matches("store i32 19088743,").count(), 1);
            assert!(!hot.contains("switch i32 %pc_in"));
            assert!(cold.contains("switch i32 %pc_in"));
        },
    );
}

#[test]
fn tc_divide_loop() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    // The guest can load a divisor once into a register or read the
    // same address on each trip. Only the register is stable even when
    // this thread leaves the memory alone (case 3).
    for change in 0..4 {
        let body = b(move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 4)?;
            a.xor(edi, edi)?;
            if change < 2 {
                a.mov(ebp, dword_ptr(esi + 0x34))?;
            }
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi + edi * 4))?;
            a.cdq()?;
            if change < 2 {
                a.idiv(ebp)?;
            } else {
                a.idiv(dword_ptr(esi + 0x34))?;
            }
            a.cdq()?;
            a.idiv(ebx)?;
            match change {
                1 => a.inc(ebx)?,
                2 => a.inc(dword_ptr(esi + 0x34))?,
                _ => (),
            }
            a.inc(edi)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                &format!("tc_divide_loop_{change}"),
                vec![fun("read-only division loop", body, vec![])],
                6,
                &Hooks {
                    prep: &|k, ctx| {
                        // A later dividend can fault even after one clean
                        // iteration with -1. A resuming handler can change
                        // both divisors before the following iteration.
                        ctx.cpu.regs.ebx = [3, 3, u32::MAX, 3, 0, 5][k];
                        let divisor = [2, u32::MAX, 1, 0, 3, 7][k];
                        let data = ctx.cpu.regs.esi;
                        ctx.memory.write::<u32>(data + 0x34, divisor);
                        for (i, x) in [40, i32::MIN, -90, 35].into_iter().enumerate() {
                            ctx.memory.write::<i32>(data + 4 * i as u32, x);
                        }
                    },
                    ..Hooks::none()
                },
                |ll| {
                    assert_eq!(ll.matches("call i32 @tcir_divide_error(").count(), 2);
                    assert_eq!(
                        ll.matches("sdiv i32").count(),
                        if change == 0 { 4 } else { 2 }
                    );
                },
            );
        });
        assert!(calls > 0);
    }
}

#[test]
fn tc_divide_guard_flags() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    for carry in [false, true] {
        let body = b(move |a| {
            let mut again = a.create_label();
            let mut next = a.create_label();
            a.xor(edi, edi)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(esi + edi * 4))?;
            a.cdq()?;
            a.idiv(ebx)?;
            if carry {
                // The normal continuation must still consume CF here.
                a.adc(ecx, 0)?;
            }
            a.test(edx, edx)?;
            a.jnz(next)?;
            a.inc(ecx)?;
            a.set_label(&mut next)?;
            a.inc(edi)?;
            a.cmp(edi, dword_ptr(esi + 0x30))?;
            a.jne(again)?;
            a.ret()
        });
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                "tc_divide_guard_flags",
                vec![fun("flag replay at IDIV", body, vec![])],
                4,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.ebx = [0, 1, u32::MAX, 3][k];
                        let data = ctx.cpu.regs.esi;
                        ctx.memory.write::<u32>(data + 0x30, 4);
                        for (i, x) in [8, -32, i32::MIN, 11].into_iter().enumerate() {
                            ctx.memory.write::<i32>(data + 4 * i as u32, x);
                        }
                    },
                    ..Hooks::none()
                },
                |ll| assert_eq!(ll.contains("_saved = phi i32"), !carry),
            );
        });
        assert!(calls > 0);
    }
}

#[test]
fn tc_divide_packed_flags() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    for read_carry in [false, true] {
        let body = b(move |a| {
            a.sub(eax, ebx)?;
            a.cdq()?;
            a.idiv(ecx)?;
            if read_carry {
                a.adc(edi, 0)?;
            }
            a.test(edx, edx)?;
            // Expose preserved bits in a GPR as well as in FLAGS.
            a.pushfd()?;
            a.pop(ebp)?;
            a.ret()
        });
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                "tc_divide_packed_flags",
                vec![fun("SUB before signed divide", body, vec![])],
                24,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.eax = [0, 1, i32::MAX, -12, 14, i32::MIN][k / 4] as u32;
                        ctx.cpu.regs.ebx = [1, 1, -1, 4, 33, 0][k / 4] as u32;
                        ctx.cpu.regs.ecx = [0, -1, 1, 7][k % 4] as u32;
                        ctx.cpu.flags = runtime::Flags::from_bits_retain(runtime::Flags::FIXED_1);
                        if k & 2 == 0 {
                            ctx.cpu.flags |= runtime::Flags::DF;
                        }
                    },
                    ..Hooks::none()
                },
                |ll| {
                    let kept = ll.lines().any(|line| {
                        let Some((v, rest)) = line.trim().split_once(" = and i32 ") else {
                            return false;
                        };
                        rest.ends_with(", -2246") && ll.contains(&format!(" = phi i32 [ {v}, %"))
                    });
                    assert_eq!(kept, !read_carry);
                },
            );
        });
        assert!(calls > 0);
    }
}

#[test]
fn tc_divide_sign_extension() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    // Changing the low half after CDQ can change the sign and requires
    // the full-width divide. Exercise both signs and both fault cases.
    for changed in [false, true] {
        let body = b(move |a| {
            a.cdq()?;
            if changed {
                a.inc(eax)?;
            }
            a.idiv(ecx)?;
            a.ret()
        });
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                if changed {
                    "tc_divide_modified_low"
                } else {
                    "tc_divide_sign_extended"
                },
                vec![fun("signed divide after CDQ", body, vec![])],
                36,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.eax = [0, 1, -1, i32::MIN, i32::MAX, -23][k / 6] as u32;
                        ctx.cpu.regs.ecx = [0, -1, 1, -3, 7, i32::MIN][k % 6] as u32;
                    },
                    ..Hooks::none()
                },
                |ll| {
                    assert_eq!(ll.contains("sdiv i32"), !changed);
                    assert_eq!(ll.contains("srem i32"), !changed);
                    assert_eq!(ll.contains("sdiv i64"), changed);
                    assert!(ll.contains("call i32 @tcir_divide_error"));
                },
            );
        });
        assert!(calls > 0, "zero divisor did not reach the handler");
    }
}

#[test]
fn tc_divide_preserved_registers() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    for pending in [false, true] {
        let body = b(move |a| {
            if pending {
                // The incoming EBX differs from the CPU even though the
                // divide block itself passes it through unchanged.
                let mut divide = a.create_label();
                a.inc(ebx)?;
                a.test(edi, edi)?;
                a.jz(divide)?;
                a.inc(ebx)?;
                a.set_label(&mut divide)?;
            }
            a.cdq()?;
            a.idiv(ecx)?;
            a.adc(eax, ebx)?;
            a.ret()
        });
        // The handler increments EBX and toggles CF before resuming.
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                "tc_divide_preserved_registers",
                vec![fun("terminal divide", body, vec![])],
                12,
                &Hooks {
                    prep: &|i, ctx| {
                        ctx.cpu.regs.eax = i32::MIN as u32;
                        ctx.cpu.regs.ecx = [0, u32::MAX, 3][i % 3];
                    },
                    ..Hooks::none()
                },
                |ll| {
                    assert!(ll.contains("call i32 @tcir_divide_error"));
                    let ebx_writes = ll
                        .lines()
                        .zip(ll.lines().skip(1))
                        .filter(|(ptr, op)| {
                            ptr.ends_with("getelementptr inbounds i8, ptr %st, i64 12")
                                && op.trim_start().starts_with("store i32")
                        })
                        .count();
                    assert_eq!(ebx_writes != 0, pending);
                },
            );
        });
        assert!(calls > 0);
    }
}

#[test]
fn tc_divide_repeated_positive() {
    for (native, d, wide) in [
        (true, 7i32, true),
        (true, 255, true),
        (true, 1021, true),
        (true, 259200, true),
        (true, 1_800_000_000, true),
        (true, 32, false),
        (true, 10, false),
        (true, -7, false),
        (false, 255, false),
    ] {
        let body = b(move |a| {
            a.mov(ebx, eax)?;
            a.mov(ecx, d)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.mov(edi, eax)?;
            a.mov(esi, edx)?;
            a.lea(eax, ptr(ebx + 1))?;
            a.mov(ecx, d)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.ret()
        });
        let largest = i32::MAX / d * d;
        let xs = [
            i32::MIN,
            i32::MAX,
            -largest,
            largest,
            -d - 1,
            -d,
            -d + 1,
            -1,
            0,
            1,
            d - 1,
            d,
            d + 1,
        ];
        check_target(
            "tc_divide_repeated_positive",
            [fun("two signed dividends", body, vec![])],
            xs.len(),
            &Hooks {
                prep: &|k, ctx| ctx.cpu.regs.eax = xs[k] as u32,
                ..Hooks::none()
            },
            native,
            |ll| assert_eq!(ll.contains("prod = mul nsw i64"), wide),
        );
    }
}

#[test]
fn tc_divide_signed_constant() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    for (d, changed) in [
        (1000, false),
        (-3, false),
        (0, false),
        (-1, false),
        (1, true),
    ] {
        let body = b(move |a| {
            a.cdq()?;
            if changed {
                a.inc(eax)?;
            }
            a.mov(ecx, d)?;
            a.idiv(ecx)?;
            a.ret()
        });
        let fault = changed || d == 0 || d == -1;
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                "tc_divide_signed_constant",
                vec![fun("IDIV by constant after CDQ", body, vec![])],
                6,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.eax = [0, 1, -1, i32::MIN, i32::MAX, -2345][k] as u32;
                    },
                    ..Hooks::none()
                },
                |ll| assert_eq!(ll.contains("call i32 @tcir_divide_error"), fault),
            );
        });
        assert_eq!(calls > 0, fault, "divisor {d}, changed {changed}");
    }
}

#[test]
fn tc_divide_pair_product() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    let body = b(|a| {
        let mut done = a.create_label();
        a.test(esi, esi)?;
        a.jz(done)?;
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.mov(ebx, eax)?;
        a.mov(eax, dword_ptr(esi + 0x34))?;
        a.div(ecx)?;
        a.mov(edi, eax)?;
        a.mov(eax, ebx)?;
        a.mul(dword_ptr(esi + 0x38))?;
        a.mov(ebp, eax)?;
        a.mov(eax, edi)?;
        a.mul(dword_ptr(esi + 0x3c))?;
        a.add(edx, ebp)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    // Exact division, nonzero remainder with and without low-word
    // borrow, full-width arithmetic and a resuming divide exception.
    let cases = [
        (7, 2, 1),
        (1, 0, 3),
        (0, 19, 10),
        (0, u32::MAX, 1),
        (0, u32::MAX - 1, u32::MAX),
        (u32::MAX, u32::MAX, u32::MAX - 1),
        (0x8000_0000, 1, 0x8000_0001),
        (1, 8, 0),
    ];
    let calls = with_div_mode(DivMode::Resume, || {
        check_ir(
            "tc_divide_pair_product",
            vec![fun("divide and multiply back", body, vec![])],
            cases.len() * 4,
            &Hooks {
                prep: &|k, ctx| {
                    let (hi, lo, d) = cases[k / 4];
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.eax = hi;
                    ctx.cpu.regs.ecx = d;
                    // Vary the multipliers independently to exercise both checks.
                    ctx.memory.write::<u32>(DATA + 0x34, lo);
                    ctx.memory.write::<u32>(DATA + 0x38, d ^ (k as u32 & 1));
                    ctx.memory.write::<u32>(DATA + 0x3c, d ^ (k as u32 & 2));
                },
                ..Hooks::none()
            },
            |ll| {
                assert!(ll.contains("prodlo = select i1"));
                assert!(ll.contains("prodhi = select i1"));
            },
        );
    });
    assert!(calls > 0, "zero divisor did not reach the handler");
}

#[test]
fn tc_divide_pair_resume() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    // Force the zero-divisor case as well as large operands. Both divides
    // must still see the changes made by a resuming handler.
    let make = |changed: bool| {
        b(move |a| {
            let mut done = a.create_label();
            a.test(esi, esi)?;
            a.jz(done)?;
            a.xor(edx, edx)?;
            a.div(ecx)?;
            a.mov(ebx, eax)?;
            a.mov(eax, dword_ptr(esi + 0x34))?;
            if changed {
                a.inc(ecx)?;
            }
            a.div(ecx)?;
            a.imul_2(ebx, ecx)?;
            a.set_label(&mut done)?;
            a.ret()
        })
    };
    for changed in [false, true] {
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                if changed {
                    "tc_divide_changed"
                } else {
                    "tc_divide_pair_resume"
                },
                vec![fun("unsigned divide pair", make(changed), vec![])],
                16,
                &Hooks {
                    prep: &|k, ctx| {
                        ctx.cpu.regs.eax = [0, 1, u32::MAX, 0x8123_4567][k / 4];
                        ctx.cpu.regs.ecx = [0, 1, 0x1234, u32::MAX - 1][k % 4];
                    },
                    ..Hooks::none()
                },
                |ll| {
                    assert_eq!(ll.contains("wide"), !changed);
                    if !changed {
                        assert!(
                            ll.lines()
                                .any(|l| l.contains("fast = add i32 %") && l.ends_with("high, 0"))
                        );
                    }
                },
            );
        });
        assert!(calls > 0, "zero divisor did not reach the handler");
    }
}

/// No divide error goes back to the interpreter, as Rust mode never does: every div and idiv
/// of the divide cases lowers with its Op::DivError, no exit of the region is an EXIT_NEXT or
/// EXIT_GAP at one (the interpreter fallback the IR had), and helper_ops counts each in its
/// divide column.
#[test]
fn tc_divide_never_interpreted() {
    for (name, body) in divide_cases() {
        let (b, targets) = assemble_labels(&body, CODE, &name, None);
        let blocks = blocks_of(&b, CODE, &targets);
        let divs: BTreeSet<u32> = blocks
            .iter()
            .flat_map(|(_, v)| v)
            .filter(|i| {
                matches!(
                    i.mnemonic(),
                    iced_x86::Mnemonic::Div | iced_x86::Mnemonic::Idiv
                )
            })
            .map(|i| i.ip32())
            .collect();
        assert!(!divs.is_empty(), "{name}: no div");
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(CODE, &refs).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let (r, _) = front::tcfn::lower(&formed);
        let mut seen = BTreeSet::new();
        for (bi, blk) in r.blocks.iter().enumerate() {
            for op in &blk.ops {
                let out = match op {
                    ir::Op::DivError { at, .. } => {
                        seen.insert(*at);
                        continue;
                    }
                    ir::Op::Br(ir::Target::Out(e)) | ir::Op::BrIf(_, ir::Target::Out(e)) => e,
                    ir::Op::Call(c) => &c.exit,
                    _ => continue,
                };
                assert!(
                    !(divs.contains(&out.at) && matches!(out.kind, ir::EXIT_NEXT | ir::EXIT_GAP)),
                    "{name}: block {bi} leaves for the interpreter at the div {:#x} (kind {})",
                    out.at,
                    out.kind
                );
            }
        }
        assert_eq!(seen, divs, "{name}: the divs with an Op::DivError");
        let h = r.helper_ops();
        assert_eq!(
            h.divide as usize,
            divs.len(),
            "{name}: helper_ops' divide column"
        );
        assert_eq!(h.steps, 0, "{name}: steps");
    }
}

/// (name, body).
fn divide_cases() -> Vec<(String, Asm)> {
    let ok = |name: &str, body: Asm| (name.to_string(), body);
    let errs = ok;
    vec![
        ok(
            "xor edx; div ecx; div m32",
            b(|a| {
                a.xor(edx, edx)?;
                a.div(ecx)?;
                a.mov(ebx, dword_ptr(esi + 4))?;
                a.or(ebx, 0x10)?;
                a.mov(dword_ptr(edi), ebx)?;
                a.xor(edx, edx)?;
                a.div(dword_ptr(edi))?;
                a.ret()
            }),
        ),
        ok(
            "cdq; idiv ecx, -ecx, m32",
            b(|a| {
                a.cdq()?;
                a.idiv(ecx)?;
                a.neg(ecx)?;
                a.cdq()?;
                a.idiv(ecx)?;
                a.mov(ebx, dword_ptr(esi + 8))?;
                a.or(ebx, 3)?;
                a.mov(dword_ptr(edi + 4), ebx)?;
                a.cdq()?;
                a.idiv(dword_ptr(edi + 4))?;
                a.ret()
            }),
        ),
        ok(
            "div, idiv 16 and 8 bits that fit",
            b(|a| {
                a.mov(ebx, eax)?;
                a.xor(edx, edx)?;
                a.or(cx, -0x8000)?;
                a.div(cx)?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(dword_ptr(edi + 4), edx)?;
                a.mov(eax, ebx)?;
                a.cwd()?;
                a.or(cx, 0x4002)?;
                a.idiv(cx)?;
                a.mov(dword_ptr(edi + 8), eax)?;
                a.mov(dword_ptr(edi + 12), edx)?;
                a.movzx(eax, bl)?;
                a.mov(cl, byte_ptr(esi + 5))?;
                a.or(cl, 0x80)?;
                a.div(cl)?;
                a.mov(dword_ptr(edi + 16), eax)?;
                a.movsx(ax, byte_ptr(esi + 6))?;
                a.mov(cl, byte_ptr(esi + 7))?;
                a.or(cl, 2)?;
                a.idiv(cl)?;
                a.mov(dword_ptr(edi + 20), eax)?;
                // A memory divisor of magnitude 4 or more (an unconstrained one may be 0).
                a.mov(cl, byte_ptr(esi + 9))?;
                a.or(cl, 4)?;
                a.mov(byte_ptr(edi + 24), cl)?;
                a.movsx(ax, bh)?;
                a.idiv(byte_ptr(edi + 24))?;
                a.ret()
            }),
        ),
        errs(
            "div ecx with edx as is",
            b(|a| {
                a.mov(ebx, ecx)?;
                a.div(ebx)?;
                a.add(eax, 1)?;
                a.ret()
            }),
        ),
        errs(
            "idiv by -1 and edx as is",
            b(|a| {
                a.mov(ebx, edx)?;
                a.cdq()?;
                a.or(ecx, -1)?;
                a.idiv(ecx)?;
                a.mov(edx, ebx)?;
                a.mov(ecx, 7)?;
                a.idiv(ecx)?;
                a.ret()
            }),
        ),
        errs(
            "div/idiv cx, cl (16, 8 bits)",
            b(|a| {
                a.mov(ebx, eax)?;
                a.div(cx)?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(dword_ptr(edi + 4), edx)?;
                a.mov(eax, ebx)?;
                a.idiv(cx)?;
                a.mov(dword_ptr(edi + 8), eax)?;
                a.mov(eax, ebx)?;
                a.div(cl)?;
                a.mov(dword_ptr(edi + 12), eax)?;
                a.mov(eax, ebx)?;
                a.idiv(cl)?;
                a.mov(dword_ptr(edi + 16), eax)?;
                a.mov(dl, byte_ptr(esi + 3))?;
                a.or(dl, 1)?;
                a.mov(byte_ptr(edi + 20), dl)?;
                a.movsx(eax, bl)?;
                a.idiv(byte_ptr(edi + 20))?;
                a.ret()
            }),
        ),
        errs(
            "div first in a block, edx as is",
            b(|a| {
                let mut l = a.create_label();
                a.mov(ebx, ecx)?;
                a.or(ebx, 1)?;
                a.cmp(eax, ebx)?;
                a.jb(l)?;
                a.add(eax, 3)?;
                a.set_label(&mut l)?;
                a.div(ebx)?;
                a.add(eax, 1)?;
                a.ret()
            }),
        ),
    ]
}

/// One-operand imul, 8, 16 and 32 bits, register and memory: the products and CF = OF.
/// shl/shr/sar of 8 and 16-bit operands by cl, at counts below, at and past the width (and
/// 0): CF and OF as setcc bytes after each, the rest from the results and the final flags.
fn shift_cl_cases() -> Vec<(String, Asm)> {
    [[3u32, 8], [9, 31], [0, 16], [17, 15]]
        .into_iter()
        .map(|ks| {
            case(format!("shl/shr/sar r8, m16 by cl {ks:?}"), move |a| {
                let mut o = 0x40;
                for k in ks {
                    a.mov(ecx, k)?;
                    a.cmp(eax, ebx)?;
                    a.shl(dl, cl)?;
                    a.setb(byte_ptr(edi + o))?;
                    a.seto(byte_ptr(edi + o + 1))?;
                    a.sar(word_ptr(esi + 6), cl)?;
                    a.setb(byte_ptr(edi + o + 2))?;
                    a.sets(byte_ptr(edi + o + 3))?;
                    a.shr(dh, cl)?;
                    a.setb(byte_ptr(edi + o + 4))?;
                    a.seto(byte_ptr(edi + o + 5))?;
                    a.shl(word_ptr(esi + 4), cl)?;
                    a.setb(byte_ptr(edi + o + 6))?;
                    a.seto(byte_ptr(edi + o + 7))?;
                    a.sar(bl, cl)?;
                    a.setb(byte_ptr(edi + o + 8))?;
                    a.setp(byte_ptr(edi + o + 9))?;
                    a.shr(word_ptr(esi + 8), cl)?;
                    o += 10;
                }
                a.ret()
            })
        })
        .collect()
}

#[test]
fn tc_shift_cl() {
    let v = shift_cl_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_shift_cl", v, 32);
}

#[test]
fn jit_shift_cl() {
    crate::tests_exec::check(shift_cl_cases(), true);
}

/// shld/shrd r/m32, r32 by imm8 (0, 1, 4, 31, 33) and by cl (from the data: 0, 1, 32, any),
/// after a computation whose flags a count of 0 (and OF, past 1) must keep.
fn shld_cases() -> Vec<(String, Asm)> {
    let mut v = Vec::new();
    for n in [0u32, 1, 4, 31, 33] {
        v.push(case(&format!("shld shrd imm {n}"), move |a| {
            a.sub(eax, ebx)?;
            a.shld(ecx, edx, n)?;
            a.seto(byte_ptr(edi + 0x40))?;
            a.setb(byte_ptr(edi + 0x41))?;
            a.setp(byte_ptr(edi + 0x42))?;
            a.cmp(ebx, eax)?;
            a.shrd(dword_ptr(esi + 8), edx, n)?;
            a.seto(byte_ptr(edi + 0x43))?;
            a.setb(byte_ptr(edi + 0x44))?;
            a.sets(byte_ptr(edi + 0x45))?;
            a.ret()
        }));
    }
    for (k, mask) in [(0, 0u32), (1, 1), (2, 32), (3, 0xff)] {
        v.push(case(&format!("shld shrd cl {k}"), move |a| {
            a.mov(ecx, dword_ptr(esi + 12))?;
            a.and(ecx, mask)?;
            if k == 1 {
                a.or(ecx, 1)?;
            }
            a.cmp(eax, edx)?;
            a.shrd(ebx, eax, cl)?;
            a.seto(byte_ptr(edi + 0x40))?;
            a.setb(byte_ptr(edi + 0x41))?;
            a.sete(byte_ptr(edi + 0x42))?;
            a.add(edx, ebx)?;
            a.shld(dword_ptr(esi + 4), edx, cl)?;
            a.seto(byte_ptr(edi + 0x43))?;
            a.setb(byte_ptr(edi + 0x44))?;
            a.setp(byte_ptr(edi + 0x45))?;
            a.ret()
        }));
    }
    v
}

#[test]
fn tc_shld() {
    let v = shld_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_shld", v, 32);
}

#[test]
fn jit_shld() {
    crate::tests_exec::check(shld_cases(), true);
}

/// movlps/movhps both ways, movhlps/movlhps, cvtsi2ss (exact and rounded), stmxcsr.
fn sse_move_cases() -> Vec<(String, Asm)> {
    vec![
        case("movlps movhps movhlps movlhps", |a| {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.movups(xmm1, xmmword_ptr(esi + 0x10))?;
            a.movlps(xmm0, qword_ptr(esi + 0x20))?;
            a.movhps(xmm1, qword_ptr(esi + 0x28))?;
            a.movhlps(xmm2, xmm0)?;
            a.movlhps(xmm3, xmm1)?;
            a.movhlps(xmm1, xmm1)?;
            a.movlps(qword_ptr(edi), xmm0)?;
            a.movhps(qword_ptr(edi + 8), xmm1)?;
            a.movups(xmmword_ptr(edi + 0x10), xmm2)?;
            a.movups(xmmword_ptr(edi + 0x20), xmm3)?;
            a.movups(xmmword_ptr(edi + 0x30), xmm1)?;
            a.ret()
        }),
        case("cmpps every predicate, register and memory", |a| {
            a.movups(xmm1, xmmword_ptr(esi + 0x10))?;
            // Equal lanes too: lane 1 of the first operand copied from the second.
            a.movups(xmm2, xmmword_ptr(esi))?;
            a.movss(xmm3, xmm1)?;
            a.unpcklps(xmm3, xmm2)?;
            for p in 0..8u32 {
                a.movaps(xmm0, xmm3)?;
                if p % 2 == 0 {
                    a.cmpps(xmm0, xmm1, p)?;
                } else {
                    a.cmpps(xmm0, xmmword_ptr(esi + 0x10), p)?;
                }
                a.movups(xmmword_ptr(edi + p * 16), xmm0)?;
            }
            a.ret()
        }),
        case("cvtsi2ss r32 m32, stmxcsr", |a| {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.cvtsi2ss(xmm0, eax)?;
            a.cvtsi2ss(xmm1, dword_ptr(esi + 0x14))?;
            a.cvtsi2ss(xmm2, edx)?;
            a.mulss(xmm2, xmm0)?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.movss(dword_ptr(edi + 0x10), xmm1)?;
            a.movss(dword_ptr(edi + 0x14), xmm2)?;
            a.stmxcsr(dword_ptr(edi + 0x18))?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_sse_move() {
    let v = sse_move_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_sse_move", v, 32);
}

#[test]
fn jit_sse_move() {
    crate::tests_exec::check(sse_move_cases(), true);
}

/// rol/ror by immediates at every size, a whole turn, flags kept and changed.
fn rotate_cases() -> Vec<(String, Asm)> {
    vec![
        case("rol r32 1, ror r32 7; adc, seto", |a| {
            a.cmp(eax, ecx)?;
            a.rol(eax, 1)?;
            a.seto(dl)?;
            a.ror(ecx, 7)?;
            a.adc(ebx, 0)?;
            a.seto(dh)?;
            a.ret()
        }),
        case(
            "xchg [esp] eax (the _chkstk return), xchg m16 m8 with registers",
            |a| {
                a.push(ebx)?;
                a.xchg(dword_ptr(esp), eax)?;
                a.pop(ecx)?;
                a.xchg(word_ptr(esi + 4), dx)?;
                a.xchg(byte_ptr(esi + 9), bl)?;
                a.xchg(byte_ptr(edi + 2), ah)?;
                a.ret()
            },
        ),
        case("clc stc cmc between adc, setcc", |a| {
            a.add(eax, ebx)?;
            a.cmc()?;
            a.adc(ecx, 0)?;
            a.setb(dl)?;
            a.sete(dh)?;
            a.stc()?;
            a.adc(ebx, eax)?;
            a.clc()?;
            a.sbb(eax, ecx)?;
            a.stc()?;
            a.seto(byte_ptr(edi + 4))?;
            a.setb(byte_ptr(edi + 5))?;
            a.sets(byte_ptr(edi + 6))?;
            a.ret()
        }),
        // OF of a 1-bit ror: the result's top two bits differ (Intel SDM RCL/RCR/ROL/ROR).
        case("ror r32, r16, r8 by 1: seto", |a| {
            a.ror(ecx, 1)?;
            a.seto(dl)?;
            a.ror(bx, 1)?;
            a.seto(dh)?;
            a.ror(al, 1)?;
            a.seto(ah)?;
            a.ret()
        }),
        case("rol r8 a whole turn, ror ah 12, rol m16 3", |a| {
            a.cmp(ecx, eax)?;
            a.rol(bl, 8)?;
            a.setb(dl)?;
            a.seto(dh)?;
            a.ror(ah, 12)?;
            a.rol(word_ptr(esi + 4), 3)?;
            a.mov(cx, word_ptr(esi + 4))?;
            a.ret()
        }),
        case("jecxz loop, flags through it", |a| {
            let mut top = a.create_label();
            let mut done = a.create_label();
            a.and(ecx, 3)?;
            a.cmp(eax, ebx)?;
            a.set_label(&mut top)?;
            a.jecxz(done)?;
            a.adc(eax, ebx)?;
            a.dec(ecx)?;
            a.jmp(top)?;
            a.set_label(&mut done)?;
            a.setb(dl)?;
            a.ret()
        }),
        case("pop m32, pop [esp+4] (esp already incremented)", |a| {
            a.push(eax)?;
            a.pop(dword_ptr(esi + 8))?;
            a.push(ebx)?;
            a.push(ecx)?;
            a.push(edx)?;
            a.pop(dword_ptr(esp + 4))?;
            a.pop(eax)?;
            a.pop(ecx)?;
            a.ret()
        }),
        case("cmovl r32 m32, cmovge r16 m16, cmovb r32 m32", |a| {
            a.cmp(eax, ebx)?;
            a.cmovl(ecx, dword_ptr(esi + 0x10))?;
            a.cmovge(dx, word_ptr(esi + 0x14))?;
            a.cmovb(ebx, dword_ptr(esi + 0x18))?;
            a.ret()
        }),
        case("ror m32 31, rol cx 15, ror r32 32 (a count of 0)", |a| {
            a.sub(eax, ebx)?;
            a.ror(dword_ptr(esi + 8), 31)?;
            a.rol(cx, 15)?;
            a.ror(edx, 32)?;
            a.mov(ebx, dword_ptr(esi + 8))?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_rotate() {
    let v = rotate_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_rotate", v, 32);
}

#[test]
fn jit_rotate() {
    // xchg with memory is tc only (jit_supported, issue 2880: its implied lock): a JIT region
    // runs it through the interpreter, so that case is checked with its fallbacks.
    let (xchg, rest): (Vec<_>, Vec<_>) = rotate_cases()
        .into_iter()
        .partition(|(n, _)| n.starts_with("xchg [esp]"));
    assert_eq!(xchg.len(), 1);
    crate::tests_exec::check(rest, true);
    crate::tests_exec::check(xchg, false);
}

fn imul1_cases() -> Vec<(String, Asm)> {
    vec![
        case("imul ecx; adc", |a| {
            a.imul(ecx)?;
            a.adc(ebx, 0)?;
            a.ret()
        }),
        case("imul m32; seto", |a| {
            a.imul(dword_ptr(esi + 4))?;
            a.seto(bl)?;
            a.ret()
        }),
        case("imul cx; setc", |a| {
            a.imul(cx)?;
            a.setb(bl)?;
            a.ret()
        }),
        case("imul m16", |a| {
            a.imul(word_ptr(esi + 8))?;
            a.ret()
        }),
        case("imul cl; adc", |a| {
            a.imul(cl)?;
            a.adc(ebx, 0)?;
            a.ret()
        }),
        case("imul m8", |a| {
            a.imul(byte_ptr(esi + 1))?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_imul1() {
    let v = imul1_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_imul1", v, 32);
}

#[test]
fn jit_imul1() {
    crate::tests_exec::check(imul1_cases(), true);
}

/// A trap (ud2, int n) mid-block stops the block before it: the function lowers and runs when
/// the trap's path isn't taken. One taken (first in a block, a dispatch entry of the function)
/// leaves with EXIT_TRAP: tcir_trap reports and panics as the interpreter's step there does,
/// in the state the interpreter reaches it in (`check` compares both).
#[test]
fn tc_trap() {
    let v = vec![fun(
        "jne past ud2, int 0x2e",
        b(|a| {
            let mut past = a.create_label();
            let mut past2 = a.create_label();
            a.cmp(esp, 0)?;
            a.jne(past)?;
            a.mov(eax, 1)?;
            a.ud2()?;
            a.set_label(&mut past)?;
            a.add(eax, ecx)?;
            a.cmp(esp, 0)?;
            a.jne(past2)?;
            a.inc(eax)?;
            a.int(0x2e)?;
            a.mov(ecx, 2)?;
            a.set_label(&mut past2)?;
            a.ret()
        }),
        Vec::new(),
    )];
    check("tc_trap", v, 8);
    let first = |name: &str, trap: fn(&mut CodeAssembler) -> Result<(), IcedError>| Fun {
        leaves: true,
        ..fun(
            name,
            b(move |a| {
                let mut l = a.create_label();
                a.mov(eax, dword_ptr(esi))?;
                a.add(dword_ptr(edi), eax)?;
                a.test(al, 1)?;
                a.jnz(l)?;
                a.sub(eax, ecx)?;
                a.ret()?;
                a.set_label(&mut l)?;
                trap(a)?;
                a.ret()
            }),
            Vec::new(),
        )
    };
    let v = vec![
        first("ud2 first in a block, on odd data", |a| a.ud2()),
        first("int3 first in a block, on odd data", |a| a.int3()),
        first("int1 first in a block, on odd data", |a| a.int1()),
        first("hlt first in a block, on odd data", |a| a.hlt()),
        first("int 3 after code in its block, on odd data", |a| {
            a.add(eax, 7)?;
            a.mov(dword_ptr(edi + 4), eax)?;
            a.int(3)
        }),
        first("int3 after code in its block, on odd data", |a| {
            a.xor(ecx, eax)?;
            a.int3()
        }),
    ];
    check("tc_trap_first", v, 16);
}

/// A div first in a block, by 0 or 1: the zero divisor's error goes to a handler that
/// resumes after the div (DivMode::Resume), in place (Op::DivError) as Rust mode, never to
/// the interpreter; the harness compares with the interpreter under the same handler.
#[test]
fn tc_div_first() {
    let mk = |name: &str, signed: bool| {
        fun(
            name,
            b(move |a| {
                let mut l = a.create_label();
                a.mov(eax, dword_ptr(esi))?;
                a.mov(ecx, dword_ptr(esi + 8))?;
                a.and(ecx, 1)?;
                a.xor(edx, edx)?;
                a.cmp(esp, 0)?;
                a.jne(l)?;
                a.set_label(&mut l)?;
                if signed {
                    a.idiv(ecx)?
                } else {
                    a.div(ecx)?
                }
                a.add(dword_ptr(edi), eax)?;
                a.ret()
            }),
            Vec::new(),
        )
    };
    let calls = crate::tests_tcexec::with_div_mode(crate::tests_tcexec::DivMode::Resume, || {
        check(
            "tc_div_first",
            vec![
                mk("div first, by 0 or 1", false),
                mk("idiv first, by 0 or 1", true),
            ],
            16,
        )
    });
    assert!(calls > 0, "no run divided by 0");
}

/// The rep string forms (tc's End::Rep blocks; rep movs and stos: Op::RepStr): counts 0-5 from
/// ecx, both directions, repe and repne stopping on ZF or the count, the flags kept through a
/// rep that runs no iteration, a rep first in the function, code before and after.
#[test]
fn tc_rep_string() {
    let v = vec![
        fun(
            "rep stosb first; rep movsd",
            b(|a| {
                a.rep().stosb()?;
                a.mov(esi, DATA as i32)?;
                a.mov(edi, (DATA + 0x100) as i32)?;
                a.mov(ecx, ebx)?;
                a.and(ecx, 7)?;
                a.rep().movsd()?;
                a.add(eax, ecx)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "rep stosd, stosw; zero count",
            b(|a| {
                a.rep().stosd()?;
                a.mov(ecx, 3)?;
                a.rep().stosw()?;
                a.mov(ecx, 0)?;
                a.rep().movsd()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "std; rep movsb; cld",
            b(|a| {
                a.add(esi, 0x20)?;
                a.add(edi, 0x20)?;
                a.std()?;
                a.rep().movsb()?;
                a.cld()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "repe cmpsb (memcmp)",
            b(|a| {
                a.push(ecx)?;
                a.mov(ecx, 8)?;
                a.rep().movsb()?;
                a.and(ebx, 7)?;
                a.mov(edi, (DATA + 0x100) as i32)?;
                a.mov(byte_ptr(edi + ebx), 0x77)?;
                a.mov(esi, DATA as i32)?;
                a.pop(ecx)?;
                a.add(ecx, 4)?;
                a.repe().cmpsb()?;
                a.setb(bl)?;
                a.setz(bh)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "repne scasb (strlen)",
            b(|a| {
                a.and(ebx, 0x1f)?;
                a.mov(byte_ptr(esi + ebx + 3), 0)?;
                a.mov(edi, esi)?;
                a.or(ecx, -1)?;
                a.xor(eax, eax)?;
                a.repne().scasb()?;
                a.not(ecx)?;
                a.dec(ecx)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "rep last in a block; overlapping movsb (a smear)",
            b(|a| {
                let mut top = a.create_label();
                let mut after = a.create_label();
                a.and(ebx, 3)?;
                a.inc(ebx)?;
                a.mov(esi, DATA as i32)?;
                // Never taken: makes the code after the rep a block of its own.
                a.cmp(esp, 0)?;
                a.je(after)?;
                a.set_label(&mut top)?;
                a.lea(edi, dword_ptr(esi + 1))?;
                a.mov(ecx, 9)?;
                a.rep().movsb()?;
                a.set_label(&mut after)?;
                a.dec(ebx)?;
                a.jne(top)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "std in a block before the string ops",
            b(|a| {
                let mut l = a.create_label();
                a.add(esi, 0x20)?;
                a.add(edi, 0x20)?;
                a.std()?;
                a.cmp(esp, 0)?;
                a.jne(l)?;
                a.nop()?;
                a.set_label(&mut l)?;
                a.lodsd()?;
                a.stosb()?;
                a.mov(ecx, 3)?;
                a.rep().movsw()?;
                a.cld()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "flags through a rep of no iteration",
            b(|a| {
                a.cmp(eax, edx)?;
                a.mov(ecx, 0)?;
                a.repe().cmpsd()?;
                a.setb(bl)?;
                a.setz(bh)?;
                a.cmp(edx, eax)?;
                a.mov(ecx, 0)?;
                a.repne().scasd()?;
                a.ret()
            }),
            Vec::new(),
        ),
    ];
    check("tc_rep_string", v, 32);
}

/// One iteration of each string instruction, both directions (tc and the JIT).
fn string1_cases() -> Vec<(String, Asm)> {
    let mut v = Vec::new();
    for down in [false, true] {
        v.push(case(format!("lods stos movs, df {down}"), move |a| {
            if down {
                a.std()?;
            }
            a.lodsd()?;
            a.stosw()?;
            a.movsb()?;
            a.lodsw()?;
            a.stosb()?;
            a.movsd()?;
            a.lodsb()?;
            a.stosd()?;
            a.movsw()?;
            a.cld()?;
            a.ret()
        }));
        v.push(case(format!("cmps scas; flags, df {down}"), move |a| {
            if down {
                a.std()?;
            }
            a.cmpsb()?;
            a.setb(bl)?;
            a.scasd()?;
            a.seto(bh)?;
            a.cmpsw()?;
            a.adc(ecx, 0)?;
            a.cmpsd()?;
            a.sets(dl)?;
            a.scasb()?;
            a.cld()?;
            a.ret()
        }));
    }
    v
}

#[test]
fn tc_string1() {
    let v = string1_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_string1", v, 32);
}

#[test]
fn jit_string1() {
    crate::tests_exec::check(string1_cases(), true);
}

#[test]
fn tc_weighted_entry() {
    // A large x87 switch and short integer switches on both sides of
    // the cutoff. Include direct calls and resumes into later blocks.
    let cases = [(16, 0), (16, 7), (16, 23), (2, 0), (2, 4), (1, 0)]
        .into_iter()
        .map(|(n, enter)| {
            let mut f = fun(
                "primary and secondary entries into a sparse switch",
                b(move |a| {
                    if n == 16 {
                        a.fld1()?;
                    }
                    for i in 0..n {
                        let mut next = a.create_label();
                        a.test(ebx, 1 << i)?;
                        a.jz(next)?;
                        a.add(eax, i + 1)?;
                        a.set_label(&mut next)?;
                    }
                    a.ret()
                }),
                vec![],
            );
            f.enter = enter;
            f
        })
        .collect();
    check_ir("tc_weighted_entry", cases, 8, &Hooks::none(), |ll| {
        let mut weighted = 0;
        for switch in ll.lines().filter(|s| s.contains("switch i32 %pc_in")) {
            let Some((cases, weights)) = switch.split_once(", !prof ") else {
                assert!(switch.matches("label %b").count() < 4);
                continue;
            };
            assert!(weights.starts_with("!{!\"branch_weights\", i32 1, i32 2000,"));
            assert_eq!(
                cases.matches("label %").count(),
                weights.matches("i32 ").count()
            );
            weighted += 1;
        }
        assert_eq!(weighted, 5);
    });
}

/// A jump table: every index (ebx & 7) through `cmp; ja; jmp [eax*4+table]`, cases that return,
/// fall into the next, run x87 code, jump back to the dispatch (back edges into the table's
/// block) or to the default; one target twice in the table.
#[test]
fn tc_jump_table() {
    let labels: Labels = Rc::new(RefCell::new(Vec::new()));
    let l = labels.clone();
    let body: Asm = Box::new(move |a| {
        let mut top = a.create_label();
        let mut dflt = a.create_label();
        let mut c: Vec<CodeLabel> = (0..6).map(|_| a.create_label()).collect();
        a.mov(eax, ebx)?;
        a.and(eax, 7)?;
        a.set_label(&mut top)?;
        a.cmp(eax, 6)?;
        a.ja(dflt)?;
        a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
        a.set_label(&mut c[0])?;
        a.add(edx, 1)?;
        a.ret()?;
        a.set_label(&mut c[1])?;
        a.fld(qword_ptr(esi + 0x80))?;
        a.fadd(qword_ptr(esi + 0x88))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.set_label(&mut c[2])?;
        a.xor(edx, ecx)?;
        a.mov(dword_ptr(edi), edx)?;
        a.ret()?;
        a.set_label(&mut c[3])?;
        a.dec(ecx)?;
        a.mov(eax, ecx)?;
        a.and(eax, 1)?;
        a.jmp(top)?;
        a.set_label(&mut c[4])?;
        a.lea(edx, edx + eax * 2)?;
        a.jmp(dflt)?;
        a.set_label(&mut c[5])?;
        a.mov(eax, 4)?;
        a.jmp(top)?;
        a.set_label(&mut dflt)?;
        a.sub(edx, 7)?;
        a.ret()?;
        // The table, once the labels are placed (a CodeLabel copy taken earlier stays unset).
        let mut v = l.borrow_mut();
        v.extend(c.iter().copied());
        v.push(c[2]);
        Ok(())
    });
    let cases = vec![Fun {
        table: Some((TABLE, labels)),
        ..fun("switch", body, Vec::new())
    }];
    check("tc_jump_table", cases, 32);
}

/// Integer arms can leave x87 in the CPU until a call returns into a
/// floating-point block. Resuming there must see the same x87 state.
#[test]
fn tc_call_split_x87() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let callee = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            a.fldz()?;
            a.fcom_2(st0, st1)?;
            let mut done = a.create_label();
            a.test(ebp, ebp)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut done = a.create_label();
            for i in 0..24 {
                a.cmp(ecx, i)?;
                a.je(done)?;
            }
            a.call(LEAF as u64)?;
            a.fstp(qword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            a.adc(edi, 1)?;
            a.ret()?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let resume = caller
        .blocks
        .iter()
        .find_map(|block| {
            let ir::Op::Call(c) = block.ops.last()? else {
                return None;
            };
            Some(c.exit.next)
        })
        .unwrap();
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &callee)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&callee], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        "tc_call_split_x87",
        &[CODE],
    ) else {
        return;
    };
    for (entry, limit, index, redirect, target) in [
        (CODE, 3, 23, 0, DONE),
        (CODE, 3, 24, 0, DONE),
        (resume, 3, 0, 0, DONE),
        (CODE, 3, 24, DONE - 4, DONE - 4),
        (CODE, 2, 24, 0, LEAF),
        (CODE, 0, 24, 0, LEAF),
    ] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.ecx = index;
            ctx.cpu.regs.ebp = redirect;
        }));
    }
}

/// The CPU owns the x87 state on integer switch arms. An arm that
/// pushes before a CALL must commit even when blocked, and the caller's
/// continuation must pick up the callee's new TOP and condition codes.
#[test]
fn tc_jump_table_block_x87() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + 0x1000;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let callee = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            a.fldz()?;
            a.fcom_2(st0, st1)?;
            let mut done = a.create_label();
            a.test(ebp, ebp)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    // jmp [ecx*4+TABLE]. The last arm pushes before the call.
    let mut code = vec![0xff, 0x24, 0x8d];
    code.extend(TABLE.to_le_bytes());
    let mut arms = Vec::new();
    for n in 0..128 {
        let pc = CODE + code.len() as u32;
        arms.push(pc);
        ctx.memory.write::<u32>(TABLE + n * 4, pc);
        if n == 125 || n == 127 {
            code.extend([0xd9, 0xe8]); // fld1
        }
        if n >= 126 {
            let next = CODE + code.len() as u32 + 5;
            code.push(0xe8);
            code.extend((LEAF - next).to_le_bytes());
            code.extend([0xdd, 0x1f, 0xdf, 0xe0]); // fstp qword [edi]; fnstsw ax
        }
        code.push(0xc3);
    }
    for fallthrough in [false, true] {
        if fallthrough {
            // Arm 125's FLD1 now flows into arm 126, so its TOP
            // has to survive the edge through the normal locals.
            code[(arms[126] - CODE - 1) as usize] = 0x90;
        }
        ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, CODE, &arms);
        let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
        let last = arms[127];
        let f = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_jumps([(CODE, arms.clone())].into());
        let caller = front::tcfn::lower(&f).0;
        ir::verify(&caller).unwrap();
        llvm::tc_check(&caller).unwrap();
        let (ll, _) = llvm::module_tc_linked(
            &caller,
            &[(LEAF, &callee)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        );
        assert_eq!(ll.matches("!tc.bounded.switch ").count(), 1);
        let Some(m) = load_modules(
            &[
                &ll,
                &llvm::module_tc(&[&callee], &|_| None),
                &stubs(&BTreeSet::new()),
            ],
            "tc_jump_table_block_x87",
            &[CODE],
        ) else {
            return;
        };
        for (entry, limit, index, redirect, target) in [
            (CODE, 3, 0, 0, DONE),
            (CODE, 3, 125, 0, DONE),
            (CODE, 3, 126, 0, DONE),
            (CODE, 3, 127, 0, DONE),
            (last, 3, 0, 0, DONE),
            (last + 7, 3, 0, 0, DONE),
            (CODE, 3, 127, DONE - 4, DONE - 4),
            (CODE, 2, 127, 0, LEAF),
            (CODE, 0, 127, 0, LEAF),
        ] {
            unsafe { *m.limit = limit };
            assert!(!check_linked_call(&mut ctx, &m, entry, target, |ctx| {
                ctx.cpu.regs.ecx = index;
                ctx.cpu.regs.ebp = redirect;
            }));
        }
    }
}

/// A switch larger than tc's ordinary split limit. Reaching an arm in
/// the upper half must preserve flags. Calls from there still check the
/// depth bound (including an interrupt), and propagate redirected RETs.
#[test]
fn tc_jump_table_large_call() {
    check_large_dispatcher(1);
}

#[test]
fn tc_jump_table_large_inline() {
    check_large_dispatcher(8);
}

fn check_large_dispatcher(calls: u32) {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + 0x1000;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // stc; jmp [ecx*4+TABLE]. The final arms call the same leaf,
    // all other arms do adc eax,imm8; ret.
    let mut code = vec![0xf9, 0xff, 0x24, 0x8d];
    code.extend(TABLE.to_le_bytes());
    let mut arms = Vec::new();
    for n in 0..512 {
        let pc = CODE + code.len() as u32;
        arms.push(pc);
        ctx.memory.write::<u32>(TABLE + n * 4, pc);
        if n >= 512 - calls {
            code.push(0xe8);
            code.extend((LEAF - (pc + 5)).to_le_bytes());
            code.extend([0x83, 0xd7, 0, 0xc3]); // adc edi,0; ret
        } else {
            code.extend([0x83, 0xd0, n as u8, 0xc3]);
        }
    }
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    let blocks = blocks_of(&code, CODE, &arms);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_jumps([(CODE + 1, arms)].into());
    let caller = front::tcfn::lower(&f).0;
    assert!(caller.blocks.len() > 500 && !caller.split);
    ir::verify(&caller).unwrap();
    llvm::tc_check(&caller).unwrap();
    let callee = install_leaf(&mut ctx, LEAF, branchy_body(2));
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &callee)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    assert!(ll.contains("call i64 @t_2000"));
    assert_eq!(ll.contains("define internal i64 @t_2000("), calls >= 8);
    assert!(ll.contains("%primary = icmp eq i32 %pc_in, 4096"));
    let resume = ll
        .split_once("resume:\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    assert!(resume.contains("switch i32 %pc_in") && !resume.contains("label %b0 "));
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&callee], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        "tc_jump_table_large_call",
        &[CODE],
    ) else {
        return;
    };
    let last = CODE + 8 + (512 - calls) * 4;
    for (entry, limit, index, redirect, target) in [
        (CODE, 3, 0, 0, DONE),
        (CODE, 3, 510, 0, DONE),
        (CODE, 3, 511, 0, DONE),
        (CODE, 3, 511, DONE - 4, DONE - 4),
        (CODE, 2, 511, 0, LEAF),
        (CODE, 0, 511, 0, LEAF),
        // Resume directly at an arm, bypassing both the STC and the jump.
        (last - 4, 3, 0, 0, DONE),
        (last, 3, 0, DONE - 4, DONE - 4),
        (last, 0, 0, 0, LEAF),
    ] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.ecx = index;
            ctx.cpu.regs.eax = u32::MAX - 1;
            ctx.cpu.regs.edx = 3;
            ctx.cpu.regs.ebp = redirect;
        }));
    }
}

#[test]
fn tc_load_branch_chain() {
    for count in [3, 4] {
        let body = b(move |a| {
            for i in 0..count {
                let mut skip = a.create_label();
                a.mov(eax, dword_ptr(esi + 4 * i))?;
                a.cmp(eax, -1)?;
                a.je(skip)?;
                a.xor(ebx, eax)?;
                a.set_label(&mut skip)?;
            }
            a.ret()
        });
        check_ir(
            "tc_load_branch_chain",
            vec![fun("chained conditional loads", body, vec![])],
            16,
            &Hooks {
                prep: &|k, ctx| {
                    for i in 0..4 {
                        let word = if k & (1 << i) != 0 { u32::MAX } else { i + 1 };
                        ctx.memory.write::<u32>(DATA + 4 * i, word);
                    }
                },
                ..Hooks::none()
            },
            |ll| assert_eq!(ll.contains("!tc.load.branch.chain "), count == 4),
        );
    }
}

#[test]
fn tc_jump_table_bounded() {
    let labels: Labels = Rc::new(RefCell::new(Vec::new()));
    let cases = labels.clone();
    let body = b(move |a| {
        a.cmp(ecx, 64)?;
        a.jmp(dword_ptr(ecx * 4 + TABLE as i32))?;
        for i in 0..128 {
            let mut target = a.create_label();
            a.set_label(&mut target)?;
            cases.borrow_mut().push(target);
            a.mov(al, i)?;
            a.ret()?;
        }
        Ok(())
    });
    let mut f = fun("bounded dispatch", body, vec![b(|a| a.ret())]);
    f.table = Some((TABLE, labels));
    f.leaves = true;
    check_ir(
        "tc_jump_table_bounded",
        vec![f],
        130,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = k as u32 & 127;
                if k == 128 {
                    // Mutate the table after lowering. Take the actual
                    // target, preserving the CMP flags and EAX high bytes.
                    let target = ctx.memory.read::<u32>(TABLE + 127 * 4);
                    ctx.memory.write::<u32>(TABLE, target);
                } else if k == 129 {
                    // An unlisted destination must use dynamic dispatch.
                    ctx.memory.write::<u32>(TABLE + 4, CODE + SPAN);
                }
            },
            ..Hooks::none()
        },
        |ll| assert_eq!(ll.matches("!tc.bounded.switch ").count(), 1),
    );
}

#[test]
fn tc_jump_table_sparse() {
    for (count, stride, bounded) in [
        (127, 20, false),
        (128, 20, true),
        (128, 60, false), // density below 2%
        (200, 45, false), // dense enough, but too wide
        (128, 0x10_0000, false),
    ] {
        let mut code = vec![0xff, 0x24, 0x8d]; // jmp [ecx*4+TABLE]
        code.extend(TABLE.to_le_bytes());
        let arms: Vec<_> = (0..count).map(|n| CODE + 16 + n * stride).collect();
        let mut blocks = blocks_of(&code, CODE, &[]);
        for &addr in &arms {
            blocks.extend(blocks_of(&[0xc3], addr, &[]));
        }
        let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
        let f = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_jumps([(CODE, arms)].into());
        let caller = front::tcfn::lower(&f).0;
        ir::verify(&caller).unwrap();
        llvm::tc_check(&caller).unwrap();
        let ll = llvm::module_tc(&[&caller], &|_| None);
        assert_eq!(
            ll.contains("!tc.bounded.switch "),
            bounded,
            "{count}x{stride}"
        );
        if bounded {
            // A side effect confined to the default must not be hoisted.
            let mut other = caller;
            let ops = &mut other.blocks[0].ops;
            ops.insert(ops.len() - 1, ir::Op::Fence);
            ir::verify(&other).unwrap();
            assert!(!llvm::module_tc(&[&other], &|_| None).contains("!tc.bounded.switch "));
        }
    }
}

#[test]
fn tc_jump_table_flags() {
    let labels: Labels = Rc::new(RefCell::new(Vec::new()));
    let cases = labels.clone();
    let body = b(move |a| {
        let mut dflt = a.create_label();
        let mut dead = a.create_label();
        let mut live = a.create_label();
        a.cmp(eax, 1)?;
        a.ja(dflt)?;
        a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
        a.set_label(&mut live)?;
        a.adc(edx, 0)?;
        a.ret()?;
        a.set_label(&mut dead)?;
        a.xor(edx, edx)?;
        a.set_label(&mut dflt)?;
        // The guard path needs the CMP flags, the other edge needs XOR's.
        a.lahf()?;
        a.seto(dl)?;
        a.ret()?;
        cases.borrow_mut().extend([live, dead]);
        Ok(())
    });
    let mut f = fun("switch flags", body, vec![b(|a| a.ret())]);
    f.table = Some((TABLE, labels));
    f.leaves = true;
    let inputs = [0, 1, 2, 0x8000_0000, u32::MAX, 0];
    check_ir(
        "tc_jump_table_flags",
        vec![f],
        inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = inputs[k];
                if k == inputs.len() - 1 {
                    // An unrecognized target must leave with all CMP flags.
                    ctx.memory.write::<u32>(TABLE, CODE + SPAN);
                }
            },
            ..Hooks::none()
        },
        |ll| assert!(ll.contains("and i32 %b1_p8, -2246")),
    );
}

#[test]
fn tc_x87_calls() {
    let mut v = Vec::new();
    v.push(fun(
        "st live across a call; the callee's st0 result",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.call(CODE as u64 + SPAN as u64)?;
            a.faddp(st1, st0)?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![b(|a| {
            a.fld(dword_ptr(esi + 4))?;
            a.fmul(dword_ptr(esi + 8))?;
            a.ret()
        })],
    ));
    v.push(fun(
        "the callee pops st0 and sets the control word",
        b(|a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.call(CODE as u64 + 3 * SPAN as u64)?;
            a.fistp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![b(|a| {
            a.fstp(qword_ptr(edi + 8))?;
            a.mov(word_ptr(edi + 0x40), 0x0f7f)?;
            a.fldcw(word_ptr(edi + 0x40))?;
            a.fucom(st0, st0)?;
            a.ret()
        })],
    ));
    v.push(fun(
        "compare codes across a call",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.call(CODE as u64 + 5 * SPAN as u64)?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        vec![b(|a| {
            a.fnstsw(ax)?;
            a.mov(word_ptr(edi), ax)?;
            a.fld(dword_ptr(esi + 8))?;
            a.fcomp(dword_ptr(esi + 12))?;
            a.ret()
        })],
    ));
    check_ir("tc_x87_calls", v, 32, &Hooks::none(), |_| {});
}

/// sahf on the JIT's own engine (wasm) against the interpreter, from every flags/ah pairing
/// the inits give (eax's second byte), the flags it leaves read by jcc/setcc/adc.
#[test]
fn jit_sahf() {
    let cases = vec![
        case("sahf; setcc", |a| {
            a.sahf()?;
            a.setb(cl)?;
            a.sete(ch)?;
            a.setp(dl)?;
            a.sets(dh)?;
            a.seto(bl)?;
            a.ret()
        }),
        case("add; sahf; adc", |a| {
            a.add(ebx, eax)?;
            a.sahf()?;
            a.adc(ecx, 5)?;
            a.ret()
        }),
        case("fnstsw ax; sahf; jbe", |a| {
            let mut l = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.mov(ecx, 3)?;
            a.jbe(l)?;
            a.mov(ecx, 4)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
    ];
    crate::tests_exec::check(cases, true);
}

#[test]
fn tc_compare_chain() {
    let body = |case| {
        b(move |a| {
            let mut middle = a.create_label();
            let mut equal = a.create_label();
            a.cmp(ax, 1)?;
            a.std()?;
            match case {
                0 => a.jle(middle)?,
                1 => a.jge(middle)?,
                2 => a.jbe(middle)?,
                _ => a.jae(middle)?,
            }
            a.mov(ecx, 1)?;
            a.ret()?;
            a.set_label(&mut middle)?;
            match case {
                0 => a.jge(equal)?,
                1 => a.jle(equal)?,
                2 => a.jae(equal)?,
                _ => a.jbe(equal)?,
            }
            a.mov(ecx, 2)?;
            a.ret()?;
            a.set_label(&mut equal)?;
            a.mov(ecx, 3)?;
            a.ret()
        })
    };
    check_ir(
        "tc_compare_chain",
        (0..4)
            .map(|k| fun("opposite inclusive tests", body(k), vec![]))
            .collect(),
        16,
        &Hooks::none(),
        |ll| assert_eq!(ll.matches("br i1 %b0_").count(), 8),
    );
    let code = assemble(&body(0), CODE, "tc_compare_chain");
    let blocks = blocks_of(&code, CODE, &[]);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let build = || front::tcfn::form(CODE, &refs).unwrap();
    let next = blocks[0].1.last().unwrap().near_branch32();
    for f in [
        build().with_count(true),
        build().with_spins([(next, true)].into()),
    ] {
        // Do not skip the intermediate block's counters or spin checks.
        let r = front::tcfn::lower(&f).0;
        assert_eq!(
            r.blocks[0]
                .ops
                .iter()
                .filter(|op| matches!(op, ir::Op::BrIf(..)))
                .count(),
            1
        );
    }
}

#[test]
fn tc_equal_edge_flags() {
    check_ir(
        "tc_equal_edge_flags",
        vec![
            fun(
                "JE from CMP, retain DF and non-equality flags",
                b(|a| {
                    let mut done = a.create_label();
                    a.cmp(bl, 5)?;
                    a.std()?;
                    a.je(done)?;
                    a.mov(edi, eax)?;
                    a.set_label(&mut done)?;
                    a.ret()
                }),
                vec![],
            ),
            fun(
                "JNE from TEST, materialize only for fallthrough",
                b(|a| {
                    let mut other = a.create_label();
                    a.test(bx, 3)?;
                    a.jne(other)?;
                    a.ret()?;
                    a.set_label(&mut other)?;
                    a.add(eax, edx)?;
                    a.ret()
                }),
                vec![],
            ),
            fun(
                "JNE from DEC retains incoming carry",
                b(|a| {
                    let mut other = a.create_label();
                    a.cmp(eax, edx)?;
                    a.dec(ecx)?;
                    a.jne(other)?;
                    a.ret()?;
                    a.set_label(&mut other)?;
                    a.add(eax, edx)?;
                    a.ret()
                }),
                vec![],
            ),
            fun(
                "zero from ADD may have carry and overflow",
                b(|a| {
                    let mut done = a.create_label();
                    a.mov(eax, i32::MIN)?;
                    a.add(eax, eax)?;
                    a.je(done)?;
                    a.mov(edx, ebx)?;
                    a.set_label(&mut done)?;
                    a.ret()
                }),
                vec![],
            ),
        ],
        32,
        &Hooks::none(),
        |ll| {
            // A known zero produces PF and ZF on three equality edges.
            let folded = ll
                .lines()
                .filter(|s| s.contains(" = or i32 ") && s.ends_with(", 68"));
            assert_eq!(folded.count(), 3);
        },
    );
}

#[test]
fn tc_positive_logic_edge_flags() {
    let mut cases = Vec::new();
    for taken in [false, true] {
        for width in [8, 16, 32, 0] {
            cases.push(fun(
                &format!("positive test {width}, taken={taken}"),
                b(move |a| {
                    let mut arm = a.create_label();
                    let mut other = a.create_label();
                    let mut done = a.create_label();
                    a.std()?;
                    match width {
                        8 => a.test(al, al)?,
                        16 => a.test(ax, ax)?,
                        32 => a.or(eax, eax)?,
                        // JG can have SF and OF set after a signed compare.
                        _ => a.cmp(eax, i32::MIN)?,
                    }
                    if taken {
                        a.jg(arm)?;
                        a.mov(ecx, 2)?;
                        a.ret()?;
                    } else {
                        a.jle(other)?;
                    }
                    a.set_label(&mut arm)?;
                    a.mov(ecx, 1)?;
                    a.jmp(done)?;
                    a.set_label(&mut other)?;
                    a.mov(ecx, 3)?;
                    a.set_label(&mut done)?;
                    a.ret()
                }),
                vec![],
            ));
        }
    }
    let inputs = [0, 1, 3, 0x80, 0x8000, 0x8000_0000, u32::MAX];
    check_ir(
        "tc_positive_logic_edge_flags",
        cases,
        inputs.len(),
        &Hooks {
            prep: &|k, ctx| ctx.cpu.regs.eax = inputs[k],
            ..Hooks::none()
        },
        |ll| {
            let masked = ll
                .lines()
                .filter(|s| s.contains(" = and i32 ") && s.ends_with(", -193"));
            assert_eq!(masked.count(), 6);
        },
    );
}

#[test]
fn tc_partial_flags() {
    check(
        "tc_partial_flags",
        vec![
            fun(
                "carry across a loop and direction across arithmetic",
                b(|a| {
                    let mut top = a.create_label();
                    a.std()?;
                    a.mov(ecx, 3)?;
                    a.add(eax, edx)?;
                    a.set_label(&mut top)?;
                    a.adc(eax, ebx)?;
                    a.dec(ecx)?;
                    a.jnz(top)?;
                    a.setb(dl)?;
                    a.test(eax, eax)?;
                    a.ret()
                }),
                vec![],
            ),
            fun(
                "different live flags on either branch",
                b(|a| {
                    let mut taken = a.create_label();
                    a.add(eax, ebx)?;
                    a.jb(taken)?;
                    a.setp(dl)?;
                    a.test(edx, edx)?;
                    a.ret()?;
                    a.set_label(&mut taken)?;
                    a.setle(dl)?;
                    a.seto(dh)?;
                    a.test(edx, edx)?;
                    a.ret()
                }),
                vec![],
            ),
        ],
        32,
    );
}

#[test]
fn tc_dirty_registers() {
    let body = b(|a| {
        let mut top = a.create_label();
        let mut done = a.create_label();
        a.mov(ecx, 3)?;
        a.set_label(&mut top)?;
        a.test(eax, eax)?;
        a.jz(done)?;
        a.add(edx, eax)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    check_ir(
        "tc_dirty_registers",
        vec![fun("dirty register through back edge", body, vec![])],
        16,
        &Hooks::none(),
        |ll| {
            // ecx, edx, esp and flags. eax and the other inputs stay in the CPU.
            assert_eq!(ll.matches("  store i32 ").count(), 4);
        },
    );
}

#[test]
fn tc_dead_flags_loop() {
    let body = b(|a| {
        let mut top = a.create_label();
        a.mov(ecx, 3)?;
        a.set_label(&mut top)?;
        a.add(eax, 16)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    check_ir(
        "tc_dead_flags_loop",
        vec![fun("carry only needed on loop exit", body, vec![])],
        16,
        &Hooks::none(),
        |ll| {
            let flags = ll.lines().find(|l| l.contains("%b1_p8 = phi")).unwrap();
            assert!(flags.contains("[ %b1_p8,"), "{flags}");
        },
    );
}

#[test]
fn tc_byte_lookup_loop_entry() {
    for (count, enter) in [
        (None, 0),
        (Some(1), 0),
        (Some(8), 0),
        (Some(16), 0),
        (Some(16), 1),
        (Some(17), 0),
    ] {
        let body = b(move |a| {
            let mut top = a.create_label();
            if let Some(n) = count {
                a.mov(ecx, n)?;
            } else {
                a.mov(ecx, ebp)?;
            }
            a.set_label(&mut top)?;
            a.movzx(eax, byte_ptr(esi + ecx))?;
            a.mov(al, byte_ptr(ebx + eax))?;
            a.mov(byte_ptr(edi + ecx), al)?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.ret()
        });
        let mut lookup = fun("byte lookup", body, vec![]);
        lookup.enter = enter;
        check_ir(
            "tc_byte_lookup_loop_entry",
            vec![lookup],
            16,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.esi = DATA + 32;
                    ctx.cpu.regs.ebp = k as u32 + 1;
                    // Dispatch directly to the loop with a different count.
                    ctx.cpu.regs.ecx = k as u32 + 2;
                    ctx.cpu.regs.ebx = DATA;
                    // Both directions of overlap, repeated indices, and
                    // writes into the table used by later iterations.
                    ctx.cpu.regs.edi = DATA + [31, 32, 33, 0][k % 4];
                    for i in 0..64 {
                        ctx.memory.write::<u8>(DATA + i, (i as u8 ^ k as u8) & 15);
                    }
                },
                ..Hooks::none()
            },
            |ll| {
                if !matches!(count, Some(4..=16)) {
                    assert!(!ll.contains("!llvm.loop !16"));
                    return;
                }
                let (hot, fallback) = ll.split_once("define internal i64").unwrap();
                assert!(hot.contains("icmp eq i32 %pc_in"));
                assert!(!hot.contains("switch i32 %pc_in"));
                assert!(fallback.contains("switch i32 %pc_in"));
                assert_eq!(hot.matches("!llvm.loop !16").count(), 1);
                assert!(!fallback.contains("!llvm.loop !16"));
                assert!(ll.contains("llvm.loop.unroll.full"));
            },
        );
    }
}

#[test]
fn tc_conditional_move_loop_entry() {
    let body = b(|a| {
        let mut top = a.create_label();
        let mut store = a.create_label();
        a.mov(ecx, 19)?;
        a.set_label(&mut top)?;
        a.mov(eax, dword_ptr(esi))?;
        a.add(eax, ebx)?;
        a.mov(edx, dword_ptr(edi))?;
        a.cmp(eax, edx)?;
        a.jle(store)?;
        a.mov(eax, edx)?;
        a.set_label(&mut store)?;
        a.mov(dword_ptr(edi), eax)?;
        a.add(esi, 4)?;
        a.add(edi, 4)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    check_ir(
        "tc_conditional_move_loop_entry",
        vec![fun("signed minimum", body, vec![])],
        32,
        &Hooks {
            prep: &|k, ctx| {
                // Separate arrays, identical pointers, and loop-carried
                // dependencies in both directions must all remain valid.
                ctx.cpu.regs.esi = DATA + 4;
                ctx.cpu.regs.edi = DATA + [0, 4, 8, 0x80][k % 4];
            },
            ..Hooks::none()
        },
        |ll| {
            let (hot, fallback) = ll.split_once("define internal i64").unwrap();
            assert!(hot.contains("icmp eq i32 %pc_in"));
            assert!(!hot.contains("switch i32 %pc_in"));
            assert!(fallback.contains("switch i32 %pc_in"));
            assert_eq!(hot.matches("!llvm.loop !12").count(), 1);
            assert!(!fallback.contains("!llvm.loop !12"));
            assert!(ll.contains("llvm.loop.vectorize.followup_epilogue"));
        },
    );
}

#[test]
fn tc_conditional_move_reduction() {
    let body = b(|a| {
        let mut top = a.create_label();
        let mut store = a.create_label();
        a.mov(ebp, DATA + 0x100)?;
        a.set_label(&mut top)?;
        a.mov(eax, dword_ptr(esi))?;
        a.add(eax, dword_ptr(ebp))?;
        a.mov(edx, dword_ptr(edi))?;
        a.cmp(eax, edx)?;
        a.jge(store)?;
        a.mov(eax, edx)?;
        a.set_label(&mut store)?;
        a.add(esi, 4)?;
        a.add(ebp, 8)?;
        a.dec(ecx)?;
        a.mov(dword_ptr(edi), eax)?;
        a.jnz(top)?;
        a.ret()
    });
    check_ir(
        "tc_conditional_move_reduction",
        vec![fun("maximum with an invariant destination", body, vec![])],
        32,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = [1, 2, 7, 8, 9, 15, 16, 17][k / 4];
                // Separate, overlapping either input, or partially overlapping.
                ctx.cpu.regs.edi = DATA + [0x1f0, 4, 0x110, 7][k % 4];
            },
            ..Hooks::none()
        },
        |ll| {
            let (hot, fallback) = ll.split_once("define internal i64").unwrap();
            assert_eq!(hot.matches("!llvm.loop !10").count(), 1);
            assert_eq!(hot.matches("!tc.move.reduction ").count(), 1);
            assert!(!fallback.contains("!llvm.loop !10"));
            assert!(!fallback.contains("!tc.move.reduction "));
            assert!(!ll.contains("llvm.loop.vectorize.followup_epilogue"));
        },
    );
}

#[test]
fn tc_packed_loop_entry() {
    let body = b(|a| {
        let mut top = a.create_label();
        a.mov(ecx, 3)?;
        a.set_label(&mut top)?;
        a.addps(xmm0, xmmword_ptr(esi))?;
        a.add(esi, 16)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.ret()
    });
    check_target(
        "tc_packed_loop_entry",
        vec![fun("primary and alternate loop entry", body, vec![])],
        16,
        &Hooks::none(),
        cfg!(target_arch = "x86_64"),
        |ll| {
            let (hot, fallback) = ll.split_once("define internal i64").unwrap();
            assert!(hot.contains("icmp eq i32 %pc_in"));
            assert!(!hot.contains("switch i32 %pc_in"));
            assert!(fallback.contains("switch i32 %pc_in"));
            if cfg!(target_arch = "x86_64") {
                assert!(!ll.contains("llvm.loop.vectorize.followup_epilogue"));
                assert!(hot.contains("!llvm.loop !6"));
                assert!(!fallback.contains("!llvm.loop !6"));
            }
        },
    );
}

#[test]
fn tc_pure_recurrence() {
    // Vary the register allocation, signedness, base and epilogue. A third
    // case has a visible write which must rule out the transformation.
    let cases = (0..3)
        .map(|k| {
            let body = b(move |a| {
                let (index, saved) = if k == 0 { (esi, edi) } else { (edi, esi) };
                let mut rec = a.create_label();
                let mut entry = a.create_label();
                a.set_label(&mut entry)?;
                a.push(index)?;
                a.mov(index, dword_ptr(esp + 8))?;
                a.cmp(index, 2)?;
                if k == 0 {
                    a.jge(rec)?;
                    a.mov(eax, 1)?;
                } else {
                    a.jae(rec)?;
                    a.mov(eax, index)?;
                }
                a.pop(index)?;
                a.ret()?;
                a.set_label(&mut rec)?;
                a.lea(eax, ptr(index - 2))?;
                a.push(saved)?;
                a.push(eax)?;
                a.call(entry)?;
                a.dec(index)?;
                a.push(index)?;
                a.mov(saved, eax)?;
                if k == 2 {
                    a.inc(dword_ptr(DATA))?;
                }
                a.call(entry)?;
                if k == 0 {
                    a.add(esp, 8)?;
                    a.add(eax, saved)?;
                } else {
                    a.add(saved, eax)?;
                    a.add(esp, 8)?;
                    a.mov(eax, saved)?;
                }
                a.pop(saved)?;
                a.pop(index)?;
                a.ret()
            });
            fun(&format!("recurrence {k}"), body, vec![])
        })
        .collect::<Vec<_>>();
    let bytes = assemble(&cases[0].body, CODE, "split recursion");
    let blocks = blocks_of(&bytes, CODE, &[]);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let formed = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_siblings(Default::default());
    let (chunk, _) = front::tcfn::lower(&formed);
    let resolver = |t| Some(format!("tcc_{t:x}"));
    assert!(chunk.split);
    assert!(!llvm::module_tc(&[&chunk], &resolver).contains("@tcir_recursion_room"));
    check_ir(
        "tc_pure_recurrence",
        cases,
        15,
        &Hooks {
            prep: &|k, ctx| {
                let n = k.min(12) as u32;
                // Insufficient depth or a page crossing takes the ordinary calls.
                ctx.depth = if k == 13 { u32::MAX } else { 0 };
                let stack_at = if k == 14 { STACK + 32 } else { STACK };
                ctx.cpu.regs.esp = stack_at;
                ctx.memory.write::<u32>(stack_at, DONE);
                ctx.memory.write::<u32>(stack_at + 4, n);
            },
            ..Hooks::none()
        },
        |ll| assert_eq!(ll.matches("call i32 @tcir_recursion_room(").count(), 2),
    );
}

#[test]
fn tc_recursive_decision_tree() {
    let _serial = crate::tests_exec::serial();
    let body = b(|a| {
        let mut entry = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut entry)?;
        for i in 0..8 {
            a.cmp(ecx, i)?;
            a.je(done)?;
        }
        a.dec(ecx)?;
        a.call(entry)?;
        a.inc(eax)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let mut r = lower_leaf(CODE, body);
    assert!(r.blocks.len() > 8);
    let emit = |r: &ir::Region| {
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let by_pc = [(CODE, r)].into();
        llvm::module_tc_linked(r, &by_pc, &resolve, &Default::default()).0
    };
    let ll = emit(&r);
    assert!(ll.contains("%active = alloca"));
    assert!(ll.contains("switch i32 %pc_in"));
    r.split = true;
    assert!(!emit(&r).contains("%active = alloca"));
    let Some(m) = load(
        &ll,
        &stubs(&[CODE].into()),
        "tc_recursive_decision_tree",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for n in [0u32, 3, 7, 8, 31] {
        ctx.cpu.regs.ecx = n;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(
            (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (DONE, n.saturating_sub(7), STACK + 4)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (0, false));
    }
}

/// Short alternative entries reach a shared x87 tail. A jump to a
/// sibling's private entry or an earlier part of its tail is still a
/// miss for the current function.
#[test]
fn tc_shared_tail_entries() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let starts = [CODE, CODE + 8, CODE + 16];
    let first = CODE + 32;
    let mut suffix = [0xeb, 0].repeat(18); // jumps to successive common blocks
    // fld dword [esi]; fmul dword [esi+4]; fstp qword [edi]; ret
    suffix.extend([0xd9, 0x06, 0xd8, 0x4e, 4, 0xdd, 0x1f, 0xc3]);
    let mut regions = Vec::new();
    for (i, &pc) in starts.iter().enumerate() {
        let target = first + 2 * i as u32;
        // mov eax, i; jmp target
        let head = [0xb8, i as u8, 0, 0, 0, 0xeb, (target - pc - 7) as u8];
        ctx.memory.bytes[pc as usize..][..head.len()].copy_from_slice(&head);
        let mut blocks = blocks_of(&head, pc, &[]);
        blocks.extend(blocks_of(&suffix[2 * i..], target, &[]));
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        regions.push(front::tcfn::lower(&f).0);
    }
    ctx.memory.bytes[first as usize..][..suffix.len()].copy_from_slice(&suffix);
    let generate = |rs: &[ir::Region]| {
        let by_pc = rs.iter().map(|r| (r.pc, r)).collect();
        let plan = llvm::Indirect::new(rs, &[], |_| true);
        rs.iter()
            .map(|r| llvm::module_tc_linked(r, &by_pc, &|_| None, &plan).0)
            .collect::<Vec<_>>()
    };
    let ll = generate(&regions);
    let stubs = stubs(&Default::default());
    let mut modules: Vec<_> = ll.iter().map(String::as_str).collect();
    modules.push(&stubs);
    let Some(m) = load_modules(&modules, "shared_tail", &starts) else {
        return;
    };
    let mem = ctx.memory.base_ptr();
    let cpu = std::ptr::addr_of_mut!(ctx.cpu).cast();
    for (i, &pc) in starts.iter().enumerate() {
        for entry in [
            pc,
            first + 2 * i as u32,
            first + 36,
            starts[(i + 1) % 3],
            first,
        ] {
            for k in 0..8 {
                init(&mut ctx, k);
                let unchanged = out(&ctx, entry);
                let got = unsafe { m.fns[i](cpu, mem, entry) };
                if !regions[i].entries.iter().any(|e| e.0 == entry) {
                    assert_eq!(got, (u64::from(ir::EXIT_ENTRY) << 32) | u64::from(entry));
                    assert!(diff(&out(&ctx, entry), &unchanged, ARITH).is_empty());
                    continue;
                }
                assert_eq!(got >> 32, u64::from(ir::EXIT_RET));
                let compiled = out(&ctx, got as u32);
                init(&mut ctx, k);
                let ret = interp(&mut ctx, entry, 100).unwrap();
                let changes = diff(&compiled, &out(&ctx, ret), ARITH);
                assert!(changes.is_empty(), "{pc:x}/{entry:x} k={k}: {changes:?}");
            }
        }
    }
}

#[test]
fn tc_recursive_stack_guard() {
    let _serial = crate::tests_exec::serial();
    let r = lower_leaf(
        CODE,
        b(|a| {
            let mut entry = a.create_label();
            a.set_label(&mut entry)?;
            for i in 1..=8 {
                a.mov(dword_ptr(esp - i * 4), ecx)?;
            }
            a.inc(ecx)?;
            a.call(entry)?;
            a.ret()
        }),
    );
    assert_eq!(r.blocks.len(), 2);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let by_pc = [(CODE, &r)].into();
    let ll = llvm::module_tc_linked(&r, &by_pc, &resolve, &Default::default()).0;
    assert!(ll.contains("%active = alloca"));
    // A failed displacement check in a nested frame must not jump to
    // the multi-entry body, which has no knowledge of the pending depth.
    assert!(!ll.contains("b0_wrap:"));
    let Some(m) = load(
        &ll,
        &stubs(&[CODE].into()),
        "tc_recursive_stack_guard",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    unsafe { *m.limit = 2 };
    ctx.cpu.regs.esp = STACK;
    let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
    assert_eq!((pc, ctx.depth, ctx.unwinding), (CODE, 0, true));
    assert_eq!((ctx.cpu.regs.ecx, ctx.cpu.regs.esp), (3, STACK - 12));
    assert_eq!(ctx.memory.read::<u32>(STACK - 40), 2);
}

#[test]
fn tc_single_site_recursion() {
    let _serial = crate::tests_exec::serial();
    let body = b(|a| {
        let mut entry = a.create_label();
        let mut again = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut entry)?;
        a.test(ecx, ecx)?;
        a.jnz(again)?;
        a.test(edx, edx)?;
        a.jz(done)?;
        a.mov(dword_ptr(esp), edx)?;
        a.set_label(&mut done)?;
        a.ret()?;
        a.set_label(&mut again)?;
        a.dec(ecx)?;
        a.stc()?;
        a.call(entry)?;
        a.inc(eax)?;
        a.ret()
    });
    let code = assemble(&body, CODE, "tc_single_site_recursion");
    let blocks = blocks_of(&code, CODE, &[]);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let r = front::tcfn::lower(&front::tcfn::form(CODE, &refs).unwrap()).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let by_pc = [(CODE, &r)].into();
    let (ll, _) = llvm::module_tc_linked(&r, &by_pc, &resolve, &Default::default());
    assert!(ll.contains("%active = alloca"));
    let (fallback, _) = llvm::module_tc_linked(&r, &by_pc, &|_| None, &Default::default());
    assert!(!fallback.contains("%active = alloca"));
    let Some(m) = load(
        &ll,
        &stubs(&[CODE].into()),
        "tc_single_site_recursion",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let next = r
        .blocks
        .iter()
        .find_map(|b| match b.ops.last()? {
            ir::Op::Call(c) => Some(c.exit.next),
            _ => None,
        })
        .unwrap();
    for (depth, redirect, pc, result, expected_sp) in [
        (2, 0, DONE, 23, STACK + 4),
        (2, DATA, DATA, 0, STACK - 88),
        (u32::MAX - 2, 0, CODE, 0, STACK - 12),
    ] {
        ctx.depth = depth;
        ctx.unwinding = false;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.ecx = 23;
        ctx.cpu.regs.edx = redirect;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let target = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(
            (target, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (pc, result, expected_sp)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (depth, pc != DONE));
        if pc == CODE {
            assert_eq!(ctx.cpu.regs.ecx, 20);
            assert_ne!(ctx.cpu.flags.bits() & 1, 0);
        }
        for n in 1..=if pc == CODE { 3 } else { 23 } {
            let value = if n == 23 && redirect != 0 {
                redirect
            } else {
                next
            };
            assert_eq!(ctx.memory.read::<u32>(STACK - 4 * n), value);
        }
    }
}

/// Folding a recursive call must keep the direct helper's depth check.
/// A helper that skips its own caller can resume an older activation.
#[test]
fn tc_recursive_leaf_redirect() {
    const HELPER: u32 = CODE + SPAN;
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        let mut entry = a.create_label();
        let mut base = a.create_label();
        a.set_label(&mut entry)?;
        // Exercise a decision tree beyond the usual 24-block
        // primary-entry threshold. Keep each branch small enough
        // to stay within the operation budget.
        a.test(ecx, ecx)?;
        for _ in 0..22 {
            a.jecxz(base)?;
        }
        a.test(ecx, ecx)?;
        a.jz(base)?;
        a.dec(ecx)?;
        a.call(entry)?;
        a.adc(eax, 2)?;
        a.ret()?;
        a.set_label(&mut base)?;
        a.stc()?;
        a.call(HELPER as u64)?;
        a.adc(eax, 1)?;
        a.ret()
    });
    let helper = b(|a| {
        let mut normal = a.create_label();
        a.test(edx, edx)?;
        a.jz(normal)?;
        a.add(esp, 4)?;
        a.mov(dword_ptr(esp), edx)?;
        a.set_label(&mut normal)?;
        a.stc()?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (HELPER, &helper)] {
        for (k, byte) in assemble(body, pc, "tc_recursive_leaf_redirect")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    let regions = [lower_leaf(CODE, caller), lower_leaf(HELPER, helper)];
    let r = &regions[0];
    assert!((25..=32).contains(&r.blocks.len()));
    let next = r
        .blocks
        .iter()
        .find_map(|b| match b.ops.last()? {
            ir::Op::Call(c) if matches!(b.ops[c.exit.pc as usize], ir::Op::Const(CODE)) => {
                Some(c.exit.next)
            }
            _ => None,
        })
        .unwrap();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let links = llvm::Indirect::new(&regions, &[], |_| true);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let ll = llvm::module_tc_linked(r, &by_pc, &resolve, &links).0;
    assert!(ll.contains("%active = alloca") && ll.contains("ancestor = icmp eq i32"));
    let missing = llvm::module_tc_linked(r, &[(CODE, r)].into(), &resolve, &links).0;
    assert!(!missing.contains("%active = alloca"));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_recursive_leaf_redirect",
        &[CODE],
    ) else {
        return;
    };
    for n in [1u32, 4, 16] {
        for (redirect, target) in [(0, DONE), (next, DONE), (DATA, DATA), (0, HELPER)] {
            let reset = |ctx: &mut Context| {
                init(ctx, 0);
                ctx.depth = 3;
                ctx.unwinding = false;
                ctx.cpu.regs.ecx = n;
                ctx.cpu.regs.edx = redirect;
            };
            reset(&mut ctx);
            unsafe {
                *m.limit = if target == HELPER {
                    ctx.depth + n
                } else {
                    u32::MAX
                }
            };
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!(
                (pc, ctx.depth, ctx.unwinding),
                (target, 3, redirect != 0 || target == HELPER)
            );
            let got = out(&ctx, pc);
            reset(&mut ctx);
            let ret = interp_until(&mut ctx, CODE, 10_000, Some(target)).unwrap();
            let bad = diff(&got, &out(&ctx, ret), !runtime::Flags::AF.bits());
            assert!(
                bad.is_empty(),
                "n={n}, redirect={redirect:x}, target={target:x}, {bad:?}"
            );
        }
    }
}

#[test]
fn tc_recursive_continuations_vs_interpreter() {
    let _serial = crate::tests_exec::serial();
    for (sites, live) in [
        (5, false),
        (2, true),
        (2, false),
        (3, true),
        (3, false),
        (4, true),
        (4, false),
    ] {
        // Exercise the absolute-depth form as well as relative indexing.
        let repeated = sites == 2 && !live;
        let body = b(move |a| {
            let mut entry = a.create_label();
            let mut base = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut entry)?;
            a.test(ecx, ecx)?;
            a.jz(base)?;
            a.dec(ecx)?;
            a.mov(esi, ecx)?;
            a.and(esi, if sites > 4 { 7 } else { 3 })?;
            for site in 0..sites {
                let mut next = a.create_label();
                if site + 1 < sites {
                    a.cmp(esi, site)?;
                    a.jne(next)?;
                }
                let mut repeat = a.create_label();
                if repeated {
                    a.nop()?;
                    a.set_label(&mut repeat)?;
                }
                a.call(entry)?;
                if live {
                    a.adc(eax, 1 << site)?;
                } else {
                    a.add(eax, 1 << site)?;
                }
                if repeated {
                    a.dec(edi)?;
                    a.jz(repeat)?;
                }
                a.ret()?;
                if site + 1 < sites {
                    a.set_label(&mut next)?;
                }
            }
            a.set_label(&mut base)?;
            // Pop directly to an older continuation, or replace the
            // immediate return PC with an address outside the function.
            a.add(esp, edx)?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            if !repeated {
                a.stc()?;
            }
            a.ret()
        });
        let code = assemble(&body, CODE, "tc_recursive_continuations");
        let r = lower_leaf(CODE, body);
        let count = r
            .blocks
            .iter()
            .filter(|b| matches!(b.ops.last(), Some(ir::Op::Call(_))))
            .count();
        assert_eq!(count, sites as usize);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let links = llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
        let ll = llvm::module_tc_linked(&r, &[(CODE, &r)].into(), &resolve, &links).0;
        if sites > 4 {
            assert!(!ll.contains("%continuations = alloca"));
            continue;
        }
        assert!(ll.contains("%continuations = alloca"));
        assert_eq!(ll.contains("store i32 %outer, ptr %active"), repeated);
        assert_eq!(ll.contains("quick = and i1"), !live);
        if repeated {
            // Both recursive arms compute flags. The base RET takes its
            // flags unchanged from its incoming edge.
            assert_eq!(ll.matches("quick = and i1").count(), sites as usize + 1);
        }
        assert_eq!(ll.contains("popped = sub nuw i32"), !live);
        let name = format!("tc_recursive_continuations_{sites}_{live}");
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), &name, &[CODE]) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        for (k, &byte) in code.iter().enumerate() {
            ctx.memory.write::<u8>(CODE + k as u32, byte);
        }
        // At 65 calls even a one-frame redirect crosses a chunk boundary.
        for depth in [0u32, 1, 2, 3, 4, 63, 64, 65, 66, 127, 128] {
            let skips = 0..=(sites as u32 - 1).min(depth.saturating_sub(1));
            for (skip, target) in skips.map(|n| (n, DONE)).chain([(0, DATA)]) {
                let reset = |ctx: &mut Context| {
                    init(ctx, 0);
                    ctx.unwinding = false;
                    ctx.depth = 2;
                    ctx.cpu.regs.eax = u32::MAX - 3;
                    ctx.cpu.regs.ecx = depth;
                    ctx.cpu.regs.edx = skip * 4;
                    // Repeat once on a normal return, not on redirects.
                    ctx.cpu.regs.edi = u32::from(skip == 0 && target == DONE);
                    ctx.cpu.regs.ebx = if target == DONE { 0 } else { target };
                };
                reset(&mut ctx);
                let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                let got = out(&ctx, pc);
                let unwind = depth > 0 && (skip != 0 || target != DONE);
                assert_eq!((ctx.depth, ctx.unwinding), (2, unwind));
                reset(&mut ctx);
                // A stack adjustment can bypass nested RETs. Stop at
                // the target even if the interpreter still counts them.
                let ret = interp_until(&mut ctx, CODE, 10_000, Some(target)).unwrap();
                assert_eq!(ret, target);
                let bad = diff(&got, &out(&ctx, ret), !runtime::Flags::AF.bits());
                assert!(
                    bad.is_empty(),
                    "{name}: depth {depth}, skip {skip}, target {target:x}, {bad:?}"
                );
            }
        }
    }
}

#[test]
fn tc_multiple_site_recursion() {
    let _serial = crate::tests_exec::serial();
    for (dead, repeated) in [(false, false), (true, false), (true, true)] {
        check_recursive_returns(dead, repeated);
    }
}

fn check_recursive_returns(dead: bool, repeated: bool) {
    let mut r = lower_leaf(
        CODE,
        b(move |a| {
            let mut entry = a.create_label();
            let mut even = a.create_label();
            let mut base = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut entry)?;
            a.test(ecx, ecx)?;
            a.jz(base)?;
            a.dec(ecx)?;
            a.test(ecx, 1)?;
            a.jz(even)?;
            a.stc()?;
            let mut repeat = a.create_label();
            if repeated {
                a.set_label(&mut repeat)?;
            }
            a.call(entry)?;
            if dead {
                a.add(eax, 17)?;
            } else {
                a.adc(eax, 17)?;
            }
            if repeated {
                a.dec(edi)?;
                a.jz(repeat)?;
            }
            a.ret()?;
            a.set_label(&mut even)?;
            a.clc()?;
            a.call(entry)?;
            if dead {
                a.add(eax, 3)?;
            } else {
                a.adc(eax, 3)?;
            }
            a.ret()?;
            a.set_label(&mut base)?;
            a.test(edx, edx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), edx)?;
            a.set_label(&mut done)?;
            a.stc()?;
            a.ret()
        }),
    );
    let sites: Vec<_> = r
        .blocks
        .iter()
        .filter_map(|b| match b.ops.last()? {
            ir::Op::Call(c) => Some(c.exit.next),
            _ => None,
        })
        .collect();
    assert_eq!(sites.len(), 2);
    let emit = |r: &ir::Region| {
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let links = llvm::Indirect::new(std::slice::from_ref(r), &[], |_| true);
        llvm::module_tc_linked(r, &[(CODE, r)].into(), &resolve, &links).0
    };
    let fast = emit(&r);
    assert!(fast.contains("%continuations = alloca"));
    assert_eq!(fast.contains("quick = and i1"), dead);
    assert_eq!(fast.contains("store i32 0, ptr %active"), !repeated);
    assert_eq!(
        fast.contains("%chunk_depth = add nuw i32 %outer, %chunk_size"),
        !repeated
    );
    // The return PC must uniquely identify the pending continuation.
    let mut duplicate = r.clone();
    for b in &mut duplicate.blocks {
        if let Some(ir::Op::Call(c)) = b.ops.last_mut() {
            c.exit.next = sites[0];
        }
    }
    assert!(!emit(&duplicate).contains("%continuations = alloca"));
    // Without resume entries, no primary clone is made and every self
    // call takes a real frame. Compare both paths on identical input.
    r.entries.retain(|&(pc, _)| pc == CODE);
    let normal = emit(&r);
    assert!(!normal.contains("%active = alloca"));
    let glue = stubs(&BTreeSet::new());
    let Some(a) = load(&fast, &glue, "tc_multiple_site_recursion", &[CODE]) else {
        return;
    };
    let Some(b) = load(&normal, &glue, "tc_real_frames", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // A redirected RET can target a continuation still pending in an
    // older frame, including one in the preceding native chunk.
    for n in [0, 1, 2, 3, 63, 64, 65, 66, 127] {
        for redirect in [0, DATA, sites[0], sites[1]] {
            for (depth, limit) in [
                (2, 0),
                (2, 65),
                (2, 66),
                (2, u32::MAX),
                // Offset zero and both sides of a chunk boundary. At
                // the u32 limit a further child must be refused.
                (0, 64),
                (u32::MAX - 63, u32::MAX),
                (u32::MAX - 64, u32::MAX),
                (u32::MAX - 65, u32::MAX),
                (u32::MAX, u32::MAX),
            ] {
                let mut run = |m: &Loaded| {
                    init(&mut ctx, 0);
                    unsafe { *m.limit = limit };
                    ctx.depth = depth;
                    ctx.unwinding = false;
                    ctx.cpu.regs.eax = u32::MAX - 3;
                    ctx.cpu.regs.ecx = n;
                    ctx.cpu.regs.edx = redirect;
                    ctx.cpu.regs.edi = u32::from(redirect == 0);
                    let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                    (ctx.depth, ctx.unwinding, out(&ctx, pc))
                };
                assert_eq!(
                    run(&a),
                    run(&b),
                    "{n} frames, RET {redirect:x}, depth {depth}, limit {limit}"
                );
            }
        }
    }
}

#[test]
fn tc_tail_countdown() {
    let cases = (0..5)
        .map(|case| {
            let body = b(move |a| {
                let mut enter = a.create_label();
                let mut more = a.create_label();
                let mut recurse = a.create_label();
                a.set_label(&mut enter)?;
                a.mov(eax, dword_ptr(esp + 4))?;
                a.test(eax, eax)?;
                a.jnz(more)?;
                a.mov(eax, 17)?;
                a.ret()?;
                a.set_label(&mut more)?;
                if case != 0 {
                    a.dec(eax)?;
                    a.test(eax, eax)?;
                    a.jnz(recurse)?;
                    a.mov(eax, 31)?;
                    a.ret()?;
                    a.set_label(&mut recurse)?;
                }
                if case == 4 {
                    // The replayed block must also see the adjusted argument
                    // through memory, even when it ignores incoming EAX.
                    a.mov(eax, dword_ptr(esp + 4))?;
                    a.sub(eax, 2)?;
                } else {
                    a.dec(eax)?;
                }
                if case == 2 {
                    a.inc(dword_ptr(DATA))?;
                }
                a.push(eax)?;
                a.call(enter)?;
                a.add(esp, 4)?;
                if case == 3 {
                    a.inc(eax)?;
                }
                a.ret()
            });
            fun(&format!("countdown {case}"), body, vec![])
        })
        .collect();
    check_ir(
        "tc_tail_countdown",
        cases,
        18,
        &Hooks {
            prep: &|k, ctx| {
                let n = k.min(15) as u32;
                // The last two cases take the depth fallback and a partial page.
                ctx.depth = if k == 16 { u32::MAX - 2 } else { 0 };
                let esp0 = if k == 17 { STACK + 32 } else { STACK };
                ctx.cpu.regs.esp = esp0;
                ctx.memory.write::<u32>(esp0, DONE);
                ctx.memory.write::<u32>(esp0 + 4, n);
            },
            ..Hooks::none()
        },
        |ll| assert_eq!(ll.matches("call i32 @tcir_call_skipped(").count(), 3),
    );
}

#[test]
fn tc_overlapping_jump_tables() {
    let labels: Labels = Rc::new(RefCell::new(Vec::new()));
    let cases = labels.clone();
    let body = b(move |a| {
        let mut top = a.create_label();
        let mut other = a.create_label();
        let mut x = a.create_label();
        let mut y = a.create_label();
        a.fld1()?;
        a.set_label(&mut top)?;
        a.fadd(dword_ptr(esi))?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.mov(eax, ebx)?;
        a.and(eax, 1)?;
        a.test(ebx, 2)?;
        a.jnz(other)?;
        a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
        a.set_label(&mut x)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()?;
        a.set_label(&mut other)?;
        a.fld1()?;
        a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
        a.set_label(&mut y)?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()?;
        cases.borrow_mut().extend([x, y]);
        Ok(())
    });
    let mut f = fun("both target sets at two x87 depths", body, vec![]);
    f.table = Some((TABLE, labels));
    check_ir(
        "tc_overlapping_jump_tables",
        vec![f],
        8,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.fpu.st_top = 8;
            },
            ..Hooks::none()
        },
        |_| {},
    );
}

#[test]
fn tc_x87_recurrence() {
    // Control words with PC = 24: the default force (tests_exec::pc_scope), whatever other tests set.
    let _pc = crate::tests_exec::pc_scope(false);
    let cases = (0..3)
        .map(|variant| {
            let body = b(move |a| {
                let mut entry = a.create_label();
                let mut rec = a.create_label();
                a.set_label(&mut entry)?;
                a.fld(qword_ptr(esp + 4))?;
                a.sub(esp, 8)?;
                a.fcomp(qword_ptr(DATA + 8))?;
                a.fnstsw(ax)?;
                a.test(ah, 5)?;
                if variant == 1 {
                    a.mov(edx, eax)?;
                }
                a.jp(rec)?;
                a.fld(qword_ptr(DATA))?;
                a.add(esp, 8)?;
                a.ret()?;
                a.set_label(&mut rec)?;
                a.fld(qword_ptr(esp + 12))?;
                a.sub(esp, 8)?;
                a.fsub(qword_ptr(DATA + 8))?;
                a.fstp(qword_ptr(esp))?;
                a.call(entry)?;
                a.fstp(qword_ptr(esp + 8))?;
                if variant == 2 {
                    a.inc(dword_ptr(DATA + 16))?;
                }
                a.fld(qword_ptr(esp + 20))?;
                a.fsub(qword_ptr(DATA))?;
                a.fstp(qword_ptr(esp))?;
                a.call(entry)?;
                a.fadd(qword_ptr(esp + 8))?;
                a.add(esp, 8)?;
                a.add(esp, 8)?;
                a.ret()
            });
            fun(&format!("x87 recurrence {variant}"), body, vec![])
        })
        .collect();
    check_ir(
        "tc_x87_recurrence",
        cases,
        12,
        &Hooks {
            prep: &|k, ctx| {
                let stack_at = if k == 11 { STACK + 20 } else { STACK - 16 };
                ctx.cpu.regs.esp = stack_at;
                ctx.cpu.fpu.st_top = if k == 10 { 7 } else { 8 };
                ctx.cpu.fpu.control = if k == 9 { 0x087f } else { 0x027f };
                ctx.memory.write::<u32>(stack_at, DONE);
                ctx.memory
                    .write::<f64>(stack_at + 4, if k == 8 { 6.25 } else { k as f64 });
                ctx.memory.write::<f64>(DATA, if k == 7 { 1.5 } else { 1. });
                ctx.memory.write::<f64>(DATA + 8, 2.);
            },
            ..Hooks::none()
        },
        |_| {},
    );
}

pub(crate) fn lower_leaf(pc: u32, body: Asm) -> ir::Region {
    lower_leaf_code(pc, &assemble(&body, pc, "tc_inline_leaf"))
}

fn lower_leaf_code(pc: u32, code: &[u8]) -> ir::Region {
    let blocks = blocks_of(code, pc, &[]);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let f = front::tcfn::form(pc, &refs).unwrap();
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    r
}

#[cfg(target_arch = "x86_64")]
#[test]
fn tc_simd_cvt_saturating_use() {
    let _serial = crate::tests_exec::serial();
    use ir::{Bin, Exit, Op, Target};
    // A valid region can observe both the saturating intermediate and
    // the x86 result. The range select must not affect either other use.
    for near in [false, true] {
        let mut ops: Vec<_> = (0..ir::NP as u32).map(Op::Param).collect();
        let t = ops.len() as u32;
        ops.extend([
            if near {
                Op::F32ToI32Near(0)
            } else {
                Op::F32ToI32(0)
            },
            Op::Const(0x7fff_ffff),
            Op::Bin(Bin::And, 0, t + 1),
            Op::Const(0x4f00_0000),
            Op::Bin(Bin::LtU, t + 2, t + 3),
            Op::Const(0x8000_0000),
            Op::Select(t + 4, t, t + 5),
            Op::Const(DONE),
        ]);
        let mut state = std::array::from_fn(|k| k as u32);
        state[1] = t;
        state[2] = t + 6;
        ops.push(Op::Br(Target::Out(Exit {
            kind: ir::EXIT_RET,
            at: CODE,
            count: 1,
            pc: t + 7,
            frame: 0,
            next: 0,
            flags: u32::MAX,
            incomplete: false,
            state,
        })));
        let r = ir::Region {
            pc: CODE,
            blocks: vec![ir::Block { pc: CODE, ops }],
            frames: vec![vec![]],
            entries: vec![(CODE, 0)],
            ..Default::default()
        };
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        let ll = llvm::module_tc_target(&[&r], &|_| None, true);
        assert!(!ll.contains("call i32 @llvm.x86.sse.cvt"));
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_simd_cvt_saturating_use",
            &[CODE],
        ) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        for v in [
            f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            2147483648.0,
            -2147483648.0,
            1.5,
            -2.5,
        ] {
            ctx.cpu.regs.eax = v.to_bits();
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            let sat = if near { v.round_ties_even() } else { v } as i32;
            let x86 = if v.abs() < 2147483648.0 {
                sat
            } else {
                i32::MIN
            };
            assert_eq!(
                (pc, ctx.cpu.regs.ecx, ctx.cpu.regs.edx),
                (DONE, sat as u32, x86 as u32)
            );
        }
    }
}

#[test]
fn tc_recursive_loop_helper() {
    let _serial = crate::tests_exec::serial();
    for checks in [4, 7, 8, 9] {
        check_recursive_loop_helper(checks);
    }
}

fn check_recursive_loop_helper(checks: i32) {
    const HELPER: u32 = CODE + SPAN;

    let caller = b(|a| {
        let mut entry = a.create_label();
        let mut again = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut entry)?;
        a.test(ecx, ecx)?;
        a.je(done)?;
        a.mov(ebx, 2)?;
        a.set_label(&mut again)?;
        a.call(HELPER as u64)?;
        a.dec(ebx)?;
        a.jnz(again)?;
        a.dec(ecx)?;
        a.call(entry)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let helper = b(move |a| {
        let mut hit = a.create_label();
        if checks == 7 {
            a.fld1()?;
        }
        for i in 0..checks {
            a.cmp(eax, i)?;
            a.je(hit)?;
        }
        a.add(eax, 1)?;
        a.ret()?;
        a.set_label(&mut hit)?;
        a.add(eax, 3)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (HELPER, &helper)] {
        for (k, byte) in assemble(body, pc, "tc_recursive_loop_helper")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    let regions = [lower_leaf(CODE, caller), lower_leaf(HELPER, helper)];
    assert_eq!(regions[1].blocks.len(), checks as usize + 2);
    if checks == 7 || checks > 8 {
        assert!(!llvm::tc_return_leaf(&regions[1]));
        return;
    }
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let links = llvm::Indirect::new(&regions, &[], |_| true);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let ll = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &links).0;
    assert!(ll.contains("define internal i64 @t_1200("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_recursive_loop_helper",
        &[CODE],
    ) else {
        return;
    };
    for k in 0..16 {
        init(&mut ctx, k);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        let got = out(&ctx, pc);
        assert_eq!((ctx.depth, ctx.unwinding), (0, false));
        init(&mut ctx, k);
        let ret = interp(&mut ctx, CODE, 10_000).unwrap();
        let bad = diff(&got, &out(&ctx, ret), !0);
        assert!(bad.is_empty(), "case {k}: {bad:?}");
    }
    unsafe { *m.limit = 0 };
    init(&mut ctx, 0);
    let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
    assert_eq!((pc, ctx.cpu.regs.esp), (HELPER, STACK - 4));
    assert_eq!((ctx.depth, ctx.unwinding), (0, true));
}

#[test]
fn tc_inline_byte_transfer() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let caller = || {
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.sub(esp, 16)?;
            a.push(dword_ptr(esi + 4))?;
            a.push(dword_ptr(esi))?;
            a.call(LEAF as u64)?;
            a.add(esp, 24)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        })
    };
    let leaf = |stores: i32| {
        b(move |a| {
            a.fld(qword_ptr(esp + 4))?;
            a.fstp(qword_ptr(esp + 4))?;
            for i in 0..stores {
                if stores == 16 {
                    let lane = 7 - i / 2;
                    a.mov(edx, dword_ptr(esp + 4 + (lane & 4)))?;
                    if lane & 3 != 0 {
                        a.shr(edx, (lane & 3) * 8)?;
                    }
                } else {
                    a.mov(dl, byte_ptr(esp + 11 - i))?;
                    a.and(dl, 0x3f)?;
                    a.add(dl, -17)?;
                }
                a.xor(dl, 0x5a)?;
                a.mov(byte_ptr(edi + ebx + i), dl)?;
            }
            a.ret()
        })
    };
    for width in [8, 16] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        for (pc, body) in [(CODE, &caller()), (LEAF, &leaf(width))] {
            for (k, byte) in assemble(body, pc, "tc_inline_byte_transfer")
                .into_iter()
                .enumerate()
            {
                ctx.memory.write::<u8>(pc + k as u32, byte);
            }
        }
        let caller = lower_leaf(CODE, caller());
        let r = lower_leaf(LEAF, leaf(width));
        let ll = llvm::module_tc_linked(
            &caller,
            &[(LEAF, &r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0;
        let Some(m) = load_modules(
            &[
                &ll,
                &llvm::module_tc(&[&r], &|_| None),
                &stubs(&BTreeSet::new()),
            ],
            "tc_inline_byte_transfer",
            &[CODE],
        ) else {
            return;
        };
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            for top in [8, 1, 0] {
                for (stack_at, dst) in [
                    (STACK, DATA + 0x100),
                    (STACK, STACK - 24),
                    (STACK, STACK - 23),
                    (STACK, STACK - 16),
                    (STACK, u32::MAX - 4), // crosses the guest address limit
                    (STACK - 64, STACK - 12),
                    (STACK + 20, DATA + 0x100),
                ] {
                    // Bytewise copies compare finite inputs. FLD can quiet a signaling NaN.
                    for bits in [(-0.0f64).to_bits(), 0x3ff0_0123_4567_89ab] {
                        let reset = |ctx: &mut Context| {
                            init(ctx, 0);
                            ctx.cpu.fpu.st_top = top;
                            ctx.cpu.fpu.control = 0x0f7f;
                            ctx.cpu.regs.esp = stack_at;
                            ctx.memory.write::<u32>(stack_at, DONE);
                            ctx.cpu.regs.ecx = 2;
                            ctx.cpu.regs.edi = dst.wrapping_add(8);
                            ctx.cpu.regs.ebx = (-8i32) as u32;
                            ctx.memory.write::<u64>(DATA, bits);
                        };
                        reset(&mut ctx);
                        assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), DONE);
                        let saved: Vec<_> = (0..width as u32)
                            .map(|i| ctx.memory.read::<u8>(dst.wrapping_add(i)))
                            .collect();
                        let got = out(&ctx, DONE);
                        reset(&mut ctx);
                        assert_eq!(
                            interp_until(&mut ctx, CODE, 1000, Some(DONE)).unwrap(),
                            DONE
                        );
                        for (i, b) in saved.iter().enumerate() {
                            assert_eq!(*b, ctx.memory.read::<u8>(dst.wrapping_add(i as u32)));
                        }
                        let bad = diff(&got, &out(&ctx, DONE), !0);
                        assert!(bad.is_empty(), "{parallel} {top} {dst:x} {bits:x}: {bad:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn tc_inline_leaf() {
    let _serial = crate::tests_exec::serial();
    let lower = lower_leaf;
    const LEAF: u32 = CODE + SPAN;
    let caller = lower(
        CODE,
        b(|a| {
            a.stc()?;
            a.call(LEAF as u64)?;
            a.stc()?;
            a.call(LEAF as u64)?;
            a.ret()
        }),
    );
    let leaf = lower(
        LEAF,
        b(|a| {
            let mut back = a.create_label();
            // A primary entry starts with empty flags even after STC.
            a.adc(eax, 1)?;
            a.fild(dword_ptr(DATA))?;
            a.fistp(dword_ptr(DATA + 4))?;
            a.test(ebx, ebx)?;
            a.jz(back)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut back)?;
            a.ret()
        }),
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let repeated = lower(
        CODE,
        b(|a| {
            let mut again = a.create_label();
            // Three windows make the caller guard TOP and CW. The leaf
            // overwrites a stale slot left by the last pop.
            for _ in 0..3 {
                a.fld1()?;
                a.fadd(qword_ptr(DATA))?;
                a.fstp(st0)?;
                a.fnstsw(word_ptr(DATA + 24))?;
            }
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            a.call(LEAF as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let set_control = lower(
        LEAF,
        b(|a| {
            a.fldcw(word_ptr(DATA + 32))?;
            a.ret()
        }),
    );
    let (ll, _) = llvm::module_tc_linked(
        &repeated,
        &[(LEAF, &set_control)].into(),
        &resolve,
        &Default::default(),
    );
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&set_control], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        "tc_inline_fldcw",
        &[CODE],
    ) else {
        return;
    };
    for (cw, limit) in [(0x0e7f, 1), (0x037f, 1), (0x037f, 0)] {
        unsafe { *m.limit = limit };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.fpu.control = 0x027f;
        ctx.cpu.fpu.st_top = 8;
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<f64>(DATA, 1.0);
        ctx.memory.write::<u16>(DATA + 32, cw);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(pc, if limit == 0 { LEAF } else { DONE });
        assert_eq!(ctx.cpu.fpu.control, if limit == 0 { 0x027f } else { cw });
        assert_eq!(ctx.cpu.fpu.st_top, 8);
        assert_eq!(ctx.cpu.fpu.st[7], 2.0);
    }
    let arithmetic = lower(
        LEAF,
        b(|a| {
            a.fld(qword_ptr(DATA))?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fmul(qword_ptr(DATA + 16))?;
            a.fsub(qword_ptr(DATA + 8))?;
            a.fstp(qword_ptr(DATA))?;
            a.ret()
        }),
    );
    {
        let (ll, _) = llvm::module_tc_linked(
            &repeated,
            &[(LEAF, &arithmetic)].into(),
            &resolve,
            &Default::default(),
        );
        {
            let Some(m) = load_modules(
                &[
                    &ll,
                    &llvm::module_tc(&[&arithmetic], &|_| None),
                    &stubs(&BTreeSet::new()),
                ],
                "tc_inline_math",
                &[CODE],
            ) else {
                return;
            };
            for (cw, top, limit) in [
                (0x027f, 8, 1),
                (0x037f, 8, 1),
                (0x0e7f, 8, 1),
                (0x007f, 8, 1),
                (0x027f, 7, 1),
                (0x027f, 8, 0),
            ] {
                unsafe { *m.limit = limit };
                let mut ctx = Context::new(
                    CPU::default(),
                    0,
                    0,
                    Memory::leak_new(1 << 20),
                    runtime::CodeMap::EMPTY,
                    runtime::CodeMap::EMPTY,
                );
                ctx.cpu.regs.esp = STACK;
                ctx.cpu.fpu.st_top = top;
                ctx.cpu.fpu.st.fill(9.0);
                ctx.cpu.fpu.control = cw;
                ctx.cpu.fpu.cc = 0x4100;
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<f64>(DATA, 1.0);
                ctx.memory.write::<f64>(DATA + 8, 1.0);
                ctx.memory.write::<f64>(DATA + 16, 2.0);
                let blocked = limit == 0;
                let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                assert_eq!(pc, if blocked { LEAF } else { DONE });
                assert_eq!(ctx.unwinding, blocked);
                assert_eq!(ctx.cpu.regs.ecx, if blocked { 3 } else { 0 });
                assert_eq!(
                    ctx.memory.read::<f64>(DATA),
                    if blocked { 1.0 } else { 15.0 }
                );
                assert_eq!(ctx.cpu.fpu.st_top, top);
                assert_eq!(ctx.cpu.fpu.control, cw);
                assert_eq!(ctx.cpu.fpu.cc, 0x4100);
                let mut st = [9.0; 8];
                st[top - 1] = if blocked { 2.0 } else { 15.0 };
                assert_eq!(ctx.cpu.fpu.st, st);
            }
        }
    }
    let (ll, native) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &leaf)].into(),
        &resolve,
        &Default::default(),
    );
    assert_eq!(ll.matches("call i64 @t_1200(").count(), 2);
    assert!(!ll.contains("@tcc_1200"));
    assert!(
        native.is_some(),
        "FIST in the leaf also needs the x86 variant"
    );
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for text in std::iter::once(ll).chain(native.filter(|_| cfg!(target_arch = "x86_64"))) {
        let Some(m) = load(&text, &stubs(&BTreeSet::new()), "tc_inline_leaf", &[CODE]) else {
            return;
        };
        // Ordinary return, an altered return address, and a trampoline exit.
        for (depth, limit, other) in [
            (3, 4, 0),
            (3, 4, DONE - 4),
            (3, 3, 0),
            (u32::MAX, u32::MAX, 0),
            (0, 0, 0),
        ] {
            unsafe { *m.limit = limit };
            ctx.depth = depth;
            ctx.unwinding = false;
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ebx = other;
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<u32>(DATA, 123);
            ctx.memory.write::<u32>(DATA + 4, 0);
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!(ctx.depth, depth);
            let blocked = depth >= limit;
            assert_eq!(ctx.unwinding, blocked || other != 0);
            assert_eq!(
                ctx.memory.read::<u32>(DATA + 4),
                if blocked { 0 } else { 123 }
            );
            let (target, expected_ax, expected_sp, saved) = if blocked {
                assert_ne!(ctx.cpu.flags.bits() & 1, 0);
                (LEAF, 0, STACK - 4, CODE + 6)
            } else if other != 0 {
                (other, 1, STACK, other)
            } else {
                (DONE, 2, STACK + 4, CODE + 12)
            };
            assert_eq!(
                (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
                (target, expected_ax, expected_sp)
            );
            assert_eq!(ctx.memory.read::<u32>(STACK - 4), saved);
        }
    }
}

fn branchy_body(checks: i32) -> Asm {
    b(move |a| {
        let mut hit = a.create_label();
        let mut done = a.create_label();
        for i in 0..checks {
            a.cmp(ecx, i)?;
            a.je(hit)?;
        }
        a.mov(dword_ptr(esi), eax)?;
        a.set_label(&mut hit)?;
        a.test(ebp, ebp)?;
        a.jz(done)?;
        a.mov(dword_ptr(esp), ebp)?;
        a.set_label(&mut done)?;
        a.add(eax, edx)?;
        a.ret()
    })
}

#[test]
fn tc_inline_branchy_integer() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.pxor(xmm0, xmm1)?;
            a.stc()?;
            a.call(LEAF as u64)?;
            a.adc(edi, 0)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(&mut ctx, LEAF, branchy_body(12));
    // Leave public entry and cache policy alone. Only the private copy
    // can omit the frame and forward the guest registers.
    assert!(leaf.blocks.len() > 10);
    assert!(!llvm::tc_return_leaf(&leaf));
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &leaf)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("call i64 @t_1200(ptr %leaf_regs,"));
    assert!(!ll.contains("call i32 @tcir_finish("));
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_inline_branchy", &[CODE]) else {
        return;
    };
    for (limit, value, redirect, target) in [
        (3, 0, 0, DONE),
        (3, 11, 0, DONE),
        (3, 17, 0, DONE),
        (3, 17, DONE - 4, DONE - 4),
        (2, 17, 0, LEAF),
    ] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
            ctx.cpu.regs.eax = u32::MAX - 1;
            ctx.cpu.regs.edx = 3;
            ctx.cpu.regs.ecx = value;
            ctx.cpu.regs.ebp = redirect;
        }));
    }
}

#[test]
fn tc_inline_branchy_limits() {
    const LEAF: u32 = CODE + SPAN;
    let selected = |r: &ir::Region, sites: usize, resolved: bool| {
        let caller = lower_leaf(
            CODE,
            b(move |a| {
                for _ in 0..sites {
                    a.call(LEAF as u64)?;
                }
                a.ret()
            }),
        );
        llvm::module_tc_linked(
            &caller,
            &[(LEAF, r)].into(),
            &|pc| resolved.then(|| format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
        .contains("define internal i64 @t_1200(")
    };
    let mut leaf = lower_leaf(LEAF, branchy_body(20));
    let cost = leaf.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
    let sites = (4096 / cost).min(16);
    assert!(selected(&leaf, sites, true));
    assert!(!selected(&leaf, sites + 1, true));
    assert!(!selected(&leaf, 1, false));
    assert!(!selected(&lower_leaf(LEAF, branchy_body(32)), 1, true));
    leaf.split = true;
    assert!(!selected(&leaf, 1, true));
    leaf.split = false;
    let mut jump = leaf.clone();
    for op in jump.blocks.iter_mut().flat_map(|b| &mut b.ops) {
        if let ir::Op::Br(ir::Target::Out(x)) = op {
            x.kind = ir::EXIT_JUMP;
        }
    }
    assert!(!selected(&jump, 1, true));
    let at = leaf.blocks[0].ops.len() - 1;
    leaf.blocks[0].ops.insert(at, ir::Op::Spin(false));
    assert!(selected(&leaf, 1, true));
    leaf.blocks[0].ops[at] = ir::Op::Spin(true);
    assert!(!selected(&leaf, 1, true));
}

#[test]
fn tc_inline_byte_product() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.call(LEAF as u64)?;
            a.set_label(&mut again)?;
            a.add(eax, ebx)?;
            a.dec(edx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let body = |store| {
        b(move |a| {
            let mut again = a.create_label();
            let mut done = a.create_label();
            let mut exit = a.create_label();
            a.movzx(eax, byte_ptr(esi))?;
            a.test(eax, eax)?;
            a.jz(done)?;
            a.set_label(&mut again)?;
            a.xor(ebx, eax)?;
            a.imul_3(ebx, ebx, 33)?;
            if store {
                a.mov(dword_ptr(edi), ebx)?;
            }
            a.inc(esi)?;
            a.movzx(eax, byte_ptr(esi))?;
            a.test(eax, eax)?;
            a.jnz(again)?;
            a.set_label(&mut done)?;
            a.test(ebp, ebp)?;
            a.jz(exit)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut exit)?;
            a.ret()
        })
    };
    let emit = |leaf| {
        llvm::module_tc_linked(
            &caller,
            &[(LEAF, leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let plain = lower_leaf(LEAF, body(true));
    let leaf = install_leaf(&mut ctx, LEAF, body(false));
    let (ll, other) = (emit(&leaf), emit(&plain));
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("define internal i64 @t_1000_resume("));
    assert!(!other.contains("define internal i64 @t_1000_resume("));
    let hint = "br label %b1, !llvm.loop !10";
    assert!(ll.contains(hint));
    assert!(!other.contains(hint));
    assert!(!llvm::module_tc(&[&leaf], &|_| None).contains(hint));
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_byte_product", &[CODE]) else {
        return;
    };
    for (entry, len, redirect, limit, target) in [
        (CODE, 0, 0, 3, DONE),
        (CODE, 1, 0, 3, DONE),
        (CODE, 8, 0, 3, DONE),
        (CODE, 9, 0, 3, DONE),
        (CODE, 7, DONE - 4, 3, DONE - 4),
        (CODE, 9, 0, 2, LEAF),
        (CODE + 5, 0, 0, 3, DONE),
    ] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.ebx = u32::MAX - 7;
            ctx.cpu.regs.edx = 2;
            ctx.cpu.regs.ebp = redirect;
            for i in 0..len {
                ctx.memory.write::<u8>(DATA + i, 0xff - i as u8);
            }
            ctx.memory.write::<u8>(DATA + len, 0);
        }));
    }
}

#[test]
fn tc_inline_leaf_feeds_loop() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.stc()?;
            a.call(LEAF as u64)?;
            a.set_label(&mut again)?;
            a.add(eax, edx)?;
            a.dec(edx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            let mut again = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut again)?;
            a.add(eax, ecx)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let emit = |r| {
        llvm::module_tc_linked(
            &caller,
            &[(LEAF, r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let (ll, plain) = (emit(&leaf), lower_leaf(LEAF, b(|a| a.ret())));
    assert_eq!(ll.matches("define internal i64 @t_1200(").count(), 1);
    assert!(!emit(&plain).contains("define internal i64 @t_1200("));
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_inline_scan", &[CODE]) else {
        return;
    };
    for (limit, other, target) in [(3, 0, DONE), (3, DONE - 4, DONE - 4), (2, 0, LEAF)] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.edx = 2;
            ctx.cpu.regs.ebx = other;
        }));
    }
}

#[test]
fn tc_inline_leaf_pending_stores() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ebp, 1234)?;
            a.set_label(&mut again)?;
            a.call(LEAF as u64)?;
            a.adc(ebp, 3)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            let mut done = a.create_label();
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.inc(edx)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            a.add(eax, ecx)?;
            a.ret()
        }),
    );
    let regions = [caller, leaf];
    let by_pc = [(LEAF, &regions[1])].into();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let emit = |links| {
        llvm::module_tc_linked(
            &regions[0],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            links,
        )
        .0
    };
    let ll = emit(&plan);
    let (caller, _) = ll.split_once("define internal i64 @t_1200").unwrap();
    assert!(caller.contains("ptr %leaf_regs, ptr %mem"));
    // No ESI/EDI writes even on the redirected return or depth gate.
    // The unplanned path writes the entire private register file.
    let plain = emit(&Default::default());
    let plain = plain.split("define internal").next().unwrap();
    for off in [16, 20] {
        let access = format!("getelementptr inbounds i8, ptr %st, i64 {off}\n");
        assert_eq!(caller.matches(&access).count(), 1, "{caller}");
        assert!(plain.matches(&access).count() > 1);
    }
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_leaf_pending_stores",
        &[CODE],
    ) else {
        return;
    };
    for (limit, other, target) in [(3, 0, DONE), (3, DONE - 4, DONE - 4), (2, 0, LEAF)] {
        unsafe { *m.limit = limit };
        assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
            ctx.cpu.regs.eax = u32::MAX;
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.ebx = other;
            ctx.cpu.regs.esi = 0xdead_beef;
            ctx.cpu.regs.edi = 0xbaad_f00d;
        }));
    }
}

#[test]
fn tc_inline_nested_integer_loop() {
    let _serial = crate::tests_exec::serial();
    for sites in 1..=3 {
        check_nested_integer_loop(sites, false);
    }
    check_nested_integer_loop(1, true);
}

fn check_nested_integer_loop(sites: usize, counted: bool) {
    const SCAN: u32 = CODE + SPAN;
    const NEXT: u32 = SCAN + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            for _ in 0..sites {
                a.mov(ecx, 3)?;
                a.stc()?;
                a.call(SCAN as u64)?;
            }
            for _ in 0..sites {
                a.call(NEXT as u64)?;
            }
            a.dec(edx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let body = |checks: i32| {
        b(move |a| {
            let mut again = a.create_label();
            let mut skip = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut again)?;
            for i in 0..checks {
                a.cmp(eax, i)?;
                a.je(skip)?;
            }
            a.add(eax, ecx)?;
            a.set_label(&mut skip)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            a.ret()
        })
    };
    let mut scan = install_leaf(&mut ctx, SCAN, body(7));
    let next = install_leaf(
        &mut ctx,
        NEXT,
        b(move |a| {
            // At two sites this cheaper multi-block leaf is selected
            // first. Both copies of the scan must still fit beside it.
            if sites == 2 {
                let mut skip = a.create_label();
                for i in 0..3 {
                    a.cmp(eax, i)?;
                    a.je(skip)?;
                }
                a.add(eax, 1)?;
                a.set_label(&mut skip)?;
            }
            a.add(eax, 2)?;
            a.ret()
        }),
    );
    assert_eq!(scan.blocks.len(), 12);
    if counted {
        // A loop that may wait counts its trips at its head.
        let ops = &mut scan.blocks[0].ops;
        ops.insert(ops.len() - 2, ir::Op::Spin(false));
        ir::verify(&scan).unwrap();
    }
    let ll = llvm::module_tc_linked(
        &caller,
        &[(SCAN, &scan), (NEXT, &next)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    )
    .0;
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("define internal i64 @t_1400("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_nested_integer_loop",
        &[CODE],
    ) else {
        return;
    };
    for (limit, other, target) in [(3, 0, DONE), (3, DONE - 4, DONE - 4), (2, 0, SCAN)] {
        unsafe { *m.limit = limit };
        for start in 0..9 {
            assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                ctx.cpu.regs.eax = start;
                ctx.cpu.regs.edx = 2;
                ctx.cpu.regs.ebx = other;
            }));
        }
    }
}

#[test]
fn tc_inline_mixed_control() {
    let _serial = crate::tests_exec::serial();
    check_mixed_control(true);
    check_mixed_control(false);
}

fn check_mixed_control(load_first: bool) {
    const LEAF: u32 = CODE + SPAN;
    let caller = lower_leaf(
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            a.mov(edi, 3)?;
            a.set_label(&mut again)?;
            // MOVQ is a packed load and delimits x87 windows. Exercise both
            // an XMM operation inside a window and a load splitting it.
            if load_first {
                a.movq(xmm2, qword_ptr(DATA))?;
                a.fld1()?;
            } else {
                a.fld1()?;
                a.movq(xmm2, qword_ptr(DATA))?;
            }
            a.addsd(xmm2, xmm2)?;
            a.fadd(qword_ptr(DATA + 40))?;
            a.call(LEAF as u64)?;
            a.fstp(qword_ptr(DATA + 16))?;
            a.movq(qword_ptr(DATA + 8), xmm2)?;
            a.dec(edi)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let setter = lower_leaf(
        LEAF,
        b(|a| {
            // Preserve the existing precision while changing only RC.
            a.fnstcw(word_ptr(DATA + 24))?;
            a.movzx(eax, word_ptr(DATA + 24))?;
            a.movzx(ecx, word_ptr(DATA + 26))?;
            a.and(eax, !0xc00i32)?;
            a.and(ecx, 0xc00)?;
            a.or(eax, ecx)?;
            a.mov(word_ptr(DATA + 28), ax)?;
            a.fldcw(word_ptr(DATA + 28))?;
            a.ret()
        }),
    );
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &setter)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    assert!(ll.contains("%vx = alloca [128 x i8]"));
    assert!(
        !ll.lines()
            .any(|s| s.contains("call ") && s.contains("ptr %vx"))
    );
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&setter], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        "tc_inline_mixed_control",
        &[CODE],
    ) else {
        return;
    };
    for (cw, limit, top) in [
        (0x067f, 1, 8),
        (0x0e7f, 1, 8),
        (0x067f, 0, 8),
        (0x037f, 0, 0),
    ] {
        unsafe { *m.limit = limit };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.fpu.control = 0x027f;
        ctx.cpu.fpu.st_top = top;
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u64>(DATA, 0x7ff8000000012345);
        ctx.memory.write::<u16>(DATA + 26, cw);
        ctx.memory.write::<f64>(DATA + 40, 0.5);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(pc, if limit == 0 { LEAF } else { DONE });
        assert_eq!(ctx.cpu.fpu.control, if limit == 0 { 0x027f } else { cw });
        assert_eq!(
            ctx.cpu.fpu.st_top,
            if limit == 0 { top.saturating_sub(1) } else { 8 }
        );
        assert_eq!(ctx.cpu64.xmm[2], 0x7ff8000000012345);
        if limit != 0 {
            assert_eq!(ctx.memory.read::<u64>(DATA + 8), 0x7ff8000000012345);
            assert_eq!(ctx.memory.read::<f64>(DATA + 16), 1.5);
        }
    }
}

#[test]
fn tc_inline_round_leaf() {
    let _serial = crate::tests_exec::serial();
    let set = CODE + SPAN;
    let round = set + SPAN;
    let setter = lower_leaf(
        set,
        b(|a| {
            a.fldcw(word_ptr(esp + 4))?;
            a.ret_1(8)
        }),
    );
    let body = b(|a| {
        a.fld(qword_ptr(DATA))?;
        a.fistp(dword_ptr(edi + 16))?;
        a.fld(qword_ptr(DATA))?;
        a.fistp(qword_ptr(edi + 24))?;
        a.fld(qword_ptr(DATA))?;
        a.frndint()?;
        a.ret()
    });
    let code = assemble(&body, round, "tc_inline_round_leaf");
    let leaf = lower_leaf_code(round, &code);
    let depths = [(
        round,
        tc::x87_test_plan(
            round,
            &blocks_of(&code, round, &[]),
            &Default::default(),
            leaf.blocks.iter().map(|b| b.pc),
        )
        .unwrap(),
    )]
    .into();
    let mut plan = llvm::Indirect::default();
    plan.depths = Some(&depths);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // The setter loads raw x87 words. 0x133f is nearest, 0x173f is down.
    for cw in [0x133fi32, 0x173f, 0x1b3f, 0x1f3f] {
        let caller = lower_leaf(
            CODE,
            b(move |a| {
                a.push(0xffffi32)?;
                a.push(cw)?;
                a.call(set as u64)?;
                a.call(round as u64)?;
                a.fstp(qword_ptr(DATA + 8))?;
                a.push(0xffffi32)?;
                a.push(0x027fi32)?;
                a.call(set as u64)?;
                // A second site makes the rounding leaf eligible for inlining.
                a.add(edi, 32)?;
                a.call(round as u64)?;
                a.fstp(qword_ptr(DATA + 40))?;
                a.ret()
            }),
        );
        let (ll, native) = llvm::module_tc_linked(
            &caller,
            &[(set, &setter), (round, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        );
        assert!(ll.contains(&format!("define internal i64 @t_{round:x}(")));
        let leaves = llvm::module_tc(&[&setter, &leaf], &|_| None);
        for module in
            std::iter::once(&ll).chain(native.iter().filter(|_| cfg!(target_arch = "x86_64")))
        {
            let Some(m) = load_modules(
                &[module, &leaves, &stubs(&BTreeSet::new())],
                "tc_inline_round_leaf",
                &[CODE],
            ) else {
                return;
            };
            for x in [2.7f64, -2.5, 2.5, 3.0, -0.3] {
                let want = match cw {
                    0x173f => x.floor(),
                    0x1b3f => x.ceil(),
                    0x1f3f => x.trunc(),
                    _ => x.round_ties_even(),
                };
                ctx.cpu.regs.esp = STACK;
                ctx.cpu.regs.edi = DATA;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<f64>(DATA, x);
                assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), DONE);
                assert_eq!((ctx.cpu.fpu.control, ctx.cpu.fpu.st_top), (0x027f, 8));
                for (base, expected) in [(DATA, want), (DATA + 32, x.round_ties_even())] {
                    assert_eq!(
                        ctx.memory.read::<f64>(base + 8).to_bits(),
                        expected.to_bits(),
                        "{cw:x} {x}"
                    );
                    assert_eq!(ctx.memory.read::<i32>(base + 16), expected as i32);
                    assert_eq!(ctx.memory.read::<i64>(base + 24), expected as i64);
                }
            }
        }
    }
}

#[test]
fn tc_x87_fist_loop() {
    let body = b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, 4)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(esi + ecx * 8))?;
        a.fistp(dword_ptr(edi + ecx * 4))?;
        a.loop_(again)?;
        a.ret()
    });
    check_target(
        "tc_x87_fist_loop",
        [fun("integer loop", body, vec![])],
        4,
        &Hooks {
            prep: &|k, c| {
                c.cpu.fpu.control = 0x27f | (k as u16) << 10;
                for i in 1..=4 {
                    c.memory.write::<f64>(DATA + i * 8, i as f64 - 2.5);
                }
            },
            ..Hooks::none()
        },
        true,
        |ll| {
            assert_eq!(ll.matches("load i16,").count(), 1);
            assert_eq!(ll.matches(", 3072\n").count(), 1);
            assert_eq!(ll.matches("br i1 ").count(), 2);
            assert_eq!(ll.matches("call i32 @llvm.x86.sse2.cvtsd2si(").count(), 1);
            assert_eq!(ll.matches("call i64 @tcir_fist(").count(), 1);
        },
    );
}

#[test]
fn tc_inline_loop_accumulator() {
    for single in [false, true] {
        check_loop_accumulator(false, single, false);
        check_loop_accumulator(true, single, false);
        check_loop_accumulator(true, single, true);
    }
}

fn check_loop_accumulator(stack: bool, single: bool, windowed: bool) {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            if windowed {
                a.fld1()?;
                a.fstp(st0)?;
            }
            a.mov(edx, 2)?;
            a.set_label(&mut again)?;
            a.mov(ecx, 2)?;
            if stack {
                for reg in [eax, ecx, ebx, esi, edi] {
                    a.push(reg)?;
                }
            }
            a.call(LEAF as u64)?;
            if stack {
                a.add(esp, 20)?;
            } else {
                a.add(edi, if single { 4 } else { 8 })?;
            }
            a.dec(edx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(move |a| {
            let mut inner = a.create_label();
            if stack {
                a.mov(ecx, dword_ptr(esp + 16))?;
                a.mov(esi, dword_ptr(esp + 8))?;
                a.mov(edi, dword_ptr(esp + 4))?;
                a.mov(ebx, dword_ptr(esp + 12))?;
            }
            if !stack {
                a.mov(ecx, 2)?;
            }
            a.fldz()?;
            if stack {
                // An output pointer can still overwrite the last argument.
                if single {
                    a.fst(dword_ptr(edi))?;
                } else {
                    a.fst(qword_ptr(edi))?;
                }
                a.mov(eax, dword_ptr(esp + 20))?;
            }
            a.set_label(&mut inner)?;
            let stride = if single { 4 } else { 8 };
            for d in [0, stride, 2 * stride] {
                if single {
                    a.fld(dword_ptr(esi + d))?;
                    a.fmul(dword_ptr(ebx + d))?;
                    a.fadd_2(st0, st1)?;
                    a.fst(dword_ptr(edi))?;
                } else {
                    a.fld(qword_ptr(esi + d))?;
                    a.fmul(qword_ptr(ebx + d))?;
                    a.fadd_2(st0, st1)?;
                    a.fst(qword_ptr(edi))?;
                }
                a.fstp(st1)?;
            }
            a.add(esi, stride * 3)?;
            a.add(ebx, stride * 3)?;
            a.dec(ecx)?;
            a.jnz(inner)?;
            a.fstp(st0)?;
            a.ret()
        }),
    );
    let emit = || {
        llvm::module_tc_linked(
            &caller,
            &[(LEAF, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
    };
    let (plain, native) = emit();
    for ll in std::iter::once(&plain).chain(native.iter().filter(|_| cfg!(target_arch = "x86_64")))
    {
        let Some(m) = load_modules(
            &[
                ll,
                &llvm::module_tc(&[&leaf], &|_| None),
                &stubs(&BTreeSet::new()),
            ],
            "tc_inline_loop_accumulator",
            &[CODE],
        ) else {
            return;
        };
        // The accumulator inherits nearest for arithmetic and single stores.
        if windowed && single {
            // Output aliases the leaf's return PC. Six products of one
            // redirect both a fixed entry and a guard miss to 6.0f's bits.
            unsafe { *m.limit = 3 };
            for cw in [0x027f, 0x037f] {
                assert!(!check_linked_call(
                    &mut ctx,
                    &m,
                    CODE,
                    6.0f32.to_bits(),
                    |ctx| {
                        ctx.cpu.fpu.st_top = 8;
                        ctx.cpu.fpu.control = cw;
                        ctx.cpu.regs.esi = DATA;
                        ctx.cpu.regs.ebx = DATA;
                        ctx.cpu.regs.edi = STACK - 24;
                        for i in 0..6 {
                            ctx.memory.write::<f32>(DATA + i * 4, 1.0);
                        }
                    }
                ));
            }
        }
        for (limit, stop) in [(2, LEAF), (3, DONE)] {
            unsafe { *m.limit = limit };
            for (top, cw) in [(8, 0x027f), (6, 0x027f), (0, 0x027f), (8, 0x037f)] {
                for dst in [
                    DATA + 8,
                    DATA + 101,
                    DATA + 224,
                    if stack { STACK - 8 } else { DATA },
                ] {
                    assert!(!check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                        ctx.cpu.fpu.st_top = top;
                        ctx.cpu.fpu.control = cw;
                        ctx.cpu.regs.esi = DATA;
                        ctx.cpu.regs.ebx = DATA + 96;
                        ctx.cpu.regs.edi = dst;
                        ctx.cpu.regs.eax = 0xfeed_ace0;
                        for i in 0..24 {
                            if single {
                                ctx.memory.write::<f32>(DATA + i * 4, i as f32 - 7.25);
                                ctx.memory.write::<f32>(DATA + 96 + i * 4, i as f32 + 1.5);
                            } else {
                                ctx.memory.write::<f64>(DATA + i * 8, i as f64 - 7.25);
                            }
                        }
                    }));
                }
            }
        }
    }
}

#[test]
fn tc_inline_x87_numeric_leaf() {
    let _serial = crate::tests_exec::serial();
    const LOG: u32 = CODE + SPAN;
    const EXP: u32 = LOG + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.fld1()?;
            a.fld(qword_ptr(DATA))?;
            a.call(LOG as u64)?;
            a.fstp(qword_ptr(DATA + 16))?;
            a.fld(qword_ptr(DATA + 8))?;
            a.call(EXP as u64)?;
            a.fstp(qword_ptr(DATA + 24))?;
            a.ret()
        }),
    );
    let log = install_leaf(
        &mut ctx,
        LOG,
        b(|a| {
            a.fyl2x()?;
            a.fld1()?;
            a.fxch(st0, st1)?;
            a.fyl2xp1()?;
            a.frndint()?;
            a.ret()
        }),
    );
    let exp = install_leaf(
        &mut ctx,
        EXP,
        b(|a| {
            a.fld(st0)?;
            a.frndint()?;
            a.fsub_2(st1, st0)?;
            a.fxch(st0, st1)?;
            a.f2xm1()?;
            a.fld1()?;
            a.faddp(st1, st0)?;
            a.fscale()?;
            a.fstp(st1)?;
            a.ret()
        }),
    );
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LOG, &log), (EXP, &exp)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&log, &exp], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        "tc_inline_x87_numeric_leaf",
        &[CODE],
    ) else {
        return;
    };
    for (limit, stop) in [(2, LOG), (3, DONE)] {
        unsafe { *m.limit = limit };
        for cw in [0x027f, 0x007f, 0x067f, 0x0a7f, 0x0e7f] {
            // The leaf needs three free registers, so a top of 3 is the fullest stack it can
            // run on. On a fuller one (this was 0) the FPU overflows and gives a NaN, which
            // neither side models (deusex-web issue 3109; x87_numeric_leaf_native.c shows it).
            for top in [8, 5, 3] {
                for value in [
                    1.5,
                    -0.0,
                    -3.25,
                    1024.0,
                    f64::from_bits(0x7ff0_0000_0000_0123),
                ] {
                    // frndint follows a mode the caller left set; the leaf's last fadd rounds to
                    // nearest. WinQuake, Another World, Halo and d3dx9_27 compute under such a
                    // mode, and the last bit may differ there, by design (deusex-web issue
                    // 3108). So those modes run only the values whose fadd is exact.
                    if cw & 0xc00 != 0 && (value == 1.5 || value == -3.25) {
                        continue;
                    }
                    assert!(!check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                        ctx.cpu.fpu.control = cw;
                        ctx.cpu.fpu.st_top = top;
                        ctx.memory.write::<f64>(DATA, value);
                        ctx.memory.write::<f64>(DATA + 8, value);
                    }));
                }
            }
        }
    }
}

#[test]
fn tc_inline_leaf_resume_chain() {
    let _serial = crate::tests_exec::serial();
    const FIRST: u32 = CODE + SPAN;
    const LAST: u32 = FIRST + SPAN;
    let code = |pc, body| assemble(&body, pc, "tc_inline_leaf_resume_chain");
    let body = code(
        CODE,
        b(|a| {
            a.call(FIRST as u64)?;
            a.call(FIRST as u64)?;
            a.call(LAST as u64)?;
            a.ret()
        }),
    );
    let first = code(
        FIRST,
        b(|a| {
            a.imul_3(eax, eax, 13)?;
            a.sub(eax, 29)?;
            a.ret()
        }),
    );
    let last = code(
        LAST,
        b(|a| {
            a.add(eax, 9)?;
            a.ret()
        }),
    );
    let caller = lower_leaf_code(CODE, &body);
    let a = lower_leaf_code(FIRST, &first);
    let b = lower_leaf_code(LAST, &last);
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(FIRST, &a), (LAST, &b)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    // Three ordinary calls, plus cold copies of the two resume blocks.
    assert_eq!(ll.matches("ptr @tcir_max_depth monotonic").count(), 5);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, bytes) in [(CODE, body), (FIRST, first), (LAST, last)] {
        ctx.memory.bytes[pc as usize..][..bytes.len()].copy_from_slice(&bytes);
    }
    for interrupt in [false, true] {
        // Simulate an interrupt arriving just before the final call.
        let mut ir = ll.clone();
        if interrupt {
            let push = format!("  store i32 {}, ptr ", CODE + 15);
            assert_eq!(ir.matches(&push).count(), 2);
            ir = ir.replace(
                &push,
                &format!("  store atomic i32 0, ptr @tcir_max_depth monotonic, align 4\n{push}"),
            );
        }
        let Some(m) = load(
            &ir,
            &stubs(&BTreeSet::new()),
            "tc_inline_leaf_resume_chain",
            &[CODE],
        ) else {
            return;
        };
        for pc in [CODE, CODE + 5, CODE + 10] {
            for k in 0..16 {
                let prepare = |ctx: &mut Context| {
                    init(ctx, k);
                    ctx.unwinding = false;
                    if pc != CODE {
                        ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::OF;
                    }
                };
                prepare(&mut ctx);
                let expected = interp_until(&mut ctx, pc, 64, interrupt.then_some(LAST)).unwrap();
                let oracle = out(&ctx, expected);
                prepare(&mut ctx);
                unsafe { *m.limit = u32::MAX };
                let actual = runtime::tcir::enter(&mut ctx, pc, CODE, m.fns[0]);
                assert_eq!(ctx.unwinding, interrupt);
                let mut got = out(&ctx, actual);
                let mut want = oracle;
                got.flags &= !runtime::Flags::AF.bits();
                want.flags &= !runtime::Flags::AF.bits();
                assert_eq!(got, want, "start {pc:#x}, input {k}");
            }
        }
    }
}

#[test]
fn tc_inline_leaf_join_flags() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            a.add(eax, 3)?;
            a.ret()
        }),
    );
    for observe in [false, true] {
        let caller = install_leaf(
            &mut ctx,
            CODE,
            b(move |a| {
                let mut invoke = a.create_label();
                a.test(ebx, ebx)?;
                a.je(invoke)?;
                a.inc(dword_ptr(esi))?;
                a.set_label(&mut invoke)?;
                if observe {
                    a.seto(dl)?;
                }
                // The rejected CALL must use the pre-increment operand even
                // though both the increment and this store have overwritten it.
                a.mov(dword_ptr(esi), 42)?;
                // Repeated calls qualify this leaf for a private frame.
                a.call(LEAF as u64)?;
                a.call(LEAF as u64)?;
                a.ret()
            }),
        );
        let (ll, _) = llvm::module_tc_linked(
            &caller,
            &[(LEAF, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        );
        assert!(ll.contains("%leaf_regs = alloca"));
        assert_eq!(ll.contains("_saved = phi i32"), !observe);
        assert_eq!(ll.contains("_cold0_late"), !observe);
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_inline_join", &[CODE]) else {
            return;
        };
        for (limit, target) in [(2, LEAF), (u32::MAX, DONE)] {
            unsafe { *m.limit = limit };
            for branch in [0, 1] {
                for word in [0, 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
                    assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                        ctx.cpu.regs.ebx = branch;
                        ctx.memory.write::<u32>(DATA, word);
                    }));
                }
            }
        }
    }
}

#[test]
fn tc_inline_leaf_late_flags() {
    let _serial = crate::tests_exec::serial();
    let lower = lower_leaf;
    const LEAF: u32 = CODE + SPAN;
    const INTERRUPT: u32 = LEAF + SPAN;
    let leaf = lower(
        LEAF,
        b(|a| {
            a.inc(eax)?;
            a.ret()
        }),
    );
    for load_operand in [false, true] {
        let caller = lower(
            CODE,
            b(move |a| {
                let mut again = a.create_label();
                a.stc()?;
                a.set_label(&mut again)?;
                a.call(LEAF as u64)?;
                a.call(INTERRUPT as u64)?;
                if load_operand {
                    a.cmp(dword_ptr(DATA), ebx)?;
                    a.mov(dword_ptr(DATA), ebx)?;
                } else {
                    a.cmp(ecx, ebx)?;
                }
                a.jne(again)?;
                a.ret()
            }),
        );
        let next = caller
            .blocks
            .iter()
            .find_map(|b| match b.ops.last()? {
                ir::Op::Call(c)
                    if matches!(b.ops[c.exit.pc as usize], ir::Op::Const(INTERRUPT)) =>
                {
                    Some(c.exit.next)
                }
                _ => None,
            })
            .unwrap();
        let (ll, _) = llvm::module_tc_linked(
            &caller,
            &[(LEAF, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        );
        assert_eq!(ll.contains("_raw = phi i32"), !load_operand);
        // An interrupt between iterations rejects the next leaf call.
        // The flags include the callback's DF and the original comparison,
        // even if the incoming memory operand has since been overwritten.
        let mut support = stubs(&BTreeSet::new());
        support += &format!(
            "define i32 @tcc_{INTERRUPT:x}(ptr %st, i32 %pc) {{
  store atomic i32 0, ptr @tcx_limit monotonic, align 4
  %fp = getelementptr i8, ptr %st, i64 52
  store i32 1024, ptr %fp
  %sp = getelementptr i8, ptr %st, i64 24
  %esp = load i32, ptr %sp
  %out = add i32 %esp, 4
  store i32 %out, ptr %sp
  ret i32 {next}
}}
"
        );
        let Some(m) = load(&ll, &support, "tc_inline_leaf_late_flags", &[CODE]) else {
            return;
        };
        use runtime::Flags as F;
        for (a, b, expected) in [
            (0, 1, F::CF | F::PF | F::SF),
            (1, 0, F::empty()),
            (0x8000_0000, 1, F::OF | F::PF),
            (0x7fff_ffff, u32::MAX, F::OF | F::PF | F::SF | F::CF),
            (0, 0, F::ZF | F::PF),
        ] {
            unsafe { *m.limit = u32::MAX };
            let mut ctx = Context::new(
                CPU::default(),
                0,
                0,
                Memory::leak_new(1 << 20),
                runtime::CodeMap::EMPTY,
                runtime::CodeMap::EMPTY,
            );
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.ecx = a;
            ctx.cpu.regs.ebx = b;
            ctx.memory.write::<u32>(DATA, a);
            ctx.memory.write::<u32>(STACK, DONE);
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!(pc, if a == b { DONE } else { LEAF });
            assert_eq!(ctx.cpu.regs.eax, 1);
            assert_eq!(ctx.unwinding, a != b);
            assert_eq!(ctx.cpu.flags, expected | F::DF);
        }
    }
}

#[test]
fn tc_inline_wrapper_chain() {
    let _serial = crate::tests_exec::serial();
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_inline_wrapper_chain");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let caller = lower(
        CODE,
        b(|a| {
            a.stc()?;
            a.call(HELPER as u64)?;
            a.add(eax, 100)?;
            a.ret()
        }),
    );
    let wrapper = lower(
        HELPER,
        b(|a| {
            a.stc()?;
            a.call(CHILD as u64)?;
            a.add(eax, 10)?;
            a.ret()
        }),
    );
    let child = lower(
        CHILD,
        b(|a| {
            a.adc(eax, 1)?;
            a.mov(dword_ptr(esp), edx)?;
            a.ret()
        }),
    );
    let by_pc = [(HELPER, &wrapper), (CHILD, &child)].into();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(&caller, &by_pc, &resolve, &Default::default());
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("define internal i64 @t_1400("));
    assert!(!ll.contains("call i32 @tcir_call_nested("));
    assert!(ll.contains("call i32 @tcir_finish("));
    let rejected = |pc| if pc == CHILD { None } else { resolve(pc) };
    let (ordinary, _) = llvm::module_tc_linked(&caller, &by_pc, &rejected, &Default::default());
    assert!(!ordinary.contains("define internal i64 @t_1200("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_wrapper_chain",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let next = HELPER + 6;
    for (limit, redirect, target, result, expected_sp) in [
        (5, next, DONE, 111, STACK + 4),
        (5, DATA, DATA, 1, STACK - 4),
        (4, next, CHILD, 0, STACK - 8),
        (3, next, HELPER, 0, STACK - 4),
    ] {
        unsafe { *m.limit = limit };
        ctx.depth = 3;
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.edx = redirect;
        ctx.memory.write::<u32>(STACK, DONE);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(
            (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (target, result, expected_sp)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (3, target != DONE));
        if limit < 5 {
            assert_ne!(ctx.cpu.flags.bits() & 1, 0);
        }
    }
}

#[test]
fn tc_inline_wrapper_budget() {
    let _serial = crate::tests_exec::serial();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    for (calls, padded) in [(8, false), (9, false), (8, true)] {
        let mut bodies = Vec::new();
        for i in 0..calls {
            let pc = CODE + i * SPAN;
            let mut r = lower_leaf(
                pc,
                b(move |a| {
                    a.stc()?;
                    a.call((pc + SPAN) as u64)?;
                    a.inc(eax)?;
                    a.ret()
                }),
            );
            if padded {
                // Each wrapper fits on its own, but the chain is too large.
                let n: usize = r.blocks.iter().map(|b| b.ops.len()).sum();
                let ops = &mut r.blocks[1].ops;
                for _ in n..170 {
                    ops.insert(ops.len() - 1, ir::Op::Const(42));
                }
                ir::verify(&r).unwrap();
            }
            bodies.push(r);
        }
        bodies.push(lower_leaf(
            CODE + calls * SPAN,
            b(|a| {
                a.adc(eax, 1)?;
                a.ret()
            }),
        ));
        let by_pc = bodies.iter().map(|r| (r.pc, r)).collect();
        let (ll, _) = llvm::module_tc_linked(&bodies[0], &by_pc, &resolve, &Default::default());
        let accepted = calls == 8 && !padded;
        assert_eq!(ll.contains("define internal i64 @t_1200("), accepted);
        if !accepted {
            continue;
        }
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_inline_wrapper_budget",
            &[CODE],
        ) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        for room in 0..=calls {
            unsafe { *m.limit = 3 + room };
            ctx.depth = 3;
            ctx.unwinding = false;
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.memory.write::<u32>(STACK, DONE);
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!((ctx.depth, ctx.unwinding), (3, room < calls));
            if room < calls {
                assert_eq!(pc, CODE + (room + 1) * SPAN);
                assert_eq!(ctx.cpu.regs.esp, STACK - 4 * (room + 1));
                assert!(ctx.cpu.flags.contains(runtime::Flags::CF));
            } else {
                assert_eq!(
                    (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
                    (DONE, calls + 1, STACK + 4)
                );
            }
        }
    }
}

#[test]
fn tc_inline_leaf_vectors() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_inline_leaf_vectors");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    let caller = lower(
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.movd(xmm0, eax)?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            // TOP is still 7. A fixed-depth entry must resume in windows
            // with the first value already committed to the CPU.
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fadd(dword_ptr(DATA))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(dword_ptr(DATA + 4))?;
            a.call(LEAF as u64)?;
            a.movd(edx, xmm0)?;
            a.ret()
        }),
    );
    let leaf = lower(
        LEAF,
        b(|a| {
            let mut done = a.create_label();
            a.add(esi, 5)?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &leaf)].into(),
        &resolve,
        &Default::default(),
    );
    assert!(ll.contains("call i64 @t_1200(ptr %leaf_regs,"));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_leaf_vectors",
        &[CODE],
    ) else {
        return;
    };
    for cw in [0x027f, 0x0c7f] {
        for (limit, redirect, target) in [(0, 0, LEAF), (4, DATA, DATA), (4, 0, DONE)] {
            let mut ctx = Context::new(
                CPU::default(),
                0,
                0,
                Memory::leak_new(1 << 20),
                runtime::CodeMap::EMPTY,
                runtime::CodeMap::EMPTY,
            );
            unsafe { *m.limit = limit };
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 1234;
            ctx.cpu.regs.esi = 100;
            ctx.cpu.regs.ebx = redirect;
            ctx.cpu.regs.ecx = 2;
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.control = cw;
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<f32>(DATA, 1.0);
            ctx.memory.write::<f32>(DATA + 4, 0.0);
            let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!((pc, ctx.unwinding), (target, target != DONE));
            // On a blocked call the leaf never ran. On redirection only
            // its first update is visible.
            let calls = if limit == 0 {
                0
            } else if redirect != 0 {
                1
            } else {
                2
            };
            assert_eq!(ctx.cpu.regs.esi, 100 + 5 * calls);
            assert_eq!(ctx.cpu64.xmm[0], 1234);
            assert_eq!(ctx.cpu.fpu.st_top, 7);
            assert_eq!(ctx.cpu.fpu.st[7], 1.0);
            assert_eq!(ctx.cpu.fpu.control, cw);
            if target == DONE {
                assert_eq!(ctx.cpu.regs.edx, 1234);
                assert_eq!(ctx.memory.read::<f32>(DATA + 4), 3.0);
            } else {
                assert_eq!(ctx.memory.read::<f32>(DATA + 4), 0.0);
            }
        }
    }
}

#[test]
fn tc_inline_loop_wrappers() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const RELAY: u32 = HELPER + SPAN;
    const CHILD: u32 = RELAY + SPAN;
    fn execute(ctx: &mut Context, pc: u32) -> u32 {
        assert_eq!(ctx.depth, 3);
        assert_eq!(pc, CHILD);
        interp(ctx, pc, 100).unwrap()
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(CHILD, execute)]),
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.call(RELAY as u64)?;
            a.call(RELAY as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let helper = install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            a.add(eax, 1)?;
            a.call(CHILD as u64)?;
            a.adc(eax, 3)?;
            a.call(edx)?;
            a.adc(eax, 5)?;
            a.ret()
        }),
    );
    let relay = install_leaf(
        &mut ctx,
        RELAY,
        b(|a| {
            a.add(eax, 7)?;
            a.call(CHILD as u64)?;
            a.adc(eax, 9)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        CHILD,
        b(|a| {
            let mut done = a.create_label();
            a.inc(edi)?;
            a.cmp(edi, ebx)?;
            a.jne(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.mov(dword_ptr(esi), eax)?;
            a.stc()?;
            a.ret()
        }),
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let emit = |r: &ir::Region, h: &ir::Region, w: &ir::Region| {
        llvm::module_tc_linked(
            r,
            &[(HELPER, h), (RELAY, w)].into(),
            &resolve,
            &Default::default(),
        )
        .0
    };
    let ll = emit(&caller, &helper, &relay);
    for t in ["1200", "1400"] {
        assert!(ll.contains(&format!("define internal i64 @t_{t}(")));
    }
    assert!(ll.contains("deeper = add i32"));
    assert!(ll.contains("call i32 @tcir_finish("));
    assert!(!ll.contains("call i32 @tcir_call_nested("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::from([CHILD])),
        "tc_inline_loop_wrappers",
        &[CODE],
    ) else {
        return;
    };
    // Enter at the loop header and at the second CALL. A nested RET
    // redirect from either helper must unwind through the physical frame.
    for (entry, limit, redirect, target) in [
        (CODE, 4, 0, DONE),
        (CODE, 4, 1, DONE - 4),
        (CODE, 4, 2, DONE - 4),
        (CODE, 4, 3, DONE - 4),
        (CODE, 2, 0, HELPER),
        (CODE + 5, 4, 0, DONE),
        (CODE + 5, 2, 0, RELAY),
    ] {
        unsafe { *m.limit = limit };
        let called = check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.eax = 0x7fff_fff8;
            ctx.cpu.regs.ecx = 2;
            ctx.cpu.regs.edx = CHILD;
            ctx.cpu.regs.ebx = redirect;
            ctx.cpu.regs.edi = 0;
            ctx.cpu.regs.ebp = DONE - 4;
        });
        assert_eq!(called, limit == 4);
    }

    // Do not make an alwaysinline cycle or expand one site inside
    // another. A split caller cannot start a new set of clones.
    for pc in [CODE, HELPER, RELAY] {
        let other = lower_leaf(
            RELAY,
            b(move |a| {
                a.call(pc as u64)?;
                a.ret()
            }),
        );
        assert!(!emit(&caller, &helper, &other).contains("define internal i64 @t_1400("));
    }
    let mut split = caller;
    split.split = true;
    let plain = emit(&split, &helper, &relay);
    assert!(!plain.contains("define internal i64 @t_1200("));
    assert!(!plain.contains("define internal i64 @t_1400("));
}

#[test]
fn tc_inline_guarded_call_entry() {
    check_guarded_entry(false);
    check_guarded_entry(true);
}

fn check_guarded_entry(vector: bool) {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            if vector {
                a.pxor(xmm0, xmm1)?;
            }
            a.ret()
        }),
    );
    let helper = install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            let mut done = a.create_label();
            a.add(eax, 3)?;
            a.cmp(ecx, ebx)?;
            a.jne(done)?;
            a.call(CHILD as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        CHILD,
        b(|a| {
            let mut done = a.create_label();
            a.mov(dword_ptr(esi), eax)?;
            a.test(ebp, ebp)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.add(eax, edx)?;
            a.ret()
        }),
    );
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(HELPER, &helper)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    assert!(ll.contains("define internal i64 @t_1200("));
    if vector {
        assert!(ll.contains("call i64 @t_1200(ptr %st, ptr %st,"));
    } else {
        assert!(ll.contains("define internal i64 @t_1000_resume("));
        assert!(ll.contains("call i64 @t_1200(ptr %st, ptr %leaf_regs,"));
    }
    assert!(ll.contains("call i32 @tcir_call_nested(ptr %st,"));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::from([CHILD])),
        "tc_guarded_entry",
        &[CODE],
    ) else {
        return;
    };
    // The five-byte CALL is followed by the continuation's DEC.
    // Enter both at the primary address and directly at that resume PC.
    for (entry, limit, count, redirect, target, nested) in [
        (CODE, 4, 0, 0, DONE, false),
        (CODE, 4, 2, 0, DONE, true),
        (CODE, 4, 2, DONE - 4, DONE - 4, true),
        (CODE, 2, 2, 0, HELPER, false),
        (CODE + 5, 4, 2, 0, DONE, true),
        (CODE + 5, 2, 2, 0, HELPER, false),
    ] {
        unsafe { *m.limit = limit };
        let actual = check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.eax = 0x7fff_fff8;
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.edx = 7;
            ctx.cpu.regs.ebx = count;
            ctx.cpu.regs.ebp = redirect;
        });
        assert_eq!(actual, nested);
    }
}

#[test]
fn tc_inline_guarded_tail() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = CODE + 2 * SPAN;
    fn child(ctx: &mut Context, _: u32) -> u32 {
        ctx.cpu.regs.eax += ctx.depth;
        ctx.cpu.regs.edi = ctx.cpu.regs.edi * 5 + ctx.depth;
        ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::DF;
        let pc = ctx.pop32();
        if ctx.cpu.regs.edx != 0 { DATA } else { pc }
    }
    let caller = lower_leaf(
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.call(HELPER as u64)?;
            a.ret()
        }),
    );
    let helper = lower_leaf(
        HELPER,
        b(|a| {
            let mut done = a.create_label();
            let mut jump = a.create_label();
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.cmp(ebx, 1)?;
            a.je(jump)?;
            a.call(CHILD as u64)?;
            a.ret()?;
            a.set_label(&mut jump)?;
            a.jmp(CHILD as u64)?;
            a.set_label(&mut done)?;
            a.inc(eax)?;
            a.ret()
        }),
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(HELPER, &helper)].into(),
        &resolve,
        &Default::default(),
    );
    assert!(ll.contains("define internal i64 @t_1200(ptr %st, ptr %leaf_regs,"));
    assert!(ll.contains("call i64 @t_1200(ptr %st, ptr %leaf_regs,"));
    assert!(ll.contains("call i32 @tcir_finish("));
    assert!(!ll.contains("@tcir_call_nested"));
    let Some(m) = load(
        &ll,
        &stubs(&[CHILD].into()),
        "tc_inline_guarded_tail",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(CHILD, child)]),
    );
    // Three normal returns, three tail jumps or three nested calls.
    // Both ways of reaching the child must see the helper's real depth.
    for (mode, redirect, limit, target, amount, expected_sp) in [
        (0, 0, 3, DONE, 3, STACK + 4),
        (1, 0, 3, DONE, 9, STACK + 4),
        (2, 0, 3, DONE, 9, STACK + 4),
        (1, 1, 3, DATA, 3, STACK),
        (2, 1, 3, DATA, 3, STACK - 4),
        (1, 0, 2, HELPER, 0, STACK - 4),
    ] {
        unsafe { *m.limit = limit };
        ctx.depth = 2;
        ctx.unwinding = false;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.edi = 7;
        ctx.cpu.regs.ecx = 2;
        ctx.cpu.regs.ebx = mode;
        ctx.cpu.regs.edx = redirect;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(
            (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (target, amount, expected_sp)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (2, target != DONE));
        let visits = if mode == 0 { 0 } else { amount / 3 };
        assert_eq!(ctx.cpu.regs.edi, (0..visits).fold(7, |x, _| x * 5 + 3));
        if visits != 0 {
            assert_eq!(ctx.cpu.flags, runtime::Flags::CF | runtime::Flags::DF);
        }
    }
}

#[test]
fn tc_inline_guarded_call() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_inline_guarded_call");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    let caller = lower(
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let helper = lower(
        HELPER,
        b(|a| {
            let mut done = a.create_label();
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.call(CHILD as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    assert!(!llvm::tc_return_leaf(&helper));
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(HELPER, &helper)].into(),
        &resolve,
        &Default::default(),
    );
    assert!(ll.contains("call i64 @t_1200("));
    assert!(ll.contains("call i32 @tcir_call_nested("));
    for nested in [
        b(|a| {
            a.call(CHILD as u64)?;
            a.ret()
        }),
        b(|a| {
            let mut done = a.create_label();
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.call(HELPER as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    ] {
        let rejected = lower(HELPER, nested);
        let (ordinary, _) = llvm::module_tc_linked(
            &caller,
            &[(HELPER, &rejected)].into(),
            &resolve,
            &Default::default(),
        );
        assert!(ordinary.contains("declare dso_local i64 @t_1200("));
        assert!(ordinary.contains("call i32 @tcir_finish("));
        assert!(!ordinary.contains("@tcir_call_nested"));
    }
    // The nested target sees its caller's depth and checks its own
    // trampoline limit. Simulate a normal RET or a redirected RET 4.
    let next = helper
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .find_map(|op| {
            if let ir::Op::Call(c) = op {
                Some(c.exit.next)
            } else {
                None
            }
        })
        .unwrap();
    let mut probe = stubs(&BTreeSet::new());
    probe += &r#"define i32 @tcc_1400(ptr %st, i32 %pc) {
  %room = call i32 @tcir_recursion_room(ptr %st)
  store i32 %room, ptr %st
  %ok = icmp ne i32 %room, 0
  br i1 %ok, label %run, label %blocked
blocked:
  ret i32 %pc
run:
  %ep = getelementptr i8, ptr %st, i64 8
  %target = load i32, ptr %ep
  %swap = icmp ne i32 %target, 0
  %sp = getelementptr i8, ptr %st, i64 24
  %esp = load i32, ptr %sp
  %pop = select i1 %swap, i32 8, i32 4
  %out = add i32 %esp, %pop
  store i32 %out, ptr %sp
  %ret = select i1 %swap, i32 %target, i32 NEXT
  ret i32 %ret
}
"#
    .replace("NEXT", &next.to_string());
    let Some(m) = load(&ll, &probe, "tc_inline_guarded_call", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let max = runtime::max_depth();
    unsafe { *m.limit = max };
    // Redirecting to the *outer* continuation resumes its code, but the
    // skipped wrapper must still have recorded its own unwind.
    for (depth, run, redirect, target, result, expected_sp, unwind) in [
        (3, 0, 0, DONE, 7, STACK + 4, false),
        (3, 1, 0, DONE, max - 4, STACK + 4, false),
        (3, 1, DATA, DATA, max - 4, STACK, true),
        (3, 1, CODE + 5, DONE, max - 4, STACK + 4, true),
        (max - 1, 1, 0, CHILD, 0, STACK - 8, true),
        (max, 1, 0, HELPER, 7, STACK - 4, true),
    ] {
        ctx.depth = depth;
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = 7;
        ctx.cpu.regs.ebx = run;
        ctx.cpu.regs.ecx = 1;
        ctx.cpu.regs.edx = redirect;
        ctx.memory.write::<u32>(STACK, DONE);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(
            (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (target, result, expected_sp)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (depth, unwind));
    }
}

#[test]
#[should_panic(expected = "non-RET exit from tc leaf")]
fn tc_leaf_wrapper_rejects_non_return() {
    unsafe extern "C-unwind" fn wrong_kind(_: *mut u8, _: *mut u8, _: u32) -> u64 {
        ((ir::EXIT_JUMP as u64) << 32) | u64::from(DONE)
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    runtime::tcir::call_leaf(&mut ctx, CODE, CODE, wrong_kind);
}

#[test]
fn tc_leaf_wrapper() {
    let _serial = crate::tests_exec::serial();
    let body = b(|a| {
        a.nop()?;
        a.adc(eax, 1)?;
        a.ret()
    });
    let code = assemble(&body, CODE, "tc_leaf_wrapper");
    let blocks = blocks_of(&code, CODE, &[CODE + 1]);
    let refs = blocks
        .iter()
        .map(|(pc, v)| (*pc, &v[..]))
        .collect::<Vec<_>>();
    let with_spin = |pc, every| {
        front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_spins([(pc, every)].into())
    };
    // A hand-over every round (`pause`) and the parallel mode's barrier stay out, in any block.
    // A counted check may be in, also in the block of a loop: it comes along with the copy
    // (tests_tcexec_barrier.rs a_wait_with_an_inlined_leaf_ends).
    for pc in [CODE, CODE + 1] {
        assert!(!llvm::tc_return_leaf(
            &front::tcfn::lower(&with_spin(pc, true)).0
        ));
        let barred = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_barriers([pc].into());
        assert!(!llvm::tc_return_leaf(&front::tcfn::lower(&barred).0));
    }
    assert!(llvm::tc_return_leaf(
        &front::tcfn::lower(&with_spin(CODE, false)).0
    ));
    let f = with_spin(CODE + 1, false);
    let r = front::tcfn::lower(&f).0;
    assert!(llvm::tc_return_leaf(&r));
    let (counted, _) = front::tcfn::lower(&f.with_count(true));
    assert!(!llvm::tc_return_leaf(&counted));

    let ll = llvm::module_tc(&[&r], &|_| None);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_leaf_wrapper", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.write::<u32>(STACK, DONE);
    for entry in [CODE, CODE + 1] {
        for depth in [3, u32::MAX] {
            ctx.depth = depth;
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.cpu.flags = runtime::Flags::CF | runtime::Flags::DF;
            let pc = runtime::tcir::call_leaf(&mut ctx, entry, CODE, m.fns[0]);
            assert_eq!(ctx.depth, depth);
            assert!(!ctx.unwinding);
            if depth == u32::MAX {
                assert_eq!(pc, entry);
                assert_eq!(ctx.cpu.regs.esp, STACK);
                assert_eq!(ctx.cpu.regs.eax, 0);
                assert_eq!(ctx.cpu.flags, runtime::Flags::CF | runtime::Flags::DF);
            } else {
                assert_eq!(pc, DONE);
                assert_eq!(ctx.cpu.regs.esp, STACK + 4);
                // A side entry preserves the flags, the function's own clears DF.
                assert_eq!(ctx.cpu.regs.eax, if entry == CODE { 1 } else { 2 });
                let down = ctx.cpu.flags.contains(runtime::Flags::DF);
                assert_eq!(down, entry != CODE);
            }
        }
    }
}

#[test]
fn tc_stack_add_window_inputs() {
    let _serial = crate::tests_exec::serial();
    let code = assemble(
        &b(|a| {
            a.add(esp, 12)?;
            a.ret()
        }),
        CODE,
        "tc_stack_add_window_inputs",
    );
    let blocks = blocks_of(&code, CODE, &[]);
    let refs = blocks
        .iter()
        .map(|(pc, v)| (*pc, &v[..]))
        .collect::<Vec<_>>();
    let mut r = front::tcfn::lower(&front::tcfn::form(CODE, &refs).unwrap()).0;
    // Recombine the same carry and packed flags inside an x87 window.
    // Its outlined copy receives those operands but neither the original
    // stack pointer nor the intermediate parity bit.
    use ir::{Bin, Op, Target, X87};
    let ops = &mut r.blocks[0].ops;
    let Op::Br(Target::Out(mut x)) = ops.pop().unwrap() else {
        panic!()
    };
    let Op::Bin(Bin::Or, kept, new) = ops[x.state[ir::P_FLAGS as usize] as usize] else {
        panic!()
    };
    let update = ops[new as usize].clone();
    let c = ops.len() as u32;
    ops.push(Op::Const(1));
    ops.push(Op::X87(X87::PushI32(c)));
    let v = ops.len() as u32;
    ops.push(update);
    ops.push(Op::X87(X87::Pop));
    x.state[ir::P_FLAGS as usize] = ops.len() as u32;
    ops.push(Op::Bin(Bin::Or, kept, v));
    ops.push(Op::Br(Target::Out(x)));
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let ll = llvm::module_tc(&[&r], &|_| None);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_stack_add_window_inputs",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for top in [8, 0] {
        ctx.cpu.regs.esp = STACK - 12;
        ctx.cpu.fpu.st_top = top;
        ctx.memory.write::<u32>(STACK, DONE);
        assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), DONE);
        assert_eq!(ctx.cpu.regs.esp, STACK + 4);
        assert_eq!(ctx.cpu.flags.bits() & 0x8c5, 4);
    }
}

#[test]
fn tc_stack_add_flags() {
    let values = [
        0,
        3,
        STACK,
        0x7fff_fff3,
        0x7fff_fff4,
        0x8000_0000,
        0xffff_fff3,
        0xffff_fff4,
        u32::MAX,
    ];
    // A prior stack adjustment can cross either boundary itself.
    // Supply the same inputs to ADD after advancing or backing up SP.
    for (offset, delta) in [(0i32, 12i32), (0, 0), (0, -12), (24, 12), (-12, 12)] {
        let body = b(move |a| {
            if offset != 0 {
                a.lea(esp, dword_ptr(esp + offset))?;
            }
            a.add(esp, delta)?;
            a.mov(ebx, esp)?;
            a.mov(esp, STACK)?;
            a.ret()
        });
        check_ir(
            &format!("tc_stack_add_flags_{offset}_{delta}"),
            vec![fun("stack add", body, vec![])],
            values.len(),
            &Hooks {
                prep: &|k, ctx| ctx.cpu.regs.esp = values[k].wrapping_sub_signed(offset),
                ..Hooks::none()
            },
            |ll| {
                assert_eq!(
                    ll.contains("lowsp") && ll.contains("highsp"),
                    offset >= 0 && delta > 0
                );
            },
        );
    }
}

#[test]
fn tc_sbb_carry() {
    let cases = (0..13)
        .map(|op| {
            let body = b(move |a| {
                a.bt(ebx, 0)?;
                match op {
                    0 => a.sbb(eax, edx)?,
                    1 => a.sbb(ax, dx)?,
                    2 => a.sbb(al, dl)?,
                    3 => a.sbb(ah, dh)?,
                    4 => a.sbb(ax, -1i32)?,
                    5 => a.sbb(al, 0xffu32)?,
                    6 => a.sbb(eax, eax)?,
                    7 => a.sbb(al, 0)?,
                    8 => a.sbb(ah, 0)?,
                    9 => a.sbb(ax, 0)?,
                    10 => a.sbb(eax, 0)?,
                    11 => {
                        a.sbb(eax, 0)?;
                        a.sbb(edx, 0)?;
                    }
                    _ => {
                        a.cmp(eax, edx)?;
                        a.sbb(eax, eax)?;
                        a.sbb(eax, -1i32)?;
                    }
                }
                a.ret()
            });
            fun(&format!("sbb {op}"), body, vec![])
        })
        .collect();
    let values = [
        0,
        1,
        u32::MAX,
        0x8000_0000,
        0x7fff_ffff,
        0x7fff,
        0x8000,
        0x80,
        0xff,
        0xff01,
    ];
    check_ir(
        "tc_sbb_carry",
        cases,
        values.len() * values.len() * 2,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ebx = (k & 1) as u32;
                ctx.cpu.regs.eax = values[k / 2 % values.len()];
                ctx.cpu.regs.edx = values[k / 2 / values.len()];
            },
            ..Hooks::none()
        },
        |_| {},
    );
}

#[test]
fn tc_leaf_overflow() {
    let cases = (0..8)
        .map(|op| {
            let body = b(move |a| {
                match op {
                    0 => a.add(eax, edx)?,
                    1 => a.sub(eax, edx)?,
                    2 => a.add(ax, dx)?,
                    3 => a.sub(al, dl)?,
                    6 => a.imul_2(eax, edx)?,
                    7 => a.imul_2(ax, dx)?,
                    4 => {
                        a.stc()?;
                        a.adc(eax, edx)?;
                    }
                    _ => {
                        a.stc()?;
                        a.sbb(eax, edx)?;
                    }
                }
                a.ret()
            });
            fun(&format!("overflow {op}"), body, vec![])
        })
        .collect();
    let values = [0, 1, u32::MAX, 0x8000_0000, 0x7fff_ffff, 0x7fff, 0x80];
    check_ir(
        "tc_leaf_overflow",
        cases,
        values.len() * values.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = values[k % values.len()];
                ctx.cpu.regs.edx = values[k / values.len()];
            },
            ..Hooks::none()
        },
        |ll| {
            for op in ["sadd", "ssub", "smul"] {
                let name = format!("@llvm.{op}.with.overflow.i32(");
                assert_eq!(ll.matches(&name).count(), 2, "one call and declaration");
            }
        },
    );
}

/// Lower exactly the bytes installed for the interpreter.
pub(crate) fn install_leaf(ctx: &mut Context, pc: u32, body: Asm) -> ir::Region {
    let code = assemble(&body, pc, "tc_linked_call");
    assert!(code.len() <= SPAN as usize);
    ctx.memory.bytes[pc as usize..][..code.len()].copy_from_slice(&code);
    lower_leaf_code(pc, &code)
}

/// Compare a linked module with guest execution up to the same boundary,
/// including a blocked CALL (before the target) or a redirected RET.
/// Return whether the compiled run used an interpreted dispatch fallback.
pub(crate) fn check_linked_call(
    ctx: &mut Context,
    m: &Loaded,
    entry: u32,
    target: u32,
    prep: impl Fn(&mut Context),
) -> bool {
    let reset = |ctx: &mut Context| {
        init(ctx, 2);
        ctx.depth = 2;
        ctx.unwinding = false;
        prep(ctx);
    };
    reset(ctx);
    let pc = interp_until(ctx, entry, 500_000, Some(target)).unwrap();
    assert_eq!(pc, target);
    let expected = out(ctx, pc);
    reset(ctx);
    STEPS.set(0);
    let pc = runtime::tcir::enter(ctx, entry, CODE, m.fns[0]);
    assert_eq!((ctx.depth, ctx.unwinding), (2, target != DONE));
    let bad = compare(
        &out(ctx, pc),
        &expected,
        ARITH,
        stored_fp(0, m.x87),
        0xffff,
        m.leftovers,
    );
    assert!(bad.is_empty(), "linked call to {target:#x}: {bad:?}");
    STEPS.get() != 0
}

/// The linked code at `entry`, and the interpreter from where it leaves (a call refused at the
/// depth bound), against the interpreter alone, to `DONE`. Gives where it left.
pub(crate) fn check_linked_rest(
    ctx: &mut Context,
    m: &Loaded,
    entry: u32,
    prep: impl Fn(&mut Context),
) -> u32 {
    let reset = |ctx: &mut Context| {
        init(ctx, 2);
        ctx.depth = 2;
        ctx.unwinding = false;
        prep(ctx);
    };
    reset(ctx);
    let pc = interp_until(ctx, entry, 500_000, Some(DONE)).unwrap();
    // As the interpreter hands the x87 stack back where compiled code goes on after it.
    ctx.cpu.fpu.to_plain();
    let expected = out(ctx, pc);
    reset(ctx);
    let left = runtime::tcir::enter(ctx, entry, CODE, m.fns[0]);
    assert_eq!((ctx.depth, ctx.unwinding), (2, left != DONE));
    ctx.unwinding = false;
    let mut pc = left;
    let mut budget = 500_000usize;
    while pc != DONE {
        assert!(
            budget > 0,
            "left at {left:#x}: interpreter: no return to DONE"
        );
        let before = STEPS.get();
        pc = interp_until(ctx, pc, budget, Some(DONE)).unwrap();
        budget = budget.saturating_sub((STEPS.get() - before) as usize);
    }
    ctx.cpu.fpu.to_plain();
    let bad = compare(
        &out(ctx, pc),
        &expected,
        ARITH,
        stored_fp(0, m.x87),
        0xffff,
        m.leftovers,
    );
    assert!(bad.is_empty(), "left at {left:#x}: {bad:?}");
    left
}

#[test]
fn tc_inline_repeated_child() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ebx, 3)?;
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let helper = install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            a.add(eax, 1)?;
            a.call(CHILD as u64)?;
            a.add(eax, edx)?;
            a.call(CHILD as u64)?;
            a.ret()
        }),
    );
    let child = install_leaf(
        &mut ctx,
        CHILD,
        b(|a| {
            a.mov(dword_ptr(edi), esi)?;
            a.add(edx, eax)?;
            a.ret()
        }),
    );
    let emit = |inner: &ir::Region, resolve_child| {
        llvm::module_tc_linked(
            &caller,
            &[(HELPER, &helper), (CHILD, inner)].into(),
            &|pc| (pc != CHILD || resolve_child).then(|| format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let mut split = child.clone();
    split.split = true;
    // The same child with a call of its own: no leaf.
    let calls = b(|a| {
        a.mov(dword_ptr(edi), esi)?;
        a.add(edx, eax)?;
        a.call((CHILD + SPAN) as u64)?;
        a.ret()
    });
    let calls = lower_leaf_code(CHILD, &assemble(&calls, CHILD, "tc_inline_repeated_child"));
    // The helper alone is still cloned, as a wrapper called in a loop.
    for ll in [emit(&split, true), emit(&child, false), emit(&calls, true)] {
        assert!(ll.contains("define internal i64 @t_1200("));
        assert!(!ll.contains("define internal i64 @t_1400("));
    }
    let ll = emit(&child, true);
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("define internal i64 @t_1400("));
    assert_eq!(ll.matches("call i64 @t_1400(ptr %leaf_regs").count(), 2);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_repeated_child",
        &[CODE],
    ) else {
        return;
    };
    // Check depth rejection at either level and an aliased store
    // redirecting either return. The normal path executes six calls.
    for (limit, dest, target) in [
        (2, DATA, HELPER),
        (3, DATA, CHILD),
        (4, DATA, DONE),
        (5, STACK - 4, DATA),
        (5, STACK - 8, DATA),
    ] {
        unsafe { *m.limit = limit };
        for seed in [0, 0x7fff_ffff, u32::MAX] {
            assert!(!check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                ctx.cpu.regs.edi = dest;
                ctx.cpu.regs.esi = DATA;
                ctx.cpu.regs.eax = seed;
                ctx.cpu.regs.edx = 1;
            }));
        }
    }
}

#[test]
fn tc_inline_retry_child() {
    let _serial = crate::tests_exec::serial();
    const WRAP: u32 = CODE + SPAN;
    const CHILD: u32 = WRAP + SPAN;
    const FIRST: u32 = CHILD + SPAN;
    const SECOND: u32 = FIRST + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            a.push(ebx)?;
            a.call(WRAP as u64)?;
            a.add(esp, 4)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let wrapper = install_leaf(
        &mut ctx,
        WRAP,
        b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.push(eax)?;
            a.stc()?;
            a.call(CHILD as u64)?;
            a.add(esp, 4)?;
            a.ret()
        }),
    );
    let inner = |pc: u32| {
        b(move |a| {
            let mut again = a.create_label();
            a.mov(ebp, 2)?;
            a.set_label(&mut again)?;
            a.call(FIRST as u64)?;
            a.dec(ebp)?;
            a.jnz(again)?;
            a.call(pc as u64)?;
            a.ret()
        })
    };
    let child = install_leaf(&mut ctx, CHILD, inner(SECOND));
    install_leaf(
        &mut ctx,
        FIRST,
        b(|a| {
            a.mov(dword_ptr(edi), esi)?;
            a.add(ebx, eax)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        SECOND,
        b(|a| {
            a.add(ebx, dword_ptr(esp + 8))?;
            a.ret()
        }),
    );
    let emit = |r: &ir::Region| {
        llvm::module_tc_linked(
            &caller,
            &[(WRAP, &wrapper), (CHILD, r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    for pc in [WRAP, CHILD, CODE] {
        assert!(!emit(&lower_leaf(CHILD, inner(pc))).contains("define internal i64 @t_1400("));
    }
    let ll = emit(&child);
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("define internal i64 @t_1400("));
    let Some(m) = load(
        &ll,
        &stubs(&[FIRST, SECOND].into()),
        "tc_inline_retry_child",
        &[CODE],
    ) else {
        return;
    };
    // Redirect each of the three nested returns by aliasing its stack slot.
    for (limit, dest, target) in [
        (2, DATA, WRAP),
        (3, DATA, CHILD),
        (4, DATA, DONE),
        (4, STACK - 8, DATA),
        (4, STACK - 16, DATA),
        (4, STACK - 20, DATA),
    ] {
        unsafe { *m.limit = limit };
        let calls = check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
            ctx.cpu.regs.edi = dest;
            ctx.cpu.regs.esi = DATA;
            ctx.cpu.regs.ebx = 0x7fff_ffff;
        });
        assert_eq!(calls, limit == 4);
    }
}

#[test]
fn tc_inline_thread_base() {
    check_inline_thread_base(false);
}

#[test]
fn tc_inline_thread_bypass() {
    check_inline_thread_base(true);
}

fn check_inline_thread_base(calls: bool) {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const FIRST: u32 = HELPER + SPAN;
    const SECOND: u32 = FIRST + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(move |a| {
            if calls {
                let mut again = a.create_label();
                a.mov(ecx, 2)?;
                a.set_label(&mut again)?;
                for _ in 0..4 {
                    a.stc()?;
                    a.call(HELPER as u64)?;
                    a.adc(edx, eax)?;
                }
                a.dec(ecx)?;
                a.jnz(again)?;
                return a.ret();
            }
            a.stc()?;
            a.call(HELPER as u64)?;
            a.adc(edx, eax)?;
            a.ret()
        }),
    );
    let helper = install_leaf(
        &mut ctx,
        HELPER,
        b(move |a| {
            a.mov(eax, dword_ptr(esi).fs())?;
            if calls {
                let mut skip = a.create_label();
                a.test(ebx, ebx)?;
                a.jz(skip)?;
                a.call(FIRST as u64)?;
                a.call(SECOND as u64)?;
                a.set_label(&mut skip)?;
            }
            a.mov(dword_ptr(esi).fs(), edi)?;
            a.add(eax, ebx)?;
            a.ret()
        }),
    );
    if calls {
        install_leaf(
            &mut ctx,
            FIRST,
            b(|a| {
                a.add(eax, ebx)?;
                a.ret()
            }),
        );
        install_leaf(
            &mut ctx,
            SECOND,
            b(|a| {
                a.xor(edx, eax)?;
                a.ret()
            }),
        );
    }
    let emit = |target: &ir::Region| {
        llvm::module_tc_linked(
            &caller,
            &[(HELPER, target)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let mut split = helper.clone();
    split.split = true;
    assert!(!emit(&split).contains("define internal i64 @t_1200("));
    if calls {
        let mut cycle = helper.clone();
        for op in cycle.blocks.iter_mut().flat_map(|b| &mut b.ops) {
            if matches!(*op, ir::Op::Const(FIRST)) {
                *op = ir::Op::Const(CODE);
            }
        }
        assert!(!emit(&cycle).contains("define internal i64 @t_1200("));
    }
    let ll = emit(&helper);
    assert!(ll.contains("define internal i64 @t_1200("), "{ll}");
    assert!(!ll.contains("%leaf_regs"), "{ll}");
    let Some(m) = load(
        &ll,
        &stubs(&if calls {
            [FIRST, SECOND].into()
        } else {
            BTreeSet::new()
        }),
        "tc_inline_thread_base",
        &[CODE],
    ) else {
        return;
    };
    for (limit, base, index, target) in [
        (2, DATA, 4, HELPER),
        (4, DATA, 4, DONE),
        (4, 0xffff_fff0, DATA + 16, DONE),
        (4, STACK - 8, 4, DATA),
    ] {
        // An alias with the return PC redirects execution from the helper.
        unsafe { *m.limit = limit };
        for arg in [0, u32::MAX] {
            let nested = check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                ctx.cpu.regs.fs_base = base;
                ctx.cpu.regs.esi = index;
                ctx.cpu.regs.edi = DATA;
                ctx.cpu.regs.ebx = arg;
            });
            assert_eq!(nested, calls && arg != 0 && target != HELPER);
            assert_eq!(ctx.cpu.regs.fs_base, base);
        }
    }
}

#[test]
fn tc_promoted_method() {
    let _serial = crate::tests_exec::serial();
    const METHOD: u32 = CODE + SPAN;
    const OTHER: u32 = METHOD + SPAN;
    const CHILD: u32 = OTHER + SPAN;
    const VTABLE: u32 = DATA + 64;
    fn method(ctx: &mut Context, pc: u32) -> u32 {
        interp(ctx, pc, 100).unwrap()
    }
    unsafe extern "C" fn cached(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, METHOD, method) }
    }
    for (table, guarded) in [(false, false), (true, false), (false, true)] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(&[(METHOD, method), (OTHER, method), (CHILD, method)]),
        );
        let caller = install_leaf(
            &mut ctx,
            CODE,
            b(move |a| {
                a.cmp(ecx, 9)?;
                if guarded {
                    // Preserve the incoming flags at the callback and
                    // keep an uncommitted GPR on one incoming edge.
                    let mut call = a.create_label();
                    a.je(call)?;
                    a.mov(ebx, 0xfeedfaceu32)?;
                    a.set_label(&mut call)?;
                }
                if table {
                    a.mov(dword_ptr(edi), VTABLE)?;
                    a.mov(edx, dword_ptr(esi))?;
                    a.call(dword_ptr(edx + 4))?;
                } else {
                    a.mov(dword_ptr(edi + 8), METHOD)?;
                    a.call(dword_ptr(esi + 8))?;
                }
                a.adc(edi, 0)?;
                a.ret()
            }),
        );
        let leaf = install_leaf(
            &mut ctx,
            METHOD,
            b(move |a| {
                if guarded {
                    let mut bypass = a.create_label();
                    a.test(edx, edx)?;
                    a.jz(bypass)?;
                    a.call(CHILD as u64)?;
                    a.set_label(&mut bypass)?;
                }
                let mut done = a.create_label();
                a.test(ebp, ebp)?;
                a.jz(done)?;
                a.mov(dword_ptr(esp), ebp)?;
                a.set_label(&mut done)?;
                a.add(eax, 3)?;
                a.ret()
            }),
        );
        install_leaf(
            &mut ctx,
            OTHER,
            b(|a| {
                a.sub(eax, 3)?;
                a.ret()
            }),
        );
        if guarded {
            install_leaf(
                &mut ctx,
                CHILD,
                b(|a| {
                    a.add(ebx, eax)?;
                    a.xor(eax, edi)?;
                    a.ret()
                }),
            );
        }
        ctx.memory.write::<u32>(VTABLE + 4, METHOD);
        let regions = [caller, leaf];
        let plan = llvm::Indirect::new(&regions, ctx.memory.bytes, |_| true);
        assert_eq!(plan.targets(), BTreeSet::from([METHOD]), "table {table}");
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let (ll, _) = llvm::module_tc_linked(
            &regions[0],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        );
        assert!(ll.contains("call i32 @tcic_1200("));
        assert!(ll.contains("define internal i64 @t_1200("));
        assert!(ll.contains("call i32 @tcir_dispatch("));
        let mut support = if guarded {
            assert!(ll.lines().any(|line| {
                line.contains("call i64 @t_1200")
                    && line.contains("(ptr %st, ptr %leaf_regs, ptr %mem")
            }));
            assert!(ll.contains("call i32 @tcir_call_nested("));
            stubs(&BTreeSet::from([CHILD]))
        } else {
            stubs(&BTreeSet::new())
        };
        support += &format!(
            "define i32 @tcic_1200(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
            cached as *const () as usize
        );
        let Some(m) = load(&ll, &support, "tc_promoted_method", &[CODE]) else {
            return;
        };
        // First dispatch fills the binding cache. A warm hit, including
        // a redirect, must execute without calling the interpreter.
        for (slot, redirect, limit, target, fallback, nested) in [
            (METHOD, 0, 3, DONE, true, false),
            (METHOD, 0, 3, DONE, false, false),
            (METHOD, DONE - 4, 3, DONE - 4, false, false),
            (METHOD, 0, 2, METHOD, false, false),
            (METHOD, 0, 4, DONE, guarded, true),
            (METHOD, DONE - 4, 4, DONE - 4, guarded, true),
            (OTHER, 0, 3, DONE, true, false),
        ] {
            unsafe { *m.limit = limit };
            let dispatched = check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                ctx.cpu.regs.eax = u32::MAX - 1;
                // ESI normally aliases EDI. A different receiver can carry
                // another callback, or the guest can patch a vtable slot.
                if table || slot == METHOD {
                    ctx.cpu.regs.esi = ctx.cpu.regs.edi;
                } else {
                    ctx.memory.write::<u32>(DATA + 8, slot);
                }
                ctx.cpu.regs.ebp = redirect;
                if guarded {
                    ctx.cpu.regs.edx = u32::from(nested);
                }
                ctx.memory.write::<u32>(VTABLE + 4, slot);
            });
            assert_eq!(dispatched, fallback);
        }
    }
}

#[test]
fn tc_callback_loop_entries() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    const OTHER: u32 = LEAF + SPAN;
    fn method(ctx: &mut Context, pc: u32) -> u32 {
        interp(ctx, pc, 100).unwrap()
    }
    unsafe extern "C" fn cached(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, LEAF, method) }
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(LEAF, method), (OTHER, method)]),
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(dword_ptr(edi + 8), LEAF)?;
            a.set_label(&mut again)?;
            // More sites than an ordinary short caller can split.
            for _ in 0..9 {
                a.call(dword_ptr(esi + 8))?;
            }
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    // A guarded nested call borrows a checked-target mask, so every
    // entry has to keep the same signature even for this long loop.
    let guarded = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            let mut bypass = a.create_label();
            a.test(edx, edx)?;
            a.jz(bypass)?;
            a.call(OTHER as u64)?;
            a.set_label(&mut bypass)?;
            a.add(eax, 3)?;
            a.ret()
        }),
    );
    {
        let regions = [caller.clone(), guarded];
        let plan = llvm::Indirect::new(&regions, ctx.memory.bytes, |_| true);
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let ll = llvm::module_tc_linked(
            &regions[0],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        )
        .0;
        assert!(!ll.contains("define internal i64 @t_1000_resume("));
        assert!(ll.contains("call i32 @tcic_1200("));
        assert!(ll.contains("ptr %leaf_regs, ptr %checked, ptr %mem"));
    }
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            let mut done = a.create_label();
            a.test(ebp, ebp)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.add(eax, 3)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        OTHER,
        b(|a| {
            a.sub(eax, 3)?;
            a.ret()
        }),
    );
    let resume = caller
        .blocks
        .iter()
        .find_map(|b| match b.ops.last()? {
            ir::Op::Call(c) => Some(c.exit.next),
            _ => None,
        })
        .unwrap();
    let regions = [caller, leaf];
    let plan = llvm::Indirect::new(&regions, ctx.memory.bytes, |_| true);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan).0;
    let mut split = regions[0].clone();
    split.split = true;
    assert!(!emit(&split).contains("define internal i64 @t_1000_resume("));
    let ll = emit(&regions[0]);
    assert!(ll.contains("define internal i64 @t_1000_resume("));
    assert!(ll.contains("call i32 @tcic_1200("));
    let support = format!(
        "{}define i32 @tcic_1200(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
        stubs(&BTreeSet::new()),
        cached as *const () as usize
    );
    let Some(m) = load(&ll, &support, "tc_callback_loop_entries", &[CODE]) else {
        return;
    };
    for (entry, slot, redirect, limit, target, fallback) in [
        (CODE, LEAF, 0, 3, DONE, true),
        (CODE, LEAF, 0, 3, DONE, false),
        (resume, LEAF, 0, 3, DONE, false),
        (CODE, LEAF, DONE - 4, 3, DONE - 4, false),
        (resume, LEAF, 0, 2, LEAF, false),
        (CODE, LEAF, 0, 2, LEAF, false),
        (CODE, OTHER, 0, 3, DONE, true),
    ] {
        unsafe { *m.limit = limit };
        let dispatched = check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.eax = u32::MAX - 1;
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.ebp = redirect;
            ctx.memory.write::<u32>(DATA + 8, slot);
        });
        assert_eq!(dispatched, fallback, "{entry:#x} → {slot:#x}");
    }
}

#[test]
fn tc_callback_byte_flags() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    fn method(ctx: &mut Context, pc: u32) -> u32 {
        interp(ctx, pc, 100).unwrap()
    }
    unsafe extern "C" fn cached(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, LEAF, method) }
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(LEAF, method)]),
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.mov(dword_ptr(edi + 8), LEAF)?;
            a.call(dword_ptr(esi + 8))?;
            a.ret()
        }),
    );
    let mut regions = [
        caller,
        install_leaf(
            &mut ctx,
            LEAF,
            b(|a| {
                a.std()?;
                a.sub(al, cl)?;
                a.ret()
            }),
        ),
    ];
    let emit = |regions: &[ir::Region]| {
        let plan = llvm::Indirect::new(regions, ctx.memory.bytes, |_| true);
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        llvm::module_tc_linked(&regions[0], &by_pc, &|_| None, &plan).0
    };
    let ll = emit(&regions);
    assert_eq!(ll.matches("@tcir_byte_flags = private").count(), 1);
    assert!(ll.contains("ptr @tcir_byte_flags,"));
    assert!(!llvm::module_tc(&[&regions[1]], &|_| None).contains("@tcir_byte_flags"));
    // Parity always uses the low byte, even for wider results. Refuse a
    // different sign mask even when the other parts still look canonical.
    let sign = regions[1].blocks[0]
        .ops
        .iter_mut()
        .find(|op| matches!(op, ir::Op::Const(128)))
        .unwrap();
    *sign = ir::Op::Const(0x8000);
    assert!(!emit(&regions).contains("@tcir_byte_flags"));
    let support = format!(
        "{}define i32 @tcic_1200(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
        stubs(&BTreeSet::new()),
        cached as *const () as usize
    );
    let Some(m) = load(&ll, &support, "tc_callback_byte_flags", &[CODE]) else {
        return;
    };
    // Prime the cache and exercise all 256 results on the promoted path,
    // including transitions through carry and signed overflow.
    for x in 0..=256 {
        for y in [0, 1, 128] {
            let dispatched = check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                ctx.cpu.regs.eax = 0x8000_0000 | (x & 255);
                ctx.cpu.regs.ecx = 0xffff_0000 | y;
                ctx.memory.write::<u32>(DATA + 8, LEAF);
            });
            assert_eq!(dispatched, x == 0 && y == 0);
            assert!(ctx.cpu.flags.contains(runtime::Flags::DF));
        }
    }
}

/// The analysis predicts the callback of a slot that a setter fills. tc's
/// shim compares it with the actual target: a slot that holds another
/// function by then calls that one.
#[test]
fn tc_static_callback_prediction() {
    let _serial = crate::tests_exec::serial();
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    const CALLBACK: u32 = CODE + SPAN;
    const OTHER: u32 = CALLBACK + SPAN;
    const SETTER: u32 = OTHER + SPAN;
    const INIT: u32 = SETTER + SPAN;
    static HITS: AtomicU32 = AtomicU32::new(0);
    fn method(ctx: &mut Context, pc: u32) -> u32 {
        interp(ctx, pc, 100).unwrap()
    }
    // As tc writes it (tc/src/codegen/tcir.rs), and the hits counted.
    unsafe extern "C-unwind" fn shim(st: *mut u8, target: u32) -> u32 {
        unsafe {
            if target == CALLBACK && runtime::tcir::cached_leaf(st, CALLBACK, method) != 0 {
                HITS.fetch_add(1, Relaxed);
                return runtime::tcir::shim(st, CALLBACK, method);
            }
            runtime::tcir::tcir_dispatch(st, target)
        }
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(CALLBACK, method), (OTHER, method)]),
    );
    let regions = [
        install_leaf(
            &mut ctx,
            CODE,
            b(|a| {
                a.mov(eax, dword_ptr(DATA))?;
                a.call(dword_ptr(eax + 4))?;
                a.adc(eax, ebx)?;
                a.ret()
            }),
        ),
        install_leaf(
            &mut ctx,
            CALLBACK,
            b(|a| {
                a.add(eax, 1)?;
                a.ret()
            }),
        ),
        install_leaf(
            &mut ctx,
            OTHER,
            b(|a| {
                a.sub(eax, 17)?;
                a.ret()
            }),
        ),
        install_leaf(
            &mut ctx,
            SETTER,
            b(|a| {
                a.mov(ecx, dword_ptr(esp + 8))?;
                a.mov(dword_ptr(eax + 4), ecx)?;
                a.ret()
            }),
        ),
        install_leaf(
            &mut ctx,
            INIT,
            b(|a| {
                a.push(CALLBACK as i32)?;
                a.push(0)?;
                a.call(SETTER as u64)?;
                a.add(esp, 8)?;
                a.ret()
            }),
        ),
    ];
    let hints = llvm::Callbacks::new(&regions).sites();
    assert_eq!(hints.values().collect::<Vec<_>>(), [&vec![CALLBACK]]);
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    let shims = plan.bind_profile(&regions, &hints, |_| true);
    let name = &shims[&vec![CALLBACK]];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let ll = llvm::module_tc_linked(&regions[0], &by_pc, &|_| None, &plan).0;
    assert!(ll.contains(&format!("call i32 @{name}(ptr %st, i32 %")));
    let support = format!(
        "{}define i32 @{name}(ptr %st, i32 %t) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st, i32 %t)\n  ret i32 %r\n}}\n",
        stubs(&BTreeSet::new()),
        shim as *const () as usize
    );
    let Some(m) = load(&ll, &support, "tc_static_callback_prediction", &[CODE]) else {
        return;
    };
    // The first call of a function fills the dispatch cache.
    for (pc, hits) in [
        (CALLBACK, 0),
        (CALLBACK, 1),
        (OTHER, 0),
        (OTHER, 0),
        (CALLBACK, 1),
    ] {
        HITS.store(0, Relaxed);
        check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
            ctx.memory.write::<u32>(DATA, DATA + 16);
            ctx.memory.write::<u32>(DATA + 20, pc);
        });
        assert_eq!(HITS.load(Relaxed), hits, "{pc:#x}");
    }
}

#[test]
fn tc_private_callback_latch() {
    let _serial = crate::tests_exec::serial();
    const FIRST: u32 = CODE + SPAN;
    const SECOND: u32 = FIRST + SPAN;
    const OTHER: u32 = SECOND + SPAN;
    fn method(ctx: &mut Context, pc: u32) -> u32 {
        interp(ctx, pc, 100).unwrap()
    }
    unsafe extern "C" fn cached<const PC: u32>(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, PC, method) }
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(FIRST, method), (SECOND, method), (OTHER, method)]),
    );
    let caller = |write| {
        b(move |a| {
            let mut again = a.create_label();
            a.mov(dword_ptr(edi + 8), FIRST)?;
            a.mov(dword_ptr(ebp + 8), SECOND)?;
            a.set_label(&mut again)?;
            a.call(dword_ptr(esi + 8))?;
            a.dec(ecx)?;
            a.mov(al, byte_ptr(eax + 4))?;
            if write {
                a.mov(byte_ptr(edi + 4), al)?;
            }
            a.jnz(again)?;
            a.ret()
        })
    };
    let first = install_leaf(
        &mut ctx,
        FIRST,
        b(|a| {
            let mut done = a.create_label();
            a.mov(eax, edi)?;
            a.not(byte_ptr(eax + 4))?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            // A redirect must not evaluate the following guest load.
            a.mov(eax, -32)?;
            a.set_label(&mut done)?;
            a.stc()?;
            a.ret()
        }),
    );
    let second = install_leaf(
        &mut ctx,
        SECOND,
        b(|a| {
            a.mov(eax, ebp)?;
            a.xor(byte_ptr(eax + 4), 31)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        OTHER,
        b(|a| {
            a.mov(eax, edx)?;
            a.ret()
        }),
    );
    let emit = |r: ir::Region| {
        let regions = [r, first.clone(), second.clone()];
        let plan = llvm::Indirect::new(&regions, &[], |_| true);
        assert_eq!(plan.targets(), BTreeSet::from([FIRST, SECOND]));
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        llvm::module_tc_linked(
            &regions[0],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        )
        .0
    };
    assert!(!emit(lower_leaf(CODE, caller(true))).contains("callback_latch"));
    let r = install_leaf(&mut ctx, CODE, caller(false));
    let resume = r
        .blocks
        .iter()
        .find_map(|b| match b.ops.last()? {
            ir::Op::Call(c) => Some(c.exit.next),
            _ => None,
        })
        .unwrap();
    let ll = emit(r);
    assert_eq!(ll.matches("label %b1_callback_latch").count(), 2);
    let mut support = stubs(&BTreeSet::new());
    for (pc, f) in [
        (FIRST, cached::<FIRST> as *const ()),
        (SECOND, cached::<SECOND> as *const ()),
    ] {
        support += &format!(
            "define i32 @tcic_{pc:x}(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
            f as usize
        );
    }
    let Some(m) = load(&ll, &support, "tc_private_callback_latch", &[CODE]) else {
        return;
    };
    for (entry, slot, redirect, limit, target, fallback) in [
        (CODE, FIRST, 0, 3, DONE, true),
        (CODE, FIRST, 0, 3, DONE, false),
        (resume, FIRST, 0, 3, DONE, false),
        (CODE, FIRST, DONE - 4, 3, DONE - 4, false),
        (CODE, FIRST, 0, 2, FIRST, false),
        (CODE, SECOND, 0, 3, DONE, true),
        (CODE, SECOND, 0, 3, DONE, false),
        (CODE, OTHER, 0, 3, DONE, true),
    ] {
        unsafe { *m.limit = limit };
        let dispatched = check_linked_call(&mut ctx, &m, entry, target, |ctx| {
            ctx.cpu.regs.eax = if entry == CODE {
                u32::MAX - 32
            } else {
                DATA + 64
            };
            ctx.cpu.regs.ecx = 4;
            ctx.cpu.regs.edi = DATA + 16;
            ctx.cpu.regs.ebp = DATA + 32;
            ctx.cpu.regs.esi = DATA;
            ctx.cpu.regs.edx = DATA + 48;
            ctx.cpu.regs.ebx = redirect;
            ctx.memory.write::<u32>(DATA + 8, slot);
        });
        assert_eq!(dispatched, fallback, "call to {slot:#x}, limit {limit}");
    }

    // A chained callback loop gets a primary copy. Its successor is a
    // single callback whose latch also enters a conditional exchange.
    let both = b(|a| {
        let mut chain = a.create_label();
        let mut again = a.create_label();
        let mut compare = a.create_label();
        let mut step = a.create_label();
        a.mov(dword_ptr(edi + 8), FIRST)?;
        a.mov(dword_ptr(ebp + 8), SECOND)?;
        a.set_label(&mut chain)?;
        a.call(dword_ptr(esi + 8))?;
        a.call(dword_ptr(esi + 8))?;
        a.dec(edx)?;
        a.jnz(chain)?;
        a.set_label(&mut again)?;
        a.call(dword_ptr(esi + 8))?;
        a.dec(ecx)?;
        a.mov(al, byte_ptr(eax + 4))?;
        a.jnz(again)?;
        a.set_label(&mut compare)?;
        a.mov(eax, dword_ptr(esi + 4))?;
        a.mov(edx, dword_ptr(esi))?;
        a.cmp(edx, eax)?;
        a.jle(step)?;
        a.mov(dword_ptr(esi), eax)?;
        a.mov(dword_ptr(esi + 4), edx)?;
        a.set_label(&mut step)?;
        a.add(esi, 4)?;
        a.dec(ebx)?;
        a.jnz(compare)?;
        a.ret()
    });
    let combined = emit(install_leaf(&mut ctx, CODE, both));
    assert_eq!(combined.matches("%exchange_mode = ").count(), 1);
    let Some(both) = load(&combined, &support, "tc_callback_then_exchange", &[CODE]) else {
        return;
    };
    unsafe { *both.limit = 3 };
    check_linked_call(&mut ctx, &both, CODE, DONE, |ctx| {
        ctx.cpu.regs.edi = DATA + 16;
        ctx.cpu.regs.ebp = DATA + 32;
        ctx.cpu.regs.esi = DATA;
        ctx.cpu.regs.edx = 2;
        ctx.cpu.regs.ecx = 2;
        ctx.cpu.regs.ebx = 2;
        ctx.memory.write::<i32>(DATA, i32::MAX);
        ctx.memory.write::<u32>(DATA + 4, 1);
        ctx.memory.write::<u32>(DATA + 8, SECOND);
    });
}

#[test]
fn tc_installed_callback() {
    check_installed_callback(false);
}

#[test]
fn tc_cached_object_callback() {
    check_installed_callback(true);
}

fn check_installed_callback(conditional: bool) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static PROBES: AtomicU32 = AtomicU32::new(0);
    // Occupies the same runtime slot as TARGET.
    const COLLIDE: u32 = 0x2c6d;
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    const CHILD: u32 = TARGET + SPAN;
    const INIT: u32 = CHILD + SPAN;
    fn slow(ctx: &mut Context, _: u32) -> u32 {
        ctx.cpu.regs.edi = ctx.cpu.flags.bits();
        ctx.cpu.regs.eax += 100;
        ctx.pop32()
    }
    fn rebound(ctx: &mut Context, _: u32) -> u32 {
        ctx.cpu.regs.eax += 1000;
        ctx.pop32()
    }
    fn child(ctx: &mut Context, _: u32) -> u32 {
        ctx.cpu.regs.eax += ctx.depth;
        let pc = ctx.pop32();
        match ctx.cpu.regs.edx {
            1 => DATA,
            5 => {
                ctx.lookup_func(COLLIDE).unwrap();
                pc
            }
            2 => {
                ctx.clear_func_cache();
                ctx.funcs = runtime::CodeMap::made(&[(TARGET, rebound), (CHILD, child)]);
                pc
            }
            _ => pc,
        }
    }
    unsafe extern "C" fn cached(st: *mut u8) -> u32 {
        PROBES.fetch_add(1, Relaxed);
        unsafe { runtime::tcir::cached_leaf(st, TARGET, slow) }
    }
    let caller = b(|a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        // The CALL overwrites this comparison's memory input.
        let mut invoke = a.create_label();
        a.cmp(dword_ptr(esp - 4), 7)?;
        a.jne(invoke)?;
        a.stc()?;
        a.set_label(&mut invoke)?;
        a.call(dword_ptr(esi + 12))?;
        a.add(ebx, -1)?;
        a.jnz(again)?;
        a.ret()
    });
    let body = b(move |a| {
        if conditional {
            // Neither the public nor the private copy qualifies
            // as a one-call guarded leaf. Keep the real depth.
            let mut call = a.create_label();
            let mut second = a.create_label();
            a.cmp(edx, 4)?;
            a.jne(call)?;
            a.inc(eax)?;
            a.ret()?;
            a.set_label(&mut call)?;
            a.test(edx, edx)?;
            a.jz(second)?;
            a.call(CHILD as u64)?;
            a.ret()?;
            a.set_label(&mut second)?;
        }
        a.call(CHILD as u64)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(TARGET, slow), (CHILD, child), (COLLIDE, rebound)]),
    );
    let mut regions = [
        install_leaf(&mut ctx, CODE, caller),
        install_leaf(&mut ctx, TARGET, body),
        lower_leaf(
            INIT,
            b(|a| {
                a.mov(dword_ptr(eax + 12), TARGET as i32)?;
                a.call(CODE as u64)?;
                a.ret()
            }),
        ),
    ];
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    assert_eq!(plan.targets(), BTreeSet::from([TARGET]));
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let ll = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan).0;
    assert!(ll.contains("call i32 @tcic_1200("));
    assert!(ll.contains("call i32 @tcc_1400("));
    assert_eq!(ll.contains("%checked = alloca"), conditional);
    assert_eq!(ll.contains("@t_1200(ptr %st, ptr %checked"), conditional);
    if conditional {
        let mut split = regions[0].clone();
        split.split = true;
        let resume = llvm::module_tc_linked(&split, &by_pc, &resolve, &plan).0;
        assert!(!resume.contains("%checked = alloca"));
    }
    assert!(ll.contains("_saved = phi i32"));
    assert!(ll.contains("_cold0_late"));
    regions[1].split = true;
    assert!(
        llvm::Indirect::new(&regions, &[], |_| true)
            .targets()
            .is_empty()
    );

    let glue = format!(
        "{}define i32 @tcic_1200(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
        stubs(&[CHILD].into()),
        cached as *const () as usize
    );
    let Some(m) = load(&ll, &glue, "tc_installed_callback", &[CODE]) else {
        return;
    };
    if conditional {
        // Positive hits can skip the probe, never the depth check.
        unsafe { *m.limit = 3 };
        PROBES.store(0, Relaxed);
        assert!(!check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
            ctx.lookup_func(TARGET).unwrap();
            ctx.cpu.regs.ebx = 3;
            ctx.cpu.regs.edx = 4;
            ctx.memory.write::<u32>(DATA + 12, TARGET);
        }));
        assert_eq!(PROBES.load(Relaxed), 1);
    }
    let funcs = ctx.funcs;
    // Cold dispatch fills the cache. A hit sees a real callback frame.
    // Rebinding inside a nested call must be visible on the next iteration.
    for (warm, mode, limit, target, amount, expected_sp) in [
        (false, 0, 3, DONE, 103, STACK + 4),
        (true, 0, 3, DONE, 6, STACK + 4),
        (true, 2, 3, DONE, 1003, STACK + 4),
        (true, 1, 3, DATA, 3, STACK - 4),
        (true, 5, 3, DONE, 103, STACK + 4),
        (true, 0, 2, TARGET, 0, STACK - 4),
        (true, 3, 2, TARGET, 0, STACK - 4),
    ] {
        init(&mut ctx, 0);
        ctx.funcs = funcs;
        ctx.clear_func_cache();
        if warm {
            ctx.lookup_func(TARGET).unwrap();
        }
        unsafe { *m.limit = limit };
        ctx.depth = 2;
        ctx.unwinding = false;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.ebx = 2;
        ctx.cpu.regs.edx = mode;
        ctx.memory.write::<u32>(DATA + 12, TARGET);
        ctx.memory
            .write::<u32>(STACK - 4, if mode == 3 { 7 } else { 0 });
        PROBES.store(0, Relaxed);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(PROBES.load(Relaxed), if target == DONE { 2 } else { 1 });
        assert_eq!(
            (pc, ctx.cpu.regs.eax, ctx.cpu.regs.esp),
            (target, amount, expected_sp)
        );
        assert_eq!((ctx.depth, ctx.unwinding), (2, target != DONE));
        if target == TARGET {
            let flags = if mode == 3 { 0x45 } else { 0x85 };
            assert_eq!(ctx.cpu.flags.bits() & 0x8c5, flags);
        }
        if !warm {
            assert_eq!(ctx.cpu.regs.edi & 0x8c5, 0x85);
        }
    }
}

#[test]
fn tc_cached_leaf() {
    let _serial = crate::tests_exec::serial();
    use runtime::Flags;
    const LEAF: u32 = CODE + SPAN;
    const OTHER: u32 = LEAF + SPAN;
    const REBIND: u32 = OTHER + SPAN;
    const REDIRECT: u32 = REBIND + SPAN;
    // Same runtime cache slot as LEAF. Check for actual eviction below.
    const COLLIDE: u32 = 0x2c6d;
    const TABLE: u32 = 0x8000;
    static FALLBACK_FLAGS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static WRAPPER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    use std::sync::atomic::Ordering::Relaxed;
    fn leaf(ctx: &mut Context, _: u32) -> u32 {
        WRAPPER.fetch_add(1, Relaxed);
        ctx.cpu.regs.ecx += 1;
        ctx.pop32()
    }
    fn other(ctx: &mut Context, pc: u32) -> u32 {
        if pc == OTHER {
            FALLBACK_FLAGS.store(ctx.cpu.flags.bits(), Relaxed);
        }
        ctx.cpu.regs.ecx += 10;
        ctx.pop32()
    }
    fn rebind(ctx: &mut Context, _: u32) -> u32 {
        ctx.clear_func_cache();
        ctx.funcs = runtime::CodeMap::made(&[(LEAF, other)]);
        ctx.pop32()
    }
    fn redirect(ctx: &mut Context, _: u32) -> u32 {
        ctx.pop32();
        DONE - 4
    }
    unsafe extern "C" fn cached(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, LEAF, leaf) }
    }
    unsafe extern "C" fn collide(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, COLLIDE, other) }
    }
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_cached_leaf");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks
            .iter()
            .map(|(pc, v)| (*pc, &v[..]))
            .collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        front::tcfn::lower(&f).0
    };
    let regions = [
        lower(
            CODE,
            b(|a| {
                let mut again = a.create_label();
                a.set_label(&mut again)?;
                // CALL overwrites the operand of the flag-setting CMP.
                a.cmp(dword_ptr(esp - 4), 1)?;
                a.call(dword_ptr(eax * 4 + TABLE))?;
                let mut skip = a.create_label();
                a.test(ebp, ebp)?;
                a.jz(skip)?;
                a.mov(edx, 1)?;
                a.div(edx)?; // quotient overflows, low 32 bits still EAX
                a.set_label(&mut skip)?;
                let mut resume = a.create_label();
                a.test(esi, esi)?;
                a.jz(resume)?;
                a.xor(esi, esi)?;
                a.call(REBIND as u64)?;
                a.set_label(&mut resume)?;
                a.inc(eax)?;
                a.cmp(eax, ebx)?;
                a.jb(again)?;
                a.ret()
            }),
        ),
        lower(
            LEAF,
            b(|a| {
                a.inc(ecx)?;
                a.ret()
            }),
        ),
        lower(
            COLLIDE,
            b(|a| {
                a.add(ecx, 10)?;
                a.ret()
            }),
        ),
    ];
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let mut image = vec![0u8; TABLE as usize];
    image.extend_from_slice(&LEAF.to_le_bytes());
    image.extend_from_slice(&COLLIDE.to_le_bytes());
    let plan = llvm::Indirect::new(&regions, &image, |_| true);
    assert_eq!(plan.targets(), BTreeSet::from([LEAF, COLLIDE]));
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let (ll, _) = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
    assert!(ll.contains("call i32 @tcic_1200("));
    assert!(ll.contains("call i32 @tcir_dispatch("));
    assert!(ll.contains("%checked = alloca i32"));
    // The parity calculation is on the cold paths, never ahead of the switch.
    assert!(
        ll.lines()
            .any(|l| l.contains("_blocked") && l.contains("call i32 @llvm.ctpop"))
    );
    assert!(
        ll.lines()
            .any(|l| l.contains("_dispatch") && l.contains("call i32 @llvm.ctpop"))
    );
    let mut support = stubs(&BTreeSet::from([REBIND]));
    for (pc, f) in [(LEAF, cached as *const ()), (COLLIDE, collide as *const ())] {
        support += &format!(
            "define i32 @tcic_{pc:x}(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
            f as usize
        );
    }
    // Count the caller's checks separately so the probe itself still
    // obeys memory(read). The test's spin stub only increments a counter.
    assert!(ll.contains("declare i32 @tcic_1200(ptr) nounwind memory(read)"));
    assert!(ll.contains("declare i32 @tcir_dispatch(ptr, i32)\n"));
    let mut instrumented = String::new();
    for line in ll.lines() {
        if line.contains("call i32 @tcic_1200(") {
            instrumented += "  call void @tcir_spin()\n";
        }
        instrumented += line;
        instrumented.push('\n');
    }
    let Some(m) = load(&instrumented, &support, "tc_cached_leaf", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[
            (LEAF, leaf),
            (OTHER, other),
            (REBIND, rebind),
            (REDIRECT, redirect),
            (COLLIDE, other),
        ]),
    );
    ctx.memory.write::<u32>(STACK, DONE);
    WRAPPER.store(0, Relaxed);
    let run = |ctx: &mut Context, targets: &[u32]| {
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK - 4, 0);
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.ebx = targets.len() as u32;
        ctx.cpu.regs.ecx = 0;
        for (i, &target) in targets.iter().enumerate() {
            ctx.memory.write::<u32>(TABLE + i as u32 * 4, target);
        }
        runtime::tcir::enter(ctx, CODE, CODE, m.fns[0])
    };
    let present = |ctx: &mut Context, pc, f| unsafe {
        runtime::tcir::cached_leaf((&raw mut ctx.cpu).cast(), pc, f) == 1
    };
    // First dispatch fills the cache. Only then may the body run inline.
    for _ in 0..2 {
        assert_eq!(run(&mut ctx, &[LEAF]), DONE);
        assert_eq!(ctx.cpu.regs.ecx, 1);
    }
    assert_eq!(WRAPPER.load(Relaxed), 1);
    // Within an invocation repeated hits only probe the cache once.
    unsafe { *m.spins = 0 };
    assert_eq!(run(&mut ctx, &[LEAF; 4]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 4);
    assert_eq!(unsafe { *m.spins }, 1);
    assert_eq!(ctx.cpu.regs.esp, STACK + 4);
    assert!(present(&mut ctx, LEAF, leaf));
    // A handled divide fault can run arbitrary guest code and resume.
    unsafe { *m.spins = 0 };
    ctx.cpu.regs.ebp = 1;
    assert_eq!(run(&mut ctx, &[LEAF; 3]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 3);
    assert_eq!(unsafe { *m.spins }, 3);
    ctx.cpu.regs.ebp = 0;
    // A miss on another promoted PC can evict the first entry. The
    // next LEAF must miss, invoke its wrapper and replace COLLIDE.
    assert_eq!(run(&mut ctx, &[LEAF, COLLIDE]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 11);
    assert!(present(&mut ctx, COLLIDE, other));
    assert!(!present(&mut ctx, LEAF, leaf));
    assert_eq!(run(&mut ctx, &[LEAF, LEAF, COLLIDE, LEAF]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 13);
    assert_eq!(WRAPPER.load(Relaxed), 3);
    assert!(present(&mut ctx, LEAF, leaf));
    assert!(!present(&mut ctx, COLLIDE, other));
    // A changed table entry must select the runtime value.
    let expected = Flags::CF | Flags::PF | Flags::SF; // 0 - 1
    let mask = expected | Flags::ZF | Flags::OF;
    assert_eq!(run(&mut ctx, &[OTHER]), DONE);
    assert_eq!(FALLBACK_FLAGS.load(Relaxed) & mask.bits(), expected.bits());
    assert_eq!(ctx.cpu.regs.ecx, 10);
    assert_eq!(run(&mut ctx, &[LEAF, REDIRECT]), DONE - 4);
    assert!(ctx.unwinding);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.cpu.regs.ecx, 1);
    assert!(present(&mut ctx, LEAF, leaf));
    ctx.depth = u32::MAX;
    assert_eq!(run(&mut ctx, &[LEAF]), LEAF);
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(ctx.cpu.regs.ecx, 0);
    assert!(ctx.unwinding);
    assert_eq!(ctx.cpu.flags & mask, expected);
    assert!(present(&mut ctx, LEAF, leaf));
    ctx.depth = 0;
    unsafe { *m.limit = 0 };
    assert_eq!(run(&mut ctx, &[LEAF]), LEAF);
    assert!(ctx.unwinding);
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(ctx.cpu.flags & mask, expected);
    assert!(present(&mut ctx, LEAF, leaf));
    unsafe { *m.limit = u32::MAX };
    // Both an ordinary direct call and an unrecognized indirect call
    // can replace all code and clear the cache.
    let original = ctx.funcs;
    ctx.cpu.regs.esi = 1;
    assert_eq!(run(&mut ctx, &[LEAF, LEAF]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 11);
    assert!(present(&mut ctx, LEAF, other));
    ctx.funcs = original;
    ctx.clear_func_cache();
    ctx.lookup_func(LEAF).unwrap();
    assert!(present(&mut ctx, LEAF, leaf));
    assert_eq!(run(&mut ctx, &[LEAF, REBIND, LEAF]), DONE);
    assert_eq!(ctx.cpu.regs.ecx, 11);
    assert!(present(&mut ctx, LEAF, other));
    assert!(!present(&mut ctx, LEAF, leaf));
    // A new Context can map the same guest address to different code.
    let mut rebound = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(LEAF, other)]),
    );
    rebound.memory.write::<u32>(STACK, DONE);
    for _ in 0..2 {
        assert_eq!(run(&mut rebound, &[LEAF]), DONE);
        assert_eq!(rebound.cpu.regs.ecx, 10);
    }

    // A guarded callback can reuse its cache check until it invokes
    // a child. The child can replace the previously cached LEAF.
    // A stale positive bit would still select the old body at index 2.
    unsafe extern "C" fn cached_other(st: *mut u8) -> u32 {
        unsafe { runtime::tcir::cached_leaf(st, OTHER, other) }
    }
    for shared in [false, true] {
        let guarded = lower(
            OTHER,
            b(|a| {
                let mut done = a.create_label();
                a.test(edi, edi)?;
                a.jz(done)?;
                a.call(REBIND as u64)?;
                a.set_label(&mut done)?;
                a.add(ecx, 10)?;
                a.ret()
            }),
        );
        let mut table = image.clone();
        table.extend_from_slice(&OTHER.to_le_bytes());
        let mut bodies = regions.to_vec();
        if shared {
            // A single indirect call keeps the primary and resume paths
            // together. The guarded body receives the caller's cache mask.
            bodies[0] = lower(
                CODE,
                b(|a| {
                    let mut again = a.create_label();
                    a.set_label(&mut again)?;
                    a.call(dword_ptr(eax * 4 + TABLE))?;
                    a.inc(eax)?;
                    a.cmp(eax, ebx)?;
                    a.jb(again)?;
                    a.ret()
                }),
            );
        }
        bodies.push(guarded);
        let plan = llvm::Indirect::new(&bodies, &table, |_| true);
        let by_pc = bodies.iter().map(|r| (r.pc, r)).collect();
        let (ll, _) = llvm::module_tc_linked(&bodies[0], &by_pc, &resolve, &plan);
        assert!(ll.contains("call i32 @tcic_1400("));
        assert!(ll.contains("call i32 @tcir_call_nested("));
        let probe = format!(
            "{support}define i32 @tcic_1400(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
            cached_other as *const () as usize,
        );
        let mut instrumented = String::new();
        for line in ll.lines() {
            if line.contains("call i32 @tcic_1400(") {
                instrumented += "  call void @tcir_spin()\n";
            }
            instrumented += line;
            instrumented.push('\n');
        }
        assert_eq!(
            ll.contains("ptr %leaf_regs, ptr %checked, ptr %mem"),
            shared
        );
        let Some(m) = load(&instrumented, &probe, "tc_cached_guarded", &[CODE]) else {
            return;
        };
        ctx.funcs = original;
        ctx.clear_func_cache();
        for (slot, target) in [LEAF, OTHER, LEAF].into_iter().enumerate() {
            ctx.memory.write::<u32>(TABLE + 4 * slot as u32, target);
            ctx.lookup_func(target).unwrap();
        }
        assert!(present(&mut ctx, LEAF, leaf));
        assert!(present(&mut ctx, OTHER, other));
        for (nested, targets, count, probes) in [
            (0, [OTHER; 3], 30, if shared { 1 } else { 3 }),
            (1, [LEAF, OTHER, LEAF], 21, 1),
        ] {
            for (i, pc) in targets.into_iter().enumerate() {
                ctx.memory.write::<u32>(TABLE + 4 * i as u32, pc);
            }
            unsafe { *m.spins = 0 };
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ebx = 3;
            ctx.cpu.regs.ecx = 0;
            ctx.cpu.regs.edi = nested;
            assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), DONE);
            assert_eq!(ctx.cpu.regs.ecx, count);
            assert_eq!(ctx.cpu.regs.esp, STACK + 4);
            assert_eq!(unsafe { *m.spins }, probes);
        }
        assert!(present(&mut ctx, LEAF, other));
    }

    // Integer callbacks can keep register values private on a hit. A
    // fallback must see the updated registers and return its changes.
    for paired in [false, true] {
        let mut plain = regions.clone();
        plain[0] = lower(
            CODE,
            b(move |a| {
                let mut again = a.create_label();
                // Both the initial TEST and the loop's DEC feed the
                // callback. Replay the latter on a miss or interrupt.
                let mut done = a.create_label();
                a.test(esi, esi)?;
                a.jz(done)?;
                a.set_label(&mut again)?;
                if paired {
                    a.push(eax)?;
                }
                a.call(dword_ptr(eax * 4 + TABLE))?;
                if paired {
                    a.push(eax)?;
                    a.call(dword_ptr(edx * 4 + TABLE))?;
                    a.add(esp, 8)?;
                }
                a.lea(eax, ptr(eax + 1))?;
                a.dec(esi)?;
                a.jnz(again)?;
                a.set_label(&mut done)?;
                a.ret()
            }),
        );
        if !paired {
            plain[1] = lower(
                LEAF,
                b(|a| {
                    let mut done = a.create_label();
                    a.add(ecx, 1)?;
                    a.mov(dword_ptr(edi), ebx)?;
                    a.jz(done)?;
                    a.nop()?;
                    a.set_label(&mut done)?;
                    a.ret()
                }),
            );
        }
        let plan = llvm::Indirect::new(&plain, &image, |_| true);
        let by_pc = plain.iter().map(|r| (r.pc, r)).collect();
        let (ll, _) = llvm::module_tc_linked(&plain[0], &by_pc, &resolve, &plan);

        assert!(ll.contains("_cold0_old"), "{ll}");
        assert!(ll.contains("_cold2_old"));
        if paired {
            assert!(
                ll.lines()
                    .any(|l| l.contains("_cold0_old") && l.ends_with("_p6, -8"))
            );
            assert_eq!(ll.matches("@t_1200(ptr %leaf_regs,").count(), 2);
        } else {
            assert!(ll.contains("@t_1200_ret(ptr %leaf_regs,"));
            assert!(
                ll.lines()
                    .any(|l| l.contains("test_return") && l.ends_with(", -2245"))
            );
        }
        let Some(module) = load(&ll, &support, "tc_cached_int", &[CODE]) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            original,
        );
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.lookup_func(LEAF).unwrap();
        // A rejected first call sees the preheader flags, including
        // the sign and parity bits. No decrement has run yet.
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.esi = 0x8000_0003;
        ctx.memory.write::<u32>(TABLE, LEAF);
        unsafe { *module.limit = 0 };
        assert_eq!(
            runtime::tcir::enter(&mut ctx, CODE, CODE, module.fns[0]),
            LEAF
        );
        assert_eq!(ctx.cpu.flags & mask, Flags::SF | Flags::PF);
        assert_eq!(ctx.cpu.regs.esp, STACK - if paired { 8 } else { 4 });
        unsafe { *module.limit = u32::MAX };
        for (middle, end, count) in [(OTHER, DONE, 12), (REDIRECT, DONE - 4, 1)] {
            ctx.unwinding = false;
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.edx = 3;
            ctx.cpu.regs.edi = DATA;
            ctx.memory.write::<u32>(TABLE + 3 * 4, LEAF);
            // The second case sees the signed overflow from DEC
            // immediately before an indirect call that redirects.
            ctx.cpu.regs.esi = if middle == REDIRECT { 0x8000_0000 } else { 3 };
            ctx.cpu.regs.ecx = 0;
            for (i, target) in [LEAF, middle, LEAF].into_iter().enumerate() {
                ctx.memory.write::<u32>(TABLE + i as u32 * 4, target);
            }
            assert_eq!(
                runtime::tcir::enter(&mut ctx, CODE, CODE, module.fns[0]),
                end
            );
            assert_eq!(ctx.unwinding, end != DONE);
            let extra = if end == DONE { 3 } else { 1 };
            assert_eq!(ctx.cpu.regs.ecx, count + if paired { extra } else { 0 });
            if end == DONE {
                assert_eq!(ctx.cpu.regs.esp, STACK + 4);
                assert_eq!(ctx.cpu.regs.eax, 3);
                assert_eq!(ctx.cpu.regs.esi, 0);
            } else {
                assert_eq!(ctx.cpu.regs.esp, STACK - if paired { 4 } else { 0 });
                assert_eq!(ctx.cpu.regs.eax, 1);
                assert_eq!(ctx.cpu.regs.esi, 0x7fff_ffff);
                assert_eq!(ctx.cpu.flags & mask, Flags::OF | Flags::PF);
            }
        }
        if !paired {
            // A normal return leaves CF set for the loop's DEC. An
            // overwritten return address must expose every arithmetic bit.
            for (dest, expected) in [(DATA, DONE), (STACK - 4, DONE - 4)] {
                ctx.unwinding = false;
                ctx.cpu.regs.esp = STACK;
                ctx.cpu.regs.eax = 0;
                ctx.cpu.regs.ebx = DONE - 4;
                ctx.cpu.regs.ecx = if dest == DATA { u32::MAX } else { 0x7fff_ffff };
                ctx.cpu.regs.edi = dest;
                ctx.cpu.regs.esi = 1;
                ctx.lookup_func(LEAF).unwrap();
                assert_eq!(
                    runtime::tcir::enter(&mut ctx, CODE, CODE, module.fns[0]),
                    expected
                );
                if dest == DATA {
                    assert_eq!(ctx.cpu.flags & mask, Flags::CF | Flags::ZF | Flags::PF);
                } else {
                    assert_eq!(ctx.cpu.flags & mask, Flags::SF | Flags::OF | Flags::PF);
                }
            }
        } else {
            // Redirect from the second call. Both arguments remain on
            // the stack and the first callback's result is visible.
            ctx.unwinding = false;
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ecx = 0;
            ctx.cpu.regs.esi = 3;
            ctx.memory.write::<u32>(TABLE + 3 * 4, REDIRECT);
            assert_eq!(
                runtime::tcir::enter(&mut ctx, CODE, CODE, module.fns[0]),
                DONE - 4
            );
            assert!(ctx.unwinding);
            assert_eq!(ctx.cpu.regs.esp, STACK - 8);
            assert_eq!(ctx.cpu.regs.ecx, 1);
            assert_eq!(ctx.cpu.regs.eax, 0);
            assert_eq!(ctx.cpu.regs.esi, 3);
        }
    }

    // Fixed x87 transfers flush their stack before the guard. Only the
    // pure arithmetic may move, even if CALL overwrites the CMP input.
    let mut regions = regions;
    regions[0] = lower(
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            for _ in 0..3 {
                a.fld1()?;
                a.fstp(st0)?;
                a.fnstsw(word_ptr(esp - 12))?;
            }
            // More than four calls used to force a per-window TOP check
            // and a copy of all eight x87 slots around every callback.
            for _ in 0..5 {
                a.mov(dword_ptr(esp - 4), 0)?;
                a.cmp(dword_ptr(esp - 4), 1)?;
                a.call(dword_ptr(eax * 4 + TABLE))?;
            }
            a.inc(eax)?;
            a.cmp(eax, ebx)?;
            a.jb(again)?;
            a.ret()
        }),
    );
    // The comparison modifies FCC and a stale physical slot even though
    // the callback leaves the stack empty.
    regions[1] = lower(
        LEAF,
        b(|a| {
            a.fld(qword_ptr(DATA))?;
            a.fcomp(qword_ptr(DATA + 8))?;
            a.inc(ecx)?;
            a.ret()
        }),
    );
    let plan = llvm::Indirect::new(&regions, &image, |_| true);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let (ll, _) = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
    let Some(m) = load(&ll, &support, "tc_cached_leaf_x87", &[CODE]) else {
        return;
    };
    ctx.funcs = original;
    ctx.clear_func_cache();
    ctx.lookup_func(LEAF).unwrap();
    for (target, limit, ret, count) in [
        (LEAF, 32, DONE, 5),
        (LEAF, 0, LEAF, 0),
        (OTHER, 32, DONE, 50),
    ] {
        unsafe { *m.limit = limit };
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = 0;
        ctx.cpu.regs.ebx = 1;
        ctx.cpu.regs.ecx = 0;
        ctx.cpu.fpu.st = [23.; 8];
        ctx.cpu.fpu.cc = 0x4000;
        ctx.cpu.fpu.control = 0x0c7f;
        ctx.memory.write::<f64>(DATA, -2.0);
        ctx.memory.write::<f64>(DATA + 8, 3.0);
        ctx.memory.write::<u32>(TABLE, target);
        ctx.memory.write::<u32>(STACK - 4, 0);
        FALLBACK_FLAGS.store(0, Relaxed);
        assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), ret);
        assert_eq!(ctx.cpu.regs.ecx, count);
        assert_eq!(ctx.cpu.fpu.st_top, 8);
        let hit = target == LEAF && limit > 0;
        assert_eq!(ctx.cpu.fpu.cc, if hit { 0x100 } else { 0x4000 });
        assert_eq!(ctx.cpu.fpu.st[7], if hit { -2.0 } else { 1.0 });
        assert_eq!(ctx.cpu.fpu.st[..7], [23.; 7]);
        assert_eq!(ctx.cpu.fpu.control, 0x0c7f);
        if limit == 0 {
            assert_eq!(ctx.cpu.flags & mask, expected);
        } else if target == OTHER {
            assert_eq!(FALLBACK_FLAGS.load(Relaxed) & mask.bits(), expected.bits());
        }
    }
}

#[test]
fn tc_linked_private_unwind() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.mov(edi, 0x12345678)?;
            a.stc()?;
            a.call(TARGET as u64)?;
            a.add(eax, edi)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(
        &mut ctx,
        TARGET,
        b(|a| {
            a.add(ebx, edx)?;
            a.mov(dword_ptr(esp), DATA)?;
            a.ret()
        }),
    );
    let regions = [caller, leaf];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let (ir, _) = llvm::module_tc_linked(
        &regions[0],
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
    );
    let (_, after) = ir.split_once("call i64 @t_1200").unwrap();
    assert!(after.lines().next().unwrap().contains("ptr %leaf_regs"));
    // EBX, EDI, ESP and flags are pending. All other registers stay clean.
    let (unwind, _) = after.split_once("ret i64").unwrap();
    assert_eq!(unwind.matches("store i32 ").count(), 4, "{unwind}");
    let Some(m) = load_modules(
        &[&ir, &stubs(&BTreeSet::new())],
        "tc_linked_private_unwind",
        &[CODE],
    ) else {
        return;
    };
    for limit in [2, 3] {
        unsafe { *m.limit = limit };
        for v in WVALS {
            let end = if limit == 2 { TARGET } else { DATA };
            assert!(!check_linked_call(&mut ctx, &m, CODE, end, |ctx| {
                ctx.cpu.regs.ebx = v;
                ctx.cpu.regs.edx = 3;
            }));
        }
    }
}

#[test]
fn tc_linked_registers() {
    check_linked_registers(false);
}

#[test]
fn tc_linked_counted_spin() {
    check_linked_registers(true);
}

fn check_linked_registers(counter: bool) {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let mut caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut invoke = a.create_label();
            a.mov(eax, 0x31415926)?;
            a.mov(ebx, 0x17181920)?;
            a.mov(edi, 0xabcd)?;
            a.test(ecx, ecx)?;
            a.jz(invoke)?;
            a.mov(edi, 0xcdef)?;
            a.set_label(&mut invoke)?;
            a.call(TARGET as u64)?;
            a.adc(ebx, edi)?;
            a.add(eax, ebx)?;
            // The string helper consumes a committed register file
            // after the direct call has kept its outputs in SSA.
            a.mov(edi, DATA + 64)?;
            a.mov(ecx, 1)?;
            a.rep().stosd()?;
            a.ret()
        }),
    );
    // A split caller cannot absorb an extra decision tree. Exercise
    // the cross-module entry even when the callee fits the clone budget.
    caller.split = true;
    let mut callee = install_leaf(
        &mut ctx,
        TARGET,
        b(|a| {
            let mut keep = a.create_label();
            let mut ordinary = a.create_label();
            a.test(ecx, ecx)?;
            a.jz(keep)?;
            a.mov(ebx, edx)?;
            a.set_label(&mut keep)?;
            a.mov(eax, edx)?;
            a.cmp(ecx, 2)?;
            a.jne(ordinary)?;
            a.mov(dword_ptr(esp), DATA)?;
            a.set_label(&mut ordinary)?;
            a.ret()
        }),
    );
    if counter {
        // The counted check at a loop head hands nothing of the CPU to its
        // hook, wherever it is and however many there are. One that waits
        // every time round keeps the full call boundary.
        let returns = callee
            .blocks
            .iter()
            .position(|b| {
                matches!(b.ops.last(), Some(ir::Op::Br(ir::Target::Out(x))) if x.kind == ir::EXIT_RET)
            })
            .unwrap();
        let spin = |r: &mut ir::Region, i: usize, every: bool| {
            let ops = &mut r.blocks[i].ops;
            ops.insert(ops.len() - 1, ir::Op::Spin(every));
            ir::verify(r).unwrap();
        };
        let fast = |callee: &ir::Region| {
            let regions = [caller.clone(), callee.clone()];
            let plan = llvm::Indirect::new(&regions, &[], |_| true);
            let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
            llvm::module_tc_linked(
                &regions[0],
                &by_pc,
                &|pc| Some(format!("tcc_{pc:x}")),
                &plan,
            )
            .0
            .contains("call { i32, i32 } @t_1200_fast(")
        };
        let mut waits = callee.clone();
        spin(&mut waits, returns, true);
        assert!(!fast(&waits));
        for block in [0, returns] {
            spin(&mut callee, block, false);
            assert!(fast(&callee));
        }
    }
    let regions = [caller, callee];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan).0;
    let (caller, callee) = (emit(&regions[0]), emit(&regions[1]));
    let (_, after) = caller
        .split_once("call { i32, i32 } @t_1200_fast(")
        .unwrap();
    // On a redirect EDI is pending, EAX and ESP are returned locally.
    // EBX and flags are already committed by the callee. No clean
    // preserved input should be kept live just to write it back here.
    let (unwind, _) = after.split_once("ret i64").unwrap();
    assert_eq!(unwind.matches("store i32 ").count(), 3, "{unwind}");
    assert!(!caller.contains("call i32 @tcir_finish("));
    let Some(m) = load_modules(
        &[&caller, &callee, &stubs(&BTreeSet::new())],
        "tc_linked_registers",
        &[CODE],
    ) else {
        return;
    };
    for limit in [2, 3] {
        unsafe { *m.limit = limit };
        for choice in 0..4 {
            for input in [0, 1, 0x8000_0000, u32::MAX] {
                let end = if limit == 2 {
                    TARGET
                } else if choice == 2 {
                    DATA
                } else {
                    DONE
                };
                assert!(!check_linked_call(&mut ctx, &m, CODE, end, |ctx| {
                    ctx.cpu.regs.ecx = choice;
                    ctx.cpu.regs.edx = input;
                }));
            }
        }
    }
}

#[test]
fn tc_linked_stack_arguments() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut push = a.create_label();
            a.test(edx, edx)?;
            a.jz(push)?;
            a.xor(eax, edx)?;
            a.set_label(&mut push)?;
            a.push(eax)?;
            a.push(ecx)?;
            a.call(TARGET as u64)?;
            a.add(edi, eax)?;
            a.ret()
        }),
    );
    let callee = install_leaf(
        &mut ctx,
        TARGET,
        b(|a| {
            a.movzx(eax, byte_ptr(esp + 4))?;
            a.add(eax, dword_ptr(esp + 8))?;
            a.ret_1(8)
        }),
    );
    let regions = [caller, callee];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan).0;
    let (caller, callee) = (emit(&regions[0]), emit(&regions[1]));
    assert!(caller.contains("call { i32, i32 } @t_1200_fast("));
    assert!(callee.contains("i32 %word0, i32 %word1"));
    assert!(callee.contains("load volatile i8,") && callee.contains("load volatile i32,"));
    let Some(m) = load_modules(
        &[&caller, &callee, &stubs(&BTreeSet::new())],
        "tc_linked_stack_arguments",
        &[CODE],
    ) else {
        return;
    };
    for limit in [2, 3] {
        for parallel in [0, 1] {
            unsafe {
                *m.limit = limit;
                *m.parallel = parallel;
            }
            for (i, value) in WVALS.into_iter().enumerate() {
                let end = if limit == 2 { TARGET } else { DONE };
                assert!(!check_linked_call(&mut ctx, &m, CODE, end, |ctx| {
                    ctx.cpu.regs.eax = value.rotate_left(16);
                    ctx.cpu.regs.ecx = value;
                    ctx.cpu.regs.edx = (i % 2) as u32;
                }));
            }
        }
    }
}

/// A linked direct call runs at caller depth + 1. A blocked call preserves
/// the pre-call flags, a primary entry clears them, and even a redirected
/// return to the expected PC must process EXIT_UNWIND.
#[test]
fn tc_loop_fixed_primary() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    const NEXT: u32 = TARGET + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            a.add(esi, eax)?;
            a.sub(edi, eax)?;
            a.call(TARGET as u64)?;
            a.add(eax, 1)?;
            a.call(NEXT as u64)?;
            a.sub(ecx, 1)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let callee = install_leaf(
        &mut ctx,
        TARGET,
        b(|a| {
            a.push(esi)?;
            a.push(edi)?;
            let mut inner = a.create_label();
            a.mov(edi, 2)?;
            a.set_label(&mut inner)?;
            a.fld(qword_ptr(DATA))?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fstp(qword_ptr(DATA))?;
            a.sub(edi, 1)?;
            a.jnz(inner)?;
            for bit in 0..5 {
                let mut skip = a.create_label();
                a.test(edx, 1 << bit)?;
                a.jz(skip)?;
                a.add(eax, esi)?;
                a.set_label(&mut skip)?;
            }
            a.pop(edi)?;
            a.pop(esi)?;
            let mut ordinary = a.create_label();
            a.cmp(edx, -1)?;
            a.jne(ordinary)?;
            a.mov(dword_ptr(esp), DATA)?;
            a.set_label(&mut ordinary)?;
            a.add(eax, edi)?;
            a.ret()
        }),
    );
    let next = install_leaf(
        &mut ctx,
        NEXT,
        b(|a| {
            a.add(eax, edx)?;
            a.ret()
        }),
    );
    let regions = [caller, callee, next];
    let emit = |regions: &[ir::Region], index: usize, resolved| {
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let plan = llvm::Indirect::new(regions, &[], |_| true);
        llvm::module_tc_linked(
            &regions[index],
            &by_pc,
            &|pc| (pc != TARGET || resolved).then(|| format!("tcc_{pc:x}")),
            &plan,
        )
        .0
    };
    let caller = emit(&regions, 0, true);
    let callee = emit(&regions, 1, true);
    let Some(m) = load_modules(
        &[&caller, &callee, &stubs(&BTreeSet::new())],
        "tc_loop_fixed_primary",
        &[CODE],
    ) else {
        return;
    };
    // Resume at the loop header via the ordinary dispatcher as well.
    for entry in [CODE, CODE + 5] {
        for (limit, end) in [(0, TARGET), (2, TARGET), (3, DATA), (3, DONE)] {
            unsafe { *m.limit = limit };
            for (cw, top) in [(0x027f, 8), (0x027f, 6), (0x067f, 8)] {
                assert!(!check_linked_call(&mut ctx, &m, entry, end, |ctx| {
                    ctx.cpu.regs.ecx = 3;
                    ctx.cpu.fpu.st_top = top;
                    ctx.cpu.fpu.control = cw;
                    ctx.cpu.regs.edx = if end == DATA { u32::MAX } else { 19 };
                    ctx.cpu.regs.esi = 0x8000_0007;
                    ctx.cpu.regs.edi = 0x7fff_fff9;
                    ctx.memory.write::<f64>(DATA, -0.25);
                    ctx.memory.write::<f64>(DATA + 8, 0.375);
                }));
            }
        }
    }
}

#[test]
fn tc_numeric_register_call() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for uses_eax in [true, false] {
        let caller = install_leaf(
            &mut ctx,
            CODE,
            b(|a| {
                a.mov(eax, DATA)?;
                a.mov(edi, DATA + 16)?;
                a.add(ebx, 13)?;
                a.call(HELPER as u64)?;
                a.add(eax, edi)?;
                a.add(eax, ebx)?;
                a.ret()
            }),
        );
        let helper = install_leaf(
            &mut ctx,
            HELPER,
            b(move |a| {
                // Whether EAX is an input depends on the floating load.
                a.fld(qword_ptr(if uses_eax { eax } else { edx }))?;
                a.fadd(qword_ptr(edx))?;
                a.fstp(qword_ptr(edi))?;
                a.mov(eax, ecx)?;
                let mut done = a.create_label();
                a.test(esi, esi)?;
                a.jz(done)?;
                a.mov(dword_ptr(esp), DATA)?;
                a.set_label(&mut done)?;
                a.ret()
            }),
        );
        let regions = [caller, helper];
        let plan = llvm::Indirect::new(&regions, &[], |_| true);
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let emit = |i: usize| {
            llvm::module_tc_linked(
                &regions[i],
                &by_pc,
                &|pc| Some(format!("tcc_{pc:x}")),
                &plan,
            )
            .0
        };
        let (caller, helper) = (emit(0), emit(1));
        let (_, after) = caller.split_once("res = call i64 @t_1200").unwrap();
        assert!(!after.contains("getelementptr inbounds i8, ptr %st, i64 12\n"));
        let Some(m) = load_modules(
            &[&caller, &helper, &stubs(&BTreeSet::new())],
            "tc_numeric_register_call",
            &[CODE],
        ) else {
            return;
        };
        for (limit, end) in [(2, HELPER), (3, DONE), (3, DATA)] {
            unsafe { *m.limit = limit };
            for (cw, top) in [(0x027f, 8), (0x007f, 4), (0x0e7f, 0)] {
                assert!(!check_linked_call(&mut ctx, &m, CODE, end, |ctx| {
                    ctx.cpu.fpu.control = cw;
                    ctx.cpu.fpu.st_top = top;
                    ctx.cpu.regs.edx = DATA + 8;
                    ctx.cpu.regs.esi = u32::from(end == DATA);
                    ctx.memory.write::<f64>(DATA, 1.25);
                    ctx.memory.write::<f64>(DATA + 8, 0.75);
                }));
            }
        }
    }
}

#[test]
fn tc_linked_primary() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_linked_primary");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        front::tcfn::lower(&f).0
    };
    let caller = lower(
        CODE,
        b(|a| {
            a.stc()?;
            a.call(TARGET as u64)?;
            a.ret()
        }),
    );
    let mut callee = lower(
        TARGET,
        b(|a| {
            a.rdtsc()?;
            a.ret()
        }),
    );
    let emit = |callee: &ir::Region| {
        llvm::module_tc_linked(
            &caller,
            &[(TARGET, callee)].into(),
            &|t| Some(format!("tcc_{t:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&callee);
    assert!(ll.contains("call i64 @t_1200(ptr %st,"));
    assert!(ll.contains("call i32 @tcir_finish("));
    assert!(ll.contains("expected = icmp eq i64 "));
    callee.split = true;
    assert!(emit(&callee).contains("call i32 @tcc_1200("));
    let mut support = stubs(&BTreeSet::new());
    support += "define i64 @t_1200(ptr %st, ptr %mem, i32 %pc) {\n";
    support += &llvm::depth_slot("%dp");
    support += r#"  %d = load i32, ptr %dp
  store i32 %d, ptr %st
  %fp = getelementptr i8, ptr %st, i64 52
  %flags = load i32, ptr %fp
  %ecx = getelementptr i8, ptr %st, i64 4
  store i32 %flags, ptr %ecx
  %sp = getelementptr i8, ptr %st, i64 24
  %s = load i32, ptr %sp
  %addr = getelementptr i8, ptr %mem, i32 %s
  %ret = load i32, ptr %addr, align 1
  %popped = add i32 %s, 4
  store i32 %popped, ptr %sp
  %edx = getelementptr i8, ptr %st, i64 8
  %kind = load i32, ptr %edx
  %kw = zext i32 %kind to i64
  %bits = shl i64 %kw, 32
  %ebx = getelementptr i8, ptr %st, i64 12
  %redirect = load i32, ptr %ebx
  %changed = icmp ne i32 %redirect, 0
  %pc_out = select i1 %changed, i32 %redirect, i32 %ret
  %v = zext i32 %pc_out to i64
  %r = or i64 %bits, %v
  ret i64 %r
}
"#;
    let Some(m) = load(&ll, &support, "tc_linked_primary", &[CODE]) else {
        return;
    };
    for (limit, kind, redirect) in [
        (2, ir::EXIT_RET, 0),
        (3, ir::EXIT_RET, 0),
        (3, ir::EXIT_UNWIND, 0),
        (3, ir::EXIT_RET, 0x8000_abcd),
        (3, ir::EXIT_UNWIND, 0x8000_abcd),
    ] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.edx = kind;
        ctx.cpu.regs.ebx = redirect;
        ctx.depth = 2;
        ctx.memory.write::<u32>(STACK, DONE);
        unsafe { *m.limit = limit };
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(ctx.depth, 2);
        assert_eq!(
            ctx.unwinding,
            limit == 2 || kind == ir::EXIT_UNWIND || redirect != 0
        );
        if limit == 2 {
            assert_eq!((ret, ctx.cpu.regs.esp), (TARGET, STACK - 4));
            assert!(ctx.cpu.flags.contains(runtime::Flags::CF));
        } else if redirect != 0 {
            assert_eq!((ret, ctx.cpu.regs.esp), (redirect, STACK));
            assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.ecx), (3, 0));
        } else {
            assert_eq!((ret, ctx.cpu.regs.esp), (DONE, STACK + 4));
            assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.ecx), (3, 0));
        }
    }
}

/// Liveness applies to the expected continuation only. DF survives even
/// there. A caller using CF and an arbitrary dispatch both see full flags.
#[test]
fn tc_linked_return_flags() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_linked_return_flags");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0
    };
    let regions = [
        lower(
            CODE,
            b(|a| {
                a.call(TARGET as u64)?;
                a.add(ecx, 1)?;
                a.ret()
            }),
        ),
        lower(
            TARGET,
            b(|a| {
                a.std()?;
                a.cmp(eax, 1)?;
                a.ret()
            }),
        ),
        lower(
            CODE + 2 * SPAN,
            b(|a| {
                a.call(TARGET as u64)?;
                a.adc(ecx, 1)?;
                a.ret()
            }),
        ),
    ];
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let emit = |i: usize| {
        llvm::module_tc_linked(
            &regions[i],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        )
        .0
    };
    let dead = |i: usize| match regions[i].blocks[0].ops.last().unwrap() {
        ir::Op::Call(c) => c.flags_dead,
        _ => panic!(),
    };
    assert!(dead(0));
    assert!(!dead(2));
    // A checked return can suppress the whole flag computation.
    // No separate stack-range branch should precede that check.
    for (updated, delta) in [(false, 12), (true, 12), (true, -4)] {
        let mut stack = regions.clone();
        stack[1] = lower(
            TARGET,
            b(move |a| {
                if updated {
                    a.std()?;
                }
                a.add(esp, delta)?;
                a.ret()
            }),
        );
        let stack_plan = llvm::Indirect::new(&stack, &[], |_| true);
        let (stack_ll, _) = llvm::module_tc_linked(
            &stack[1],
            &stack.iter().map(|r| (r.pc, r)).collect(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &stack_plan,
        );
        assert!(stack_ll.contains("%dead_return"));
        assert!(!stack_ll.contains("lowsp"));
        // A successful return may use only the preserved input. Rebuilding
        // ADD ESP's arithmetic flags belongs to the redirected edge.
        let kept = stack_ll
            .lines()
            .find_map(|l| l.split_once("base = and i32 "))
            .unwrap()
            .1
            .split_once(',')
            .unwrap()
            .0;
        // On a single update the original final OR already sinks.
        assert_eq!(stack_ll.contains(&format!("{kept} = and i32 ")), updated);
    }
    let mut ll = emit(1);
    assert!(ll.contains("icmp eq i64"));
    ll += r#"define i64 @t_1000(ptr %st, ptr %mem, i32 %pc) {
  %r = call i64 @t_1200_ret(ptr %st, ptr %mem, i32 4608, i64 4101)
  ret i64 %r
}
"#;
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_linked_return_flags",
        &[CODE, TARGET],
    ) else {
        return;
    };
    for (idx, pc) in [(0, CODE + 5), (0, DONE), (1, CODE + 5), (1, u32::MAX)] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, pc);
        let entry = regions[idx].pc;
        let ret = runtime::tcir::enter(&mut ctx, entry, entry, m.fns[idx]);
        assert_eq!(ret, pc);
        assert!(ctx.cpu.flags.contains(runtime::Flags::DF));
        assert_eq!(
            ctx.cpu.flags.contains(runtime::Flags::CF),
            idx != 0 || pc != CODE + 5
        );
    }
}

#[test]
fn tc_inline_dominant_leaf() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    const CALLS: usize = 32;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            for _ in 0..CALLS {
                a.cmp(edi, esi)?;
                a.call(LEAF as u64)?;
            }
            a.ret()
        }),
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            let mut done = a.create_label();
            for i in 0..14 {
                a.add(dword_ptr(esi + 4 * i), eax)?;
            }
            a.dec(ecx)?;
            a.jnz(done)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.set_label(&mut done)?;
            a.add(eax, 3)?;
            a.ret()
        }),
    );
    // A real arithmetic body in a nonsplit caller, over the ordinary
    // clone budget. Only the dominant-target rule can inline it.
    let cost = leaf.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
    assert!(!caller.split && caller.blocks.len() <= 128);
    assert!(cost * CALLS > 3072 && cost <= 256, "cost {cost}");
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(LEAF, &leaf)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    assert!(ll.contains("define internal i64 @t_1200("));
    assert_eq!(ll.matches("call i64 @t_1200(ptr %leaf_regs").count(), CALLS);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_dominant_leaf",
        &[CODE],
    ) else {
        return;
    };
    for (limit, redirect_after, target) in [
        (3, 0, DONE),
        (3, 1, DONE - 4),
        (3, 7, DONE - 4),
        (3, CALLS as u32, DONE - 4),
        (2, 0, LEAF),
    ] {
        unsafe { *m.limit = limit };
        let dispatched = check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
            ctx.cpu.regs.eax = 0xffff_fffd;
            ctx.cpu.regs.ecx = redirect_after;
            ctx.cpu.regs.ebx = DONE - 4;
        });
        assert!(!dispatched);
    }
}

#[test]
fn tc_inline_dispatcher_leaf() {
    let _serial = crate::tests_exec::serial();
    let lower = |pc, body, split| {
        let code = assemble(&body, pc, "tc_inline_dispatcher_leaf");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let mut f = front::tcfn::form(pc, &refs).unwrap();
        if split {
            f = f.with_siblings(Default::default());
        }
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    const LEAF: u32 = CODE + SPAN;
    // A repeated target in a nonsplit, moderately sized caller can also
    // exceed the normal 3072-op budget. Allow only the single majority
    // target, with the same primary-entry requirement as a dispatcher.
    let many = |other| {
        lower(
            CODE,
            b(move |a| {
                for _ in 0..20 {
                    a.call(LEAF as u64)?;
                    if other {
                        a.call((LEAF + SPAN) as u64)?;
                    }
                }
                a.ret()
            }),
            false,
        )
    };
    let mut heavy = lower(LEAF, b(|a| a.ret()), false);
    let ops = &mut heavy.blocks[0].ops;
    let ret = ops.pop().unwrap();
    ops.resize(199, ir::Op::Const(0));
    ops.push(ret);
    ir::verify(&heavy).unwrap();
    llvm::tc_check(&heavy).unwrap();
    let cloned = |other, primary| {
        llvm::module_tc_linked(
            &many(other),
            &[(LEAF, &heavy)].into(),
            &|pc| {
                if primary {
                    Some(format!("tcc_{pc:x}"))
                } else {
                    None
                }
            },
            &Default::default(),
        )
        .0
        .contains("define internal i64 @t_1200(")
    };
    assert!(cloned(false, true));
    assert!(!cloned(true, true));
    assert!(!cloned(false, false));
    let caller = lower(
        CODE,
        b(|a| {
            for _ in 0..10 {
                a.stc()?;
                a.call(LEAF as u64)?;
            }
            a.ret()
        }),
        true,
    );
    let compile = |split| {
        let leaf = lower(
            LEAF,
            b(|a| {
                a.adc(eax, 1)?;
                a.ret()
            }),
            split,
        );
        llvm::module_tc_linked(
            &caller,
            &[(LEAF, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    assert!(!compile(true).contains("define internal i64 @t_1200("));
    let ll = compile(false);
    assert_eq!(ll.matches("call i64 @t_1200(").count(), 10);
    assert!(ll.contains("define internal i64 @t_1200("));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_dispatcher_leaf",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for limit in [0, 5] {
        unsafe { *m.limit = limit };
        ctx.depth = 2;
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = 0;
        ctx.memory.write::<u32>(STACK, DONE);
        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!(ctx.depth, 2);
        if limit == 0 {
            assert_eq!(pc, LEAF);
            assert!(ctx.unwinding);
            assert_ne!(ctx.cpu.flags.bits() & 1, 0);
        } else {
            assert_eq!(pc, DONE);
            assert!(!ctx.unwinding);
            assert_eq!(ctx.cpu.regs.eax, 10);
        }
    }
}

#[test]
fn tc_x87_shared_arithmetic_return() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    for observe in [false, true] {
        let body = b(move |a| {
            let mut other = a.create_label();
            let mut done = a.create_label();
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.fld1()?;
            a.fcomp(qword_ptr(DATA))?;
            a.test(ebx, ebx)?;
            a.jnz(other)?;
            a.stc()?;
            a.sbb(eax, edx)?;
            a.jmp(done)?;
            a.set_label(&mut other)?;
            a.adc(eax, edx)?;
            a.set_label(&mut done)?;
            if observe {
                a.setb(cl)?;
            }
            a.leave()?;
            a.ret()
        });
        let bytes = assemble(&body, TARGET, "tc_x87_shared_arithmetic_return");
        let caller = b(|a| {
            a.call(TARGET as u64)?;
            a.add(ecx, 1)?;
            a.ret()
        });
        let regions = [lower_leaf(CODE, caller), lower_leaf(TARGET, body)];
        let links = llvm::Indirect::new(&regions, &[], |_| true);
        let (mut ll, _) = llvm::module_tc_linked(
            &regions[1],
            &regions.iter().map(|r| (r.pc, r)).collect(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &links,
        );
        // Stop immediately after returning, before the caller overwrites
        // arithmetic flags. A redirect must make the full word available.
        ll.push_str(
            r#"define i64 @t_1000(ptr %st, ptr %mem, i32 %pc) {
  %r = call i64 @t_1200_ret(ptr %st, ptr %mem, i32 4608, i64 4101)
  ret i64 %r
}
"#,
        );
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_x87_shared_arithmetic_return",
            &[CODE, TARGET],
        ) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        for (j, byte) in bytes.into_iter().enumerate() {
            ctx.memory.write::<u8>(TARGET + j as u32, byte);
        }
        for k in 0..16 {
            for (index, target) in [(0, CODE + 5), (0, DONE), (1, CODE + 5), (1, DONE)] {
                let reset = |ctx: &mut Context| {
                    init(ctx, k);
                    ctx.memory.write::<u32>(STACK, target);
                    ctx.memory.write::<f64>(DATA, 2.0);
                    ctx.cpu.regs.ebx = (k & 1) as u32;
                };
                reset(&mut ctx);
                let pc = regions[index].pc;
                let ret = runtime::tcir::enter(&mut ctx, pc, pc, m.fns[index]);
                let got = out(&ctx, ret);
                reset(&mut ctx);
                let expected = interp(&mut ctx, TARGET, 1000).unwrap();
                let flags = if index == 0 && target == CODE + 5 {
                    !(0x8c5 | runtime::Flags::AF.bits())
                } else {
                    !runtime::Flags::AF.bits()
                };
                let bad = diff(&got, &out(&ctx, expected), flags);
                assert!(bad.is_empty(), "{k} {index} {target:x} {observe}: {bad:?}");
            }
        }
    }
}

#[test]
fn tc_guarded_conditional_return_flags() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            a.add(ecx, -1)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        CHILD,
        b(|a| {
            a.add(eax, 3)?;
            a.ret()
        }),
    );
    for observe in [false, true] {
        let helper = install_leaf(
            &mut ctx,
            HELPER,
            b(move |a| {
                let mut slow = a.create_label();
                a.cmp(dword_ptr(edi), 7)?;
                a.jl(slow)?;
                if observe {
                    a.setp(bl)?;
                }
                // Overwrite the compared value, then possibly the RET.
                // A redirected return must still use the original flags.
                a.mov(dword_ptr(edi), 0)?;
                a.mov(dword_ptr(esi), edx)?;
                a.ret()?;
                a.set_label(&mut slow)?;
                a.call(CHILD as u64)?;
                a.ret()
            }),
        );
        let regions = [caller.clone(), helper.clone()];
        let links = llvm::Indirect::new(&regions, &[], |_| true);
        let ll = llvm::module_tc_linked(
            &caller,
            &[(HELPER, &helper)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &links,
        )
        .0;
        assert!(ll.contains("@tcir_call_nested"));
        assert_eq!(ll.contains("_cold0_late"), !observe);
        let Some(m) = load(
            &ll,
            &stubs(&[CHILD].into()),
            "tc_guarded_conditional_return_flags",
            &[CODE],
        ) else {
            return;
        };
        for input in [0, 7, 8, i32::MAX] {
            for dest in [STACK - 4, DATA + 4] {
                let redirect = dest == STACK - 4 && input >= 7;
                let target = if redirect { DATA } else { DONE };
                check_linked_call(&mut ctx, &m, CODE, target, |ctx| {
                    ctx.cpu.regs.edi = DATA;
                    ctx.cpu.regs.esi = dest;
                    ctx.cpu.regs.edx = DATA;
                    ctx.memory.write::<u32>(DATA, input as u32);
                });
            }
        }
    }
}

#[test]
fn tc_merged_return_flags() {
    let _serial = crate::tests_exec::serial();
    const TARGET: u32 = CODE + SPAN;
    let lower = |pc, body| {
        let code = assemble(&body, pc, "tc_merged_return_flags");
        let blocks = blocks_of(&code, pc, &[]);
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        front::tcfn::lower(&front::tcfn::form(pc, &refs).unwrap()).0
    };
    for observe in [false, true] {
        let regions = [
            lower(
                CODE,
                b(|a| {
                    a.call(TARGET as u64)?;
                    a.add(ecx, 1)?;
                    a.ret()
                }),
            ),
            lower(
                TARGET,
                b(move |a| {
                    let mut other = a.create_label();
                    let mut done = a.create_label();
                    a.test(ebx, ebx)?;
                    a.jnz(other)?;
                    a.cmp(eax, edx)?;
                    a.jmp(done)?;
                    a.set_label(&mut other)?;
                    a.cmp(ecx, edx)?;
                    a.set_label(&mut done)?;
                    if observe {
                        a.setb(cl)?;
                    }
                    a.ret()
                }),
            ),
        ];
        let plan = llvm::Indirect::new(&regions, &[], |_| true);
        let (mut ll, _) = llvm::module_tc_linked(
            &regions[1],
            &regions.iter().map(|r| (r.pc, r)).collect(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        );
        assert_eq!(ll.contains("_cold0_late"), !observe);
        ll += r#"define i64 @t_1000(ptr %st, ptr %mem, i32 %pc) {
  %r = call i64 @t_1200_ret(ptr %st, ptr %mem, i32 4608, i64 4101)
  ret i64 %r
}
"#;
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_merged_return_flags",
            &[CODE, TARGET],
        ) else {
            return;
        };
        for side in [0u32, 1] {
            for (idx, pc) in [(0, CODE + 5), (0, DONE), (1, CODE + 5), (1, u32::MAX)] {
                let mut ctx = Context::new(
                    CPU::default(),
                    0,
                    0,
                    Memory::leak_new(1 << 20),
                    runtime::CodeMap::EMPTY,
                    runtime::CodeMap::EMPTY,
                );
                ctx.cpu.regs.esp = STACK;
                ctx.cpu.regs.ebx = side;
                ctx.cpu.regs.eax = 0;
                ctx.cpu.regs.edx = 1;
                ctx.cpu.regs.ecx = 1;
                ctx.memory.write::<u32>(STACK, pc);
                let entry = regions[idx].pc;
                let ret = runtime::tcir::enter(&mut ctx, entry, entry, m.fns[idx]);
                assert_eq!(ret, pc);
                if observe {
                    assert_eq!(ctx.cpu.regs.ecx, 1 - side);
                }
                if idx != 0 || pc != CODE + 5 {
                    assert_eq!(ctx.cpu.flags.contains(runtime::Flags::CF), side == 0);
                    assert_eq!(ctx.cpu.flags.contains(runtime::Flags::ZF), side != 0);
                    assert!(ctx.cpu.flags.contains(runtime::Flags::PF));
                    assert_eq!(ctx.cpu.flags.contains(runtime::Flags::SF), side == 0);
                }
            }
        }
    }
}

/// The signed conditions after add of a constant, inc and dec as one compare of the first
/// operand (front.rs `cond`): every size, constants of both signs with each size's most
/// negative value (whose negation wraps, and which stays on the flags), operands around every
/// overflow, by setcc and by a branch. The results are folded into ebx.
#[test]
fn tc_signed_after_add_constant() {
    const A: [u32; 12] = [
        0,
        1,
        0x1f,
        0x20,
        0x7f,
        0x80,
        0xff,
        0x7fff,
        0x8000,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_ffe0,
    ];
    const K: [i32; 9] = [1, 32, 0x7f, -1, -32, -0x80, 0x7fff, -0x8000, i32::MIN];
    // (operand, Some(constant) to add or None with inc, dec) per size, ten to a function
    // (the harness gives each 0x200 bytes).
    let mut cases = Vec::new();
    for size in [1u8, 2, 4] {
        let mut todo: Vec<(u32, Option<i32>, bool)> = Vec::new();
        for x in A {
            for k in K {
                // Constants each size holds: its own most negative value included.
                let k = match size {
                    1 if k == i32::MIN => -0x80,
                    1 if !(-0x80..0x80).contains(&k) => continue,
                    2 if k == i32::MIN => -0x8000,
                    2 if !(-0x8000..0x8000).contains(&k) => continue,
                    _ => k,
                };
                todo.push((x, Some(k), false));
            }
            todo.push((x, None, true));
            todo.push((x, None, false));
        }
        for (n, part) in todo.chunks(10).enumerate() {
            let part = part.to_vec();
            let body = b(move |a| {
                a.xor(ebx, ebx)?;
                for &(x, k, inc) in &part {
                    a.mov(eax, x)?;
                    match (size, k, inc) {
                        (1, Some(k), _) => a.add(al, k)?,
                        (2, Some(k), _) => a.add(ax, k)?,
                        (_, Some(k), _) => a.add(eax, k)?,
                        (1, None, true) => a.inc(al)?,
                        (1, None, false) => a.dec(al)?,
                        (2, None, true) => a.inc(ax)?,
                        (2, None, false) => a.dec(ax)?,
                        (_, None, true) => a.inc(eax)?,
                        (_, None, false) => a.dec(eax)?,
                    }
                    a.setl(dl)?;
                    a.setge(dh)?;
                    a.setle(cl)?;
                    a.setg(ch)?;
                    let mut skip = a.create_label();
                    a.jle(skip)?;
                    a.xor(dl, 0x10)?;
                    a.set_label(&mut skip)?;
                    a.imul_3(ebx, ebx, 33)?;
                    a.movzx(esi, dx)?;
                    a.add(ebx, esi)?;
                    a.movzx(esi, cx)?;
                    a.lea(ebx, dword_ptr(ebx + esi * 4))?;
                }
                a.ret()
            });
            cases.push(fun(
                &format!("signed conditions, size {size}, part {n}"),
                body,
                vec![],
            ));
        }
    }
    check("tc_signed_after_add_constant", cases, 2);
}

fn install_conversion_leaf(ctx: &mut Context, helper: u32, redirect: u32) -> ir::Region {
    install_leaf(
        ctx,
        helper,
        b(move |a| {
            let mut pop = a.create_label();
            a.fld(st0)?;
            a.fadd(qword_ptr(DATA))?;
            a.fistp(qword_ptr(DATA + 32))?;
            a.mov(eax, dword_ptr(DATA + 32))?;
            a.fcom(qword_ptr(DATA))?;
            a.test(edi, edi)?;
            a.jnz(pop)?;
            a.mov(dword_ptr(esp), redirect)?;
            a.fchs()?;
            a.set_label(&mut pop)?;
            a.fstp(qword_ptr(DATA + 24))?;
            a.ret()
        }),
    )
}

#[test]
fn tc_inline_two_x87_calls() {
    let _serial = crate::tests_exec::serial();
    check_x87_conversion_loop(true);
}

#[test]
fn tc_inline_x87_loop_call() {
    let _serial = crate::tests_exec::serial();
    check_x87_conversion_loop(false);
}

fn check_x87_conversion_loop(setup: bool) {
    const HELPER: u32 = CODE + SPAN;
    const REDIRECT: u32 = DATA + 96;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(move |a| {
            let mut again = a.create_label();
            a.fld1()?;
            a.fadd(qword_ptr(DATA))?;
            if setup {
                a.call(HELPER as u64)?;
                a.mov(ebx, eax)?;
            }
            a.set_label(&mut again)?;
            a.fild(dword_ptr(DATA + 8))?;
            a.fmul(qword_ptr(DATA + 16))?;
            a.call(HELPER as u64)?;
            a.add(ebx, eax)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            if !setup {
                a.fstp(qword_ptr(DATA + 80))?;
            }
            a.ret()
        }),
    );
    let leaf = install_conversion_leaf(&mut ctx, HELPER, REDIRECT);
    let (ll, _) = llvm::module_tc_linked(
        &caller,
        &[(HELPER, &leaf)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    );
    let Some(m) = load_modules(
        &[
            &ll,
            &llvm::module_tc(&[&leaf], &|_| None),
            &stubs(&BTreeSet::new()),
        ],
        if setup {
            "tc_inline_two_x87_calls"
        } else {
            "tc_inline_x87_loop_call"
        },
        &[CODE],
    ) else {
        return;
    };
    for (limit, stop) in [(3, DONE), (2, HELPER), (3, REDIRECT)] {
        unsafe { *m.limit = limit };
        for (cw, top) in [(0x027f, 8), (0x027f, 6), (0x067f, 8), (0x0f7f, 8)] {
            check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                ctx.cpu.fpu.st_top = top;
                ctx.cpu.fpu.control = cw;
                ctx.cpu.regs.edi = u32::from(stop != REDIRECT);
                ctx.cpu.regs.ecx = 3;
                ctx.memory.write::<f64>(DATA, 0.375);
                ctx.memory.write::<i32>(DATA + 8, -3);
                ctx.memory.write::<f64>(DATA + 16, 1.5);
            });
        }
    }
}

/// The only call of an integer loop, into an x87 computation that copies
/// its result to a buffer of the caller's.
#[test]
fn tc_inline_loop_result_copy() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let helper = |dwords: u32| {
        b(move |a| {
            let mut done = a.create_label();
            a.push(esi)?;
            a.push(edi)?;
            a.fld(qword_ptr(eax))?;
            a.fmul(qword_ptr(DATA))?;
            a.fst(qword_ptr(DATA + 32))?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fstp(qword_ptr(DATA + 40))?;
            a.mov(esi, DATA + 32)?;
            a.mov(edi, edx)?;
            a.mov(ecx, dwords)?;
            a.rep().movsd()?;
            a.pop(edi)?;
            a.pop(esi)?;
            a.test(ebp, ebp)?;
            a.jz(done)?;
            a.mov(dword_ptr(esp), ebp)?;
            a.set_label(&mut done)?;
            a.ret()
        })
    };
    let calling = |x87: bool| {
        b(move |a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.call(HELPER as u64)?;
            if x87 {
                a.fld1()?;
                a.fstp(qword_ptr(DATA + 48))?;
            }
            a.add(eax, 8)?;
            a.add(edx, 16)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.ret()
        })
    };
    let emit = |caller: &ir::Region, leaf: &ir::Region| {
        llvm::module_tc_linked(
            caller,
            &[(HELPER, leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let inlined = |ll: &str| ll.contains("define internal i64 @t_1200(");
    let caller = install_leaf(&mut ctx, CODE, calling(false));
    let leaf = install_leaf(&mut ctx, HELPER, helper(4));
    // Too long a copy is a call into the runtime, which can see the CPU.
    assert!(!inlined(&emit(&caller, &lower_leaf(HELPER, helper(17)))));
    assert!(!inlined(&emit(&lower_leaf(CODE, calling(true)), &leaf)));
    let ll = emit(&caller, &leaf);
    assert!(inlined(&ll));
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_inline_loop_result_copy",
        &[CODE],
    ) else {
        return;
    };
    // The buffer runs into the next source in the second case.
    for (limit, redirect, stop) in [(3, 0, DONE), (2, 0, HELPER), (3, DATA + 96, DATA + 96)] {
        unsafe { *m.limit = limit };
        for to in [DATA + 128, DATA + 16] {
            assert!(!check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                ctx.cpu.regs.eax = DATA + 8;
                ctx.cpu.regs.edx = to;
                ctx.cpu.regs.ebx = 3;
                ctx.cpu.regs.ebp = redirect;
                for (i, v) in [1.5, 0.375, -3.0, 0.1].into_iter().enumerate() {
                    ctx.memory.write::<f64>(DATA + i as u32 * 8, v);
                }
            }));
        }
    }
}

#[test]
fn tc_inline_returned_x87_value() {
    check_returned_x87(false);
}

#[test]
fn tc_inline_returned_x87_spin() {
    check_returned_x87(true);
}

fn check_returned_x87(spin: bool) {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const PRODUCER: u32 = HELPER + SPAN;
    const REDIRECT: u32 = DATA + 96;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let body = b(move |a| {
        a.fld1()?;
        a.fstp(qword_ptr(DATA + 48))?;
        a.call(PRODUCER as u64)?;
        a.add(ebx, eax)?;
        a.call(HELPER as u64)?;
        a.add(ebx, eax)?;
        a.fild(dword_ptr(DATA + 8))?;
        a.fmul(qword_ptr(DATA + 16))?;
        a.call(HELPER as u64)?;
        a.add(ebx, eax)?;
        if spin {
            let mut again = a.create_label();
            a.mov(ecx, 4097)?;
            a.set_label(&mut again)?;
            a.dec(ecx)?;
            a.jnz(again)?;
        }
        a.ret()
    });
    let caller = if spin {
        let bytes = assemble(&body, CODE, "tc_inline_returned_x87_spin");
        ctx.memory.bytes[CODE as usize..][..bytes.len()].copy_from_slice(&bytes);
        let blocks = blocks_of(&bytes, CODE, &[]);
        let head = blocks
            .iter()
            .find(|(_, b)| b[0].mnemonic() == iced_x86::Mnemonic::Dec)
            .unwrap()
            .0;
        let refs = blocks
            .iter()
            .map(|(pc, b)| (*pc, &b[..]))
            .collect::<Vec<_>>();
        let form = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_spins([(head, false)].into());
        front::tcfn::lower(&form).0
    } else {
        install_leaf(&mut ctx, CODE, body)
    };
    // Keep the producer out of the inline set. It can change the CW
    // or return with two live values instead of one.
    install_leaf(
        &mut ctx,
        PRODUCER,
        b(|a| {
            let mut single = a.create_label();
            a.fldcw(word_ptr(DATA + 56))?;
            a.test(edx, edx)?;
            a.jz(single)?;
            a.fld1()?;
            a.set_label(&mut single)?;
            a.fld(qword_ptr(DATA + 48))?;
            a.fadd(qword_ptr(DATA))?;
            a.ret()
        }),
    );
    let leaf = install_conversion_leaf(&mut ctx, HELPER, REDIRECT);
    let emit = |r: &ir::Region| {
        llvm::module_tc_linked(
            r,
            &[(HELPER, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&caller);
    assert_eq!(ll.contains("call void @tcir_spin()"), spin);
    let Some(m) = load(
        &ll,
        &stubs(&[PRODUCER, HELPER].into()),
        "tc_inline_returned_x87_value",
        &[CODE],
    ) else {
        return;
    };
    for (limit, stop) in [(3, DONE), (2, HELPER), (3, REDIRECT)] {
        unsafe { *m.limit = limit };
        for (cw, extra) in [(0x027f, 0), (0x027f, 1), (0x067f, 0), (0x0f7f, 0)] {
            unsafe { *m.spins = 0 };
            check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.edi = u32::from(stop != REDIRECT);
                ctx.cpu.regs.edx = extra;
                ctx.memory.write::<f64>(DATA, 0.375);
                ctx.memory.write::<i32>(DATA + 8, -3);
                ctx.memory.write::<f64>(DATA + 16, 1.5);
                ctx.memory.write::<u16>(DATA + 56, cw);
            });
            assert_eq!(unsafe { *m.spins }, u32::from(spin && stop == DONE));
        }
    }
}

#[test]
fn tc_x87_leaf_top() {
    check_x87_leaf_top(false);
}

#[test]
fn tc_x87_leaf_divide() {
    check_x87_leaf_top(true);
}

fn check_x87_leaf_top(arithmetic: bool) {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let caller = b(move |a| {
        let mut again = a.create_label();
        let mut next = a.create_label();
        a.fld1()?;
        a.set_label(&mut again)?;
        if arithmetic {
            // The return address push overwrites this operand. A
            // blocked call must still compare the original value.
            let mut safe = a.create_label();
            a.cmp(ebx, dword_ptr(esp - 4))?;
            a.jb(safe)?;
            a.mov(ebx, edi)?;
            a.set_label(&mut safe)?;
        }
        a.fld1()?;
        a.call(HELPER as u64)?;
        // Between the first call and the next x87 operation, both
        // divides can fault. A handler can push values or change RC.
        a.xor(edx, edx)?;
        a.div(ebp)?;
        a.xor(edx, edx)?;
        a.div(ebp)?;
        a.jmp(next)?;
        a.set_label(&mut next)?;
        a.fadd(qword_ptr(DATA + 8))?;
        a.fld1()?;
        a.call(HELPER as u64)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(DATA + 16))?;
        a.ret()
    });
    let helper = b(move |a| {
        let mut pop = a.create_label();
        if arithmetic {
            // Touch a stale slot below the caller's maximum depth
            // before returning an integer result in a register.
            a.fld(st0)?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fistp(qword_ptr(DATA + 32))?;
            a.mov(eax, dword_ptr(DATA + 32))?;
        }
        a.fcom(qword_ptr(DATA))?;
        a.test(edi, edi)?;
        a.jnz(pop)?;
        a.mov(dword_ptr(esp), DONE)?;
        if arithmetic {
            a.fchs()?;
        }
        a.set_label(&mut pop)?;
        a.fstp(qword_ptr(DATA + 24))?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (HELPER, &helper)] {
        for (k, byte) in assemble(body, pc, "tc_x87_leaf_top")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    let regions = [lower_leaf(CODE, caller), lower_leaf(HELPER, helper)];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let links = llvm::Indirect::new(&regions, &[], |_| true);
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &links).0;
    let ll = emit(&regions[0]);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_leaf_top", &[CODE]) else {
        return;
    };
    let side = regions[0].blocks[1].pc;
    for (mode, d, limit, redirect, stop, calls) in [
        (DivMode::Default, 3, 4, false, DONE, 0),
        (DivMode::Resume, 0, 4, false, DONE, 4),
        (DivMode::Push, 0, 4, false, DONE, 4),
        (DivMode::Unwind(DATA), 0, 4, false, DATA, 1),
        (DivMode::Default, 0, 4, true, DONE, 0),
        (DivMode::Default, 0, 3, false, HELPER, 0),
    ] {
        unsafe { *m.limit = limit };
        for (pc, cw) in [
            (CODE, 0x027f),
            (side, 0x027f),
            (CODE, 0x0f7f),
            (CODE, 0x007f),
            (CODE, 0x037f),
        ] {
            let reset = |ctx: &mut Context| {
                init(ctx, 0);
                ctx.cpu.fpu.control = cw;
                if pc == side {
                    ctx.cpu.fpu.push(-1.25);
                }
                ctx.depth = 3;
                ctx.unwinding = false;
                if arithmetic {
                    // The common input lies between the return PC and
                    // the old stack word. Exercise the other edge too.
                    ctx.cpu.regs.ebx = if cw == 0x037f { u32::MAX } else { 0x0100_0000 };
                }
                ctx.cpu.regs.edi = u32::from(!redirect);
                ctx.cpu.regs.ebp = d;
                ctx.cpu.regs.ecx = 2;
                // Small enough to round away under PC=24 at 1.0.
                ctx.memory.write::<f64>(DATA + 8, 2.0f64.powi(-28));
            };
            reset(&mut ctx);
            let n = with_div_mode(mode, || {
                assert_eq!(runtime::tcir::enter(&mut ctx, pc, CODE, m.fns[0]), stop);
            });
            assert_eq!(n, calls);
            assert_eq!((ctx.depth, ctx.unwinding), (3, redirect || stop != DONE));
            let got = out(&ctx, stop);
            reset(&mut ctx);
            let n = with_div_mode(mode, || {
                assert_eq!(interp_until(&mut ctx, pc, 1000, Some(stop)).unwrap(), stop);
            });
            assert_eq!(n, calls);
            let bad = diff(&got, &out(&ctx, stop), !runtime::Flags::AF.bits());
            assert!(
                bad.is_empty(),
                "{mode:?} {pc:x} {cw:x} {stop:x} {redirect}: {bad:?}"
            );
        }
    }
}

#[test]
fn tc_inline_stack_arguments() {
    check_inline_stack_arguments(false, false);
}

#[test]
fn tc_inline_retry_argument() {
    check_inline_stack_arguments(true, false);
}

#[test]
fn tc_inline_result_wrapper() {
    check_inline_stack_arguments(true, true);
}

fn check_inline_stack_arguments(retry: bool, check_result: bool) {
    let _serial = crate::tests_exec::serial();
    const WRAP: u32 = CODE + SPAN;
    const INNER: u32 = WRAP + SPAN;
    let argc: i32 = if retry { 1 } else { 4 };
    let caller = b(move |a| {
        if retry {
            let mut again = a.create_label();
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            a.push(esi)?;
            a.mov(dword_ptr(esp), ebx)?;
            a.stc()?;
            a.call(WRAP as u64)?;
            a.add(esp, 4)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            return a.ret();
        }
        for _ in 0..2 {
            a.push(ebx)?;
            a.push(ecx)?;
            a.push(edx)?;
            a.push(esi)?;
            // The forwarding estimate must not substitute an earlier push.
            a.mov(dword_ptr(esp + 4), ebx)?;
            a.stc()?;
            a.call(WRAP as u64)?;
            a.add(esp, 16)?;
        }
        a.ret()
    });
    let wrapper = b(move |a| {
        for _ in 0..argc {
            a.mov(eax, dword_ptr(esp + 4 * argc))?;
            a.push(eax)?;
        }
        a.stc()?;
        a.call(INNER as u64)?;
        a.add(esp, 4 * argc)?;
        if check_result {
            let mut done = a.create_label();
            a.test(eax, eax)?;
            a.je(done)?;
            a.mov(dword_ptr(DATA + 4), eax)?;
            a.set_label(&mut done)?;
        }
        a.ret()
    });
    let inner = b(move |a| {
        let mut done = a.create_label();
        a.mov(eax, dword_ptr(esp + 4))?;
        for off in (8..=4 * argc).step_by(4) {
            a.add(eax, dword_ptr(esp + off))?;
        }
        a.mov(dword_ptr(DATA), eax)?;
        a.test(edi, edi)?;
        a.jz(done)?;
        a.mov(dword_ptr(esp + ebp), edi)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (WRAP, &wrapper), (INNER, &inner)] {
        for (i, byte) in assemble(body, pc, "tc_inline_stack_arguments")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + i as u32, byte);
        }
    }
    let root = lower_leaf(CODE, caller);
    let mut wrapper = lower_leaf(WRAP, wrapper);
    let child = lower_leaf(INNER, inner);
    let emit = |w: &ir::Region| {
        llvm::module_tc_linked(
            &root,
            &[(WRAP, w), (INNER, &child)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&wrapper);
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("call i64 @t_1400("));
    if check_result {
        let mut other_exit = wrapper.clone();
        let ir::Op::Br(ir::Target::Out(x)) = other_exit
            .blocks
            .last_mut()
            .unwrap()
            .ops
            .last_mut()
            .unwrap()
        else {
            unreachable!()
        };
        x.kind = ir::EXIT_JUMP;
        assert!(!emit(&other_exit).contains("define internal i64 @t_1200("));
    }
    wrapper.split = true;
    assert!(!emit(&wrapper).contains("define internal i64 @t_1200("));
    // Run the inner callee in the interpreter via the ordinary direct
    // entry, retaining both caller-side depth checks in the generated IR.
    let stubs = stubs(&[INNER].into())
        + &format!(
            r#"
define i64 @t_1400(ptr %st, ptr %mem, i32 %pc) {{
  %ret = call i32 @tcc_1400(ptr %st, i32 %pc)
  %wide = zext i32 %ret to i64
  %r = or i64 %wide, {}
  ret i64 %r
}}
"#,
            (crate::ir::EXIT_RET as u64) << 32
        );
    let Some(m) = load(&ll, &stubs, "tc_inline_stack_arguments", &[CODE]) else {
        return;
    };
    for (limit, to, offset, stop) in [
        (5, 0, 0, DONE),
        (4, 0, 0, INNER),
        (3, 0, 0, WRAP),
        (5, DATA, 0, DATA),
        (5, DATA, (argc as u32 + 1) * 4, DATA),
    ] {
        unsafe { *m.limit = limit };
        for k in 0..16 {
            let reset = |ctx: &mut Context| {
                init(ctx, k);
                if check_result && k == 0 {
                    ctx.cpu.regs.ebx = 0;
                }
                ctx.cpu.regs.edi = to;
                ctx.cpu.regs.ebp = offset;
                ctx.depth = 3;
                ctx.unwinding = false;
            };
            reset(&mut ctx);
            let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            let got = out(&ctx, ret);
            assert_eq!((ret, ctx.depth, ctx.unwinding), (stop, 3, stop != DONE));
            reset(&mut ctx);
            let ret = interp_until(&mut ctx, CODE, 1000, Some(stop)).unwrap();
            let bad = diff(&got, &out(&ctx, ret), !runtime::Flags::AF.bits());
            assert!(bad.is_empty(), "{limit} {offset} {k}: {bad:?}");
        }
    }
}

#[test]
fn tc_inline_callback_wrapper() {
    let _serial = crate::tests_exec::serial();
    const WRAP: u32 = CODE + SPAN;
    const FIRST: u32 = WRAP + SPAN;
    const SECOND: u32 = FIRST + SPAN;
    let caller = b(|a| {
        for _ in 0..2 {
            a.push(ebx)?;
            a.push(edx)?;
            a.stc()?;
            a.call(WRAP as u64)?;
            a.add(esp, 8)?;
        }
        a.ret()
    });
    let wrapper = b(|a| {
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(ecx, dword_ptr(esp + 4))?;
        a.push(eax)?;
        a.push(ecx)?;
        a.push(7)?;
        a.stc()?;
        a.call(dword_ptr(DATA))?;
        a.add(esp, 12)?;
        a.ret()
    });
    let first = b(|a| {
        let mut done = a.create_label();
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.add(eax, dword_ptr(esp + 12))?;
        a.mov(dword_ptr(DATA + 4), eax)?;
        // The next wrapper invocation must fetch the new target.
        a.mov(dword_ptr(DATA), SECOND)?;
        a.test(edi, edi)?;
        a.jz(done)?;
        a.mov(dword_ptr(esp + ebp), edi)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let second = b(|a| {
        a.xor(eax, dword_ptr(DATA + 4))?;
        a.mov(dword_ptr(DATA + 8), eax)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [
        (CODE, &caller),
        (WRAP, &wrapper),
        (FIRST, &first),
        (SECOND, &second),
    ] {
        for (i, byte) in assemble(body, pc, "tc_inline_callback_wrapper")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + i as u32, byte);
        }
    }
    let root = lower_leaf(CODE, caller);
    let mut wrapper = lower_leaf(WRAP, wrapper);
    let emit = |w: &ir::Region| {
        llvm::module_tc_linked(
            &root,
            &[(WRAP, w)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&wrapper);
    assert!(ll.contains("define internal i64 @t_1200("));
    assert!(ll.contains("call i32 @tcir_dispatch("));
    wrapper.split = true;
    assert!(!emit(&wrapper).contains("define internal i64 @t_1200("));

    // Observe the wrapper's depth at dispatch. Use the interpreter as
    // the dispatched target, with the same limit as translated calls.
    let dispatch = stubs(&Default::default())
        .replace("define i32 @tcir_dispatch(", "define i32 @cb_interpret(")
        + &r#"
define i32 @tcir_dispatch(ptr %st, i32 %e) {
DEPTH_SLOT  %depth = load i32, ptr %p
  store i32 %depth, ptr @tcx_spins
  %limit = load i32, ptr @tcx_limit
  %blocked = icmp uge i32 %depth, %limit
  br i1 %blocked, label %leave, label %run
leave:
  ret i32 %e
run:
  %pc = call i32 @cb_interpret(ptr %st, i32 %e)
  ret i32 %pc
}
"#
        .replace("DEPTH_SLOT", &llvm::depth_slot("%p"));
    let Some(m) = load(&ll, &dispatch, "tc_inline_callback_wrapper", &[CODE]) else {
        return;
    };
    for (limit, to, offset, stop) in [
        (5, 0, 0, DONE),
        (4, 0, 0, FIRST),
        (3, 0, 0, WRAP),
        (5, DATA, 0, DATA),
        (5, DATA, 16, DATA),
    ] {
        for k in 0..16 {
            let reset = |ctx: &mut Context| {
                init(ctx, k);
                ctx.cpu.regs.edi = to;
                ctx.cpu.regs.ebp = offset;
                ctx.memory.write::<u32>(DATA, FIRST);
                ctx.depth = 3;
                ctx.unwinding = false;
            };
            unsafe {
                *m.limit = limit;
                *m.spins = 0;
                *m.parallel = (k % 2) as u8;
            }
            reset(&mut ctx);
            let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            let got = out(&ctx, ret);
            assert_eq!((ret, ctx.depth, ctx.unwinding), (stop, 3, stop != DONE));
            assert_eq!(unsafe { *m.spins }, if stop == WRAP { 0 } else { 4 });
            reset(&mut ctx);
            let ret = interp_until(&mut ctx, CODE, 1000, Some(stop)).unwrap();
            let bad = diff(&got, &out(&ctx, ret), !runtime::Flags::AF.bits());
            assert!(bad.is_empty(), "{limit} {offset} {k}: {bad:?}");
        }
    }
}

#[test]
fn tc_x87_register_divisor() {
    check_x87_divisor(false, false)
}

#[test]
fn tc_x87_divisor_preheader() {
    check_x87_divisor(false, true)
}

#[test]
fn tc_x87_memory_divisor() {
    check_x87_divisor(true, false)
}

fn check_x87_divisor(memory: bool, setup: bool) {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let body = b(move |a| {
        let mut again = a.create_label();
        a.std()?;
        a.stc()?;
        a.fld1()?;
        if setup {
            // Side effects before a possible fault must execute once.
            // A resumed handler can change TOP before the loop begins.
            a.not(dword_ptr(esi + 48))?;
            a.mov(eax, dword_ptr(esi + 4))?;
            a.cdq()?;
            a.idiv(ebx)?;
            a.mov(dword_ptr(esi + 52), edx)?;
            a.fild(dword_ptr(esi + 52))?;
            a.fstp(qword_ptr(esi + 64))?;
        }
        a.set_label(&mut again)?;
        // Invert once per trip without clobbering the previous DEC flags.
        a.not(dword_ptr(esi + 60))?;
        for j in i32::from(memory)..2 {
            a.mov(eax, dword_ptr(esi + 4 * j))?;
            a.cdq()?;
            if memory {
                a.idiv(dword_ptr(esi + 0x34))?;
                a.mov(dword_ptr(esi + 56), ebx)?;
            } else {
                a.idiv(ebx)?;
            }
            a.mov(dword_ptr(esi + 16), edx)?;
            a.fild(dword_ptr(esi + 16))?;
            a.fadd_2(st0, st1)?;
            a.fstp(qword_ptr(esi + 24 + 8 * j))?;
        }
        if memory {
            // The next iteration must observe this store and any handler's update.
            a.dec(dword_ptr(esi + 0x34))?;
            a.add(ebx, i32::MIN)?; // Alternating carry, preserved by DEC.
        } else {
            a.dec(ebx)?;
        }
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(esi + 40))?;
        a.ret()
    });
    let tag = if memory {
        "tc_x87_memory_divisor"
    } else if setup {
        "tc_x87_divisor_preheader"
    } else {
        "tc_x87_register_divisor"
    };
    let code = assemble(&body, CODE, tag);
    for (k, &byte) in code.iter().enumerate() {
        ctx.memory.write::<u8>(CODE + k as u32, byte);
    }
    let region = lower_leaf(CODE, body);
    let d = tc::x87_test_plan(
        CODE,
        &blocks_of(&code, CODE, &[]),
        &Default::default(),
        region.blocks.iter().map(|b| b.pc),
    )
    .unwrap();
    let side = region.blocks[1].pc;
    let ll = llvm::module_tc_planned(&[&region], &|_| None, false, Some(&[(CODE, d)].into()));
    assert!(ll.contains("%f0 = alloca double"));
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), tag, &[CODE]) else {
        return;
    };
    for (mode, divisor, stop) in [
        (DivMode::Default, 3, DONE),
        (DivMode::Default, -3, DONE),
        (DivMode::Default, i32::MIN, DONE),
        (DivMode::Resume, 0, DONE),
        (DivMode::Resume, -1, DONE), // INT_MIN / -1.
        (DivMode::Resume, 1, DONE),  // Zero on the second trip.
        (DivMode::Push, 0, DONE),
        (DivMode::Push, 1, DONE),
        (DivMode::Unwind(DATA), -1, DATA),
        (DivMode::Unwind(DATA), 1, DATA), // DEC from 4 to 3, PF set.
        (DivMode::Unwind(DATA), 2, DATA), // DEC from 3 to 2, PF clear.
    ] {
        for (pc, cw) in [(CODE, 0x027f), (CODE, 0x0f7f), (side, 0x027f)] {
            for parallel in [0, 1] {
                unsafe { *m.parallel = parallel };
                let reset = |ctx: &mut Context| {
                    init(ctx, 0);
                    ctx.depth = 3;
                    ctx.unwinding = false;
                    ctx.cpu.fpu.control = cw;
                    ctx.cpu.fpu.st_top = 8;
                    if pc == side {
                        ctx.cpu.fpu.push(1.0);
                    }
                    ctx.cpu.regs.ebx = divisor as u32;
                    ctx.cpu.regs.ecx = if stop == DATA { 4 } else { 2 };
                    ctx.memory.write::<i32>(DATA, -25);
                    ctx.memory.write::<i32>(DATA + 4, i32::MIN);
                    ctx.memory.write::<i32>(DATA + 0x34, divisor);
                };
                reset(&mut ctx);
                let calls = with_div_mode(mode, || {
                    assert_eq!(runtime::tcir::enter(&mut ctx, pc, CODE, m.fns[0]), stop);
                });
                assert_eq!((ctx.depth, ctx.unwinding), (3, stop != DONE));
                let got = out(&ctx, stop);
                reset(&mut ctx);
                let expected = with_div_mode(mode, || {
                    assert_eq!(interp_until(&mut ctx, pc, 1000, Some(stop)).unwrap(), stop);
                });
                assert_eq!(calls, expected);
                let bad = diff(&got, &out(&ctx, stop), !0);
                assert!(bad.is_empty(), "{mode:?} {divisor} {pc:x} {cw:x}: {bad:?}");
            }
        }
    }
}

#[test]
fn tc_x87_chop_products() {
    let _serial = crate::tests_exec::serial();
    const CALLEE: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    install_leaf(
        &mut ctx,
        CALLEE,
        b(|a| {
            let mut done = a.create_label();
            a.fldcw(word_ptr(esi + 28))?;
            a.test(edx, edx)?;
            a.jz(done)?;
            a.fld1()?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            let mut scale = a.create_label();
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            for off in [0, 16] {
                a.fild(word_ptr(esi))?;
                a.fmul(dword_ptr(esi + 4))?;
                a.fild(dword_ptr(esi + 8))?;
                a.fmul(dword_ptr(esi + 12))?;
                a.faddp(st1, st0)?;
                a.fsubr(dword_ptr(esi + 16))?;
                a.fcom(dword_ptr(esi + 20))?;
                a.fnstsw(ax)?;
                if off == 0 {
                    a.fstp(qword_ptr(edi))?;
                    a.call(CALLEE as u64)?;
                } else {
                    a.jmp(scale)?;
                    a.set_label(&mut scale)?;
                    a.fmul(dword_ptr(esi + 24))?;
                    a.fst(qword_ptr(edi + off))?;
                    a.fistp(dword_ptr(edi + off + 8))?;
                }
            }
            // The merge has both a 24-bit and a wider integer path.
            // Both orders must use the product correction at the join.
            let mut word = a.create_label();
            let mut join = a.create_label();
            a.test(ecx, 1)?;
            a.jz(word)?;
            a.fld(dword_ptr(esi + 4))?;
            a.jmp(join)?;
            a.set_label(&mut word)?;
            a.fild(dword_ptr(esi + 8))?;
            a.set_label(&mut join)?;
            a.fmul(dword_ptr(esi + 12))?;
            a.fstp(qword_ptr(edi + ecx * 8 + 32))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let emit = |r: &ir::Region, native| {
        llvm::module_tc_target(&[r], &|pc| Some(format!("tcc_{pc:x}")), native)
    };
    for native in [false, true]
        .into_iter()
        .filter(|n| !n || cfg!(target_arch = "x86_64"))
    {
        let ll = emit(&r, native);
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::from([CALLEE])),
            "tc_x87_chop_products",
            &[CODE],
        ) else {
            return;
        };
        {
            let side = r.blocks[1].pc;
            for (i, x) in [
                1.234567,
                -0.0,
                f32::from_bits(1),
                f32::MAX,
                f32::INFINITY,
                f32::from_bits(0x7f80_0123),
                f32::from_bits(0xffc1_4567),
            ]
            .into_iter()
            .enumerate()
            {
                // Arithmetic and single stores assume nearest across calls.
                for (entry, cw, next, push) in [
                    (CODE, 0x027f, 0x037f, false),
                    (CODE, 0x037f, 0x027f, true),
                    (side, 0x027f, 0x027f, false),
                ] {
                    unsafe {
                        *m.parallel = (i & 1) as u8;
                    }
                    check_linked_call(&mut ctx, &m, entry, DONE, |ctx| {
                        ctx.cpu.regs.ecx = 2;
                        ctx.cpu.regs.edx = u32::from(push);
                        ctx.cpu.fpu.control = cw;
                        ctx.cpu.fpu.st_top = 8;
                        ctx.memory
                            .write::<i16>(DATA, if i == 4 { 0 } else { -32767 });
                        ctx.memory.write::<f32>(DATA + 4, x);
                        let wide = match i {
                            1 => (1 << 29) - 1,
                            2 => (1 << 29) + 1,
                            3 => i32::MIN,
                            4 => 0,
                            _ => 0x7123_4567,
                        };
                        ctx.memory.write::<i32>(DATA + 8, wide);
                        ctx.memory.write::<f32>(DATA + 12, -1.0000001);
                        ctx.memory.write::<f32>(
                            DATA + 16,
                            if i == 6 && next != 0x027f {
                                f32::from_bits(0x7f80_0765)
                            } else {
                                x
                            },
                        );
                        ctx.memory.write::<f32>(DATA + 20, -0.5);
                        ctx.memory.write::<f32>(DATA + 24, 0.00000012345);
                        ctx.memory.write::<u16>(DATA + 28, next);
                    });
                }
            }
        }
    }
}

#[test]
fn tc_x87_chop_quotient() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            let mut scale = a.create_label();
            a.mov(ecx, 2)?;
            a.set_label(&mut again)?;
            a.fldcw(word_ptr(esi + 28))?;
            a.fild(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fild(dword_ptr(esi + 8))?;
            a.fmul(dword_ptr(esi + 12))?;
            a.faddp(st1, st0)?;
            a.fst(dword_ptr(edi))?;
            a.fdivr(dword_ptr(esi + 16))?;
            a.fst(qword_ptr(edi + 8))?;
            a.jmp(scale)?;
            a.set_label(&mut scale)?;
            a.fmul(dword_ptr(esi + 20))?;
            a.fst(dword_ptr(edi + 16))?;
            a.fistp(dword_ptr(edi + 20))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let emit = |r: &ir::Region, native| {
        llvm::module_tc_target(&[r], &|pc| Some(format!("tcc_{pc:x}")), native)
    };
    for native in [false, true]
        .into_iter()
        .filter(|n| !n || cfg!(target_arch = "x86_64"))
    {
        let ll = emit(&r, native);
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_x87_chop_quotient",
            &[CODE],
        ) else {
            return;
        };
        let tiny = f32::from_bits(1);
        let nan = f32::from_bits(0xff80_0123);
        {
            for (i, (x, y, z)) in [
                (1., 1., 1.),
                (-1., 1., 2.),
                (0., -0., 1.),
                (-0., -0., 1.),
                (0., 0., 0.),
                (tiny, 0., f32::MAX),
                (f32::MAX, tiny, -tiny),
                (f32::INFINITY, 0., 1.),
                (-1., 0., f32::INFINITY),
                (nan, 0., 1.),
                (2., 1., nan),
                (nan, 0., f32::from_bits(0x7fc0_0345)),
                (1., 1., -0.),
                (3.5, 2., 1.),
            ]
            .into_iter()
            .enumerate()
            {
                for (entry, cw, top) in [
                    (CODE, 0x0c7f, 8),
                    (CODE, 0x0e7f, 8),
                    (CODE, 0x0f7f, 7),
                    (CODE, 0x027f, 8),
                    (r.blocks[1].pc, 0x0e7f, 8),
                ] {
                    // The nearest path permits either quiet NaN payload.
                    if cw == 0x027f && x.is_nan() && z.is_nan() {
                        continue;
                    }
                    unsafe {
                        *m.parallel = (i & 1) as u8;
                    }
                    check_linked_call(&mut ctx, &m, entry, DONE, |ctx| {
                        ctx.cpu.regs.ecx = 2;
                        // Alias the stored denominator with the dividend.
                        if x == 3.5 {
                            ctx.cpu.regs.edi = DATA + 16;
                        }
                        ctx.memory.write::<u16>(DATA + 28, cw);
                        ctx.cpu.fpu.st_top = top;
                        ctx.memory.write::<i32>(DATA, 0x7123_4567);
                        ctx.memory.write::<f32>(DATA + 4, x);
                        ctx.memory.write::<i32>(DATA + 8, 1);
                        ctx.memory.write::<f32>(DATA + 12, y);
                        ctx.memory.write::<f32>(DATA + 16, z);
                        ctx.memory.write::<f32>(DATA + 20, -1.0000001);
                    });
                }
            }
        }
    }
}

#[test]
fn tc_x87_chop_aligned_call() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CONTROL: u32 = HELPER + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            a.mov(ebx, 2)?;
            a.set_label(&mut again)?;
            for p in [0, 12] {
                for i in 0..3 {
                    a.fld(dword_ptr(esi + p + 4 * i))?;
                    a.fmul(dword_ptr(esi + 24 + 4 * i))?;
                    if i != 0 {
                        a.faddp(st1, st0)?;
                    }
                }
                a.fsub(dword_ptr(esi + 36))?;
            }
            a.fdivp(st1, st0)?;
            a.fst(qword_ptr(edi))?;
            a.call(HELPER as u64)?;
            a.mov(dword_ptr(edi + 8), eax)?;
            a.mov(dword_ptr(edi + 12), edx)?;
            a.fld(dword_ptr(esi + 12))?;
            a.fstp(qword_ptr(edi + 16))?;
            a.call(CONTROL as u64)?;
            a.fld(dword_ptr(esi + 16))?;
            a.fmul(dword_ptr(esi + 24))?;
            a.call(HELPER as u64)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.ret()
        }),
    );
    let helper = install_leaf(&mut ctx, HELPER, nearest_integer_helper(0, 16));
    install_leaf(
        &mut ctx,
        CONTROL,
        b(|a| {
            let mut done = a.create_label();
            a.fldcw(word_ptr(esi + 40))?;
            a.cmp(dword_ptr(esi + 44), 0)?;
            a.je(done)?;
            a.fld1()?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let rs = [caller, helper];
    let emit = |rs: &[ir::Region]| {
        let by_pc = rs.iter().map(|r| (r.pc, r)).collect();
        let links = llvm::Indirect::new(rs, &[], |_| true);
        llvm::module_tc_linked(&rs[0], &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &links)
    };
    let (ll, native) = emit(&rs);
    for ir in std::iter::once(&ll).chain(native.iter().filter(|_| cfg!(target_arch = "x86_64"))) {
        let Some(m) = load(
            &ir,
            &stubs(&BTreeSet::from([CONTROL, HELPER])),
            "tc_x87_chop_aligned_call",
            &[CODE],
        ) else {
            return;
        };
        // Arithmetic and single stores assume nearest across calls.
        for (cw, next, push, parallel) in [
            (0x027f, 0x037f, false, 0),
            (0x037f, 0x027f, true, 0),
            (0x027f, 0x027f, false, 1),
        ] {
            for x in [
                -1.125,
                0.,
                f32::from_bits(1),
                f32::MAX,
                f32::INFINITY,
                f32::from_bits(0xff80_0123),
            ] {
                unsafe {
                    *m.parallel = parallel;
                }
                check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                    ctx.cpu.fpu.control = cw;
                    ctx.cpu.fpu.st_top = 8;
                    for (i, v) in [1.5, -2.25, 1., x, 1.125, 1., -1.0000001, -2., 0.75, -0.5]
                        .into_iter()
                        .enumerate()
                    {
                        ctx.memory.write::<f32>(DATA + i as u32 * 4, v);
                    }
                    ctx.memory.write::<u16>(DATA + 40, next);
                    ctx.memory.write::<u32>(DATA + 44, u32::from(push));
                });
            }
        }
    }
}

#[test]
fn tc_x87_chop_transform() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = |use_result| {
        b(move |a| {
            let mut next = a.create_label();
            for p in [0, 12] {
                for i in 0..3 {
                    a.fild(dword_ptr(esi + p + 4 * i))?;
                    a.fmul(dword_ptr(esi + 24 + 4 * i))?;
                    if i != 0 {
                        a.faddp(st1, st0)?;
                    }
                }
                a.fstp(dword_ptr(edi + p))?;
            }
            a.jmp(next)?;
            a.set_label(&mut next)?;
            a.fld(dword_ptr(esi + 24))?;
            a.fld(dword_ptr(esi + 28))?;
            a.call(HELPER as u64)?;
            if use_result {
                a.fmul(dword_ptr(esi + 32))?;
            }
            a.fstp(qword_ptr(edi + 16))?;
            a.ret()
        })
    };
    install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            let mut extra = a.create_label();
            a.fldcw(word_ptr(esi + 40))?;
            a.fstp(st0)?;
            a.test(edx, edx)?;
            a.jnz(extra)?;
            a.fstp(st0)?;
            a.set_label(&mut extra)?;
            a.fld(qword_ptr(esi + 48))?;
            a.ret()
        }),
    );
    let r = install_leaf(&mut ctx, CODE, caller(false));
    let emit = |r: &ir::Region| llvm::module_tc(&[r], &|pc| Some(format!("tcc_{pc:x}")));
    let ll = emit(&r);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::from([HELPER])),
        "tc_x87_chop_transform",
        &[CODE],
    ) else {
        return;
    };
    for (next, extra, value) in [
        (0x037f, false, f64::MAX),
        (0x27f, false, 3.25),
        (0x037f, true, -2.5),
        (0x037f, false, f64::from_bits(1)),
    ] {
        // Arithmetic and single stores assume nearest across calls.
        for (entry, cw, top) in [
            (CODE, 0x027f, 8),
            (CODE, 0x037f, 7),
            (r.blocks[1].pc, 0x027f, 8),
        ] {
            check_linked_call(&mut ctx, &m, entry, DONE, |ctx| {
                ctx.cpu.fpu.control = cw;
                ctx.cpu.fpu.st_top = top;
                ctx.cpu.regs.edx = u32::from(extra);
                for i in 0..6 {
                    ctx.memory.write::<i32>(DATA + 4 * i, i32::MAX - (i as i32));
                }
                ctx.memory.write::<f32>(DATA + 24, 1.0000001);
                ctx.memory.write::<f32>(DATA + 28, -1.25);
                ctx.memory.write::<f32>(DATA + 32, f32::MAX);
                ctx.memory.write::<u16>(DATA + 40, next);
                ctx.memory.write::<f64>(DATA + 48, value);
            });
        }
    }
}

#[test]
fn tc_x87_fraction_leaf() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut subtract = a.create_label();
            let mut skip = a.create_label();
            let mut store = a.create_label();
            a.fld(st0)?;
            a.fst(dword_ptr(edi + 8))?;
            a.fistp(qword_ptr(edi))?;
            a.fild(qword_ptr(edi))?;
            a.test(eax, eax)?;
            a.jz(skip)?;
            a.set_label(&mut subtract)?;
            a.fsubp(st1, st0)?;
            a.jmp(store)?;
            a.set_label(&mut skip)?;
            a.test(edx, edx)?;
            a.js(subtract)?;
            a.fstp(dword_ptr(edi + 12))?;
            a.set_label(&mut store)?;
            a.fstp(dword_ptr(edi + 16))?;
            a.ret()
        }),
    );
    let emit = |r: &ir::Region, native| llvm::module_tc_target(&[r], &|_| None, native);
    let side = r.blocks[1].pc;
    for native in [false, true]
        .into_iter()
        .filter(|n| !n || cfg!(target_arch = "x86_64"))
    {
        let ll = emit(&r, native);
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_x87_fraction_leaf",
            &[CODE],
        ) else {
            return;
        };
        let limit = (1u64 << 52) as f64;
        {
            for (i, x) in [
                0.0,
                -0.0,
                -f64::from_bits(1),
                1.0e-40,
                -0.5,
                0.5,
                -7.75,
                6.999999999,
                limit - 0.5,
                -limit,
                limit,
                1.0e20,
                f64::INFINITY,
                f64::NAN,
                f64::from_bits(0x7ff0_0000_0000_0001),
            ]
            .into_iter()
            .enumerate()
            {
                // The incoming RC also affects the residual and its single store.
                for cw in [0x027f, 0x037f] {
                    for (entry, parallel, top) in [
                        (CODE, 0, 7),
                        (CODE, 0, 1),
                        (CODE, 1, 4),
                        (CODE, 0, 0),
                        (side, 0, 4),
                    ] {
                        unsafe {
                            *m.parallel = parallel;
                        }
                        assert!(!check_linked_call(&mut ctx, &m, entry, DONE, |ctx| {
                            ctx.cpu.regs.eax = ((i + top / 2) & 1) as u32;
                            ctx.cpu.regs.edx = (i as u32) << 30;
                            ctx.cpu.fpu.control = cw;
                            ctx.cpu.fpu.st_top = top;
                            ctx.cpu.fpu.st[top] = x;
                            if entry == side {
                                ctx.cpu.fpu.st[top + 1] = -2.5;
                            }
                        }));
                    }
                }
            }
        }
    }
}

fn nearest_integer_helper(residual: i32, integer: i32) -> Asm {
    b(move |a| {
        let mut check = a.create_label();
        let mut positive = a.create_label();
        let mut subtract = a.create_label();
        let mut leave = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 32)?;
        a.and(esp, -16)?;
        a.fld(st0)?;
        a.fst(dword_ptr(esp + 24))?;
        a.fistp(qword_ptr(esp + integer))?;
        a.fild(qword_ptr(esp + integer))?;
        a.mov(edx, dword_ptr(esp + 24))?;
        a.mov(eax, dword_ptr(esp + integer))?;
        a.test(eax, eax)?;
        a.je(check)?;
        a.set_label(&mut subtract)?;
        a.fsubp(st1, st0)?;
        a.test(edx, edx)?;
        a.jns(positive)?;
        a.fstp(dword_ptr(esp + residual))?;
        a.mov(ecx, dword_ptr(esp + residual))?;
        a.xor(ecx, i32::MIN)?;
        a.add(ecx, i32::MAX)?;
        a.adc(eax, 0)?;
        a.mov(edx, dword_ptr(esp + (integer + 4)))?;
        a.adc(edx, 0)?;
        a.jmp(leave)?;
        a.set_label(&mut positive)?;
        a.fstp(dword_ptr(esp + residual))?;
        a.mov(ecx, dword_ptr(esp + residual))?;
        a.add(ecx, i32::MAX)?;
        a.sbb(eax, 0)?;
        a.mov(edx, dword_ptr(esp + (integer + 4)))?;
        a.sbb(edx, 0)?;
        a.jmp(leave)?;
        a.set_label(&mut check)?;
        a.mov(edx, dword_ptr(esp + (integer + 4)))?;
        a.test(edx, i32::MAX)?;
        a.jne(subtract)?;
        a.fstp(dword_ptr(esp + 24))?;
        a.fstp(dword_ptr(esp + 24))?;
        a.set_label(&mut leave)?;
        a.leave()?;
        a.ret()
    })
}

#[test]
fn tc_nearest_integer_helper() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut again = a.create_label();
            let mut next = a.create_label();
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fld(qword_ptr(DATA))?;
            a.call(HELPER as u64)?;
            a.mov(dword_ptr(edi), eax)?;
            a.mov(dword_ptr(edi + 4), edx)?;
            a.jmp(next)?;
            a.set_label(&mut next)?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fld(qword_ptr(DATA + 16))?;
            a.call(HELPER as u64)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(DATA + 24))?;
            a.ret()
        }),
    );
    let helper = install_leaf(&mut ctx, HELPER, nearest_integer_helper(0, 16));
    let regions = [caller, helper];
    let emit = |rs: &[ir::Region]| {
        let by_pc = rs.iter().map(|r| (r.pc, r)).collect();
        let links = llvm::Indirect::new(rs, &[], |_| true);
        llvm::module_tc_linked(&rs[0], &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &links)
    };
    let (portable, native) = emit(&regions);
    let native = native.unwrap_or(portable);
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    // Make sure both calls execute the guarded path only for serial
    // nearest mode. Compare all slots, the stack spills and both results.
    let Some(m) = load(
        &native,
        &stubs(&BTreeSet::from([HELPER])),
        "tc_nearest_integer_helper",
        &[CODE],
    ) else {
        return;
    };
    // With an unaligned host base an aligned guest store could straddle
    // a host page. Run against the same allocation shifted by one byte.
    init(&mut ctx, 0);
    ctx.cpu.regs.ebx = 1;
    ctx.cpu.fpu.control = 0x027f;
    ctx.memory.write::<u32>(STACK + 1, DONE);
    ctx.memory.write::<f64>(DATA + 1, -3.75);
    ctx.memory.write::<f64>(DATA + 9, 0.5);
    ctx.memory.write::<f64>(DATA + 17, 9.75);
    let mem = ctx.memory.base_ptr();
    let st =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    unsafe {
        *m.parallel = 0;
        assert_eq!(m.fns[0](st, mem.add(1), CODE) as u32, DONE);
    }
    assert_eq!(ctx.cpu.regs.eax, 9);
    assert_eq!(ctx.memory.read::<i64>(ctx.cpu.regs.edi + 1), -3);
    let limit = (1u64 << 63) as f64;
    let carry = (1u64 << 32) as f64;
    for (i, x) in [
        0.,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        0.5f64.next_down(),
        0.5,
        0.5f64.next_up(),
        1.,
        1.5f64.next_down(),
        1.5,
        1.5f64.next_up(),
        2.5,
        carry - 0.25,
        carry,
        carry + 0.25,
        carry + 0.75,
        limit.next_down(),
        limit,
        limit.next_up(),
        f64::MAX,
        f64::INFINITY,
        f64::NAN,
        f64::from_bits(0x7ff0_0000_0000_0001),
    ]
    .into_iter()
    .enumerate()
    {
        for x in [x, -x] {
            // The residual uses FSUB and a single store under the incoming RC.
            for (parallel, cw) in [(0, 0x027f), (1, 0x027f), (0, 0x037f)] {
                unsafe {
                    *m.parallel = parallel;
                }
                check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                    ctx.cpu.regs.esp = STACK - (i % 16) as u32;
                    ctx.memory.write::<u32>(ctx.cpu.regs.esp, DONE);
                    ctx.cpu.regs.ebx = 1;
                    ctx.cpu.fpu.control = cw;
                    ctx.cpu.fpu.st_top = 8;
                    ctx.memory.write::<f64>(DATA, x);
                    ctx.memory.write::<f64>(DATA + 8, 0.5);
                    ctx.memory.write::<f64>(DATA + 16, -x);
                });
            }
        }
    }
}

#[test]
fn tc_x87_aligned_leaf_frame() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let caller = b(move |a| {
        let mut again = a.create_label();
        let mut next = a.create_label();
        a.fld1()?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(DATA))?;
        a.call(HELPER as u64)?;
        a.xor(edx, edx)?;
        a.jmp(next)?;
        a.set_label(&mut next)?;
        a.fadd(qword_ptr(DATA + 8))?;
        a.fld1()?;
        a.call(HELPER as u64)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(qword_ptr(DATA + 16))?;
        a.ret()
    });
    let helper = b(move |a| {
        let mut positive = a.create_label();
        let mut leave = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 32)?;
        a.and(esp, -16)?;
        a.fld(st0)?;
        a.fistp(qword_ptr(esp + 16))?;
        a.test(edi, edi)?;
        a.jnz(positive)?;
        // These writes start inside the locals or use their base, but
        // can overlap saved EBP and the pushed PC, respectively.
        a.mov(dword_ptr(esp + 31), 0x1122_3344)?;
        a.mov(dword_ptr(esp + 36), DONE)?;
        a.fchs()?;
        a.jmp(leave)?;
        a.set_label(&mut positive)?;
        a.fadd(qword_ptr(DATA + 8))?;
        a.set_label(&mut leave)?;
        a.fstp(qword_ptr(esp + 8))?;
        a.mov(eax, dword_ptr(esp + 16))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (HELPER, &helper)] {
        for (k, byte) in assemble(body, pc, "tc_x87_aligned_leaf_frame")
            .into_iter()
            .enumerate()
        {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    let regions = [lower_leaf(CODE, caller), lower_leaf(HELPER, helper)];
    let emit = |regions: &[ir::Region]| {
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let links = llvm::Indirect::new(regions, &[], |_| true);
        llvm::module_tc_linked(
            &regions[0],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &links,
        )
    };
    let (ll, native) = emit(&regions);
    for ir in std::iter::once(&ll).chain(native.iter().filter(|_| cfg!(target_arch = "x86_64"))) {
        let Some(m) = load(
            ir,
            &stubs(&BTreeSet::from([HELPER])),
            "tc_x87_aligned_leaf_frame",
            &[CODE],
        ) else {
            return;
        };
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            for (offset, cw, redirect) in [
                (0, 0x027f, false),
                (3, 0x027f, false),
                (8, 0x027f, true),
                (8, 0x0f7f, true),
            ] {
                let reset = |ctx: &mut Context| {
                    init(ctx, 0);
                    ctx.cpu.regs.esp = STACK - offset;
                    ctx.memory.write::<u32>(STACK - offset, DONE);
                    ctx.cpu.regs.ecx = 3;
                    ctx.cpu.regs.edi = u32::from(!redirect);
                    ctx.cpu.fpu.control = cw;
                    ctx.memory.write::<f64>(DATA, -10.625);
                    ctx.memory.write::<f64>(DATA + 8, 0.125);
                    ctx.unwinding = false;
                };
                reset(&mut ctx);
                assert_eq!(runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]), DONE);
                let got = out(&ctx, DONE);
                reset(&mut ctx);
                assert_eq!(
                    interp_until(&mut ctx, CODE, 1000, Some(DONE)).unwrap(),
                    DONE
                );
                let bad = diff(&got, &out(&ctx, DONE), !0);
                assert!(
                    bad.is_empty(),
                    "{parallel} {cw:x} {offset} {redirect}: {bad:?}"
                );
            }
        }
    }
}

#[test]
fn tc_recursive_shared_exit() {
    for live in [false, true] {
        check_recursive_exit(live);
    }
}

fn check_recursive_exit(live: bool) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let body = b(move |a| {
        let mut entry = a.create_label();
        let mut head = a.create_label();
        let mut latch = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut entry)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.mov(ebx, dword_ptr(esp + 12))?;
        a.xor(esi, esi)?;
        a.set_label(&mut head)?;
        a.cmp(esi, 3)?;
        a.je(done)?;
        a.add(esi, 1)?;
        a.test(ebx, ebx)?;
        a.jz(latch)?;
        a.lea(eax, dword_ptr(ebx - 1))?;
        a.push(eax)?;
        a.call(entry)?;
        if live {
            a.adc(edx, 0)?;
        }
        a.add(esp, 4)?;
        a.set_label(&mut latch)?;
        a.cmp(dword_ptr(edi), 0)?;
        a.je(head)?;
        a.set_label(&mut done)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.mov(dword_ptr(ebp), edi)?;
        a.ret()
    });
    let mut r = install_leaf(&mut ctx, CODE, body);
    let emit = |r: &ir::Region| {
        llvm::module_tc_linked(
            r,
            &[(CODE, r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let ll = emit(&r);
    let primary = ll.split("define internal").next().unwrap();
    assert_eq!(primary.contains("and i32 %b0_p8, -2246"), !live);
    assert_eq!(ll.matches(", !prof !18").count(), 1);
    assert_eq!(
        ll.matches(", !prof !{!\"branch_weights\", i32 16, i32 1}")
            .count(),
        1
    );
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_recursive_shared_exit",
        &[CODE],
    ) else {
        return;
    };
    for n in 0..=3 {
        for value in [0, 1, 0x8000_0000] {
            assert!(!check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                ctx.cpu.regs.edi = DATA;
                ctx.cpu.regs.ebp = DATA + 8;
                ctx.memory.write::<u32>(STACK + 4, n);
                ctx.memory.write::<u32>(DATA, value);
            }));
        }
    }
    // Compare all flags, including DF, with ordinary recursive calls.
    // Exercise a depth denial and an aliased first child return.
    r.entries.retain(|&(pc, _)| pc == CODE);
    let Some(ordinary) = load(
        &emit(&r),
        &stubs(&BTreeSet::new()),
        "tc_recursive_exit_frames",
        &[CODE],
    ) else {
        return;
    };
    for n in [0, 1, 3] {
        for dst in [DATA + 8, STACK - 16] {
            for limit in [2, 3, 4, u32::MAX] {
                let mut run = |module: &Loaded| {
                    init(&mut ctx, 0);
                    ctx.depth = 2;
                    ctx.unwinding = false;
                    ctx.cpu.flags = runtime::Flags::DF | runtime::Flags::CF | runtime::Flags::OF;
                    ctx.cpu.regs.edi = DATA;
                    ctx.cpu.regs.ebp = dst;
                    ctx.memory.write::<u32>(STACK + 4, n);
                    ctx.memory.write::<u32>(DATA, 0);
                    unsafe { *module.limit = limit };
                    let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, module.fns[0]);
                    (ctx.depth, ctx.unwinding, out(&ctx, pc))
                };
                assert_eq!(run(&m), run(&ordinary), "live {live}, n {n}, limit {limit}");
            }
        }
    }
}

#[test]
fn tc_recursive_compare_merges() {
    let _serial = crate::tests_exec::serial();
    for (different, live, redirect) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        // Both continuations hand the same comparison to a looped call
        // or an epilogue that pops the compared register before returning.
        let body = b(move |a| {
            let mut entry = a.create_label();
            let mut repeat = a.create_label();
            let mut pop = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut entry)?;
            a.push(ebx)?;
            a.mov(ebx, dword_ptr(esp + 8))?;
            a.test(ebx, ebx)?;
            a.jz(done)?;
            a.push(esi)?;
            a.dec(ebx)?;
            a.push(ebx)?;
            a.call(entry)?;
            if live {
                a.adc(eax, 0)?;
            }
            a.add(esp, 4)?;
            a.mov(esi, ebx)?;
            a.std()?;
            a.cmp(esi, 1)?;
            a.jl(pop)?;
            a.nop()?;
            a.set_label(&mut repeat)?;
            a.push(ebx)?;
            a.call(entry)?;
            a.add(esp, 4)?;
            a.dec(esi)?;
            a.std()?;
            a.cmp(esi, if different { 2 } else { 1 })?;
            a.jge(repeat)?;
            a.set_label(&mut pop)?;
            if redirect {
                a.mov(dword_ptr(esp + 8), edx)?;
            }
            a.pop(esi)?;
            a.set_label(&mut done)?;
            a.pop(ebx)?;
            a.ret()
        });
        let name = "tc_recursive_compare_merges";
        let code = assemble(&body, CODE, name);
        let mut r = lower_leaf(CODE, body);
        let emit = |r: &ir::Region| {
            let resolve = |pc| Some(format!("tcc_{pc:x}"));
            let links = llvm::Indirect::new(std::slice::from_ref(r), &[], |_| true);
            llvm::module_tc_linked(r, &[(CODE, r)].into(), &resolve, &links).0
        };
        let fast = emit(&r);
        assert!(fast.contains("%continuations = alloca"));
        assert_eq!(fast.contains("quick = and i1"), !different && !live);
        let glue = stubs(&BTreeSet::new());
        let Some(a) = load(&fast, &glue, name, &[CODE]) else {
            return;
        };
        r.entries.retain(|&(pc, _)| pc == CODE);
        let Some(ordinary) = load(&emit(&r), &glue, "tc_real_compare_frames", &[CODE]) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.memory.bytes[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
        for n in 0..=5 {
            let setup = |ctx: &mut Context| {
                init(ctx, 0);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.esi = 0x8000_0001;
                ctx.cpu.regs.edx = DATA;
                ctx.memory.write::<u32>(STACK + 4, n);
            };
            for limit in [2, 3, 4, 5, 6, u32::MAX] {
                let mut run = |m: &Loaded| {
                    setup(&mut ctx);
                    unsafe { *m.limit = limit };
                    let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                    (ctx.depth, ctx.unwinding, out(&ctx, pc))
                };
                let got = run(&a);
                assert_eq!(got, run(&ordinary), "n {n}, limit {limit}");
                if limit == u32::MAX {
                    setup(&mut ctx);
                    let stop = if redirect && n != 0 { DATA } else { DONE };
                    let ret = interp_until(&mut ctx, CODE, 100_000, Some(stop)).unwrap();
                    let bad = diff(&got.2, &out(&ctx, ret), !runtime::Flags::AF.bits());
                    assert!(
                        bad.is_empty(),
                        "n {n}, live {live}, different {different}, redirect {redirect}: {bad:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn tc_recursive_single_resume_flags() {
    let _serial = crate::tests_exec::serial();
    for (live, redirect) in [(false, false), (false, true), (true, false)] {
        let body = b(move |a| {
            let mut entry = a.create_label();
            let mut base = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut entry)?;
            a.test(ecx, ecx)?;
            a.jz(base)?;
            a.dec(ecx)?;
            a.call(entry)?;
            if live {
                a.adc(ebx, 0)?;
            }
            a.add(ebx, 1)?;
            a.jmp(done)?;
            a.set_label(&mut base)?;
            if redirect {
                a.mov(dword_ptr(esp), edx)?;
            }
            a.std()?;
            a.set_label(&mut done)?;
            a.add(eax, 1)?;
            a.ret()
        });
        let name = "tc_recursive_single_resume_flags";
        let code = assemble(&body, CODE, name);
        let mut r = lower_leaf(CODE, body);
        let emit = |r: &ir::Region| {
            let resolve = |pc| Some(format!("tcc_{pc:x}"));
            let links = llvm::Indirect::new(std::slice::from_ref(r), &[], |_| true);
            llvm::module_tc_linked(r, &[(CODE, r)].into(), &resolve, &links).0
        };
        let fast = emit(&r);
        assert!(fast.contains("%active = alloca") && !fast.contains("%continuations = alloca"));
        assert_eq!(fast.contains("kept = and i32"), !live);
        let glue = stubs(&BTreeSet::new());
        let Some(a) = load(&fast, &glue, name, &[CODE]) else {
            return;
        };
        r.entries.retain(|&(pc, _)| pc == CODE);
        let Some(ordinary) = load(&emit(&r), &glue, "tc_single_real_frames", &[CODE]) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.memory.bytes[CODE as usize..CODE as usize + code.len()].copy_from_slice(&code);
        for n in [0, 1, 4] {
            for input in [0, 0x7fff_ffff, u32::MAX] {
                let setup = |ctx: &mut Context| {
                    init(ctx, 0);
                    ctx.depth = 2;
                    ctx.unwinding = false;
                    ctx.cpu.regs.eax = input;
                    ctx.cpu.regs.ecx = n;
                    ctx.cpu.regs.edx = DATA;
                };
                for limit in [2, 3, 5, u32::MAX] {
                    let mut run = |m: &Loaded| {
                        setup(&mut ctx);
                        unsafe { *m.limit = limit };
                        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                        (ctx.depth, ctx.unwinding, out(&ctx, pc))
                    };
                    let got = run(&a);
                    assert_eq!(got, run(&ordinary), "n {n}, limit {limit}");
                    if limit == u32::MAX {
                        setup(&mut ctx);
                        let stop = if redirect { DATA } else { DONE };
                        let ret = interp_until(&mut ctx, CODE, 100_000, Some(stop)).unwrap();
                        let bad = diff(&got.2, &out(&ctx, ret), !runtime::Flags::AF.bits());
                        assert!(bad.is_empty(), "n {n} live {live} input {input}: {bad:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn tc_recursive_guarded_helpers() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = CODE + 2 * SPAN;
    fn child(ctx: &mut Context, _: u32) -> u32 {
        // Record the sequence of real depths visible to this callback.
        ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_mul(17).wrapping_add(ctx.depth);
        let pc = ctx.pop32();
        let target = std::mem::take(&mut ctx.cpu.regs.edx);
        if target == 0 {
            return pc;
        }
        if target != DATA {
            // A redirect to the recursive caller skips the current
            // activation, plus the helper's return PC for a nested CALL.
            ctx.cpu.regs.esp += if ctx.cpu.regs.esi == 1 { 4 } else { 8 };
        }
        target
    }
    for tail in [false, true] {
        let mut caller = lower_leaf(
            CODE,
            b(|a| {
                let mut entry = a.create_label();
                let mut done = a.create_label();
                let mut again = a.create_label();
                a.set_label(&mut entry)?;
                a.test(ecx, ecx)?;
                a.jz(done)?;
                a.dec(ecx)?;
                a.call(entry)?;
                a.mov(ebx, 2)?;
                a.set_label(&mut again)?;
                a.call(HELPER as u64)?;
                a.dec(ebx)?;
                a.jnz(again)?;
                a.call(HELPER as u64)?;
                a.set_label(&mut done)?;
                a.ret()
            }),
        );
        let helper = lower_leaf(
            HELPER,
            b(move |a| {
                let mut done = a.create_label();
                let mut jump = a.create_label();
                a.test(esi, esi)?;
                a.jz(done)?;
                if tail {
                    a.cmp(esi, 1)?;
                    a.je(jump)?;
                }
                a.call(CHILD as u64)?;
                a.ret()?;
                if tail {
                    a.set_label(&mut jump)?;
                    a.jmp(CHILD as u64)?;
                }
                a.set_label(&mut done)?;
                a.inc(eax)?;
                a.ret()
            }),
        );
        let next = caller
            .blocks
            .iter()
            .find_map(|b| match b.ops.last()? {
                ir::Op::Call(c) if matches!(b.ops[c.exit.pc as usize], ir::Op::Const(CODE)) => {
                    Some(c.exit.next)
                }
                _ => None,
            })
            .unwrap();
        let emit = |r: &ir::Region| {
            let resolve = |pc| Some(format!("tcc_{pc:x}"));
            let by_pc = [(CODE, r), (HELPER, &helper)].into();
            llvm::module_tc_linked(r, &by_pc, &resolve, &Default::default()).0
        };
        let fast = emit(&caller);
        assert!(fast.contains("%active = alloca"));
        assert_eq!(fast.contains("call i32 @tcir_call_nested("), !tail);
        let glue = stubs(&[CHILD].into());
        let Some(a) = load(&fast, &glue, "tc_recursive_guarded", &[CODE]) else {
            return;
        };
        caller.entries.retain(|&(pc, _)| pc == CODE);
        let plain = emit(&caller);
        assert!(!plain.contains("%active = alloca"));
        let Some(real) = load(&plain, &glue, "tc_guarded_frames", &[CODE]) else {
            return;
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(&[(CHILD, child)]),
        );
        for (mode, target) in [
            (0, 0),
            (1, 0),
            (2, 0),
            (1, DATA),
            (2, DATA),
            (1, next),
            (2, next),
        ] {
            if !tail && mode == 1 {
                continue;
            }
            for n in [0, 1, 2, 4] {
                if target == next && n < 2 {
                    continue;
                }
                for limit in [2, 3, 4, 5, 6, u32::MAX] {
                    let mut run = |m: &Loaded| {
                        init(&mut ctx, 0);
                        ctx.depth = 2;
                        ctx.unwinding = false;
                        ctx.cpu.regs.ecx = n;
                        ctx.cpu.regs.eax = 0;
                        ctx.cpu.regs.esi = mode;
                        ctx.cpu.regs.edx = target;
                        unsafe { *m.limit = limit };
                        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                        (ctx.depth, ctx.unwinding, out(&ctx, pc))
                    };
                    let got = run(&a);
                    assert_eq!(
                        got,
                        run(&real),
                        "tail {tail}, mode {mode}, target {target:x}, n {n}, limit {limit}"
                    );
                    if limit == u32::MAX && target == 0 {
                        let mut expected = 0u32;
                        for depth in (3..3 + n).rev() {
                            for _ in 0..3 {
                                expected = if mode == 0 {
                                    expected + 1
                                } else {
                                    expected.wrapping_mul(17).wrapping_add(depth)
                                };
                            }
                        }
                        assert_eq!(got.2.regs[0], expected);
                    }
                }
            }
        }
    }
}

#[test]
fn tc_direct_jump_stub() {
    let _serial = crate::tests_exec::serial();
    const STUB: u32 = CODE + SPAN;
    const DEST: u32 = CODE + 2 * SPAN;
    let caller = lower_leaf(
        CODE,
        b(|a| {
            a.stc()?;
            a.call(STUB as u64)?;
            a.ret()
        }),
    );
    let emit = |stub: &ir::Region| {
        llvm::module_tc_linked(
            &caller,
            &[(STUB, stub)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0
    };
    let mut stub = lower_leaf(STUB, b(|a| a.jmp(DEST as u64)));
    let ll = emit(&stub);
    assert!(ll.contains(&format!("call i32 @tcir_dispatch(ptr %st, i32 {DEST})")));
    assert!(!ll.contains("call i64 @t_1200"));
    stub.split = true;
    assert!(!emit(&stub).contains("call i32 @tcir_dispatch("));
    for body in [
        b(|a| {
            a.mov(eax, ebx)?;
            a.jmp(DEST as u64)
        }),
        b(|a| {
            a.mov(dword_ptr(edi), eax)?;
            a.jmp(DEST as u64)
        }),
        b(|a| a.jmp(eax)),
    ] {
        let ll = emit(&lower_leaf(STUB, body));
        assert!(!ll.contains("call i32 @tcir_dispatch("));
    }

    // Use the real dispatcher. Observe the frame depth, the reset
    // flags, and whether the target entered the ordinary function cache.
    let support = stubs(&Default::default())
        .replace("define i32 @tcir_dispatch(", "define i32 @cb_interpret(")
        + &format!(
            "define i32 @tcir_dispatch(ptr %st, i32 %pc) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %pc)\n  ret i32 %r\n}}\n",
            runtime::tcir::tcir_dispatch as *const () as usize
        );
    let Some(m) = load(&ll, &support, "tc_direct_jump_stub", &[CODE]) else {
        return;
    };
    fn target(ctx: &mut Context, pc: u32) -> u32 {
        ctx.cpu.regs.eax = ctx.depth;
        ctx.cpu.regs.ecx = pc;
        ctx.cpu.regs.edi = ctx.cpu.flags.bits();
        let ret = ctx.pop32();
        if ctx.cpu.regs.edx != 0 { DATA } else { ret }
    }
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&[(DEST, target)]),
    );
    for (limit, redirect, result, expected_sp) in [
        (2, 0, STUB, STACK - 4),
        (3, 0, DONE, STACK + 4),
        (3, 1, DATA, STACK),
    ] {
        unsafe { *m.limit = limit };
        ctx.depth = 2;
        ctx.unwinding = false;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.edx = redirect;
        ctx.memory.write::<u32>(STACK, DONE);
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!((ret, ctx.cpu.regs.esp), (result, expected_sp));
        assert_eq!((ctx.depth, ctx.unwinding), (2, result != DONE));
        let cached = unsafe { runtime::tcir::cached_leaf((&raw mut ctx.cpu).cast(), DEST, target) };
        assert_eq!(cached, u32::from(limit > 2));
        if limit == 2 {
            assert!(ctx.cpu.flags.contains(runtime::Flags::CF));
        } else {
            let r = &ctx.cpu.regs;
            assert_eq!((r.eax, r.ecx, r.edi), (3, DEST, 0));
        }
    }
}

#[test]
fn tc_saved_register_loads() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    const CHILD: u32 = HELPER + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.call(HELPER as u64)?;
            a.add(eax, 1)?;
            a.ret()
        }),
    );
    let helper = install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            a.push(esi)?;
            a.push(edi)?;
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            for bit in 0..3 {
                let mut skip = a.create_label();
                a.fld(qword_ptr(DATA))?;
                a.fstp(qword_ptr(DATA + 8))?;
                a.test(esi, 1 << bit)?;
                a.jz(skip)?;
                a.add(esi, 1)?;
                a.set_label(&mut skip)?;
            }
            a.call(CHILD as u64)?;
            a.add(eax, esi)?;
            a.add(eax, edi)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.pop(edi)?;
            a.pop(esi)?;
            a.ret()
        }),
    );
    install_leaf(
        &mut ctx,
        CHILD,
        b(|a| {
            a.add(esi, 7)?;
            a.sub(edi, 9)?;
            a.ret()
        }),
    );
    let regions = [caller, helper];
    let emit = |regions: &[ir::Region], index: usize| {
        let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
        let plan = llvm::Indirect::new(regions, &[], |_| true);
        llvm::module_tc_linked(
            &regions[index],
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        )
        .0
    };
    let caller = emit(&regions, 0);
    let helper = emit(&regions, 1);
    let Some(m) = load_modules(
        &[&caller, &helper, &stubs(&[CHILD].into())],
        "tc_saved_register_loads",
        &[CODE],
    ) else {
        return;
    };
    for top in [8, 6] {
        check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
            ctx.cpu.regs.ecx = 3;
            ctx.cpu.regs.esi = 0xdead_beef;
            ctx.cpu.regs.edi = 0x8000_4321;
            ctx.cpu.fpu.st_top = top;
            ctx.memory.write::<f64>(DATA, -0.25);
        });
    }
}

#[test]
fn tc_x87_chop_balanced_self() {
    let _serial = crate::tests_exec::serial();
    const HELPER: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    install_leaf(
        &mut ctx,
        HELPER,
        b(|a| {
            let mut done = a.create_label();
            a.fldcw(word_ptr(DATA + 24))?;
            a.test(edx, edx)?;
            a.jz(done)?;
            a.fld1()?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut entry = a.create_label();
            let mut next = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut entry)?;
            a.fild(dword_ptr(DATA))?;
            a.fmul(dword_ptr(DATA + 4))?;
            a.fild(dword_ptr(DATA + 8))?;
            a.fmul(dword_ptr(DATA + 12))?;
            a.faddp(st1, st0)?;
            a.fdivr(dword_ptr(DATA + 16))?;
            a.fstp(qword_ptr(edi))?;
            for bit in 0..6 {
                let mut skip = a.create_label();
                a.fld(dword_ptr(DATA + 4))?;
                a.fadd(dword_ptr(DATA + 12))?;
                a.fstp(dword_ptr(edi + 8))?;
                a.test(ecx, 1 << bit)?;
                a.jz(skip)?;
                a.add(esi, 1)?;
                a.set_label(&mut skip)?;
            }
            a.dec(ecx)?;
            a.jz(done)?;
            a.cmp(ecx, 2)?;
            a.jne(next)?;
            a.call(HELPER as u64)?;
            a.set_label(&mut next)?;
            a.call(entry)?;
            a.add(eax, 1)?;
            a.fld(dword_ptr(edi + 8))?;
            a.fadd(dword_ptr(DATA + 4))?;
            a.fstp(dword_ptr(edi + 8))?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    );
    let links = llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
    let (ll, _) = llvm::module_tc_linked(
        &r,
        &[(CODE, &r)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &links,
    );
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::from([HELPER])),
        "tc_x87_chop_self",
        &[CODE],
    ) else {
        return;
    };
    for (from, to, extra, _visits) in [
        (0x27f, 0x27f, false, 4),
        (0x27f, 0xe7f, false, 2),
        (0x27f, 0x27f, true, 2),
        (0xe7f, 0xe7f, false, 0),
        (0xe7f, 0x27f, false, 2),
    ] {
        check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
            ctx.cpu.fpu.control = from;
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.regs.ecx = 4;
            ctx.cpu.regs.edx = u32::from(extra);
            ctx.memory.write::<i32>(DATA, 0x1234567);
            ctx.memory.write::<f32>(DATA + 4, 1.0000001);
            ctx.memory.write::<i32>(DATA + 8, i32::MAX);
            ctx.memory.write::<f32>(DATA + 12, -1.25);
            ctx.memory.write::<f32>(DATA + 16, 1.0);
            ctx.memory.write::<u16>(DATA + 24, to);
        });
    }
}

#[test]
fn tc_x87_balanced_self_calls() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let emit = |r: &ir::Region| {
        let links = llvm::Indirect::new(std::slice::from_ref(r), &[], |_| true);
        llvm::module_tc_linked(
            r,
            &[(CODE, r)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &links,
        )
        .0
    };
    for balanced in [false, true] {
        let body = b(move |a| {
            let mut entry = a.create_label();
            let mut base = a.create_label();
            let mut done = a.create_label();
            let mut redirect = a.create_label();
            a.set_label(&mut entry)?;
            for bit in 0..6 {
                let mut skip = a.create_label();
                a.fld(qword_ptr(DATA))?;
                a.fadd(qword_ptr(DATA + 8))?;
                a.fstp(qword_ptr(DATA))?;
                a.test(ecx, 1 << bit)?;
                a.jz(skip)?;
                a.add(esi, 1)?;
                a.set_label(&mut skip)?;
            }
            a.dec(ecx)?;
            a.jz(base)?;
            if !balanced {
                a.fld1()?;
            }
            a.call(entry)?;
            a.add(eax, 1)?;
            a.fld(qword_ptr(DATA))?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fstp(qword_ptr(DATA))?;
            a.ret()?;
            a.set_label(&mut base)?;
            a.test(edx, edx)?;
            a.jz(done)?;
            a.cmp(edx, 1)?;
            a.jne(redirect)?;
            // Change TOP and let the caller re-enter at its continuation.
            a.fld1()?;
            a.ret()?;
            a.set_label(&mut redirect)?;
            a.mov(dword_ptr(esp), edx)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let mut region = install_leaf(&mut ctx, CODE, body);
        let ll = emit(&region);
        if !balanced {
            continue;
        }
        let glue = stubs(&BTreeSet::new());
        let Some(fast) = load(&ll, &glue, "tc_x87_balanced_self", &[CODE]) else {
            return;
        };
        // Removing continuation entries forces ordinary guarded calls.
        region.entries.retain(|&(pc, _)| pc == CODE);
        let slow = emit(&region);
        let Some(ordinary) = load(&slow, &glue, "tc_x87_checked_self", &[CODE]) else {
            return;
        };
        for (cw, top) in [(0x027f, 8), (0x027f, 5), (0x067f, 8), (0x007f, 8)] {
            for effect in [0, 1, DATA] {
                let prep = |ctx: &mut Context| {
                    init(ctx, 2);
                    ctx.depth = 2;
                    ctx.unwinding = false;
                    ctx.cpu.regs.ecx = 4;
                    ctx.cpu.regs.edx = effect;
                    ctx.cpu.fpu.st_top = top;
                    ctx.cpu.fpu.control = cw;
                    ctx.memory.write::<f64>(DATA, 1.0);
                    ctx.memory.write::<f64>(DATA + 8, f64::EPSILON / 2.0);
                };
                for limit in [2, 3, 4, u32::MAX] {
                    let mut run = |m: &Loaded| {
                        prep(&mut ctx);
                        unsafe { *m.limit = limit };
                        let pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
                        (ctx.depth, ctx.unwinding, out(&ctx, pc))
                    };
                    let got = run(&fast);
                    assert_eq!(
                        got,
                        run(&ordinary),
                        "cw {cw:#x}, top {top}, effect {effect}, limit {limit}"
                    );
                    if limit == u32::MAX {
                        prep(&mut ctx);
                        let stop = if effect == DATA { DATA } else { DONE };
                        let pc = interp_until(&mut ctx, CODE, 10000, Some(stop)).unwrap();
                        let bad = diff(&got.2, &out(&ctx, pc), ARITH);
                        assert!(bad.is_empty(), "{bad:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn tc_x87_reset_and_compare() {
    let cases = [
        fun(
            "fninit resets the branch depth",
            b(|a| {
                let mut done = a.create_label();
                a.fld1()?;
                a.fld1()?;
                a.fstp(st0)?;
                a.fninit()?;
                a.fldz()?;
                a.test(ecx, ecx)?;
                a.jz(done)?;
                a.nop()?;
                a.set_label(&mut done)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "unordered fcom sets C2",
            b(|a| {
                let mut done = a.create_label();
                a.fld1()?;
                a.fcom(qword_ptr(esi))?;
                a.fnstsw(ax)?;
                a.test(ah, 4)?;
                a.jz(done)?;
                a.inc(edx)?;
                a.set_label(&mut done)?;
                a.ret()
            }),
            vec![],
        ),
    ];
    check_ir(
        "tc_x87_reset",
        Vec::from(cases),
        2,
        &Hooks {
            prep: &|k, c| {
                c.cpu.regs.ecx = k as u32;
                c.memory
                    .write::<f64>(DATA, if k == 0 { f64::NAN } else { 1. });
            },
            ..Hooks::none()
        },
        |ll| assert_eq!(ll.matches("%f0 = alloca double").count(), 2),
    );
}

#[test]
fn tc_x87_fxam_calls() {
    let cases = [
        fun(
            "live across ordinary call",
            b(|a| {
                a.fld1()?;
                a.call((CODE + SPAN) as u64)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            vec![b(|a| {
                a.fxam()?;
                a.fnstsw(ax)?;
                a.ret()
            })],
        ),
        fun(
            "indirect integer return",
            b(|a| {
                a.mov(eax, CODE + 3 * SPAN)?;
                a.call(eax)?;
                a.fxam()?;
                a.fnstsw(ax)?;
                a.ret()
            }),
            vec![b(|a| {
                a.xor(eax, eax)?;
                a.ret()
            })],
        ),
        // The harness interprets ordinary callees. Also compile the callee itself.
        fun(
            "classify",
            b(|a| {
                a.fxam()?;
                a.fnstsw(ax)?;
                a.ret()
            }),
            vec![],
        ),
    ];
    check_ir(
        "tc_x87_fxam",
        Vec::from(cases),
        2,
        &Hooks {
            prep: &|k, c| {
                c.cpu.fpu.st_top = 8;
                if k != 0 {
                    c.cpu.fpu.push(1.);
                }
            },
            ..Hooks::none()
        },
        |ll| assert!(!ll.contains("%f0 = alloca double")),
    );
}

#[test]
fn tc_x87_jump_live() {
    let labels: Labels = Rc::new(RefCell::new(vec![]));
    let l = labels.clone();
    let mut f = fun(
        "jump entry",
        b(move |a| {
            let mut arm = a.create_label();
            a.fld1()?;
            a.jmp(dword_ptr(ecx * 4 + TABLE as i32))?;
            a.set_label(&mut arm)?;
            a.fadd_2(st0, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()?;
            l.borrow_mut().push(arm);
            Ok(())
        }),
        vec![],
    );
    f.enter = 1;
    f.table = Some((TABLE, labels));
    check_ir(
        "tc_x87_jump_live",
        vec![f],
        1,
        &Hooks {
            prep: &|_, c| c.cpu.fpu.push(3.25),
            ..Hooks::none()
        },
        |ll| assert!(ll.contains("%f0 = alloca double")),
    );
}

#[test]
fn tc_x87_rounding_sequences() {
    let cases: Vec<_> = (0..4u32)
        .map(|rc| {
            fun(
                "rounding",
                b(move |a| {
                    a.mov(word_ptr(esi + 32), 0x27f | rc << 10)?;
                    a.fldcw(word_ptr(esi + 32))?;
                    a.fld(qword_ptr(esi))?;
                    a.fadd(qword_ptr(esi + 8))?;
                    a.fst(qword_ptr(edi))?;
                    a.fst(dword_ptr(edi + 8))?;
                    a.fistp(qword_ptr(edi + 16))?;
                    a.fld(qword_ptr(esi + 16))?;
                    a.fmul(qword_ptr(esi + 24))?;
                    a.fstp(qword_ptr(edi + 24))?;
                    a.ret()
                }),
                vec![],
            )
        })
        .collect();
    for native in [false, true] {
        check_target(
            "tc_x87_rounding",
            &cases,
            2,
            &Hooks {
                prep: &|k, c| {
                    c.memory.write::<f64>(DATA, if k == 0 { 1.5 } else { -1.5 });
                    c.memory.write::<f64>(DATA + 8, 2f64.powi(-60));
                    c.memory.write::<f64>(DATA + 16, f64::from_bits(1));
                    c.memory.write::<f64>(DATA + 24, 0.5);
                },
                ..Hooks::none()
            },
            native,
            |ll| {
                assert_eq!(ll.matches("%f0 = alloca double").count(), 4);
                assert!(!ll.contains("call i64 @tcir_fist"));
                if native {
                    assert_eq!(ll.matches("call i64 @llvm.x86.sse2.cvtsd2si64").count(), 1);
                    assert_eq!(ll.matches("call i64 @llvm.x86.sse2.cvttsd2si64").count(), 3);
                }
            },
        );
    }
}

#[test]
fn tc_x87_plain_shape() {
    let cases = [
        fun(
            "dot product",
            b(|a| {
                a.fldz()?;
                for i in 0..8 {
                    a.fld(qword_ptr(esi + 8 * i))?;
                    a.fmul(qword_ptr(esi + 64 + 8 * i))?;
                    a.faddp(st1, st0)?;
                }
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "narrow",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 8)?;
                a.set_label(&mut again)?;
                a.fld(qword_ptr(esi))?;
                a.fstp(dword_ptr(edi))?;
                a.lea(esi, esi + 8)?;
                a.lea(edi, edi + 4)?;
                a.loop_(again)?;
                a.ret()
            }),
            vec![],
        ),
    ];
    check_ir(
        "tc_x87_plain_shape",
        Vec::from(cases),
        2,
        &Hooks::none(),
        |ll| {
            assert_eq!(ll.matches("%f0 = alloca double").count(), 2);
            assert_eq!(ll.matches("fmul double").count(), 8);
            assert_eq!(ll.matches("fadd double").count(), 8);
            assert_eq!(ll.matches("fptrunc double").count(), 1);
            assert_eq!(ll.matches("br i1 ").count(), 1);
            for line in ll.lines() {
                assert!(
                    !line.contains(" call ")
                        && !line.contains("%fccb")
                        && !line.contains("%topb")
                        && !line.contains("_stackold"),
                    "{line}"
                );
            }
        },
    );
}

#[test]
fn tc_x87_saved_rounding_word() {
    let body = b(|a| {
        a.fnstcw(word_ptr(esp - 4))?;
        a.mov(ax, word_ptr(esp - 4))?;
        a.or(ah, 12)?;
        a.mov(word_ptr(esp - 2), ax)?;
        a.fldcw(word_ptr(esp - 2))?;
        a.fld(qword_ptr(esi))?;
        a.fistp(qword_ptr(esp - 16))?;
        a.fldcw(word_ptr(esp - 4))?;
        a.fld(qword_ptr(esi))?;
        a.fadd_2(st0, st0)?;
        a.fistp(dword_ptr(edi))?;
        a.ret()
    });
    check_target(
        "tc_x87_saved_word",
        [fun("ftol then nearest", body, vec![])],
        2,
        &Hooks {
            prep: &|k, c| {
                c.memory
                    .write::<f64>(DATA, if k == 0 { 1.875 } else { -1.875 })
            },
            ..Hooks::none()
        },
        true,
        |ll| {
            assert!(ll.contains("call i64 @llvm.x86.sse2.cvttsd2si64"));
            assert!(ll.contains("call i32 @llvm.x86.sse2.cvtsd2si("));
            assert!(ll.contains("fadd double"));
        },
    );
}

#[test]
fn tc_call_fallthrough_flags() {
    let _serial = crate::tests_exec::serial();
    const LEAF: u32 = CODE + SPAN;
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let leaf = install_leaf(
        &mut ctx,
        LEAF,
        b(|a| {
            a.add(eax, 1)?;
            a.ret()
        }),
    );
    for case in 0..4 {
        let caller = install_leaf(
            &mut ctx,
            CODE,
            b(move |a| {
                let mut other = a.create_label();
                a.push(2)?;
                a.popfd()?;
                a.std()?;
                a.stc()?;
                match case {
                    0 => a.cmp(eax, edx)?,
                    1 => a.test(ax, dx)?,
                    2 => a.dec(al)?,
                    _ => a.sbb(eax, edx)?,
                }
                a.jne(other)?;
                a.pushfd()?;
                a.pop(edi)?;
                a.call(LEAF as u64)?;
                a.ret()?;
                a.set_label(&mut other)?;
                a.pushfd()?;
                a.pop(ebx)?;
                a.call(LEAF as u64)?;
                a.ret()
            }),
        );
        let ll = llvm::module_tc_linked(
            &caller,
            &[(LEAF, &leaf)].into(),
            &|pc| Some(format!("tcc_{pc:x}")),
            &Default::default(),
        )
        .0;
        let folded = ll
            .lines()
            .any(|l| l.contains(" = or i32 ") && l.ends_with(", 68"));
        assert_eq!(folded, case != 3);
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_call_fallthrough_flags",
            &[CODE],
        ) else {
            return;
        };
        // PUSHFD also observes DF and DEC's input carry. A zero SBB
        // result can still borrow when the subtrahend is all ones.
        for (limit, stop) in [(2, LEAF), (3, DONE)] {
            unsafe { *m.limit = limit };
            for (a, b) in [(1, 1), (0, u32::MAX), (0x8000_0000, 1), (0x81, 0x80)] {
                assert!(!check_linked_call(&mut ctx, &m, CODE, stop, |ctx| {
                    ctx.cpu.regs.eax = a;
                    ctx.cpu.regs.edx = b;
                }));
            }
        }
    }
}
