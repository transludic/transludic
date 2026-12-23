//! Trip counts around the unrolled register loop with a spin check every 4096th round (llvm.rs
//! unroll_pairs): one round, an odd count, and either side of the check.

use iced_x86::code_asm::*;

use crate::tests_tcexec_fns::{Fun, Hooks, b, check_ir, fun};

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
        false,
        |ll| assert_eq!(ll.matches("!llvm.loop !6").count(), n),
    );
}
