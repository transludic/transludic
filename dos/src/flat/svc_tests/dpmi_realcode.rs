//! DPMI 0300h-0302h into the program's own real-mode code (issue 1522: Miles AIL 3 loads its
//! .DIG/.MDI drivers into DOS memory and calls them through a simulated `int 66h`), and hardware
//! interrupts reflected to a real-mode handler. Reference: DPMI 0.9 spec (0300h simulate
//! real-mode interrupt, 0301h call real-mode procedure with far return frame, CX words copied
//! from the protected-mode stack; "Interrupts": reflection to real mode). The real-mode code is
//! hand-assembled (GNU as, `.code16`) and loaded at 1100:0000h.

use super::*;
use crate::flat::dpmi::{int31, reflect_irq};
use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32};

/// 1100:0000 int 66h driver: cmp ax,0300h; jne done; mov bp,ds; push 1234h; mov ah,30h;
/// int 21h; mov cx,ax; pop ax; mov byte [cs:100h],1; done: iret.
/// 1100:0040 far procedure: mov dx,5; mov si,sp; mov di,[ss:si+4]; retf.
/// 1100:0060: jmp $ (never returns).
/// 1100:0080 IRQ handler: push ax; mov al,20h; out 20h,al; inc byte [cs:101h]; pop ax; iret.
const CODE: &[u8] = &[
    0x3d, 0x00, 0x03, 0x75, 0x12, 0x8c, 0xdd, 0x68, 0x34, 0x12, 0xb4, 0x30, 0xcd, 0x21, 0x89, 0xc1,
    0x58, 0x2e, 0xc6, 0x06, 0x00, 0x01, 0x01, 0xcf, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xba, 0x05, 0x00, 0x89, 0xe6, 0x36, 0x8b, 0x7c, 0x04, 0xcb, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xeb, 0xfe, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x50, 0xb0, 0x20, 0xe6, 0x20, 0x2e, 0xfe, 0x06, 0x01, 0x01, 0x58, 0xcf,
];
const SEG: u16 = 0x1100;
const LIN: u32 = 0x11000;
/// The call structure.
const AT: u32 = 0x2000;

fn setup() -> Context {
    setup_with(&[])
}

fn setup_with(blocks: &'static [(u32, ContFn)]) -> Context {
    let mut c = ctx_with(blocks);
    runtime::dos::set_hooks(runtime::dos::Hooks {
        int: crate::flat::interrupt,
        port_in: crate::flat::hw::port_in,
        port_out: crate::flat::hw::port_out,
        descriptor: crate::flat::dpmi::descriptor,
    });
    crate::flat::setup_bios(&mut c.memory);
    c.memory.bytes[LIN as usize..LIN as usize + CODE.len()].copy_from_slice(CODE);
    c.memory.bytes[AT as usize..AT as usize + 0x32].fill(0);
    c
}

fn rm_call(c: &mut Context, ax: u16, eax: u32, cs_ip: (u16, u16), words: u16) {
    c.memory.write::<u32>(AT + 0x1c, eax);
    c.memory.write::<u16>(AT + 0x24, 0x0777); // ds
    c.memory.write::<u16>(AT + 0x2a, cs_ip.1); // ip
    c.memory.write::<u16>(AT + 0x2c, cs_ip.0); // cs
    c.cpu.regs.set_bl(0x66);
    c.cpu.regs.set_bh(0);
    c.cpu.regs.set_cx(words);
    c.cpu.regs.edi = AT;
    c.cpu.regs.esi = 0xdead_beef;
    c.cpu.regs.set_ax(ax);
    int31(c);
}

/// 0300h int 66h with the IVT pointing at the program's code: that code runs on the
/// structure's registers (a DOS call of its own serviced by the host), its results come back
/// in the structure, the caller's registers stay.
#[test]
fn int31_0300_runs_program_real_mode_handler() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x66 * 4, 0);
        c.memory.write::<u16>(0x66 * 4 + 2, SEG);
        rm_call(&mut c, 0x0300, 0x0300, (0, 0), 0);
        assert!(!cf(&c));
        let r = |o: u32| c.memory.read::<u32>(AT + o);
        assert_eq!(r(0x1c) & 0xffff, 0x1234, "eax");
        assert_eq!(r(0x18) & 0xffff, 0x1406, "ecx: int 21h 30h's DOS 6.20");
        assert_eq!(r(0x08) & 0xffff, 0x0777, "ebp: the structure's ds");
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x100),
            1,
            "the handler ran to the end"
        );
        assert_eq!(
            c.cpu.regs.esi, 0xdead_beef,
            "the caller's registers are kept"
        );
        assert_eq!(c.cpu.regs.edi, AT);
        assert!(!c.cpu.real_mode);
    });
}

/// With the vector still the BIOS's, 0300h int 66h runs no code: nothing is resident.
#[test]
fn int31_0300_bios_vector_runs_nothing() {
    run(|| {
        let mut c = setup();
        rm_call(&mut c, 0x0300, 0x0300, (0, 0), 0);
        assert_eq!(c.memory.read::<u8>(LIN + 0x100), 0);
        assert_eq!(c.memory.read::<u32>(AT + 0x1c), 0x0300);
    });
}

/// 0301h: a far call to the program's procedure, CX words of the caller's stack copied above
/// the return address.
#[test]
fn int31_0301_calls_program_far_procedure() {
    run(|| {
        let mut c = setup();
        c.cpu.regs.esp = 0x8000;
        c.memory.write::<u16>(0x8000, 0xbeef);
        c.memory.write::<u16>(0x8002, 0x0102);
        rm_call(&mut c, 0x0301, 0, (SEG, 0x40), 2);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u32>(AT + 0x14) & 0xffff, 5, "edx");
        assert_eq!(
            c.memory.read::<u32>(AT),
            0xbeef,
            "edi: the first copied word"
        );
        assert_eq!(c.cpu.regs.esp, 0x8000);
    });
}

/// Code that never returns fails the call (CF, 8001h) instead of hanging the game.
#[test]
fn int31_0301_hung_procedure_fails() {
    run(|| {
        let mut c = setup();
        rm_call(&mut c, 0x0301, 0, (SEG, 0x60), 0);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x8001);
    });
}

/// A hardware interrupt with no protected-mode handler goes to the real-mode handler the
/// program put in the IVT; the interrupted registers are kept.
#[test]
fn irq_reflected_to_real_mode_handler() {
    run(|| {
        let mut c = setup();
        assert!(
            !reflect_irq(&mut c, 0x0d),
            "the BIOS's vector: nothing to run"
        );
        c.memory.write::<u16>(0x0d * 4, 0x80);
        c.memory.write::<u16>(0x0d * 4 + 2, SEG);
        c.cpu.regs.eax = 0x1111_2222;
        c.cpu.regs.esp = 0x8000;
        let ds = c.cpu.regs.ds;
        assert!(reflect_irq(&mut c, 0x0d));
        assert_eq!(c.memory.read::<u8>(LIN + 0x101), 1);
        assert_eq!(c.cpu.regs.eax, 0x1111_2222);
        assert_eq!(c.cpu.regs.esp, 0x8000);
        assert_eq!(c.cpu.regs.ds, ds);
    });
}

/// 1100:00A0 far procedure: mov dx,3DAh; in al,dx (the retrace wait lets interrupts in:
/// hw.rs); mov dl,[cs:101h]; retf. DL is what the IRQ handler at 1100:0080 counted by then.
const RETRACE_PROC: &[u8] = &[0xba, 0xda, 0x03, 0xec, 0x2e, 0x8a, 0x16, 0x01, 0x01, 0xcb];

/// A hardware interrupt arriving while the program's real-mode code runs in the interpreter
/// (DPMI 0301h) goes the DPMI way (DPMI 0.9, "Interrupts"): with no protected-mode handler, to
/// the real-mode handler in the IVT, run in the interpreter on the interrupted code's stack, and
/// the interrupted code goes on. It is held while that code's own IF is clear. (It went to the
/// real-mode-program path, crate::irq16, which has no translated code at that address.)
#[test]
fn irq_during_real_mode_code_goes_dpmi_way() {
    run(|| {
        let mut c = setup();
        c.memory.bytes[LIN as usize + 0xa0..LIN as usize + 0xa0 + RETRACE_PROC.len()]
            .copy_from_slice(RETRACE_PROC);
        c.memory.write::<u16>(0x09 * 4, 0x80);
        c.memory.write::<u16>(0x09 * 4 + 2, SEG);
        runtime::dos::set_if(true);
        crate::flat::hw::port_out(&mut c, 0x21, 8, 0xfd); // IRQ1 only
        state().hw.kbd_queue.push_back(0x1e);
        let edx = |c: &Context| c.memory.read::<u32>(AT + 0x14) & 0xff;

        // The real-mode code's IF clear (the structure's flags): the key waits.
        c.memory.write::<u16>(AT + 0x20, 0x0002);
        rm_call(&mut c, 0x0301, 0, (SEG, 0xa0), 0);
        assert!(!cf(&c));
        assert_eq!(edx(&c), 0, "held while the real-mode code's IF is clear");
        assert_eq!(c.memory.read::<u8>(LIN + 0x101), 0);

        // IF set: the handler runs in the middle of the procedure, which then finishes.
        c.memory.write::<u16>(AT + 0x20, 0x0202);
        rm_call(&mut c, 0x0301, 0, (SEG, 0xa0), 0);
        assert!(!cf(&c));
        assert_eq!(
            edx(&c),
            1,
            "the real-mode IRQ handler ran during the procedure"
        );
        assert_eq!(c.memory.read::<u8>(LIN + 0x101), 1);
        assert!(!c.cpu.real_mode);
        assert!(!state().in_irq);
    });
}

/// The program's protected-mode IRQ1 handler: records the mode, segment registers and stack it
/// runs on at 3800h, counts its calls at 3818h, clobbers EDX/EBX, sends the EOI, irets.
fn pm_irq1(ctx: &mut Context) -> Cont {
    let r = ctx.cpu.regs;
    let rec = [
        ctx.cpu.real_mode as u32,
        r.cs as u32,
        r.ds as u32,
        r.ss as u32,
        r.esp,
    ];
    for (k, v) in rec.into_iter().enumerate() {
        ctx.memory.write::<u32>(0x3800 + 4 * k as u32, v);
    }
    let n = ctx.memory.read::<u32>(0x3818);
    ctx.memory.write::<u32>(0x3818, n + 1);
    (ctx.cpu.regs.edx, ctx.cpu.regs.ebx) = (0xffff_ffff, 0xffff_ffff);
    crate::flat::hw::port_out(ctx, 0x20, 8, 0x20);
    ctx.pop32(); // eip
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

const PM_IRQ1: u32 = 0x40_0300;

static PM_IRQ_BLOCKS: [(u32, ContFn); 3] = [
    (PM_IRQ1, pm_irq1),
    (PM_CB, pm_cb),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// The other leg (DPMI 0.9, "Interrupts": a hardware interrupt goes to the protected-mode
/// handler first, whatever mode it arrives in): with a protected-mode handler installed, an IRQ
/// arriving while the program's real-mode code runs in the interpreter runs that handler in
/// protected mode -- flat code and data selectors, on the host's interrupt stack -- not the
/// real-mode handler in the IVT, and the real-mode procedure then goes on with its own segment
/// registers and stack, its registers as they were.
#[test]
fn irq_during_real_mode_code_pm_handler() {
    run(|| {
        let mut c = ctx_with(&PM_IRQ_BLOCKS);
        runtime::dos::set_hooks(runtime::dos::Hooks {
            int: crate::flat::interrupt,
            port_in: crate::flat::hw::port_in,
            port_out: crate::flat::hw::port_out,
            descriptor: crate::flat::dpmi::descriptor,
        });
        crate::flat::setup_bios(&mut c.memory);
        c.memory.bytes[LIN as usize..LIN as usize + CODE.len()].copy_from_slice(CODE);
        c.memory.bytes[AT as usize..AT as usize + 0x32].fill(0);
        c.memory.bytes[LIN as usize + 0xa0..LIN as usize + 0xa0 + RETRACE_PROC.len()]
            .copy_from_slice(RETRACE_PROC);
        // The IVT's real-mode handler too, which must not run.
        c.memory.write::<u16>(0x09 * 4, 0x80);
        c.memory.write::<u16>(0x09 * 4 + 2, SEG);
        state().pm_vectors[9] = (crate::flat::SEL_CODE, PM_IRQ1);
        runtime::dos::set_if(true);
        crate::flat::hw::port_out(&mut c, 0x21, 8, 0xfd); // IRQ1 only
        state().hw.kbd_queue.push_back(0x1e);

        c.memory.write::<u16>(AT + 0x20, 0x0202);
        c.memory.write::<u16>(AT + 0x30, 0x1200); // ss:sp 1200:0F00 (DPMI 0.9 0301h)
        c.memory.write::<u16>(AT + 0x2e, 0x0f00);
        rm_call(&mut c, 0x0301, 0, (SEG, 0xa0), 0);
        assert!(!cf(&c));
        assert_eq!(
            c.memory.read::<u32>(0x3818),
            1,
            "the protected-mode handler ran"
        );
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x101),
            0,
            "the real-mode handler did not"
        );
        let rec: [u32; 5] = std::array::from_fn(|k| c.memory.read::<u32>(0x3800 + 4 * k as u32));
        assert_eq!(rec[0], 0, "protected mode");
        assert_eq!(
            rec[1..4],
            [
                crate::flat::SEL_CODE,
                crate::flat::SEL_DATA,
                crate::flat::SEL_ISR_STACK
            ]
            .map(u32::from),
            "cs, ds: the flat selectors; ss: the host's interrupt stack"
        );
        let (lo, hi) = crate::flat::ISR_STACK;
        assert!(
            (lo..hi).contains(&rec[4]),
            "esp {:#x}: the interrupt stack",
            rec[4]
        );
        // The procedure went on with its own registers: DX = 3DAh's high byte, DL = no
        // real-mode handler run.
        assert_eq!(c.memory.read::<u32>(AT + 0x14) & 0xffff, 0x0300);
        assert_eq!(c.memory.read::<u32>(AT + 0x10) & 0xffff, 0, "ebx as it was");
        assert!(!c.cpu.real_mode);
        assert!(!state().in_irq);
    });
}

/// 1100:00C0 a handler chaining to the vector it found, the BIOS's int 21h stub: mov ah,30h;
/// pushf; call far F000:FE21h; mov cx,ax; retf.
const CHAIN_PROC: &[u8] = &[
    0xb4, 0x30, 0x9c, 0x9a, 0x21, 0xfe, 0x00, 0xf0, 0x89, 0xc1, 0xcb,
];

/// Real-mode code chaining to a vector that is still the BIOS's (the stub at F000:FE00h+n, an
/// iret) gets the service, as the BIOS handler there would give it (RBIL INT 21/AH=30h), and
/// returns to the code after the call: it ran only the iret before (the review of 1522).
#[test]
fn real_mode_chain_to_bios_stub_runs_the_service() {
    run(|| {
        let mut c = setup();
        c.memory.bytes[LIN as usize + 0xc0..LIN as usize + 0xc0 + CHAIN_PROC.len()]
            .copy_from_slice(CHAIN_PROC);
        rm_call(&mut c, 0x0301, 0, (SEG, 0xc0), 0);
        assert!(!cf(&c));
        assert_eq!(
            c.memory.read::<u32>(AT + 0x18) & 0xffff,
            0x1406,
            "ecx: int 21h 30h's DOS 6.20, through the stub"
        );
    });
}

/// The callback's protected-mode procedure (DPMI 0.9 0303h): ES:EDI the call structure, DS:ESI
/// the real-mode stack; it simulates the far return (pops CS:IP into the structure), sets
/// EAX = 4242h there, and irets.
fn pm_cb(ctx: &mut Context) -> Cont {
    let (stack, at) = (ctx.cpu.regs.esi, ctx.cpu.regs.edi);
    let ip = ctx.memory.read::<u16>(stack);
    let cs = ctx.memory.read::<u16>(stack + 2);
    ctx.memory.write::<u16>(at + 0x2a, ip);
    ctx.memory.write::<u16>(at + 0x2c, cs);
    let sp = ctx.memory.read::<u16>(at + 0x2e);
    ctx.memory.write::<u16>(at + 0x2e, sp + 4);
    ctx.memory.write::<u32>(at + 0x1c, 0x4242);
    ctx.pop32();
    ctx.pop32();
    ctx.pop32();
    Cont(Context::return_from_x86, 0)
}

const PM_CB: u32 = 0x40_0400;

/// 1100:00D0: call far F000:FF00h (callback 0's address); retf.
const CB_PROC: &[u8] = &[0x9a, 0x00, 0xff, 0x00, 0xf0, 0xcb];

/// Real-mode code far-calling a 0303h callback's address runs the callback's procedure (DPMI
/// 0.9 0303h) and goes on where it said; an unallocated callback address fails the call (CF)
/// instead of running the zero bytes there.
#[test]
fn real_mode_far_call_to_callback() {
    run(|| {
        let mut c = setup_with(&PM_IRQ_BLOCKS);
        c.memory.bytes[LIN as usize + 0xd0..LIN as usize + 0xd0 + CB_PROC.len()]
            .copy_from_slice(CB_PROC);
        state().callbacks[0] = Some((crate::flat::SEL_CODE, PM_CB, SEL_DATA, 0x2100));
        c.cpu.regs.esp = 0x8000; // the program's protected-mode stack
        rm_call(&mut c, 0x0301, 0, (SEG, 0xd0), 0);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u32>(AT + 0x1c), 0x4242, "the callback ran");
        state().callbacks[0] = None;
        rm_call(&mut c, 0x0301, 0, (SEG, 0xd0), 0);
        assert!(cf(&c), "an unallocated callback: the call fails");
    });
}
