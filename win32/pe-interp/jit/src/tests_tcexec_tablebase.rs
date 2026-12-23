//! A counted dot product whose first block is reached by a plain branch and by a jump table's
//! arm, with EBP moved on the arm's way only (codexrev17 on codex b93fb72e2, which lets such a
//! loop use a check of EBP from an earlier block: the two ways in don't agree on EBP, so the
//! earlier check doesn't hold for the loop). The sums are of small integers, exact in any order
//! and rounding, and are worked out here, not taken from the interpreter.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, Labels, Out, check_ir, fun};

/// tests_tcexec_ranges.rs `memory_countdown` with its count and the streams' distance at
/// EBP - 36 and EBP - 32: each trip adds eight products to four sums, from two streams 32 bytes
/// on (ESI and EDX at the start).
fn countdown(a: &mut CodeAssembler) -> Result<(), iced_x86::IcedError> {
    let mut reload = a.create_label();
    let mut again = a.create_label();
    a.mov(edi, dword_ptr(ebp - 44))?;
    a.mov(ebx, edx)?;
    a.sub(ebx, esi)?;
    a.mov(dword_ptr(ebp - 36), edi)?;
    a.lea(ecx, ptr(edx + 36))?;
    a.lea(eax, ptr(esi + 32))?;
    a.mov(dword_ptr(ebp - 32), ebx)?;
    a.jmp(again)?;
    a.set_label(&mut reload)?;
    a.mov(ebx, dword_ptr(ebp - 32))?;
    a.set_label(&mut again)?;
    a.fld(dword_ptr(eax - 16))?;
    a.add(eax, 32)?;
    a.fmul(dword_ptr(ecx - 20))?;
    a.add(ecx, 32)?;
    a.faddp(st4, st0)?;
    a.fld(dword_ptr(ebx + eax - 32))?;
    a.mov(ebx, dword_ptr(ebp - 36))?;
    a.fmul(dword_ptr(eax - 32))?;
    a.dec(ebx)?;
    a.mov(dword_ptr(ebp - 36), ebx)?;
    a.faddp(st4, st0)?;
    for (offset, reg) in [(4, st3), (8, st2), (12, st1)] {
        for pos in [offset, offset + 16] {
            a.fld(dword_ptr(eax + (pos - 48)))?;
            a.fmul(dword_ptr(ecx + (pos - 52)))?;
            a.faddp(reg, st0)?;
        }
    }
    a.jnz(reload)
}

/// The float at DATA + 4 * i: a small integer.
fn element(i: u32) -> f32 {
    (i * 5 % 13) as f32 - 6.
}

/// The four sums as the function stores them at DATA + 384, after `trips` trips: each starts at
/// 1. The first one loaded and the last one stored takes the products at 16 and 32 bytes into a
/// trip's 32, the next ones those 4, 8 and 12 bytes further on; the second stream is 160 bytes
/// after the first.
fn sums(trips: u32) -> [f64; 4] {
    std::array::from_fn(|stored| {
        let stripe = 3 - stored as u32;
        let products = (0..trips).flat_map(|t| [4 + stripe + 8 * t, 8 + stripe + 8 * t]);
        1. + products
            .map(|i| element(i) as f64 * element(40 + i) as f64)
            .sum::<f64>()
    })
}

#[test]
fn a_table_arm_that_moves_the_frame() {
    const TABLE: u32 = DATA + 0x400;
    let labels = Labels::default();
    let arms = labels.clone();
    let (name, body) = case("EBP moved on a jump table's arm only", move |a| {
        let mut setup = a.create_label();
        let mut done = a.create_label();
        // Five reads through EBP: the check that a later block could take over.
        for i in 0..5 {
            a.xor(edi, dword_ptr(ebp + i * 4))?;
        }
        a.mov(dword_ptr(DATA + 348), edi)?;
        for _ in 0..4 {
            a.fld1()?;
        }
        a.test(eax, eax)?;
        a.jz(setup)?;
        a.lea(ebp, ptr(ebp + 4))?;
        a.jmp(dword_ptr(ecx * 4 + TABLE as i32))?;
        a.set_label(&mut setup)?;
        countdown(a)?;
        a.set_label(&mut done)?;
        for j in 0..4 {
            a.fstp(qword_ptr(DATA + 384 + j * 8))?;
        }
        a.ret()?;
        arms.borrow_mut().extend([setup, done]);
        Ok(())
    });
    let mut f = fun(&name, body, vec![]);
    f.table = Some((TABLE, labels));
    // Even and odd runs differ in the scheduler's mode; then the way in, the arm, the trips and
    // where the frame's cells are: clear of both streams, or on one (the interpreter's order of
    // loads and stores then, which only the comparison with it checks).
    let pick = |k: usize| {
        let (moved, arm) = (k / 2 % 2 == 1, k / 4 % 2);
        let trips = [1u32, 2, 4][k / 8 % 3];
        let cell = DATA + [340, 16, 181][k / 24];
        (moved, arm as u32, trips, cell)
    };
    check_ir(
        "a_table_arm_that_moves_the_frame",
        vec![f],
        72,
        &Hooks {
            prep: &|k, ctx| {
                let (moved, arm, trips, cell) = pick(k);
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = if k % 16 < 8 { 0x027f } else { 0x0e7f };
                let r = &mut ctx.cpu.regs;
                (r.eax, r.ecx) = (moved as u32, arm);
                (r.esi, r.edx) = (DATA, DATA + 160);
                // The loop's EBP is cell + 36 on either way in.
                r.ebp = cell + 36 - 4 * moved as u32;
                for i in 0..80 {
                    ctx.memory.write::<f32>(DATA + i * 4, element(i));
                }
                // The count where the loop's EBP has it, and another one where the first
                // block's EBP would have it.
                ctx.memory.write::<u32>(cell - 12, 7 - trips);
                ctx.memory.write::<u32>(cell - 8, trips);
            },
            oracle: &|_, k, c: &Out, _| {
                let (moved, arm, trips, cell) = pick(k);
                if cell != DATA + 340 {
                    return Vec::new();
                }
                // The table's second arm goes past the loop.
                let want = sums(if moved && arm == 1 { 0 } else { trips });
                let got: [f64; 4] = std::array::from_fn(|j| {
                    let at = 384 + 8 * j;
                    f64::from_le_bytes(c.mem[at..at + 8].try_into().unwrap())
                });
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "moved {moved}, arm {arm}, {trips} trips: {got:?}, by hand {want:?}"
                )]
            },
        },
        false,
        |ll| {
            // The loop is the planned one, with its two streams checked apart.
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("streamapart"), "{ll}");
            // The first block's check of EBP isn't the loop's (tests_tcexec_ranges.rs
            // counted_dot_inherited_base has these when every way in agrees).
            assert!(!hot.contains("streamproved = phi i1"), "{ll}");
        },
    );
}
