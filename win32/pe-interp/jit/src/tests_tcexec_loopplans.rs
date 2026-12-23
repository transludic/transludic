//! Loops the translator plans as a whole, where the plan depends on what is around the loop or on
//! the addresses it starts with: two planned loops in a row (deusex-web issue 2946), and a loop
//! of exchanges whose index wraps. The expected values are worked out by hand from the
//! instructions; the rest is compared with the interpreter.

use std::collections::BTreeSet;

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, Out, check_ir, check_target, fun};
use crate::tests_tcexec_parallel::sites;

/// The words of the data window from `at` on.
fn words<const N: usize>(o: &Out, at: usize) -> [u32; N] {
    std::array::from_fn(|i| {
        let at = at + 4 * i;
        u32::from_le_bytes(o.mem[at..at + 4].try_into().unwrap())
    })
}

/// The values and labels that a function of the module defines more than once: opt refuses it.
fn defined_twice(ll: &str) -> Vec<&str> {
    let mut twice = Vec::new();
    for function in ll.split("\ndefine ").skip(1) {
        let mut seen = BTreeSet::new();
        for line in function.lines() {
            let value = line.trim_start().split_once(" = ").map(|(name, _)| name);
            let name = value.filter(|name| name.starts_with('%'));
            let name = name.or_else(|| line.strip_suffix(':'));
            twice.extend(name.filter(|name| !seen.insert(*name)));
        }
    }
    twice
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
