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
    // 1743); every other bit is the context's.
    let mut expected = c.cpu.flags.bits() as u16;
    if crate::dos::installed() {
        expected = (expected & !0x200) | crate::dos::if_bit() as u16;
    }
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
