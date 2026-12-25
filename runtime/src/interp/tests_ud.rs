//! Invalid opcodes in the interpreter (#UD; deusex-web issue 2821): bytes that are no
//! instruction and ud2 go to the handler the platform's hook names
//! (Context::illegal_instruction), with the instruction's own address and nothing changed, as
//! the processor delivers a fault (Intel SDM vol. 3A 6.15, "Interrupt 6—Invalid Opcode
//! Exception (#UD)": "the saved contents of CS and EIP registers point to the instruction that
//! generated the exception", "the program state is unchanged"). Without a hook they stop with
//! the report they always had.
//!
//! The hooks are one per process: the tests' ones (here, for #UD and for divide errors) do
//! what no hook does unless the running test named a handler on its own thread.

use std::cell::{Cell, RefCell};

use super::tests::{context, serial};
use crate::Context;

const CODE: u32 = 0x1_0000;
const DONE: u32 = 0xdead_0000;
/// tests.rs FUNCS: the translation of `mov edx, 9; ret`.
const HANDLER: u32 = 0x2_0100;

thread_local! {
    static UD_TO: Cell<Option<u32>> = const { Cell::new(None) };
    static DE_TO: Cell<Option<u32>> = const { Cell::new(None) };
    static GP_TO: Cell<Option<u32>> = const { Cell::new(None) };
    /// The faults delivered on this thread: the address, and eax and esp at delivery.
    static SEEN: RefCell<Vec<(u32, u32, u32)>> = const { RefCell::new(Vec::new()) };
}

fn seen(ctx: &Context, ip: u32) {
    SEEN.with(|s| {
        s.borrow_mut()
            .push((ip, ctx.cpu.regs.eax, ctx.cpu.regs.esp))
    });
}

fn ud_hook(ctx: &mut Context, ip: u32) -> Option<u32> {
    let to = UD_TO.get()?;
    seen(ctx, ip);
    Some(to)
}

fn de_hook(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    let Some(to) = DE_TO.get() else {
        return crate::default_divide_error(ctx, ip, next, zero);
    };
    seen(ctx, ip);
    Some(to)
}

fn gp_hook(ctx: &mut Context, ip: u32, code: u32) -> Option<u32> {
    let to = GP_TO.get()?;
    assert_eq!(code, 0);
    seen(ctx, ip);
    Some(to)
}

/// A handler for faults raised on this thread until dropped: #UD, #DE, or #GP.
pub(super) struct Handler(u8);

impl Handler {
    pub(super) fn invalid_opcode(to: u32) -> Handler {
        crate::set_illegal_instruction_hook(ud_hook);
        SEEN.with(|s| s.borrow_mut().clear());
        UD_TO.set(Some(to));
        Handler(0)
    }

    // Only tests_step.rs raises one, which the DOS feature sets don't build.
    #[allow(dead_code)]
    pub(super) fn divide_error(to: u32) -> Handler {
        crate::set_divide_error_hook(de_hook);
        SEEN.with(|s| s.borrow_mut().clear());
        DE_TO.set(Some(to));
        Handler(1)
    }

    pub(super) fn general_protection(to: u32) -> Handler {
        crate::set_general_protection_hook(gp_hook);
        SEEN.with(|s| s.borrow_mut().clear());
        GP_TO.set(Some(to));
        Handler(2)
    }

    /// The faults delivered so far: (address, eax, esp).
    pub(super) fn seen(&self) -> Vec<(u32, u32, u32)> {
        SEEN.with(|s| s.borrow().clone())
    }
}

impl Drop for Handler {
    fn drop(&mut self) {
        match self.0 {
            0 => UD_TO.set(None),
            1 => DE_TO.set(None),
            _ => GP_TO.set(None),
        }
    }
}

/// A panic's message, and the failure it reported.
pub(super) fn stopped(f: impl FnOnce()) -> (String, Option<(&'static str, u32)>) {
    crate::take_failure();
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("no panic");
    let msg = p
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    (msg, crate::take_failure())
}

/// Bytes no processor runs: FF /7 (Intel SDM vol. 2D, opcode map, group 5: /7 is not
/// defined); an EVEX-encoded vaddps (here `bound` with a register operand, which is invalid;
/// the decoder is built without EVEX); a 3DNow! pfadd (0F 0F, built without it).
const INVALID: [&[u8]; 3] = [
    &[0xff, 0xff],
    &[0x62, 0xf1, 0x7c, 0x48, 0x58, 0xc1],
    &[0x0f, 0x0f, 0xc1, 0x9e],
];

#[test]
fn invalid_bytes_and_ud2_go_to_the_handler() {
    let _serial = serial();
    for bytes in INVALID.iter().chain([&[0x0f, 0x0b][..]].iter()) {
        // inc eax; <the bytes>
        let code = [&[0x40][..], *bytes].concat();
        let mut ctx = context(&code);
        ctx.cpu.regs.eax = 6;
        ctx.push32(DONE);
        let esp = ctx.cpu.regs.esp;
        let h = Handler::invalid_opcode(HANDLER);
        let r = super::run(&mut ctx, CODE);
        // The instruction before it ran, the fault named the instruction itself with the
        // state it was reached in, and the handler (translated code) ran next.
        assert_eq!(h.seen(), [(CODE + 1, 7, esp)], "{bytes:02x?}");
        assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9), "{bytes:02x?}");
    }
}

/// xgetbv is an invalid opcode while CR4.OSXSAVE is 0 (Intel SDM vol. 2D XGETBV), which cpuid
/// shows as leaf 1's ECX bit 27 (vol. 2A CPUID, table 3-10): both here, so turning that bit on
/// fails until xgetbv answers.
#[test]
fn xgetbv_is_invalid_while_cpuid_shows_no_osxsave() {
    let _serial = serial();
    const OSXSAVE: u32 = 1 << 27;
    for sse in [false, true] {
        let [_, _, ecx, _] = crate::cpuid_leaf(sse, 1);
        assert_eq!(ecx & OSXSAVE, 0, "sse {sse}");
    }
    #[cfg(feature = "x64")]
    {
        let mut ctx = context(&[0xc3]);
        ctx.cpu64.regs.rax = 1;
        ctx.cpuid64();
        assert_eq!(ctx.cpu64.regs.rcx as u32 & OSXSAVE, 0, "64-bit code");
    }
    // inc eax; xgetbv
    let mut ctx = context(&[0x40, 0x0f, 0x01, 0xd0]);
    ctx.cpu.regs.eax = 6;
    ctx.push32(DONE);
    let (regs, flags) = (ctx.cpu.regs.esp, ctx.cpu.flags);
    let h = Handler::invalid_opcode(HANDLER);
    let r = super::run(&mut ctx, CODE);
    assert_eq!(h.seen(), [(CODE + 1, 7, regs)]);
    assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9));
    // And as tc IR's step: out to the handler, nothing changed.
    (ctx.cpu.regs.eax, ctx.cpu.regs.ecx, ctx.cpu.regs.edx) = (5, 0, 7);
    ctx.cpu.flags = flags;
    let went = super::step::step_at(&mut ctx, CODE + 1);
    assert!(matches!(went, crate::tcir::TrapGo::Unwind(HANDLER)));
    let g = &ctx.cpu.regs;
    assert_eq!((g.eax, g.ecx, g.edx), (5, 0, 7));
    assert_eq!(ctx.cpu.flags, flags);
}

/// So are the instructions of the extensions leaf 1's ECX shows as absent (Intel SDM vol. 2A
/// CPUID, table 3-10): a real processor without them refuses them the same way.
#[test]
fn an_extension_cpuid_does_not_report_is_an_invalid_opcode() {
    let _serial = serial();
    // PCLMULQDQ, SSSE3, FMA, SSE4.1, SSE4.2, AES, AVX, F16C.
    const BITS: u32 = 1 << 1 | 1 << 9 | 1 << 12 | 1 << 19 | 1 << 20 | 1 << 25 | 1 << 28 | 1 << 29;
    for sse in [false, true] {
        let ecx = crate::cpuid_leaf(sse, 1)[2];
        assert_eq!(ecx & BITS, 0, "sse {sse}");
        // SSE3 (ECX bit 0) matches whether SSE/SSE2/SSE3 is enabled (E7.3).
        assert_eq!(ecx & 1, u32::from(sse), "sse3 bit for sse {sse}");
    }
    #[cfg(feature = "x64")]
    {
        let mut ctx = context(&[0xc3]);
        ctx.cpu64.regs.rax = 1;
        ctx.cpuid64();
        assert_eq!(ctx.cpu64.regs.rcx as u32 & BITS, 0, "64-bit code");
        assert_eq!(ctx.cpu64.regs.rcx as u32 & 1, 1, "64-bit SSE3");
    }
    // pshufb xmm0, xmm1 (SSSE3); palignr mm0, mm1, 8 (SSSE3); pminsd xmm0, xmm1 (SSE4.1);
    // crc32 eax, ecx (SSE4.2); aesenc xmm0, xmm1; pclmulqdq xmm0, xmm1, 0.
    for bytes in [
        &[0x66, 0x0f, 0x38, 0x00, 0xc1][..],
        &[0x0f, 0x3a, 0x0f, 0xc1, 0x08],
        &[0x66, 0x0f, 0x38, 0x39, 0xc1],
        &[0xf2, 0x0f, 0x38, 0xf1, 0xc1],
        &[0x66, 0x0f, 0x38, 0xdc, 0xc1],
        &[0x66, 0x0f, 0x3a, 0x44, 0xc1, 0x00],
    ] {
        let mut ctx = context(bytes);
        ctx.cpu.regs.eax = 6;
        ctx.push32(DONE);
        let esp = ctx.cpu.regs.esp;
        let h = Handler::invalid_opcode(HANDLER);
        let r = super::run(&mut ctx, CODE);
        assert_eq!(h.seen(), [(CODE, 6, esp)], "{bytes:02x?}");
        assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9), "{bytes:02x?}");
        // And as tc IR's step.
        let went = super::step::step_at(&mut ctx, CODE);
        assert!(matches!(went, crate::tcir::TrapGo::Unwind(HANDLER)));
        drop(h);
        // Without a handler it stops, and says why.
        let mut ctx = context(bytes);
        ctx.push32(DONE);
        let (msg, _) = stopped(|| {
            super::run(&mut ctx, CODE);
        });
        assert!(msg.contains("cpuid doesn't report"), "{msg}");
    }
}

/// A program that reaches such a site is told on once per address, with the instruction, though
/// its handler takes the fault each time; ud2, which it means, is not.
#[test]
fn a_reached_instruction_cpuid_does_not_report_is_logged_once() {
    let _serial = serial();
    use super::isa::ABSENT_NOTED;
    // An address no other test here runs one at. pshufb xmm0, xmm1; then ud2.
    const AT: u32 = 0x340;
    let mut code = vec![0x90; AT as usize];
    code.extend([0x66, 0x0f, 0x38, 0x00, 0xc1, 0x0f, 0x0b]);
    ABSENT_NOTED.with(|n| n.borrow_mut().clear());
    let h = Handler::invalid_opcode(HANDLER);
    for _ in 0..2 {
        for at in [AT, AT + 5] {
            let mut ctx = context(&code);
            ctx.push32(DONE);
            assert_eq!(super::run(&mut ctx, CODE + at), DONE);
        }
    }
    assert_eq!(h.seen().len(), 4);
    let noted = ABSENT_NOTED.with(|n| n.borrow().clone());
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert!(
        noted[0].contains("0x10340: Pshufb (66 0f 38 00 c1)"),
        "{noted:?}"
    );
}

#[test]
fn invalid_bytes_without_a_handler_stop_as_before() {
    let _serial = serial();
    for bytes in INVALID {
        let mut ctx = context(bytes);
        ctx.push32(DONE);
        let (msg, failure) = stopped(|| {
            super::run(&mut ctx, CODE);
        });
        assert!(
            msg.contains("interp: invalid instruction at 0x10000"),
            "{bytes:02x?}: {msg}"
        );
        assert_eq!(failure, Some(("interp-invalid", CODE)), "{bytes:02x?}");
    }
    let mut ctx = context(&[0x0f, 0x0b]);
    ctx.push32(DONE);
    let (msg, failure) = stopped(|| {
        super::run(&mut ctx, CODE);
    });
    assert!(
        msg.contains("Ud2 at 0x10000") && msg.contains("not implemented"),
        "{msg}"
    );
    assert_eq!(failure, Some(("interp-unimplemented", CODE)));
}

/// A build without XMM registers shows a processor without SSE (cpuid: ops/misc.rs), and on
/// one an SSE instruction is an invalid opcode (Intel SDM vol. 2B ADDPS, "Other Exceptions":
/// #UD "If CPUID.01H:EDX.SSE[bit 25] = 0").
#[cfg(not(feature = "x64"))]
#[test]
fn sse_without_xmm_registers_is_an_invalid_opcode() {
    let _serial = serial();
    // addps xmm0, xmm1; stmxcsr [0x30000]; fisttp dword ptr [0x30000] (SSE3)
    for bytes in [
        &[0x0f, 0x58, 0xc1][..],
        &[0x0f, 0xae, 0x1d, 0, 0, 3, 0],
        &[0xdb, 0x0d, 0, 0, 3, 0],
    ] {
        let mut ctx = context(bytes);
        ctx.cpu.regs.eax = 6;
        ctx.push32(DONE);
        let esp = ctx.cpu.regs.esp;
        let h = Handler::invalid_opcode(HANDLER);
        let r = super::run(&mut ctx, CODE);
        assert_eq!(h.seen(), [(CODE, 6, esp)], "{bytes:02x?}");
        assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9), "{bytes:02x?}");
        drop(h);
        let mut ctx = context(bytes);
        ctx.push32(DONE);
        let (msg, failure) = stopped(|| {
            super::run(&mut ctx, CODE);
        });
        assert!(msg.contains("SSE needs the runtime's x64 feature"), "{msg}");
        assert_eq!(failure, Some(("interp-unimplemented", CODE)));
    }
}

/// Unaligned 16-byte SSE/FXSAVE accesses deliver `#GP(0)` to the installed hook with the
/// faulting instruction's IP and unchanged state, including on the second iteration of a
/// cached loop (`step_hinted` checks `pre.align16`).
#[test]
fn unaligned_sse_and_fxsave_deliver_gp0_to_hook() {
    let _serial = serial();
    // Loop: fxsave [eax]; add eax, 4; jmp -8
    // Iteration 1: eax = 0x30000 (aligned -> succeeds, caches FPU hint).
    // Iteration 2: eax = 0x30004 (unaligned -> #GP(0) at CODE).
    let code = &[
        0x0f, 0xae, 0x00, // fxsave [eax]
        0x83, 0xc0, 0x04, // add eax, 4
        0xeb, 0xf8, // jmp CODE
    ];
    let mut ctx = context(code);
    ctx.cpu.regs.eax = 0x30000;
    ctx.push32(DONE);
    let esp = ctx.cpu.regs.esp;
    let h = Handler::general_protection(HANDLER);
    let r = super::run(&mut ctx, CODE);
    assert_eq!(h.seen(), [(CODE, 0x30004, esp)]);
    assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9));

    #[cfg(feature = "x64")]
    {
        // Loop: movaps xmm0, [eax]; add eax, 4; jmp -8
        let code = &[
            0x0f, 0x28, 0x00, // movaps xmm0, [eax]
            0x83, 0xc0, 0x04, // add eax, 4
            0xeb, 0xf8, // jmp CODE
        ];
        let mut ctx = context(code);
        ctx.cpu.regs.eax = 0x30000;
        ctx.push32(DONE);
        let esp = ctx.cpu.regs.esp;
        let h = Handler::general_protection(HANDLER);
        let r = super::run(&mut ctx, CODE);
        assert_eq!(h.seen(), [(CODE, 0x30004, esp)]);
        assert_eq!((r, ctx.cpu.regs.edx), (DONE, 9));
    }
}
