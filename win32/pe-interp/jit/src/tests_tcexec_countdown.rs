//! Countdown loops on the x87 that stop early once a trip repeats itself: the values they end
//! with. All follow from the instructions (Intel SDM vol. 2A: FADD, FST, F2XM1, FSQRT, whose
//! results are exact here except where noted), not from the interpreter.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{Hooks, Out, check_ir, fun};

/// `[esi + 8]` and `[esp - 24]` at the end, as the functions below have ESI and ESP.
fn memory(o: &Out) -> [f64; 2] {
    // The data window first, the stack up to and with the return address's dword last.
    [8, o.mem.len() - 28]
        .map(|at| f64::from_bits(u64::from_le_bytes(o.mem[at..at + 8].try_into().unwrap())))
}

/// An outer loop whose trips all compute the same (llvm_repeat.rs): 0.5 with 0.125 added three
/// times, from a copy in memory. With EDX 0 each trip starts with the same registers. With 1 they
/// differ in EBP, which counts the trips, so none may be left out.
#[test]
fn a_repeated_nested_countdown() {
    let (name, body) = case("three additions, EBX times", |a| {
        let mut outer = a.create_label();
        let mut inner = a.create_label();
        a.fld(qword_ptr(esi))?;
        a.set_label(&mut outer)?;
        a.fst(qword_ptr(esp - 24))?;
        a.mov(ecx, 3)?;
        a.fld(qword_ptr(esp - 24))?;
        a.add(ebp, edx)?;
        a.set_label(&mut inner)?;
        a.fadd(qword_ptr(edi))?;
        a.fst(qword_ptr(esp - 24))?;
        a.dec(ecx)?;
        a.jnz(inner)?;
        a.fstp(st0)?;
        a.dec(ebx)?;
        a.jnz(outer)?;
        a.fstp(qword_ptr(esi + 8))?;
        // DEC keeps CF: without another flag writer the ADD's would leave the loop.
        a.cmp(edx, 1)?;
        a.ret()
    });
    const TRIPS: [u32; 4] = [1, 2, 7, 11];
    let input = |k: usize| (TRIPS[k / 4 % 4], (k / 2 % 2) as u32);
    check_ir(
        "a_repeated_nested_countdown",
        vec![fun(&name, body, vec![])],
        16,
        &Hooks {
            prep: &|k, ctx| {
                let r = &mut ctx.cpu.regs;
                (r.ebx, r.edx) = input(k);
                r.ebp = 1000;
                ctx.memory.write::<f64>(r.esi, 0.5);
                ctx.memory.write::<f64>(r.edi, 0.125);
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
            },
            oracle: &|_, k, c, _| {
                let (trips, step) = input(k);
                let got = (memory(c), c.regs[1], c.regs[3], c.regs[7], c.fpu.0);
                let want = ([0.5, 0.875], 0, 0, 1000 + trips * step, 8);
                let differs = got != want;
                differs
                    .then(|| format!("{trips} trips: {got:?}, not {want:?}"))
                    .into_iter()
                    .collect()
            },
        },
        false,
        |ll| {
            let seen = crate::tests_tcexec_parallel::sites(ll);
            assert!(seen.iter().any(|s| s.kind == "repeat"), "{ll}");
        },
    );
}

/// A loop that replaces ST(0) by 2^ST(0) - 1 and ST(1) by its square root (llvm_x87.rs
/// fixed_point_counter): it may stop only once both have stopped changing.
#[test]
fn a_countdown_to_two_fixed_points() {
    let (name, body) = case("F2XM1 and FSQRT, ECX times", |a| {
        let mut again = a.create_label();
        a.fldcw(word_ptr(esi))?;
        a.set_label(&mut again)?;
        a.f2xm1()?;
        a.fld(st1)?;
        a.fsqrt()?;
        a.fstp(st2)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.cmp(ebx, 1)?;
        a.ret()
    });
    // ECX, ST(0) and ST(1) at the start, then at the end. (No -0.0 in ST(0): F2XM1 leaves it as
    // it is, ours makes it +0.0, issue 2709.)
    const CASES: [(u32, [f64; 2], [f64; 2]); 7] = [
        (1, [-1.0, 65536.0], [-0.5, 256.0]),
        (2, [0.0, 65536.0], [0.0, 16.0]),
        (3, [0.0, 65536.0], [0.0, 4.0]),
        (4, [0.0, 65536.0], [0.0, 2.0]),
        // ST(1) repeats at once and ST(0) doesn't: 2^(2^-0.5 - 1) - 1, computed with 50 digits.
        (3, [-1.0, 1.0], [-0.183_736_540_280_923_57, 1.0]),
        (63, [0.0, 1.0], [0.0, 1.0]),
        (63, [0.0, -0.0], [0.0, -0.0]),
    ];
    check_ir(
        "a_countdown_to_two_fixed_points",
        vec![fun(&name, body, vec![])],
        2 * CASES.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (trips, start, _) = CASES[k / 2];
                ctx.cpu.regs.ecx = trips;
                let f = &mut ctx.cpu.fpu;
                (f.st_top, f.control) = (6, 0x027f);
                f.st = [0.0; 8];
                f.st[6..].copy_from_slice(&start);
                ctx.memory.write::<u16>(ctx.cpu.regs.esi, 0x027f);
            },
            oracle: &|_, k, c, _| {
                let (trips, start, end) = CASES[k / 2];
                let got = (c.fpu.0, [c.fpu.1[6], c.fpu.1[7]], c.regs[1]);
                // F2XM1 is within 1 ulp where it isn't exact, twice here: 3 ulps of the result.
                let ulps = if start == [-1.0, 1.0] { 3 } else { 0 };
                let differs = (got.0, got.1[1], got.2) != (6, end[1].to_bits(), 0)
                    || got.1[0].abs_diff(end[0].to_bits()) > ulps;
                differs
                    .then(|| format!("{trips} trips from {start:?}: {got:x?}, not {end:?}"))
                    .into_iter()
                    .collect()
            },
        },
        false,
        |ll| assert!(ll.contains("left = select i1"), "{ll}"),
    );
}
