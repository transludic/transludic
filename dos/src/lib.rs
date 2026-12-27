//! DOS for real-mode (16-bit MZ and COM) programs, and (flat/) for flat 32-bit DOS/4GW ones.
//!
//! One machine serves both: the BIOS, DOS and the PC's hardware are the flat layer's (flat/:
//! the 8259 PIC, the 8253 PIT, the keyboard controller, VGA, CMOS, the Sound Blaster with its
//! DMA and OPL3; int 10h, 16h, 1Ah, 33h, 15h, 2Fh; DOS's int 21h), with their registers read
//! as 16 bits and their pointers as segment:offset when the program runs in real mode
//! (`ctx.cpu.real_mode`). What this file adds is what a real-mode program sees differently:
//!
//! - its `int n` goes through the IVT (`int`): a vector the program hooked runs its handler;
//!   the others, and a handler that chains to the vector it replaced, reach the BIOS's
//!   handler for the vector, a builtin at F000:FE00h + n (`bios_stub`) that runs the service;
//! - hardware interrupts (flat::deliver_pending) call the IVT's handler (`irq16`);
//! - DOS's real-mode memory, vectors, PSP and overlays (dosapi.rs).

mod dosapi;
pub mod flat;
pub mod guard;
pub mod services;

use std::{
    cell::{RefCell, RefMut},
    sync::LazyLock,
};

use host::SingleThreader;
use runtime::{CPU, CodeMap, Cont, Context, EXEData, Mappings, Memory, Regs, SegOfs, segofs};
use zerocopy::FromBytes;

/// Set once the run's end was reported (the program's exit, or a panic): the wasm exit's own
/// panic (flat::exit) and panics after the first aren't new failures.
static ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Report a Rust panic as a failure, once, before it aborts: `host::report("fail")` with kind
/// "panic", its message and source location (`at`), the JSON winapi's crash.rs reports for a
/// Windows program. Natively a `THESEUS_FAIL {json}` line on stderr; on the web a message to the
/// page, which shows it and sends it to telemetry instead of the bare "RuntimeError: unreachable
/// executed" the abort's trap would leave (issue 1860: a DOS program had no such hook). The hook
/// before it (the host's: the message on the console) still runs. Installed once.
pub(crate) fn install_panic_report() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !ENDED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                host::report("fail", &panic_json(info));
            }
            prev(info);
        }));
    });
}

/// The run's end was reported by other means (the program exited): later panics aren't failures.
pub(crate) fn note_ended() {
    ENDED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A panic's failure JSON (`fail_json`) from its payload and location.
fn panic_json(info: &std::panic::PanicHookInfo) -> String {
    let payload = info.payload();
    let msg = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(a panic without a message)");
    let at = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_default();
    fail_json(msg, &at)
}

/// {"kind":"panic","msg":<msg>,"at":<at>}.
fn fail_json(msg: &str, at: &str) -> String {
    format!(
        "{{\"kind\":\"panic\",\"msg\":{},\"at\":{}}}",
        json_str(msg, 1000),
        json_str(at, 300)
    )
}

/// `s` as a JSON string, at most `max` characters of it.
fn json_str(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max).saturating_add(2));
    out.push('"');
    for c in s.chars().take(max) {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The segment a COM file was observed loaded at in a running DOS environment.
pub const DOSBOX_SEG: u16 = 0x813;

/// A real-mode program's memory: every address a segment:offset can form (FFFF:FFFFh is
/// 10FFEFh, the high memory area, as with the A20 line enabled), and room for a buffer that
/// starts there, so a guest pointer never reaches past the end.
pub const REAL_MEMORY: usize = 0x12_0000;

/// Read a real-mode IVT entry (`n` in `0..=255`) directly from guest memory without slice
/// indexing.
fn ivt_entry(mem: &Memory, n: u8) -> SegOfs {
    let base = u32::from(n) << 2;
    SegOfs {
        ofs: mem.read::<u16>(base),
        seg: mem.read::<u16>(base | 2),
    }
}

pub fn ivt<'a>(mem: &'a mut Memory) -> &'a mut [SegOfs] {
    <[SegOfs]>::mut_from_prefix_with_elems(&mut mem.bytes, 0x400)
        .unwrap()
        .0
}

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
struct PSP {
    int20: [u8; 2],
    memory_top: u16,
    /// TODO: other fields, pad out for now
    padding1: [u8; 0x28],
    /// environment segment
    environment: u16,
    padding2: [u8; 0x52],
    args_len: u8,
    args: [u8; 0x7f],
}

impl PSP {
    fn new() -> Self {
        PSP {
            int20: [0xcd, 0x20],
            memory_top: 0,
            padding1: [0; 0x28],
            environment: 0,
            padding2: [0; 0x52],
            args_len: 0,
            args: [0; 0x7f],
        }
    }

    fn set_args(&mut self, args: &str) {
        let args = &args.as_bytes()[..args.len().min(0x7e)];
        self.args_len = args.len() as u8;
        self.args[..args.len()].copy_from_slice(args);
        self.args[args.len()] = b'\r';
    }
}

pub fn load(exe: &EXEData, command_line: Option<&str>) -> Context {
    load_path(exe, command_line, "S:\\READ.EXE")
}

/// `load` with the program's DOS path (`C:\PLAYFATE.EXE`), which the environment block ends
/// with (RBIL INT 21/AH=4Bh: DOS 3+ appends the program's full name). C start-ups take argv[0]
/// from it, and programs such as LucasArts' SCUMM open their data files by it (issue 1529).
pub fn load_path(exe: &EXEData, command_line: Option<&str>, exe_path: &str) -> Context {
    host::init();
    #[cfg(not(test))]
    install_panic_report();
    load_image_path(exe, command_line, exe_path)
}

/// `load` after the host's set-up: memory, the IVT and BIOS data, the arena, the environment
/// and the PSP, the program's image and registers.
pub(crate) fn load_image(exe: &EXEData, command_line: Option<&str>) -> Context {
    load_image_path(exe, command_line, "S:\\READ.EXE")
}

/// `load_image` with the program's DOS path for the environment block.
pub(crate) fn load_image_path(
    exe: &EXEData,
    command_line: Option<&str>,
    exe_path: &str,
) -> Context {
    let mut memory = Memory::leak_new(REAL_MEMORY);
    // programs can write to memory address zero to overwrite the IVT
    memory.null_page = false;

    // The IVT (every vector at the BIOS's handler) and the BIOS data area, as the flat
    // layer's.
    flat::setup_bios(&mut memory);

    let psp = (exe.image_base >> 4) as u16;
    {
        let mut state = state();
        state.psp_segment = psp;
        state.dta = (psp, 0x80);
    }
    flat::state().dta = (psp as u32).wrapping_mul(16).wrapping_add(0x80);

    // Values as observed in a running DOS environment; BLASTER as the emulated card (flat/sb.rs: base 220h, IRQ 5, DMA 1, high
    // DMA 5), the flat layer's.
    let environment = [
        b"COMSPEC=Z:\\COMMAND.COM".as_slice(),
        b"PATH=Z:\\;Z:\\SYSTEM;Z:\\BIN;Z:\\DOS;Z:\\4DOS;Z:\\DEBUG;Z:\\TEXTUTIL",
        b"PROMPT=$P$G",
        b"BLASTER=A220 I5 D1 H5 P330 T6",
        b"",     // list terminator
        b"\x01", // count of following strings
        exe_path.as_bytes(),
        //b"UNT.COM\0",  // observed in a running DOS environment's memory, but likely not needed
    ]
    .join(b"\0".as_slice());
    let environment_segment = 0x7ca; // value as observed in a running DOS environment
    // provenance: clean RBIL INT 21/AH=26h (PSP 2Ch: the environment's segment); SPEC.md §1.2
    let env_at = segofs(environment_segment, 0) as usize;
    match env_at
        .checked_add(environment.len())
        .and_then(|end| memory.bytes.get_mut(env_at..end))
    {
        Some(dst) => {
            for (d, &b) in dst.iter_mut().zip(&environment) {
                *d = b;
            }
        }
        None => log::warn!("dos: no memory for the environment at {environment_segment:04x}h"),
    }

    // The arena (SPEC.md §1.2, issue 698): the program's memory block, all of conventional
    // memory, as DOS gives an EXE (it gives back what it doesn't need with int 21h 4Ah); below
    // it the environment's, which the chain starts at.
    // Its bytes, and the NUL that ends the program's name.
    // provenance: clean RBIL INT 21/AH=26h, Table 01628; SPEC.md §1.2 (the environment block, the chain's first MCB)
    let env_len = environment.len().saturating_add(1);
    let first = dosapi::mcb::setup(&mut memory, psp, environment_segment, env_len);
    state().first_mcb = first;

    let mut psp = PSP::new();
    psp.memory_top = 0x9fff; // value as observed in a running DOS environment
    psp.environment = environment_segment;
    psp.set_args(command_line.unwrap_or(""));
    memory.write(exe.image_base, psp);

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    (exe.init)(&mut regs, &mut memory, &mut mappings);

    let mut ctx = Context::new(
        CPU::default(),
        0,
        1,
        memory,
        CodeMap::join([exe.blocks, BIOS]),
        exe.funcs,
    );
    ctx.cpu.regs = regs;
    ctx.cpu.real_mode = true;
    ctx
}

/// The blocks this layer adds to a real-mode program's: the BIOS's handlers (bios_stub), and
/// the return to the host.
pub(crate) const BIOS: CodeMap<runtime::ContFn> = CodeMap(&[
    runtime::code_table!(runtime::ContFn, {
        let mut rows = [(0, BIOS_STUBS[0][0]); 256];
        let all = BIOS_STUBS;
        let mut stubs: &[runtime::ContFn] = all.as_flattened();
        let mut left: &mut [(u32, runtime::ContFn)] = &mut rows;
        let mut n = 0u8;
        while let [stub, more @ ..] = stubs {
            let [row, after @ ..] = left else {
                break;
            };
            let (seg, ofs) = flat::bios_vector(n);
            *row = (runtime::segofs(seg, ofs), *stub);
            left = after;
            stubs = more;
            // (From 255, the last, to 0.)
            n = n.wrapping_add(1);
        }
        assert!(left.is_empty() && stubs.is_empty(), "a stub per vector");
        rows
    }),
    runtime::code_table!(
        runtime::ContFn,
        [(
            runtime::RETURN_FROM_X86_ADDR16.abs(),
            Context::return_from_x86 as runtime::ContFn
        )]
    ),
]);

pub fn start(ctx: &mut Context, exe: &EXEData) {
    assert!(ctx.cpu.real_mode);
    // A real-mode program reaches at most 1 MB + 64 KB: accesses past its memory log natively
    // what traps on the web.
    guard::install(
        &ctx.memory,
        (REAL_MEMORY as u32).saturating_add(0x1_0000),
        ctx.blocks,
    );
    guard::set_regs(&ctx.cpu.regs);
    install_real_hooks();
    if !exe.funcs.is_empty() {
        runtime::interrupt::set_handler(flat::deliver_pending);
        flat::hw::start_ticker();
    }
    let exited = state().exited.clone();
    run_loop(ctx, exe.entry_point, true, |_ctx| {
        !exited.load(std::sync::atomic::Ordering::Relaxed)
    });
}

/// Real-mode `RealHost` for `run_real_miss` (`#3095`) when a real-mode IR function takes an SMC
/// guard miss or jumps into uncompiled 16-bit code.
struct RealDosHost;

thread_local! {
    static REAL_MISS_STOPPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl runtime::interp_api::RealHost for RealDosHost {
    fn poll(&mut self, ctx: &mut Context, _ip: u16) {
        let if_on = ctx.cpu.flags.bits() & 0x200 != 0;
        runtime::dos::set_if(if_on);
        flat::deliver_pending(ctx);
        let f = (ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit();
        ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
    }

    fn halt(&mut self, ctx: &mut Context, _ip: u16) -> bool {
        let if_on = ctx.cpu.flags.bits() & 0x200 != 0;
        runtime::dos::set_if(if_on);
        flat::idle::halt(ctx);
        let f = (ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit();
        ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
        true
    }

    fn int(&mut self, ctx: &mut Context, n: u8) -> bool {
        // A divide error nobody handles: no service of the BIOS's. The interpreter stops and names
        // it (interp/real.rs divide_error).
        if n == 0 {
            return false;
        }
        let v = ivt_entry(&ctx.memory, n);
        if !is_bios(v, n) && (v.seg, v.ofs) != (0, 0) {
            return false;
        }
        let saved_if = runtime::dos::interrupts_enabled();
        runtime::dos::set_if(ctx.cpu.flags.bits() & 0x200 != 0);
        if service(ctx, n).is_some() {
            REAL_MISS_STOPPED.with(|s| s.set(true));
        }
        runtime::dos::set_if(saved_if);
        true
    }

    fn host_code(
        &mut self,
        ctx: &mut Context,
        cs: u16,
        ip: u16,
    ) -> Option<Result<(u16, u16), String>> {
        if cs != 0xf000 {
            return None;
        }
        ctx.cpu.fpu.to_plain(); // a compiled handler may run in the service
        let n = (0..=255u8).find(|&n| flat::bios_vector(n) == (cs, ip))?;
        let saved_if = runtime::dos::interrupts_enabled();
        runtime::dos::set_if(ctx.cpu.flags.bits() & 0x200 != 0);
        if service(ctx, n).is_some() {
            REAL_MISS_STOPPED.with(|s| s.set(true));
        }
        runtime::dos::set_if(saved_if);
        let ret_ip = ctx.pop16();
        let ret_cs = ctx.pop16();
        let popped = u32::from(ctx.pop16());
        let f = if matches!(n, 0x08..=0x0f | 0x70..=0x77) {
            (ctx.cpu.flags.bits() & !0xffff) | popped
        } else {
            (ctx.cpu.flags.bits() & !0x300) | (popped & 0x300)
        };
        ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
        Some(Ok((ret_cs, ret_ip)))
    }
}

/// Run the 16-bit real-mode interpreter from `cs:ip` on an SMC guard miss or uncompiled target
/// until a compiled block or function head (or BIOS stub) is reached (`#3095`).
pub fn run_real_smc_miss(ctx: &mut Context, cs: u16, ip: u16) -> u32 {
    struct ResetStopped(bool);
    impl Drop for ResetStopped {
        fn drop(&mut self) {
            REAL_MISS_STOPPED.with(|s| s.set(self.0));
        }
    }
    let _reset = ResetStopped(REAL_MISS_STOPPED.with(|s| s.replace(false)));
    let f = (ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit();
    ctx.cpu.flags = runtime::Flags::from_bits_retain(f);
    let mut host = RealDosHost;
    let (new_cs, new_ip) = runtime::interp_api::run_real_miss(
        ctx,
        cs,
        ip,
        &|c, c_cs, c_ip| {
            if REAL_MISS_STOPPED.with(std::cell::Cell::get) {
                return true;
            }
            let a = segofs(c_cs, c_ip);
            c.find_func(a).is_some() || c.find_block(a).is_some()
        },
        &mut host,
        50_000_000,
    )
    .unwrap_or_else(|e| {
        runtime::note_failure("real-smc", segofs(cs, ip));
        panic!("real-mode SMC miss failed at {cs:04x}:{ip:04x}: {e}");
    });
    runtime::dos::set_if(ctx.cpu.flags.bits() & 0x200 != 0);
    if REAL_MISS_STOPPED.with(std::cell::Cell::get) {
        return runtime::RETURN_FROM_X86_ADDR16.abs();
    }
    ctx.cpu.regs.set_cs(new_cs);
    segofs(new_cs, new_ip)
}

/// Real-mode IR `int n` hook: runs hooked IVT handlers directly via `push_ivt_frame`, or runs
/// the BIOS/DOS `service` in place and returns `segofs(CS, next_ip)` (or
/// `RETURN_FROM_X86_ADDR16` on exit/TSR).
pub fn real_int(ctx: &mut Context, n: u8, next_ip: u16) -> u32 {
    let v = ivt_entry(&ctx.memory, n);
    if !is_bios(v, n) {
        return runtime::tcir_real::push_ivt_frame(ctx, v.seg, v.ofs, next_ip);
    }
    if service(ctx, n).is_some() {
        return runtime::RETURN_FROM_X86_ADDR16.abs();
    }
    segofs(ctx.cpu.regs.cs, next_ip)
}

/// Real-mode IR `#DE` (`INT 0`) hook (`#3157`): if IVT[0] is hooked by the program (neither
/// `0000:0000` nor BIOS `F000:FE00`), deliver `INT 0` with `faulting_ip` on the stack and
/// unchanged registers; otherwise delegate to `runtime::default_divide_error`.
pub fn real_divide_error(
    ctx: &mut Context,
    faulting_ip: u16,
    next_ip: u16,
    zero: bool,
) -> Option<u32> {
    let v = ivt_entry(&ctx.memory, 0);
    if !is_bios(v, 0) && (v.seg, v.ofs) != (0, 0) {
        return Some(runtime::tcir_real::push_ivt_frame(
            ctx,
            v.seg,
            v.ofs,
            faulting_ip,
        ));
    }
    let cs = ctx.cpu.regs.cs;
    runtime::default_divide_error(ctx, segofs(cs, faulting_ip), segofs(cs, next_ip), zero)
}

/// Real-mode IR `hlt` hook: wait for the next hardware interrupt when IF is enabled.
pub fn real_hlt(ctx: &mut Context, _next_ip: u16) -> bool {
    flat::idle::halt(ctx);
    true
}

/// Install the `dos` crate's hooks for real-mode IR (`tcir_real`) and real-mode interpreter
/// port I/O (`runtime::dos`).
pub fn install_real_hooks() {
    runtime::dos::set_hooks(runtime::dos::Hooks {
        int: |ctx, n, _| {
            let _ = service(ctx, n);
        },
        port_in: flat::hw::port_in,
        port_out: flat::hw::port_out,
        descriptor: |_| None,
    });
    runtime::tcir_real::set_hooks(runtime::tcir_real::RealHooks {
        int: real_int,
        port_in: flat::hw::port_in,
        port_out: flat::hw::port_out,
        divide_error: real_divide_error,
        smc_miss: run_real_smc_miss,
        hlt: real_hlt,
    });
}

pub fn run_loop(
    ctx: &mut Context,
    start: runtime::Cont,
    allow_interrupts: bool,
    mut cond: impl FnMut(&mut Context) -> bool,
) {
    let mut f = start;
    let mut i = 0;
    while cond(ctx) {
        if allow_interrupts && i % 0x2000 == 0 {
            // A program spinning on memory only an interrupt changes waits for it (idle.rs).
            flat::idle::memory_spin(ctx, &mut f);
            // The hardware interrupts that came due (the shared machine's: flat/hw.rs), and
            // the host's input, frames and audio.
            flat::deliver_pending(ctx);
        }
        ctx.cont_pc = f.1;
        f = f.0(ctx);
        i += 1;
    }
}

/// A hardware interrupt `vector` came due (flat::deliver_pending, with the PIC's in-service
/// bit set; it ends the interrupt when this returns): the IVT's handler runs, with an
/// interrupt frame, until it irets. If it is the BIOS's own, its default runs directly: the
/// timer (08h) counts the BIOS tick at 0040:006Ch; the others do nothing.
pub fn irq16(ctx: &mut Context, vector: u8) {
    let handler = ivt(&mut ctx.memory)[vector as usize];
    if is_bios(handler, vector) {
        bios_irq_default(ctx, vector);
        return;
    }
    call_interrupt(ctx, handler);
}

fn is_bios(v: SegOfs, n: u8) -> bool {
    (v.seg, v.ofs) == flat::bios_vector(n)
}

/// The BIOS's handler of hardware interrupt `vector`, with the PIC handled by the caller. The
/// timer (08h) counts its tick, then calls the user timer tick, int 1Ch, when the program
/// hooked it (RBIL INT 08, INT 1C; issue 885).
fn bios_irq_default(ctx: &mut Context, vector: u8) {
    if vector == 0x08 {
        flat::bios_tick(&mut ctx.memory);
        let user = ivt(&mut ctx.memory).get(0x1c).copied();
        if let Some(user) = user.filter(|&u| !is_bios(u, 0x1c)) {
            call_interrupt(ctx, user);
        }
    }
}

/// Call a seg:ofs as an interrupt handler: an interrupt frame (flags, cs, ip) on the stack, run
/// until it irets (the stack back where it was), then continue where we were (the frame's
/// return address isn't used: it is the handler's own, a valid address).
fn call_interrupt(ctx: &mut Context, handler: SegOfs) {
    let cs = ctx.cpu.regs.cs;
    let esp = ctx.cpu.regs.esp;
    push_flags_enter(ctx);
    ctx.push16(handler.seg);
    ctx.push16(handler.ofs);
    let f = ctx.jmpf16(handler.seg, handler.ofs);
    run_loop(ctx, f, false, |ctx| ctx.cpu.regs.esp != esp);
    ctx.cpu.regs.cs = cs;
}

/// Call a far procedure seg:ofs (it returns with retf) with the registers as they are (a
/// driver's callback into the program: the mouse event handler).
pub fn call_far16(ctx: &mut Context, seg: u16, ofs: u16) {
    let cs = ctx.cpu.regs.cs;
    let esp = ctx.cpu.regs.esp;
    // The return address: the procedure's own, never used (the loop ends when the stack is
    // back where it was).
    ctx.push16(seg);
    ctx.push16(ofs);
    let f = ctx.jmpf16(seg, ofs);
    run_loop(ctx, f, false, |ctx| ctx.cpu.regs.esp != esp);
    ctx.cpu.regs.cs = cs;
}

pub fn run(exe: &EXEData) {
    let mut ctx = load(exe, None);
    start(&mut ctx, exe);
}

static STATE: LazyLock<SingleThreader<RefCell<State>>> =
    LazyLock::new(|| SingleThreader::new(RefCell::new(State::new())));

/// The real-mode layer's own state; the machine's (hardware, files, BIOS) is flat::state()'s.
pub struct State {
    /// Whether the process has exited.
    // We wrap this in some threading goop so that we can check it on every iteration through the main trampoline.
    exited: std::sync::Arc<std::sync::atomic::AtomicBool>,
    psp_segment: u16,
    /// The first memory control block of the DOS arena's chain (int 21h 48h-4Ah).
    first_mcb: u16,
    /// The disk transfer area as the program set it (int 21h 1Ah, 2Fh): segment, offset.
    dta: (u16, u16),
}

impl State {
    fn new() -> Self {
        State {
            exited: Default::default(),
            psp_segment: 0,
            first_mcb: 0,
            dta: (0, 0x80),
        }
    }
}

pub fn state() -> RefMut<'static, State> {
    STATE.get().borrow_mut()
}

/// `int n` from translated code, `next_ip` the instruction after it. As on the machine, it
/// goes through the IVT: a vector the program hooked gets an interrupt frame and its handler;
/// one still at the BIOS's handler is served here directly (what the handler would do, without
/// the round trip), and execution continues at `next_ip` unless the service ends the program.
pub fn int(ctx: &mut Context, next_ip: u16, interrupt: u8) -> Cont {
    let v = ivt(&mut ctx.memory)[interrupt as usize];
    if !is_bios(v, interrupt) {
        push_flags_enter(ctx);
        ctx.push16(ctx.cpu.regs.cs);
        ctx.push16(next_ip);
        return ctx.jmpf16(v.seg, v.ofs);
    }
    if let Some(next) = service(ctx, interrupt) {
        return next;
    }
    ctx.indirect16((ctx.cpu.regs.cs, next_ip).into())
}

/// An interrupt's entry, as the CPU's INT and hardware interrupts in real mode: the flags pushed
/// with the program's IF (runtime::dos's, which cli/sti/popf set), then IF and TF cleared, so a
/// hardware interrupt can't pre-empt the handler until it does `sti` or returns with `iret`
/// (Intel SDM INT n / real-address-mode operation; issue 497).
fn push_flags_enter(ctx: &mut Context) {
    let flags = (ctx.cpu.flags.bits() & !0x200) | runtime::dos::if_bit();
    ctx.push16(flags as u16);
    runtime::dos::set_if(false);
    // TF (bit 8) isn't modelled; cleared all the same.
    ctx.cpu.flags = runtime::Flags::from_bits_retain(ctx.cpu.flags.bits() & !0x100);
}

/// The BIOS's handler of vector N (F000:FE00h + N; the IVT's entry until the program sets
/// it), reached by a far jump or call from the program's own handler of N chaining to it, or
/// by a hardware interrupt the program's handler passed on. A software interrupt's service runs
/// and returns as the BIOS's do, with `retf 2`: its results in the flags too. A hardware
/// interrupt's default (bios_irq_default) returns with `iret`.
fn bios_stub<const N: u8>(ctx: &mut Context) -> Cont {
    if let Some(next) = service(ctx, N) {
        return next;
    }
    if matches!(N, 0x08..=0x0f | 0x70..=0x77) {
        return ctx.iret16();
    }
    let ip = ctx.pop16();
    let cs = ctx.pop16();
    // The caller's flags, discarded: the service's stand; but its IF comes back, as from the
    // BIOS's and DOS's own handlers (they `sti` and return with the caller's IF): a program's
    // hook chaining to them must not leave interrupts off (the INT that entered cleared it).
    let flags = ctx.pop16();
    runtime::dos::set_if(flags & 0x200 != 0);
    ctx.jmpf16(cs, ip)
}

macro_rules! stub_row {
    ($h:literal) => {
        [
            bios_stub::<{ $h * 16 }>,
            bios_stub::<{ $h * 16 + 1 }>,
            bios_stub::<{ $h * 16 + 2 }>,
            bios_stub::<{ $h * 16 + 3 }>,
            bios_stub::<{ $h * 16 + 4 }>,
            bios_stub::<{ $h * 16 + 5 }>,
            bios_stub::<{ $h * 16 + 6 }>,
            bios_stub::<{ $h * 16 + 7 }>,
            bios_stub::<{ $h * 16 + 8 }>,
            bios_stub::<{ $h * 16 + 9 }>,
            bios_stub::<{ $h * 16 + 10 }>,
            bios_stub::<{ $h * 16 + 11 }>,
            bios_stub::<{ $h * 16 + 12 }>,
            bios_stub::<{ $h * 16 + 13 }>,
            bios_stub::<{ $h * 16 + 14 }>,
            bios_stub::<{ $h * 16 + 15 }>,
        ]
    };
}

/// The BIOS's handlers, by vector (16 rows of 16).
const BIOS_STUBS: [[runtime::ContFn; 16]; 16] = [
    stub_row!(0),
    stub_row!(1),
    stub_row!(2),
    stub_row!(3),
    stub_row!(4),
    stub_row!(5),
    stub_row!(6),
    stub_row!(7),
    stub_row!(8),
    stub_row!(9),
    stub_row!(10),
    stub_row!(11),
    stub_row!(12),
    stub_row!(13),
    stub_row!(14),
    stub_row!(15),
];

/// Run a service with the registers as a 16-bit program has them: the flat layer's services
/// read ECX, EDX, ESI, EDI as counts and offsets and may write whole 32-bit registers, so they
/// see the high halves as zero, and the program's high halves come back unchanged (a real-mode
/// DOS or BIOS call doesn't touch them).
fn with_16bit_regs<T>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> T) -> T {
    let r = &mut ctx.cpu.regs;
    let high = [r.eax, r.ebx, r.ecx, r.edx, r.esi, r.edi, r.ebp].map(|v| v & 0xffff_0000);
    for v in [
        &mut r.eax, &mut r.ebx, &mut r.ecx, &mut r.edx, &mut r.esi, &mut r.edi, &mut r.ebp,
    ] {
        *v &= 0xffff;
    }
    let out = f(ctx);
    let r = &mut ctx.cpu.regs;
    for (v, h) in [
        &mut r.eax, &mut r.ebx, &mut r.ecx, &mut r.edx, &mut r.esi, &mut r.edi, &mut r.ebp,
    ]
    .into_iter()
    .zip(high)
    {
        *v = h | (*v & 0xffff);
    }
    out
}

/// The real-mode program's segment bases for the flat layer's services that take them.
fn real_bases(ctx: &Context) -> flat::bios::Real {
    flat::bios::Real {
        es: (ctx.cpu.regs.es as u32) << 4,
        ds: (ctx.cpu.regs.ds as u32) << 4,
    }
}

/// The services of software interrupt `n` (the BIOS's and DOS's handlers): the shared
/// machine's (flat/), with 16-bit registers. Some(next) if the program doesn't go on after the
/// `int` (it ended).
pub fn service(ctx: &mut Context, n: u8) -> Option<Cont> {
    services::note_int(n, ctx.cpu.regs.get_ax());
    flat::idle::io();
    as_bios(ctx, |ctx| service_body(ctx, n))
}

/// A BIOS or DOS service runs with interrupts on, as theirs do (they `sti` on entry, and return
/// with the caller's flags): one that waits (a key, int 16h 00h) must see the hardware
/// interrupts the program's own handlers feed it, even when the program called it after a `cli`
/// or through a hook the INT entered with IF clear. The caller's IF comes back after.
fn as_bios<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> R {
    let saved = runtime::dos::interrupts_enabled();
    runtime::dos::set_if(true);
    let r = f(ctx);
    runtime::dos::set_if(saved);
    r
}

fn service_body(ctx: &mut Context, n: u8) -> Option<Cont> {
    with_16bit_regs(ctx, |ctx| {
        match n {
            // Terminate and stay resident: the run ends here (dosapi::tsr).
            0x21 if ctx.cpu.regs.get_ah() == 0x31 => return Some(dosapi::tsr(ctx)),
            0x10 => {
                let real = real_bases(ctx);
                flat::bios::int10_real(ctx, Some(&real));
            }
            0x16 => flat::bios::int16(ctx),
            0x1a => flat::bios::int1a(ctx),
            0x21 => {
                let real = real_bases(ctx);
                flat::int21::int21_real(ctx, &real);
            }
            0x2f => flat::bios::int2f(ctx),
            0x33 => flat::bios::int33(ctx),
            0x15 => flat::bios::int15(ctx),
            // Equipment list (RBIL INT 11): the BIOS data area's word at 0040:0010h (the
            // program may have changed it, as Fate of Atlantis does for the video bits).
            0x11 => {
                let w = ctx.memory.read::<u16>(0x410);
                ctx.cpu.regs.set_ax(w);
            }
            // Conventional memory size (RBIL INT 12): KB, the BIOS data area's 0040:0013h.
            0x12 => {
                let kb = ctx.memory.read::<u16>(0x413);
                ctx.cpu.regs.set_ax(kb);
            }
            // EMS (RBIL INT 67): no expanded memory manager (no EMM386: programs find none,
            // the "EMMXXXX0" device doesn't open). Its vector is the BIOS's iret: registers
            // unchanged, so a program that calls it anyway sees AH nonzero, an error (logged).
            0x67 => flat::info_once(format!(
                "int 67h ax={:04x}: no EMS driver (registers unchanged)",
                ctx.cpu.regs.get_ax()
            )),
            // The hardware interrupts' vectors, reached by software (`int 08h`, or a handler
            // passing the interrupt on): the BIOS's defaults (the timer counts its tick).
            0x08..=0x0f | 0x70..=0x77 => bios_irq_default(ctx, n),
            // Breakpoint, user timer tick, Ctrl-Break, critical error and Ctrl-C (03h, 1Ch,
            // 1Bh, 23h, 24h): the BIOS's and DOS's defaults return at once (24h: AL = 00h,
            // ignore the error; RBIL INT 24).
            0x03 | 0x1b | 0x1c | 0x23 => {}
            0x24 => ctx.cpu.regs.set_al(0),
            // DOS idle (RBIL INT 28): the program is idle (idle.rs).
            0x28 => flat::idle::poll(ctx, flat::idle::Poll::Yield),
            // int 20h (RBIL INT 20, the PSP's first bytes): terminate with code 0.
            0x20 => flat::exit(0),
            _ => flat::info_once(format!(
                "int {n:02x}h ax={:04x}: no handler (the BIOS's iret, registers unchanged)",
                ctx.cpu.regs.get_ax()
            )),
        }
        None
    })
}

/// Supply the program's files (by DOS name) instead of the host's directory: they are then
/// all the files there are, read-only (flat::files::Files::provider).
pub fn set_read_file(f: impl FnMut(&str) -> Option<Vec<u8>> + 'static) {
    flat::state().files.provider = Some(Box::new(f));
}

/// IN — Input From Port: the shared machine's ports (flat/hw.rs), absent ones reading FFh.
pub fn in_(ctx: &mut Context, port: u16) -> u8 {
    flat::hw::port_in(ctx, port, 8) as u8
}

/// IN AX, DX: two byte reads, port then port + 1.
pub fn in16(ctx: &mut Context, port: u16) -> u16 {
    flat::hw::port_in(ctx, port, 16) as u16
}

/// OUT: the shared machine's ports (flat/hw.rs), writes to absent ones logged and dropped.
pub fn out(ctx: &mut Context, port: u16, data: u8) {
    flat::hw::port_out(ctx, port, 8, data as u32);
}

/// OUT DX, AX: two byte writes, AL to port, AH to port + 1 (as the VGA's index/data pairs take
/// them).
pub fn out16(ctx: &mut Context, port: u16, data: u16) {
    flat::hw::port_out(ctx, port, 16, data as u32);
}

pub fn dump_com(ctx: &mut Context) -> &[u8] {
    let data = &ctx.memory[segofs(DOSBOX_SEG, 0x100)..];
    let end = data.iter().rposition(|&x| x != 0).map_or(0, |e| e + 1);
    &data[..end]
}

/// End the real-mode run loop without terminating the process (used by TSR `int 21h` AH=31h).
pub fn exit(_ctx: &mut Context) -> runtime::Cont {
    state()
        .exited
        .store(true, std::sync::atomic::Ordering::Relaxed);
    runtime::Cont(Context::return_from_x86, 0)
}

/// Handler for PSP:0000 in a .COM program (`int 20h` at offset 0; H549): terminates through
/// `flat::exit(0)` just like `int 20h`, flushing logs and services and reporting exit on the web,
/// and exiting cleanly even if reached from a nested interrupt handler or callback.
pub fn com_exit(_ctx: &mut Context) -> runtime::Cont {
    flat::exit(0)
}

#[cfg(test)]
mod panic_report_tests {
    use super::*;

    /// A panic's report names its message and where it was raised, as JSON the page parses
    /// (issue 1860: the page only had "RuntimeError: unreachable executed").
    #[test]
    fn fail_json_escapes_message_and_location() {
        assert_eq!(
            fail_json("mouse \"x\"\n\\3\u{1}", "dos/src/flat/hw.rs:12:5"),
            "{\"kind\":\"panic\",\"msg\":\"mouse \\\"x\\\"\\n\\\\3\\u0001\",\"at\":\"dos/src/flat/hw.rs:12:5\"}"
        );
        assert_eq!(json_str("abcdef", 3), "\"abc\"");
    }
}

#[cfg(test)]
mod real_ir_tests {
    use super::*;

    fn test_real_ctx(funcs: CodeMap<runtime::FuncFn>) -> Context {
        let mut memory = Memory::leak_new(REAL_MEMORY);
        memory.null_page = false;
        flat::setup_bios(&mut memory);
        let mut ctx = Context::new(CPU::default(), 0, 1, memory, BIOS, funcs);
        ctx.cpu.real_mode = true;
        ctx.cpu.regs.ss = 0x5000;
        ctx.cpu.regs.esp = 0x0200;
        ctx.cpu.regs.cs = 0x1000;
        ctx
    }

    #[test]
    fn run_real_smc_miss_hands_back_to_compiled_func() {
        flat::svc_tests::run(|| {
            fn dummy(_: &mut Context, pc: u32) -> u32 {
                pc
            }
            let funcs = CodeMap::made(&[(0x10000, dummy as runtime::FuncFn), (0x10006, dummy)]);
            let mut ctx = test_real_ctx(funcs);
            // 1000:0000: mov ax, 0x4321; add ax, 0x0007; (1000:0006) mov bx, 0x7777
            let code = [0xb8, 0x21, 0x43, 0x05, 0x07, 0x00, 0xbb, 0x77, 0x77];
            ctx.memory[0x10000..][..code.len()].copy_from_slice(&code);
            ctx.cpu.regs.ebx = 0x2222;
            runtime::dos::set_if(true);
            let next = run_real_smc_miss(&mut ctx, 0x1000, 0x0000);
            assert_eq!(next, segofs(0x1000, 0x0006));
            assert_eq!(ctx.cpu.regs.get_ax(), 0x4328);
            assert_eq!(ctx.cpu.regs.get_bx(), 0x2222);
            assert!(runtime::dos::interrupts_enabled());
        });
    }

    #[test]
    fn real_divide_error_delivers_hooked_int0_and_truncates_unhooked() {
        flat::svc_tests::run(|| {
            let mut ctx = test_real_ctx(CodeMap::EMPTY);
            // Unhooked BIOS IVT[0] (F000:FE00): overflow returns None (truncates).
            assert_eq!(real_divide_error(&mut ctx, 0x0010, 0x0012, false), None);

            // Hook IVT[0] -> 2000:0050.
            ivt(&mut ctx.memory)[0] = SegOfs::new(0x2000, 0x0050);
            ctx.cpu.regs.cs = 0x1234;
            ctx.cpu.flags = runtime::Flags::DF | runtime::Flags::ZF;
            runtime::dos::set_if(true);
            let sp_before = ctx.cpu.regs.get_sp();
            let target = real_divide_error(&mut ctx, 0x0040, 0x0042, true);
            assert_eq!(target, Some(segofs(0x2000, 0x0050)));
            assert_eq!(ctx.cpu.regs.cs, 0x2000);
            assert!(!runtime::dos::interrupts_enabled(), "INT 0 clears IF");
            assert_eq!(ctx.cpu.regs.get_sp(), sp_before.wrapping_sub(6));
            assert_eq!(ctx.pop16(), 0x0040, "faulting IP pushed");
            assert_eq!(ctx.pop16(), 0x1234, "caller CS pushed");
            let saved_flags = ctx.pop16();
            assert_ne!(saved_flags & 0x0400, 0, "DF saved");
            assert_ne!(saved_flags & 0x0200, 0, "IF saved");
            assert_ne!(saved_flags & 0x0040, 0, "ZF saved");
        });
    }

    /// `div` by zero, and a quotient too big, in code the interpreter runs, with no INT 0 handler:
    /// it stops and names the instruction, and doesn't go on behind it with AX as it was.
    #[test]
    fn interpreted_real_divide_error_without_a_handler_stops() {
        flat::svc_tests::run(|| {
            for divisor in [0u8, 1] {
                let mut ctx = test_real_ctx(CodeMap::EMPTY);
                // 1000:0000: mov ax, 0x1234; mov cl, divisor; div cl; nop; hlt
                let code = [0xb8, 0x34, 0x12, 0xb1, divisor, 0xf6, 0xf1, 0x90, 0xf4];
                ctx.memory[0x10000..][..code.len()].copy_from_slice(&code);
                let r = runtime::interp_api::run_real_miss(
                    &mut ctx,
                    0x1000,
                    0,
                    &|_, _, ip| ip == 7,
                    &mut RealDosHost,
                    1000,
                );
                let why = r.expect_err("went on behind the div");
                assert!(
                    why.contains("unhandled divide error") && why.contains("1000:0005"),
                    "{why}"
                );
            }
        });
    }

    #[test]
    fn real_int_dispatches_hooked_and_bios() {
        flat::svc_tests::run(|| {
            let mut ctx = test_real_ctx(CodeMap::EMPTY);
            // Unhooked INT 12h: BIOS conventional memory size (640 KB).
            ctx.cpu.regs.cs = 0x1000;
            let next = real_int(&mut ctx, 0x12, 0x0020);
            assert_eq!(next, segofs(0x1000, 0x0020));
            assert_eq!(ctx.cpu.regs.get_ax(), 640);

            // Hooked INT 66h -> 3000:0080.
            ivt(&mut ctx.memory)[0x66] = SegOfs::new(0x3000, 0x0080);
            runtime::dos::set_if(true);
            let next = real_int(&mut ctx, 0x66, 0x0022);
            assert_eq!(next, segofs(0x3000, 0x0080));
            assert_eq!(ctx.cpu.regs.cs, 0x3000);
            assert!(!runtime::dos::interrupts_enabled());
            assert_eq!(ctx.pop16(), 0x0022);
            assert_eq!(ctx.pop16(), 0x1000);
            let _ = ctx.pop16();
        });
    }

    #[test]
    fn run_real_smc_miss_stops_on_int20_and_tsr_exit() {
        flat::svc_tests::run(|| {
            // 1. TSR (`int 21h` AH=31h) followed by non-code bytes stops immediately instead of
            //    interpreting past the interrupt.
            let mut ctx = test_real_ctx(CodeMap::EMPTY);
            let psp_base = segofs(DOSBOX_SEG, 0);
            ctx.memory
                .write::<[u8; 4]>(psp_base, [0xcd, 0x21, 0xff, 0x9f]);
            ctx.cpu.regs.set_ax(0x3107);
            ctx.cpu.regs.set_dx(0x0100);
            state()
                .exited
                .store(false, std::sync::atomic::Ordering::Relaxed);
            let next = run_real_smc_miss(&mut ctx, DOSBOX_SEG, 0x0000);
            assert_eq!(next, runtime::RETURN_FROM_X86_ADDR16.abs());
            assert!(state().exited.load(std::sync::atomic::Ordering::Relaxed));

            // 2. PSP:0000 `int 20h` terminates cleanly with exit code 0.
            let mut ctx2 = test_real_ctx(CodeMap::EMPTY);
            ctx2.memory
                .write::<[u8; 4]>(psp_base, [0xcd, 0x20, 0xff, 0x9f]);
            let code = flat::svc_tests::exit_code_of(|| {
                let _ = run_real_smc_miss(&mut ctx2, DOSBOX_SEG, 0x0000);
            });
            assert_eq!(code, 0);
        });
    }

    #[test]
    fn com_exit_calls_flat_exit_zero() {
        flat::svc_tests::run(|| {
            let mut ctx = test_real_ctx(CodeMap::EMPTY);
            let code = flat::svc_tests::exit_code_of(|| {
                let _ = com_exit(&mut ctx);
            });
            assert_eq!(code, 0);
        });
    }
}
