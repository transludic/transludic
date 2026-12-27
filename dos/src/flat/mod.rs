//! Flat 32-bit DOS programs: an LE image (translated by tc as a flat DOS module) running under an
//! emulated DOS extender, in the style of winapi for Windows programs. The extender, DOS, the
//! BIOS and the PC's hardware are emulated here, at the level the program sees them:
//!
//! - DOS/4GW's int 21h (file, memory, vector and console services with 32-bit pointers) and
//!   DPMI (int 31h: memory, descriptors, interrupt vectors, real-mode interrupt simulation);
//! - the BIOS (int 10h video including the VGA DAC, int 16h keyboard, int 1Ah clock, int 33h
//!   mouse driver);
//! - hardware: the 8259 PIC, the 8253 PIT, the keyboard controller, VGA registers, CMOS, and a
//!   Sound Blaster 16 with its 8237 DMA and its OPL3 FM chip (fm.rs; the synthesizer, opl3.rs, is
//!   a port of ymfm's YMF262).
//!
//! Hardware interrupts (the PIT's IRQ0, the keyboard's IRQ1, the Sound Blaster's) call the
//! handlers the program installed, with an iretd frame, at points where the guest's state is
//! all in `ctx`: runtime interrupts (see runtime::interrupt, requested by the host's ticker when
//! the next timer tick is due), and the program's own port I/O and software interrupts.
//!
//! Memory: the guest's first megabyte is real-mode memory (IVT, BIOS data, the PSP and
//! environment, conventional memory for DPMI 0100h, the VGA window at 0xa0000). The program's
//! objects follow at 4 MB (tc's LE_LOAD_BASE), then the extended-memory heap (DPMI 0501h), from
//! 8 MB or the end of the objects if that is higher.

pub(crate) mod bios;
mod dpmi;
mod exc;
pub(crate) mod files;
mod fm;
pub(crate) mod hw;
pub(crate) mod idle;
pub(crate) mod int21;
mod opl3;
mod pace;
mod sb;
mod script;
mod stats;
mod vga;

use std::cell::{RefCell, RefMut};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

use host::SingleThreader;
use runtime::{CPU, CodeMap, Cont, Context, EXEData, Flags, Mappings, Memory, Regs};

/// DOS/4GW's selectors: flat code and data (base 0), the PSP and the environment (all LDT,
/// ring 3, matching the selectors DPMI 0000h hands out and CPL 3).
pub const SEL_CODE: u16 = 0x177;
pub const SEL_DATA: u16 = 0x17f;
pub const SEL_PSP: u16 = 0x27;
pub const SEL_ENV: u16 = 0x2f;
/// The BIOS data area (real-mode segment 0040h, linear 400h) at selector 0040h (GDT, DPL 3), as
/// DOS/4GW and Windows' DPMI host (its KERNEL exports the selector as __0040H) give it: code
/// written for real mode that loads 40h into a segment register keeps reading the BIOS data
/// area. The IHNM demo's retrace wait (4299fdh) loads DS=40h and reads the CRTC port at
/// 40h:63h; with base 0 it read the IVT and spun on a port no device answers. Below the first
/// selector DPMI 0000h hands out, so never allocated.
pub const SEL_BIOS_DATA: u16 = 0x40;
/// The host's locked stack for hardware interrupts (ISR_STACK): base 0 like SEL_DATA, but a
/// selector of its own (LDT, ring 3). DPMI 0.9 ("Hardware Interrupts"): the host switches to a
/// locked stack it provides, so a handler sees an SS that isn't the program's. Watcom's stack
/// check (__CHK) relies on that: it reports "Stack Overflow!" only when SS is the program's own
/// and ESP is below the program's stack (X-COM's timer handler, issue 1503). Below the first
/// selector DPMI 0000h hands out, so never allocated.
pub const SEL_ISR_STACK: u16 = 0x187;

/// Real-mode memory.
const PSP: u32 = 0x1000;
const ENV: u32 = 0x1200;
/// Conventional memory handed out by DPMI 0100h, from 64 KB as above a real DOS's kernel and
/// drivers.
const DOS_ARENA: (u32, u32) = (0x10000, 0x9f000);
/// The stack hardware interrupt handlers start on (below the DOS arena; nested ones continue
/// on it).
const ISR_STACK: (u32, u32) = (0x4000, 0xf000);
/// Free space before each conventional-memory block: a cushion between AudioLib's interrupt
/// stack and mix buffers. (Writes seen below a mix buffer were most likely interrupts pushing
/// at Build's borrowed ESP, before hardware interrupts moved to ISR_STACK.)
const DOS_GUARD: u32 = 0x1000;
/// The extended-memory heap (DPMI 0501h): from here to HEAP_MAX (capped by the guest size).
/// The VBE framebuffer follows (vga::LFB_BASE).
pub(crate) const HEAP_START: u32 = 0x80_0000;
const HEAP_MAX: u32 = vga::LFB_BASE;

/// Where translated code jumps to call a default ("BIOS") interrupt handler: a vector the
/// program never set, but chained to (Watcom's _chain_intr) or saved and restored. Inside the
/// guest (unused BIOS ROM space, F000:F000h, well below the real-mode stubs at F000:FE00h and
/// their scratch stack just under them), because programs read the code a vector points at:
/// I Have No Mouth's mouse check reads the first byte of vector 33h's handler and takes an
/// IRET (CFh) for "no driver" (issue 1575; at 0xFFFFFE00 that read trapped on the web, past
/// the guest). setup_bios puts DEFAULT_CODE there.
pub const DEFAULT_HANDLER: u32 = 0x000f_f000;
/// The default handler of IRQ0, which counts the BIOS ticks.
pub const DEFAULT_TIMER: u32 = 0x000f_f010;
/// The host's default processor exception handler (DPMI 0202h for an exception no 0203h set):
/// a program's handler that doesn't handle the exception chains here (exc.rs; issue 1535). Under
/// 1 MB beside the others, for the same reason: a program may read the code 0202h points at.
pub const DEFAULT_EXCEPTION: u32 = 0x000f_f020;
/// The blocks this layer adds to a program's.
const HANDLERS: CodeMap<runtime::ContFn> = CodeMap(&[
    runtime::code_table!(
        runtime::ContFn,
        [
            (DEFAULT_HANDLER, default_handler as runtime::ContFn),
            (DEFAULT_TIMER, default_timer),
            (DEFAULT_EXCEPTION, default_exception),
        ]
    ),
    runtime::RETURN_FROM_X86_ROW,
]);
/// The bytes at DEFAULT_HANDLER, DEFAULT_TIMER and DEFAULT_EXCEPTION. Never executed (the
/// addresses are dispatch keys for default_handler, default_timer and default_exception); a
/// program that looks sees a handler that isn't a bare IRET, as a DPMI host's default handlers,
/// which reflect the interrupt to real mode (DPMI 0.9 spec, "Interrupts"), aren't. UD2 (0F 0B;
/// Intel SDM vol. 2) in case anything ever does run them as code.
pub const DEFAULT_CODE: [u8; 2] = [0x0f, 0x0b];

static STATE: LazyLock<SingleThreader<RefCell<State>>> =
    LazyLock::new(|| SingleThreader::new(RefCell::new(State::new())));

pub fn state() -> RefMut<'static, State> {
    STATE.get().borrow_mut()
}

pub struct State {
    /// Protected-mode interrupt vectors (selector, offset).
    pub pm_vectors: Vec<(u16, u32)>,
    /// Processor exception handlers (selector, offset) set with DPMI 0203h, exceptions
    /// 00h-1Fh; None: the host's default (exc.rs).
    pub exc_handlers: [Option<(u16, u32)>; 32],
    /// Set by default_exception: the program's exception handler chained to the host's default.
    pub exc_unhandled: bool,
    pub dos_mem: dpmi::Arena,
    pub heap: dpmi::Arena,
    /// Where the program's objects end (page-aligned): its flat block (int 21h 4Ah on its
    /// data selector) is always at least this large.
    pub prog_top: u32,
    pub selectors: dpmi::Selectors,
    pub files: files::Files,
    pub hw: hw::Hardware,
    pub vga: vga::Vga,
    pub sb: sb::SoundBlaster,
    pub mouse: bios::Mouse,
    /// int 16h's buffer of (scancode, ascii) from key presses.
    pub bios_keys: std::collections::VecDeque<(u8, u8)>,
    /// The disk transfer area (find first/next), linear.
    pub dta: u32,
    /// Running a hardware interrupt handler: no other is delivered meanwhile.
    pub in_irq: bool,
    pub exit_code: Option<u8>,
    /// DPMI 0303h's real-mode callbacks: (procedure selector, offset, call structure
    /// selector, offset).
    pub callbacks: [Option<(u16, u32, u16, u32)>; dpmi::CALLBACKS],
    /// DPMI 0800h's mappings of physical addresses with no device: (physical, size, linear).
    pub phys_maps: Vec<(u32, u32, u32)>,
    /// int 1Ah 01h: the tick count set, as an offset from the clock's (ticks).
    pub tick_adjust: i64,
    /// int 21h 3701h: the switch character.
    pub switchar: u8,
    /// int 21h 01h/06h/07h/08h: an extended key's scan code, which the next call returns
    /// after this one returned 00h (RBIL INT 21/AH=07h; issue 887).
    pub pending_scan: Option<u8>,
    /// DPMI 0100h's conventional memory blocks: base -> their selector (freed with the block
    /// by 0101h, or by int 21h 49h through DPMI 0300h).
    pub dos_block_sels: std::collections::HashMap<u32, u16>,
    /// int 1Ah 00h: the tick count it last returned (midnight is where it wraps).
    pub last_1a_ticks: Option<u32>,
}

impl State {
    fn new() -> Self {
        let heap_end = heap_end();
        State {
            exc_handlers: [None; 32],
            exc_unhandled: false,
            pm_vectors: (0..256)
                .map(|n| {
                    (
                        SEL_CODE,
                        if n == 8 {
                            DEFAULT_TIMER
                        } else {
                            DEFAULT_HANDLER
                        },
                    )
                })
                .collect(),
            dos_mem: dpmi::Arena::new(DOS_ARENA.0, DOS_ARENA.1, 16, DOS_GUARD),
            heap: dpmi::Arena::new(HEAP_START, heap_end, 0x1000, 0),
            prog_top: 0,
            selectors: dpmi::Selectors::new(),
            files: files::Files::new(),
            hw: hw::Hardware::default(),
            vga: vga::Vga::new(),
            sb: sb::SoundBlaster::new(),
            mouse: bios::Mouse::default(),
            bios_keys: Default::default(),
            dta: PSP + 0x80,
            in_irq: false,
            exit_code: None,
            callbacks: [None; dpmi::CALLBACKS],
            phys_maps: Vec::new(),
            tick_adjust: 0,
            switchar: b'/',
            pending_scan: None,
            dos_block_sels: Default::default(),
            last_1a_ticks: None,
        }
    }
}

/// The heap's end the guest allows (HEAP_MAX, under the guest's top MB).
fn heap_end() -> u32 {
    HEAP_MAX.min(runtime::guest_size() as u32 - 0x10_0000)
}

/// The memory of the machine a DOS program runs on, in MB, unless THESEUS_DOS_RAM_MB says
/// otherwise: an era-typical 16 MB (the Earthworm Jim demo's README: "8MB RAM (16 Mb RAM is
/// preferred)"). A real DPMI host's pool is what the machine's memory leaves; a program that
/// sizes itself from 0500h's free memory can break with more than its era had (issue 1860).
pub(crate) const DEFAULT_RAM_MB: u32 = 16;

/// The machine's memory in MB: `var` (THESEUS_DOS_RAM_MB) when it parses, else DEFAULT_RAM_MB.
/// A value other than the default is logged once.
pub(crate) fn ram_mb(var: Option<&str>) -> u32 {
    let parsed = var.and_then(|v| v.trim().parse::<u32>().ok());
    if let Some(mb) = parsed.filter(|&m| m != DEFAULT_RAM_MB) {
        info_once(format!(
            "dos: THESEUS_DOS_RAM_MB={mb}: the machine has {mb} MB"
        ));
    }
    parsed.unwrap_or(DEFAULT_RAM_MB)
}

/// The machine's memory (THESEUS_DOS_RAM_MB, or the default).
pub(crate) fn machine_ram_mb() -> u32 {
    ram_mb(host::env_var("THESEUS_DOS_RAM_MB").as_deref())
}

/// The end of the extended-memory heap (DPMI 0501h, what 0500h reports free) starting at
/// `start` for a program whose image ends at `image_top` on an `mb` MB machine: its extended
/// memory, (mb - 1) MB (what CMOS reports: hw.rs), less what the image above the first MB
/// takes, as DOS/4GW loads the image into extended memory and pools the rest; never past
/// `guest_end` nor before `start`. Why a cap at all: the Earthworm Jim demo keeps 512 KB of
/// 0500h's largest block for later and asks for the rest as 64 KB blocks that cost 68 KB each
/// (0x11000), so with more than about 8.5 MB free (a 64 MB guest's 48 MB pool) the reserve is
/// gone and a later 32 KB allocation fails ("ABNORMAL TERMINATION", issue 1860).
pub(crate) fn pool_end(start: u32, image_top: u32, mb: u32, guest_end: u32) -> u32 {
    let extended = mb.saturating_sub(1).saturating_mul(0x10_0000);
    let pool = extended.saturating_sub(image_top.saturating_sub(0x10_0000));
    start.saturating_add(pool).min(guest_end).max(start)
}

/// The extended-memory heap's range for a program whose objects end at `image_top`: from
/// HEAP_START, or the first page after the image if that is higher (empty if it reaches `end`).
fn heap_range(image_top: u32, end: u32) -> (u32, u32) {
    let start = HEAP_START.max(
        image_top
            .checked_next_multiple_of(0x1000)
            .unwrap_or(u32::MAX),
    );
    (start.min(end), end)
}

/// Log a function the emulation doesn't have, once per name.
pub(crate) fn todo_once(what: String) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&what) {
        log::warn!("dos: TODO {what}");
        seen.push(what);
    }
}

/// The lines `info_once` logged.
static INFO_SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Log a deliberate answer (a documented divergence, or a function that isn't there) once per
/// message: never a silent stub.
pub(crate) fn info_once(what: String) {
    let mut seen = INFO_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&what) {
        log::info!("dos: {what}");
        seen.push(what);
    }
}

/// How many lines `info_once` logged that contain `part` (each is logged at most once).
#[cfg(test)]
pub(crate) fn info_logged(part: &str) -> usize {
    let seen = INFO_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.iter().filter(|s| s.contains(part)).count()
}

/// The linear address of a pointer in segment register `sreg` (es cs ss ds fs gs) with offset
/// `ofs`: in a real-mode program the segment times 16 plus the offset's low 16 bits, else the
/// selector's base plus the offset.
pub(crate) fn lin(ctx: &Context, sreg: u8, ofs: u32) -> u32 {
    if ctx.cpu.real_mode {
        ((ctx.get_sreg(sreg) as u32) << 4) + (ofs & 0xffff)
    } else {
        ctx.seg_base(sreg).wrapping_add(ofs)
    }
}

fn set_cf(ctx: &mut Context, on: bool) {
    ctx.cpu.flags.set(Flags::CF, on);
}

/// The real-mode address vector `n` starts at (an iret of its own; setup_real_mode).
pub const fn bios_vector(n: u8) -> (u16, u16) {
    (0xf000, 0xfe00 + n as u16)
}

/// THESEUS_CMDLINE: the program's command line arguments (after its name) for the PSP.
fn setup_real_mode(memory: &mut Memory, args: &str, exe_path: &str) {
    setup_bios(memory);
    setup_psp(memory, args, exe_path);
}

/// The bases of the fixed selectors that aren't flat: the PSP, the environment and the BIOS
/// data area.
pub(crate) fn set_fixed_bases() {
    runtime::dos::set_seg_base(SEL_PSP, PSP);
    runtime::dos::set_seg_base(SEL_ENV, ENV);
    runtime::dos::set_seg_base(SEL_BIOS_DATA, 0x400);
}

/// The BIOS's part of real-mode memory, the same for both layers: the IVT and the BIOS data
/// area.
pub(crate) fn setup_bios(memory: &mut Memory) {
    // THESEUS_DOS_COUNTER_CURSOR=1: the program draws its cursor from the motion counters
    // (Sam & Max, Fate of Atlantis), so a finger landing stages them (hw.rs counter_cursor).
    // Read here, the set-up both loaders share (run_titled, and crate::load_path for a
    // real-mode program: deusex-web issue 1691).
    state().hw.counter_cursor =
        host::env_var("THESEUS_DOS_COUNTER_CURSOR").is_some_and(|v| v == "1");
    // THESEUS_X87_PC=1: x87 precision control (PC = 24) honoured; unset, it is ignored and
    // reported once (runtime fpu_pc.rs). Here for the same reason, so that a real-mode program
    // takes it too (deusex-web issue 2792). Only ever turned on: the process starts with it off.
    if host::env_var("THESEUS_X87_PC").as_deref() == Some("1") {
        runtime::set_x87_pc(true);
    }
    // The IVT points each real-mode vector at an iret of its own in the BIOS area (F000:FE00h
    // + n). In a flat program no real-mode code runs, but DPMI 0301h/0302h calls to these
    // addresses run the vector's service (dpmi.rs real_mode_call); in a real-mode program
    // they are the BIOS's handlers, which a program that hooks a vector chains to
    // (crate::bios_stub).
    for n in 0..256u32 {
        let (seg, ofs) = bios_vector(n as u8);
        memory.write::<u16>(n * 4, ofs);
        memory.write::<u16>(n * 4 + 2, seg);
        memory.write::<u8>(seg as u32 * 16 + ofs as u32, 0xcf); // iret
    }
    memory.write::<u8>(0xfff53, 0xcf); // iret
    // The flat layer's default protected-mode handlers (DEFAULT_HANDLER).
    for at in [DEFAULT_HANDLER, DEFAULT_TIMER, DEFAULT_EXCEPTION] {
        for (i, &b) in DEFAULT_CODE.iter().enumerate() {
            memory.write::<u8>(at.wrapping_add(i as u32), b);
        }
    }
    // BIOS data area.
    // Equipment (RBIL MEM 0040h:0010h): bit 0 a floppy, bit 1 a math coprocessor (DPMI 0E00h
    // reports a 387 too; issue 1730), bits 5-4 10b an 80x25 color display.
    memory.write::<u16>(0x410, 0x0023);
    memory.write::<u16>(0x413, 640); // KB of conventional memory
    memory.write::<u8>(0x449, 3); // video mode
    memory.write::<u16>(0x44a, 80); // columns
    memory.write::<u16>(0x463, 0x3d4); // CRTC port
    memory.write::<u8>(0x484, 24); // rows - 1
    // No serial or parallel ports: the base addresses of COM1-4 (0400h-0407h) and LPT1-3
    // (0408h-040Dh) are 0 (absent).
    memory.write::<u16>(0x400, 0); // COM1
    memory.write::<u16>(0x402, 0); // COM2
    memory.write::<u16>(0x404, 0); // COM3
    memory.write::<u16>(0x406, 0); // COM4
    memory.write::<u16>(0x408, 0); // LPT1
    memory.write::<u16>(0x40a, 0); // LPT2
    memory.write::<u16>(0x40c, 0); // LPT3
    // The keyboard flags (0417h, 0418h): no shift, lock or held keys.
    memory.write::<u8>(0x417, 0);
    memory.write::<u8>(0x418, 0);
    // The keyboard buffer: empty (head = tail), at 001Eh-003Eh (0480h/0482h its bounds).
    memory.write::<u16>(0x41a, 0x1e);
    memory.write::<u16>(0x41c, 0x1e);
    memory.write::<u16>(0x480, 0x1e);
    memory.write::<u16>(0x482, 0x3e);
    // Text mode 03h's page: 4000 bytes, page 0 at offset 0; 16-line characters; EGA/VGA
    // info (0487h: 60h, 256 KB, the VGA active).
    memory.write::<u16>(0x44c, 4000);
    memory.write::<u16>(0x44e, 0);
    memory.write::<u8>(0x462, 0);
    memory.write::<u16>(0x485, 16);
    memory.write::<u8>(0x487, 0x60);
}

fn setup_psp(memory: &mut Memory, args: &str, exe_path: &str) {
    // The PSP: int 20h, top of memory, environment selector, command tail.
    memory.write::<u16>(PSP, 0x20cd);
    memory.write::<u16>(PSP + 2, 0x9fff);
    memory.write::<u16>(PSP + 0x2c, SEL_ENV);
    let tail = format!(" {}", args.trim());
    let tail = if args.trim().is_empty() { "" } else { &tail };
    let tail = &tail.as_bytes()[..tail.len().min(126)];
    memory.write::<u8>(PSP + 0x80, tail.len() as u8);
    memory.bytes[(PSP + 0x81) as usize..][..tail.len()].copy_from_slice(tail);
    memory.write::<u8>(PSP + 0x81 + tail.len() as u32, b'\r');
    // The environment, then the program's path (DOS 3+).
    let mut env: Vec<u8> = Vec::new();
    for var in [
        "COMSPEC=C:\\COMMAND.COM",
        "PATH=C:\\",
        "BLASTER=A220 I5 D1 H5 P330 T6",
        "DOS4G=QUIET",
    ] {
        env.extend_from_slice(var.as_bytes());
        env.push(0);
    }
    env.push(0);
    env.extend_from_slice(&1u16.to_le_bytes());
    env.extend_from_slice(exe_path.as_bytes());
    env.push(0);
    memory.bytes[ENV as usize..][..env.len()].copy_from_slice(&env);
}

/// The default handlers' code (see DEFAULT_HANDLER): an iretd. Reached with eip, cs and eflags
/// of an interrupt frame on the stack, either from the trampoline (a far return or jump that
/// left translated code) or from dispatch, whose run_builtin has already taken eip and put its
/// own marker in its place (and continues at eip itself).
fn default_handler(ctx: &mut Context) -> Cont {
    let eip = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(12); // eip, cs, eflags
    ctx.indirect32(eip)
}

/// The default exception handler's code (see DEFAULT_EXCEPTION): reached by a jump with the
/// DPMI 0.9 4.5 frame on the stack (return EIP, return CS, error code, ...), either from the
/// trampoline or from dispatch, whose run_builtin has already taken the return EIP and put its
/// own marker in its place (as default_handler). Marks the exception unhandled and returns to
/// the host (exc.rs deliver), the stack at the frame's error code.
pub(crate) fn default_exception(ctx: &mut Context) -> Cont {
    state().exc_unhandled = true;
    let eip = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(8); // return eip, return cs
    ctx.indirect32(eip)
}

fn default_timer(ctx: &mut Context) -> Cont {
    bios_tick(&mut ctx.memory);
    user_tick(ctx, true);
    default_handler(ctx)
}

/// The BIOS timer interrupt's count (RBIL INT 08): the tick count at 0040:006Ch goes up by
/// one; at 1800B0h (24 hours) it starts again at 0 and the midnight flag at 0040:0070h is set.
pub fn bios_tick(memory: &mut Memory) {
    let t = memory.read::<u32>(0x46c).wrapping_add(1);
    if t >= 0x18_00b0 {
        memory.write::<u32>(0x46c, 0);
        memory.write::<u8>(0x470, 1);
    } else {
        memory.write::<u32>(0x46c, t);
    }
}

/// The BIOS timer interrupt's call of the user timer tick, int 1Ch (RBIL INT 08, INT 1C),
/// after the count (issue 885): a flat program's protected-mode handler, if it installed one
/// (DOS/4GW passes int 1Ch up to protected mode); else a real-mode handler in the IVT: the
/// program's code, run in the interpreter (issue 1721), or one of its DPMI 0303h callbacks
/// (whose procedure is protected-mode code); else the BIOS's iret.
///
/// `chained`: reached inside an interrupt handler (the program's int 08h handler chaining to
/// the default timer, or DPMI 0300h's int 08h), whose stack may be its own: the 1Ch handler
/// runs on the current stack, the registers saved around it. Otherwise (the IRQ itself) it
/// runs as a hardware interrupt, on the host's interrupt stack.
pub(super) fn user_tick(ctx: &mut Context, chained: bool) {
    static UNRUN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let user = (ctx.memory.read::<u16>(0x72), ctx.memory.read::<u16>(0x70)); // IVT[1Ch]
    let real = user != bios_vector(0x1c);
    let handler = state().pm_vectors.get(0x1c).map(|v| v.1);
    if let Some(h) = handler.filter(|&h| h != DEFAULT_HANDLER && h != DEFAULT_TIMER) {
        tick_call(ctx, chained, |ctx, hw| call_handler(ctx, h, hw));
        // DOS/4GW passes 1Ch to the protected-mode handler; a real-mode one is reached only if
        // that chains down to it, which a flat program can't do here.
        if real && !UNRUN.swap(true, Ordering::Relaxed) {
            todo_once(format!(
                "int 1Ch: a protected-mode handler ran; the real-mode one at {:04x}:{:04x} isn't run",
                user.0, user.1
            ));
        }
        return;
    }
    if !real || dpmi::reflect_irq(ctx, 0x1c) {
        return;
    }
    if !tick_call(ctx, chained, |ctx, hw| dpmi::run_callback(ctx, user, hw))
        && !UNRUN.swap(true, Ordering::Relaxed)
    {
        todo_once(format!(
            "int 1Ch: the real-mode handler {:04x}:{:04x} didn't run",
            user.0, user.1
        ));
    }
}

/// Run `f` (a handler call, told whether it is a hardware interrupt's) for user_tick.
fn tick_call<R>(ctx: &mut Context, chained: bool, f: impl FnOnce(&mut Context, bool) -> R) -> R {
    if !chained {
        return f(ctx, true);
    }
    let saved = (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.fpu);
    let saved_if = runtime::dos::interrupts_enabled();
    runtime::dos::set_if(false);
    let r = f(ctx, false);
    (ctx.cpu.regs, ctx.cpu.flags, ctx.cpu.fpu) = saved;
    runtime::dos::set_if(saved_if);
    r
}

/// Run a translated flat DOS program. `exe_path` is its DOS path (for the environment block);
/// the command line comes from THESEUS_CMDLINE. The window is titled by THESEUS_TITLE, else
/// the program's name (DUKE3D for C:\DUKE3D\DUKE3D.EXE); see run_titled.
pub fn run(exe: &'static EXEData, exe_path: &str) {
    run_titled(exe, exe_path, "");
}

/// As `run`, with the window titled `title` (unless THESEUS_TITLE overrides it; "" for the
/// program's name).
pub fn run_titled(exe: &'static EXEData, exe_path: &str, title: &str) {
    host::init();
    #[cfg(not(test))]
    crate::install_panic_report();
    state().vga.title = window_title(host::env_var("THESEUS_TITLE"), title, exe_path);
    runtime::set_tsc_source(|| host::host().time_ns());
    // THESEUS_IRCOUNT=<path>: executed guest instructions by how they ran, and the sites of
    // rewritten code the interpreter ran, written there at exit (runtime ircount.rs).
    if let Ok(path) = envvar::var("THESEUS_IRCOUNT") {
        runtime::ircount::init(&path);
    }
    #[cfg(not(target_family = "wasm"))]
    if let Some(secs) = envvar::var("THESEUS_EXIT_AFTER")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
    {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs_f64(secs));
            log::info!("THESEUS_EXIT_AFTER: exiting");
            std::process::exit(0);
        });
    }
    // THESEUS_DOS_STATUS: also a watchdog for hangs where no interrupt is delivered.
    #[cfg(not(target_family = "wasm"))]
    if envvar::var("THESEUS_DOS_STATUS").is_ok() {
        std::thread::spawn(|| {
            let mut last = 0;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                let n = IRQS.load(Ordering::Relaxed);
                if n == last {
                    log::warn!(
                        "dos watchdog: no interrupt delivered in 5 s; in handler {:x}, delivering {}, IF {}",
                        HANDLER_NOW.load(Ordering::Relaxed),
                        DELIVERING.load(Ordering::Relaxed),
                        runtime::dos::interrupts_enabled()
                    );
                }
                last = n;
            }
        });
    }

    if runtime::GUEST_DYNAMIC {
        runtime::init_guest_size(
            host::env_var("THESEUS_WASM_INITIAL").and_then(|v| v.parse().ok()),
        );
    }
    let mut memory = Memory::leak_new(runtime::guest_size());
    // Real-mode memory starts at address 0 (the IVT).
    memory.null_page = false;
    let args = host::env_var("THESEUS_CMDLINE").unwrap_or_default();
    // THESEUS_CWD: DOS's current directory on C: (the host's current directory) at start.
    if let Some(cwd) = host::env_var("THESEUS_CWD") {
        state().files.cwd = cwd.trim_matches('\\').to_string();
    }
    setup_real_mode(&mut memory, &args, exe_path);

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    mappings.set_limit(runtime::guest_size());
    (exe.init)(&mut regs, &mut memory, &mut mappings);
    // The image as loaded tells code tc missed from code the program writes (interp/origin.rs).
    runtime::interp_api::keep_image(&memory, &mappings);
    // Register loaded LE image sections as plausible interpreter code ranges so enabling
    // dynamic DPMI 0501h code ranges keeps untranslated image code executable too (#3136).
    for m in mappings.vec() {
        runtime::interp_api::add_code_range(m.addr, m.addr.saturating_add(m.size), true);
    }
    // Where the program's objects end: the PSP's 0x5c (DOS/4GW) tells Watcom's startup code.
    let top = mappings
        .vec()
        .iter()
        .map(|m| m.addr + m.size)
        .max()
        .unwrap_or(0);
    memory.write::<u32>(PSP + 0x5c, top);
    // The heap starts above the image (objects and BSS), which may reach past HEAP_START.
    let (heap_start, guest_end) = heap_range(top, heap_end());
    let heap_end = pool_end(heap_start, top, machine_ram_mb(), guest_end);
    {
        let mut st = state();
        st.heap = dpmi::Arena::new(heap_start, heap_end, 0x1000, 0);
        st.prog_top = top.checked_next_multiple_of(0x1000).unwrap_or(heap_end);
    }
    log::info!("dos: image ends at {top:#x}; heap {heap_start:#x}-{heap_end:#x}");

    set_fixed_bases();
    runtime::dos::set_hooks(runtime::dos::Hooks {
        int: interrupt,
        port_in: hw::port_in,
        port_out: hw::port_out,
        descriptor: dpmi::descriptor,
    });
    runtime::set_divide_error_hook(exc::divide_error);

    let blocks = CodeMap::join([exe.blocks, HANDLERS]);
    // Nothing is laid out past the image, the heap and the VBE framebuffer: accesses there log
    // natively what traps on the web (64 KB on, for reads that run a little past a block's end).
    let layout_top = top.max(heap_end).max(vga::LFB_BASE + vga::VRAM);
    crate::guard::install(&memory, layout_top.saturating_add(0x1_0000), blocks);

    let mut ctx = Context::new(CPU::default(), 0, 1, memory, blocks, exe.funcs);
    ctx.cpu.regs = regs;
    // Watcom's startup: es = the PSP, and DOS/4GW's ring-3 flat selectors on entry.
    ctx.cpu.regs.cs = SEL_CODE;
    ctx.cpu.regs.ds = SEL_DATA;
    ctx.cpu.regs.ss = SEL_DATA;
    ctx.cpu.regs.es = SEL_PSP;
    ctx.cpu.regs.fs = 0;
    ctx.cpu.regs.gs = 0;
    ctx.cpu.flags = Flags::from_bits_retain(0x202);

    runtime::interrupt::set_max_depth(max_call_depth());
    runtime::interrupt::set_handler(serve_interrupts);
    hw::start_ticker();

    let entry = match exe.entry_point {
        Cont(f, addr) if addr != 0 => Cont(f, addr),
        c => c,
    };
    crate::guard::set_regs(&ctx.cpu.regs);
    ctx.call32_x86(entry, vec![]);
    finish_entry_return(state().exit_code.unwrap_or(0));
}

/// Clean up when a flat DOS program returns from its entry point instead of calling int 21h 4Ch.
fn finish_entry_return(code: u8) {
    crate::services::flush();
    host::fs::store_open_files();
    log::info!("dos: program returned from its entry point (exit code {code})");
}

/// As winapi::program::max_call_depth.
fn max_call_depth() -> u32 {
    if let Some(n) = host::env_var("THESEUS_MAX_DEPTH").and_then(|v| v.parse().ok()) {
        return n;
    }
    if cfg!(target_family = "wasm") {
        200
    } else {
        u32::MAX
    }
}

/// The window's title: THESEUS_TITLE, else the title the program crate gave, else the
/// program's file name without its extension.
fn window_title(env: Option<String>, given: &str, exe_path: &str) -> String {
    if let Some(t) = env.filter(|t| !t.is_empty()) {
        return t;
    }
    if !given.is_empty() {
        return given.to_string();
    }
    let name = exe_path.rsplit(['\\', '/', ':']).next().unwrap_or(exe_path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if stem.is_empty() {
        "Theseus".into()
    } else {
        stem.to_string()
    }
}

/// End the program (int 21h 4Ch and the like).
pub fn exit(code: u8) -> ! {
    log::info!("dos: exit({code})");
    vga::flush_log();
    crate::services::flush();
    // Unit tests (svc_tests): an exit unwinds to the test, which checks the code.
    #[cfg(test)]
    std::panic::panic_any(svc_tests::Exited(code));
    #[cfg(all(not(target_family = "wasm"), not(test)))]
    std::process::exit(code as i32);
    #[cfg(all(target_family = "wasm", not(test)))]
    end_web_run(code, std::process::exit);
}

/// The web build's end of the run after an exit. The page shows "the game has ended" for an
/// exit, and "stopped unexpectedly" for the trap a bare panic would look like (web/ended.ts):
/// say which first, then stop the way Win32's ExitProcess does (kernel32/process.rs),
/// `std::process::exit`, a silent trap. Not a panic: its "panicked at ..." console line read as
/// a crash to every log scanner (issue 2184: chaos failed Earthworm Jim's own quit as a panic).
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
fn end_web_run(code: u8, stop: fn(i32) -> !) -> ! {
    report_exit(code);
    stop(i32::from(code))
}

/// Tell the page the program ended by itself (the JSON of winapi crash.rs's kind "exit").
pub fn report_exit(code: u8) {
    crate::note_ended();
    // (Before the report: the page ends the program's workers when it gets it.)
    host::fs::store_open_files();
    host::report(
        "fail",
        &format!("{{\"kind\":\"exit\",\"code\":{code},\"msg\":\"exit({code})\"}}"),
    );
}

/// `int n` from translated code.
fn interrupt(ctx: &mut Context, n: u8, next_ip: u32) {
    crate::services::note_int(n, ctx.cpu.regs.get_ax());
    idle::io();
    if stats::on() {
        match n {
            0x1a => stats::count(stats::Stat::Int1a),
            0x16 => stats::count(stats::Stat::Int16),
            0x33 => stats::count(stats::Stat::Int33),
            0x10 => stats::count(stats::Stat::Int10),
            _ => {}
        }
    }
    match n {
        0x21 => int21::int21(ctx),
        0x31 => dpmi::int31(ctx),
        0x10 => bios::int10(ctx),
        0x16 => bios::int16(ctx),
        0x1a => bios::int1a(ctx),
        0x33 => bios::int33(ctx),
        0x2f => bios::int2f(ctx),
        0x15 => bios::int15(ctx),
        // DOS idle (RBIL INT 28): no TSR hooks it unless the program did; the program is idle.
        0x28 if state()
            .pm_vectors
            .get(0x28)
            .is_some_and(|v| v.1 == DEFAULT_HANDLER) =>
        {
            idle::poll(ctx, idle::Poll::Yield)
        }
        // int 6 (RBIL INT 06: the CPU's invalid-opcode exception). An `int 6` instruction is a
        // software interrupt, not the exception: it runs the protected-mode handler the
        // program installed, else is reflected to real mode, whose vector 6 is the BIOS's
        // dummy iret (as setup_real_mode's IVT): nothing happens. Logged.
        0x06 => {
            let (_, handler) = state().pm_vectors[6];
            if handler != DEFAULT_HANDLER && handler != DEFAULT_TIMER {
                call_handler(ctx, handler, false);
            } else {
                info_once(format!(
                    "int 06h at {next_ip:x}: no handler installed: the BIOS's iret"
                ));
            }
        }
        // Equipment list (RBIL INT 11): the BIOS data area's word.
        0x11 => {
            let w = ctx.memory.read::<u16>(0x410);
            ctx.cpu.regs.set_ax(w);
        }
        0x12 => ctx.cpu.regs.set_ax(640),
        0x03 => {}
        // The user interrupts (RBIL INT 60h-67h, "reserved for user interrupt"): TSR drivers'
        // APIs (int 66h: DIGPAK/MIDPAK sound drivers, among others). The handler the program
        // installed runs; with none, no driver is resident: the BIOS's iret, registers
        // unchanged (logged).
        0x60..=0x67 => {
            let (_, handler) = state().pm_vectors[n as usize];
            if handler != DEFAULT_HANDLER && handler != DEFAULT_TIMER {
                call_handler(ctx, handler, false);
            } else {
                info_once(format!(
                    "int {n:02x}h (a user interrupt) ax={:04x}: no driver resident",
                    ctx.cpu.regs.get_ax()
                ));
            }
        }
        _ => {
            // A vector the program installed itself (e.g. its own software interrupt).
            let (_, handler) = state().pm_vectors[n as usize];
            if handler != DEFAULT_HANDLER && handler != DEFAULT_TIMER {
                call_handler(ctx, handler, false);
            } else {
                todo_once(format!("int {n:02x}h (at {next_ip:x})"));
            }
        }
    }
    // Software interrupts are also where hardware interrupts that came due get delivered.
    deliver_pending(ctx);
}

/// Call a protected-mode interrupt handler with an iretd frame, preserving the interrupted
/// state (registers, flags, interrupt flag).
pub fn call_handler(ctx: &mut Context, handler: u32, hw: bool) {
    call_handler_with(ctx, handler, hw, (SEL_DATA, SEL_DATA));
}

/// `call_handler` with the procedure's DS and ES (a real-mode callback's: DPMI 0.9 0303h gives
/// it DS:ESI and ES:EDI as selector:offset).
pub fn call_handler_with(ctx: &mut Context, handler: u32, hw: bool, ds_es: (u16, u16)) {
    // The program's state when interrupted, for the watch line: only with THESEUS_WATCH.
    let interrupted = watch_addr().map(|_| {
        let r = &ctx.cpu.regs;
        format!(
            "{:x} ecx={:x} edx={:x} esi={:x} edi={:x} trail {:x?}",
            ctx.cont_pc,
            r.ecx,
            r.edx,
            r.esi,
            r.edi,
            stack_trail(ctx)
        )
    });
    watch_check(ctx, "before handler", interrupted.as_deref());
    let outer = HANDLER_NOW.swap(handler, Ordering::Relaxed);
    call_handler_inner(ctx, handler, hw, ds_es);
    HANDLER_NOW.store(outer, Ordering::Relaxed);
    watch_check(ctx, "in handler", interrupted.as_deref());
}

fn call_handler_inner(ctx: &mut Context, handler: u32, hw: bool, ds_es: (u16, u16)) {
    let saved_regs = ctx.cpu.regs;
    let saved_flags = ctx.cpu.flags;
    let saved_if = runtime::dos::interrupts_enabled();
    let saved_fpu = ctx.cpu.fpu;
    // Hardware interrupts run on the host's locked stack, as DPMI hosts provide: the program's
    // ESP may not point at a stack at all (Build's slopevlin walks ESP through a table).
    if hw && !(ISR_STACK.0..ISR_STACK.1).contains(&ctx.cpu.regs.esp) {
        ctx.cpu.regs.esp = ISR_STACK.1;
        ctx.cpu.regs.ss = SEL_ISR_STACK;
    }
    let esp = ctx.cpu.regs.esp;
    ctx.push32(saved_flags.bits() & !0x200 | runtime::dos::if_bit());
    ctx.push32(SEL_CODE as u32);
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    if hw {
        runtime::dos::set_if(false);
    }
    (ctx.cpu.regs.ds, ctx.cpu.regs.es) = ds_es;
    ctx.cpu.fpu.to_plain();
    if hw {
        ctx.cpu_loop_on_stack(Cont(Context::enter_func, handler), esp, ISR_STACK.1);
    } else {
        ctx.cpu_loop(Cont(Context::enter_func, handler), esp);
    }
    // Software interrupts return their results in the general registers and flags, but the
    // caller's segment registers are its own: `int` doesn't change them (the flat ds/es above
    // are only the handler's), so they come back as they were. Hardware ones change nothing.
    if hw {
        ctx.cpu.regs = saved_regs;
        ctx.cpu.flags = saved_flags;
        ctx.cpu.fpu = saved_fpu;
    } else {
        ctx.cpu.regs.ds = saved_regs.ds;
        ctx.cpu.regs.es = saved_regs.es;
    }
    runtime::dos::set_if(saved_if);
}

/// Call a protected-mode far procedure (it returns with retf) with the registers as they are,
/// on the program's stack, ds/es the flat data selector (a driver's callback: the mouse
/// event handler). The caller saves and restores what it must.
pub fn call_far(ctx: &mut Context, proc_: u32) {
    let saved_ds_es = (ctx.cpu.regs.ds, ctx.cpu.regs.es);
    let esp = ctx.cpu.regs.esp;
    ctx.push32(SEL_CODE as u32);
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    ctx.cpu.regs.ds = SEL_DATA;
    ctx.cpu.regs.es = SEL_DATA;
    ctx.cpu_loop(Cont(Context::enter_func, proc_), esp);
    (ctx.cpu.regs.ds, ctx.cpu.regs.es) = saved_ds_es;
}

/// Runtime interrupts (runtime::interrupt): the ticker found the next timer tick due.
fn serve_interrupts(ctx: &mut Context) {
    let frames = runtime::dos::take_frames();
    deliver_pending(ctx);
    if frames > 0 {
        pace::frames_done(ctx, frames);
    } else {
        pace::serve_owed(ctx);
    }
}

/// THESEUS_DOS_STATUS=1: every 2 s, a line on the interrupt state (finding hangs).
fn status_log(ctx: &Context) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LAST: AtomicU32 = AtomicU32::new(0);
    if !*ON.get_or_init(|| host::env_var("THESEUS_DOS_STATUS").is_some()) {
        return;
    }
    let now = host::host().time();
    if now.wrapping_sub(LAST.load(Ordering::Relaxed)) < 2000 {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    let trail = stack_trail(ctx);
    let vram: u32 = ctx.memory.bytes[0xa0000..0xb0000]
        .chunks(4096)
        .map(|c| c.iter().map(|&b| b as u32).sum::<u32>())
        .fold(0, |a, b| a.wrapping_mul(31).wrapping_add(b));
    let st = state();
    log::info!(
        "dos status: at {:x}, stack {trail:x?}, vram sum {vram:08x}, crtc start {:02x}{:02x}, seq4 {:02x}",
        ctx.cont_pc,
        st.vga.crtc[0xc],
        st.vga.crtc[0xd],
        st.vga.seq[4]
    );
    drop(st);
    let st = state();
    log::info!(
        "dos status: IF={} (last cleared at {:x}) in_irq={} {} frames={} ticks={} guest_ms={}",
        runtime::dos::interrupts_enabled(),
        runtime::dos::LAST_CLEAR.load(Ordering::Relaxed),
        st.in_irq,
        st.hw.status(),
        st.vga.frames,
        IRQS.load(Ordering::Relaxed),
        st.hw.pit.guest_ms(),
    );
}

/// Hardware interrupts delivered (for the status line).
static IRQS: AtomicU32 = AtomicU32::new(0);
/// The handler running (0: none), for the watchdog.
static HANDLER_NOW: AtomicU32 = AtomicU32::new(0);

static DELIVERING: AtomicU32 = AtomicU32::new(0);

/// Deliver the hardware interrupts that are due, if the program has them enabled, and do the
/// periodic host work (input, presenting frames, audio).
pub fn deliver_pending(ctx: &mut Context) {
    if DELIVERING.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    // Not the program's own time between its polls (idle.rs).
    let started = host::host().time_ns();
    hw::poll_host(ctx);
    status_log(ctx);
    loop {
        if !runtime::dos::interrupts_enabled() {
            break;
        }
        // Interpreted real-mode code (DPMI 0300h-0302h) keeps its own IF in its flags (cli/sti
        // run in the interpreter).
        if dpmi::in_real_code() && ctx.cpu.real_mode && ctx.cpu.flags.bits() & 0x200 == 0 {
            break;
        }
        let next = {
            let mut st = state();
            if st.in_irq {
                break;
            }
            let st = &mut *st;
            let irq = st.hw.next_irq(&mut st.sb, &ctx.memory);
            irq.map(|irq| {
                let vector = if irq < 8 { 8 + irq } else { 0x70 + irq - 8 };
                (irq, vector, st.pm_vectors[vector as usize].1)
            })
        };
        let Some((irq, vector, handler)) = next else {
            break;
        };
        state().in_irq = true;
        IRQS.fetch_add(1, Ordering::Relaxed);
        stats::count(match irq {
            0 => stats::Stat::Irq0,
            1 => stats::Stat::Irq1,
            _ => stats::Stat::IrqSb,
        });
        if irq == 1 {
            log::debug!(
                "dos: irq 1, scancode {:02x}, handler {handler:x}",
                state().hw.port60
            );
        }
        // The one difference between the layers: where the interrupt goes. A real-mode
        // program's handlers are in the IVT (crate::irq16); a flat program's are its
        // protected-mode vectors.
        // A flat program's real-mode code running in the interpreter (DPMI 0300h-0302h, a
        // reflected IRQ) is interrupted the DPMI way: the protected-mode handler if the program
        // installed one, otherwise its real-mode handler (DPMI 0.9, "Interrupts").
        let in_rm_code = dpmi::in_real_code();
        if ctx.cpu.real_mode && !in_rm_code {
            ctx.cpu.fpu.to_plain();
            crate::irq16(ctx, vector);
        } else if handler == DEFAULT_HANDLER {
            dpmi::reflect_irq(ctx, vector);
        } else if handler == DEFAULT_TIMER && dpmi::reflect_irq(ctx, vector) {
            // No protected-mode IRQ0 handler, a real-mode one in the IVT: it ran (DPMI 0.9
            // "Interrupts"; issue 1720), chaining to the BIOS's for the tick count if it does.
        } else {
            // Protected mode for the handler: segment registers that are selectors (the real-
            // mode code's paragraphs come back after it).
            let rm = (ctx.cpu.regs, ctx.cpu.real_mode);
            // Whatever service delivered this, the handler's registers aren't real-mode code's.
            let regs_at = dpmi::pm_regs_begin();
            if in_rm_code {
                let r = &mut ctx.cpu.regs;
                (r.cs, r.ds, r.es, r.fs, r.gs) = (SEL_CODE, SEL_DATA, SEL_DATA, SEL_DATA, SEL_DATA);
                // The real-mode stack's offset may fall inside ISR_STACK: start at its top (no
                // handler is running: in_irq).
                (r.ss, r.esp) = (SEL_ISR_STACK, ISR_STACK.1);
                ctx.cpu.real_mode = false;
            }
            match handler {
                DEFAULT_TIMER => {
                    bios_tick(&mut ctx.memory);
                    user_tick(ctx, false);
                }
                h => call_handler(ctx, h, true),
            }
            if in_rm_code {
                (ctx.cpu.regs, ctx.cpu.real_mode) = rm;
            }
            dpmi::pm_regs_end(regs_at);
        }
        let mut st = state();
        st.in_irq = false;
        st.hw.irq_returned(irq);
    }
    DELIVERING.store(0, Ordering::Relaxed);
    hw::update_ticker(&state().hw);
    idle::exclude(host::host().time_ns().saturating_sub(started));
}

/// Hardware interrupts delivered so far (idle.rs halt).
pub(crate) fn irqs_delivered() -> u32 {
    IRQS.load(Ordering::Relaxed)
}

/// Whether deliver_pending is running (an interrupt handler or the host's work).
pub(crate) fn delivering() -> bool {
    DELIVERING.load(Ordering::Relaxed) != 0
}

/// Mark deliver_pending as running (svc_tests: code inside a reflected interrupt).
#[cfg(test)]
pub(crate) fn set_delivering(on: bool) {
    DELIVERING.store(u32::from(on), Ordering::Relaxed);
}

/// THESEUS_WATCH=hex: a guest address whose u32 is checked at every interrupt (debugging).
pub fn watch_addr() -> Option<u32> {
    static W: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *W.get_or_init(|| host::env_var("THESEUS_WATCH").and_then(|v| u32::from_str_radix(&v, 16).ok()))
}

/// `interrupted`: the program's address when the handler was called (after it runs, cont_pc is
/// the handler's).
fn watch_check(ctx: &Context, when: &str, interrupted: Option<&str>) {
    static LAST: AtomicU32 = AtomicU32::new(0);
    if let Some(w) = watch_addr() {
        let v = ctx.memory.read::<u32>(w);
        let old = LAST.swap(v, Ordering::Relaxed);
        if v != old {
            log::warn!(
                "watch: [{w:x}] {old:x} -> {v:x} ({when}, at {:x}{})",
                ctx.cont_pc,
                interrupted.map_or(String::new(), |i| format!(", interrupted at {i}"))
            );
        }
    }
}

/// Return addresses into the program found on the stack: roughly where the program is.
pub fn stack_trail(ctx: &Context) -> Vec<u32> {
    let mut trail = Vec::new();
    let mut at = ctx.cpu.regs.esp;
    while trail.len() < 10 && at < ctx.cpu.regs.esp.wrapping_add(0x400) {
        let v = ctx.memory.read::<u32>(at);
        if (0x40_0000..0x4a_0000).contains(&v) {
            trail.push(v);
        }
        at += 4;
    }
    trail
}

#[cfg(test)]
pub(crate) mod svc_tests;

#[cfg(test)]
mod tests_exit;

#[cfg(test)]
mod tests_perf_fix1_exit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        let exe = "C:\\DUKE3D\\DUKE3D.EXE";
        assert_eq!(window_title(None, "Duke Nukem 3D", exe), "Duke Nukem 3D");
        assert_eq!(window_title(None, "", exe), "DUKE3D");
        assert_eq!(window_title(Some("X".into()), "Duke Nukem 3D", exe), "X");
        assert_eq!(window_title(Some(String::new()), "", "GAME.EXE"), "GAME");
        assert_eq!(window_title(None, "", ""), "Theseus");
    }

    #[test]
    fn heap_above_image() {
        let end = 0x380_0000;
        // A small image (Duke's ends at ~0x6c6000): the heap starts at HEAP_START as before.
        assert_eq!(heap_range(0x6c6000, end), (HEAP_START, end));
        // A large one: the first page after it.
        assert_eq!(heap_range(0x90_0001, end), (0x90_1000, end));
        assert_eq!(heap_range(0x90_0000, end), (0x90_0000, end));
        // Past the end: an empty heap, not start > end.
        assert_eq!(heap_range(0x400_0000, end), (end, end));
        assert_eq!(heap_range(u32::MAX, end), (end, end));
        let (s, e) = heap_range(u32::MAX, end);
        let mut a = dpmi::Arena::new(s, e, 0x1000, 0);
        assert_eq!(a.total(), 0);
        assert_eq!(a.alloc(1), None);
    }

    /// The machine's memory: 16 MB unless THESEUS_DOS_RAM_MB parses (issue 1860).
    #[test]
    fn ram_mb_default_and_override() {
        assert_eq!(ram_mb(None), DEFAULT_RAM_MB);
        assert_eq!(ram_mb(Some("x")), DEFAULT_RAM_MB);
        assert_eq!(ram_mb(Some(" 32 ")), 32);
    }

    /// The pool is the machine's extended memory less the image above 1 MB (issue 1860): a
    /// 16 MB machine and Earthworm Jim's image (to 0x484000) leave 11.5 MB from 8 MB; never
    /// past the guest's limit nor before the start, whatever the sizes.
    #[test]
    fn pool_end_is_extended_memory_less_the_image() {
        let guest = 0x380_0000;
        assert_eq!(
            pool_end(HEAP_START, 0x48_4000, 16, guest),
            0x80_0000 + 0xf0_0000 - 0x38_4000
        );
        assert_eq!(pool_end(HEAP_START, 0x48_4000, 64, guest), guest);
        assert_eq!(pool_end(HEAP_START, 0x48_4000, 0, guest), HEAP_START);
        assert_eq!(pool_end(HEAP_START, 0x2000_0000, 16, guest), HEAP_START);
        assert_eq!(pool_end(HEAP_START, 0, u32::MAX, guest), guest);
        assert_eq!(pool_end(u32::MAX - 0x1000, 0, 16, u32::MAX), u32::MAX);
    }
}
