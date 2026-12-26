//! Trip counts around the unrolled register loop with a spin check every 4096th round (llvm.rs
//! unroll_pairs): one round, an odd count, either side of the check, and a count of 0.

use std::collections::BTreeSet;

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_tcexec_fns::{
    CODE, DONE, Fun, Hooks, assemble, b, blocks_of, check_ir, fun, init, load, stubs,
};
use crate::{front, llvm};

#[test]
fn unrolled_spin_trip_counts() {
    let cases: Vec<Fun> = [(1, 0), (2, 0), (4095, 0), (4096, 1), (4097, 1)]
        .into_iter()
        .map(|(trips, calls)| Fun {
            spin: Some((false, calls)),
            ..fun(
                &format!("{trips} rounds"),
                b(move |a| {
                    let mut again = a.create_label();
                    a.mov(ecx, trips)?;
                    a.set_label(&mut again)?;
                    a.xor(edx, edx)?;
                    a.cmp(eax, 1)?;
                    a.setne(dl)?;
                    a.mov(eax, edx)?;
                    a.dec(ecx)?;
                    a.jnz(again)?;
                    a.ret()
                }),
                vec![],
            )
        })
        .collect();
    let n = cases.len();
    check_ir(
        "unrolled_spin_trip_counts",
        cases,
        // Each starting eax twice, 1 among them.
        8,
        &Hooks {
            prep: &|k, ctx| ctx.cpu.regs.eax = [0, 1, 2, u32::MAX][k % 4],
            ..Hooks::none()
        },
        |ll| assert_eq!(ll.matches("!llvm.loop !6").count(), n),
    );
}

#[test]
fn spin_wide_sum() {
    let mut cases: Vec<_> = [
        (1, 1, 0),
        (2, 3, 0),
        (4095, -1, 0),
        (4096, i32::MIN, 1),
        (8193, 29, 2),
    ]
    .into_iter()
    .map(|(trips, step, calls)| Fun {
        spin: Some((false, calls)),
        ..fun(
            &format!("wide {trips} rounds"),
            b(move |a| {
                let mut again = a.create_label();
                a.mov(ecx, trips)?;
                a.set_label(&mut again)?;
                a.add(eax, step)?;
                a.adc(edx, 0)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
            vec![],
        )
    })
    .collect();
    let n = cases.len();
    cases.push(Fun {
        spin: Some((false, 0)),
        ..fun(
            "carry from another comparison",
            b(|a| {
                let mut again = a.create_label();
                a.mov(ecx, 3)?;
                a.set_label(&mut again)?;
                a.add(eax, 3)?;
                a.cmp(ebx, ecx)?;
                a.adc(edx, 0)?;
                a.dec(ecx)?;
                a.jnz(again)?;
                a.ret()
            }),
            vec![],
        )
    });
    check_ir(
        "spin_wide_sum",
        cases,
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = [0, 0x7fff_ffff, u32::MAX - 1, u32::MAX][k % 4];
                ctx.cpu.regs.edx = if k < 4 { u32::MAX } else { 7 };
            },
            ..Hooks::none()
        },
        |ll| {
            assert_eq!(ll.matches("_widedelta = phi i64").count(), n);
            assert_eq!(ll.matches("_wideskip = select i1").count(), n);
        },
    );
}

#[test]
fn spin_wide_shared_counter() {
    let mut cases = Vec::new();
    for extra in [false, true] {
        cases.push(Fun {
            spin: Some((false, 2)),
            ..fun(
                "wide sum after an earlier spin loop",
                b(move |a| {
                    let mut prefix = a.create_label();
                    let mut again = a.create_label();
                    a.mov(ecx, 4095)?;
                    a.set_label(&mut prefix)?;
                    a.dec(ecx)?;
                    a.jnz(prefix)?;
                    a.mov(ecx, 4100)?;
                    a.set_label(&mut again)?;
                    a.add(ebx, -3)?;
                    a.adc(eax, 0)?;
                    if extra {
                        a.mov(edx, ebx)?;
                    }
                    a.dec(ecx)?;
                    a.jnz(again)?;
                    a.ret()
                }),
                vec![],
            )
        });
    }
    check_ir(
        "spin_wide_shared_counter",
        cases,
        4,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = [u32::MAX, 0, 1, 0x7fff_ffff][k];
                ctx.cpu.regs.ebx = [0, 12300, u32::MAX, 12301][k];
            },
            ..Hooks::none()
        },
        |ll| {
            assert_eq!(ll.matches("_widedelta = phi i64").count(), 2);
            assert_eq!(ll.matches("_wideskip = select i1").count(), 1);
        },
    );
}

/// A count of 0 is 2^32 trips: `dec` makes it 2^32 - 1 on the first. Only the compiled code runs,
/// in the 2^20 steps between its spin checks. The expected values are the sum's, 5 * 2^32 added to
/// 11:7, and the last `dec`'s flags.
#[test]
fn spin_wide_sum_of_a_zero_count() {
    let _serial = crate::tests_exec::serial();
    const NAME: &str = "spin_wide_sum_of_a_zero_count";
    let body = b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, 0)?;
        a.set_label(&mut again)?;
        a.add(eax, 5)?;
        a.adc(edx, 0)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let blocks = blocks_of(&assemble(&body, CODE, NAME), CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_spins([(refs[1].0, false)].into());
    let r = front::tcfn::lower(&formed).0;
    let ll = llvm::module_tc(&[&r], &|_| None);
    // Without it the loop would run every trip.
    assert_eq!(ll.matches("_wideskip = select i1").count(), 1, "{ll}");
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), NAME, &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    init(&mut ctx, 0);
    (ctx.cpu.regs.eax, ctx.cpu.regs.edx) = (7, 11);
    let to = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
    let regs = &ctx.cpu.regs;
    assert_eq!((to, regs.eax, regs.edx, regs.ecx), (DONE, 7, 16, 0));
    let mask = Flags::CF | Flags::PF | Flags::ZF | Flags::SF | Flags::OF;
    assert_eq!(ctx.cpu.flags & mask, Flags::ZF | Flags::PF);
    // One tcir_spin per 4096 trips.
    assert_eq!(unsafe { *m.spins }, 1 << 20);
}
