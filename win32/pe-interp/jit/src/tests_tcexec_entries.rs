//! A tc function entered at a block other than its own start (deusex-web issue 2805). tc's
//! dispatch enters a function at any block (front::tcfn::lower's entries); a function with a
//! specialized primary entry (llvm.rs `primary_entry`, EntryMode::Primary: small packed loops,
//! direct recursion) takes only its own address inline and tail-calls the general copy
//! (`t_<pc>_windows`, the switch over every entry) for any other. Each case here is entered at
//! a loop head and after the loop, run whole against the interpreter from the same block
//! (tests_tcexec_fns' harness, `Fun::enter`); the module must have the primary guard, so the
//! other entries go through that tail call.

use iced_x86::code_asm::*;

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{Fun, Hooks, check_ir, fun};

fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError> + 'static) -> Asm {
    Box::new(f)
}

/// A packed loop (a primary entry): block 0 sets the trip count, block 1 is the loop head,
/// block 2 returns. Entered at the head, the trip count is the run's ecx (1 to 5), not 3.
fn packed_loop() -> Asm {
    b(|a| {
        let mut top = a.create_label();
        a.mov(ecx, 3)?;
        a.set_label(&mut top)?;
        a.addps(xmm0, xmmword_ptr(esi))?;
        a.mulps(xmm1, xmm0)?;
        a.add(esi, 16)?;
        a.add(edx, ecx)?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.movaps(xmmword_ptr(edi), xmm1)?;
        a.ret()
    })
}

#[test]
fn tc_entry_not_primary() {
    let cases = (0..3)
        .map(|enter| Fun {
            enter,
            ..fun(
                &format!("packed loop entered at block {enter}"),
                packed_loop(),
                vec![],
            )
        })
        .collect();
    check_ir(
        "tc_entry_not_primary",
        cases,
        16,
        &Hooks::none(),
        false,
        |ll| {
            // Each case's function: the primary guard, and the general copy it tail-calls.
            assert_eq!(
                ll.matches("%primary = icmp eq i32 %pc_in").count(),
                3,
                "{ll}"
            );
            assert_eq!(ll.matches("tail call i64 @t_").count(), 3, "{ll}");
        },
    );
}

/// The ordinary entry clears EBX, but an external jump into the loop
/// keeps the nonzero upper half through every BL and BH write.
#[test]
fn tc_entry_byte_index() {
    let cases = (0..3)
        .map(|enter| Fun {
            enter,
            ..fun(
                &format!("byte index entered at block {enter}"),
                b(|a| {
                    let mut top = a.create_label();
                    a.sub(ebx, ebx)?;
                    a.set_label(&mut top)?;
                    for n in 0..4 {
                        a.mov(bl, byte_ptr(esi + n))?;
                        a.mov(bh, 0)?;
                        a.mov(al, byte_ptr(esi + ebx))?;
                        a.mov(byte_ptr(edi + n), al)?;
                    }
                    a.dec(ecx)?;
                    a.jnz(top)?;
                    a.ret()
                }),
                vec![],
            )
        })
        .collect();
    let hooks = Hooks {
        prep: &|_, ctx| ctx.cpu.regs.ebx = 0x1_abcd,
        ..Hooks::none()
    };
    check_ir("tc_entry_byte_index", cases, 16, &hooks, false, |ll| {
        assert_eq!(ll.matches("%primary = icmp eq i32 %pc_in").count(), 3);
        assert_eq!(ll.matches("tail call i64 @t_").count(), 3);
    });
}

/// The first two comparisons branch to the same scalar implementation
/// with different flags and integer results. The x87 push precedes both
/// branches, so resuming must see exactly one push and the right TOP.
fn mixed_paths(control: bool, callee: u32) -> Asm {
    b(move |a| {
        let mut scalar = a.create_label();
        let mut done = a.create_label();
        if control {
            a.fldcw(word_ptr(esi))?;
        }
        a.fld(qword_ptr(esi))?;
        a.add(eax, ecx)?;
        a.cmp(ecx, 2)?;
        a.jb(scalar)?;
        a.sub(eax, edx)?;
        a.cmp(ecx, 4)?;
        a.ja(scalar)?;
        a.movups(xmm0, xmmword_ptr(esi + 8))?;
        a.call(u64::from(callee))?;
        a.test(ebx, 1)?;
        a.jz(done)?;
        a.movups(xmmword_ptr(edi), xmm0)?;
        a.set_label(&mut done)?;
        a.fld(qword_ptr(edi))?;
        a.ret()?;
        a.set_label(&mut scalar)?;
        for i in 0..9 {
            let mut next = a.create_label();
            a.adc(ebx, i)?;
            a.jmp(next)?;
            a.set_label(&mut next)?;
        }
        a.fld1()?;
        a.faddp(st1, st0)?;
        a.ret()
    })
}

#[test]
fn tc_entry_xmm_paths() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    for (control, exact) in [(false, false), (true, false), (false, true)] {
        let cases = [0, 2, 5, 8]
            .into_iter()
            .enumerate()
            .map(|(i, enter)| Fun {
                enter,
                ..fun(
                    &format!("mixed paths at {enter}"),
                    mixed_paths(control, CODE + (2 * i as u32 + 1) * SPAN),
                    vec![b(|a| {
                        a.pxor(xmm0, xmm3)?;
                        a.fld1()?;
                        a.ret()
                    })],
                )
            })
            .collect();
        check_ir(
            "tc_entry_xmm_paths",
            cases,
            32,
            &Hooks::none(),
            exact,
            |ll| {
                assert_eq!(ll.contains("_resume = tail call"), !control && !exact);
            },
        );
    }
}
