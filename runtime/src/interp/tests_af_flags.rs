//! AF, BCD, EFLAGS masking, `to_plain` `mmx_dirty` (G15), and real-mode `int` flags image (G16)
//! interpreter tests (moved out of shared `tests.rs` per G17).

use super::real::{RealHost, run_real};
use super::tests::{context, run_code, serial};
use crate::{CPU, CodeMap, Context, Flags, Memory, segofs};

#[test]
fn af_arithmetic_lahf_sahf_and_ucomi() {
    let _serial = serial();
    let run = |code: &[u8], init: &dyn Fn(&mut Context)| -> Context {
        let mut ctx = context(code);
        init(&mut ctx);
        run_code(&mut ctx);
        ctx
    };

    // add al, bl (00 d8; ret)
    let ctx = run(&[0x00, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x0f;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "add 0x0f+0x01 sets AF");

    let ctx = run(&[0x00, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x08;
        c.cpu.regs.ebx = 0x07;
        c.cpu.flags.insert(Flags::AF);
    });
    assert!(
        !ctx.cpu.flags.contains(Flags::AF),
        "add 0x08+0x07 clears AF"
    );

    // adc al, bl (10 d8; ret)
    for (a, b, cf, want) in [
        (0x0f, 0x00, true, true),
        (0x0f, 0x0f, true, true),
        (0x07, 0x08, true, true),
        (0x07, 0x07, true, false),
    ] {
        let ctx = run(&[0x10, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.regs.ebx = b;
            c.cpu.flags.set(Flags::CF, cf);
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(
            ctx.cpu.flags.contains(Flags::AF),
            want,
            "adc {a:#x},{b:#x},{cf}"
        );
    }

    // sub al, bl (28 d8; ret) and sbb al, bl (18 d8; ret)
    let ctx = run(&[0x28, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x10;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "sub 0x10-0x01 sets AF");

    for (a, b, cf, want) in [
        (0x10, 0x00, true, true),
        (0x10, 0x10, true, true),
        (0x11, 0x00, true, false),
        (0x00, 0xff, true, true),
    ] {
        let ctx = run(&[0x18, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.regs.ebx = b;
            c.cpu.flags.set(Flags::CF, cf);
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(
            ctx.cpu.flags.contains(Flags::AF),
            want,
            "sbb {a:#x},{b:#x},{cf}"
        );
    }

    // inc al (fe c0; ret), dec al (fe c8; ret), cmp al, bl (38 d8; ret), neg al (f6 d8; ret)
    let ctx = run(&[0xfe, 0xc0, 0xc3], &|c| c.cpu.regs.eax = 0x0f);
    assert!(ctx.cpu.flags.contains(Flags::AF), "inc 0x0f sets AF");
    let ctx = run(&[0xfe, 0xc8, 0xc3], &|c| c.cpu.regs.eax = 0x10);
    assert!(ctx.cpu.flags.contains(Flags::AF), "dec 0x10 sets AF");
    let ctx = run(&[0x38, 0xd8, 0xc3], &|c| {
        c.cpu.regs.eax = 0x10;
        c.cpu.regs.ebx = 0x01;
    });
    assert!(ctx.cpu.flags.contains(Flags::AF), "cmp 0x10,0x01 sets AF");
    for (a, want) in [(0x00, false), (0x10, false), (0x01, true), (0x80, false)] {
        let ctx = run(&[0xf6, 0xd8, 0xc3], &|c| {
            c.cpu.regs.eax = a;
            c.cpu.flags.set(Flags::AF, !want);
        });
        assert_eq!(ctx.cpu.flags.contains(Flags::AF), want, "neg {a:#x}");
    }

    // sahf (9e) sets AF from AH bit 4; lahf (9f) reads SF:ZF:0:AF:0:PF:1:CF into AH.
    let ctx = run(&[0x9e, 0xb4, 0x00, 0x9f, 0xc3], &|c| {
        c.cpu.regs.set_ah(0xd5); // SF|ZF|AF|PF|CF
    });
    assert!(ctx.cpu.flags.contains(Flags::AF));
    assert_eq!(
        ctx.cpu.regs.get_ah(),
        0xd7,
        "lahf sets bit 1 and preserves AF"
    );

    let ctx = run(&[0x9e, 0xb4, 0xff, 0x9f, 0xc3], &|c| {
        c.cpu.regs.set_ah(0x00);
        c.cpu.flags.insert(Flags::AF);
    });
    assert!(!ctx.cpu.flags.contains(Flags::AF));
    assert_eq!(ctx.cpu.regs.get_ah(), 0x02, "lahf clears AF and sets bit 1");

    // fld1 (d9 e8); fldz (d9 ee); fcomip st(0), st(1) (df f1); fstp st(0) (dd d8); ret
    let ctx = run(
        &[0xd9, 0xe8, 0xd9, 0xee, 0xdf, 0xf1, 0xdd, 0xd8, 0xc3],
        &|c| {
            c.cpu.flags.insert(Flags::AF | Flags::OF | Flags::SF);
        },
    );
    assert!(!ctx.cpu.flags.contains(Flags::AF), "fcomip clears AF");
    assert!(!ctx.cpu.flags.contains(Flags::OF), "fcomip clears OF");
    assert!(!ctx.cpu.flags.contains(Flags::SF), "fcomip clears SF");
    assert!(ctx.cpu.flags.contains(Flags::CF), "0.0 < 1.0 sets CF");

    // ucomiss xmm0, xmm1 (0f 2e c1) and ucomisd xmm0, xmm1 (66 0f 2e c1) clear AF.
    #[cfg(feature = "x64")]
    for code in [
        &[0x0f, 0x2e, 0xc1, 0xc3][..],
        &[0x66, 0x0f, 0x2e, 0xc1, 0xc3],
    ] {
        let ctx = run(code, &|c| {
            c.cpu.flags.insert(Flags::AF | Flags::OF | Flags::SF);
        });
        assert!(!ctx.cpu.flags.contains(Flags::AF), "ucomi clears AF");
        assert!(!ctx.cpu.flags.contains(Flags::OF), "ucomi clears OF");
        assert!(!ctx.cpu.flags.contains(Flags::SF), "ucomi clears SF");
        assert!(ctx.cpu.flags.contains(Flags::ZF), "0 == 0 sets ZF");
    }
}

#[test]
fn bcd_sequences_after_arithmetic() {
    let _serial = serial();
    let run = |code: &[u8], eax: u32, ebx: u32, flags: Flags| -> Context {
        let mut ctx = context(code);
        ctx.cpu.regs.eax = eax;
        ctx.cpu.regs.ebx = ebx;
        ctx.cpu.flags = flags;
        run_code(&mut ctx);
        ctx
    };

    // add al, bl; aaa (00 d8 37 c3): 8 + 8 = 0x10 (AF=1) -> AX=0x0106, CF=1, AF=1.
    let ctx = run(&[0x00, 0xd8, 0x37, 0xc3], 0x0008, 0x0008, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x0106);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));

    // sub al, bl; aas (28 d8 3f c3): 0x10 - 7 = 0x09 (AF=1) -> AX=0xFF03, CF=1, AF=1.
    let ctx = run(&[0x28, 0xd8, 0x3f, 0xc3], 0x0010, 0x0007, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0xff03);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));

    // add al, bl; daa (00 d8 27 c3): 0x18 + 0x18 = 0x30 (AF=1) -> AL=0x36, CF=0, AF=1.
    let ctx = run(&[0x00, 0xd8, 0x27, 0xc3], 0x18, 0x18, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x36);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::AF));

    // Stale AF=1 must be cleared by an add without half-carry before daa:
    // 0x01 + 0x02 = 0x03 (AF=0) -> daa leaves AL=0x03.
    let ctx = run(&[0x00, 0xd8, 0x27, 0xc3], 0x01, 0x02, Flags::AF);
    assert_eq!(ctx.cpu.regs.eax, 0x03);
    assert!(!ctx.cpu.flags.contains(Flags::AF));

    // sub al, bl; das (28 d8 2f c3): 0x30 - 0x05 = 0x2b (AF=1) -> AL=0x25, CF=0, AF=1.
    let ctx = run(&[0x28, 0xd8, 0x2f, 0xc3], 0x30, 0x05, Flags::empty());
    assert_eq!(ctx.cpu.regs.eax, 0x25);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::AF));

    // Classic 3-instruction nibble-to-ASCII-hex idiom: cmp al, 10; sbb al, 0x69; das
    // (3c 0a 1c 69 2f c3).
    const HEX: &[u8] = b"0123456789ABCDEF";
    for n in 0u32..16 {
        let ctx = run(&[0x3c, 0x0a, 0x1c, 0x69, 0x2f, 0xc3], n, 0, Flags::empty());
        assert_eq!(ctx.cpu.regs.get_al(), HEX[n as usize], "nibble {n}");
    }
}

#[test]
fn pushf_popf_bit1_and_masking() {
    let _serial = serial();

    // Fresh flags = 0: pushfd; pop eax; pushf; pop bx; ret
    let mut ctx = context(&[0x9c, 0x58, 0x66, 0x9c, 0x66, 0x5b, 0xc3]);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.ebx as u16 & Flags::FIXED_1 as u16,
        Flags::FIXED_1 as u16
    );
    assert_eq!(ctx.cpu.regs.ebx as u16 & (Flags::PUSH_CLEAR as u16), 0);

    // VM (1<<17) and RF (1<<16) and reserved bits are cleared in pushed image:
    // pushfd; pop eax; ret
    let mut ctx = context(&[0x9c, 0x58, 0xc3]);
    ctx.cpu.flags = Flags::from_bits_retain(0xFFFF_FFFF);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);

    // push 0; popfd; pushfd; pop eax; push -1; popfd; pushfd; pop ebx; ret
    let mut ctx = context(&[
        0x6a, 0x00, 0x9d, 0x9c, 0x58, // push 0; popfd; pushfd; pop eax
        0x6a, 0xff, 0x9d, 0x9c, 0x5b, // push -1; popfd; pushfd; pop ebx
        0xc3,
    ]);
    ctx.cpu.flags = Flags::from_bits_retain(3 << 12); // IOPL = 3
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax & Flags::FIXED_1, Flags::FIXED_1);
    assert_eq!(ctx.cpu.regs.eax & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.eax & Flags::IOPL_MASK,
        3 << 12,
        "IOPL preserved on popfd 0"
    );
    assert_eq!(ctx.cpu.regs.ebx & Flags::PUSH_CLEAR, 0);
    assert_eq!(
        ctx.cpu.regs.ebx & (Flags::POPFD_USER | Flags::FIXED_1),
        Flags::POPFD_USER | Flags::FIXED_1
    );
    assert_eq!(
        ctx.cpu.regs.ebx & Flags::IOPL_MASK,
        3 << 12,
        "IOPL preserved on popfd -1"
    );
}

/// G15: `to_plain()` clears `mmx_dirty` even when `ring` and `mmx_mode` are already false.
#[test]
fn to_plain_clears_mmx_dirty_when_linear() {
    let mut fpu = crate::FPU::default();
    fpu.mmx_dirty = 0x55;
    assert!(!fpu.ring && !fpu.mmx_mode);
    fpu.to_plain();
    assert_eq!(fpu.mmx_dirty, 0);
}

/// G16: real-mode `int n` pushes `Flags::pushed_image` (bit 1 forced to 1, reserved bits clear).
#[test]
fn real_mode_interrupt_pushes_architectural_flags() {
    struct NoopHost;
    impl RealHost for NoopHost {
        fn int(&mut self, _ctx: &mut Context, _n: u8) -> bool {
            false
        }
    }

    let mut mem = Memory::leak_new(1 << 20);
    mem.null_page = false;
    let mut ctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, CodeMap::EMPTY);
    let cs: u16 = 0x1000;
    let ss: u16 = 0x2000;
    let handler_ip: u16 = 0x0020;
    ctx.cpu.regs.ss = ss;
    ctx.cpu.regs.set_sp(0x0100);
    ctx.cpu.flags = Flags::empty(); // bit 1 starts 0

    // IVT entry 0x60 -> CS:handler_ip
    ctx.memory.write::<u16>(0x60 * 4, handler_ip);
    ctx.memory.write::<u16>(0x60 * 4 + 2, cs);
    // Code at CS:0000: int 0x60 (cd 60)
    ctx.memory.bytes[segofs(cs, 0) as usize..][..2].copy_from_slice(&[0xcd, 0x60]);

    let mut host = NoopHost;
    let ran = run_real(&mut ctx, cs, 0, (cs, handler_ip), &mut host, 10).expect("run_real");
    assert_eq!(ran, 1);
    let pushed_flags = ctx.memory.read::<u16>(segofs(ss, 0x0100 - 2));
    assert_eq!(
        pushed_flags & Flags::FIXED_1 as u16,
        Flags::FIXED_1 as u16,
        "int 60h must push bit 1 = 1, got {pushed_flags:#06x}"
    );
    assert_eq!(
        pushed_flags & (Flags::PUSH_CLEAR as u16),
        0,
        "int 60h must clear reserved bits, got {pushed_flags:#06x}"
    );
}
