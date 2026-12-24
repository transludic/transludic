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
    Context::new(CPU::default(), 0, 0, mem, &[], &[])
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
