//! Unit tests for control flow, stack, real-mode, atomicity, LOCK, and wraparound audit fixes
//! (E5.1–E5.5, E1.4/E3.3 real-mode #DE, E8.1, E8.2, E8.3, E8.4).

use iced_x86::{Decoder, DecoderOptions, Instruction};

use super::isa::{Flow, step};
use super::real::{RealHost, run_real};
use crate::{CPU, Context, Flags, Memory};

fn decode32(ip: u32, bytes: &[u8]) -> Instruction {
    let i = Decoder::with_ip(32, bytes, ip as u64, DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:02x?}");
    i
}

fn fresh_ctx() -> Context {
    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    Context::new(
        CPU::default(),
        0,
        0,
        mem,
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

struct NoHost;
impl RealHost for NoHost {
    fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
        false
    }
}

// ---- E5.1: 16-bit ENTER/LEAVE in 32-bit mode and real-mode ENTERD.

#[test]
fn e51_leavew_pops_bp16_preserving_upper_ebp() {
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.ebp = 0x0008_8000;
    ctx.cpu.regs.esp = 0x0008_7000;
    ctx.memory.write::<u32>(0x0008_8000, 0xaaaa_bbbb);
    assert!(matches!(
        step(&mut ctx, &decode32(0x1000, &[0x66, 0xc9])),
        Flow::Next
    ));
    assert_eq!(ctx.cpu.regs.ebp, 0x0008_bbbb);
    assert_eq!(ctx.cpu.regs.esp, 0x0008_8002);
}

#[test]
fn e51_enterw_pushes_bp16_and_nesting_preserving_upper_ebp() {
    // Level 0: enterw 4, 0
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.esp = 0x8000;
    ctx.cpu.regs.ebp = 0x0008_9000;
    assert!(matches!(
        step(&mut ctx, &decode32(0x1000, &[0x66, 0xc8, 0x04, 0x00, 0x00])),
        Flow::Next
    ));
    assert_eq!(ctx.memory.read::<u16>(0x7ffe), 0x9000);
    assert_eq!(ctx.cpu.regs.ebp, 0x0008_7ffe);
    assert_eq!(ctx.cpu.regs.esp, 0x7ffa);

    // Level 2: enterw 6, 2
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.esp = 0x8000;
    ctx.cpu.regs.ebp = 0x0008_9000;
    ctx.memory.write::<u16>(0x0008_8ffe, 0x1234);
    assert!(matches!(
        step(&mut ctx, &decode32(0x1000, &[0x66, 0xc8, 0x06, 0x00, 0x02])),
        Flow::Next
    ));
    assert_eq!(ctx.memory.read::<u16>(0x7ffe), 0x9000);
    assert_eq!(ctx.memory.read::<u16>(0x7ffc), 0x1234);
    assert_eq!(ctx.memory.read::<u16>(0x7ffa), 0x7ffe);
    assert_eq!(ctx.cpu.regs.ebp, 0x0008_7ffe);
    assert_eq!(ctx.cpu.regs.esp, 0x7ff4);
}

#[test]
fn e51_real_mode_enterd_reads_u32_and_sets_full_ebp() {
    let mut ctx = fresh_ctx();
    // At 1000:0000: enterd 4, 2 (66 c8 04 00 02); retf (cb)
    let code = [0x66, 0xc8, 0x04, 0x00, 0x02, 0xcb];
    ctx.memory[0x10000..0x10000 + code.len() as u32].copy_from_slice(&code);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x5555_0100;
    ctx.cpu.regs.ebp = 0xaaaa_0200;
    // Display slot at SS:(BP - 4) = 3000:01FC holds 32-bit value 0x1122_3344.
    ctx.memory.write::<u32>(0x30000 + 0x01fc, 0x1122_3344);
    // After enterd 4, 2:
    //   [3000:00fc] = 0xaaaa_0200 (pushed old EBP)
    //   [3000:00f8] = 0x1122_3344 (copied 32-bit display pointer)
    //   [3000:00f4] = 0x0000_00fc (new frame)
    //   EBP = 0x0000_00fc (full 32-bit!)
    //   SP = 0x00f0 (ESP upper half 0x5555 preserved)
    // Stop right after enterd (at 1000:0005).
    run_real(&mut ctx, 0x1000, 0, (0x1000, 5), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.memory.read::<u32>(0x30000 + 0x00fc), 0xaaaa_0200);
    assert_eq!(ctx.memory.read::<u32>(0x30000 + 0x00f8), 0x1122_3344);
    assert_eq!(ctx.memory.read::<u32>(0x30000 + 0x00f4), 0x0000_00fc);
    assert_eq!(ctx.cpu.regs.ebp, 0x0000_00fc);
    assert_eq!(ctx.cpu.regs.esp, 0x5555_00f0);
}

// ---- E5.2: 16-bit near RET in 32-bit mode and real-mode 32-bit RET/RETF.

#[test]
fn e52_retnw_pops_2_bytes_and_adjusts_esp() {
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.esp = 0x8000;
    ctx.memory.write::<u32>(0x8000, 0x5678_1234);
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xc3])) {
        Flow::Ret(t) => assert_eq!(t, 0x1234),
        _ => panic!("expected Ret"),
    }
    assert_eq!(ctx.cpu.regs.esp, 0x8002);

    ctx.cpu.regs.esp = 0x8000;
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xc2, 0x04, 0x00])) {
        Flow::Ret(t) => assert_eq!(t, 0x1234),
        _ => panic!("expected Ret"),
    }
    assert_eq!(ctx.cpu.regs.esp, 0x8006);
}

#[test]
fn e52_real_mode_retnd_and_retfd_pop_4_bytes() {
    // 1. retnd (66 c3) and retnd 2 (66 c2 02 00)
    let mut ctx = fresh_ctx();
    // 1000:0000: 66 c2 02 00 (retnd 2)
    ctx.memory[0x10000..0x10004].copy_from_slice(&[0x66, 0xc2, 0x02, 0x00]);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.memory.write::<u32>(0x30000 + 0x0100, 0x0000_0050);
    run_real(&mut ctx, 0x1000, 0, (0x1000, 0x0050), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.cpu.regs.esp, 0x0106);

    // 2. retfd (66 cb)
    let mut ctx = fresh_ctx();
    ctx.memory[0x10000..0x10002].copy_from_slice(&[0x66, 0xcb]);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.memory.write::<u32>(0x30000 + 0x0100, 0x0000_0030);
    ctx.memory.write::<u32>(0x30000 + 0x0104, 0xdead_2000);
    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0030), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.cpu.regs.cs, 0x2000);
    assert_eq!(ctx.cpu.regs.esp, 0x0108);
}

// ---- E5.3: 16-bit near CALL / JMP in 32-bit mode.

#[test]
fn e53_near16_jmp_and_call() {
    let mut ctx = fresh_ctx();
    // At 0x1000: 66 e9 02 00 -> next = 0x1004, target = 0x1006.
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xe9, 0x02, 0x00])) {
        Flow::Jump(t) => assert_eq!(t, 0x1006),
        _ => panic!("expected Jump"),
    }
    // At 0x1_1000: 66 e9 02 00 -> truncated to 16 bits = 0x1006.
    match step(&mut ctx, &decode32(0x1_1000, &[0x66, 0xe9, 0x02, 0x00])) {
        Flow::Jump(t) => assert_eq!(t, 0x1006),
        _ => panic!("expected Jump"),
    }
    // 66 ff e0: jmp ax
    ctx.cpu.regs.eax = 0xdead_2000;
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xff, 0xe0])) {
        Flow::Jump(t) => assert_eq!(t, 0x2000),
        _ => panic!("expected Jump"),
    }
    // 66 e8 04 00: call rel16
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xe8, 0x04, 0x00])) {
        Flow::Call16(t) => assert_eq!(t, 0x1008),
        _ => panic!("expected Call16"),
    }
    // 66 ff d0: call ax
    ctx.cpu.regs.eax = 0xdead_2000;
    match step(&mut ctx, &decode32(0x1000, &[0x66, 0xff, 0xd0])) {
        Flow::Call16(t) => assert_eq!(t, 0x2000),
        _ => panic!("expected Call16"),
    }

    // End-to-end interp::run: 16-bit near call pushes 2-byte return IP and retnw returns to it.
    let _serial = super::tests::serial();
    let mut ctx = fresh_ctx();
    super::add_code_range(0x4000, 0x5000, true);
    // 0x4000: 66 e8 0c 00 (call 0x4010); c3 (ret)
    ctx.memory[0x4000..0x4005].copy_from_slice(&[0x66, 0xe8, 0x0c, 0x00, 0xc3]);
    // 0x4010: 89 e0 (mov eax, esp); 66 8b 1c 24 (mov bx, [esp]); 66 c3 (retnw)
    ctx.memory[0x4010..0x4018].copy_from_slice(&[0x89, 0xe0, 0x66, 0x8b, 0x1c, 0x24, 0x66, 0xc3]);
    ctx.cpu.regs.esp = 0x8000;
    ctx.push32(0xdead_0000);
    let r = super::run(&mut ctx, 0x4000);
    assert_eq!(r, 0xdead_0000);
    assert_eq!(ctx.cpu.regs.eax, 0x7ffa, "call16 pushed 2 bytes");
    assert_eq!(ctx.cpu.regs.get_bx(), 0x4004, "pushed 16-bit return IP");
    assert_eq!(ctx.cpu.regs.esp, 0x8000);
}

// ---- E5.5: Far CALL/JMP and IRETD.

#[test]
fn e55_iretd_restores_flags_and_real_mode_iretd() {
    // Protected mode IRETD with matching CS: restores EFLAGS and pops 12 bytes.
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.cs = 0x1b;
    ctx.cpu.regs.esp = 0x8000;
    ctx.cpu.flags = Flags::empty();
    ctx.memory.write::<u32>(0x8000, 0x4010);
    ctx.memory.write::<u32>(0x8004, 0x1b);
    ctx.memory.write::<u32>(0x8008, 0x0043); // CF | bit1 | ZF
    match step(&mut ctx, &decode32(0x1000, &[0xcf])) {
        Flow::Ret(t) => assert_eq!(t, 0x4010),
        _ => panic!("expected Ret"),
    }
    assert_eq!(ctx.cpu.regs.esp, 0x800c);
    assert!(ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::ZF));

    // Real mode 66 CF (IRETD): pops 4-byte EIP, 4-byte CS, 4-byte EFLAGS.
    let mut ctx = fresh_ctx();
    ctx.memory[0x10000..0x10002].copy_from_slice(&[0x66, 0xcf]);
    ctx.cpu.regs.ss = 0x3000;
    ctx.cpu.regs.esp = 0x0100;
    ctx.cpu.flags = Flags::empty();
    ctx.memory.write::<u32>(0x30000 + 0x0100, 0x0000_0040);
    ctx.memory.write::<u32>(0x30000 + 0x0104, 0xaaaa_2000);
    ctx.memory.write::<u32>(0x30000 + 0x0108, 0x0000_0043);
    run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0040), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.cpu.regs.cs, 0x2000);
    assert_eq!(ctx.cpu.regs.esp, 0x010c);
    assert!(ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::ZF));
}

#[test]
fn e55_far_jmp_and_call_same_cs() {
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.cs = 0x1b;
    ctx.cpu.regs.eax = 0x5000;
    ctx.memory.write::<u32>(0x5000, 0x1234_5678);
    ctx.memory.write::<u16>(0x5004, 0x1b);

    // jmp fword ptr [eax] (ff 28)
    match step(&mut ctx, &decode32(0x1000, &[0xff, 0x28])) {
        Flow::Jump(t) => assert_eq!(t, 0x1234_5678),
        _ => panic!("expected Jump"),
    }
    // jmp far 0x001b:0x1234_5678 (ea 78 56 34 12 1b 00)
    match step(
        &mut ctx,
        &decode32(0x1000, &[0xea, 0x78, 0x56, 0x34, 0x12, 0x1b, 0x00]),
    ) {
        Flow::Jump(t) => assert_eq!(t, 0x1234_5678),
        _ => panic!("expected Jump"),
    }
    // call fword ptr [eax] (ff 18): pushes 4-byte CS, returns Flow::Call(ofs)
    ctx.cpu.regs.esp = 0x8000;
    match step(&mut ctx, &decode32(0x1000, &[0xff, 0x18])) {
        Flow::Call(t) => assert_eq!(t, 0x1234_5678),
        _ => panic!("expected Call"),
    }
    assert_eq!(ctx.cpu.regs.esp, 0x7ffc);
    assert_eq!(ctx.memory.read::<u32>(0x7ffc), 0x1b);

    // call far 0x001b:0x1234_5678 (9a 78 56 34 12 1b 00)
    ctx.cpu.regs.esp = 0x8000;
    match step(
        &mut ctx,
        &decode32(0x1000, &[0x9a, 0x78, 0x56, 0x34, 0x12, 0x1b, 0x00]),
    ) {
        Flow::Call(t) => assert_eq!(t, 0x1234_5678),
        _ => panic!("expected Call"),
    }
    assert_eq!(ctx.cpu.regs.esp, 0x7ffc);
    assert_eq!(ctx.memory.read::<u32>(0x7ffc), 0x1b);
}

// ---- E1.4 / E3.3: Real-mode #DE on DIV/IDIV (zero and overflow) and AAM 0.

#[test]
fn e14_e33_real_mode_divide_error_and_aam_zero_deliver_ivt0() {
    let cases: &[(&str, &[u8], u32, u32)] = &[
        // div bl (f6 f3) by 0: AX=0x0042, BL=0
        ("div8 by zero", &[0xf6, 0xf3], 0x0042, 0),
        // div bl (f6 f3) overflow: AX=0x0100, BL=1 (256 > 255)
        ("div8 overflow", &[0xf6, 0xf3], 0x0100, 1),
        // idiv bl (f6 fb) overflow: AX=0xff80 (-128), BL=0xff (-1) -> +128 > 127
        ("idiv8 overflow", &[0xf6, 0xfb], 0xff80, 0xff),
        // aam 0 (d4 00)
        ("aam 0", &[0xd4, 0x00], 0x0055, 0),
    ];
    for &(name, instr, ax_init, bx_init) in cases {
        let mut ctx = fresh_ctx();
        // IVT[0] -> 2000:0000
        ctx.memory.write::<u16>(0, 0x0000);
        ctx.memory.write::<u16>(2, 0x2000);
        // Place a NOP at 1000:0000 so the faulting instruction is at 1000:0001.
        let mut code = vec![0x90];
        code.extend_from_slice(instr);
        ctx.memory[0x10000..0x10000 + code.len() as u32].copy_from_slice(&code);
        ctx.cpu.regs.ss = 0x3000;
        ctx.cpu.regs.esp = 0x0100;
        ctx.cpu.regs.eax = 0xdead_0000 | ax_init;
        ctx.cpu.regs.ebx = bx_init;
        ctx.cpu.flags = Flags::from_bits_retain(0x0203); // IF | bit1 | CF
        // Run until IVT[0] handler entry 2000:0000.
        run_real(&mut ctx, 0x1000, 0, (0x2000, 0x0000), &mut NoHost, 100)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(ctx.cpu.regs.cs, 0x2000, "{name}: jumped to IVT[0] CS");
        // Stack frame: [SP] = faulting IP (0x0001), [SP+2] = CS (0x1000), [SP+4] = flags.
        assert_eq!(ctx.cpu.regs.get_sp(), 0x00fa, "{name}: pushed 6 bytes");
        assert_eq!(
            ctx.memory.read::<u16>(0x30000 + 0x00fa),
            0x0001,
            "{name}: pushed faulting IP, not next IP"
        );
        assert_eq!(
            ctx.memory.read::<u16>(0x30000 + 0x00fc),
            0x1000,
            "{name}: CS"
        );
        assert_eq!(
            ctx.memory.read::<u16>(0x30000 + 0x00fe),
            0x0203,
            "{name}: pushed flags"
        );
        // IF and TF cleared on interrupt delivery; registers left untouched.
        assert_eq!(ctx.cpu.flags.bits() & 0x0300, 0, "{name}: IF/TF cleared");
        assert_eq!(
            ctx.cpu.regs.eax,
            0xdead_0000 | ax_init,
            "{name}: EAX unchanged on #DE fault"
        );
    }

    // In-range real-mode div and aam 10 succeed normally.
    let mut ctx = fresh_ctx();
    // 1000:0000: div bl (f6 f3); aam 10 (d4 0a)
    ctx.memory[0x10000..0x10004].copy_from_slice(&[0xf6, 0xf3, 0xd4, 0x0a]);
    ctx.cpu.regs.eax = 25;
    ctx.cpu.regs.ebx = 4; // 25 / 4 = 6 rem 1 -> AL=6, AH=1; then aam 10 -> AH=0, AL=6
    run_real(&mut ctx, 0x1000, 0, (0x1000, 4), &mut NoHost, 100).unwrap();
    assert_eq!(ctx.cpu.regs.get_ax(), 0x0006);
}

// ---- E8.1: Fault-atomic stack and memory-RMW operations.

#[test]
fn e81_pop_esp_relative_and_stack_ops() {
    let mut ctx = fresh_ctx();
    // pop dword ptr [esp+4] (8f 44 24 04): EA uses post-increment ESP (0x8004 + 4 = 0x8008).
    ctx.cpu.regs.esp = 0x8000;
    ctx.memory.write::<u32>(0x8000, 0x1122_3344);
    ctx.memory.write::<u32>(0x8004, 0);
    ctx.memory.write::<u32>(0x8008, 0);
    step(&mut ctx, &decode32(0x1000, &[0x8f, 0x44, 0x24, 0x04]));
    assert_eq!(ctx.cpu.regs.esp, 0x8004);
    assert_eq!(ctx.memory.read::<u32>(0x8004), 0);
    assert_eq!(ctx.memory.read::<u32>(0x8008), 0x1122_3344);

    // pop word ptr [esp+2] (66 8f 44 24 02): EA uses post-increment ESP (0x8002 + 2 = 0x8004).
    ctx.cpu.regs.esp = 0x8000;
    ctx.memory.write::<u16>(0x8000, 0xabcd);
    ctx.memory.write::<u16>(0x8002, 0);
    ctx.memory.write::<u16>(0x8004, 0);
    step(&mut ctx, &decode32(0x1000, &[0x66, 0x8f, 0x44, 0x24, 0x02]));
    assert_eq!(ctx.cpu.regs.esp, 0x8002);
    assert_eq!(ctx.memory.read::<u16>(0x8004), 0xabcd);

    // pop esp (5c) and pop sp (66 5c).
    ctx.cpu.regs.esp = 0x8000;
    ctx.memory.write::<u32>(0x8000, 0x1234_5678);
    step(&mut ctx, &decode32(0x1000, &[0x5c]));
    assert_eq!(ctx.cpu.regs.esp, 0x1234_5678);

    ctx.cpu.regs.esp = 0x0002_fffe;
    ctx.memory.write::<u16>(0x0002_fffe, 0x4321);
    step(&mut ctx, &decode32(0x1000, &[0x66, 0x5c]));
    // new_esp = 0x0003_0000, low 16 bits replaced with 0x4321 -> 0x0003_4321.
    assert_eq!(ctx.cpu.regs.esp, 0x0003_4321);

    // pushad / popad round-trip.
    let mut ctx = fresh_ctx();
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx) = (1, 2, 3, 4);
    (r.esp, r.ebp, r.esi, r.edi) = (0x8000, 6, 7, 8);
    ctx.pushad();
    assert_eq!(ctx.cpu.regs.esp, 0x7fe0);
    assert_eq!(ctx.memory.read::<u32>(0x7fe0), 8, "pushed edi");
    assert_eq!(
        ctx.memory.read::<u32>(0x7fec),
        0x8000,
        "pushed original esp"
    );
    assert_eq!(ctx.memory.read::<u32>(0x7ffc), 1, "pushed eax");
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx, r.ebp, r.esi, r.edi) = (0, 0, 0, 0, 0, 0, 0);
    ctx.popad();
    let r = &ctx.cpu.regs;
    assert_eq!(
        (r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi),
        (1, 2, 3, 4, 0x8000, 6, 7, 8)
    );
}

// ---- E8.2: Illegal LOCK -> #UD and unlocked CMPXCHG* mismatch write-back.

#[test]
fn e82_illegal_lock_raises_ud_and_valid_lock_succeeds() {
    let _serial = super::tests::serial();
    let illegal_cases: &[&[u8]] = &[
        &[0xf0, 0x01, 0xd8],       // lock add eax, ebx (reg dest)
        &[0xf0, 0x90],             // lock nop
        &[0xf0, 0x89, 0x18],       // lock mov [eax], ebx (non-lockable)
        &[0xf0, 0x03, 0x03],       // lock add eax, [ebx] (mem src, reg dest)
        &[0xf0, 0x40],             // lock inc eax (reg dest)
        &[0xf0, 0x0f, 0xa3, 0x00], // lock bt [eax], eax (non-lockable)
        &[0xf0, 0x87, 0xd8],       // lock xchg eax, ebx (reg-reg)
    ];
    for &bytes in illegal_cases {
        // Even with NO_INVALID_CHECK (so iced decodes the mnemonic with has_lock_prefix()),
        // invalid_lock catches it, locked_step declines it, and step raises #UD.
        let i = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NO_INVALID_CHECK).decode();
        assert!(
            super::isa::invalid_lock(&i),
            "{bytes:02x?}: expected invalid_lock"
        );
        assert!(
            super::isa::raises_ud(&i).is_some(),
            "{bytes:02x?}: expected raises_ud"
        );
        let mut ctx = fresh_ctx();
        ctx.cpu.regs.eax = 0x4000;
        ctx.cpu.regs.ebx = 0x5000;
        assert!(
            !super::isa::locked_step_any(&mut ctx, &i),
            "{bytes:02x?}: locked_step must decline illegal LOCK"
        );
        let h = super::tests_ud::Handler::invalid_opcode(0x2_0100);
        match step(&mut ctx, &i) {
            Flow::Jump(0x2_0100) => {}
            _ => panic!("{bytes:02x?}: expected #UD handler jump"),
        }
        assert_eq!(h.seen(), [(0x1000, 0x4000, 0)], "{bytes:02x?}");
    }

    // Valid LOCK forms on memory destinations are accepted.
    let valid_cases: &[&[u8]] = &[
        &[0xf0, 0x01, 0x18],       // lock add [eax], ebx
        &[0xf0, 0x0f, 0xc1, 0x18], // lock xadd [eax], ebx
        &[0xf0, 0x87, 0x18],       // lock xchg [eax], ebx
        &[0xf0, 0x0f, 0xb1, 0x18], // lock cmpxchg [eax], ebx
        &[0xf0, 0x0f, 0xc7, 0x08], // lock cmpxchg8b [eax]
        &[0xf0, 0x0f, 0xab, 0x18], // lock bts [eax], ebx
    ];
    for &bytes in valid_cases {
        let i = decode32(0x1000, bytes);
        assert!(
            !super::isa::invalid_lock(&i),
            "{bytes:02x?}: valid LOCK rejected"
        );
        assert!(
            super::isa::raises_ud(&i).is_none(),
            "{bytes:02x?}: valid LOCK raised #UD"
        );
    }
}

#[test]
fn e82_cmpxchg_and_cmpxchg8b_mismatch_write_back() {
    // Verify unlocked cmpxchg [ecx], edx performs the write-back cycle on mismatch via with_locked
    // (which captures the value written to the memory operand).
    let mut ctx = fresh_ctx();
    ctx.cpu.regs.eax = 1;
    ctx.cpu.regs.ecx = 0x4000;
    ctx.cpu.regs.edx = 9;
    let i = decode32(0x1000, &[0x0f, 0xb1, 0x11]); // cmpxchg [ecx], edx
    // Force lockish path capture by using lock cmpxchg [ecx], edx in with_locked, and also test
    // plain cmpxchg [ecx], edx directly.
    let i_lock = decode32(0x1000, &[0xf0, 0x0f, 0xb1, 0x11]);
    let (_, wrote) = super::isa::with_locked(0x42, || step(&mut ctx, &i_lock));
    assert_eq!(
        wrote,
        Some(0x42),
        "cmpxchg mismatch must write back read value"
    );
    assert_eq!(ctx.cpu.regs.eax, 0x42);
    assert!(!ctx.cpu.flags.contains(Flags::ZF));

    // Plain unlocked cmpxchg and cmpxchg8b mismatch semantics.
    ctx.memory.write::<u32>(0x4000, 0x77);
    ctx.cpu.regs.eax = 1;
    step(&mut ctx, &i);
    assert_eq!(ctx.cpu.regs.eax, 0x77);
    assert_eq!(ctx.memory.read::<u32>(0x4000), 0x77);
    assert!(!ctx.cpu.flags.contains(Flags::ZF));

    ctx.memory.write::<u64>(0x4010, 0x1122_3344_5566_7788);
    ctx.cpu.regs.ecx = 0x4010;
    ctx.cpu.regs.edx = 0;
    ctx.cpu.regs.eax = 0;
    ctx.cpu.regs.ebx = 0xaaaa;
    // cmpxchg8b [ecx] (0f c7 09)
    step(&mut ctx, &decode32(0x1000, &[0x0f, 0xc7, 0x09]));
    assert_eq!(ctx.cpu.regs.get_edx_eax(), 0x1122_3344_5566_7788);
    assert_eq!(ctx.memory.read::<u64>(0x4010), 0x1122_3344_5566_7788);
    assert!(!ctx.cpu.flags.contains(Flags::ZF));
}

// ---- E8.3: Wrapping ESP on push32 / pop32 / ret32.

#[test]
fn e83_wrapping_esp_does_not_overflow_panic() {
    let mut ctx = fresh_ctx();
    // ESP = 0x0000_0000 -> push32 wraps ESP to 0xFFFF_FFFC without debug overflow panic.
    ctx.cpu.regs.esp = 0;
    ctx.push32(0x1234_5678);
    assert_eq!(ctx.cpu.regs.esp, 0xffff_fffc);
    // pop32 wraps ESP back from 0xFFFF_FFFC to 0x0000_0000 without debug overflow panic.
    let v = ctx.pop32();
    assert_eq!(v, 0x1234_5678);
    assert_eq!(ctx.cpu.regs.esp, 0);
}

// ---- E8.4: 64 KB wrap in real mode and MemorySegDI (maskmovq / maskmovdqu).

#[test]
fn e84_real_mode_64kb_wrap_on_mem_stack_and_far_ptr() {
    let mut ctx = fresh_ctx();
    // 1. Real-mode multi-byte memory read at DS:0xFFFF wraps byte 1 to DS:0x0000 (not DS+0x1000:0).
    // 1000:0000: 8b 07 (mov ax, [bx]); 66 8b 0f (mov ecx, [bx]); 50 (push ax); 5a (pop dx); c4 37 (les si, [bx])
    let code = [0x8b, 0x07, 0x66, 0x8b, 0x0f, 0x50, 0x5a, 0xc4, 0x37];
    ctx.memory[0x10000..0x10000 + code.len() as u32].copy_from_slice(&code);
    ctx.cpu.regs.ds = 0x2000;
    ctx.cpu.regs.ss = 0x4000;
    ctx.cpu.regs.esp = 0x0001; // push ax writes at SS:0xFFFF and SS:0x0000!
    ctx.cpu.regs.ebx = 0xffff;
    // DS:0xFFFF = 0x11, DS:0x0000 = 0x22, DS:0x0001 = 0x33, DS:0x0002 = 0x44
    ctx.memory.write::<u8>(0x20000 + 0xffff, 0x11);
    ctx.memory.write::<u8>(0x20000 + 0x0000, 0x22);
    ctx.memory.write::<u8>(0x20000 + 0x0001, 0x33);
    ctx.memory.write::<u8>(0x20000 + 0x0002, 0x44);
    // Sentinel at 0x30000 (DS+0x1000:0) and 0x50000 (SS+0x1000:0) must NOT be read or written.
    ctx.memory.write::<u32>(0x30000, 0xdead_beef);
    ctx.memory.write::<u32>(0x50000, 0xcafe_babe);

    run_real(
        &mut ctx,
        0x1000,
        0,
        (0x1000, code.len() as u16),
        &mut NoHost,
        100,
    )
    .unwrap();
    assert_eq!(
        ctx.cpu.regs.get_ax(),
        0x2211,
        "mov ax, [0xffff] wrapped at 64K"
    );
    assert_eq!(
        ctx.cpu.regs.ecx, 0x4433_2211,
        "mov ecx, [0xffff] wrapped at 64K"
    );
    assert_eq!(
        ctx.cpu.regs.get_dx(),
        0x2211,
        "push/pop wrapped across 0xffff/0x0000"
    );
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0xffff), 0x11);
    assert_eq!(ctx.memory.read::<u8>(0x40000 + 0x0000), 0x22);
    assert_eq!(
        ctx.memory.read::<u32>(0x50000),
        0xcafe_babe,
        "stack push did not spill past SS 64K boundary"
    );
    // les si, [0xffff]: offset = 0x2211 (at 0xffff..0x0000), ES = 0x4433 (at 0x0001..0x0002).
    assert_eq!(ctx.cpu.regs.get_si(), 0x2211);
    assert_eq!(ctx.cpu.regs.es, 0x4433);
}

#[test]
fn e84_maskmovq_addr16_wraps_di_at_64kb() {
    let mut ctx = fresh_ctx();
    // 67 0f f7 c1: addr16 maskmovq [di], mm0, mm1 (MemorySegDI)
    ctx.cpu.regs.edi = 0xdead_fffc;
    ctx.cpu.mmx.mm0 = crate::m64(0x8877_6655_4433_2211);
    ctx.cpu.mmx.mm1 = crate::m64(0x8080_8080_8080_8080); // all 8 bytes selected
    // Sentinel past 64 KB (0x10000..0x10004) must remain untouched.
    ctx.memory.write::<u32>(0x10000, 0xaaaa_aaaa);
    step(&mut ctx, &decode32(0x1000, &[0x67, 0x0f, 0xf7, 0xc1]));
    assert_eq!(ctx.memory.read::<u32>(0xfffc), 0x4433_2211);
    assert_eq!(ctx.memory.read::<u32>(0x0000), 0x8877_6655);
    assert_eq!(
        ctx.memory.read::<u32>(0x10000),
        0xaaaa_aaaa,
        "maskmovq [di] wrapped at 64 KB instead of writing 0x10000"
    );
}
