//! Loops the translator plans as a whole, where the plan depends on what is around the loop or on
//! the addresses it starts with: two planned loops in a row, or one after a block that is written
//! more than once (deusex-web issues 2946, 2948), and a loop of exchanges whose index wraps. The
//! expected values are worked out by hand from the instructions; the rest is compared with the
//! interpreter.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_callargs::defined_twice;
use crate::tests_tcexec_fns::{DATA, Hooks, Labels, Out, check_ir, check_target, fun};
use crate::tests_tcexec_parallel::sites;

/// The words of the data window from `at` on.
fn words<const N: usize>(o: &Out, at: usize) -> [u32; N] {
    std::array::from_fn(|i| {
        let at = at + 4 * i;
        u32::from_le_bytes(o.mem[at..at + 4].try_into().unwrap())
    })
}

/// Where the rows start, the four results, and the second loop's target and source.
const ROWS: [u32; 4] = [DATA + 0x40, DATA + 0x70, DATA + 0xa0, DATA + 0xd0];
const RESULTS: usize = 0x100;
const TARGET: usize = 0x140;
const SOURCE: u32 = 0x180;

/// Four sums of products over float rows, three of whose pointers are on the stack
/// (codex 388d7c0e1), and a loop that adds one float array to another. If the first loop's exit is
/// the second loop itself (`between` false), only one of the two plans can write its checks there.
#[test]
fn a_matrix_loop_that_exits_into_another_planned_loop() {
    for between in [false, true] {
        let (name, body) = case("float rows, then an array sum", move |a| {
            let mut setup = a.create_label();
            let mut again = a.create_label();
            let mut sum = a.create_label();
            for _ in 0..4 {
                a.fld1()?;
            }
            a.jmp(setup)?;
            a.set_label(&mut setup)?;
            a.mov(ebp, ROWS[0])?;
            for (slot, row) in [-20, -24, -28].into_iter().zip(&ROWS[1..]) {
                a.mov(dword_ptr(esp + slot), *row)?;
            }
            a.jmp(again)?;
            a.set_label(&mut again)?;
            for (j, sum) in [st1, st2, st3, st4].into_iter().enumerate() {
                let j = 4 * j as i32;
                a.fld(dword_ptr(ebp + j))?;
                a.fmul(dword_ptr(esi))?;
                a.fsubp(sum, st0)?;
                for (k, slot) in [-20, -24, -28].into_iter().enumerate() {
                    a.mov(eax, dword_ptr(esp + slot))?;
                    a.fld(dword_ptr(eax + j))?;
                    a.fmul(dword_ptr(esi + 4 + 4 * k as i32))?;
                    a.fsubp(sum, st0)?;
                }
            }
            a.add(ebp, edx)?;
            for slot in [-20, -24, -28] {
                a.add(dword_ptr(esp + slot), edx)?;
            }
            a.add(esi, 16)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            if between {
                a.xor(edx, edx)?;
            }
            a.set_label(&mut sum)?;
            for i in [0, 4, 8] {
                a.fld(dword_ptr(esi + SOURCE + i))?;
                a.fadd(dword_ptr(edi + i))?;
                a.fstp(dword_ptr(edi + i))?;
            }
            a.add(esi, 12)?;
            a.add(edi, 12)?;
            a.dec(ebx)?;
            a.jnz(sum)?;
            for j in 0..4 {
                a.fstp(dword_ptr(DATA + RESULTS as u32 + 4 * j))?;
            }
            // DEC keeps CF: without another flag writer the ADD's would leave the loop.
            a.cmp(ecx, 1)?;
            a.ret()
        });
        // How often each loop runs.
        let trips = |k: usize| (1 + k as u32 / 2 % 3, 1 + k as u32 / 6 % 3);
        check_target(
            "matrix_then_sum",
            [fun(&name, body, vec![])],
            18,
            &Hooks {
                prep: &|k, ctx| {
                    let r = &mut ctx.cpu.regs;
                    (r.ecx, r.ebx) = trips(k);
                    (r.esi, r.edi, r.edx) = (DATA, DATA + TARGET as u32, 16);
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = 0x027f;
                    for i in 0..12 {
                        // Row n starts with n + 1 and counts up; the vector is 1, 2, 3, 4.
                        ctx.memory.write::<f32>(DATA + 4 * i, (i % 4 + 1) as f32);
                        for (n, row) in ROWS.into_iter().enumerate() {
                            let x = n as u32 + 1 + i;
                            ctx.memory.write::<f32>(row + 4 * i, x as f32);
                        }
                    }
                    for i in 0..9 {
                        let at = DATA + TARGET as u32 + 4 * i;
                        ctx.memory.write::<f32>(at, (100 + i) as f32);
                    }
                    for i in 0..21 {
                        ctx.memory.write::<f32>(DATA + SOURCE + 4 * i, i as f32);
                    }
                },
                oracle: &|_, k, c, _| {
                    let (rows, adds) = trips(k);
                    // In trip t sum j loses 1(1+x) + 2(2+x) + 3(3+x) + 4(4+x), x = j + 4t.
                    let sums: [u32; 4] = std::array::from_fn(|j| {
                        let lost = (0..rows).map(|t| 30 + 10 * (j as u32 + 4 * t));
                        (1.0 - lost.sum::<u32>() as f32).to_bits()
                    });
                    // ESI has passed one vector per row, four words of the source too.
                    let added: [u32; 9] = std::array::from_fn(|i| {
                        let i = i as u32;
                        let more = if i < 3 * adds { 4 * rows + i } else { 0 };
                        ((100 + i + more) as f32).to_bits()
                    });
                    let got = (words(c, RESULTS), words(c, TARGET));
                    (got != (sums, added))
                        .then(|| format!("{got:x?}, not {:x?}", (sums, added)))
                        .into_iter()
                        .collect()
                },
            },
            false,
            false,
            |ll| {
                let twice = defined_twice(ll);
                assert!(twice.is_empty(), "defined twice: {twice:?}\n{ll}");
                // The sum has a plan either way, and the rows have one of their own where a
                // block between the loops has room for the sum's checks.
                assert!(ll.contains("%range"), "{ll}");
                let rows = sites(ll).iter().any(|s| s.kind == "rows");
                assert_eq!(rows, between, "{ll}");
            },
        );
    }
}

/// The loop that follows each of the next three: it adds three floats per trip at `from` to those
/// at `to`.
fn sum_loop(
    a: &mut CodeAssembler,
    (from, to, counter): (AsmRegister32, AsmRegister32, AsmRegister32),
) -> Result<(), iced_x86::IcedError> {
    let mut sum = a.create_label();
    a.set_label(&mut sum)?;
    for i in [0, 4, 8] {
        a.fld(dword_ptr(from + i))?;
        a.fadd(dword_ptr(to + i))?;
        a.fstp(dword_ptr(to + i))?;
    }
    a.add(from, 12)?;
    a.add(to, 12)?;
    a.dec(counter)?;
    a.jnz(sum)
}

/// Neither plan may define a name of the other's, and the sum has its plan if the block before it
/// has no copies.
fn check_plans(ll: &str) {
    let twice = defined_twice(ll);
    assert!(twice.is_empty(), "defined twice: {twice:?}\n{ll}");
    assert!(ll.contains("%range"), "{ll}");
}

/// What a dot product's eight terms per trip are followed by, before the sum.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rest {
    /// The loop itself exits into the sum (counted, llvm_counted.rs).
    Nothing,
    /// One to four more terms through a jump table (codex 246818def, llvm_x87_remainder.rs).
    Terms,
}

/// The dot products' vectors, results and what the function finds at EBP.
const Y: u32 = 160;
const DOTS: usize = 0x180;
const LOCALS: u32 = DATA + 0x140;
const TABLE: u32 = DATA + 0x400;

/// Four sums over two float vectors, each trip's last products first loaded through the vectors'
/// distance and a trip count in memory. The loop is written twice, and so is each group of the
/// remaining terms, and all of them end where the sum starts.
fn dot_then_sum(rest: Rest, between: bool) {
    let labels = Labels::default();
    let cases = labels.clone();
    let (name, body) = case(format!("dot products, {rest:?}, a sum"), move |a| {
        let mut setup = a.create_label();
        let mut reload = a.create_label();
        let mut again = a.create_label();
        for _ in 0..4 {
            a.fld1()?;
        }
        a.jmp(setup)?;
        a.set_label(&mut setup)?;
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
        for (offset, sum) in [(4, st3), (8, st2), (12, st1)] {
            for at in [offset, offset + 16] {
                a.fld(dword_ptr(eax + (at - 48)))?;
                a.fmul(dword_ptr(ecx + (at - 52)))?;
                a.faddp(sum, st0)?;
            }
        }
        a.jnz(reload)?;
        // EDI still has the number of trips.
        let mut counter = edi;
        if rest == Rest::Terms {
            let mut dispatch = a.create_label();
            a.mov(ebx, dword_ptr(ebp - 20))?;
            a.shl(edi, 3)?;
            a.mov(ebp, dword_ptr(ebp - 44))?;
            a.jmp(dispatch)?;
            a.set_label(&mut dispatch)?;
            a.jmp(dword_ptr(ebx * 4 + TABLE as i32))?;
            for off in [12, 8, 4, 0] {
                let mut arm = a.create_label();
                a.set_label(&mut arm)?;
                cases.borrow_mut().push(arm);
                a.fld(dword_ptr(esi + edi * 4 + off))?;
                a.fmul(dword_ptr(edx + edi * 4 + off))?;
                a.faddp(st2, st0)?;
            }
            counter = ebp;
        }
        if between {
            let mut own = a.create_label();
            a.set_label(&mut own)?;
            if rest == Rest::Terms {
                cases.borrow_mut().push(own);
            }
            a.xor(eax, eax)?;
        }
        sum_loop(a, (esi, edx, counter))?;
        for j in 0..4 {
            a.fstp(dword_ptr(DATA + DOTS as u32 + 4 * j))?;
        }
        a.cmp(ecx, 1)?;
        a.ret()
    });
    let mut f = fun(&name, body, vec![]);
    if rest == Rest::Terms {
        f.table = Some((TABLE, labels));
    }
    // The trips of both loops, and the first of the remaining terms.
    let pick = |k: usize| (1 + k as u32 / 2 % 2, k as u32 / 4 % 4);
    let x = |i: u32| i + 1;
    let y = |i: u32| 2 + i % 5;
    check_ir(
        "dot_then_sum",
        vec![f],
        16,
        &Hooks {
            prep: &|k, ctx| {
                let r = &mut ctx.cpu.regs;
                (r.esi, r.edx, r.ebp) = (DATA, DATA + Y, LOCALS + 44);
                (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x027f);
                let (trips, first) = pick(k);
                ctx.memory.write::<u32>(LOCALS, trips);
                ctx.memory.write::<u32>(LOCALS + 24, first);
                for i in 0..32 {
                    ctx.memory.write::<f32>(DATA + 4 * i, x(i) as f32);
                    ctx.memory.write::<f32>(DATA + Y + 4 * i, y(i) as f32);
                }
            },
            oracle: &|_, k, c, _| {
                let (trips, first) = pick(k);
                let product = |i: u32| x(i) * y(i);
                // The first to be stored has terms 7, 11, 15, 19 and so on, the last 4, 8, 12.
                let mut dots: [u32; 4] = std::array::from_fn(|j| {
                    let from = 7 - j as u32;
                    1 + (0..2 * trips).map(|t| product(from + 4 * t)).sum::<u32>()
                });
                if rest == Rest::Terms {
                    // From the chosen one down to the one that ESI, EDX and EDI address.
                    dots[1] += (first..4).map(|n| product(8 * trips + 3 - n)).sum::<u32>();
                }
                let dots = dots.map(|x| (x as f32).to_bits());
                let sums: [u32; 8] = std::array::from_fn(|i| {
                    let i = i as u32;
                    let more = if i < 3 * trips { x(i) } else { 0 };
                    ((y(i) + more) as f32).to_bits()
                });
                let got = (words(c, DOTS), words(c, Y as usize));
                (got != (dots, sums))
                    .then(|| format!("{got:x?}, not {:x?}", (dots, sums)))
                    .into_iter()
                    .collect()
            },
        },
        false,
        |ll| {
            check_plans(ll);
            // The first plan needs a block of its own between it and the sum.
            let plan = match rest {
                Rest::Nothing => "_streamoffset = phi i64 ",
                Rest::Terms => "%rem_fits = ",
            };
            assert_eq!(ll.contains(plan), between, "{ll}");
        },
    );
}

#[test]
fn a_counted_dot_product_that_exits_into_a_planned_loop() {
    for between in [false, true] {
        dot_then_sum(Rest::Nothing, between);
    }
}

#[test]
fn a_dot_products_last_terms_before_a_planned_loop() {
    for between in [false, true] {
        dot_then_sum(Rest::Terms, between);
    }
}

/// A block that stores four partial sums of a constant address on the stack is written twice, for
/// when the stack is apart from that address and when it isn't (llvm_ranges.rs `accumulator_end`).
#[test]
fn a_loop_of_stack_stores_that_exits_into_a_planned_loop() {
    for between in [false, true] {
        let (name, body) = case("partial sums on the stack, then a sum", move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 6)?;
            a.mov(eax, dword_ptr(esp))?;
            a.sub(esp, 40)?;
            a.test(ebp, ebp)?;
            a.jz(again)?;
            a.inc(ebx)?;
            a.set_label(&mut again)?;
            a.fld1()?;
            for j in 0..4u32 {
                a.fadd(qword_ptr(DATA + 32))?;
                a.fst(qword_ptr(esp + 8 * j))?;
            }
            a.fstp(qword_ptr(esp + 32))?;
            a.sub(ecx, 2)?;
            a.jnz(again)?;
            if between {
                a.xor(eax, eax)?;
            }
            sum_loop(a, (esi, edi, ebx))?;
            a.fld(qword_ptr(esp + 32))?;
            a.fstp(dword_ptr(DATA + 0x100))?;
            a.add(esp, 40)?;
            a.cmp(ecx, 1)?;
            a.ret()
        });
        check_ir(
            "stack_then_sum",
            vec![fun(&name, body, vec![])],
            4,
            &Hooks {
                prep: &|k, ctx| {
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.edi) = (DATA + 0x40, DATA + 0x80);
                    (r.ebx, r.ebp) = (1, k as u32 / 2);
                    (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x027f);
                    ctx.memory.write::<f64>(DATA + 32, 0.5);
                    for i in 0..6 {
                        ctx.memory.write::<f32>(DATA + 0x40 + 4 * i, i as f32);
                        ctx.memory.write::<f32>(DATA + 0x80 + 4 * i, 100.0);
                    }
                },
                oracle: &|_, k, c, _| {
                    let sums: [f32; 6] = std::array::from_fn(|i| {
                        let added = i < 3 * (1 + k / 2);
                        100.0 + if added { i as f32 } else { 0.0 }
                    });
                    // 1 + 4 * 0.5
                    let want = (sums.map(f32::to_bits), [3f32.to_bits()]);
                    let got = (words(c, 0x80), words(c, 0x100));
                    (got != want)
                        .then(|| format!("{got:x?}, not {want:x?}"))
                        .into_iter()
                        .collect()
                },
            },
            false,
            |ll| {
                check_plans(ll);
                // One copy, unless the sum has a block of its own before it.
                assert_eq!(ll.contains("_scoped:\n"), between, "{ll}");
            },
        );
    }
}

/// Two passes of a bubble sort, whose loop carries the word it has exchanged to the next trip
/// (codex 93335d8c5). The index starts at 3FFFFFFEh, so its fourfold passes 4 GB in the third
/// trip, and each address is still the previous one plus 4.
#[test]
fn an_exchange_loop_whose_index_wraps() {
    const FIRST: i32 = DATA as i32 + 8;
    let (name, body) = case("exchanges from index 3ffffffe", |a| {
        let mut outer = a.create_label();
        let mut again = a.create_label();
        let mut advance = a.create_label();
        a.mov(ebx, 2)?;
        a.set_label(&mut outer)?;
        a.mov(edx, 0x3fff_fffe)?;
        a.mov(ecx, esi)?;
        a.set_label(&mut again)?;
        a.mov(eax, dword_ptr(edx * 4 + FIRST + 4))?;
        a.mov(edi, dword_ptr(edx * 4 + FIRST))?;
        a.cmp(edi, eax)?;
        a.jle(advance)?;
        a.mov(dword_ptr(edx * 4 + FIRST), eax)?;
        a.mov(dword_ptr(edx * 4 + FIRST + 4), edi)?;
        a.set_label(&mut advance)?;
        a.add(edx, 1)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.dec(ebx)?;
        a.jnz(outer)?;
        a.ret()
    });
    check_ir(
        "exchange_index_wraps",
        vec![fun(&name, body, vec![])],
        8,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.regs.esi = 4;
                for (i, x) in [5, -3, 9, 1, 2, -7].into_iter().enumerate() {
                    ctx.memory.write::<i32>(DATA + 4 * i as u32, x);
                }
            },
            oracle: &|_, _, c, _| {
                // -3 5 1 2 9 after the first pass. The sixth word isn't reached.
                let got = words(c, 0).map(|x| x as i32);
                let want = [-3, 1, 2, 5, 9, -7];
                (got != want)
                    .then(|| format!("{got:?}, not {want:?}"))
                    .into_iter()
                    .collect()
            },
        },
        false,
        |ll| assert!(ll.contains("!tc.exchange "), "{ll}"),
    );
}
