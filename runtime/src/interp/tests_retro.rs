//! The interpreter's side of the retro-review fixes (issues 882, 903 and later).

use super::isa::step;
use crate::{CPU, Context, Memory};

fn decode(bytes: &[u8]) -> iced_x86::Instruction {
    let i = iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:02x?}");
    i
}

fn ctx() -> Context {
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(0x1_0000), &[], &[]);
    ctx.cpu.regs.ss = 0x0123;
    ctx.cpu.regs.ds = 0x0456;
    ctx.cpu.regs.esp = 0xa000;
    ctx
}

#[test]
fn segment_push_pop_operand_size() {
    // Issue 882. push ds moves 4 bytes; pushw ds / popw ds (66 1E / 66 1F) move 2, at esp.
    let mut c = ctx();
    step(&mut c, &decode(&[0x1e]));
    assert_eq!(c.cpu.regs.esp, 0x9ffc);
    let mut c = ctx();
    step(&mut c, &decode(&[0x66, 0x1e]));
    assert_eq!(c.cpu.regs.esp, 0x9ffe);
    assert_eq!(c.memory.read::<u16>(0x9ffe), 0x0456);
    c.memory.write::<u16>(0x9ffe, 0x0789);
    step(&mut c, &decode(&[0x66, 0x1f]));
    assert_eq!(c.cpu.regs.esp, 0xa000);
    assert_eq!(c.cpu.regs.ds, 0x0789);
}

#[test]
fn word_push_pop_flat() {
    let _serial = super::tests::serial();
    // Issue 903. push ax / pushfw in 32-bit code write at esp-2, not ss*16+sp.
    let mut c = ctx();
    c.cpu.regs.eax = 0x5555_abcd;
    step(&mut c, &decode(&[0x66, 0x50]));
    assert_eq!(c.cpu.regs.esp, 0x9ffe);
    assert_eq!(c.memory.read::<u16>(0x9ffe), 0xabcd);
    step(&mut c, &decode(&[0x66, 0x5b])); // pop bx
    assert_eq!(c.cpu.regs.esp, 0xa000);
    assert_eq!(c.cpu.regs.ebx & 0xffff, 0xabcd);
    step(&mut c, &decode(&[0x66, 0x9c])); // pushfw
    assert_eq!(c.cpu.regs.esp, 0x9ffe);
    // IF (bit 9) is runtime::dos's once a test installed its hooks, else the context's (issue
    // 1743); bit 1 is forced to 1 and reserved bits are cleared (Intel SDM PUSHF).
    let mut bits = c.cpu.flags.bits();
    if crate::dos::installed() {
        bits = (bits & !0x200) | crate::dos::if_bit();
    }
    let expected = crate::Flags::pushed_image(bits) as u16;
    assert_eq!(c.memory.read::<u16>(0x9ffe), expected);
}

#[test]
fn fninit_clears_condition_codes() {
    // Issue 908 (Intel SDM FNINIT: the status word is cleared).
    let mut c = ctx();
    c.cpu.fpu.cc = 0x4500;
    c.cpu.fpu.control = 0x0c7f;
    step(&mut c, &decode(&[0xdb, 0xe3]));
    assert_eq!(c.cpu.fpu.cc, 0);
    assert_eq!(c.cpu.fpu.control, 0x037f);
}

#[test]
fn fcomi_clears_c1_preserving_other_cc() {
    // E6.3: fcomi/fcomip/fucomi/fucomip clear FPU C1 while leaving C0/C2/C3 untouched.
    for bytes in [
        &[0xdb, 0xf1][..], // fcomi st(0), st(1)
        &[0xdf, 0xf1][..], // fcomip st(0), st(1)
        &[0xdb, 0xe9][..], // fucomi st(0), st(1)
        &[0xdf, 0xe9][..], // fucomip st(0), st(1)
    ] {
        let mut c = ctx();
        c.cpu.fpu.push(-1.0);
        // fxam on -1.0 sets C2 | C1 (0x0600).
        step(&mut c, &decode(&[0xd9, 0xe5]));
        assert_eq!(c.cpu.fpu.cc, 0x0600);
        c.cpu.fpu.push(1.0);
        step(&mut c, &decode(bytes));
        assert_eq!(c.cpu.fpu.cc & 0x0200, 0, "C1 not cleared for {bytes:02x?}");
        assert_eq!(
            c.cpu.fpu.cc & 0x4500,
            0x0400,
            "C0/C2/C3 modified for {bytes:02x?}"
        );
    }
}

#[test]
fn trig_c2_and_range_check() {
    // E6.2: fsin/fcos/fsincos/fptan clear C2 when in range (or +/-inf/NaN) and set C2 without
    // modifying ST(0) or pushing when finite |ST(0)| >= 2^63.
    let ops: [(&str, &[u8], bool); 4] = [
        ("fsin", &[0xd9, 0xfe], false),
        ("fcos", &[0xd9, 0xff], false),
        ("fsincos", &[0xd9, 0xfb], true),
        ("fptan", &[0xd9, 0xf2], true),
    ];
    for (name, bytes, pushes) in ops {
        // In-range clears stale C2 (e.g. from fxam on 1.0, which sets C2=1).
        let mut c = ctx();
        c.cpu.fpu.push(1.0);
        step(&mut c, &decode(&[0xd9, 0xe5])); // fxam -> C2=1
        assert_ne!(c.cpu.fpu.cc & 0x0400, 0);
        step(&mut c, &decode(bytes));
        assert_eq!(c.cpu.fpu.cc & 0x0400, 0, "{name} did not clear C2");
        assert_eq!(c.cpu.fpu.st_top, if pushes { 6 } else { 7 }, "{name}");

        // Out-of-range (|x| >= 2^63) sets C2, leaves ST(0) unchanged, does NOT push.
        for x in [
            9_223_372_036_854_775_808.0,
            -9_223_372_036_854_775_808.0,
            1e20,
        ] {
            let mut c = ctx();
            c.cpu.fpu.push(x);
            c.cpu.fpu.cc = 0;
            step(&mut c, &decode(bytes));
            assert_eq!(c.cpu.fpu.cc & 0x0400, 0x0400, "{name}({x}) did not set C2");
            assert_eq!(c.cpu.fpu.st_top, 7, "{name}({x}) must not push");
            assert_eq!(
                c.cpu.fpu.get(0).to_bits(),
                x.to_bits(),
                "{name}({x}) modified ST(0)"
            );
        }

        // +/-infinity clears C2 and produces NaN (not treated as out-of-range).
        let mut c = ctx();
        c.cpu.fpu.push(f64::INFINITY);
        c.cpu.fpu.cc = 0x0400;
        step(&mut c, &decode(bytes));
        assert_eq!(c.cpu.fpu.cc & 0x0400, 0, "{name}(inf) must clear C2");
        assert_eq!(c.cpu.fpu.st_top, if pushes { 6 } else { 7 }, "{name}(inf)");
        let res = if pushes {
            c.cpu.fpu.get(1)
        } else {
            c.cpu.fpu.get(0)
        };
        assert!(res.is_nan(), "{name}(inf) must yield NaN");
    }
}

#[test]
fn x87_ring_and_tag_semantics() {
    // E6.1: FPU::default() clears cc (like fninit).
    assert_eq!(crate::FPU::default().cc, 0);

    // 1. fninit; fld1; fldz; ffree st(0); fxam; fnstsw ax -> TOP=6, Empty (C3|C0) = 0x7100.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1
    step(&mut c, &decode(&[0xd9, 0xee])); // fldz
    step(&mut c, &decode(&[0xdd, 0xc0])); // ffree st(0)
    step(&mut c, &decode(&[0xd9, 0xe5])); // fxam
    step(&mut c, &decode(&[0xdf, 0xe0])); // fnstsw ax
    assert_eq!(c.cpu.regs.eax & 0x7f00, 0x7100);
    // Completing the idiom with fincstp collapses back to linear mode with ST(0) = 1.0.
    step(&mut c, &decode(&[0xd9, 0xf7])); // fincstp
    assert!(!c.cpu.fpu.ring);
    assert_eq!(c.cpu.fpu.st_top, 7);
    assert_eq!(c.cpu.fpu.get(0), 1.0);

    // 2. Standalone fincstp (not preceded by ffree st(0)) increments TOP mod 8, clears C1,
    //    keeps tags intact.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 (R7)
    step(&mut c, &decode(&[0xd9, 0xee])); // fldz (R6)
    c.cpu.fpu.cc = 0x0200; // C1=1
    step(&mut c, &decode(&[0xd9, 0xf7])); // fincstp: TOP 6 -> 7, C1 -> 0
    assert_eq!(c.cpu.fpu.status() & 0x7f00, 0x3800); // TOP=7, C1=0
    assert_eq!(c.cpu.fpu.get(0), 1.0);
    // R6 is still valid (zero: tag 01) and R7 is valid (normal: tag 00).
    assert_eq!(c.cpu.fpu.tag_word(), 0b00_01_11_11_11_11_11_11);

    // 3. fdecstp wraps TOP 0 -> 7, clears C1, leaves R7 Empty so fxam reports C3|C0.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    c.cpu.fpu.cc = 0x0200; // C1=1
    step(&mut c, &decode(&[0xd9, 0xf6])); // fdecstp
    assert_eq!(c.cpu.fpu.status() & 0x7f00, 0x3800); // TOP=7, C1=0
    step(&mut c, &decode(&[0xd9, 0xe5])); // fxam
    step(&mut c, &decode(&[0xdf, 0xe0])); // fnstsw ax
    assert_eq!(c.cpu.regs.eax & 0x7f00, 0x7900); // TOP=7, C3|C0 (Empty)

    // 4. ffreep st(1): marks ST(1) empty AND increments TOP mod 8.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 (R7)
    step(&mut c, &decode(&[0xd9, 0xee])); // fldz (R6, ST(0))
    step(&mut c, &decode(&[0xdf, 0xc1])); // ffreep st(1) -> frees R7, TOP 6 -> 7
    assert_eq!(c.cpu.fpu.status() & 0x3800, 0x3800); // TOP=7
    // ST(0) = R7 is now empty -> fxam reports Empty, get(0) yields QNaN indefinite.
    step(&mut c, &decode(&[0xd9, 0xe5])); // fxam
    assert_eq!(c.cpu.fpu.cc & 0x4500, 0x4100);
    assert_eq!(c.cpu.fpu.get(0).to_bits(), crate::FPU::QNAN_INDEF.to_bits());

    // 5. Ring-mode stack overflow: pushing into an occupied slot writes QNaN indefinite and
    //    sets C1=1.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 (R7)
    step(&mut c, &decode(&[0xd9, 0xee])); // fldz (R6)
    step(&mut c, &decode(&[0xd9, 0xf7])); // fincstp: TOP=7, R6 still occupied
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1: decrements TOP 7 -> 6, collides with R6!
    assert_eq!(c.cpu.fpu.status() & 0x3800, 0x3000); // TOP=6
    assert_eq!(c.cpu.fpu.cc & 0x0200, 0x0200); // C1=1
    assert_eq!(c.cpu.fpu.get(0).to_bits(), crate::FPU::QNAN_INDEF.to_bits());
}

#[test]
fn mmx_x87_aliasing_and_emms_transitions() {
    // 1. pxor mm0, mm0 sets TOP=0 and all 8 x87 tags Valid (tag_word == 0x0000, abridged == 0xff).
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 (TOP=7)
    step(&mut c, &decode(&[0x0f, 0xef, 0xc0])); // pxor mm0, mm0
    c.cpu.regs.eax = 0x2000;
    step(&mut c, &decode(&[0xd9, 0x30])); // fnstenv [eax]
    assert_eq!(c.memory.read::<u16>(0x2004) & 0x3800, 0); // TOP == 0
    assert_eq!(c.memory.read::<u16>(0x2008), 0x0000); // all 8 tags Valid
    assert_eq!(c.cpu.fpu.abridged_tags(), 0xff);

    // 2. Missing emms before fld1 triggers x87 stack overflow (TOP=7, ST(0)=QNAN_INDEF, C1=1).
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    step(&mut c, &decode(&[0x0f, 0xef, 0xc0])); // pxor mm0, mm0
    step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 -> stack overflow!
    assert_eq!(c.cpu.fpu.status() & 0x3800, 7 << 11);
    assert_eq!(c.cpu.fpu.cc & 0x0200, 0x0200); // C1=1
    assert_eq!(c.cpu.fpu.get(0).to_bits(), crate::FPU::QNAN_INDEF.to_bits());

    // 3. emms / femms clears all 8 x87 tags to Empty (0xffff) so fld1 succeeds cleanly.
    for clear_op in [&[0x0f, 0x77][..], &[0x0f, 0x0e][..]] {
        let mut c = ctx();
        step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
        step(&mut c, &decode(&[0xd9, 0xe8])); // fld1 (TOP=7, R7 valid)
        step(&mut c, &decode(clear_op)); // emms / femms
        assert_eq!(c.cpu.fpu.tag_word(), 0xffff);
        assert_eq!(c.cpu.fpu.abridged_tags(), 0);
        // Preserves TOP=7 when called directly after fld1.
        assert_eq!(c.cpu.fpu.status() & 0x3800, 7 << 11);

        // After MMX + emms/femms from clean stack, fld1 succeeds without overflow.
        let mut c = ctx();
        step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
        step(&mut c, &decode(&[0x0f, 0xef, 0xc0])); // pxor mm0, mm0
        step(&mut c, &decode(clear_op)); // emms / femms
        assert_eq!(c.cpu.fpu.tag_word(), 0xffff);
        step(&mut c, &decode(&[0xd9, 0xe8])); // fld1
        assert_eq!(c.cpu.fpu.get(0), 1.0);
        assert_eq!(c.cpu.fpu.cc & 0x0200, 0);
    }

    // 4. fnsave after MMX write emits [mmj, 0xff, 0xff] and tag_word == 0x0000, and frstor
    //    round-trips the 64-bit MMX value intact.
    let mut c = ctx();
    step(&mut c, &decode(&[0xdb, 0xe3])); // fninit
    c.cpu.regs.eax = 0x2000;
    c.memory.write::<u64>(0x2000, 0x0123_4567_89ab_cdef);
    step(&mut c, &decode(&[0x0f, 0x6f, 0x00])); // movq mm0, [eax]
    c.cpu.regs.eax = 0x2100;
    step(&mut c, &decode(&[0xdd, 0x30])); // fnsave [eax]
    assert_eq!(c.memory.read::<u16>(0x2108), 0x0000); // tag_word == all Valid
    assert_eq!(c.memory.read::<u64>(0x2100 + 28), 0x0123_4567_89ab_cdef);
    assert_eq!(c.memory.read::<u16>(0x2100 + 28 + 8), 0xffff); // MMX exponent == 0xffff
    // fnsave reinitialized FPU.
    assert_eq!(c.cpu.fpu.tag_word(), 0xffff);
    c.cpu.mmx.mm0 = crate::m64(0);
    step(&mut c, &decode(&[0xdd, 0x20])); // frstor [eax]
    assert_eq!(crate::m64_to_u64(c.cpu.mmx.mm0), 0x0123_4567_89ab_cdef);
}

#[cfg(feature = "x64")]
#[test]
fn mxcsr_persistence_rounding_and_reserved_bits() {
    let _serial = super::tests::serial();
    let mut c = ctx();
    c.cpu.regs.eax = 0x2000;
    assert_eq!(c.cpu.mxcsr, 0x1f80);

    // stmxcsr [eax] stores initial 0x1f80; ldmxcsr [eax] loads 0x7f80 (round toward zero).
    step(&mut c, &decode(&[0x0f, 0xae, 0x18])); // stmxcsr [eax]
    assert_eq!(c.memory.read::<u32>(0x2000), 0x1f80);
    c.memory.write::<u32>(0x2000, 0x7f80);
    step(&mut c, &decode(&[0x0f, 0xae, 0x10])); // ldmxcsr [eax]
    assert_eq!(c.cpu.mxcsr, 0x7f80);
    c.memory.write::<u32>(0x2004, 0);
    c.cpu.regs.eax = 0x2004;
    step(&mut c, &decode(&[0x0f, 0xae, 0x18])); // stmxcsr [eax]
    assert_eq!(c.memory.read::<u32>(0x2004), 0x7f80);

    // cvtss2si / cvtsd2si / cvtps2dq / cvtpd2dq / cvtps2pi / cvtpd2pi honor MXCSR RC,
    // while cvtt* always truncate regardless of MXCSR RC.
    let f32_pair = |a: f32, b: f32, c_: f32, d: f32| -> u128 {
        (a.to_bits() as u128)
            | ((b.to_bits() as u128) << 32)
            | ((c_.to_bits() as u128) << 64)
            | ((d.to_bits() as u128) << 96)
    };
    let f64_pair =
        |a: f64, b: f64| -> u128 { (a.to_bits() as u128) | ((b.to_bits() as u128) << 64) };
    // (mxcsr, want_cvtss2si(1.9), want_cvtss2si(-1.1), want_cvtsd2si(-1.1))
    for (mxcsr, ss_pos, ss_neg, sd_neg) in [
        (0x1f80u32, 2u32, -1i32 as u32, -1i32 as u32), // nearest-even
        (0x3f80, 1, -2i32 as u32, -2i32 as u32),       // floor (-inf)
        (0x5f80, 2, -1i32 as u32, -1i32 as u32),       // ceil (+inf)
        (0x7f80, 1, -1i32 as u32, -1i32 as u32),       // trunc (toward zero)
    ] {
        c.memory.write::<u32>(0x2000, mxcsr);
        c.cpu.regs.eax = 0x2000;
        step(&mut c, &decode(&[0x0f, 0xae, 0x10])); // ldmxcsr [eax]
        c.cpu64.xmm[0] = f32_pair(1.9, -1.1, 2.5, -2.5);
        c.cpu64.xmm[1] = f64_pair(-1.1, 1.9);

        // cvtss2si ebx, xmm0 (f3 0f 2d d8)
        step(&mut c, &decode(&[0xf3, 0x0f, 0x2d, 0xd8]));
        assert_eq!(c.cpu.regs.ebx, ss_pos, "cvtss2si(1.9) rc {mxcsr:#x}");
        // cvttss2si ecx, xmm0 (f3 0f 2c c8) -> always truncates to 1
        step(&mut c, &decode(&[0xf3, 0x0f, 0x2c, 0xc8]));
        assert_eq!(c.cpu.regs.ecx, 1, "cvttss2si(1.9) rc {mxcsr:#x}");

        // cvtsd2si ebx, xmm1 (f2 0f 2d d9)
        step(&mut c, &decode(&[0xf2, 0x0f, 0x2d, 0xd9]));
        assert_eq!(c.cpu.regs.ebx, sd_neg, "cvtsd2si(-1.1) rc {mxcsr:#x}");
        // cvttsd2si ecx, xmm1 (f2 0f 2c c9) -> always truncates to -1
        step(&mut c, &decode(&[0xf2, 0x0f, 0x2c, 0xc9]));
        assert_eq!(
            c.cpu.regs.ecx, -1i32 as u32,
            "cvttsd2si(-1.1) rc {mxcsr:#x}"
        );

        // cvtps2dq xmm2, xmm0 (66 0f 5b d0) & cvttps2dq xmm3, xmm0 (f3 0f 5b d8)
        step(&mut c, &decode(&[0x66, 0x0f, 0x5b, 0xd0]));
        assert_eq!(c.cpu64.xmm[2] as u32, ss_pos);
        assert_eq!((c.cpu64.xmm[2] >> 32) as u32, ss_neg);
        step(&mut c, &decode(&[0xf3, 0x0f, 0x5b, 0xd8]));
        assert_eq!(c.cpu64.xmm[3] as u32, 1);
        assert_eq!((c.cpu64.xmm[3] >> 32) as u32, -1i32 as u32);

        // cvtpd2dq xmm4, xmm1 (f2 0f e6 e1) & cvttpd2dq xmm5, xmm1 (66 0f e6 e9)
        step(&mut c, &decode(&[0xf2, 0x0f, 0xe6, 0xe1]));
        assert_eq!(c.cpu64.xmm[4] as u32, sd_neg);
        assert_eq!((c.cpu64.xmm[4] >> 32) as u32, ss_pos);
        step(&mut c, &decode(&[0x66, 0x0f, 0xe6, 0xe9]));
        assert_eq!(c.cpu64.xmm[5] as u32, -1i32 as u32);
        assert_eq!((c.cpu64.xmm[5] >> 32) as u32, 1);

        // cvtps2pi mm0, xmm0 (0f 2d c0) & cvttps2pi mm1, xmm0 (0f 2c c8)
        step(&mut c, &decode(&[0x0f, 0x2d, 0xc0]));
        let m0 = crate::m64_to_u64(c.cpu.mmx.mm0);
        assert_eq!((m0 as u32, (m0 >> 32) as u32), (ss_pos, ss_neg));
        step(&mut c, &decode(&[0x0f, 0x2c, 0xc8]));
        let m1 = crate::m64_to_u64(c.cpu.mmx.mm1);
        assert_eq!((m1 as u32, (m1 >> 32) as u32), (1, -1i32 as u32));

        // cvtpd2pi mm2, xmm1 (66 0f 2d d1) & cvttpd2pi mm3, xmm1 (66 0f 2c d9)
        step(&mut c, &decode(&[0x66, 0x0f, 0x2d, 0xd1]));
        let m2 = crate::m64_to_u64(c.cpu.mmx.mm2);
        assert_eq!((m2 as u32, (m2 >> 32) as u32), (sd_neg, ss_pos));
        step(&mut c, &decode(&[0x66, 0x0f, 0x2c, 0xd9]));
        let m3 = crate::m64_to_u64(c.cpu.mmx.mm3);
        assert_eq!((m3 as u32, (m3 >> 32) as u32), (-1i32 as u32, 1));
    }

    // Reserved MXCSR bits 31..16 raise #GP(0) when a handler is installed, without modifying
    // cpu.mxcsr.
    const HANDLER: u32 = 0x5000;
    {
        let h = super::tests_ud::Handler::general_protection(HANDLER);
        c.cpu.mxcsr = 0x3f80;
        c.memory.write::<u32>(0x2000, 0xffff_1f80);
        c.cpu.regs.eax = 0x2000;
        assert!(matches!(
            step(&mut c, &decode(&[0x0f, 0xae, 0x10])),
            super::isa::Flow::Fault(HANDLER)
        ));
        assert_eq!(c.cpu.mxcsr, 0x3f80);
        assert_eq!(h.seen().len(), 1);
    }
}

#[test]
fn sse_and_fxsave_alignment_gp0() {
    let _serial = super::tests::serial();
    const HANDLER: u32 = 0x5000;
    // FXSAVE [eax] (0f ae 00) and FXRSTOR [eax] (0f ae 08) require 16-byte alignment even
    // without the x64 feature.
    for bytes in [&[0x0f, 0xae, 0x00][..], &[0x0f, 0xae, 0x08]] {
        let h = super::tests_ud::Handler::general_protection(HANDLER);
        let mut c = ctx();
        c.cpu.regs.eax = 0x2000;
        if bytes[2] == 0x08 {
            c.fxsave(0x2000);
        }
        assert!(matches!(
            step(&mut c, &decode(bytes)),
            super::isa::Flow::Next
        )); // aligned succeeds
        c.cpu.regs.eax = 0x2004;
        assert!(
            matches!(
                step(&mut c, &decode(bytes)),
                super::isa::Flow::Fault(HANDLER)
            ),
            "unaligned fxsave/fxrstor must #GP(0) when handler is installed: {bytes:02x?}"
        );
        assert_eq!(h.seen().len(), 1);
    }

    #[cfg(feature = "x64")]
    {
        // Aligned 128-bit SSE/SSE2/SSE3 memory ops must #GP(0) at unaligned 0x2004 when a
        // handler is installed, and leave state untouched.
        let aligned_ops: &[(&str, &[u8])] = &[
            ("movaps load", &[0x0f, 0x28, 0x00]),
            ("movaps store", &[0x0f, 0x29, 0x00]),
            ("movapd load", &[0x66, 0x0f, 0x28, 0x00]),
            ("movdqa load", &[0x66, 0x0f, 0x6f, 0x00]),
            ("movdqa store", &[0x66, 0x0f, 0x7f, 0x00]),
            ("movntps", &[0x0f, 0x2b, 0x00]),
            ("movntpd", &[0x66, 0x0f, 0x2b, 0x00]),
            ("movntdq", &[0x66, 0x0f, 0xe7, 0x00]),
            ("addps", &[0x0f, 0x58, 0x00]),
            ("mulps", &[0x0f, 0x59, 0x00]),
            ("paddd", &[0x66, 0x0f, 0xfe, 0x00]),
            ("haddps", &[0xf2, 0x0f, 0x7c, 0x00]),
            ("cvtpd2pi", &[0x66, 0x0f, 0x2d, 0x00]),
        ];
        for &(name, bytes) in aligned_ops {
            let h = super::tests_ud::Handler::general_protection(HANDLER);
            let mut c = ctx();
            c.cpu.regs.eax = 0x2000;
            c.cpu64.xmm[0] = 0x1122_3344_5566_7788_99aa_bbcc_ddee_ff00;
            assert!(matches!(
                step(&mut c, &decode(bytes)),
                super::isa::Flow::Next
            )); // aligned succeeds

            let mut c = ctx();
            c.cpu.regs.eax = 0x2004;
            c.cpu64.xmm[0] = 0xdead_beef_cafe_babe_0123_4567_89ab_cdef;
            assert!(
                matches!(
                    step(&mut c, &decode(bytes)),
                    super::isa::Flow::Fault(HANDLER)
                ),
                "{name} did not fault on unaligned 0x2004"
            );
            assert_eq!(h.seen().len(), 1, "{name}");
            assert_eq!(
                c.cpu64.xmm[0], 0xdead_beef_cafe_babe_0123_4567_89ab_cdef,
                "{name} modified xmm0 before faulting"
            );
        }

        // Unaligned moves, 64-bit/32-bit moves, and scalar ops MUST succeed at 0x2004.
        let unaligned_ok: &[(&str, &[u8])] = &[
            ("movups load", &[0x0f, 0x10, 0x00]),
            ("movups store", &[0x0f, 0x11, 0x00]),
            ("movupd load", &[0x66, 0x0f, 0x10, 0x00]),
            ("movdqu load", &[0xf3, 0x0f, 0x6f, 0x00]),
            ("movdqu store", &[0xf3, 0x0f, 0x7f, 0x00]),
            ("lddqu", &[0xf2, 0x0f, 0xf0, 0x00]),
            ("movlps load", &[0x0f, 0x12, 0x00]),
            ("movhps load", &[0x0f, 0x16, 0x00]),
            ("movlpd load", &[0x66, 0x0f, 0x12, 0x00]),
            ("movhpd load", &[0x66, 0x0f, 0x16, 0x00]),
            ("movss load", &[0xf3, 0x0f, 0x10, 0x00]),
            ("movsd load", &[0xf2, 0x0f, 0x10, 0x00]),
            ("movq load", &[0xf3, 0x0f, 0x7e, 0x00]),
            ("movd load", &[0x66, 0x0f, 0x6e, 0x00]),
            ("movddup", &[0xf2, 0x0f, 0x12, 0x00]),
            ("addss", &[0xf3, 0x0f, 0x58, 0x00]),
            ("addsd", &[0xf2, 0x0f, 0x58, 0x00]),
        ];
        for &(name, bytes) in unaligned_ok {
            let mut c = ctx();
            c.cpu.regs.eax = 0x2004;
            step(&mut c, &decode(bytes));
            let _ = name;
        }
    }
}
